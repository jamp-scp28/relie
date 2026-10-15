'use client';

import React, { useEffect, useState } from 'react';
import { Sparkles, Loader2, Link2 } from 'lucide-react';
import { useApi, input, postJson } from '../shared';
import { buildTree, TreeView, type Doc, type DocOps } from '../docs';
import { ProjectTag, useProjects, tagItem } from '../ProjectTag';

type Link = { name: string; path: string; createdAt: string };

// Outside folders (repos...) an agent may use when its prompt mentions @name.
export default function LinksPanel({ version, onAsk }: { version: unknown; onAsk: (prompt: string) => Promise<unknown> }) {
  const [name, setName] = useState('');
  const [path, setPath] = useState('');
  const [error, setError] = useState<string | null>(null);
  const { links } = useApi<{ links: Link[] }>('/api/links', version, { links: [] });
  const { projects, tags } = useProjects(version);
  // grouped by project (unfiled last), so a project's folders sit together
  const sorted = [...links].sort((a, b) => (tags.link[a.name] ?? '￿').localeCompare(tags.link[b.name] ?? '￿') || a.name.localeCompare(b.name));
  const { services } = useApi<{ services: { server: string; alias: string }[] }>('/api/services', version, { services: [] });

  const call = (p: Promise<Response>) => {
    setError(null);
    p.then(async (r) => {
      if (!r.ok) setError((await r.text()) || `HTTP ${r.status}`);
    }).catch((e) => setError(e.message));
  };

  return (
    <div className="space-y-4">
      <p className="text-xs text-muted leading-relaxed">
        Link a folder that lives outside the workspace, like a GitHub repo. Mention <span className="font-mono text-azure">@name</span> in a prompt
        and only that agent can read and edit it (it keeps access for its follow-up orders). Everything else stays off-limits.
      </p>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!name.trim() || !path.trim()) return;
          call(fetch('/api/links', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ name, path }) }));
          setName('');
          setPath('');
        }}
        className="space-y-2"
      >
        <div className="flex gap-2">
          <span className="flex items-center text-xs font-mono text-azure">@</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="name, e.g. my-app" className={`${input} max-w-[40%] font-mono`} />
          <input value={path} onChange={(e) => setPath(e.target.value)} placeholder="C:\Users\you\source\repos\my-app" className={`${input} font-mono`} />
        </div>
        <button disabled={!name.trim() || !path.trim()} className="w-full py-2 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-semibold">
          Link folder
        </button>
      </form>
      {error && <p className="text-[11px] text-red-700">{error}</p>}
      <ul className="space-y-2">
        {sorted.map((l, i) => (
          <React.Fragment key={l.name}>
          {tags.link[l.name] !== tags.link[sorted[i - 1]?.name] && (
            <li className="pt-1 text-[10px] font-semibold uppercase tracking-wider text-muted">{tags.link[l.name] ?? 'No project'}</li>
          )}
          <LinkedFolderItem
            link={l}
            project={tags.link[l.name]}
            projects={projects}
            onTag={(p) => tagItem('link', l.name, p).catch((e) => setError(e.message))}
            version={version}
            onAsk={onAsk}
            onUnlink={() => call(fetch(`/api/links/${encodeURIComponent(l.name)}`, { method: 'DELETE' }))}
            onError={setError}
          />
          </React.Fragment>
        ))}
        {links.length === 0 && <p className="text-xs text-faint">No linked folders yet.</p>}
      </ul>

      <div className="pt-3 border-t border-line space-y-2">
        <h4 className="text-xs font-semibold text-ink">Connected services</h4>
        <p className="text-[11px] text-muted leading-relaxed">
          Agents can use these only when the prompt mentions them, e.g. <span className="font-mono text-azure">@jira create a ticket for…</span> or{' '}
          <span className="font-mono text-azure">@calendar what&apos;s next?</span>. Click one to copy its mention.
        </p>
        <div className="flex flex-wrap gap-1.5">
          {services.map((sv) => (
            <button
              key={sv.server}
              onClick={() => navigator.clipboard?.writeText(`@${sv.alias} `)}
              title={`MCP server: ${sv.server}`}
              className="text-[11px] font-mono px-2 py-0.5 rounded-full bg-azure-soft text-azure border border-azure-line hover:border-azure"
            >
              @{sv.alias}
            </button>
          ))}
          {services.length === 0 && <p className="text-[11px] text-faint">None found (the server lists them a few seconds after it starts).</p>}
        </div>
        <p className="text-[10px] text-faint">Connect new ones in Claude Code (/mcp), then restart the Relie server.</p>
      </div>
    </div>
  );
}

