// Run: node --experimental-strip-types lib/priorities.check.ts
import assert from 'node:assert/strict';
import { dueLabel, sortTasks, type Task } from './priorities.ts';

const now = '2026-10-14';
assert.deepEqual(dueLabel('2026-10-12', now), { text: 'Overdue 2d', tone: 'overdue' });
assert.equal(dueLabel('2026-10-14', now)?.text, 'Today');
assert.equal(dueLabel('2026-10-15', now)?.text, 'Tomorrow');
assert.deepEqual(dueLabel('2026-10-19', now), { text: 'in 5d', tone: 'week' });
assert.equal(dueLabel('2026-11-30', now)?.tone, 'later');
assert.equal(dueLabel('2026-11-01', '2026-10-31')?.text, 'Tomorrow'); // month boundary
assert.equal(dueLabel(null, now), null);

const t = (id: number, priority: 1 | 2 | 3, due: string | null, doneAt: string | null = null): Task =>
  ({ id, title: `t${id}`, priority, due, doneAt, sessionId: null, createdAt: '' });
const order = sortTasks(
  [t(1, 3, null), t(2, 1, '2026-10-30'), t(3, 3, '2026-10-01'), t(4, 1, '2026-10-20'), t(5, 1, null, '2026-10-13'), t(6, 2, null)],
  now
).map((x) => x.id);
// overdue low beats everything pending; then high by date; then medium; then low; done last
assert.deepEqual(order, [3, 4, 2, 6, 1, 5]);

console.log('priorities ok');
