'use client';

import React, { useMemo, useState } from 'react';
import {
  AlertCircle,
  Brain,
  Check,
  Globe,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { useApi, input, postJson } from '../shared';
import { useProjects } from '../ProjectTag';

export const MEMORIES_MAX_CHARS = 2400;

export type MemoryKind = 'preference' | 'gotcha' | 'fact' | 'user' | 'memory' | string;

export interface Memory {
  id: number | string;
  key: string;
  content: string;
  kind: MemoryKind;
  project: string | null;
  sourceSession: string | null;
  createdAt?: string | null;
  updatedAt?: string | null;
}

export type MemoryEntry = Memory;

type RawMemoryEntry = Partial<Memory> & {
  text?: string;
  body?: string;
  category?: string;
  scope?: string;
  source?: string;
  source_session?: string;
  created_at?: string;
  updated_at?: string;
};

type MemoriesResponse =
  | { memories?: RawMemoryEntry[]; promptChars?: number }
  | RawMemoryEntry[];

const DEFAULT_KINDS: { id: string; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'preference', label: 'Preference' },
  { id: 'gotcha', label: 'Gotcha' },
  { id: 'fact', label: 'Fact' },
  { id: 'user', label: 'User' },
];

const EDITABLE_KINDS: { id: string; label: string }[] = [
  { id: 'preference', label: 'Preference' },
  { id: 'gotcha', label: 'Gotcha' },
  { id: 'fact', label: 'Fact' },
  { id: 'user', label: 'User' },
  { id: 'memory', label: 'Memory' },
];

function normalizeMemory(raw: RawMemoryEntry, index: number): Memory {
  const project = typeof raw.project === 'string' && raw.project.trim() ? raw.project.trim() : null;
  const sourceSessionRaw = raw.sourceSession ?? raw.source_session ?? raw.source ?? null;
  const sourceSession =
    typeof sourceSessionRaw === 'string' && sourceSessionRaw.trim() ? sourceSessionRaw.trim() : null;

  return {
    id: raw.id ?? `mem-${index}`,
    key: (raw.key ?? '').trim(),
    content: raw.content ?? raw.text ?? raw.body ?? '',
    kind: (raw.kind ?? raw.category ?? raw.scope ?? 'memory').trim() || 'memory',
    project,
    sourceSession,
    createdAt: raw.createdAt ?? raw.created_at ?? null,
    updatedAt: raw.updatedAt ?? raw.updated_at ?? null,
  };
}

function estimatePromptChars(memories: Memory[]): number {
  if (memories.length === 0) return 0;
  const header = 'Persistent memories (use memory_save / memory_delete to keep current):';
  let total = header.length;
  for (const m of memories) {
    const scope = m.project ? `|${m.project}` : '';
    const cleanContent = m.content.trim().replace(/\s+/g, ' ');
    const keyPart = m.key || String(m.id);
    total += `\n- [${m.kind || 'memory'}${scope}] ${keyPart}: ${cleanContent}`.length;
  }
  return total;
}

