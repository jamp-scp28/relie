// Run: node --experimental-strip-types lib/voice.check.ts
import assert from 'node:assert/strict';
import { toPcm16 } from './voice.ts';

const pcm = new DataView(toPcm16(new Float32Array([0, 1, -1, 2, 0.5])));
assert.equal(pcm.byteLength, 10);
assert.deepEqual([0, 1, 2, 3, 4].map((i) => pcm.getInt16(i * 2, true)), [0, 32767, -32767, 32767, 16384]); // 2 is clipped
console.log('voice ok');
