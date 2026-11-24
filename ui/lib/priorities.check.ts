// Run: node --experimental-strip-types lib/priorities.check.ts
import assert from 'node:assert/strict';
import { dueLabel, sortTasks, parseStepCategory, type Task } from './priorities.ts';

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

// Step categorization and badge parsing for continuation proposals & next steps
const imm = parseStepCategory('[Immediate] Commit deploy/restore.sh and push to main');
assert.equal(imm.category, 'immediate');
assert.equal(imm.label, 'Immediate');
assert.equal(imm.cleanText, 'Commit deploy/restore.sh and push to main');

const crit = parseStepCategory('[Critical] Fix memory leak in background worker');
assert.equal(crit.category, 'immediate');
assert.equal(crit.label, 'Critical');
assert.equal(crit.cleanText, 'Fix memory leak in background worker');

const finding = parseStepCategory('[Finding] Null pointer exception in auth header parser');
assert.equal(finding.category, 'immediate');
assert.equal(finding.label, 'Finding');
assert.equal(finding.cleanText, 'Null pointer exception in auth header parser');

const nxt = parseStepCategory('[Next]: Implement session restore handler in engine');
assert.equal(nxt.category, 'next');
assert.equal(nxt.label, 'Next');
assert.equal(nxt.cleanText, 'Implement session restore handler in engine');

const vrf = parseStepCategory('[Verify] - Run cargo test -p relie-server');
assert.equal(vrf.category, 'verify');
assert.equal(vrf.label, 'Verify');
assert.equal(vrf.cleanText, 'Run cargo test -p relie-server');

const opt = parseStepCategory('[Optional] Add log telemetry for failed restores');
assert.equal(opt.category, 'optional');
assert.equal(opt.label, 'Optional');
assert.equal(opt.cleanText, 'Add log telemetry for failed restores');

const flw = parseStepCategory('[Follow-up] Check cloud sync latency');
assert.equal(flw.category, 'followup');
assert.equal(flw.label, 'Follow-up');
assert.equal(flw.cleanText, 'Check cloud sync latency');

const plain = parseStepCategory('Plain uncategorized step without tag');
assert.equal(plain.category, null);
assert.equal(plain.label, '');
assert.equal(plain.cleanText, 'Plain uncategorized step without tag');

const w1 = parseStepCategory('[Wave 1] Implement parser in server/src/foo.rs');
assert.equal(w1.category, 'next');
assert.equal(w1.label, 'Wave 1');
assert.equal(w1.wave, 1);
assert.equal(w1.cleanText, 'Implement parser in server/src/foo.rs');

const w2 = parseStepCategory('[W2] Wire UI in ui/components/Bar.tsx');
assert.equal(w2.label, 'Wave 2');
assert.equal(w2.wave, 2);
assert.equal(w2.cleanText, 'Wire UI in ui/components/Bar.tsx');

console.log('priorities ok');

// A batch-plan step keeps its whole text (it becomes the worker's prompt), across lines too.
const longStep = `[Wave 2] ${'Wire the API into the panel and verify with tsc. '.repeat(12)}\nSecond line of context.`;
const parsedLong = parseStepCategory(longStep);
assert.equal(parsedLong.wave, 2);
assert.ok(parsedLong.cleanText.endsWith('Second line of context.') && parsedLong.cleanText.length > 500);
