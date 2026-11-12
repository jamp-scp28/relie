// Run: node --experimental-strip-types lib/markdown.check.ts
import assert from 'node:assert/strict';
import { renderMarkdown, plain, localFile } from './markdown.ts';

// file paths written as code become preview links; other code stays code, and is always escaped
const paths = renderMarkdown('saved `output/report.md`, `output/token-audit/audit.py`, `source/repos/relie/server/src/lib.rs` and `C:\\repo\\data.json`; see `README.md`, `<b>&x`, `a/<img>.md`');
assert.match(paths, /<a href="output\/report.md"[^>]*><code>output\/report.md<\/code><\/a>/);
assert.match(paths, /<a href="output\/token-audit\/audit.py"[^>]*><code>output\/token-audit\/audit.py<\/code><\/a>/);
assert.match(paths, /<a href="source\/repos\/relie\/server\/src\/lib.rs"[^>]*><code>source\/repos\/relie\/server\/src\/lib.rs<\/code><\/a>/);
assert.match(paths, /<a href="C:\\repo\\data.json"/);
assert.match(paths, /<code>README.md<\/code>/, 'no folder → plain code');
assert.match(paths, /<code>&lt;b&gt;&amp;x<\/code>/);
assert.doesNotMatch(paths, /<b>|<img/);

// links → the file they mean
assert.equal(localFile('file:///C:/Users/me/repo/page.tsx#L1-L26'), 'C:/Users/me/repo/page.tsx');
assert.equal(localFile('file://C:/Users/me/repo/page.tsx'), 'C:/Users/me/repo/page.tsx');
assert.equal(localFile('file:///source/repos/relie/README.md'), 'source/repos/relie/README.md');
assert.equal(localFile('source/repos/relie/README.md'), 'source/repos/relie/README.md');
assert.equal(localFile('./output/a%20b.md'), 'output/a b.md');
assert.equal(localFile('https://example.com/x.md'), null);
assert.equal(localFile('mailto:a@b.co'), null);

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
