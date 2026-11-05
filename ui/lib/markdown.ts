// Markdown for agent replies, rendered inline in Relie's page. Agents can quote web pages or files, so raw HTML is
// shown as text and only http(s)/mailto/relative links survive; images become links.
import { Marked, type Tokens } from 'marked';

const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const safe = (href: string) => /^(https?:|mailto:|file:|#|\/(?!\/)|[a-zA-Z]:[/\\]|[.\w_-]+[/\\])/i.test(href.trim());

const md = new Marked({ gfm: true, breaks: true, async: false });
md.use({
  renderer: {
    html: ({ text }: Tokens.HTML | Tokens.Tag) => esc(text),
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
