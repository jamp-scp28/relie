// Run: node --experimental-strip-types lib/goalReply.check.ts
import assert from 'node:assert/strict';
import { extractReplyOptions, replyNeedsInput } from './goalReply.ts';

const jorgesSpaceReply = `"something something fun" is open-ended — what kind of fun would you like to build or do?
- [1] Interactive life-dashboard or visualizer (HTML/JS) for your move/finances
- [2] A fun mini-game or creative coding experiment in JorgesSpace
- [3] Brainstorm & plan a fun weekend/reward activity for after the Tunja move`;

assert.equal(replyNeedsInput(jorgesSpaceReply), true);
assert.deepEqual(extractReplyOptions(jorgesSpaceReply), [
  { key: '1', label: 'Interactive life-dashboard or visualizer (HTML/JS) for your move/finances' },
  { key: '2', label: 'A fun mini-game or creative coding experiment in JorgesSpace' },
  { key: '3', label: 'Brainstorm & plan a fun weekend/reward activity for after the Tunja move' },
]);

assert.equal(replyNeedsInput('Which database do you prefer for this service?'), true);
assert.equal(replyNeedsInput('Please choose an option:\n1. SQLite\n2. Postgres'), true);
assert.equal(extractReplyOptions('Please choose an option:\n1. SQLite\n2. Postgres').length, 2);

// URL query strings and code blocks should not trigger false positives
assert.equal(replyNeedsInput('Updated https://example.com?foo=bar and ran tests.\n```\nconst x = a ? b : c;\n```'), false);
assert.equal(replyNeedsInput('All 106 server tests passed and the build succeeded.'), false);
assert.equal(extractReplyOptions('- [Next] Run cargo test\n- [Verify] Open settings').length, 0);

console.log('goalReply ok');
