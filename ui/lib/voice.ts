// Push-to-talk recording, provider-agnostic STT, and queued TTS playback.
// The microphone is opened by startRecording() and released immediately by the stop() it returns.

export type SttProvider = 'auto' | 'groq' | 'gemini' | 'openai' | 'agy' | 'whisper' | 'browser';
export type TalkingEngine = 'agy' | 'claude' | 'gemini' | 'groq';
export type TtsProvider = 'browser' | 'windows' | 'off';

export type TranscribeResult = {
  text: string;
  provider?: string;
  model?: string;
  tookSecs?: number;
  fallbackFrom?: string;
};

/** Float samples [-1, 1] → 16-bit little-endian PCM (what /api/transcribe takes). */
export function toPcm16(samples: Float32Array): ArrayBuffer {
  const out = new DataView(new ArrayBuffer(samples.length * 2));
  samples.forEach((s, i) => out.setInt16(i * 2, Math.round(Math.max(-1, Math.min(1, s)) * 32767), true));
  return out.buffer;
}

/** Linearly resamples mono audio from `fromRate` Hz to 16,000 Hz. */
export function resampleTo16k(samples: Float32Array, fromRate: number): Float32Array {
  if (!samples.length || !fromRate || fromRate === 16000) return samples;
  const ratio = fromRate / 16000;
  const outLen = Math.max(1, Math.round(samples.length / ratio));
  const out = new Float32Array(outLen);
  for (let i = 0; i < outLen; i++) {
    const pos = i * ratio;
    const i0 = Math.floor(pos);
    const i1 = Math.min(samples.length - 1, i0 + 1);
    const frac = pos - i0;
    out[i] = samples[i0] * (1 - frac) + samples[i1] * frac;
  }
  return out;
}

/** Opens the mic at its native rate and resamples to 16 kHz mono on stop(). */
export async function startRecording(): Promise<() => Promise<Float32Array>> {
  if (typeof navigator === 'undefined' || !navigator.mediaDevices?.getUserMedia) {
    throw new Error('Microphone capture is unavailable in this browser/WebView');
  }
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
  });
  const ctx = new AudioContext();
  if (ctx.state === 'suspended') {
    await ctx.resume().catch(() => {});
  }
  const nativeRate = ctx.sampleRate || 48000;
  const source = ctx.createMediaStreamSource(stream);
  // ScriptProcessorNode works reliably without bundling an external AudioWorklet file.
  const tap = ctx.createScriptProcessor(4096, 1, 1);
  const chunks: Float32Array[] = [];
  tap.onaudioprocess = (e) => chunks.push(new Float32Array(e.inputBuffer.getChannelData(0)));
  source.connect(tap);
  tap.connect(ctx.destination);

  return async () => {
    tap.disconnect();
    source.disconnect();
    stream.getTracks().forEach((t) => t.stop());
    await ctx.close().catch(() => {});
    const raw = new Float32Array(chunks.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const c of chunks) {
      raw.set(c, at);
      at += c.length;
    }
    return resampleTo16k(raw, nativeRate);
  };
}

