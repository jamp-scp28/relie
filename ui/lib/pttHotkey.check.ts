// Run: node --experimental-strip-types lib/pttHotkey.check.ts
import assert from 'node:assert/strict';
import { pttKeyDown, pttKeyUp } from './pttHotkey.ts';

const k = (code: string, o: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean; repeat: boolean }> = {}) => ({
  code, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, repeat: false, ...o,
});

assert.equal(pttKeyDown(k('KeyS', { ctrlKey: true, altKey: true })), 'start');
assert.equal(pttKeyDown(k('KeyS', { ctrlKey: true, altKey: true, repeat: true })), 'hold');
assert.equal(pttKeyDown(k('KeyS', { ctrlKey: true })), null, 'Ctrl+S stays Save');
assert.equal(pttKeyDown(k('KeyS')), null, 'plain S stays free');
assert.equal(pttKeyDown(k('KeyS', { ctrlKey: true, altKey: true, shiftKey: true })), null);
assert.equal(pttKeyDown(k('ControlRight', { ctrlKey: true })), 'start', 'legacy Right Ctrl');
assert.equal(pttKeyDown(k('ControlLeft', { ctrlKey: true })), null, 'Left Ctrl alone does nothing');
assert.equal(pttKeyUp({ code: 'KeyS' }, true), true);
assert.equal(pttKeyUp({ code: 'ControlLeft' }, true), true);
assert.equal(pttKeyUp({ code: 'AltLeft' }, true), true);
assert.equal(pttKeyUp({ code: 'KeyS' }, false), false);
assert.equal(pttKeyUp({ code: 'KeyA' }, true), false);
assert.equal(pttKeyDown(k('KeyA', { ctrlKey: true })), null, 'Ctrl+A stays select-all');
console.log('ptt ok');
