'use client';

import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Brain, Cpu, Sparkles, Target, Terminal, X } from 'lucide-react';
import type { Engine, Session, SessionActions } from '../canvas/CanvasDashboard';
import { HUBS } from '../canvas/nodes/CoreNode';

import GoalPanel from './panels/GoalPanel';
import SessionPanel from './panels/SessionPanel';
import ProjectsPanel from './panels/ProjectsPanel';
import JobsPanel from './panels/JobsPanel';
import PluginsPanel from './panels/PluginsPanel';
import McpsPanel from './panels/McpsPanel';
import LibraryPanel from './panels/LibraryPanel';

import HistoryPanel from './panels/HistoryPanel';
import LinksPanel from './panels/LinksPanel';
import LaunchpadPanel from './panels/LaunchpadPanel';
import LearnPanel from './panels/LearnPanel';
import RoutinesPanel from './panels/RoutinesPanel';
import MemoriesPanel from './panels/MemoriesPanel';
import SettingsPanel from './panels/SettingsPanel';
import type { Approval } from './AgentQuestion';

interface DetailDrawerProps {
  selectedNode: { id: string; type?: string; data?: { label?: string; rev?: unknown } } | null;
  sessionId: string | null;
  goalId?: number | null;
  goalTitle?: string | null;
  liveSession?: Session;
  sessions?: Record<string, Session>;
  allApprovals?: Approval[];
  engine?: Engine;
  goalVersion?: number;
  logs: string[];
  approvals: Approval[];
  actions: SessionActions;
  counts?: Record<string, { count?: number; rev?: number }>;
  viewMode?: 'office' | 'cockpit';
  onChangeViewMode?: (m: 'office' | 'cockpit') => void;
  onOpenSession: (id: string) => void;
  onSelectHub?: (id: string) => void;
  onSelectGoal?: (id: number) => void;
  onGoalTitleChange?: (title: string | null) => void;
  onBackToDetails?: (sessionId: string, goalId?: number | null) => void;
  onClose: () => void;
  standalone?: boolean;
}

const MODAL_OPTIONS = [
  ...HUBS,
  { id: 'core-brain', label: 'Core Info', icon: Cpu },
];

