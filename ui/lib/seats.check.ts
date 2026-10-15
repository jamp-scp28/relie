// Run: node --experimental-strip-types lib/seats.check.ts
import assert from 'node:assert/strict';
import { seat } from './seats.ts';

const mk = (n: number) => Array.from({ length: n }, (_, i) => ({ id: `s${i}`, createdAt: `2026-10-15T10:0${i}` }));
const ids = (xs: { id: string }[]) => xs.map((x) => x.id);
// newest first, the two oldest pushed off (input order doesn't matter)
const r = seat([...mk(8)].reverse());
assert.deepEqual(ids(r.seats), ['s7', 's6', 's5', 's4', 's3', 's2']);
assert.deepEqual(ids(r.off), ['s1', 's0']);
// a new one sits down first and everyone moves along
assert.deepEqual(ids(seat([...mk(3), { id: 'new', createdAt: '2026-10-15T11:00' }]).seats), ['new', 's2', 's1', 's0']);
console.log('seats ok');
