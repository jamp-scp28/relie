'use client';

import React, { useEffect, useMemo, useState } from 'react';
import { Sparkles, Loader2, Link2, ChevronDown, ChevronRight, Search, X, Archive, Map as MapIcon, Landmark } from 'lucide-react';
import { useApi, input, postJson } from '../shared';
import { buildTree, TreeView, type Doc, type DocOps } from '../docs';
import { ProjectTag, useProjects, tagItem } from '../ProjectTag';

// mapped: has a code map (workspace/maps/<name>/CODEMAP.md, refreshed before every agent that gets the repo).
// architecture: the repo has an ARCHITECTURE.md at its root.
type Link = { name: string; path: string; createdAt: string; mapped?: boolean; architecture?: boolean };
type Built = { files: number; parsed: number; symbols: number; tokens: number; ms: number };

// Outside folders (repos...) an agent may use when its prompt mentions @name.
export default function LinksPanel({ version, onAsk }: { version: unknown; onAsk: (prompt: string) => Promise<unknown> }) {
  const [name, setName] = useState('');
  const [path, setPath] = useState('');
  // "each": link every subfolder of `path` as its own @link (a folder full of repos), named after each folder.
  const [each, setEach] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [search, setSearch] = useState('');
  const [showArchived, setShowArchived] = useState(false);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [error, setError] = useState<string | null>(null);
  const { links } = useApi<{ links: Link[] }>('/api/links', version, { links: [] });
  const { projects, metaByName, tags } = useProjects(version);
  const { services } = useApi<{ services: { server: string; alias: string }[] }>('/api/services', version, { services: [] });

  const isArchivedProject = (proj?: string) => (proj ? !!metaByName[proj.toLowerCase()]?.archived : false);
  const categoryOfProject = (proj?: string) => (proj ? metaByName[proj.toLowerCase()]?.category ?? '' : '');

  const archivedLinkCount = useMemo(
    () => links.filter((l) => isArchivedProject(tags.link[l.name])).length,
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [links, tags.link, metaByName]
  );

  const groupedLinks = useMemo(() => {
    const q = search.trim().toLowerCase();
    const visible = links.filter((l) => {
      const proj = tags.link[l.name];
      if (!showArchived && isArchivedProject(proj)) return false;
      if (!q) return true;
      const cat = categoryOfProject(proj);
      return (
        l.name.toLowerCase().includes(q) ||
        l.path.toLowerCase().includes(q) ||
        (proj ?? '').toLowerCase().includes(q) ||
        cat.toLowerCase().includes(q)
      );
    });
    const sorted = [...visible].sort(
      (a, b) => (tags.link[a.name] ?? '\uffff').localeCompare(tags.link[b.name] ?? '\uffff') || a.name.localeCompare(b.name)
    );
    const map = new Map<string, Link[]>();
    for (const l of sorted) {
      const proj = tags.link[l.name] ?? 'No project';
      const arr = map.get(proj) ?? [];
      arr.push(l);
      map.set(proj, arr);
    }
    return Array.from(map.entries());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [links, tags.link, metaByName, search, showArchived]);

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
          setNotice(null);
          if (each) {
            if (!path.trim()) return;
            setError(null);
            postJson('/api/links/each', { path })
              .then(({ added, skipped }: { added: Link[]; skipped: { path: string; reason: string }[] }) => {
                const linked = added.length ? `Linked ${added.length}: ${added.map((l) => '@' + l.name).join(', ')}.` : 'Nothing new to link.';
                setNotice(skipped.length ? `${linked} Skipped ${skipped.length} (${skipped.map((x) => x.reason).join('; ')}).` : linked);
                setPath('');
              })
              .catch((err) => setError(err.message));
            return;
          }
          if (!name.trim() || !path.trim()) return;
          call(fetch('/api/links', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ name, path }) }));
          setName('');
          setPath('');
        }}
        className="space-y-2"
      >
        <div className="flex gap-2">
          {!each && (
            <>
              <span className="flex items-center text-xs font-mono text-azure">@</span>
              <input value={name} onChange={(e) => setName(e.target.value)} placeholder="name, e.g. my-app" className={`${input} max-w-[40%] font-mono`} />
            </>
          )}
          <input
            value={path}
            onChange={(e) => setPath(e.target.value)}
            placeholder={each ? 'C:\\Users\\you\\source\\repos' : 'C:\\Users\\you\\source\\repos\\my-app'}
            className={`${input} font-mono`}
          />
        </div>
        <label className="flex items-center gap-2 text-[11px] text-muted cursor-pointer select-none">
          <input type="checkbox" checked={each} onChange={(e) => setEach(e.target.checked)} className="accent-azure" />
          Link each subfolder separately (named after the folder; ones already linked are skipped)
        </label>
        <button
          disabled={!path.trim() || (!each && !name.trim())}
          className="w-full py-2 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-semibold"
        >
          {each ? 'Link each subfolder' : 'Link folder'}
        </button>
      </form>
      {error && <p className="text-[11px] text-red-700">{error}</p>}
      {notice && <p className="text-[11px] text-emerald-700">{notice}</p>}

      {links.length > 0 && (
        <div className="flex items-center gap-2">
          <div className="relative flex-1">
            <Search className="w-3.5 h-3.5 text-muted absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search @links, paths, or projects…"
              className={`${input} pl-8 pr-7`}
            />
            {search && (
              <button
                type="button"
                onClick={() => setSearch('')}
                className="cursor-pointer absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-ink"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            )}
          </div>
          {archivedLinkCount > 0 && (
            <button
              type="button"
              onClick={() => setShowArchived((v) => !v)}
              title="Toggle links belonging to archived projects"
              className={`cursor-pointer px-2.5 py-1.5 rounded-xl border text-xs font-mono inline-flex items-center gap-1 transition ${
                showArchived ? 'bg-azure-soft text-azure border-azure-line' : 'bg-card text-muted border-line hover:text-ink'
              }`}
            >
              <Archive className="w-3.5 h-3.5" /> {archivedLinkCount}
            </button>
          )}
        </div>
      )}

      <div className="space-y-2.5">
        {groupedLinks.map(([projName, group]) => {
          const isCollapsed = !!collapsed[projName] && !search.trim();
          const cat = projName !== 'No project' ? categoryOfProject(projName) : '';
          const arch = projName !== 'No project' && isArchivedProject(projName);
          return (
            <div key={projName} className="space-y-1.5">
              <button
                type="button"
                onClick={() => setCollapsed((prev) => ({ ...prev, [projName]: !prev[projName] }))}
                className="w-full cursor-pointer pt-1 flex items-center justify-between gap-2 text-left group/hdr"
              >
                <div className="flex items-center gap-1.5 min-w-0">
                  {isCollapsed ? (
                    <ChevronRight className="w-3.5 h-3.5 text-muted" />
                  ) : (
                    <ChevronDown className="w-3.5 h-3.5 text-muted" />
                  )}
                  <span className="text-[10px] font-semibold uppercase tracking-wider text-muted group-hover/hdr:text-ink truncate">
                    {projName}
                  </span>
                  {cat && (
                    <span className="text-[9px] font-mono px-1.5 py-0.2 rounded-full bg-apricot-soft/70 text-apricot border border-apricot-line">
                      {cat}
                    </span>
                  )}
                  {arch && (
                    <span className="text-[9px] font-mono px-1.5 py-0.2 rounded bg-paper border border-line text-muted">
                      archived
                    </span>
                  )}
                  <span className="text-[10px] font-mono text-faint">({group.length})</span>
                </div>
              </button>
              {!isCollapsed && (
                <ul className="space-y-2">
                  {group.map((l) => (
                    <LinkedFolderItem
                      key={l.name}
                      link={l}
                      project={tags.link[l.name]}
                      projects={projects}
                      onTag={(p) => tagItem('link', l.name, p).catch((e) => setError(e.message))}
                      version={version}
                      onAsk={onAsk}
                      onUnlink={() => call(fetch(`/api/links/${encodeURIComponent(l.name)}`, { method: 'DELETE' }))}
                      onError={setError}
                    />
                  ))}
                </ul>
              )}
            </div>
          );
        })}
        {links.length === 0 && <p className="text-xs text-faint">No linked folders yet.</p>}
        {links.length > 0 && groupedLinks.length === 0 && (
          <p className="text-xs text-faint">No linked folders match your filter.</p>
        )}
      </div>

      <div className="pt-3 border-t border-line space-y-2">
        <h4 className="text-xs font-semibold text-ink">Connected services</h4>
        <p className="text-[11px] text-muted leading-relaxed">
          Agents can use these only when the prompt mentions them, e.g. <span className="font-mono text-azure">@atlassian create a ticket for…</span> or{' '}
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
  const [mapping, setMapping] = useState(false);
  const [mapNote, setMapNote] = useState<string | null>(null);
  const base = `/api/links/${encodeURIComponent(link.name)}`;

  // Map: builds the code map now (no agent, no tokens). From then on the server refreshes it before each agent.
  const buildMap = () => {
    setMapping(true);
    setMapNote(null);
    postJson(`${base}/map`, { force: true })
      .then(({ built }: { built: Built }) =>
        setMapNote(
          `Mapped ${built.files} files, ${built.symbols} definitions → maps/${link.name}/CODEMAP.md (~${built.tokens} tokens, ${built.ms} ms). Agents on @${link.name} get it, refreshed before each one starts.`
        )
      )
      .catch((err: Error) => onError(err.message))
      .finally(() => setMapping(false));
  };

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
              if (!mapping) buildMap();
            }}
            title={
              link.mapped
                ? 'Rebuild the code map from scratch (it is already refreshed automatically before each agent)'
                : 'Build a code map (key definitions + line numbers) that agents on this repo read first. No agent, no tokens; kept fresh automatically'
            }
            className={`shrink-0 flex items-center gap-1 text-[10px] px-2 py-1 rounded-md border hover:text-azure hover:border-azure-line hover:bg-azure-soft ${
              link.mapped ? 'border-azure-line text-azure' : 'border-line text-muted'
            }`}
          >
            {mapping ? <Loader2 className="w-3 h-3 animate-spin" /> : <MapIcon className="w-3 h-3" />} {link.mapped ? 'Remap' : 'Map'}
          </button>
          {link.mapped && !link.architecture && (
            <button
              onClick={(e) => {
                e.preventDefault();
                onAsk(
                  `@${link.name} Write ARCHITECTURE.md at the root of this repo following the codemap skill (Write ARCHITECTURE.md), starting from its code map maps/${link.name}/CODEMAP.md.`
                ).catch((err: Error) => onError(err.message));
              }}
              title="An agent writes ARCHITECTURE.md in the repo: what the parts are and how they fit (the code map can't say why)"
              className="shrink-0 flex items-center gap-1 text-[10px] px-2 py-1 rounded-md border border-line text-muted hover:text-apricot hover:border-apricot-line hover:bg-apricot-soft"
            >
              <Landmark className="w-3 h-3" /> Architecture
            </button>
          )}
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
      {mapNote && <p className="px-3 pb-2 text-[10px] text-emerald-700">{mapNote}</p>}
    </li>
  );
}
