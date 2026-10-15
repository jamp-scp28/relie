'use client';

import React, { useState } from 'react';
import { X, Sparkles, Loader2, FileText, Folder, FolderOpen, CornerDownLeft, Check, Pencil, Trash2, Eye } from 'lucide-react';
import { addToOmnibar } from '../bars/Omnibar';
import FileViewer from '../viewer/FileViewer';
import { postJson } from './shared';
import { ProjectTag } from './ProjectTag';

// Document trees (the Library and linked folders): folders, rows, quick asks, the viewer.
export type Doc = { path: string; name: string; category: string; pages?: number | null; size: number; summary?: string | null };
export type Tree = { docs: Doc[]; dirs: Record<string, Tree> };

/** `folders`: every folder path, so empty ones show up too. */
export function buildTree(docs: Doc[], folders: string[] = []): Tree {
  const root: Tree = { docs: [], dirs: {} };
  for (const f of folders) {
    let node = root;
    for (const part of f.split('/').filter(Boolean)) node = node.dirs[part] ??= { docs: [], dirs: {} };
  }
  for (const d of docs) {
    let node = root;
    for (const part of d.category.split('/').filter(Boolean)) node = node.dirs[part] ??= { docs: [], dirs: {} };
    node.docs.push(d);
  }
  return root;
}

export const countDocs = (t: Tree): number => t.docs.length + Object.values(t.dirs).reduce((n, c) => n + countDocs(c), 0);

// Same file name + same size = almost certainly the same PDF filed twice.
export const dupKey = (d: Doc) => `${d.name.toLowerCase()}|${d.size}`;


// Where the files live: the library, or a linked folder (@name). `prefix` is shown before the editable path.
export type DocOps = {
  dupes: Record<string, number>;
  onError: (e: string | null) => void;
  prefix: string;
  move: (from: string, to: string) => Promise<unknown>;
  trash: (path: string) => Promise<unknown>;
  // how a prompt names the file, e.g. `the file "x.pdf" in @school` (the @mention gives the agent that folder)
  refOf: (d: Doc) => string;
  // hires an agent with the prompt and opens it
  onAsk: (prompt: string) => Promise<unknown>;
  // open every folder (while filtering, so matches are visible)
  expand?: boolean;
  // where the viewer loads the file from
  fileUrl: (d: Doc) => string;
  // Library projects: files missing from each top-level folder's README index, and the button that fixes it
  gaps?: Record<string, string[]>;
  onIndex?: (folder: string, missing: number) => void;
  // Library only: files dropped on a folder are uploaded into it; Open shows the folder in Explorer
  onDropFiles?: (dir: string, files: FileList) => void;
  onReveal?: (dir: string) => void;
  // Library only: file a file or folder under a project (tags: path → project)
  project?: { projects: string[]; tags: Record<string, string>; onSet: (path: string, project: string) => void };
};

export const libraryOps = {
  prefix: 'library/',
  fileUrl: (d: Doc) => `/api/library/file?path=${encodeURIComponent(d.path)}`,
  refOf: (d: Doc) => `the workspace file "library/${d.path}"`,
  move: (from: string, to: string) => postJson('/api/library/move', { from, to }), trash: (path: string) => postJson('/api/library/trash', { path }) };

