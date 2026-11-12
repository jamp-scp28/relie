// Markdown for agent replies, rendered inline in Relie's page. Agents can quote web pages or files, so raw HTML is
// shown as text and only http(s)/mailto/relative links survive; images become links.
import { Marked, type Tokens } from 'marked';

const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const safe = (href: string) => /^(https?:|mailto:|file:|#|\/(?!\/)|[a-zA-Z]:[/\\]|[.\w_-]+[/\\])/i.test(href.trim());

// A file path written as code in a reply (`output/report.md`, `C:\repo\data.json`): it gets a link to preview it.
// At least one folder in it, so a bare `README.md` (which folder?) stays plain code.
const FILE_PATH =
  /^(?:[a-zA-Z]:)?[\w .@()~-]*(?:[/\\][\w .@()~-]+)+\.(?:md|markdown|txt|csv|tsv|json|log|ya?ml|toml|xml|html?|typ|pdf|png|jpe?g|gif|webp|svg|docx|odt|pptx|rs|py|jsx?|tsx?|ps1|sh|bash|zsh|css|scss|sql|c|cpp|h|hpp|cs|go|java|kt|swift|rb|php|lua|r|dart|vue|svelte|astro|bat|cmd|ini|env|bib|tex)$/i;

/** The local file a reply's link points at (`file:///C:/x.md#L3`, `./output/a.md`), or null for web/mail links. */
export function localFile(href: string): string | null {
  const h = href.trim();
  if (!h || /^(https?:|mailto:|#)/i.test(h)) return null;
  let p = h.replace(/^file:[/\\]+/i, '').replace(/[?#].*$/, '');
  try {
    p = decodeURIComponent(p);
  } catch {}
  // file:///C:/x → C:/x; a leading ./ means the workspace
  return p.replace(/^\/(?=[a-zA-Z]:)/, '').replace(/^\.\//, '') || null;
}

const md = new Marked({ gfm: true, breaks: true, async: false });
md.use({
  renderer: {
    html: ({ text }: Tokens.HTML | Tokens.Tag) => esc(text),
    // marked escapes code in its own renderer, so this one must too (esc)
    codespan: ({ text }: Tokens.Codespan) =>
      FILE_PATH.test(text)
        ? `<a href="${esc(text)}" title="Preview" class="cursor-pointer hover:underline text-azure"><code>${esc(text)}</code></a>`
        : `<code>${esc(text)}</code>`,
    link(this: { parser: { parseInline: (t: Tokens.Generic[]) => string } }, { href, title, tokens }: Tokens.Link) {
      const text = this.parser.parseInline(tokens);
      if (!safe(href)) return text;
      return `<a href="${esc(href)}"${title ? ` title="${esc(title)}"` : ''} target="_blank" rel="noopener noreferrer" class="cursor-pointer hover:underline text-azure">${text}</a>`;
    },
    image: ({ href, text }: Tokens.Image) =>
      safe(href) ? `<a href="${esc(href)}" target="_blank" rel="noopener noreferrer" class="cursor-pointer hover:underline text-azure">${esc(text || href)}</a>` : esc(text),
  },
});

/** Agent reply → safe HTML. */
export const renderMarkdown = (text: string) => md.parse(text) as string;

/** One short plain line for previews: no Markdown marks, no line breaks, at most `max` characters. */
export function plain(text: string, max = 80) {
  const t = text
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}(#{1,6}|>|[-*+]|\d+\.)\s+/gm, '')
    .replace(/[*_`~]+/g, '')
    .replace(/\s+/g, ' ')
    .trim();
  return t.length > max ? `${t.slice(0, max - 1).trimEnd()}…` : t;
}