type LinkFiles = { files: Doc[]; truncated: boolean };

// One linked folder. Opening it lists its files (loaded only then: repos can be big) with the Library's
// rename / move / trash, all kept inside that folder by the server.
function LinkedFolderItem({
  link,
  project,
  projects,
  onTag,
  version,
  onAsk,
  onUnlink,
  onError,
}: {
  link: Link;
  project?: string;
  projects: string[];
  onTag: (project: string) => void;
  version: unknown;
  onAsk: (prompt: string) => Promise<unknown>;
  onUnlink: () => void;
  onError: (e: string | null) => void;
}) {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState('');
  const [data, setData] = useState<LinkFiles | null>(null);
  const base = `/api/links/${encodeURIComponent(link.name)}`;

  useEffect(() => {
    if (!open) return;
    const ctrl = new AbortController();
    fetch(`${base}/files`, { signal: ctrl.signal })
      .then(async (r) => {
        if (!r.ok) throw new Error((await r.text()) || `HTTP ${r.status}`);
        return r.json();
      })
      .then(setData)
      .catch((e) => e.name !== 'AbortError' && onError(e.message));
    return () => ctrl.abort();
    // onError is a state setter from the parent: stable
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, base, version]);

  const needle = q.trim().toLowerCase();
  const files = (data?.files ?? []).filter((f) => !needle || f.path.toLowerCase().includes(needle));
  const ops: DocOps = {
    dupes: {},
    onError,
    prefix: `@${link.name}/`,
    refOf: (d) => `the file "${d.path}" in @${link.name}`,
    onAsk,
    expand: !!needle,
    move: (from, to) => postJson(`${base}/move`, { from, to }),
    trash: (path) => postJson(`${base}/trash`, { path }),
    fileUrl: (d) => `${base}/file?path=${encodeURIComponent(d.path)}`,
  };

  return (
    <li className="bg-card border border-line rounded-xl">
      <details onToggle={(e) => setOpen(e.currentTarget.open)}>
        <summary className="group cursor-pointer list-none flex items-center gap-2 p-3 hover:bg-azure-soft/40 rounded-xl">
          <Link2 className="w-3.5 h-3.5 text-azure shrink-0" />
          <div className="min-w-0 flex-1">
            <p className="text-xs font-mono text-azure">@{link.name}</p>
            <p className="text-[10px] font-mono text-faint truncate" title={link.path}>
              {link.path}
            </p>
          </div>
          <ProjectTag value={project} projects={projects} onSet={onTag} />
          <button
            onClick={(e) => {
              e.preventDefault();
              onAsk(
                `@${link.name} Create or update an index of this linked folder following the project-wiki skill (Bulk index, linked folder: write INDEX.md and log.md at its root; leave any README alone). Resume from what INDEX.md already lists.`
              ).catch((err: Error) => onError(err.message));
            }}
            title="An agent writes INDEX.md: one line per file, so later agents find things fast"
            className="shrink-0 flex items-center gap-1 text-[10px] px-2 py-1 rounded-md border border-line text-muted hover:text-apricot hover:border-apricot-line hover:bg-apricot-soft"
          >
            <Sparkles className="w-3 h-3" /> Index
          </button>
          <button
            onClick={(e) => {
              e.preventDefault();
              onUnlink();
            }}
            title="Unlink (the folder itself is not touched)"
            className="shrink-0 text-[10px] px-2 py-1 rounded-md border border-line text-muted hover:text-red-700 hover:border-red-200 hover:bg-red-50"
          >
            Unlink
          </button>
        </summary>
        {open && (
          <div className="px-3 pb-3 pt-2 space-y-2 border-t border-line">
            {data === null ? (
              <p className="text-[11px] text-faint flex items-center gap-1.5">
                <Loader2 className="w-3 h-3 animate-spin" /> Loading files…
              </p>
            ) : (
              <>
                <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={`Filter ${data.files.length} files…`} className={input} />
                {files.length ? <TreeView tree={buildTree(files)} ops={ops} /> : <p className="text-xs text-faint">{needle ? 'No files match.' : 'This folder is empty.'}</p>}
                {data.truncated && <p className="text-[10px] text-apricot">Showing the first 500 files. Dependency and build folders are skipped.</p>}
                <p className="text-[10px] text-faint">
                  Hover a file to rename or move it within @{link.name} (edit its path), or trash it. Trash lives in workspace/trash.
                </p>
              </>
            )}
          </div>
        )}
      </details>
    </li>
  );
}