export function TreeView({ tree, ops, depth = 0, base = '' }: { tree: Tree; ops: DocOps; depth?: number; base?: string }) {
  return (
    <ul className="space-y-0.5">
      {Object.entries(tree.dirs).map(([name, sub]) => {
        // a top-level Library folder is a project; its README index may be missing files (copied in by hand)
        const missing = depth === 0 ? (ops.gaps?.[name]?.length ?? 0) : 0;
        const dir = base ? `${base}/${name}` : name;
        return (
        <li
          key={name}
          onDragOver={ops.onDropFiles && ((e) => e.preventDefault())}
          onDrop={
            ops.onDropFiles &&
            ((e) => {
              if (!e.dataTransfer.files.length) return;
              e.preventDefault();
              e.stopPropagation(); // the innermost folder wins, not the panel
              ops.onDropFiles?.(dir, e.dataTransfer.files);
            })
          }
        >
          {/* native <details> = collapsible folder, no state needed */}
          <details open={ops.expand || undefined}>
            <summary className="group/f cursor-pointer list-none flex items-center gap-1.5 py-1 text-xs text-ink hover:text-azure">
              <Folder className="w-3.5 h-3.5 text-azure" />
              <span>{name}</span>
              <span className="text-faint font-mono">{countDocs(sub)}</span>
              {ops.project && <ProjectTag value={ops.project.tags[dir]} projects={ops.project.projects} onSet={(p) => ops.project?.onSet(dir, p)} />}
              {missing > 0 && (
                <span className="text-[9px] font-semibold px-1 rounded bg-apricot-soft text-apricot border border-apricot-line" title={ops.gaps?.[name]?.join('\n')}>
                  {missing} not indexed
                </span>
              )}
              {depth === 0 && ops.onIndex && (
                <button
                  onClick={(e) => {
                    e.preventDefault(); // don't toggle the folder
                    ops.onIndex?.(name, missing);
                  }}
                  title={missing ? `An agent adds the ${missing} missing files to ${name}/README.md` : `An agent checks ${name}'s wiki (index, facts, log)`}
                  className={`ml-auto shrink-0 flex items-center gap-1 px-1.5 py-0.5 rounded text-[10px] ${
                    missing ? 'text-apricot hover:bg-apricot-soft' : 'text-muted opacity-0 group-hover/f:opacity-100 hover:bg-azure-soft'
                  }`}
                >
                  <Sparkles className="w-3 h-3" /> {missing ? 'Index' : 'Check wiki'}
                </button>
              )}
              {ops.onReveal && (
                <button
                  onClick={(e) => {
                    e.preventDefault();
                    ops.onReveal?.(dir);
                  }}
                  title={`Open library/${dir} in Explorer`}
                  className={`${depth === 0 && ops.onIndex ? '' : 'ml-auto'} shrink-0 flex items-center gap-1 px-1.5 py-0.5 rounded text-[10px] text-muted opacity-0 group-hover/f:opacity-100 hover:bg-azure-soft`}
                >
                  <FolderOpen className="w-3 h-3" /> Open
                </button>
              )}
            </summary>
            <div className="pl-4 border-l border-line ml-1.5">
              <TreeView tree={sub} ops={ops} depth={depth + 1} base={dir} />
            </div>
          </details>
        </li>
        );
      })}
      {tree.docs.map((d) => (
        <DocRow key={d.path} d={d} ops={ops} />
      ))}
    </ul>
  );
}

// One-click asks about a file. {f} becomes the file reference.
const QUICK_ASKS = [
  { label: 'Summarize', prompt: 'Summarize {f} in a few clear bullet points.' },
  { label: 'Dates & deliverables', prompt: 'From {f}, list what has to be delivered, the requirements, and every date or deadline.' },
  { label: 'Explain', prompt: 'Explain {f} in simple terms: what it is and what I need to know.' },
  { label: 'Make a plan', prompt: 'Read {f} and make a step-by-step plan to do what it asks.' },
];

// Ask an agent about one file: quick actions, your own question, or drop the reference into the task bar.
function AskBox({ d, ops, onDone }: { d: Doc; ops: DocOps; onDone: () => void }) {
  const [q, setQ] = useState('');
  const [busy, setBusy] = useState(false);
  const ref = ops.refOf(d);
  const send = (prompt: string) => {
    setBusy(true);
    ops.onError(null);
    ops
      .onAsk(prompt)
      .then(onDone)
      .catch((e) => ops.onError(e.message))
      .finally(() => setBusy(false));
  };
  return (
    <div className="my-1 p-2 rounded-lg bg-card border border-apricot-line space-y-2">
      <div className="flex items-center gap-1.5">
        <Sparkles className="w-3 h-3 text-apricot shrink-0" />
        <span className="text-[10px] font-mono text-muted truncate flex-1" title={`${ops.prefix}${d.path}`}>
          {ops.prefix}
          {d.path}
        </span>
        <button onClick={onDone} title="Close" className="p-0.5 rounded text-muted hover:text-ink">
          <X className="w-3 h-3" />
        </button>
      </div>
      <div className="flex flex-wrap gap-1">
        {QUICK_ASKS.map((a) => (
          <button
            key={a.label}
            disabled={busy}
            onClick={() => send(a.prompt.replace('{f}', ref))}
            className="text-[10px] px-2 py-0.5 rounded-full bg-apricot-soft text-apricot border border-apricot-line hover:border-sun disabled:opacity-40"
          >
            {a.label}
          </button>
        ))}
      </div>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (q.trim()) send(`${q.trim()}\n\nFile: ${ref}.`);
        }}
        className="flex items-center gap-1.5"
      >
        <input
          autoFocus
          value={q}
          onChange={(e) => setQ(e.target.value)}
          onKeyDown={(e) => e.key === 'Escape' && onDone()}
          placeholder="Ask anything about this file…"
          className="flex-1 min-w-0 bg-paper/50 border border-line rounded-md px-2 py-1 text-[11px] text-ink placeholder-faint focus:outline-none focus:border-azure"
        />
        <button disabled={busy || !q.trim()} title="Hire an agent" className="p-1 rounded-md text-apricot hover:bg-apricot-soft disabled:opacity-40">
          {busy ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <CornerDownLeft className="w-3.5 h-3.5" />}
        </button>
      </form>
      <button
        onClick={() => {
          addToOmnibar(ref);
          onDone();
        }}
        title="Put the reference in the task bar, to write a longer task or combine several files"
        className="text-[10px] text-azure hover:underline"
      >
        Add to task bar instead
      </button>
    </div>
  );
}

