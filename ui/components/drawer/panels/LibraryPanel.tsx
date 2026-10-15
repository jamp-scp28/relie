'use client';

import React, { useRef, useState } from 'react';
import { Sparkles, Upload, FolderPlus, FolderOpen } from 'lucide-react';
import { useApi, input, postJson, uploadAll } from '../shared';
import { libraryOps, buildTree, dupKey, TreeView, type Doc } from '../docs';
import { useProjects, tagItem } from '../ProjectTag';

const tool = 'shrink-0 flex items-center gap-1 px-2.5 py-1 rounded-lg border border-line bg-card hover:bg-paper text-[11px] text-ink';

export default function LibraryPanel({ version, onTidy, onAsk }: { version: unknown; onTidy: (prompt: string) => Promise<unknown>; onAsk: (prompt: string) => Promise<unknown> }) {
  const [q, setQ] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [newFolder, setNewFolder] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const picker = useRef<HTMLInputElement>(null);
  const { documents, folders } = useApi<{ documents: Doc[]; folders: string[] }>('/api/library', version, { documents: [], folders: [] });
  const { projects, tags } = useProjects(version);
  const project = { projects, tags: tags.library, onSet: (path: string, p: string) => tagItem('library', path, p).catch((e) => setError(e.message)) };
  const { gaps } = useApi<{ gaps: Record<string, string[]> }>('/api/library/gaps', version, { gaps: {} });
  // Index button on a project folder: an agent runs the project-wiki bulk index (or a wiki check when nothing's missing)
  const onIndex = (folder: string, missing: number) =>
    onAsk(
      missing
        ? `Index library/${folder} following the project-wiki skill (Bulk index): ${missing} file${missing === 1 ? " isn't" : "s aren't"} in its README.md index yet. Resume from what's already indexed.`
        : `Lint the project wiki of library/${folder} following the project-wiki skill: index complete and current, Key facts match the sources, log.md updated.`
    ).catch((e) => setError(e.message));
  const { results } = useApi<{ results: (Doc & { snippet: string })[] }>(`/api/search?q=${encodeURIComponent(q)}`, version, { results: [] });

  // The server rescans and sends a "library" event, which refreshes this panel.
  const upload = (dir: string, files: FileList) => {
    setError(null);
    uploadAll(`/api/library/upload?dir=${encodeURIComponent(dir)}`, files, setBusy).catch((e) => {
      setBusy(null);
      setError(e.message);
    });
  };
  const reveal = (dir: string) => postJson('/api/library/reveal', { path: dir }).catch((e) => setError(e.message));

  const dupes: Record<string, number> = {};
  for (const d of documents) dupes[dupKey(d)] = (dupes[dupKey(d)] ?? 0) + 1;
  const dupeCount = Object.values(dupes).filter((n) => n > 1).length;

  return (
    <div
      className={`space-y-4 min-h-full rounded-xl ${dragging ? 'outline-2 outline-dashed outline-azure' : ''}`}
      // dropping outside any folder = the library's top level
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes('Files')) {
          e.preventDefault();
          setDragging(true);
        }
      }}
      onDragLeave={(e) => e.currentTarget === e.target && setDragging(false)}
      onDrop={(e) => {
        setDragging(false);
        if (!e.dataTransfer.files.length) return;
        e.preventDefault();
        upload('', e.dataTransfer.files);
      }}
    >
      <div className="flex gap-2">
        <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={`Search inside ${documents.length} documents…`} className={input} />
        <button
          onClick={() =>
            onTidy(
              'Tidy up library/ following the pdf-organize skill conventions: fix misfiled categories, merge near-duplicate folders, ' +
                'and move exact duplicates (same name and size) into trash/ instead of deleting anything. ' +
                'Keep summary .md files next to their PDF. Then lint every project wiki (the project-wiki skill): each README index ' +
                'covers its files and no gone ones, Key facts match the sources, log.md updated. Reply with a short list of every move.'
            ).catch((e) => setError(e.message))
          }
          title="Hire an agent to fix categories and move duplicates to trash"
          className="shrink-0 flex items-center gap-1 px-3 rounded-xl bg-apricot-soft text-apricot border border-apricot-line hover:border-sun text-xs font-semibold"
        >
          <Sparkles className="w-3.5 h-3.5" /> Tidy up
        </button>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button onClick={() => picker.current?.click()} className={tool} title="Add files to the library's top level (or drop them on a folder)">
          <Upload className="w-3.5 h-3.5 text-azure" /> Add files
        </button>
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            if (e.target.files?.length) upload('', e.target.files);
            e.target.value = '';
          }}
        />
        <button onClick={() => setNewFolder('')} className={tool}>
          <FolderPlus className="w-3.5 h-3.5 text-azure" /> New folder
        </button>
        <button onClick={() => reveal('')} className={tool} title="Open the library in Explorer">
          <FolderOpen className="w-3.5 h-3.5 text-azure" /> Open in Explorer
        </button>
      </div>
      {newFolder !== null && (
        <form
          className="flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            postJson('/api/library/folder', { path: newFolder })
              .then(() => setNewFolder(null))
              .catch((err) => setError(err.message));
          }}
        >
          <input autoFocus value={newFolder} onChange={(e) => setNewFolder(e.target.value)} placeholder="Folder path, e.g. taxes/2025" className={input} />
          <button className="shrink-0 text-xs font-semibold rounded-xl px-3 bg-sun hover:bg-sun/85 text-ink">Create</button>
          <button type="button" onClick={() => setNewFolder(null)} className="shrink-0 text-xs text-muted px-2">
            Cancel
          </button>
        </form>
      )}
      {busy && <p className="text-[11px] text-azure">{busy}</p>}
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
      ) : documents.length || folders.length ? (
        <>
          <TreeView
            tree={buildTree(documents, folders)}
            ops={{ dupes, onError: setError, onAsk, gaps, onIndex, onDropFiles: upload, onReveal: reveal, project, ...libraryOps }}
          />
          <p className="text-[10px] text-faint">
            Drop files on a folder to add them there. Hover a file to rename or move it (edit its folder path), or trash it. Trash lives in
            workspace/trash. &quot;+ project&quot; files a file or folder under a project: it shows in that project&apos;s cubicle and its agents
            are pointed to it.
          </p>
        </>
      ) : (
        <p className="text-xs text-faint">The library is empty. Drop files here, or ask Relie to download and organize a PDF.</p>
      )}
    </div>
  );
}