export async function transcribeDetailed(
  samples: Float32Array,
  lang = 'auto',
  provider?: SttProvider
): Promise<TranscribeResult> {
  if (samples.length < 4000) return { text: '' };
  let peak = 0;
  for (let i = 0; i < samples.length; i++) {
    const a = Math.abs(samples[i]);
    if (a > peak) peak = a;
  }
  if (peak < 0.002) return { text: '' };

  const params = new URLSearchParams({ lang });
  if (provider) params.set('provider', provider);
  const res = await fetch(`/api/transcribe?${params.toString()}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: toPcm16(samples),
  });
  if (!res.ok) throw new Error((await res.text()) || `Transcription failed (${res.status})`);
  return (await res.json()) as TranscribeResult;
}

export async function transcribe(samples: Float32Array, lang = 'auto', provider?: SttProvider): Promise<string> {
  const res = await transcribeDetailed(samples, lang, provider);
  return res.text;
}

/** Browser Web Speech API dictation (when sttProvider === 'browser'). */
export function startBrowserRecognition(
  lang = 'auto',
  onResult: (text: string) => void,
  onError: (err: string) => void
): () => void {
  const w = window as unknown as {
    SpeechRecognition?: new () => {
      lang: string;
      interimResults: boolean;
      maxAlternatives: number;
      onresult: ((e: { results: ArrayLike<ArrayLike<{ transcript: string }>> }) => void) | null;
      onerror: ((e: { error: string }) => void) | null;
      start: () => void;
      stop: () => void;
    };
    webkitSpeechRecognition?: new () => {
      lang: string;
      interimResults: boolean;
      maxAlternatives: number;
      onresult: ((e: { results: ArrayLike<ArrayLike<{ transcript: string }>> }) => void) | null;
      onerror: ((e: { error: string }) => void) | null;
      start: () => void;
      stop: () => void;
    };
  };
  const Ctor = w.SpeechRecognition ?? w.webkitSpeechRecognition;
  if (!Ctor) {
    onError('Browser SpeechRecognition is not available in this WebView; use AGY or Auto.');
    return () => {};
  }
  const rec = new Ctor();
  if (lang && lang !== 'auto') rec.lang = lang;
  rec.interimResults = false;
  rec.maxAlternatives = 1;
  let settled = false;
  rec.onresult = (e) => {
    settled = true;
    const text = e.results?.[0]?.[0]?.transcript?.trim() ?? '';
    onResult(text);
  };
  rec.onerror = (e) => {
    if (!settled) {
      settled = true;
      onError(`Browser speech error: ${e.error}`);
    }
  };
  try {
    rec.start();
  } catch (e) {
    onError(e instanceof Error ? e.message : String(e));
  }
  return () => {
    try {
      rec.stop();
    } catch {}
  };
}

// --- TTS Queue & Playback ---

type SpeakItem = {
  text: string;
  provider: TtsProvider;
  rate: number;
  lang?: string;
  resolve: () => void;
};

const ttsQueue: SpeakItem[] = [];
let ttsRunning = false;
let currentAudio: HTMLAudioElement | null = null;
const speakingListeners = new Set<(speaking: boolean) => void>();

function notifySpeaking(active: boolean) {
  speakingListeners.forEach((fn) => fn(active));
}

export function subscribeSpeaking(fn: (speaking: boolean) => void): () => void {
  speakingListeners.add(fn);
  fn(ttsRunning);
  return () => speakingListeners.delete(fn);
}

export function stopSpeaking() {
  while (ttsQueue.length) ttsQueue.shift()?.resolve();
  if (typeof window !== 'undefined' && 'speechSynthesis' in window) {
    try {
      window.speechSynthesis.cancel();
    } catch {}
  }
  if (currentAudio) {
    try {
      currentAudio.pause();
      currentAudio.src = '';
    } catch {}
    currentAudio = null;
  }
  ttsRunning = false;
  notifySpeaking(false);
}

async function playWindowsSapi(text: string, rate: number): Promise<void> {
  const res = await fetch('/api/voice/speak', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ text, rate }),
  });
  if (!res.ok) throw new Error((await res.text()) || `TTS HTTP ${res.status}`);
  const blob = await res.blob();
  const url = URL.createObjectURL(blob);
  await new Promise<void>((resolve, reject) => {
    const audio = new Audio(url);
    currentAudio = audio;
    const done = (err?: unknown) => {
      if (currentAudio === audio) currentAudio = null;
      URL.revokeObjectURL(url);
      if (err) reject(err);
      else resolve();
    };
    audio.onended = () => done();
    audio.onerror = () => done(new Error('Audio playback failed'));
    audio.play().catch(done);
  });
}

function playBrowserSpeech(text: string, rate: number, lang?: string): Promise<void> {
  return new Promise((resolve, reject) => {
    if (typeof window === 'undefined' || !('speechSynthesis' in window)) {
      reject(new Error('speechSynthesis unavailable'));
      return;
    }
    const synth = window.speechSynthesis;
    const voices = synth.getVoices();
    const u = new SpeechSynthesisUtterance(text);
    u.rate = Math.max(0.5, Math.min(2.0, rate));
    if (lang && lang !== 'auto') {
      u.lang = lang;
      const match = voices.find((v) => v.lang.toLowerCase().startsWith(lang.toLowerCase()));
      if (match) u.voice = match;
    }
    u.onend = () => resolve();
    u.onerror = (e) => reject(new Error(e.error || 'speechSynthesis error'));
    synth.speak(u);
  });
}

async function drainTts() {
  if (ttsRunning) return;
  ttsRunning = true;
  notifySpeaking(true);
  try {
    while (ttsQueue.length > 0) {
      const item = ttsQueue.shift()!;
      try {
        if (item.provider === 'off') {
          item.resolve();
          continue;
        }
        if (item.provider === 'windows') {
          await playWindowsSapi(item.text, item.rate);
        } else {
          try {
            await playBrowserSpeech(item.text, item.rate, item.lang);
          } catch {
            // Fallback to server Windows SAPI WAV when WebView speechSynthesis fails or has no voice.
            await playWindowsSapi(item.text, item.rate);
          }
        }
      } catch {
        // Never break the queue on a single utterance failure.
      } finally {
        item.resolve();
      }
    }
  } finally {
    ttsRunning = false;
    notifySpeaking(false);
  }
}

export function speakText(
  text: string,
  opts?: { provider?: TtsProvider; rate?: number; lang?: string }
): Promise<void> {
  const clean = text.trim();
  const provider = opts?.provider ?? 'browser';
  if (!clean || provider === 'off') return Promise.resolve();
  return new Promise((resolve) => {
    ttsQueue.push({
      text: clean,
      provider,
      rate: opts?.rate ?? 1.05,
      lang: opts?.lang,
      resolve,
    });
    void drainTts();
  });
}
