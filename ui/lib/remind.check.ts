// Run: node --experimental-strip-types lib/remind.check.ts
import assert from 'node:assert/strict';
import { parseReminder } from './remind.ts';

const now = new Date(2026, 9, 14, 10, 0); // Wed 2026-10-14 10:00
const p = (s: string) => parseReminder(s, now);

assert.deepEqual(p('/remind tomorrow 9am call the bank'), { title: 'call the bank', due: '2026-10-15', dueTime: '09:00' });
assert.deepEqual(p('/remind 9:30pm take out the trash'), { title: 'take out the trash', due: '2026-10-14', dueTime: '21:30' });
assert.deepEqual(p('/remind 9am stretch'), { title: 'stretch', due: '2026-10-15', dueTime: '09:00' }); // 9am already passed
assert.deepEqual(p('/remind in 20m check the oven'), { title: 'check the oven', due: '2026-10-14', dueTime: '10:20' });
assert.deepEqual(p('/remind in 3d renew passport'), { title: 'renew passport', due: '2026-10-17', dueTime: null });
assert.deepEqual(p('/remind friday at 17:00 send the report'), { title: 'send the report', due: '2026-10-16', dueTime: '17:00' });
assert.deepEqual(p('/remind wednesday water plants'), { title: 'water plants', due: '2026-10-21', dueTime: null }); // next Wed, not today
assert.deepEqual(p('/remind 2026-11-02 dentist'), { title: 'dentist', due: '2026-11-02', dueTime: null });
assert.deepEqual(p('/remind mañana a las 8 llamar al banco'), { title: 'llamar al banco', due: '2026-10-15', dueTime: '08:00' });
assert.deepEqual(p('/recordar viernes 3pm entregar la fase 3'), { title: 'entregar la fase 3', due: '2026-10-16', dueTime: '15:00' });
assert.deepEqual(p('/remind 3 things to buy'), { title: '3 things to buy', due: '2026-10-14', dueTime: null }); // bare number isn't a time
assert.deepEqual(p('/remind buy milk'), { title: 'buy milk', due: '2026-10-14', dueTime: null });
assert.deepEqual(p('/remind tomorrow to call mom'), { title: 'call mom', due: '2026-10-15', dueTime: null });
assert.equal(p('/remind tomorrow 9am'), null);
console.log('remind ok');