function formatDate(iso?: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export default function MemoriesPanel({
  version,
  onAsk,
}: {
  version?: unknown;
  onAsk?: (prompt: string) => Promise<unknown> | void;
}) {
  const [rev, setRev] = useState(0);
  const [query, setQuery] = useState('');
  const [kindFilter, setKindFilter] = useState<string>('all');
  const [scopeFilter, setScopeFilter] = useState<string>('all');

  const rawData = useApi<MemoriesResponse>(
    '/api/memories',
    `${version ?? ''}-${rev}`,
    { memories: [] }
  );

  const { projects: knownProjects } = useProjects(version);

  const memories = useMemo(() => {
    const list = Array.isArray(rawData) ? rawData : rawData?.memories ?? [];
    return list
      .map(normalizeMemory)
      .filter((m) => m.content.trim().length > 0);
  }, [rawData]);

  const promptChars = useMemo(() => {
    if (!Array.isArray(rawData) && typeof rawData?.promptChars === 'number') {
      return rawData.promptChars;
    }
    return estimatePromptChars(memories);
  }, [rawData, memories]);

  // + Remember form state
  const [showRemember, setShowRemember] = useState(false);
  const [newKey, setNewKey] = useState('');
  const [newContent, setNewContent] = useState('');
  const [newKind, setNewKind] = useState<string>('preference');
  const [newProject, setNewProject] = useState('');
  const [savingNew, setSavingNew] = useState(false);

  // Edit / action state
  const [editingId, setEditingId] = useState<string | number | null>(null);
  const [editKey, setEditKey] = useState('');
  const [editContent, setEditContent] = useState('');
  const [editKind, setEditKind] = useState<string>('memory');
  const [editProject, setEditProject] = useState('');
  const [busyId, setBusyId] = useState<string | number | null>(null);
  const [error, setError] = useState<string | null>(null);

  const availableProjects = useMemo(() => {
    const seen = new Map<string, string>();
    for (const p of knownProjects) {
      const trimmed = p.trim();
      if (trimmed && !seen.has(trimmed.toLowerCase())) {
        seen.set(trimmed.toLowerCase(), trimmed);
      }
    }
    for (const m of memories) {
      if (m.project) {
        const lower = m.project.toLowerCase();
        if (!seen.has(lower)) {
          seen.set(lower, m.project);
        }
      }
    }
    return Array.from(seen.values()).sort((a, b) => a.localeCompare(b));
  }, [knownProjects, memories]);

  const kinds = useMemo(() => {
    const seen = new Set(DEFAULT_KINDS.map((k) => k.id));
    const extras: { id: string; label: string }[] = [];
    for (const m of memories) {
      const k = (m.kind || 'memory').toLowerCase();
      if (!seen.has(k)) {
        seen.add(k);
        extras.push({ id: k, label: k.charAt(0).toUpperCase() + k.slice(1) });
      }
    }
    return [...DEFAULT_KINDS, ...extras];
  }, [memories]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return memories.filter((m) => {
      const k = (m.kind || 'memory').toLowerCase();
      if (kindFilter !== 'all' && k !== kindFilter) return false;

      if (scopeFilter === 'global' && m.project !== null) return false;
      if (
        scopeFilter !== 'all' &&
        scopeFilter !== 'global' &&
        (m.project ?? '').toLowerCase() !== scopeFilter.toLowerCase()
      ) {
        return false;
      }

      if (!q) return true;
      return (
        m.key.toLowerCase().includes(q) ||
        m.content.toLowerCase().includes(q) ||
        k.includes(q) ||
        (m.project?.toLowerCase().includes(q) ?? false) ||
        (m.sourceSession?.toLowerCase().includes(q) ?? false)
      );
    });
  }, [memories, kindFilter, scopeFilter, query]);

  const refresh = () => setRev((r) => r + 1);

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    const key = newKey.trim();
    const content = newContent.trim();
    if (!key || !content) return;
    setSavingNew(true);
    setError(null);
    try {
      await postJson('/api/memories', {
        key,
        content,
        kind: newKind || 'preference',
        project: newProject.trim() || null,
      });
      setNewKey('');
      setNewContent('');
      setNewProject('');
      setShowRemember(false);
      refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSavingNew(false);
    }
  };

  const handleSaveEdit = async (m: Memory) => {
    const key = editKey.trim() || m.key;
    const content = editContent.trim();
    if (!key || !content) return;
    setBusyId(m.id);
    setError(null);
    try {
      const res = await fetch(`/api/memories/${encodeURIComponent(String(m.id))}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          key,
          content,
          kind: editKind || 'memory',
          project: editProject.trim() || null,
        }),
      });
      if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
      setEditingId(null);
      refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (m: Memory) => {
    setBusyId(m.id);
    setError(null);
    try {
      const res = await fetch(`/api/memories/${encodeURIComponent(String(m.id))}`, {
        method: 'DELETE',
      });
      if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
      if (editingId === m.id) setEditingId(null);
      refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const budgetPct = Math.min(100, Math.round((promptChars / MEMORIES_MAX_CHARS) * 100));
  const overBudget = promptChars > MEMORIES_MAX_CHARS;
  const nearBudget = !overBudget && promptChars >= MEMORIES_MAX_CHARS * 0.85;
  const isProjectScope = scopeFilter !== 'all' && scopeFilter !== 'global';

  return (
    <div className="space-y-4">
      {/* Intro & Actions */}
      <div className="flex items-start justify-between gap-3">
        <p className="text-xs text-muted leading-relaxed">
          Persistent agent memories injected into sessions—preferences, gotchas, facts, and user context.
        </p>
        <div className="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            onClick={refresh}
            title="Refresh memories"
            className="p-1.5 rounded-lg border border-line bg-card hover:border-azure-line text-muted hover:text-ink transition cursor-pointer"
          >
            <RefreshCw className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            onClick={() => setShowRemember((v) => !v)}
            className="flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-xs font-semibold bg-sun hover:bg-sun/85 text-ink transition cursor-pointer"
          >
            <Plus className="w-3.5 h-3.5" />
            <span>Remember</span>
          </button>
        </div>
      </div>

      {/* Prompt Budget Bar */}
      <div className="rounded-xl border border-line bg-card px-3 py-2 space-y-1.5">
        <div className="flex items-center justify-between gap-2 text-[11px]">
          <span className="text-muted font-medium">Prompt injection budget</span>
          <span
            className={`font-mono font-semibold ${
              overBudget ? 'text-red-400' : nearBudget ? 'text-amber-400' : 'text-ink'
            }`}
          >
            {promptChars} / {MEMORIES_MAX_CHARS}
          </span>
        </div>
        <div className="h-1.5 w-full rounded-full bg-paper border border-line overflow-hidden">
          <div
            className={`h-full rounded-full transition-all ${
              overBudget ? 'bg-red-500' : nearBudget ? 'bg-amber-400' : 'bg-azure'
            }`}
            style={{ width: `${budgetPct}%` }}
          />
        </div>
        {overBudget && (
          <p className="text-[10px] text-red-400">
            Exceeds {MEMORIES_MAX_CHARS}-char cap—prune stale entries or move multi-step workflows to skills.
          </p>
        )}
      </div>

      {/* + Remember Form */}
      {showRemember && (
        <form
          onSubmit={handleCreate}
          className="rounded-xl border border-azure-line bg-card p-3 space-y-2.5"
        >
          <div className="flex flex-wrap items-center gap-2">
            <input
              autoFocus
              value={newKey}
              onChange={(e) => setNewKey(e.target.value)}
              placeholder="Key (e.g. pkg-manager, api-port)"
              className="flex-1 min-w-[160px] bg-card border border-line rounded-lg px-2.5 py-1.5 text-xs font-mono text-ink placeholder-faint focus:outline-none focus:border-azure"
            />
            <select
              value={newKind}
              onChange={(e) => setNewKind(e.target.value)}
              className="bg-card border border-line rounded-lg px-2.5 py-1.5 text-xs text-ink focus:outline-none focus:border-azure"
            >
              {EDITABLE_KINDS.map((k) => (
                <option key={k.id} value={k.id}>
                  {k.label}
                </option>
              ))}
            </select>
            <input
              value={newProject}
              onChange={(e) => setNewProject(e.target.value)}
              list="remember-projects-list"
              placeholder="Global (or project name)"
              className="flex-1 min-w-[140px] bg-card border border-line rounded-lg px-2.5 py-1.5 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure"
            />
            <datalist id="remember-projects-list">
              {availableProjects.map((p) => (
                <option key={p} value={p} />
              ))}
            </datalist>
          </div>
          <textarea
            rows={2}
            value={newContent}
            onChange={(e) => setNewContent(e.target.value)}
            placeholder="One crisp sentence (aim for ≤ 120 chars)…"
            className={`${input} resize-y`}
          />
          <div className="flex items-center justify-between gap-2">
            <span className="text-[10px] font-mono text-faint">
              {newContent.trim().length} chars · {newProject.trim() ? `Project: ${newProject.trim()}` : 'Global'}
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => setShowRemember(false)}
                className="px-2.5 py-1.5 rounded-lg text-xs text-muted hover:text-ink cursor-pointer"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={savingNew || !newKey.trim() || !newContent.trim()}
                className="flex items-center gap-1 px-3 py-1.5 rounded-lg text-xs font-semibold bg-sun hover:bg-sun/85 disabled:opacity-50 text-ink cursor-pointer"
              >
                {savingNew && <Loader2 className="w-3 h-3 animate-spin" />}
                <span>Save</span>
              </button>
            </div>
          </div>
        </form>
      )}

      {/* Search, Scope & Kind Filters */}
      <div className="space-y-2">
        <div className="relative">
          <Search className="w-3.5 h-3.5 text-faint absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search key, content, project, or session…"
            className={`${input} pl-8 pr-7`}
          />
          {query && (
            <button
              type="button"
              onClick={() => setQuery('')}
              className="absolute right-2.5 top-1/2 -translate-y-1/2 text-muted hover:text-ink cursor-pointer"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          )}
        </div>

        {/* Scope filter: All / Global / Project */}
        <div className="flex items-center gap-1.5 flex-wrap">
          <button
            type="button"
            onClick={() => setScopeFilter('all')}
            className={`px-2 py-0.5 rounded-md text-[11px] font-medium border transition cursor-pointer ${
              scopeFilter === 'all'
                ? 'bg-azure-soft text-azure border-azure-line'
                : 'bg-card text-muted border-line hover:text-ink'
            }`}
          >
            All scopes
          </button>
          <button
            type="button"
            onClick={() => setScopeFilter('global')}
            className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] font-medium border transition cursor-pointer ${
              scopeFilter === 'global'
                ? 'bg-azure-soft text-azure border-azure-line'
                : 'bg-card text-muted border-line hover:text-ink'
            }`}
          >
            <Globe className="w-3 h-3" />
            <span>Global</span>
          </button>
          {availableProjects.length > 0 && (
            <select
              value={isProjectScope ? scopeFilter : ''}
              onChange={(e) => setScopeFilter(e.target.value || 'all')}
              aria-label="Filter by project"
              className={`px-2 py-0.5 rounded-md text-[11px] font-medium border transition cursor-pointer focus:outline-none focus:border-azure ${
                isProjectScope
                  ? 'bg-azure-soft text-azure border-azure-line'
                  : 'bg-card text-muted border-line hover:text-ink'
              }`}
            >
              <option value="">Project…</option>
              {availableProjects.map((p) => (
                <option key={p} value={p}>
                  {p}
                </option>
              ))}
            </select>
          )}
        </div>

        {/* Kind filter + Curate */}
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-1 flex-wrap">
            {kinds.map((k) => {
              const active = kindFilter === k.id;
              return (
                <button
                  key={k.id}
                  type="button"
                  onClick={() => setKindFilter(k.id)}
                  className={`px-2 py-0.5 rounded-md text-[11px] font-medium border transition cursor-pointer ${
                    active
                      ? 'bg-azure-soft text-azure border-azure-line'
                      : 'bg-card text-muted border-line hover:text-ink'
                  }`}
                >
                  {k.label}
                </button>
              );
            })}
          </div>
          {onAsk && (
            <button
              type="button"
              onClick={() =>
                onAsk(
                  'Review and consolidate persistent memories: remove duplicates, clarify stale facts, and keep total prompt size within 2,400 chars.'
                )
              }
              className="flex items-center gap-1 text-[11px] text-azure hover:underline cursor-pointer"
            >
              <Sparkles className="w-3 h-3" />
              <span>Curate with agent</span>
            </button>
          )}
        </div>
      </div>

      {/* Error Banner */}
      {error && (
        <div className="flex items-center gap-2 rounded-xl border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-400">
          <AlertCircle className="w-3.5 h-3.5 shrink-0" />
          <span className="flex-1">{error}</span>
          <button
            type="button"
            onClick={() => setError(null)}
            className="text-red-300 hover:text-white cursor-pointer"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}

      {/* Memory List */}
      <ul className="space-y-2">
        {filtered.map((m) => {
          const isEditing = editingId === m.id;
          const isBusy = busyId === m.id;
          const kindLabel = m.kind || 'memory';
          const stamp = formatDate(m.updatedAt || m.createdAt);

          return (
            <li
              key={String(m.id)}
              className="rounded-xl border border-line bg-card p-3 space-y-2 transition"
            >
              {isEditing ? (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <input
                      value={editKey}
                      onChange={(e) => setEditKey(e.target.value)}
                      placeholder="Key"
                      className="flex-1 min-w-[140px] bg-card border border-line rounded-lg px-2 py-1 text-xs font-mono text-ink focus:outline-none focus:border-azure"
                    />
                    <select
                      value={editKind}
                      onChange={(e) => setEditKind(e.target.value)}
                      className="bg-card border border-line rounded-lg px-2 py-1 text-xs text-ink focus:outline-none focus:border-azure"
                    >
                      {EDITABLE_KINDS.map((k) => (
                        <option key={k.id} value={k.id}>
                          {k.label}
                        </option>
                      ))}
                    </select>
                    <input
                      value={editProject}
                      onChange={(e) => setEditProject(e.target.value)}
                      list="remember-projects-list"
                      placeholder="Global (or project)"
                      className="flex-1 min-w-[120px] bg-card border border-line rounded-lg px-2 py-1 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure"
                    />
                  </div>
                  <textarea
                    autoFocus
                    rows={2}
                    value={editContent}
                    onChange={(e) => setEditContent(e.target.value)}
                    className={`${input} resize-y`}
                  />
                  <div className="flex items-center justify-end gap-1.5">
                    <button
                      type="button"
                      onClick={() => setEditingId(null)}
                      className="px-2 py-1 rounded-lg text-xs text-muted hover:text-ink cursor-pointer"
                    >
                      Cancel
                    </button>
                    <button
                      type="button"
                      disabled={isBusy || !editKey.trim() || !editContent.trim()}
                      onClick={() => handleSaveEdit(m)}
                      className="flex items-center gap-1 px-2.5 py-1 rounded-lg text-xs font-semibold bg-sun hover:bg-sun/85 disabled:opacity-50 text-ink cursor-pointer"
                    >
                      {isBusy ? (
                        <Loader2 className="w-3 h-3 animate-spin" />
                      ) : (
                        <Check className="w-3 h-3" />
                      )}
                      <span>Save</span>
                    </button>
                  </div>
                </div>
              ) : (
                <>
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex-1 min-w-0 space-y-1">
                      {m.key && (
                        <div className="text-[11px] font-mono font-semibold text-ink truncate">
                          {m.key}
                        </div>
                      )}
                      <p className="text-xs text-ink leading-relaxed whitespace-pre-wrap break-words">
                        {m.content}
                      </p>
                    </div>
                    <div className="flex items-center gap-1 shrink-0">
                      <button
                        type="button"
                        disabled={isBusy}
                        onClick={() => {
                          setEditingId(m.id);
                          setEditKey(m.key);
                          setEditContent(m.content);
                          setEditKind(kindLabel);
                          setEditProject(m.project ?? '');
                        }}
                        title="Edit memory"
                        className="p-1 rounded-md text-faint hover:text-ink hover:bg-paper transition cursor-pointer"
                      >
                        <Pencil className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        disabled={isBusy}
                        onClick={() => handleDelete(m)}
                        title="Delete memory"
                        className="p-1 rounded-md text-faint hover:text-red-400 hover:bg-paper transition cursor-pointer"
                      >
                        {isBusy ? (
                          <Loader2 className="w-3.5 h-3.5 animate-spin" />
                        ) : (
                          <Trash2 className="w-3.5 h-3.5" />
                        )}
                      </button>
                    </div>
                  </div>
                  <div className="flex items-center gap-1.5 flex-wrap text-[10px] font-mono text-faint">
                    <span className="px-1.5 py-0.2 rounded bg-azure-soft text-azure border border-azure-line">
                      {kindLabel}
                    </span>
                    <span className="inline-flex items-center gap-1 px-1.5 py-0.2 rounded bg-paper text-muted border border-line">
                      {m.project ? (
                        m.project
                      ) : (
                        <>
                          <Globe className="w-2.5 h-2.5" />
                          <span>Global</span>
                        </>
                      )}
                    </span>
                    {m.sourceSession && (
                      <span className="px-1.5 py-0.2 rounded bg-paper text-faint border border-line">
                        session:{m.sourceSession}
                      </span>
                    )}
                    {stamp && <span>· {stamp}</span>}
                  </div>
                </>
              )}
            </li>
          );
        })}
        {filtered.length === 0 && (
          <li className="rounded-xl border border-dashed border-line p-6 text-center space-y-1.5">
            <Brain className="w-5 h-5 text-faint mx-auto" />
            <p className="text-xs text-faint">
              {memories.length === 0
                ? 'No persistent memories yet. Click + Remember above or let agents save facts as they work.'
                : 'No memories match the current filter.'}
            </p>
          </li>
        )}
      </ul>
    </div>
  );
}