export default function DetailDrawer({
  selectedNode,
  sessionId,
  goalId = null,
  goalTitle = null,
  liveSession,
  sessions = {},
  allApprovals = [],
  engine = 'claude',
  goalVersion = 0,
  logs,
  approvals,
  actions,
  counts = {},
  viewMode,
  onChangeViewMode,
  onOpenSession,
  onSelectHub,
  onSelectGoal,
  onGoalTitleChange,
  onBackToDetails,
  onClose,
  standalone = false,
}: DetailDrawerProps) {
  const ref = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const open = !!(selectedNode || sessionId || goalId != null);
  const [goalOverride, setGoalOverride] = useState<{ sessionId: string; goalId: number } | null>(null);
  const resolvedGoalId =
    liveSession?.goalId ?? (sessionId && goalOverride?.sessionId === sessionId ? goalOverride.goalId : null);

  // Press G inside a session drawer to jump back to its Goal / Session details panel.
  useEffect(() => {
    if (!open || !sessionId || !onBackToDetails) return;
    if (standalone && resolvedGoalId == null) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (e.key !== 'g' && e.key !== 'G') return;
      const el = e.target as HTMLElement | null;
      const inInput =
        el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable);
      if (inInput) return;
      // Only when the console is the topmost dialog: overlays left open behind it (Mission matrix,
      // notes) come earlier in the DOM and must not block G; dialogs opened inside it come after it.
      const dialogs = Array.from(document.querySelectorAll('[role="dialog"]'));
      if (dialogs[dialogs.length - 1] !== rootRef.current) return;
      e.preventDefault();
      onBackToDetails(sessionId, resolvedGoalId);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, sessionId, onBackToDetails, resolvedGoalId, standalone]);

  const activeId = selectedNode?.id || 'projects';

  // Keyboard navigation inside the Claude Code-style Brain Modal:
  // Up/Down or Left/Right cycles options when not typing in an input; 1-9/0 jumps directly; Esc closes.
  useEffect(() => {
    if (!open || sessionId || goalId != null || !onSelectHub) return;
    const onKeyDown = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const inInput =
        el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable);
      if (inInput) return;

      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const idx = Math.max(
          0,
          MODAL_OPTIONS.findIndex((o) => o.id === activeId)
        );
        const nextIdx =
          (idx + (e.key === 'ArrowDown' ? 1 : MODAL_OPTIONS.length - 1)) % MODAL_OPTIONS.length;
        onSelectHub(MODAL_OPTIONS[nextIdx].id);
        return;
      }

      if (/^[1-9]$/.test(e.key) && !e.ctrlKey && !e.metaKey && !e.altKey) {
        const idx = Number(e.key) - 1;
        if (MODAL_OPTIONS[idx]) {
          e.preventDefault();
          onSelectHub(MODAL_OPTIONS[idx].id);
        }
        return;
      }
      if (e.key === '0' && !e.ctrlKey && !e.metaKey && !e.altKey && MODAL_OPTIONS[9]) {
        e.preventDefault();
        onSelectHub(MODAL_OPTIONS[9].id);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, sessionId, onSelectHub, activeId]);

  const activeOption = useMemo(
    () => MODAL_OPTIONS.find((o) => o.id === activeId) ?? MODAL_OPTIONS[0],
    [activeId]
  );

  if (!open) return null;
  const id = selectedNode?.id ?? 'projects';
  const data = selectedNode?.data ?? {};
  const ask = (prompt: string) => actions.create(prompt);

  return (
    <div
      ref={rootRef}
      onClick={standalone ? undefined : onClose}
      role="dialog"
      aria-modal="true"
      className={
        standalone
          ? 'cockpit-theme fixed inset-0 z-50 bg-[#02040A] flex'
          : 'cockpit-theme fixed inset-0 z-50 bg-black/35 backdrop-blur-md flex items-center justify-center p-3 sm:p-6 animate-backdropIn'
      }
    >
      <div
        ref={ref}
        onClick={standalone ? undefined : (e) => e.stopPropagation()}
        className={
          standalone
            ? 'cockpit-glass w-full h-full overflow-hidden flex flex-col text-ink'
            : 'cockpit-glass w-full max-w-5xl h-[min(84vh,780px)] rounded-[26px] overflow-hidden flex flex-col animate-dialogIn text-ink border border-white/14 shadow-[0_32px_90px_-20px_rgba(0,0,0,0.75)]'
        }
      >
        {/* Top Claude Code-style Command Bar Header */}
        <div className="px-5 py-3.5 border-b border-white/10 bg-white/[0.03] flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-3 min-w-0">
            <div
              className={`w-8 h-8 rounded-xl bg-white/[0.07] border border-white/15 flex items-center justify-center shrink-0 ${
                !sessionId && goalId != null ? 'text-amber-300' : 'text-[#FE8585]'
              }`}
            >
              {!sessionId && goalId != null ? <Target className="w-4 h-4" /> : <Brain className="w-4 h-4" />}
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <span className="font-mono text-[10px] uppercase tracking-[0.22em] text-white/60">
                  {!sessionId && goalId != null ? `RELIE GOAL VIEW · #${goalId}` : 'RELIE BRAIN CONSOLE'}
                </span>
                <span className="px-1.5 py-0.2 rounded border border-emerald-400/35 bg-emerald-500/12 font-mono text-[9px] text-emerald-300 uppercase tracking-wider">
                  • Live
                </span>
              </div>
              <h2 className="text-sm sm:text-base font-light tracking-tight text-white truncate">
                {sessionId
                  ? liveSession?.title ?? 'Agent Session'
                  : goalId != null
                    ? goalTitle ?? `Goal #${goalId}`
                    : activeOption?.label ?? data.label ?? 'Relie Core'}
              </h2>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0 font-mono text-[10px] text-white/65">
            {!sessionId && goalId == null && (
              <span className="hidden md:inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-white/[0.04] border border-white/10">
                <Terminal className="w-3 h-3 text-sky-300" />
                <span>↑/↓ or 1–0 to select</span>
              </span>
            )}
            {!sessionId && goalId != null && onSelectHub && (
              <button
                type="button"
                onClick={() => onSelectHub('projects')}
                title="Switch to Relie Brain Console"
                className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-xl bg-white/[0.05] hover:bg-white/[0.12] border border-white/12 text-white/80 hover:text-white transition cursor-pointer"
              >
                <Brain className="w-3.5 h-3.5 text-[#FE8585]" />
                <span>Brain</span>
              </button>
            )}
            {sessionId && onBackToDetails && (!standalone || resolvedGoalId != null) && (
              <button
                type="button"
                onClick={() => onBackToDetails(sessionId, resolvedGoalId)}
                title={
                  resolvedGoalId != null
                    ? `Back to Goal #${resolvedGoalId} details (G)`
                    : 'Back to session details panel (G)'
                }
                className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-xl bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/35 text-amber-200 hover:text-white transition cursor-pointer"
              >
                <Target className="w-3.5 h-3.5 text-amber-300" />
                <span>{resolvedGoalId != null ? `Goal #${resolvedGoalId}` : 'Details'}</span>
                <kbd className="text-[10px] px-1 rounded bg-white/10 text-amber-100/90">G</kbd>
              </button>
            )}
            <button
              type="button"
              onClick={onClose}
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-xl bg-white/[0.05] hover:bg-white/[0.12] border border-white/12 text-white/80 hover:text-white transition cursor-pointer"
            >
              <kbd className="text-[10px]">Esc</kbd>
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Modal Body: Session Console, Goal View, or Brain Hub Selector */}
        {sessionId ? (
          <div className="flex-1 min-h-0 flex flex-col overflow-hidden bg-transparent">
            <SessionPanel
              key={sessionId}
              id={sessionId}
              live={liveSession}
              logs={logs}
              approvals={approvals}
              actions={actions}
              onGoalChanged={(gid) => setGoalOverride({ sessionId, goalId: gid })}
              onBackToDetails={onBackToDetails}
            />
          </div>
        ) : goalId != null ? (
          <div className="flex-1 min-h-0 flex flex-col overflow-hidden bg-transparent">
            <GoalPanel
              key={goalId}
              goalId={goalId}
              sessions={sessions}
              approvals={allApprovals}
              engine={engine}
              version={goalVersion}
              onOpenSession={onOpenSession}
              onSelectGoal={onSelectGoal}
              onTitleChange={onGoalTitleChange}
            />
          </div>
        ) : (
          <div className="flex-1 min-h-0 flex flex-col md:flex-row overflow-hidden">
            {/* Left Option List (Claude Code style interactive menu) */}
            {onSelectHub && (
              <aside className="w-full md:w-60 shrink-0 border-b md:border-b-0 md:border-r border-white/10 bg-white/[0.02] p-2.5 flex md:flex-col gap-1 overflow-x-auto md:overflow-y-auto">
                <div className="hidden md:flex items-center justify-between px-2.5 py-1.5 text-[10px] font-mono uppercase tracking-widest text-white/50">
                  <span>System Modules</span>
                  <span>Ctrl+B</span>
                </div>
                {MODAL_OPTIONS.map(({ id: hubId, label, icon: Icon }, idx) => {
                  const isSelected = id === hubId;
                  const count = counts[hubId]?.count;
                  const keyHint = idx < 9 ? String(idx + 1) : idx === 9 ? '0' : null;
                  return (
                    <button
                      key={hubId}
                      type="button"
                      onClick={() => onSelectHub(hubId)}
                      className={`group w-auto md:w-full shrink-0 px-3 py-2 rounded-xl text-xs font-medium flex items-center justify-between gap-2.5 transition cursor-pointer border ${
                        isSelected
                          ? 'bg-white/[0.10] text-white border-white/25 shadow-[0_0_20px_rgba(255,255,255,0.06)]'
                          : 'bg-transparent text-white/75 hover:text-white hover:bg-white/[0.05] border-transparent'
                      }`}
                    >
                      <span className="flex items-center gap-2.5 min-w-0">
                        <span
                          className={`font-mono text-[10px] w-4 text-left ${
                            isSelected ? 'text-amber-300 font-bold' : 'text-white/45'
                          }`}
                        >
                          {isSelected ? '❯' : keyHint ?? '·'}
                        </span>
                        <Icon
                          className={`w-3.5 h-3.5 shrink-0 ${
                            isSelected ? 'text-amber-300' : 'text-white/65 group-hover:text-white'
                          }`}
                        />
                        <span className="truncate font-medium">{label}</span>
                      </span>
                      {count !== undefined && (
                        <span
                          className={`font-mono text-[10px] px-1.5 py-0.2 rounded-md shrink-0 ${
                            isSelected
                              ? 'bg-white/15 text-white border border-white/25'
                              : 'bg-white/[0.06] text-white/65'
                          }`}
                        >
                          {count}
                        </span>
                      )}
                    </button>
                  );
                })}
              </aside>
            )}

            {/* Right Content Pane */}
            <div
              className={
                id === 'settings'
                  ? 'flex-1 min-h-0 flex flex-col overflow-hidden bg-transparent'
                  : 'flex-1 min-h-0 overflow-y-auto p-5 bg-transparent'
              }
            >
              {id === 'projects' && <ProjectsPanel version={data.rev} onCloseDrawer={onClose} />}
              {id === 'jobs' && <JobsPanel version={data.rev} onAsk={ask} />}
              {id === 'plugins' && <PluginsPanel version={data.rev} onAsk={ask} />}
              {id === 'mcps' && <McpsPanel version={data.rev} onAsk={ask} />}
              {id === 'library' && <LibraryPanel version={data.rev} onTidy={actions.create} onAsk={ask} />}
              {id === 'links' && <LinksPanel version={data.rev} onAsk={ask} />}
              {id === 'launchpad' && <LaunchpadPanel version={data.rev} onPrompt={actions.create} />}
              {id === 'history' && <HistoryPanel version={data.rev} onOpen={onOpenSession} />}
              {id === 'learn' && <LearnPanel version={data.rev} onAsk={ask} />}
              {id === 'routines' && <RoutinesPanel version={data.rev} onAsk={ask} />}
              {id === 'memories' && <MemoriesPanel version={data.rev} onAsk={ask} />}
              {id === 'settings' && (
                <SettingsPanel
                  version={data.rev}
                  viewMode={viewMode}
                  onChangeViewMode={onChangeViewMode}
                  onNavigateHub={onSelectHub}
                />
              )}
              {id === 'core-brain' && (
                <div className="space-y-4">
                  <div className="cockpit-glass-card rounded-2xl p-4 space-y-2.5">
                    <div className="flex items-center gap-2 text-sky-300 font-mono text-xs font-bold uppercase tracking-wider">
                      <Sparkles className="w-4 h-4" />
                      <span>Relie Autonomous Engine Architecture</span>
                    </div>
                    <p className="text-xs text-ink leading-relaxed">
                      Every prompt hires an agent (<code className="font-mono text-apricot">claude -p</code> or{' '}
                      <code className="font-mono text-azure">agy</code>) that works inside <code className="font-mono">workspace/</code>{' '}
                      at its own project sector. Several can run at once; click a radar target or project desk to read its Living Context (
                      <code className="font-mono">next/&lt;Project&gt;.md</code>), answer its A/B/C decision gates, or steer it directly.
                    </p>
                    <p className="text-xs text-muted leading-relaxed">
                      Sessions, the Library FTS5 index, and spaced-repetition flashcards live in{' '}
                      <code className="font-mono">workspace/relie.db</code>, served by the Rust server (
                      <code className="font-mono">relie/server</code>).
                    </p>
                  </div>
                  {onSelectHub && (
                    <div className="grid grid-cols-2 sm:grid-cols-3 gap-2.5">
                      {HUBS.map(({ id: hubId, label, icon: Icon }) => (
                        <button
                          key={hubId}
                          type="button"
                          onClick={() => onSelectHub(hubId)}
                          className="cockpit-glass-card hover:border-sky-400/50 rounded-xl p-3 text-left flex items-center justify-between gap-2.5 cursor-pointer transition"
                        >
                          <span className="flex items-center gap-2 min-w-0">
                            <Icon className="w-4 h-4 text-sky-300 shrink-0" />
                            <span className="text-xs font-semibold text-white truncate">{label}</span>
                          </span>
                          {counts[hubId]?.count !== undefined && (
                            <span className="font-mono text-[10px] px-1.5 py-0.2 rounded bg-white/10 text-[#B6DFED]">
                              {counts[hubId].count}
                            </span>
                          )}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
