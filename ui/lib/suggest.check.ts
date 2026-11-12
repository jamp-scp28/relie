// Run: node --experimental-strip-types lib/suggest.check.ts
import assert from 'node:assert/strict';
import { suggest, applySuggestion, type Sources } from './suggest.ts';

const src: Sources = {
  projects: ['Redhuellas', 'Taxes'],
  links: ['web', 'school'],
  services: ['jira', 'drive'],
  files: ['taxes/bank 2025.pdf', 'notes/web.md'],
  linkFiles: { web: ['src/app.ts', 'docs/my notes.md'] },
  commands: [{ label: '/remind', hint: 'reminder', insert: '/remind' }],
  skills: [{ label: '/ponytail', hint: 'skill', insert: '/ponytail' }, { label: '/apa', hint: 'skill', insert: '/apa' }],
};
const labels = (q: string) => suggest(q, src).items.map((i) => i.label);

assert.deepEqual(labels('fix it p:red'), ['Redhuellas']);
assert.deepEqual(labels('@we'), ['@web', 'notes/web.md']);
assert.deepEqual(labels('@'), ['@web', '@school', '@jira', '@drive']); // no file dump on a bare @
assert.deepEqual(labels('read @bank'), ['taxes/bank 2025.pdf']);
{
  // A bare @ isn't capped: many links must not push every service out of the list.
  const many = { ...src, links: ['a1', 'a2', 'a3', 'a4', 'a5', 'a6'], services: ['gmail', 'jira', 'atlassian', 'drive'] };
  assert.deepEqual(suggest('@', many).items.map((i) => i.label).slice(-4), ['@gmail', '@jira', '@atlassian', '@drive']);
}
assert.equal(suggest('read @bank', src).items[0].insert, '"library/taxes/bank 2025.pdf"');
assert.deepEqual(labels('@web/app'), ['src/app.ts']);
assert.equal(suggest('@web/my', src).items[0].insert, '@web "docs/my notes.md"');
assert.equal(suggest('@school/x', src).need, 'school');
assert.deepEqual(labels('@nope/x'), []);
assert.deepEqual(labels('/re'), ['/remind']);
assert.deepEqual(labels('do /re'), []); // commands only as the first word
assert.deepEqual(labels('/pony'), ['/ponytail']);
assert.deepEqual(labels('fix it /pony'), ['/ponytail']); // skills anywhere
assert.deepEqual(labels('see /api/x'), []); // a path isn't a skill
assert.deepEqual(labels('plain words '), []);
assert.deepEqual(labels('ana@mail'), []); // mid-word @ isn't a mention

const r = suggest('check @web/app', src);
assert.equal(applySuggestion('check @web/app', r.start, r.items[0]), 'check @web/src/app.ts ');
console.log('suggest ok');
