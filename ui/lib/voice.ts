// Push-to-talk recording, provider-agnostic STT, and queued TTS playback.
// The microphone is opened by startRecording() and released immediately by the stop() it returns.

export type SttProvider = 'auto' | 'parakeet' | 'groq' | 'gemini' | 'openai' | 'agy';
export type TalkingEngine = 'agy' | 'claude' | 'anthropic' | 'gemini' | 'groq' | 'openai';
export type ServerTts = 'kokoro' | 'gemini' | 'openai' | 'windows';
export type TtsProvider = ServerTts | 'off';

export type VoiceOption = {
  id: string;
  name: string;
  lang: string;
  gender?: string;
  engine?: string;
};

export const OPENAI_TTS_VOICES: VoiceOption[] = [
  { id: 'nova', name: 'Nova (warm, natural)', lang: 'multi', gender: 'Female', engine: 'openai' },
  { id: 'alloy', name: 'Alloy (balanced)', lang: 'multi', gender: 'Neutral', engine: 'openai' },
  { id: 'ash', name: 'Ash (clear, conversational)', lang: 'multi', gender: 'Male', engine: 'openai' },
  { id: 'ballad', name: 'Ballad (expressive)', lang: 'multi', gender: 'Male', engine: 'openai' },
  { id: 'coral', name: 'Coral (bright, friendly)', lang: 'multi', gender: 'Female', engine: 'openai' },
  { id: 'echo', name: 'Echo (smooth, calm)', lang: 'multi', gender: 'Male', engine: 'openai' },
  { id: 'fable', name: 'Fable (storyteller)', lang: 'multi', gender: 'Neutral', engine: 'openai' },
  { id: 'onyx', name: 'Onyx (deep, crisp)', lang: 'multi', gender: 'Male', engine: 'openai' },
  { id: 'sage', name: 'Sage (calm, steady)', lang: 'multi', gender: 'Female', engine: 'openai' },
  { id: 'shimmer', name: 'Shimmer (soft, light)', lang: 'multi', gender: 'Female', engine: 'openai' },
];

export type TranscribeResult = {
  text: string;
  provider?: string;
  model?: string;
  tookSecs?: number;
  fallbackFrom?: string;
};

/** Float samples [-1, 1] → 16-bit little-endian PCM (what /api/transcribe takes). */
export function toPcm16(samples: Float32Array): ArrayBuffer {
  const buf = new ArrayBuffer(samples.length * 2);
  const out = new DataView(buf);
  for (let i = 0; i < samples.length; i++) {
    const s = samples[i];
    out.setInt16(i * 2, Math.round(Math.max(-1, Math.min(1, s)) * 32767), true);
  }
  return buf;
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
  duckAudio(true);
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
    duckAudio(false);
    tap.disconnect();
    source.disconnect();
    stream.getTracks().forEach((t) => t.stop());
    void ctx.close().catch(() => {});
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

// --- TTS Queue & Playback (all synthesis runs on the Rust server) ---

type SpeakItem = {
  text: string;
  /** Explicit provider override, or 'auto' to run the server's ordered fallback chain. */
  provider: ServerTts | 'auto' | 'off';
  rate: number;
  lang?: string;
  voice?: string;
  resolve: () => void;
  /** Called when this item's audio actually starts playing. */
  onStart?: () => void;
  /** Server audio requested ahead of playback so the next sentence is ready when this one ends. */
  audio?: Promise<ServerAudio>;
};

/** `fallback` is set when an earlier provider in the chain failed and a later one answered. */
type ServerAudio = { blob: Blob; fallback?: string; usedProvider?: string };

const ttsQueue: SpeakItem[] = [];
let ttsRunning = false;
let playbackGen = 0;
let isPlayingAudio = false;
let currentAudio: HTMLAudioElement | null = null;
let stopCurrentPlay: (() => void) | null = null;
const speakingListeners = new Set<(speaking: boolean) => void>();

const voiceChannel = typeof BroadcastChannel !== 'undefined' ? new BroadcastChannel('relie-voice') : null;
if (voiceChannel) {
  voiceChannel.onmessage = (ev) => {
    const msg = ev.data as { type?: string; active?: boolean } | null;
    if (!msg) return;
    if (msg.type === 'speaking' && typeof msg.active === 'boolean') {
      if (isPlayingAudio === msg.active) return;
      isPlayingAudio = msg.active;
      speakingListeners.forEach((fn) => fn(msg.active!));
    } else if (msg.type === 'stop') {
      stopSpeaking(false);
    }
  };
}

function duckAudio(active: boolean) {
  if (typeof fetch === 'undefined') return;
  fetch('/api/voice/duck', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ active }),
    keepalive: !active,
  }).catch(() => {});
}

