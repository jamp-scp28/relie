'use client';

import React, { useState, useMemo } from 'react';
import { Handle, Position } from '@xyflow/react';
import { Building2, Plus, ChevronDown, ChevronRight, Armchair } from 'lucide-react';
import type { ProjectItem } from '../../drawer/ProjectTag';
import MeetingRoom from './MeetingRoom';
import { CHAIRS } from '@/lib/seats';

import { DeskView, type Session } from './DeskNode';

export type OfficeNodeData = {
  working: number;
  total: number;
  sessions: Session[];
  projectItems?: ProjectItem[];
  logs: Record<string, string[]>;
  selectedId: string | null;
  onSelectSession: (id: string) => void;
  onCloseSession: (id: string) => void;
  onNewTask: (project?: string) => void;
};

// The floor the cubicles sit on. Sized dynamically to hold general and project cubicles.
export default function OfficeNode({ data }: { data: OfficeNodeData }) {
  const {
    working,
    total,
    sessions = [],
    projectItems = [],
    logs = {},
    selectedId,
    onSelectSession,
    onCloseSession,
    onNewTask,
  } = data;

  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [showAddProject, setShowAddProject] = useState(false);
  const [newProjectName, setNewProjectName] = useState('');

  const toggleCubicle = (key: string) => {
    setCollapsed((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  // Partition sessions into General vs specific project cubicles
  const { general, projects } = useMemo(() => {
    const gen: Session[] = [];
    const projs: Record<string, Session[]> = {};

    for (const s of sessions) {
      const p = s.project?.trim();
      if (!p || p.toLowerCase() === 'general') {
        gen.push(s);
      } else {
        if (!projs[p]) projs[p] = [];
        projs[p].push(s);
      }
    }

    // a project with filed links/files but no agents still gets its cubicle
    for (const i of projectItems) projs[i.project] ??= [];
    return { general: gen, projects: projs };
  }, [sessions, projectItems]);

  const projectKeys = Object.keys(projects).sort((a, b) => a.localeCompare(b));

  const handleCreateProject = (e: React.FormEvent) => {
    e.preventDefault();
    const clean = newProjectName.trim();
    if (!clean) return;
    setShowAddProject(false);
    setNewProjectName('');
    onNewTask?.(clean);
  };

  return (
    <div className="office-floor w-full min-w-[540px] max-w-[820px] rounded-2xl border-2 border-dashed border-apricot-line bg-[#f4ecd9]/60 p-4 space-y-4">
      <Handle type="target" position={Position.Right} id="right" className="!bg-sun !w-2 !h-2 !border-0" />

      {/* Office Header */}
      <div className="flex items-center justify-between gap-3 text-xs text-ink pb-1 border-b border-apricot-line/40">
        <div className="flex items-center gap-2">
          <Building2 className="w-4 h-4 text-apricot" />
          <span className="font-bold text-sm">Office</span>
          <span className="font-mono text-muted text-[11px]">
            <span className={working ? 'text-apricot font-semibold' : ''}>{working} working</span> · {total} open
          </span>
        </div>

        <div className="flex items-center gap-2">
          {showAddProject ? (
            <form onSubmit={handleCreateProject} className="flex items-center gap-1.5">
              <input
                autoFocus
                type="text"
                value={newProjectName}
                onChange={(e) => setNewProjectName(e.target.value)}
                placeholder="Project name (e.g. Redhuellas)…"
                className="bg-card border border-azure rounded-lg px-2 py-0.5 text-xs text-ink focus:outline-none"
              />
              <button
                type="submit"
                className="px-2 py-0.5 rounded-lg bg-azure text-white text-[11px] font-semibold hover:bg-azure/85 transition"
              >
                Create
              </button>
              <button
                type="button"
                onClick={() => setShowAddProject(false)}
                className="px-1 text-muted hover:text-ink text-xs"
              >
                ✕
              </button>
            </form>
          ) : (
            <button
              onClick={() => setShowAddProject(true)}
              className="flex items-center gap-1 px-2 py-1 rounded-lg bg-card/80 border border-line text-[11px] font-semibold text-muted hover:text-ink hover:border-azure-line transition"
              title="Add a new project cubicle"
            >
              <Plus className="w-3 h-3 text-azure" />
              <span>Project</span>
            </button>
          )}
        </div>
      </div>

      {total === 0 && (
        <div className="p-8 text-center space-y-2">
          <p className="text-xs text-muted font-medium">Empty office. No agents are currently working.</p>
          <p className="text-[11px] text-faint">
            Give Relie a task above (e.g. <span className="font-mono text-ink">p:Redhuellas build login page</span>) to hire an agent into a cubicle.
          </p>
        </div>
      )}

      {/* CUBICLES LIST */}
      <div className="space-y-4">
        {/* 1. GENERAL CUBICLE */}
        {(general.length > 0 || total > 0) && (
          <div
            className={`rounded-2xl border transition shadow-sm ${
              collapsed['__general__']
                ? 'bg-card/75 border-line/70 hover:border-line'
                : 'bg-card border-line'
            }`}
          >
            {/* Cubicle Room Header */}
            <div className="p-3 flex items-center justify-between gap-2 border-b border-line/50">
              <button
                onClick={() => toggleCubicle('__general__')}
                className="flex items-center gap-2 flex-1 text-left min-w-0"
              >
                <div className="w-6 h-6 rounded-lg bg-apricot-soft border border-apricot-line flex items-center justify-center shrink-0">
                  <Building2 className="w-3.5 h-3.5 text-apricot" />
                </div>
                <div>
                  <div className="flex items-center gap-2">
                    <span className="font-bold text-xs text-ink">General</span>
                    <span className="text-[10px] px-1.5 py-0.2 rounded-full font-mono bg-paper border border-line text-muted">
                      {general.length} {general.length === 1 ? 'worker' : 'workers'}
                    </span>
                    {general.some((s) => s.status === 'running') && (
                      <span className="w-2 h-2 rounded-full bg-apricot animate-pulse" title="Active work in progress" />
                    )}
                  </div>
                  <p className="text-[10px] text-muted truncate">Default bullpen for standalone and quick tasks</p>
                </div>
              </button>

              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  onClick={() => onNewTask?.()}
                  className="flex items-center gap-1 px-2 py-1 rounded-lg bg-paper hover:bg-paper/80 border border-line text-[11px] font-semibold text-ink transition"
                  title="Hire a new agent in General"
                >
                  <Plus className="w-3 h-3 text-apricot" />
                  <span>Task</span>
                </button>
                <button
                  onClick={() => toggleCubicle('__general__')}
                  className="p-1 rounded text-muted hover:text-ink transition"
                  title={collapsed['__general__'] ? 'Expand cubicle' : 'Collapse cubicle'}
                >
                  {collapsed['__general__'] ? <ChevronRight className="w-4 h-4" /> : <ChevronDown className="w-4 h-4" />}
                </button>
              </div>
            </div>

            {/* Cubicle Desks (Expanded) */}
            {!collapsed['__general__'] && (
              <div className="p-3">
                {general.length > 0 ? (
                  <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-3">
                    {general.map((s) => (
                      <DeskView
                        key={s.id}
                        session={s}
                        log={logs[s.id]?.at(-1)}
                        selected={s.id === selectedId}
                        onSelect={() => onSelectSession(s.id)}
                        close={onCloseSession}
                      />
                    ))}
                  </div>
                ) : (
                  <p className="text-[11px] text-faint py-3 text-center">
                    No active workers in General. Click &quot;+ Task&quot; to hire an agent.
                  </p>
                )}
              </div>
            )}
          </div>
        )}

        {/* 2. PROJECT CUBICLES (e.g. Redhuellas) */}
        {projectKeys.map((proj) => {
          const projsSessions = projects[proj] || [];
          const isCollapsed = !!collapsed[proj];
          const hasWorking = projsSessions.some((s) => s.status === 'running');

          return (
            <div
              key={proj}
              className={`rounded-2xl border transition shadow-sm ${
                isCollapsed
                  ? 'bg-card/75 border-azure-line/50 hover:border-azure-line'
                  : 'bg-card border-azure-line/80'
              }`}
            >
              {/* Cubicle Room Header */}
              <div className="p-3 flex items-center justify-between gap-2 border-b border-line/50">
                <button
                  onClick={() => toggleCubicle(proj)}
                  className="flex items-center gap-2 flex-1 text-left min-w-0"
                >
                  <div className="w-6 h-6 rounded-lg bg-azure-soft border border-azure-line flex items-center justify-center shrink-0">
                    <Armchair className="w-3.5 h-3.5 text-azure" />
                  </div>
                  <div>
                    <div className="flex items-center gap-2">
                      <span className="font-bold text-xs text-ink">{proj}</span>
                      <span className="text-[10px] px-1.5 py-0.2 rounded-full font-mono bg-azure-soft text-azure border border-azure-line">
                        {projsSessions.length} {projsSessions.length === 1 ? 'agent' : 'agents'}
                      </span>
                      {hasWorking && (
                        <span className="w-2 h-2 rounded-full bg-azure animate-pulse" title="Active work in progress" />
                      )}
                    </div>
                    <p className="text-[10px] text-muted truncate">
                      Meeting room · {Math.min(projsSessions.length, CHAIRS)}/{CHAIRS} chairs
                      {projsSessions.length > CHAIRS ? ` · ${projsSessions.length - CHAIRS} left the table` : ''}
                    </p>
                  </div>
                </button>

                <div className="flex items-center gap-1.5 shrink-0">
                  <button
                    onClick={() => onNewTask?.(proj)}
                    className="flex items-center gap-1 px-2.5 py-1 rounded-lg bg-azure-soft hover:bg-azure-soft/80 border border-azure-line text-[11px] font-semibold text-azure transition"
                    title={`Hire a new agent for project ${proj}`}
                  >
                    <Plus className="w-3 h-3 text-azure" />
                    <span>New in {proj}</span>
                  </button>
                  <button
                    onClick={() => toggleCubicle(proj)}
                    className="p-1 rounded text-muted hover:text-ink transition"
                    title={isCollapsed ? 'Expand cubicle' : 'Collapse cubicle'}
                  >
                    {isCollapsed ? <ChevronRight className="w-4 h-4" /> : <ChevronDown className="w-4 h-4" />}
                  </button>
                </div>
              </div>

              {/* Meeting room (Expanded) */}
              {!isCollapsed && (
                <div className="p-3">
                  <MeetingRoom
                    sessions={projsSessions}
                    items={projectItems.filter((i) => i.project === proj)}
                    logs={logs}
                    selectedId={selectedId}
                    onSelect={onSelectSession}
                    close={onCloseSession}
                  />
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}


