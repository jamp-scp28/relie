'use client';

import React, { useState } from 'react';
import { Handle, Position } from '@xyflow/react';
import {
  Briefcase,
  ChevronDown,
  ChevronRight,
  Code2,
  FlaskConical,
  FolderKanban,
  GraduationCap,
  Landmark,
  Plus,
  Search,
  Settings2,
  User,
} from 'lucide-react';
import type { Session } from './DeskNode';

export type CategoryProjectSummary = {
  name: string;
  sessions: Session[];
  itemCount: number;
};

export type CategoryNodeData = {
  category: string;
  projects: CategoryProjectSummary[];
  collapsed: boolean;
  onToggle: () => void;
  onSelectSession: (id: string) => void;
  onNewProjectTask: (project: string) => void;
};

const SIDES = [Position.Top, Position.Right, Position.Bottom, Position.Left];
const handle = '!bg-sun !w-2 !h-2 !border-0 !opacity-0';

export function categoryIcon(category: string) {
  const c = category.toLowerCase();
  if (c.includes('software') || c.includes('dev') || c.includes('code') || c.includes('eng')) return Code2;
  if (c.includes('personal') || c.includes('home') || c.includes('life')) return User;
  if (c.includes('business') || c.includes('work') || c.includes('client') || c.includes('company')) return Briefcase;
  if (c.includes('univ') || c.includes('study') || c.includes('course') || c.includes('school')) return GraduationCap;
  if (c.includes('research') || c.includes('lab') || c.includes('science')) return FlaskConical;
  if (c.includes('finance') || c.includes('tax') || c.includes('admin') || c.includes('bank')) return Landmark;
  if (c.includes('ops') || c.includes('operation')) return Settings2;
  return FolderKanban;
}

