// Run: node --experimental-strip-types lib/markdown.check.ts
import assert from 'node:assert/strict';
import { renderMarkdown, plain } from './markdown.ts';

const h = renderMarkdown('# Hi\n\n**bold** and `code`\n\n- a\n- b\n\n| x | y |\n|---|---|\n| 1 | 2 |');
assert.match(h, /<h1>Hi<\/h1>/);
assert.match(h, /<strong>bold<\/strong>/);
assert.match(h, /<code>code<\/code>/);
assert.match(h, /<li>a<\/li>/);
assert.match(h, /<table>/);

// raw HTML is shown, not run; unsafe links lose their href; images become links
const bad = renderMarkdown('<script>alert(1)</script>\n\nhi <img src=x onerror=alert(1)> [x](javascript:alert(1)) ![p](https://e.com/a.png)');
assert.doesNotMatch(bad, /<script|<img|javascript:/i);
assert.match(bad, /&lt;script&gt;/);
assert.match(bad, /<a href="https:\/\/e.com\/a.png"/);
assert.match(renderMarkdown('[ok](https://example.com)'), /<a href="https:\/\/example.com" target="_blank"/);

assert.equal(plain('## Done\n\nI **wrote** `docs/api.md` with [14 endpoints](x).'), 'Done I wrote docs/api.md with 14 endpoints.');
assert.equal(plain('a'.repeat(100)).length, 80);
assert.ok(plain('a'.repeat(100)).endsWith('…'));
console.log('markdown ok');
