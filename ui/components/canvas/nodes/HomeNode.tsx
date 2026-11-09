'use client';

import React, { useState } from 'react';
import { Handle, Position } from '@xyflow/react';
import {
  Archive,
  ArchiveRestore,
  ChevronDown,
  ChevronUp,
  FolderKanban,
  Home,
  Layers,
  Plus,
  Search,
  X,
} from 'lucide-react';
import { PROJECT_CATEGORIES, type ProjectMeta } from '../../drawer/ProjectTag';

export type HomeNodeData = {
  projects: number;
  sessions: number;
  working: number;
  categories: string[];
  activeCategory: string;
  onCategoryChange: (cat: string) => void;
  groupByCategory: boolean;
  onToggleGroupByCategory: () => void;
  allCategoriesCollapsed: boolean;
  onToggleAllCategories: () => void;
  searchQuery: string;
  onSearchChange: (q: string) => void;
  archivedProjects: ProjectMeta[];
  showArchivedOnCanvas: boolean;
  onToggleShowArchived: () => void;
  onUnarchiveProject: (name: string) => void;
  onNewProject: (name: string, category: string) => void;
  onOpenProjectsDrawer: () => void;
};

const SIDES = [Position.Top, Position.Right, Position.Bottom, Position.Left];
const handle = '!bg-sun !w-2 !h-2 !border-0 !opacity-0';

