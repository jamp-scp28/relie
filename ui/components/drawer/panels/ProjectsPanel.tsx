'use client';

import React, { useMemo, useState } from 'react';
import {
  Archive,
  ArchiveRestore,
  Check,
  ChevronDown,
  ChevronRight,
  FileText,
  FolderKanban,
  Link2,
  Pencil,
  Plus,
  Search,
  Trash2,
  Wrench,
  X,
} from 'lucide-react';
import {
  CategoryBadge,
  PROJECT_CATEGORIES,
  deleteProject,
  renameProject,
  serviceAlias,
  tagItem,
  updateProject,
  useProjects,
  type ProjectItem,
} from '../ProjectTag';
import { input } from '../shared';
import { addToOmnibar } from '../../bars/Omnibar';
import { categoryIcon } from '../../canvas/nodes/CategoryNode';

type Tab = 'active' | 'archived' | 'all';

export default function ProjectsPanel({
  version,
  onCloseDrawer,
}: {
  version: unknown;
  onCloseDrawer?: () => void;
}) {
  const { projects, archived, meta, metaByName, items, services } = useProjects(version);
  const [tab, setTab] = useState<Tab>('active');
  const [search, setSearch] = useState('');
  const [categoryFilter, setCategoryFilter] = useState('');
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [expandedProjects, setExpandedProjects] = useState<Record<string, boolean>>({});
  const [newName, setNewName] = useState('');
  const [newCategory, setNewCategory] = useState('');
  const [renaming, setRenaming] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [renamingBusy, setRenamingBusy] = useState(false);
  const [renameError, setRenameError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [deletingBusy, setDeletingBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Build unified list of all known projects (active + archived + any in meta or items)
  const allProjects = useMemo(() => {
    const map = new Map<
      string,
      { name: string; category: string; archived: boolean; tools: string[]; items: ProjectItem[] }
    >();
    const ensure = (rawName: string) => {
      const key = rawName.toLowerCase();
      if (key === 'general' || !rawName.trim()) return null;
      let entry = map.get(key);
      if (!entry) {
        const m = metaByName[key];
        entry = {
          name: m?.name ?? rawName,
          category: m?.category ?? '',
          archived: m?.archived ?? false,
          tools: m?.tools ?? [],
          items: [],
        };
        map.set(key, entry);
      }
      return entry;
    };

    for (const n of projects) ensure(n);
    for (const n of archived) {
      const e = ensure(n);
      if (e) e.archived = true;
    }
    for (const m of meta) {
      const e = ensure(m.name);
      if (e) {
        e.category = m.category || '';
        e.archived = !!m.archived;
        e.tools = m.tools ?? [];
      }
    }
    for (const it of items) {
      const e = ensure(it.project);
      if (e) e.items.push(it);
    }

    return Array.from(map.values()).sort((a, b) => a.name.localeCompare(b.name));
  }, [projects, archived, meta, metaByName, items]);

  const categories = useMemo(() => {
    const set = new Set<string>();
    for (const p of allProjects) {
      if (p.category) set.add(p.category);
    }
    return Array.from(set).sort((a, b) => a.localeCompare(b));
  }, [allProjects]);

  const activeCount = allProjects.filter((p) => !p.archived).length;
  const archivedCount = allProjects.filter((p) => p.archived).length;

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return allProjects.filter((p) => {
      if (tab === 'active' && p.archived) return false;
      if (tab === 'archived' && !p.archived) return false;
      if (categoryFilter === '__uncategorized__' && p.category) return false;
      if (categoryFilter && categoryFilter !== '__uncategorized__' && p.category !== categoryFilter) return false;
      if (!q) return true;
      return (
        p.name.toLowerCase().includes(q) ||
        p.category.toLowerCase().includes(q) ||
        p.items.some((i) => i.ref.toLowerCase().includes(q))
      );
    });
  }, [allProjects, tab, categoryFilter, search]);

  // Group filtered projects by Category
  const groups = useMemo(() => {
    const byCat = new Map<string, typeof filtered>();
    for (const p of filtered) {
      const cat = p.category || 'Uncategorized';
      const list = byCat.get(cat) ?? [];
      list.push(p);
      byCat.set(cat, list);
    }
    return Array.from(byCat.entries()).sort(([a], [b]) => {
      if (a === 'Uncategorized') return 1;
      if (b === 'Uncategorized') return -1;
      return a.localeCompare(b);
    });
  }, [filtered]);

  const saveProject = (name: string, patch: { category?: string; archived?: boolean; tools?: string[] }) => {
    setError(null);
    updateProject(name, patch).catch((e) => setError(e.message));
  };

  const commitDelete = async (name: string) => {
    setError(null);
    setDeletingBusy(true);
    try {
      await deleteProject(name);
      setConfirmDelete(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to delete project');
    } finally {
      setDeletingBusy(false);
    }
  };

  const commitRename = async (oldName: string, merge = false) => {
    const clean = renameDraft.trim().replace(/^p:/i, '');
    if (!clean || clean === oldName) {
      setRenaming(null);
      setRenameError(null);
      return;
    }
    setRenameError(null);
    setError(null);
    setRenamingBusy(true);
    try {
      await renameProject(oldName, clean, merge);
      setRenaming(null);
    } catch (err) {
      setRenameError(err instanceof Error ? err.message : 'Failed to rename project');
    } finally {
      setRenamingBusy(false);
    }
  };

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    const clean = newName.trim().replace(/^p:/i, '');
    if (!clean) return;
    setError(null);
    updateProject(clean, { category: newCategory.trim(), archived: false })
      .then(() => {
        setNewName('');
        setNewCategory('');
      })
      .catch((err) => setError(err.message));
  };

  const toggleGroup = (cat: string) => {
    setCollapsedGroups((prev) => ({ ...prev, [cat]: !prev[cat] }));
  };

  const allCollapsed = groups.length > 0 && groups.every(([cat]) => collapsedGroups[cat]);
  const toggleAllGroups = () => {
    if (allCollapsed) {
      setCollapsedGroups({});
    } else {
      setCollapsedGroups(Object.fromEntries(groups.map(([cat]) => [cat, true])));
    }
  };

  return (
    <div className="space-y-4">
      <p className="text-xs text-muted leading-relaxed">
        Organize your projects by category (e.g. <span className="font-semibold text-ink">Software Development</span>,{' '}
        <span className="font-semibold text-ink">Personal</span>, <span className="font-semibold text-ink">Business</span>) and
        archive inactive projects so your workspace and canvas stay clean.
      </p>

      {/* Create / categorize a project */}
      <form onSubmit={handleCreate} className="p-3 rounded-2xl bg-card border border-line space-y-2">
        <div className="text-[11px] font-semibold text-ink flex items-center gap-1.5">
          <FolderKanban className="w-3.5 h-3.5 text-azure" /> New or categorize project
        </div>
        <div className="flex gap-2">
          <input
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder="Project name (no spaces, e.g. MyApp)"
            className={`${input} flex-1 font-mono`}
          />
          <input
            list="projects-panel-categories"
            value={newCategory}
            onChange={(e) => setNewCategory(e.target.value)}
            placeholder="Category (e.g. Personal)"
            className={`${input} flex-1`}
          />
          <datalist id="projects-panel-categories">
            {PROJECT_CATEGORIES.map((c) => (
              <option key={c} value={c} />
            ))}
          </datalist>
        </div>
        <button
          type="submit"
          disabled={!newName.trim()}
          className="w-full py-1.5 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-semibold transition cursor-pointer"
        >
          Save project
        </button>
      </form>

      {error && <p className="text-[11px] text-red-700 bg-red-50 border border-red-200 rounded-xl px-3 py-1.5">{error}</p>}

      {/* Active / Archived tabs + Search */}
      <div className="space-y-2">
        <div className="flex items-center justify-between gap-2">
          <div className="inline-flex rounded-xl bg-paper p-0.5 border border-line">
            <button
              type="button"
              onClick={() => setTab('active')}
              className={`cursor-pointer px-2.5 py-1 rounded-lg text-xs font-semibold transition ${
                tab === 'active' ? 'bg-card text-ink shadow-xs' : 'text-muted hover:text-ink'
              }`}
            >
              Active ({activeCount})
            </button>
            <button
              type="button"
              onClick={() => setTab('archived')}
              className={`cursor-pointer px-2.5 py-1 rounded-lg text-xs font-semibold transition ${
                tab === 'archived' ? 'bg-card text-ink shadow-xs' : 'text-muted hover:text-ink'
              }`}
            >
              Archived ({archivedCount})
            </button>
            <button
              type="button"
              onClick={() => setTab('all')}
              className={`cursor-pointer px-2.5 py-1 rounded-lg text-xs font-semibold transition ${
                tab === 'all' ? 'bg-card text-ink shadow-xs' : 'text-muted hover:text-ink'
              }`}
            >
              All ({allProjects.length})
            </button>
          </div>

          {groups.length > 1 && (
            <button
              type="button"
              onClick={toggleAllGroups}
              className="cursor-pointer text-[11px] font-mono text-azure hover:underline"
            >
              {allCollapsed ? 'Expand all' : 'Collapse all'}
            </button>
          )}
        </div>

        <div className="flex gap-2">
          <div className="relative flex-1">
            <Search className="w-3.5 h-3.5 text-muted absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search projects, categories, or @links…"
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

          {categories.length > 0 && (
            <select
              value={categoryFilter}
              onChange={(e) => setCategoryFilter(e.target.value)}
              className="bg-card border border-line rounded-xl px-2.5 py-1.5 text-xs text-ink focus:outline-none focus:border-azure cursor-pointer max-w-[160px]"
            >
              <option value="">All categories</option>
              {categories.map((c) => (
                <option key={c} value={c}>
                  {c}
                </option>
              ))}
              <option value="__uncategorized__">Uncategorized</option>
            </select>
          )}
        </div>
      </div>

      {/* Grouped project list */}
      <div className="space-y-3">
        {groups.map(([cat, list]) => {
          const isCollapsed = !!collapsedGroups[cat] && !search.trim();
          const Icon = categoryIcon(cat);
          return (
            <div key={cat} className="rounded-2xl border border-line bg-card/60 overflow-hidden">
              <button
                type="button"
                onClick={() => toggleGroup(cat)}
                className="w-full cursor-pointer px-3.5 py-2.5 bg-card hover:bg-paper/60 flex items-center justify-between gap-2 transition"
              >
                <div className="flex items-center gap-2 min-w-0">
                  <Icon className="w-4 h-4 text-azure shrink-0" />
                  <span className="text-xs font-bold text-ink truncate">{cat}</span>
                  <span className="text-[10px] font-mono px-1.5 py-0.2 rounded-full bg-paper border border-line text-muted">
                    {list.length}
                  </span>
                </div>
                <span className="text-muted">
                  {isCollapsed ? <ChevronRight className="w-4 h-4" /> : <ChevronDown className="w-4 h-4" />}
                </span>
              </button>

              {!isCollapsed && (
                <ul className="divide-y divide-line/60 border-t border-line/60">
                  {list.map((p) => {
                    const showAllItems = !!expandedProjects[p.name];
                    const visibleItems = showAllItems ? p.items : p.items.slice(0, 3);
                    return (
                      <li key={p.name} className="p-3 space-y-2 hover:bg-paper/40 transition">
                        {/* Name keeps its full width; the actions wrap below it on narrow drawers instead of squeezing it. */}
                        <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1.5">
                          <div className="flex items-center gap-1.5 min-w-0 max-w-full flex-[1_1_auto]">
                            {renaming === p.name ? (
                              <div className="space-y-1 min-w-0">
                                <form
                                  onSubmit={(e) => {
                                    e.preventDefault();
                                    void commitRename(p.name);
                                  }}
                                  className="flex items-center gap-1 min-w-0"
                                >
                                  <input
                                    type="text"
                                    value={renameDraft}
                                    onChange={(e) => {
                                      setRenameDraft(e.target.value);
                                      if (renameError) setRenameError(null);
                                    }}
                                    onKeyDown={(e) => {
                                      if (e.key === 'Escape') {
                                        setRenaming(null);
                                        setRenameError(null);
                                      }
                                    }}
                                    disabled={renamingBusy}
                                    autoFocus
                                    aria-label={`Rename ${p.name}`}
                                    className="px-2 py-0.5 text-xs font-bold rounded-md bg-paper border border-azure-line text-ink focus:outline-none w-36"
                                  />
                                  <button
                                    type="submit"
                                    disabled={renamingBusy || !renameDraft.trim()}
                                    title="Save new name"
                                    className="cursor-pointer p-1 rounded bg-azure-soft text-azure border border-azure-line hover:bg-azure hover:text-white disabled:opacity-40 transition"
                                  >
                                    <Check className="w-3 h-3" />
                                  </button>
                                  <button
                                    type="button"
                                    onClick={() => {
                                      setRenaming(null);
                                      setRenameError(null);
                                    }}
                                    disabled={renamingBusy}
                                    title="Cancel rename"
                                    className="cursor-pointer p-1 rounded bg-paper text-muted border border-line hover:text-ink transition"
                                  >
                                    <X className="w-3 h-3" />
                                  </button>
                                </form>
                                {renameError && (
                                  <div className="text-[11px] text-red-700 bg-red-50 border border-red-200 rounded-lg px-2 py-1 flex items-center gap-2">
                                    <span className="flex-1">{renameError}</span>
                                    {/already exists/i.test(renameError) && (
                                      <button
                                        type="button"
                                        onClick={() => commitRename(p.name, true)}
                                        disabled={renamingBusy}
                                        title={`Move everything from ${p.name} into the existing project and remove ${p.name}`}
                                        className="cursor-pointer shrink-0 px-2 py-0.5 rounded bg-red-600 text-white hover:bg-red-700 transition disabled:opacity-50"
                                      >
                                        Merge into it
                                      </button>
                                    )}
                                  </div>
                                )}
                              </div>
                            ) : (
                              <>
                                <span
                                  title={p.name}
                                  className={`text-sm font-bold truncate ${p.archived ? 'text-muted line-through' : 'text-ink'}`}
                                >
                                  {p.name}
                                </span>
                                <button
                                  type="button"
                                  onClick={() => {
                                    setError(null);
                                    setRenameError(null);
                                    setRenaming(p.name);
                                    setRenameDraft(p.name);
                                  }}
                                  title={`Rename ${p.name}`}
                                  aria-label={`Rename ${p.name}`}
                                  className="cursor-pointer p-0.5 rounded text-muted hover:text-ink hover:bg-paper transition shrink-0"
                                >
                                  <Pencil className="w-3 h-3" />
                                </button>
                              </>
                            )}
                            {p.archived && (
                              <span className="text-[9px] font-mono uppercase px-1.5 py-0.2 rounded bg-paper border border-line text-muted shrink-0">
                                Archived
                              </span>
                            )}
                          </div>

                          <div className="flex flex-wrap items-center justify-end gap-1.5 max-w-full ml-auto">
                            <CategoryBadge
                              category={p.category}
                              onSet={(c) => saveProject(p.name, { category: c })}
                              compact
                            />
                            <button
                              type="button"
                              onClick={() => {
                                addToOmnibar(`p:${p.name} `);
                                onCloseDrawer?.();
                              }}
                              title={`Start a new task in p:${p.name}`}
                              className="cursor-pointer inline-flex items-center gap-1 px-2 py-0.5 rounded-lg bg-apricot-soft text-apricot border border-apricot-line text-[10px] font-semibold hover:bg-sun/40 transition"
                            >
                              <Plus className="w-3 h-3" /> Task
                            </button>
                            <button
                              type="button"
                              onClick={() => saveProject(p.name, { archived: !p.archived })}
                              title={p.archived ? `Unarchive ${p.name}` : `Archive ${p.name} (hide from UI)`}
                              className={`cursor-pointer inline-flex items-center gap-1 px-2 py-0.5 rounded-lg border text-[10px] font-mono transition ${
                                p.archived
                                  ? 'bg-azure-soft text-azure border-azure-line hover:bg-azure hover:text-white'
                                  : 'bg-paper text-muted border-line hover:text-ink'
                              }`}
                            >
                              {p.archived ? (
                                <>
                                  <ArchiveRestore className="w-3 h-3" /> Unarchive
                                </>
                              ) : (
                                <>
                                  <Archive className="w-3 h-3" /> Archive
                                </>
                              )}
                            </button>
                            {confirmDelete === p.name ? (
                              <span className="inline-flex items-center gap-1">
                                <button
                                  type="button"
                                  disabled={deletingBusy}
                                  onClick={() => void commitDelete(p.name)}
                                  title="Confirm delete (files, library folders, and history are kept; re-adding the same name relinks them)"
                                  className="cursor-pointer px-2 py-0.5 rounded-lg bg-red-600 text-white text-[10px] font-semibold hover:bg-red-700 disabled:opacity-40 transition"
                                >
                                  Delete?
                                </button>
                                <button
                                  type="button"
                                  disabled={deletingBusy}
                                  onClick={() => setConfirmDelete(null)}
                                  title="Cancel delete"
                                  className="cursor-pointer p-1 rounded-lg bg-paper text-muted border border-line hover:text-ink transition"
                                >
                                  <X className="w-3 h-3" />
                                </button>
                              </span>
                            ) : (
                              <button
                                type="button"
                                onClick={() => setConfirmDelete(p.name)}
                                title={`Delete ${p.name} (keeps files, library folders, and history — re-adding the same name relinks everything)`}
                                aria-label={`Delete ${p.name}`}
                                className="cursor-pointer p-1 rounded-lg bg-paper text-muted border border-line hover:text-red-700 hover:border-red-300 transition"
                              >
                                <Trash2 className="w-3 h-3" />
                              </button>
                            )}
                            {p.archived && (
                              <select
                                value=""
                                onChange={(e) => {
                                  if (e.target.value) {
                                    tagItem('project', p.name, e.target.value);
                                  }
                                }}
                                title={`Link archived project ${p.name} as a reference to an active project`}
                                className="cursor-pointer text-[10px] font-mono px-1.5 py-0.5 rounded-lg bg-azure-soft text-azure border border-azure-line hover:text-ink"
                              >
                                <option value="">Link to project…</option>
                                {allProjects
                                  .filter((act) => !act.archived && act.name.toLowerCase() !== p.name.toLowerCase())
                                  .map((act) => (
                                    <option key={act.name} value={act.name}>
                                      → {act.name}
                                    </option>
                                  ))}
                              </select>
                            )}
                          </div>
                        </div>

                        {p.items.length > 0 && (
                          <div className="flex flex-wrap items-center gap-1 pt-0.5">
                            {visibleItems.map((it) => {
                              if (it.kind === 'project') {
                                const refProj = allProjects.find((ap) => ap.name.toLowerCase() === it.ref.toLowerCase());
                                const isArch = refProj?.archived;
                                return (
                                  <span
                                    key={it.kind + it.ref}
                                    className="inline-flex items-center gap-1 text-[10px] font-mono px-1.5 py-0.5 rounded bg-azure-soft border border-azure-line text-azure max-w-[200px]"
                                    title={`Referenced project: ${it.ref}${isArch ? ' (archived)' : ''}`}
                                  >
                                    <FolderKanban className="w-2.5 h-2.5 text-azure shrink-0" />
                                    <button
                                      type="button"
                                      onClick={() => addToOmnibar(`ref:${it.ref} `)}
                                      className="truncate hover:underline cursor-pointer"
                                      title={`Add ref:${it.ref} to omnibar`}
                                    >
                                      {it.ref}
                                    </button>
                                    {isArch && <span className="text-[8px] font-bold text-amber-700 bg-amber-100 px-1 rounded">archived</span>}
                                    <button
                                      type="button"
                                      onClick={() => tagItem('project', it.ref, '')}
                                      title={`Unlink ${it.ref} from ${p.name}`}
                                      className="cursor-pointer hover:text-red-700 ml-0.5"
                                    >
                                      <X className="w-2.5 h-2.5" />
                                    </button>
                                  </span>
                                );
                              }
                              const ref =
                                it.kind === 'link'
                                  ? `@${it.ref}`
                                  : /\s/.test(it.ref)
                                    ? `"library/${it.ref}"`
                                    : `library/${it.ref}`;
                              const ItemIcon = it.kind === 'link' ? Link2 : FileText;
                              return (
                                <button
                                  key={it.kind + it.ref}
                                  type="button"
                                  onClick={() => addToOmnibar(ref)}
                                  title={`Add ${ref} to task bar`}
                                  className="cursor-pointer inline-flex items-center gap-1 text-[10px] font-mono px-1.5 py-0.5 rounded bg-paper border border-line text-muted hover:text-azure max-w-[180px]"
                                >
                                  <ItemIcon className="w-2.5 h-2.5 text-azure shrink-0" />
                                  <span className="truncate">{it.kind === 'link' ? `@${it.ref}` : it.ref}</span>
                                </button>
                              );
                            })}
                            {p.items.length > 3 && (
                              <button
                                type="button"
                                onClick={() =>
                                  setExpandedProjects((prev) => ({ ...prev, [p.name]: !prev[p.name] }))
                                }
                                className="cursor-pointer text-[10px] font-mono px-1.5 py-0.5 rounded bg-azure-soft/60 text-azure border border-azure-line"
                              >
                                {showAllItems ? 'Show less' : `+${p.items.length - 3} more`}
                              </button>
                            )}
                          </div>
                        )}

                        <div className="flex flex-wrap items-center gap-1">
                          <select
                            value=""
                            onChange={(e) => {
                              if (e.target.value) {
                                tagItem('project', e.target.value, p.name);
                              }
                            }}
                            title={`Link another project (active or archived) as reference to ${p.name}`}
                            className="cursor-pointer text-[10px] font-mono px-1.5 py-0.5 rounded bg-paper border border-line text-muted hover:text-ink"
                          >
                            <option value="">+ link project</option>
                            {allProjects
                              .filter(
                                (other) =>
                                  other.name.toLowerCase() !== p.name.toLowerCase() &&
                                  !p.items.some(
                                    (it) => it.kind === 'project' && it.ref.toLowerCase() === other.name.toLowerCase()
                                  )
                              )
                              .map((other) => (
                                <option key={other.name} value={other.name}>
                                  📁 {other.name} {other.archived ? '(archived)' : ''}
                                </option>
                              ))}
                          </select>
                        </div>

                        {(p.tools.length > 0 || services.length > 0) && (
                          <div className="flex flex-wrap items-center gap-1">
                            {p.tools.map((t) => (
                              <span
                                key={t}
                                title={`Tasks in p:${p.name} get @${serviceAlias(t)} without mentioning it`}
                                className="inline-flex items-center gap-1 text-[10px] font-mono px-1.5 py-0.5 rounded bg-paper border border-line text-muted"
                              >
                                <Wrench className="w-2.5 h-2.5 text-apricot shrink-0" />@{serviceAlias(t)}
                                <button
                                  type="button"
                                  onClick={() => saveProject(p.name, { tools: p.tools.filter((x) => x !== t) })}
                                  title={`Detach @${serviceAlias(t)} from ${p.name}`}
                                  className="cursor-pointer hover:text-ink"
                                >
                                  <X className="w-2.5 h-2.5" />
                                </button>
                              </span>
                            ))}
                            {services.some((sv) => !p.tools.includes(sv.server)) && (
                              <select
                                value=""
                                onChange={(e) => e.target.value && saveProject(p.name, { tools: [...p.tools, e.target.value] })}
                                title={`Attach a tool: every task in p:${p.name} gets it without an @mention`}
                                className="cursor-pointer text-[10px] font-mono px-1.5 py-0.5 rounded bg-paper border border-line text-muted hover:text-ink"
                              >
                                <option value="">+ tool</option>
                                {services
                                  .filter((sv) => !p.tools.includes(sv.server))
                                  .map((sv) => (
                                    <option key={sv.server} value={sv.server}>
                                      @{sv.alias}
                                    </option>
                                  ))}
                              </select>
                            )}
                          </div>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>
          );
        })}

        {groups.length === 0 && (
          <div className="text-center py-8 rounded-2xl border border-dashed border-line bg-card/40">
            <p className="text-xs text-muted">
              {tab === 'archived'
                ? 'No archived projects.'
                : search || categoryFilter
                  ? 'No projects match your filter.'
                  : 'No projects yet. Create one above or tag a task with p:Name.'}
            </p>
          </div>
        )}
      </div>
    </div>
  );
}
