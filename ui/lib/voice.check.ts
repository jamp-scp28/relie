// Run: node --experimental-strip-types lib/voice.check.ts
import assert from 'node:assert/strict';
import { claimSpeakEvent, detectSpeechLang, resampleTo16k, toPcm16 } from './voice.ts';

const pcm = new DataView(toPcm16(new Float32Array([0, 1, -1, 2, 0.5])));
assert.equal(pcm.byteLength, 10);
assert.deepEqual([0, 1, 2, 3, 4].map((i) => pcm.getInt16(i * 2, true)), [0, 32767, -32767, 32767, 16384]); // 2 is clipped

const down = resampleTo16k(new Float32Array(48000).fill(0.25), 48000);
assert.equal(down.length, 16000);
assert.ok(Math.abs(down[100] - 0.25) < 1e-5);

assert.equal(detectSpeechLang('Relie voice output is ready.'), 'en');
assert.equal(detectSpeechLang('La sesión está lista para continuar.'), 'es');

// claimSpeakEvent deduplicates when localStorage is present, and allows when absent (SSR/node)
const store = new Map<string, string>();
(globalThis as unknown as { localStorage: Storage }).localStorage = {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => {
    store.set(k, v);
  },
  removeItem: (k: string) => {
    store.delete(k);
  },
  clear: () => store.clear(),
  key: () => null,
  get length() {
    return store.size;
  },
};
assert.equal(claimSpeakEvent('spk-1'), true);
assert.equal(claimSpeakEvent('spk-1'), false);
assert.equal(claimSpeakEvent('spk-2'), true);
assert.equal(claimSpeakEvent(undefined), true);

console.log('voice ok');
