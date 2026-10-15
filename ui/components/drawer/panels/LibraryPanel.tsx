'use client';

import React, { useState } from 'react';
import { Sparkles } from 'lucide-react';
import { useApi, input } from '../shared';
import { libraryOps, buildTree, dupKey, TreeView, type Doc } from '../docs';

export default function LibraryPanel({ version, onTidy, onAsk }: { version: unknown; onTidy: (prompt: string) => Promise<unknown>; onAsk: (prompt: string) => Promise<unknown> }) {
  const [q, setQ] = useState('');
  const [error, setError] = useState<string | null>(null);
  const { documents } = useApi<{ documents: Doc[] }>('/api/library', version, { documents: [] });
  const { gaps } = useApi<{ gaps: Record<string, string[]> }>('/api/library/gaps', version, { gaps: {} });
  // Index button on a project folder: an agent runs the project-wiki bulk index (or a wiki check when nothing's missing)
  const onIndex = (folder: string, missing: number) =>
    onAsk(
      missing
        ? `Index library/${folder} following skills/project-wiki (Bulk index): ${missing} file${missing === 1 ? " isn't" : "s aren't"} in its README.md index yet. Resume from what's already indexed.`
        : `Lint the project wiki of library/${folder} following skills/project-wiki: index complete and current, Key facts match the sources, log.md updated.`
    ).catch((e) => setError(e.message));
  const { results } = useApi<{ results: (Doc & { snippet: string })[] }>(`/api/search?q=${encodeURIComponent(q)}`, version, { results: [] });

  const dupes: Record<string, number> = {};
  for (const d of documents) dupes[dupKey(d)] = (dupes[dupKey(d)] ?? 0) + 1;
  const dupeCount = Object.values(dupes).filter((n) => n > 1).length;

  return (
    <div className="space-y-4">
      <div className="flex gap-2">
        <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={`Search inside ${documents.length} documents…`} className={input} />
        <button
          onClick={() =>
            onTidy(
              'Tidy up library/ following the pdf-organize skill conventions: fix misfiled categories, merge near-duplicate folders, ' +
                'and move exact duplicates (same name and size) into trash/ instead of deleting anything. ' +
                'Keep summary .md files next to their PDF. Then lint every project wiki (skills/project-wiki): each README index ' +
                'covers its files and no gone ones, Key facts match the sources, log.md updated. Reply with a short list of every move.'
            ).catch((e) => setError(e.message))
          }
          title="Hire an agent to fix categories and move duplicates to trash"
          className="shrink-0 flex items-center gap-1 px-3 rounded-xl bg-apricot-soft text-apricot border border-apricot-line hover:border-sun text-xs font-semibold"
        >
          <Sparkles className="w-3.5 h-3.5" /> Tidy up
        </button>
      </div>
      {dupeCount > 0 && !q.trim() && (
        <p className="text-[11px] text-apricot">
          {dupeCount} file{dupeCount > 1 ? 's are' : ' is'} filed more than once (marked ×N). Trash the extra copies or hit Tidy up.
        </p>
      )}
      {error && <p className="text-[11px] text-red-700">{error}</p>}
      {q.trim() ? (
        <ul className="space-y-2">
          {results.map((r) => (
            <li key={r.path} className="p-3 bg-card border border-line rounded-xl">
              <p className="text-xs text-ink truncate">{r.name}</p>
              <p className="text-[10px] text-faint font-mono">{r.category || '(root)'}</p>
              <p className="text-[11px] text-muted mt-1 line-clamp-3">{r.snippet}</p>
            </li>
          ))}
          {results.length === 0 && <p className="text-xs text-faint">No matches.</p>}
        </ul>
      ) : documents.length ? (
        <>
          <TreeView tree={buildTree(documents)} ops={{ dupes, onError: setError, onAsk, gaps, onIndex, ...libraryOps }} />
          <p className="text-[10px] text-faint">Hover a file to rename or move it (edit its folder path), or trash it. Trash lives in workspace/trash.</p>
        </>
      ) : (
        <p className="text-xs text-faint">Library is empty. Ask Relie to download and organize a PDF.</p>
      )}
    </div>
  );
}