function notifySpeaking(active: boolean) {
  if (isPlayingAudio === active) return;
  isPlayingAudio = active;
  duckAudio(active);
  voiceChannel?.postMessage({ type: 'speaking', active });
  speakingListeners.forEach((fn) => fn(active));
}

const ttsErrorListeners = new Set<(message: string) => void>();

function notifyTtsError(message: string) {
  ttsErrorListeners.forEach((fn) => fn(message));
}

let lastFallbackNoticeAt = 0;

/** The server's fallback reason, shown at most every 10 minutes: an exhausted daily quota would repeat it on every sentence. */
function noteFallback(why: string) {
  if (Date.now() - lastFallbackNoticeAt < 600_000) return;
  lastFallbackNoticeAt = Date.now();
  notifyTtsError(why);
}

/** Fires when a voice fails (e.g. Gemini quota/timeout) so the UI can say why instead of going silent. */
export function subscribeTtsError(fn: (message: string) => void): () => void {
  ttsErrorListeners.add(fn);
  return () => ttsErrorListeners.delete(fn);
}

export function subscribeSpeaking(fn: (speaking: boolean) => void): () => void {
  speakingListeners.add(fn);
  fn(isPlayingAudio);
  return () => speakingListeners.delete(fn);
}

/** Lightweight language detection so English UI/agent text isn't read by a Spanish voice (or vice versa). */
export function detectSpeechLang(text: string): 'es' | 'en' | null {
  const s = text.trim();
  if (!s) return null;
  if (/[áéíóúüñ¿¡]/i.test(s)) return 'es';
  const words = s.toLowerCase().split(/\s+/);
  let esScore = 0;
  let enScore = 0;
  for (const w of words) {
    const clean = w.replace(/[^a-záéíóúüñ]/gi, '');
    if (['el', 'la', 'los', 'las', 'de', 'del', 'que', 'en', 'con', 'para', 'por', 'una', 'está', 'están', 'hola', 'listo', 'tarea'].includes(clean)) {
      esScore++;
    }
    if (['the', 'is', 'are', 'and', 'for', 'with', 'that', 'this', 'you', 'your', 'ready', 'voice', 'output', 'idle', 'done', 'open', 'goal', 'session'].includes(clean)) {
      enScore++;
    }
  }
  if (esScore > enScore && esScore > 0) return 'es';
  if (enScore > esScore && enScore > 0) return 'en';
  return null;
}

export function stopSpeaking(broadcast = true) {
  playbackGen++;
  while (ttsQueue.length) ttsQueue.shift()?.resolve();
  if (stopCurrentPlay) {
    const stop = stopCurrentPlay;
    stopCurrentPlay = null;
    stop();
  } else if (currentAudio) {
    try {
      currentAudio.pause();
      currentAudio.src = '';
    } catch {}
    currentAudio = null;
  }
  ttsRunning = false;
  notifySpeaking(false);
  if (broadcast) {
    voiceChannel?.postMessage({ type: 'stop' });
  }
}

/** Reports the client's current voice phase to the server so background narrations defer while talking. */
export function reportVoiceState(state: 'idle' | 'listening' | 'thinking' | 'speaking' | 'point_ask', text?: string) {
  if (typeof fetch === 'undefined') return;
  fetch('/api/voice/state', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ state, text }),
    keepalive: state === 'idle',
  }).catch(() => {});
}

const CLAIMED_SPEAK_KEY = 'relie:spoken-ids';

/**
 * Claims an SSE `speak` event id across same-origin tabs/windows via synchronous localStorage
 * so multiple open dashboards don't speak the same notification simultaneously.
 */