// The center of the canvas: summary, search, category grouping/filtering, archive restore, and new project creation.
export default function HomeNode({ data }: { data: HomeNodeData }) {
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState('');
  const [category, setCategory] = useState('');
  const [showArchiveList, setShowArchiveList] = useState(false);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const clean = name.trim().replace(/^p:/i, '');
    if (!clean) return;
    data.onNewProject(clean, category.trim());
    setName('');
    setCategory('');
    setAdding(false);
  };

  // Merge user-defined categories with preset categories so the filter dropdown is always useful
  const allCategoryOptions = Array.from(new Set([...data.categories, ...PROJECT_CATEGORIES]));
  const archivedCount = data.archivedProjects.length;

  return (
    <div className="nodrag pointer-events-auto w-[290px] rounded-3xl bg-card border-2 border-apricot-line shadow-[0_8px_24px_-12px_color-mix(in_srgb,var(--color-shadow)_35%,transparent)] px-4 py-3.5 cursor-default">
      {SIDES.map((p) => (
        <Handle key={p} type="source" position={p} id={p} className={handle} />
      ))}

      <div className="flex items-center gap-2.5">
        <div className="p-2 bg-gradient-to-tr from-sun to-amber-300 text-ink rounded-2xl shrink-0">
          <Home className="w-5 h-5" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-1">
            <h2 className="text-base font-bold text-ink tracking-tight leading-tight">Home</h2>
            <button
              type="button"
              onClick={data.onOpenProjectsDrawer}
              title="Open Projects hub (categories, search, archive)"
              className="cursor-pointer inline-flex items-center gap-1 text-[10px] font-mono px-2 py-0.5 rounded-full bg-paper border border-line text-muted hover:text-azure hover:border-azure-line transition"
            >
              <FolderKanban className="w-2.5 h-2.5 text-azure" /> Projects
            </button>
          </div>
          <p className="text-[11px] text-muted font-mono truncate">
            {data.projects} {data.projects === 1 ? 'project' : 'projects'} · {data.sessions} open
            {data.working > 0 && <span className="text-apricot font-semibold"> · {data.working} working</span>}
          </p>
        </div>
      </div>

      {/* Search projects & sessions */}
      <div className="mt-2.5 relative">
        <Search className="w-3.5 h-3.5 text-muted absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
        <input
          value={data.searchQuery}
          onChange={(e) => data.onSearchChange(e.target.value)}
          placeholder="Search projects, categories, tasks…"
          className="w-full pl-7 pr-6 py-1 bg-paper/70 border border-line rounded-xl text-xs text-ink placeholder:text-faint focus:outline-none focus:border-azure"
        />
        {data.searchQuery && (
          <button
            type="button"
            onClick={() => data.onSearchChange('')}
            className="cursor-pointer absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-ink"
          >
            <X className="w-3 h-3" />
          </button>
        )}
      </div>

      {/* Category filter + Group by category + Collapse/Expand controls */}
      <div className="mt-2 flex items-center gap-1">
        <select
          value={data.activeCategory}
          onChange={(e) => data.onCategoryChange(e.target.value)}
          className="flex-1 min-w-0 bg-paper/70 border border-line rounded-lg px-2 py-1 text-[11px] text-ink font-medium focus:outline-none focus:border-azure cursor-pointer"
        >
          <option value="">All categories</option>
          {allCategoryOptions.map((c) => (
            <option key={c} value={c}>
              {c}
            </option>
          ))}
          <option value="__uncategorized__">Uncategorized</option>
        </select>

        <button
          type="button"
          onClick={data.onToggleGroupByCategory}
          title={data.groupByCategory ? 'Grouped by category on canvas (click for flat ring)' : 'Group projects by category on canvas'}
          className={`cursor-pointer px-2 py-1 rounded-lg border text-[10px] font-mono inline-flex items-center gap-1 transition shrink-0 ${
            data.groupByCategory
              ? 'bg-azure-soft text-azure border-azure-line font-semibold'
              : 'bg-paper/60 text-muted border-line hover:text-ink'
          }`}
        >
          <Layers className="w-3 h-3" /> Group
        </button>

        {data.groupByCategory && !data.activeCategory && (
          <button
            type="button"
            onClick={data.onToggleAllCategories}
            title={data.allCategoriesCollapsed ? 'Expand all category groups on canvas' : 'Collapse all category groups on canvas'}
            className="cursor-pointer px-1.5 py-1 rounded-lg bg-paper/60 border border-line text-[10px] font-mono text-muted hover:text-azure transition shrink-0"
          >
            {data.allCategoriesCollapsed ? <ChevronDown className="w-3.5 h-3.5" /> : <ChevronUp className="w-3.5 h-3.5" />}
          </button>
        )}
      </div>

      {/* New project form (with optional category) */}
      {adding ? (
        <form onSubmit={submit} className="mt-2.5 p-2 rounded-2xl bg-paper/70 border border-azure-line space-y-1.5">
          <input
            autoFocus
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && setAdding(false)}
            placeholder="Project name (e.g. Redhuellas)"
            className="w-full bg-card border border-line rounded-lg px-2 py-1 text-xs text-ink font-mono focus:outline-none focus:border-azure"
          />
          <input
            list="home-project-categories"
            value={category}
            onChange={(e) => setCategory(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && setAdding(false)}
            placeholder="Category (e.g. Software Development)"
            className="w-full bg-card border border-line rounded-lg px-2 py-1 text-[11px] text-ink focus:outline-none focus:border-azure"
          />
          <datalist id="home-project-categories">
            {PROJECT_CATEGORIES.map((c) => (
              <option key={c} value={c} />
            ))}
          </datalist>
          <div className="flex items-center justify-end gap-1.5 pt-0.5">
            <button
              type="button"
              onClick={() => setAdding(false)}
              className="px-2 py-1 rounded-lg text-[11px] text-muted hover:text-ink cursor-pointer"
            >
              Cancel
            </button>
            <button
              type="submit"
              className="px-2.5 py-1 rounded-lg bg-azure text-white text-[11px] font-semibold hover:bg-azure/85 transition cursor-pointer"
            >
              Create project
            </button>
          </div>
        </form>
      ) : (
        <div className="mt-2.5 flex items-center gap-1.5">
          <button
            onClick={() => setAdding(true)}
            title="Create a project with an optional category"
            className="flex-1 cursor-pointer flex items-center justify-center gap-1.5 py-1.5 rounded-xl bg-apricot-soft border border-apricot-line text-xs font-semibold text-apricot hover:bg-sun/40 transition"
          >
            <Plus className="w-3.5 h-3.5" /> New project
          </button>

          <button
            type="button"
            onClick={() => setShowArchiveList((v) => !v)}
            title="View or restore archived projects"
            className={`cursor-pointer px-2.5 py-1.5 rounded-xl border text-xs font-mono inline-flex items-center gap-1 transition ${
              showArchiveList || data.showArchivedOnCanvas
                ? 'bg-azure-soft text-azure border-azure-line font-semibold'
                : 'bg-paper/70 text-muted border-line hover:text-ink'
            }`}
          >
            <Archive className="w-3.5 h-3.5" /> {archivedCount}
          </button>
        </div>
      )}

      {/* Expandable Archived Projects drawer right inside HomeNode */}
      {showArchiveList && (
        <div className="nowheel mt-2 pt-2 border-t border-line/70 space-y-1.5">
          <div className="flex items-center justify-between text-[10px] font-mono text-muted px-0.5">
            <span>Archived projects ({archivedCount})</span>
            {archivedCount > 0 && (
              <button
                type="button"
                onClick={data.onToggleShowArchived}
                className="cursor-pointer text-azure hover:underline"
              >
                {data.showArchivedOnCanvas ? 'Hide on canvas' : 'Show on canvas'}
              </button>
            )}
          </div>
          {archivedCount === 0 ? (
            <p className="text-[11px] text-faint px-1 py-1">
              No archived projects yet. Click the archive icon on any project card to hide it from the UI.
            </p>
          ) : (
            <ul className="max-h-[140px] overflow-y-auto space-y-1">
              {data.archivedProjects.map((p) => (
                <li
                  key={p.name}
                  className="flex items-center justify-between gap-2 px-2 py-1 rounded-xl bg-paper/70 border border-line/70 text-xs"
                >
                  <div className="min-w-0 flex-1">
                    <span className="font-semibold text-ink truncate block">{p.name}</span>
                    {p.category && <span className="text-[9px] font-mono text-muted truncate block">{p.category}</span>}
                  </div>
                  <button
                    type="button"
                    onClick={() => data.onUnarchiveProject(p.name)}
                    title={`Unarchive ${p.name}`}
                    className="cursor-pointer shrink-0 inline-flex items-center gap-1 px-2 py-0.5 rounded-lg bg-azure-soft text-azure border border-azure-line text-[10px] font-semibold hover:bg-azure hover:text-white transition"
                  >
                    <ArchiveRestore className="w-3 h-3" /> Restore
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}
