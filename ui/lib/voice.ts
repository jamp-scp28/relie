// Push-to-talk recording for speech-to-text. The microphone is opened by startRecording() and released by the
// stop() it returns, so the browser shows it in use only while you hold the voice key.
// Audio goes to the Rust server (POST /api/transcribe), which runs Whisper offline on this PC.

/// Float samples [-1, 1] → 16-bit little-endian PCM (what /transcribe takes).
export function toPcm16(samples: Float32Array): ArrayBuffer {
  const out = new DataView(new ArrayBuffer(samples.length * 2));
  samples.forEach((s, i) => out.setInt16(i * 2, Math.round(Math.max(-1, Math.min(1, s)) * 32767), true));
  return out.buffer;
}

/// Opens the mic and records at 16 kHz (the browser resamples). Resolve the returned stop() to get the audio.
export async function startRecording(): Promise<() => Promise<Float32Array>> {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
  const ctx = new AudioContext({ sampleRate: 16000 });
  const source = ctx.createMediaStreamSource(stream);
  // ponytail: ScriptProcessorNode is deprecated but needs no worklet file; switch to an AudioWorklet if browsers drop it
  const tap = ctx.createScriptProcessor(4096, 1, 1);
  const chunks: Float32Array[] = [];
  tap.onaudioprocess = (e) => chunks.push(new Float32Array(e.inputBuffer.getChannelData(0)));
  source.connect(tap);
  tap.connect(ctx.destination); // a ScriptProcessor only runs while connected; it outputs silence

  return async () => {
    tap.disconnect();
    source.disconnect();
    stream.getTracks().forEach((t) => t.stop()); // releases the microphone
    await ctx.close();
    const all = new Float32Array(chunks.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const c of chunks) {
      all.set(c, at);
      at += c.length;
    }
    return all;
  };
}

export async function transcribe(samples: Float32Array, lang = 'auto'): Promise<string> {
  const res = await fetch(`/api/transcribe?lang=${encodeURIComponent(lang)}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: toPcm16(samples),
  });
  if (!res.ok) throw new Error((await res.text()) || `Transcription failed (${res.status})`);
  return (await res.json()).text as string;
}
