'use client';

import React, { useMemo, useState } from 'react';
import {
  AlertCircle,
  Brain,
  Check,
  Loader2,
  Pencil,
  Pin,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { useApi, input, postJson } from '../shared';

export type MemoryCategory = 'general' | 'fact' | 'preference' | 'project' | 'workflow' | string;

export type MemoryEntry = {
  id: string | number;
  content: string;
  category?: MemoryCategory | null;
  project?: string | null;
  source?: string | null;
  pinned?: boolean;
  createdAt?: string | null;
  updatedAt?: string | null;
};

type RawMemoryEntry = Partial<MemoryEntry> & {
  text?: string;
  body?: string;
  kind?: string;
  scope?: string;
  created_at?: string;
  updated_at?: string;
};

type MemoriesResponse =
  | { memories?: RawMemoryEntry[] }
  | RawMemoryEntry[];

const DEFAULT_CATEGORIES: { id: string; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'general', label: 'General' },
  { id: 'fact', label: 'Fact' },
  { id: 'preference', label: 'Preference' },
  { id: 'project', label: 'Project' },
  { id: 'workflow', label: 'Workflow' },
];

function normalizeMemory(raw: RawMemoryEntry, index: number): MemoryEntry {
  return {
    id: raw.id ?? `mem-${index}`,
    content: raw.content ?? raw.text ?? raw.body ?? '',
    category: raw.category ?? raw.kind ?? raw.scope ?? 'general',
    project: raw.project ?? null,
    source: raw.source ?? null,
    pinned: Boolean(raw.pinned),
    createdAt: raw.createdAt ?? raw.created_at ?? null,
    updatedAt: raw.updatedAt ?? raw.updated_at ?? null,
  };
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
  const [categoryFilter, setCategoryFilter] = useState<string>('all');

  const url = query.trim()
    ? `/api/memories?q=${encodeURIComponent(query.trim())}`
    : '/api/memories';

  const rawData = useApi<MemoriesResponse>(
    url,
    `${version ?? ''}-${rev}`,
    { memories: [] }
  );

  const memories = useMemo(() => {
    const list = Array.isArray(rawData) ? rawData : rawData?.memories ?? [];
    return list
      .map(normalizeMemory)
      .filter((m) => m.content.trim().length > 0);
  }, [rawData]);

  // Add form state
  const [showAdd, setShowAdd] = useState(false);
  const [newContent, setNewContent] = useState('');
  const [newCategory, setNewCategory] = useState<string>('general');
  const [newProject, setNewProject] = useState('');
  const [savingNew, setSavingNew] = useState(false);

  // Edit / action state
  const [editingId, setEditingId] = useState<string | number | null>(null);
  const [editContent, setEditContent] = useState('');
  const [editCategory, setEditCategory] = useState('general');
  const [busyId, setBusyId] = useState<string | number | null>(null);
  const [error, setError] = useState<string | null>(null);

  const categories = useMemo(() => {
    const seen = new Set(DEFAULT_CATEGORIES.map((c) => c.id));
    const extras: { id: string; label: string }[] = [];
    for (const m of memories) {
      const cat = (m.category || 'general').toLowerCase();
      if (!seen.has(cat)) {
        seen.add(cat);
        extras.push({ id: cat, label: cat.charAt(0).toUpperCase() + cat.slice(1) });
      }
    }
    return [...DEFAULT_CATEGORIES, ...extras];
  }, [memories]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return memories
      .filter((m) => {
        const cat = (m.category || 'general').toLowerCase();
        if (categoryFilter !== 'all' && cat !== categoryFilter) return false;
        if (!q) return true;
        return (
          m.content.toLowerCase().includes(q) ||
          cat.includes(q) ||
          (m.project?.toLowerCase().includes(q) ?? false) ||
          (m.source?.toLowerCase().includes(q) ?? false)
        );
      })
      .sort((a, b) => Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)));
  }, [memories, categoryFilter, query]);

  const refresh = () => setRev((r) => r + 1);

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    const content = newContent.trim();
    if (!content) return;
    setSavingNew(true);
    setError(null);
    try {
      await postJson('/api/memories', {
        content,
        category: newCategory || 'general',
        project: newProject.trim() || undefined,
      });
      setNewContent('');
      setNewProject('');
      setShowAdd(false);
      refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSavingNew(false);
    }
  };

  const handleTogglePin = async (m: MemoryEntry) => {
    setBusyId(m.id);
    setError(null);
    try {
      const res = await fetch(`/api/memories/${encodeURIComponent(String(m.id))}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ pinned: !m.pinned }),
      });
      if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
      refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleSaveEdit = async (m: MemoryEntry) => {
    const content = editContent.trim();
    if (!content) return;
    setBusyId(m.id);
    setError(null);
    try {
      const res = await fetch(`/api/memories/${encodeURIComponent(String(m.id))}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ content, category: editCategory }),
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

  const handleDelete = async (m: MemoryEntry) => {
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

  return (
    <div className="space-y-4">
      {/* Intro & Actions */}
      <div className="flex items-start justify-between gap-3">
        <p className="text-xs text-muted leading-relaxed">
          Persistent agent memories shared across sessions—facts, user preferences, project context, and learned workflows.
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
            onClick={() => setShowAdd((v) => !v)}
            className="flex items-center gap-1 px-2.5 py-1.5 rounded-lg text-xs font-semibold bg-sun hover:bg-sun/85 text-ink transition cursor-pointer"
          >
            <Plus className="w-3.5 h-3.5" />
            <span>Add</span>
          </button>
        </div>
      </div>

      {/* Add Memory Form */}
      {showAdd && (
        <form
          onSubmit={handleCreate}
          className="rounded-xl border border-azure-line bg-card p-3 space-y-2.5"
        >
          <textarea
            autoFocus
            rows={3}
            value={newContent}
            onChange={(e) => setNewContent(e.target.value)}
            placeholder="Write a persistent memory (e.g. Always run cargo test -q before committing)…"
            className={`${input} resize-y`}
          />
          <div className="flex flex-wrap items-center gap-2">
            <select
              value={newCategory}
              onChange={(e) => setNewCategory(e.target.value)}
              className="bg-card border border-line rounded-lg px-2.5 py-1.5 text-xs text-ink focus:outline-none focus:border-azure"
            >
              {DEFAULT_CATEGORIES.filter((c) => c.id !== 'all').map((c) => (
                <option key={c.id} value={c.id}>
                  {c.label}
                </option>
              ))}
            </select>
            <input
              value={newProject}
              onChange={(e) => setNewProject(e.target.value)}
              placeholder="Project tag (optional)"
              className="flex-1 min-w-[140px] bg-card border border-line rounded-lg px-2.5 py-1.5 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure"
            />
            <div className="flex items-center gap-1.5 ml-auto">
              <button
                type="button"
                onClick={() => setShowAdd(false)}
                className="px-2.5 py-1.5 rounded-lg text-xs text-muted hover:text-ink cursor-pointer"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={savingNew || !newContent.trim()}
                className="flex items-center gap-1 px-3 py-1.5 rounded-lg text-xs font-semibold bg-sun hover:bg-sun/85 disabled:opacity-50 text-ink cursor-pointer"
              >
                {savingNew && <Loader2 className="w-3 h-3 animate-spin" />}
                <span>Save</span>
              </button>
            </div>
          </div>
        </form>
      )}

      {/* Search & Category Filter */}
      <div className="space-y-2">
        <div className="relative">
          <Search className="w-3.5 h-3.5 text-faint absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search memories…"
            className={`${input} pl-8`}
          />
        </div>
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-1 flex-wrap">
            {categories.map((cat) => {
              const active = categoryFilter === cat.id;
              return (
                <button
                  key={cat.id}
                  type="button"
                  onClick={() => setCategoryFilter(cat.id)}
                  className={`px-2 py-0.5 rounded-md text-[11px] font-medium border transition cursor-pointer ${
                    active
                      ? 'bg-azure-soft text-azure border-azure-line'
                      : 'bg-card text-muted border-line hover:text-ink'
                  }`}
                >
                  {cat.label}
                </button>
              );
            })}
          </div>
          {onAsk && (
            <button
              type="button"
              onClick={() =>
                onAsk(
                  'Review and consolidate persistent memories: remove duplicates, clarify stale facts, and summarize key preferences.'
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
          const cat = m.category || 'general';
          const stamp = formatDate(m.updatedAt || m.createdAt);

          return (
            <li
              key={String(m.id)}
              className={`rounded-xl border bg-card p-3 space-y-2 transition ${
                m.pinned ? 'border-azure-line' : 'border-line'
              }`}
            >
              {isEditing ? (
                <div className="space-y-2">
                  <textarea
                    autoFocus
                    rows={3}
                    value={editContent}
                    onChange={(e) => setEditContent(e.target.value)}
                    className={`${input} resize-y`}
                  />
                  <div className="flex items-center justify-between gap-2">
                    <select
                      value={editCategory}
                      onChange={(e) => setEditCategory(e.target.value)}
                      className="bg-card border border-line rounded-lg px-2 py-1 text-xs text-ink focus:outline-none focus:border-azure"
                    >
                      {DEFAULT_CATEGORIES.filter((c) => c.id !== 'all').map((c) => (
                        <option key={c.id} value={c.id}>
                          {c.label}
                        </option>
                      ))}
                    </select>
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => setEditingId(null)}
                        className="px-2 py-1 rounded-lg text-xs text-muted hover:text-ink cursor-pointer"
                      >
                        Cancel
                      </button>
                      <button
                        type="button"
                        disabled={isBusy || !editContent.trim()}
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
                </div>
              ) : (
                <>
                  <div className="flex items-start justify-between gap-2">
                    <p className="text-xs text-ink leading-relaxed whitespace-pre-wrap break-words flex-1">
                      {m.content}
                    </p>
                    <div className="flex items-center gap-1 shrink-0">
                      <button
                        type="button"
                        disabled={isBusy}
                        onClick={() => handleTogglePin(m)}
                        title={m.pinned ? 'Unpin memory' : 'Pin memory'}
                        className={`p-1 rounded-md transition cursor-pointer ${
                          m.pinned
                            ? 'text-azure bg-azure-soft'
                            : 'text-faint hover:text-ink hover:bg-paper'
                        }`}
                      >
                        <Pin className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        disabled={isBusy}
                        onClick={() => {
                          setEditingId(m.id);
                          setEditContent(m.content);
                          setEditCategory(cat);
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
                      {cat}
                    </span>
                    {m.project && (
                      <span className="px-1.5 py-0.2 rounded bg-paper text-muted border border-line">
                        {m.project}
                      </span>
                    )}
                    {m.source && <span>from {m.source}</span>}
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
                ? 'No persistent memories yet. Add one above or let agents record facts as they work.'
                : 'No memories match the current filter.'}
            </p>
          </li>
        )}
      </ul>
    </div>
  );
}