export default function CategoryNode({ data }: { data: CategoryNodeData }) {
  const { category, projects, collapsed, onToggle, onSelectSession, onNewProjectTask } = data;
  const [query, setQuery] = useState('');
  const [showAll, setShowAll] = useState(false);

  const Icon = categoryIcon(category);
  const totalSessions = projects.reduce((acc, p) => acc + p.sessions.length, 0);
  const workingSessions = projects.reduce((acc, p) => acc + p.sessions.filter((s) => s.status === 'running').length, 0);

  const filtered = query.trim()
    ? projects.filter((p) => p.name.toLowerCase().includes(query.trim().toLowerCase()))
    : projects;
  const visible = showAll || query.trim() ? filtered : filtered.slice(0, 5);

  return (
    <div className="group relative nodrag pointer-events-auto">
      {SIDES.map((p) => (
        <React.Fragment key={p}>
          <Handle type="target" position={p} id={`in-${p}`} className={handle} />
          <Handle type="source" position={p} id={`out-${p}`} className={handle} />
        </React.Fragment>
      ))}

      <div
        onClick={onToggle}
        title={collapsed ? `Click to expand ${projects.length} projects on the canvas` : `Click to collapse ${category} projects`}
        className={`w-[225px] cursor-pointer rounded-2xl bg-card border-2 transition shadow-[0_8px_22px_-12px_color-mix(in_srgb,var(--color-shadow)_42%,transparent)] px-3.5 py-3 ${
          workingSessions > 0
            ? 'border-apricot-line ring-2 ring-apricot-soft/70'
            : collapsed
              ? 'border-azure-line hover:border-azure bg-gradient-to-br from-card to-azure-soft/25'
              : 'border-line hover:border-azure-line'
        }`}
      >
        <div className="flex items-center gap-2.5">
          <div className="p-2 rounded-xl bg-azure-soft text-azure border border-azure-line shrink-0">
            <Icon className="w-4 h-4" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1">
              <span className="text-xs font-bold text-ink truncate flex-1">{category}</span>
              <span className="text-muted shrink-0">
                {collapsed ? <ChevronRight className="w-3.5 h-3.5" /> : <ChevronDown className="w-3.5 h-3.5" />}
              </span>
            </div>
            <p className="text-[10px] font-mono text-muted truncate mt-0.5">
              {projects.length} {projects.length === 1 ? 'project' : 'projects'} · {totalSessions} open
              {workingSessions > 0 && <span className="text-apricot font-semibold"> · {workingSessions} working</span>}
            </p>
          </div>
        </div>

        <div className="mt-2 flex items-center justify-between gap-1.5 pt-1.5 border-t border-line/60">
          <div className="flex flex-wrap gap-1 min-w-0 flex-1 overflow-hidden max-h-[20px]">
            {projects.slice(0, 3).map((p) => (
              <span key={p.name} className="text-[9px] font-mono px-1.5 py-0.2 rounded bg-paper border border-line text-muted truncate max-w-[62px]">
                {p.name}
              </span>
            ))}
            {projects.length > 3 && <span className="text-[9px] font-mono text-muted">+{projects.length - 3}</span>}
          </div>
          <span className="text-[9px] font-semibold uppercase tracking-wider px-1.5 py-0.5 rounded-md bg-paper border border-line text-azure shrink-0">
            {collapsed ? 'Expand' : 'Collapse'}
          </span>
        </div>
      </div>

      {/* Hover popover: quick jump to any project in this category, with search + expand when many */}
      <div className="nowheel nopan absolute left-1/2 -translate-x-1/2 top-full pt-2 w-[270px] z-50 grid grid-rows-[0fr] group-hover:grid-rows-[1fr] transition-[grid-template-rows] duration-300 ease-out pointer-events-none group-hover:pointer-events-auto">
        <div className="min-h-0 overflow-hidden opacity-0 group-hover:opacity-100 transition-opacity duration-300">
          <div
            onClick={(e) => e.stopPropagation()}
            className="rounded-2xl bg-card/95 backdrop-blur border border-line shadow-[0_16px_36px_-16px_color-mix(in_srgb,var(--color-shadow)_55%,transparent)] p-2 space-y-1.5"
          >
            {projects.length > 4 && (
              <div className="relative">
                <Search className="w-3 h-3 text-muted absolute left-2 top-1/2 -translate-y-1/2" />
                <input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={`Search in ${category}…`}
                  className="w-full pl-6 pr-2 py-1 text-[11px] bg-paper/70 border border-line rounded-lg text-ink focus:outline-none focus:border-azure"
                />
              </div>
            )}

            <ul className="max-h-[210px] overflow-y-auto space-y-0.5">
              {visible.map((p) => {
                const running = p.sessions.some((s) => s.status === 'running');
                const latest = p.sessions[0];
                return (
                  <li key={p.name} className="flex items-center gap-1.5 px-2 py-1 rounded-xl hover:bg-paper/70 transition">
                    <span
                      className={`w-2 h-2 rounded-full shrink-0 ${
                        running ? 'bg-apricot animate-pulse' : latest ? 'bg-azure' : 'bg-line'
                      }`}
                    />
                    <button
                      type="button"
                      onClick={() => (latest ? onSelectSession(latest.id) : onNewProjectTask(p.name))}
                      className="flex-1 min-w-0 text-left cursor-pointer"
                    >
                      <span className="block text-xs font-semibold text-ink truncate">{p.name}</span>
                      <span className="block text-[10px] text-muted font-mono">
                        {p.sessions.length} {p.sessions.length === 1 ? 'session' : 'sessions'}
                        {p.itemCount > 0 ? ` · ${p.itemCount} filed` : ''}
                      </span>
                    </button>
                    <button
                      type="button"
                      onClick={() => onNewProjectTask(p.name)}
                      title={`New task in ${p.name}`}
                      className="p-1 rounded-lg text-apricot hover:bg-apricot-soft transition cursor-pointer shrink-0"
                    >
                      <Plus className="w-3 h-3" />
                    </button>
                  </li>
                );
              })}
              {filtered.length === 0 && <li className="text-[11px] text-faint px-2 py-1">No matching projects.</li>}
            </ul>

            {filtered.length > 5 && !query.trim() && (
              <button
                type="button"
                onClick={() => setShowAll((v) => !v)}
                className="w-full py-1 text-[10px] font-mono text-azure hover:underline cursor-pointer"
              >
                {showAll ? 'Show less' : `Show all ${filtered.length} projects`}
              </button>
            )}

            <button
              type="button"
              onClick={onToggle}
              className="w-full py-1.5 rounded-xl bg-azure-soft/70 hover:bg-azure-soft text-azure text-[11px] font-semibold transition cursor-pointer"
            >
              {collapsed ? `Expand ${projects.length} projects on canvas` : `Collapse ${category} projects`}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