// One document: name, pages, duplicate badge; hover to ask AI about it, rename/move (edit the full path) or trash.
export function DocRow({ d, ops }: { d: Doc; ops: DocOps }) {
  const [editing, setEditing] = useState(false);
  const [asking, setAsking] = useState(false);
  const [viewing, setViewing] = useState(false);
  const [to, setTo] = useState(d.path);
  const copies = ops.dupes[dupKey(d)] ?? 1;

  const run = (p: Promise<unknown>) => {
    ops.onError(null);
    p.then(() => setEditing(false)).catch((e) => ops.onError(e.message));
  };

  if (asking) {
    return (
      <li>
        <AskBox d={d} ops={ops} onDone={() => setAsking(false)} />
      </li>
    );
  }

  if (editing) {
    return (
      <li className="py-1">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (to.trim() && to.trim() !== d.path) run(ops.move(d.path, to.trim()));
            else setEditing(false);
          }}
          className="flex items-center gap-1.5"
        >
          <span className="text-[10px] font-mono text-faint">{ops.prefix}</span>
          <input
            autoFocus
            value={to}
            onChange={(e) => setTo(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && setEditing(false)}
            title="Rename, or change the folder part to move it (e.g. docs/guide.pdf)"
            className="flex-1 min-w-0 bg-card border border-azure-line rounded-md px-2 py-1 text-[11px] font-mono text-ink focus:outline-none focus:border-azure"
          />
          <button className="p-1 rounded-md text-azure hover:bg-azure-soft" title="Save">
            <Check className="w-3.5 h-3.5" />
          </button>
        </form>
      </li>
    );
  }

  const row = (
    <>
      <FileText className={`w-3.5 h-3.5 shrink-0 ${d.summary ? 'text-azure' : 'text-faint'}`} />
      <span className="truncate">{d.name}</span>
      {copies > 1 && (
        <span className="shrink-0 text-[9px] font-semibold px-1 rounded bg-apricot-soft text-apricot border border-apricot-line" title="Same name and size elsewhere in the library">
          ×{copies}
        </span>
      )}
      {ops.project && <ProjectTag value={ops.project.tags[d.path]} projects={ops.project.projects} onSet={(p) => ops.project?.onSet(d.path, p)} />}
      {d.pages && <span className="ml-auto text-faint font-mono shrink-0">{d.pages}p</span>}
      <span className={`flex gap-0.5 shrink-0 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition ${d.pages ? '' : 'ml-auto'}`}>
        <button
          onClick={(e) => {
            e.preventDefault();
            setViewing(true);
          }}
          title="View"
          className="p-0.5 rounded text-muted hover:text-azure hover:bg-azure-soft"
        >
          <Eye className="w-3 h-3" />
        </button>
        <button
          onClick={(e) => {
            e.preventDefault();
            setAsking(true);
          }}
          title="Ask AI about this file"
          className="p-0.5 rounded text-muted hover:text-apricot hover:bg-apricot-soft"
        >
          <Sparkles className="w-3 h-3" />
        </button>
        <button
          onClick={(e) => {
            e.preventDefault();
            setTo(d.path);
            setEditing(true);
          }}
          title="Rename / move"
          className="p-0.5 rounded text-muted hover:text-azure hover:bg-azure-soft"
        >
          <Pencil className="w-3 h-3" />
        </button>
        <button
          onClick={(e) => {
            e.preventDefault();
            run(ops.trash(d.path));
          }}
          title="Move to trash (workspace/trash, recoverable)"
          className="p-0.5 rounded text-muted hover:text-red-700 hover:bg-red-100"
        >
          <Trash2 className="w-3 h-3" />
        </button>
      </span>
    </>
  );

  return (
    <li className="group text-xs text-muted" title={`${ops.prefix}${d.path}`}>
      {viewing && <FileViewer url={ops.fileUrl(d)} name={d.name} onClose={() => setViewing(false)} />}
      {d.summary ? (
        <details>
          <summary className="cursor-pointer list-none flex items-center gap-1.5 py-1 hover:text-azure">{row}</summary>
          <div className="ml-5 mb-2 p-2 rounded-lg bg-card border border-line text-[11px] text-ink whitespace-pre-wrap select-text">{d.summary}</div>
        </details>
      ) : (
        <div className="flex items-center gap-1.5 py-1">{row}</div>
      )}
    </li>
  );
}
