'use client';

import React, { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { marked } from 'marked';
import { ExternalLink, Loader2, X } from 'lucide-react';

const ext = (name: string) => name.split('.').pop()?.toLowerCase() ?? '';
const IMAGE = ['png', 'jpg', 'jpeg', 'gif', 'webp'];
const AUDIO = ['mp3', 'm4a', 'wav', 'ogg', 'oga', 'opus'];
const VIDEO = ['mp4', 'webm'];
const MARKDOWN = ['md', 'markdown'];
const TEXT = [
  'txt', 'csv', 'tsv', 'json', 'typ', 'log', 'yml', 'yaml', 'toml', 'xml', 'html', 'htm', 'svg', 'rs', 'py', 'js',
  'jsx', 'ts', 'tsx', 'ps1', 'sh', 'bash', 'zsh', 'bib', 'tex', 'ini', 'env', 'css', 'scss', 'sass', 'less', 'sql', 'c', 'cpp', 'cc',
  'cxx', 'h', 'hpp', 'cs', 'go', 'java', 'kt', 'kts', 'swift', 'rb', 'php', 'lua', 'r', 'dart', 'vue', 'svelte', 'astro', 'bat', 'cmd',
];
// turned into a page by pandoc on the server (?as=html)
const OFFICE = ['docx', 'odt', 'pptx', 'epub', 'rtf'];

/// Whether the viewer can show this file (others get a download link).
export const canView = (name: string) => [...IMAGE, ...AUDIO, ...VIDEO, ...MARKDOWN, ...TEXT, ...OFFICE, 'pdf'].includes(ext(name));

// Rendered Markdown lives in a sandboxed iframe: no scripts, so a note containing <script> or javascript: links
// can't touch Relie's page. Links open in a new tab.
const mdPage = (html: string) => `<!doctype html><meta charset="utf-8"><base target="_blank"><style>
  body{font:15px/1.6 system-ui,sans-serif;max-width:760px;margin:24px auto;padding:0 20px;color:#2b2620;background:#fffdf8}
  @media (prefers-color-scheme:dark){body{color:#ece6dc;background:#1d1a16}a{color:#8cb8ff}code,pre{background:#2a2621!important}th,td{border-color:#444!important}}
  pre,code{background:#f3efe6;border-radius:4px}pre{padding:10px;overflow:auto}code{padding:1px 4px}
  table{border-collapse:collapse}th,td{border:1px solid #ddd;padding:4px 8px}img{max-width:100%}h1,h2,h3{line-height:1.25}
</style>${html}`;

const sandbox = 'allow-popups allow-popups-to-escape-sandbox';

function Body({ url, name }: { url: string; name: string }) {
  const e = ext(name);
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const needsText = MARKDOWN.includes(e) || TEXT.includes(e);
  useEffect(() => {
    if (!needsText) return;
    const ctrl = new AbortController();
    fetch(url, { signal: ctrl.signal })
      .then((r) => (r.ok ? r.text() : r.text().then((t) => Promise.reject(new Error(t || r.statusText)))))
      .then(setText)
      .catch((err) => err.name !== 'AbortError' && setError(err.message));
    return () => ctrl.abort();
  }, [url, needsText]);

  const frame = 'w-full h-full rounded-lg border border-line bg-white';
  if (e === 'pdf') return <iframe src={url} title={name} className={frame} />;
  // eslint-disable-next-line @next/next/no-img-element -- local files from Relie's API; next/image can't optimize them
  if (IMAGE.includes(e)) return <img src={url} alt={name} className="max-w-full max-h-full m-auto object-contain" />;
  if (AUDIO.includes(e)) return <audio src={url} controls className="w-full mt-8" />;
  if (VIDEO.includes(e)) return <video src={url} controls className="max-w-full max-h-full m-auto" />;
  if (OFFICE.includes(e)) return <iframe src={`${url}&as=html`} sandbox={sandbox} title={name} className={frame} />;
  if (error) return <p className="text-sm text-red-700">{error}</p>;
  if (text === null) return <Loader2 className="w-5 h-5 animate-spin text-faint m-auto" />;
  if (MARKDOWN.includes(e)) return <iframe srcDoc={mdPage(marked.parse(text, { async: false }))} sandbox={sandbox} title={name} className={frame} />;
  return <pre className="w-full h-full overflow-auto rounded-lg border border-line bg-card p-3 text-[12px] font-mono text-ink whitespace-pre-wrap select-text">{text}</pre>;
}

/// Full-screen viewer for one file. `url` serves the file (/api/library/file?path=… or /api/links/<name>/file?path=…).
export default function FileViewer({ url, name, onClose }: { url: string; name: string; onClose: () => void }) {
  useEffect(() => {
    // Capture phase + stop: Esc closes only the viewer, not also whatever is under it (the desk's "All projects" Esc).
    const esc = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.stopPropagation();
      onClose();
    };
    window.addEventListener('keydown', esc, true);
    return () => window.removeEventListener('keydown', esc, true);
  }, [onClose]);

  return createPortal(
    <div className="fixed inset-0 z-[100] bg-black/50 backdrop-blur-sm flex items-center justify-center p-4" onClick={onClose} role="dialog" aria-modal="true" aria-label={name}>
      <div className="w-full max-w-5xl h-full max-h-[92vh] bg-paper rounded-2xl shadow-2xl flex flex-col overflow-hidden" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center gap-2 px-4 py-2 border-b border-line">
          <span className="text-sm font-medium text-ink truncate flex-1" title={name}>{name}</span>
          <a href={url} target="_blank" rel="noreferrer" title="Open in a new tab" className="p-1.5 rounded-md text-muted hover:text-azure hover:bg-azure-soft">
            <ExternalLink className="w-4 h-4" />
          </a>
          <button onClick={onClose} title="Close (Esc)" aria-label="Close" className="p-1.5 rounded-md text-muted hover:text-ink hover:bg-sun/40">
            <X className="w-4 h-4" />
          </button>
        </div>
        <div className="flex-1 min-h-0 p-3 flex">
          {canView(name) ? (
            <Body url={url} name={name} />
          ) : (
            <p className="m-auto text-sm text-muted">
              No preview for this kind of file.{' '}
              <a href={url} className="text-azure underline">Download it</a>
            </p>
          )}
        </div>
      </div>
    </div>,
    document.body
  );
}