export function claimSpeakEvent(id?: string): boolean {
  if (!id || typeof localStorage === 'undefined') return true;
  try {
    const raw = localStorage.getItem(CLAIMED_SPEAK_KEY);
    const ids: string[] = raw ? (JSON.parse(raw) as string[]) : [];
    if (ids.includes(id)) return false;
    ids.push(id);
    if (ids.length > 30) ids.splice(0, ids.length - 30);
    localStorage.setItem(CLAIMED_SPEAK_KEY, JSON.stringify(ids));
  } catch {
    // Ignore storage errors (private mode / quota) and allow playback.
  }
  return true;
}

async function fetchServerTts(
  text: string,
  provider: ServerTts | 'auto',
  rate: number,
  voice?: string,
  lang?: string
): Promise<ServerAudio> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 30_000);
  try {
    const res = await fetch('/api/voice/speak', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      signal: controller.signal,
      body: JSON.stringify({
        text,
        rate,
        provider: provider === 'auto' ? undefined : provider,
        voice: voice && voice !== 'auto' ? voice : undefined,
        lang: lang && lang !== 'auto' ? lang : undefined,
      }),
    });
    if (!res.ok) throw new Error((await res.text()) || `TTS HTTP ${res.status}`);
    return {
      blob: await res.blob(),
      fallback: res.headers.get('x-relie-tts-fallback') ?? undefined,
      usedProvider: res.headers.get('x-relie-tts-provider') ?? undefined,
    };
  } catch (err) {
    if (err instanceof DOMException && err.name === 'AbortError') {
      throw new Error('TTS request timed out after 30s');
    }
    throw err;
  } finally {
    clearTimeout(timer);
  }
}

function prefetch(item: SpeakItem): Promise<ServerAudio> | undefined {
  if (item.provider === 'off') return undefined;
  if (!item.audio) {
    item.audio = fetchServerTts(item.text, item.provider, item.rate, item.voice, detectSpeechLang(item.text) ?? item.lang);
    item.audio.catch(() => {}); // handled when played
  }
  return item.audio;
}

function withTtsLock<T>(fn: () => Promise<T>): Promise<T> {
  if (typeof navigator !== 'undefined' && navigator.locks?.request) {
    return navigator.locks.request('relie-tts-playback', () => fn()) as Promise<T>;
  }
  return fn();
}

async function playBlob(blob: Blob, playbackRate = 1, gen: number, onStart?: () => void): Promise<void> {
  if (gen !== playbackGen) return;
  const url = URL.createObjectURL(blob);
  await new Promise<void>((resolve, reject) => {
    const audio = new Audio(url);
    let settled = false;
    audio.playbackRate = Math.max(0.5, Math.min(2, playbackRate)); // pitch is preserved
    const done = (err?: unknown) => {
      if (settled) return;
      settled = true;
      if (currentAudio === audio) currentAudio = null;
      if (stopCurrentPlay === cancel) stopCurrentPlay = null;
      URL.revokeObjectURL(url);
      if (err) reject(err);
      else resolve();
    };
    const cancel = () => {
      try {
        audio.pause();
        audio.removeAttribute('src');
      } catch {}
      done();
    };
    stopCurrentPlay = cancel;
    currentAudio = audio;
    audio.onplaying = () => {
      if (gen !== playbackGen) {
        cancel();
        return;
      }
      notifySpeaking(true);
      onStart?.();
    };
    audio.onended = () => done();
    audio.onerror = () => done(settled ? undefined : new Error('Audio playback failed'));
    audio.play().catch((e) => {
      if (gen !== playbackGen) done();
      else done(e);
    });
  });
}

async function drainTts() {
  if (ttsRunning) return;
  ttsRunning = true;
  const gen = playbackGen;
  try {
    await withTtsLock(async () => {
      while (ttsQueue.length > 0 && gen === playbackGen) {
        const item = ttsQueue.shift()!;
        try {
          if (item.provider === 'off' || gen !== playbackGen) {
            item.resolve();
            continue;
          }
          const audio = prefetch(item)!;
          if (ttsQueue[0]) prefetch(ttsQueue[0]);
          if (ttsQueue[1]) prefetch(ttsQueue[1]);
          const { blob, fallback, usedProvider } = await audio;
          if (gen !== playbackGen) {
            item.resolve();
            break;
          }
          if (fallback) noteFallback(fallback);
          // Gemini has no server-side speed control; apply the user's rate at playback.
          const playbackRate = usedProvider === 'gemini' ? item.rate : 1;
          await playBlob(blob, playbackRate, gen, item.onStart);
        } catch (err) {
          if (gen === playbackGen) {
            // Never break the queue on a single utterance failure.
            console.error('[voice] TTS utterance failed:', err);
            notifyTtsError(`Voice failed: ${(err instanceof Error ? err.message : String(err)).slice(0, 200)}`);
          }
        } finally {
          item.resolve();
        }
      }
    });
  } finally {
    if (gen === playbackGen) {
      ttsRunning = false;
      notifySpeaking(false);
    }
  }
}

export function speakText(
  text: string,
  opts?: { provider?: TtsProvider | 'auto'; rate?: number; lang?: string; voice?: string; onStart?: () => void }
): Promise<void> {
  const clean = text.trim();
  const provider = opts?.provider ?? 'auto';
  if (!clean || provider === 'off') return Promise.resolve();
  // OpenAI takes ~1s per short sentence to synthesize: split so the first sentence starts playing while
  // the rest are still being generated.
  const chunks = provider === 'openai' ? splitSentences(clean) : [clean];
  return new Promise((resolve) => {
    chunks.forEach((chunk, i) => {
      const item: SpeakItem = {
        text: chunk,
        provider,
        rate: opts?.rate ?? 1.05,
        lang: opts?.lang,
        voice: opts?.voice,
        resolve: i === chunks.length - 1 ? resolve : () => {},
        onStart: i === 0 ? opts?.onStart : undefined,
      };
      ttsQueue.push(item);
      // Prefetch immediately when the queue is short so streamed SSE sentences synthesize in parallel with playback.
      if (ttsQueue.length <= 3) prefetch(item);
    });
    void drainTts();
  });
}

/** Tells the server push-to-talk has started, so the talking engine can boot while the user is still speaking. */
export function warmTalking() {
  if (typeof fetch === 'undefined') return;
  fetch('/api/voice/warm', { method: 'POST' }).catch(() => {});
}

/** Sentences, merged so no chunk is tiny (each costs a round trip) and none runs past ~300 chars. */
export function splitSentences(text: string): string[] {
  const parts = text.match(/[^.!?\n]+[.!?]*["')\]]*\s*|\n+/g) ?? [text];
  const out: string[] = [];
  let cur = '';
  for (const p of parts) {
    if (cur && (cur.length >= 60 || cur.length + p.length > 300)) {
      out.push(cur.trim());
      cur = '';
    }
    cur += p;
  }
  if (cur.trim()) out.push(cur.trim());
  return out.length ? out : [text];
}

/**
 * Plays a subtle, low-volume Web Audio pulse immediately and every ~1.8s while waiting
 * for the talking agent's first spoken sentence. Returns a `stop` function.
 */
export function startThinkingCue(): () => void {
  if (typeof window === 'undefined') return () => {};
  const AudioCtx =
    window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!AudioCtx) return () => {};

  let stopped = false;
  let ctx: AudioContext | null = null;
  let timer: ReturnType<typeof setInterval> | null = null;

  const pulse = (freq: number) => {
    if (stopped) return;
    try {
      ctx ??= new AudioCtx();
      if (ctx.state === 'suspended') void ctx.resume();
      const now = ctx.currentTime;
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = 'sine';
      osc.frequency.setValueAtTime(freq, now);
      gain.gain.setValueAtTime(0.0001, now);
      gain.gain.exponentialRampToValueAtTime(0.035, now + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.18);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(now);
      osc.stop(now + 0.19);
    } catch {
      // Ignore Web Audio errors (e.g. autoplay policy).
    }
  };

  pulse(523.25);
  timer = setInterval(() => pulse(440), 1800);

  return () => {
    if (stopped) return;
    stopped = true;
    if (timer !== null) clearInterval(timer);
    if (ctx) void ctx.close().catch(() => {});
  };
}
