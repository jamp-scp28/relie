'use client';

// The Mission & Goals Matrix: the centred overlay of goals, decisions and priorities that the cockpit
// opens over the radar (Ctrl+M / M). Extracted from CockpitRadarView; the parent decides when it shows
// (`!hyperfocus && leftPanelOpen && !currentTarget`) and owns the data and the API calls, this component
// owns only its own display toggles (closed goals, parked ideas, the reopen-reason field).

import React, { useState } from 'react';
import {
  ArrowUpRight,
  CalendarDays,
  CheckCircle2,
  Clock,
  Lightbulb,
  Play,
  Plus,
  RotateCcw,
  X,
} from 'lucide-react';
import { usePersistedState } from '@/lib/persisted';
import type { Engine } from './CanvasDashboard';
import type { RadarTarget, TargetKind } from './CockpitRadarView';

// Shared radar palettes. CockpitRadarView still keeps its own copies of these; once it renders this
// overlay it can import them from here instead.
export const KIND_COLOR: Record<
  TargetKind,
  { hex: string; glow: string; badge: string; text: string; border: string; dot: string }
> = {
  drift: {
    hex: '#FD6E6E',
    glow: 'rgba(253, 110, 110, 0.55)',
    badge: 'bg-[#FD6E6E]/15 text-[#FE8585] border-[#FD6E6E]/40',
    text: 'text-[#FE8585]',
    border: 'border-[#FD6E6E]/40',
    dot: 'bg-[#FD6E6E]',
  },
  ask: {
    hex: '#FBBF24',
    glow: 'rgba(251, 191, 36, 0.55)',
    badge: 'bg-amber-500/15 text-amber-300 border-amber-400/40',
    text: 'text-amber-300',
    border: 'border-amber-400/40',
    dot: 'bg-amber-400',
  },
  gate: {
    hex: '#F472B6',
    glow: 'rgba(244, 114, 182, 0.55)',
    badge: 'bg-pink-500/15 text-pink-300 border-pink-400/40',
    text: 'text-pink-300',
    border: 'border-pink-400/40',
    dot: 'bg-pink-400',
  },
  steps: {
    hex: '#34D399',
    glow: 'rgba(52, 211, 153, 0.52)',
    badge: 'bg-emerald-500/15 text-emerald-300 border-emerald-400/40',
    text: 'text-emerald-300',
    border: 'border-emerald-400/40',
    dot: 'bg-emerald-400',
  },
  deadline: {
    hex: '#FB923C',
    glow: 'rgba(251, 146, 60, 0.52)',
    badge: 'bg-orange-500/15 text-orange-300 border-orange-400/40',
    text: 'text-orange-300',
    border: 'border-orange-400/40',
    dot: 'bg-orange-400',
  },
  running: {
    hex: '#38BDF8',
    glow: 'rgba(56, 189, 248, 0.52)',
    badge: 'bg-sky-500/15 text-sky-300 border-sky-400/40',
    text: 'text-sky-300',
    border: 'border-sky-400/40',
    dot: 'bg-sky-400',
  },
  goal: {
    hex: '#93C5FD',
    glow: 'rgba(147, 197, 253, 0.38)',
    badge: 'bg-white/[0.07] text-sky-200 border-white/15',
    text: 'text-sky-200',
    border: 'border-white/15',
    dot: 'bg-sky-300',
  },
  idle: {
    hex: '#64748B',
    glow: 'rgba(100, 116, 139, 0.28)',
    badge: 'bg-white/[0.05] text-white/70 border-white/10',
    text: 'text-white/70',
    border: 'border-white/10',
    dot: 'bg-slate-400',
  },
};

export const GOAL_STATUS_BADGE: Record<string, { label: string; cls: string; dot: string }> = {
  waiting: {
    label: 'WAITING ON YOU',
    cls: 'bg-amber-500/15 text-amber-300 border-amber-400/40',
    dot: 'bg-amber-400',
  },
  blocked: {
    label: 'BLOCKED',
    cls: 'bg-[#FD6E6E]/15 text-[#FE8585] border-[#FD6E6E]/45',
    dot: 'bg-[#FD6E6E]',
  },
  reopened: {
    label: 'REOPENED',
    cls: 'bg-orange-500/15 text-orange-300 border-orange-400/40',
    dot: 'bg-orange-400',
  },
  working: {
    label: 'WORKING',
    cls: 'bg-sky-500/15 text-sky-300 border-sky-400/40',
    dot: 'bg-sky-400',
  },
  open: {
    label: 'OPEN',
    cls: 'bg-white/[0.06] text-white/75 border-white/15',
    dot: 'bg-white/60',
  },
  done: {
    label: 'DONE',
    cls: 'bg-emerald-500/15 text-emerald-300 border-emerald-400/40',
    dot: 'bg-emerald-400',
  },
  dropped: {
    label: 'DROPPED',
    cls: 'bg-white/[0.04] text-white/45 border-white/10',
    dot: 'bg-white/30',
  },
};

export const PRIORITY_META = {
  1: { label: 'P1 · High', cls: 'bg-orange-500/15 text-orange-300 border-orange-400/40', dot: 'bg-orange-400' },
  2: { label: 'P2 · Med', cls: 'bg-sky-500/15 text-sky-300 border-sky-400/40', dot: 'bg-sky-400' },
  3: { label: 'P3 · Low', cls: 'bg-white/[0.06] text-white/65 border-white/14', dot: 'bg-white/45' },
} as const;

export type MatrixTab = 'all' | 'decisions' | 'goals' | 'priorities';

const MATRIX_TABS: readonly { id: MatrixTab; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'decisions', label: 'Decide' },
  { id: 'goals', label: 'Goals' },
  { id: 'priorities', label: 'Tasks' },
];

export type MatrixStatusTelemetry = {
  waiting: number;
  blocked: number;
  reopened: number;
  working: number;
  open: number;
  gates: number;
  steps: number;
  priorities: number;
  parked: number;
};

/** The fields of a closed (done/dropped) goal the matrix lists; the cockpit's Goal satisfies it. */
export type MatrixClosedGoal = {
  id: number;
  project: string | null;
  title: string;
  status: string;
};

/** The fields of a parked idea the matrix lists; the cockpit's Parked satisfies it. */
export type MatrixParkedIdea = {
  id: number;
  project: string | null;
  text: string;
};

/** Draft of the quick "Add priority" footer. Kept by the parent so it survives closing the overlay. */
export type QuickPriorityDraft = {
  title: string;
  due: string;
  time: string;
  /** Sector the new priority lands in; '' = follow the current sector filter. */
  project: string;
  priority: 1 | 2 | 3;
};

export type MissionMatrixOverlayProps = {
  engine: Engine;
  /** Count shown next to the title (all visible radar targets, before the tab filter). */
  visibleCount: number;
  /** Something needs the user: the telemetry wave turns orange. */
  needsAttention: boolean;
  statusTelemetry: MatrixStatusTelemetry;
  tab: MatrixTab;
  onTabChange: (tab: MatrixTab) => void;
  /** Targets for the current tab. */
  targets: RadarTarget[];
  pinnedId: string | null;
  /** A row was clicked: the parent pins it and shows its card. */
  onSelectTarget: (id: string) => void;
  /** Finished-but-unseen chats per goal id. */
  goalUnseen: Record<number, number>;
  /** Goals with a batch wave running (purple/rose accents). */
  waveGoalIds: Set<number>;
  closedGoals: MatrixClosedGoal[];
  parked: MatrixParkedIdea[];
  sectorFilter: string | null;
  activeSectors: string[];
  draft: QuickPriorityDraft;
  onDraftChange: (patch: Partial<QuickPriorityDraft>) => void;
  onAddPriority: (e: React.FormEvent) => void;
  onClose: () => void;
  onOpenOmnibar?: () => void;
  onReopenGoal: (goalId: number, reason: string) => Promise<void> | void;
  onLaunchParked: (idea: MatrixParkedIdea) => Promise<void> | void;
  onDismissParked: (idea: MatrixParkedIdea) => Promise<void> | void;
};

export default function MissionMatrixOverlay({
  engine,
  visibleCount,
  needsAttention,
  statusTelemetry,
  tab,
  onTabChange,
  targets,
  pinnedId,
  onSelectTarget,
  goalUnseen,
  waveGoalIds,
  closedGoals,
  parked,
  sectorFilter,
  activeSectors,
  draft,
  onDraftChange,
  onAddPriority,
  onClose,
  onOpenOmnibar,
  onReopenGoal,
  onLaunchParked,
  onDismissParked,
}: MissionMatrixOverlayProps) {
  // Same storage keys the cockpit used, so the user's open/closed choices carry over.
  const [showClosedGoals, setShowClosedGoals] = usePersistedState(
    'relie_cockpit_closed_goals',
    false,
    (v): v is boolean => typeof v === 'boolean'
  );
  const [showParkedIdeas, setShowParkedIdeas] = usePersistedState(
    'relie_cockpit_parked',
    false,
    (v): v is boolean => typeof v === 'boolean'
  );
  const [reopenReason, setReopenReason] = useState<{ goalId: number; reason: string } | null>(null);

  return (
    <div
      className="absolute inset-0 z-40 flex items-center justify-center p-4 md:p-6 cockpit-focus-backdrop animate-backdropIn"
      onClick={onClose}
    >
      <aside
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-label="Mission matrix"
        className="flex flex-col w-full max-w-[540px] h-full max-h-[min(80vh,780px)] cockpit-glass-solid rounded-[26px] p-4 space-y-3 overflow-hidden animate-cockpitFocusIn"
      >
        {/* Panel Header + Live Animated Telemetry Waveform */}
        <div className="flex items-center justify-between gap-2 px-1">
          <div>
            <h2 className="text-sm font-light tracking-wide text-white flex items-center gap-2">
              <span>Mission &amp; Goals Matrix</span>
              <span className="text-[10px] font-mono px-1.5 py-0.2 rounded-full bg-white/[0.07] border border-white/12 text-white/75">
                {visibleCount}
              </span>
            </h2>
            <p className="text-[10px] font-mono text-white/50">
              Click any goal or task to inspect &amp; decide · <kbd className="text-amber-300 font-mono">Ctrl+M</kbd>
            </p>
          </div>

          {/* Subtle SpaceX-style Live Telemetry Sine Wave + Equalizer */}
          <div className="flex items-center gap-2">
            <svg className="w-14 h-5 overflow-visible" viewBox="0 0 60 20">
              <path
                d="M 0 10 Q 7 2, 15 10 T 30 10 T 45 10 T 60 10"
                fill="none"
                stroke={needsAttention ? '#FB923C' : '#38BDF8'}
                strokeWidth="1.5"
                strokeOpacity="0.8"
                className="animate-telemetry-wave"
              />
            </svg>
            <button
              type="button"
              onClick={() => onOpenOmnibar?.()}
              title="New task / goal via Omnibar (Ctrl+K)"
              className="w-6 h-6 rounded-lg bg-white/[0.06] hover:bg-white/[0.14] border border-white/12 flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer"
            >
              <ArrowUpRight className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              onClick={onClose}
              title="Close Mission Matrix (Esc, Ctrl+M or M)"
              className="w-6 h-6 rounded-lg bg-white/[0.06] hover:bg-white/[0.14] border border-white/12 flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        {/* Statuses Breakdown Telemetry Strip */}
        <div className="cockpit-glass-card rounded-2xl p-2.5 space-y-2">
          <div className="flex items-center justify-between text-[9.5px] font-mono uppercase tracking-wider text-white/55">
            <span>Live Status Telemetry</span>
            <span>{engine.toUpperCase()} ENGINE</span>
          </div>
          <div className="grid grid-cols-4 gap-1.5 text-center font-mono">
            <TelemetryCell value={statusTelemetry.waiting} label="Waiting" cls="text-amber-300" onClick={() => onTabChange('decisions')} />
            <TelemetryCell value={statusTelemetry.working} label="Working" cls="text-sky-300" onClick={() => onTabChange('goals')} />
            <TelemetryCell value={statusTelemetry.steps} label="Steps" cls="text-emerald-300" onClick={() => onTabChange('decisions')} />
            <TelemetryCell value={statusTelemetry.priorities} label="Priorities" cls="text-orange-300" onClick={() => onTabChange('priorities')} />
          </div>

          {/* Secondary Statuses Pills (Blocked, Reopened, Gates, Open Goals, Parked) */}
          <div className="flex items-center gap-1.5 flex-wrap pt-0.5 text-[9.5px] font-mono">
            {statusTelemetry.blocked > 0 && (
              <span className="px-2 py-0.5 rounded-md bg-[#FD6E6E]/15 border border-[#FD6E6E]/40 text-[#FE8585]">
                ● {statusTelemetry.blocked} blocked
              </span>
            )}
            {statusTelemetry.reopened > 0 && (
              <span className="px-2 py-0.5 rounded-md bg-orange-500/15 border border-orange-400/40 text-orange-300">
                ↺ {statusTelemetry.reopened} reopened
              </span>
            )}
            {statusTelemetry.gates > 0 && (
              <span className="px-2 py-0.5 rounded-md bg-pink-500/15 border border-pink-400/40 text-pink-300">
                ⚑ {statusTelemetry.gates} gate{statusTelemetry.gates > 1 ? 's' : ''}
              </span>
            )}
            <span className="px-2 py-0.5 rounded-md bg-white/[0.05] border border-white/10 text-white/65">
              ◎ {statusTelemetry.open} open goals
            </span>
            {statusTelemetry.parked > 0 && (
              <button
                type="button"
                onClick={() => setShowParkedIdeas((v) => !v)}
                className="px-2 py-0.5 rounded-md bg-white/[0.05] hover:bg-white/[0.12] border border-white/10 text-amber-200 cursor-pointer"
              >
                💡 {statusTelemetry.parked} parked
              </button>
            )}
          </div>
        </div>

        {/* Category Filter Tabs */}
        <div className="grid grid-cols-4 gap-1 p-1 rounded-xl bg-black/25 border border-white/10 text-[10.5px] font-mono">
          {MATRIX_TABS.map((t) => (
            <button
              key={t.id}
              type="button"
              onClick={() => onTabChange(t.id)}
              className={`py-1 rounded-lg transition cursor-pointer ${
                tab === t.id
                  ? 'bg-white/[0.12] text-white font-semibold border border-white/15'
                  : 'text-white/55 hover:text-white'
              }`}
            >
              {t.label}
            </button>
          ))}
        </div>

        {/* Scrollable Goals, Decisions & Tasks List */}
        <div className="flex-1 min-h-0 overflow-y-auto space-y-1.5 pr-0.5">
          {targets.length === 0 ? (
            <div className="cockpit-glass-card rounded-2xl p-5 text-center space-y-1.5">
              <p className="text-xs text-white/80 font-medium">No items in this view</p>
              <p className="text-[11px] text-white/50">
                Switch tabs above or press <kbd className="text-sky-300 font-mono">Ctrl+K</kbd> to launch a new goal or task.
              </p>
            </div>
          ) : (
            targets.map((item) => (
              <MatrixRow
                key={item.id}
                item={item}
                selected={pinnedId === item.id}
                unseen={goalUnseen[item.goalId ?? -1] ?? 0}
                waveGoalIds={waveGoalIds}
                onSelect={() => onSelectTarget(item.id)}
              />
            ))
          )}

          {/* Collapsible Closed Goals Section (with Reopen action) */}
          {closedGoals.length > 0 && (
            <div className="pt-2 border-t border-white/10 space-y-1.5">
              <button
                type="button"
                onClick={() => setShowClosedGoals((v) => !v)}
                className="w-full flex items-center justify-between px-1 text-[10px] font-mono uppercase tracking-wider text-white/55 hover:text-white cursor-pointer"
              >
                <span className="inline-flex items-center gap-1.5">
                  <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                  <span>Closed Goals ({closedGoals.length})</span>
                </span>
                <span>{showClosedGoals ? '▾' : '▸'}</span>
              </button>
              {showClosedGoals && (
                <div className="space-y-1.5">
                  {closedGoals.map((cg) => {
                    const badge = GOAL_STATUS_BADGE[cg.status] ?? GOAL_STATUS_BADGE.done;
                    return (
                      <div key={cg.id} className="cockpit-glass-card rounded-xl p-2 text-[11px] space-y-1.5">
                        <div className="flex items-center justify-between gap-1.5">
                          <span className={`px-1.5 py-0.2 rounded border text-[8.5px] font-mono ${badge.cls}`}>
                            {badge.label}
                          </span>
                          <span className="text-[9.5px] font-mono text-white/50 mr-auto">{cg.project}</span>
                          <button
                            type="button"
                            onClick={() =>
                              setReopenReason(reopenReason?.goalId === cg.id ? null : { goalId: cg.id, reason: '' })
                            }
                            className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-orange-500/15 border border-orange-400/35 text-orange-300 text-[9.5px] font-mono hover:bg-orange-500/25 cursor-pointer"
                          >
                            <RotateCcw className="w-2.5 h-2.5" /> Reopen
                          </button>
                        </div>
                        <div className="text-white/80 font-medium truncate">{cg.title}</div>
                        {reopenReason?.goalId === cg.id && (
                          <form
                            onSubmit={async (e) => {
                              e.preventDefault();
                              await onReopenGoal(cg.id, reopenReason.reason);
                              setReopenReason(null);
                            }}
                            className="flex items-center gap-1 pt-0.5"
                          >
                            <input
                              autoFocus
                              value={reopenReason.reason}
                              onChange={(e) => setReopenReason({ goalId: cg.id, reason: e.target.value })}
                              placeholder="Why reopen? (sent to next agent)"
                              className="flex-1 min-w-0 bg-black/35 border border-white/15 rounded-lg px-2 py-1 text-[10.5px] text-white placeholder-white/40 focus:outline-none focus:border-orange-400"
                            />
                            <button
                              type="submit"
                              className="px-2 py-1 rounded-lg bg-orange-400 text-[#04070D] font-mono text-[10px] font-bold cursor-pointer"
                            >
                              Go
                            </button>
                          </form>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {/* Collapsible Parked Ideas Section */}
          {parked.length > 0 && showParkedIdeas && (
            <div className="pt-2 border-t border-white/10 space-y-1.5">
              <div className="flex items-center justify-between px-1 text-[10px] font-mono uppercase tracking-wider text-amber-300">
                <span className="inline-flex items-center gap-1">
                  <Lightbulb className="w-3 h-3" /> Parked Ideas ({parked.length})
                </span>
                <button
                  type="button"
                  onClick={() => setShowParkedIdeas(false)}
                  className="text-white/50 hover:text-white cursor-pointer"
                >
                  Hide
                </button>
              </div>
              {parked.map((pk) => (
                <div key={pk.id} className="cockpit-glass-card rounded-xl p-2 flex items-start gap-2 text-[11px]">
                  <div className="flex-1 min-w-0">
                    {pk.project && <span className="font-mono text-[9.5px] text-sky-300 mr-1.5">{pk.project}</span>}
                    <span className="text-white/85 break-words">{pk.text}</span>
                  </div>
                  <button
                    type="button"
                    title="Launch agent on this parked idea"
                    onClick={() => onLaunchParked(pk)}
                    className="p-1 rounded-lg bg-sky-500/20 text-sky-300 hover:bg-sky-500/35 cursor-pointer shrink-0"
                  >
                    <Play className="w-3 h-3" />
                  </button>
                  <button
                    type="button"
                    title="Dismiss parked idea"
                    onClick={() => onDismissParked(pk)}
                    className="p-1 rounded-lg text-white/45 hover:text-[#FE8585] cursor-pointer shrink-0"
                  >
                    <X className="w-3 h-3" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>

        {/* Quick Inline Add Priority Footer */}
        <form onSubmit={onAddPriority} className="pt-2 border-t border-white/10 flex flex-wrap items-center gap-1.5">
          <input
            value={draft.title}
            onChange={(e) => onDraftChange({ title: e.target.value })}
            placeholder="Add priority task…"
            className="flex-1 min-w-0 bg-black/25 border border-white/12 rounded-xl px-2.5 py-1.5 text-[11px] text-white placeholder-white/40 focus:outline-none focus:border-white/30"
          />
          <label
            className="p-1.5 rounded-xl bg-white/[0.05] hover:bg-white/[0.12] border border-white/10 text-white/65 hover:text-white cursor-pointer relative"
            title={draft.due ? `Due ${draft.due}` : 'Set due date'}
          >
            <CalendarDays className={`w-3.5 h-3.5 ${draft.due ? 'text-amber-300' : ''}`} />
            <input
              type="date"
              value={draft.due}
              onChange={(e) => onDraftChange({ due: e.target.value })}
              className="absolute inset-0 opacity-0 cursor-pointer"
            />
          </label>
          <label
            className="p-1.5 rounded-xl bg-white/[0.05] hover:bg-white/[0.12] border border-white/10 text-white/65 hover:text-white cursor-pointer relative"
            title={draft.time ? `Remind at ${draft.time}` : 'Reminder time'}
          >
            <Clock className={`w-3.5 h-3.5 ${draft.time ? 'text-amber-300' : ''}`} />
            <input
              type="time"
              value={draft.time}
              onChange={(e) => onDraftChange({ time: e.target.value })}
              className="absolute inset-0 opacity-0 cursor-pointer"
            />
          </label>
          <button
            type="button"
            onClick={() => onDraftChange({ priority: ((draft.priority % 3) + 1) as 1 | 2 | 3 })}
            title="Cycle priority level"
            className={`px-2 py-1 rounded-xl border text-[10px] font-mono cursor-pointer ${PRIORITY_META[draft.priority].cls}`}
          >
            P{draft.priority}
          </button>
          <button
            type="submit"
            disabled={!draft.title.trim()}
            title="Add priority"
            className="w-7 h-7 rounded-xl bg-white/15 hover:bg-white/25 disabled:opacity-35 text-white flex items-center justify-center transition cursor-pointer shrink-0"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
          <div className="basis-full flex items-center gap-1.5 text-[10px] font-mono text-white/55">
            <span className="uppercase tracking-wider">Sector</span>
            <select
              value={draft.project}
              onChange={(e) => onDraftChange({ project: e.target.value })}
              title="Project / sector this priority shows under on the radar"
              className="flex-1 min-w-0 bg-black/25 border border-white/12 rounded-lg px-1.5 py-1 text-[10px] text-white focus:outline-none focus:border-white/30 cursor-pointer"
            >
              <option value="" className="bg-neutral-900">
                {sectorFilter ? `${sectorFilter} (current filter)` : 'None'}
              </option>
              {activeSectors
                .filter((s) => s !== sectorFilter)
                .map((s) => (
                  <option key={s} value={s} className="bg-neutral-900">
                    {s}
                  </option>
                ))}
            </select>
            {(draft.due || draft.time) && (
              <span className="text-amber-300 whitespace-nowrap">
                {draft.due ? draft.due.slice(5) : 'today'}
                {draft.time && ` ${draft.time}`}
              </span>
            )}
          </div>
        </form>
      </aside>
    </div>
  );
}

function TelemetryCell({
  value,
  label,
  cls,
  onClick,
}: {
  value: number;
  label: string;
  cls: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="rounded-xl bg-white/[0.04] hover:bg-white/[0.09] border border-white/8 py-1.5 px-1 transition cursor-pointer"
    >
      <div className={`text-xs font-semibold ${cls}`}>{value}</div>
      <div className="text-[8.5px] text-white/55 uppercase">{label}</div>
    </button>
  );
}

function MatrixRow({
  item,
  selected,
  unseen,
  waveGoalIds,
  onSelect,
}: {
  item: RadarTarget;
  selected: boolean;
  unseen: number;
  waveGoalIds: Set<number>;
  onSelect: () => void;
}) {
  const palette = KIND_COLOR[item.kind];
  const g = item.goalObj;
  const gStatus = g ? GOAL_STATUS_BADGE[item.goalStatus ?? g.status] ?? GOAL_STATUS_BADGE.open : null;
  const chainDone = g ? (g.sessions > 0 ? Math.min(g.depth + 1, g.maxDepth) : 0) : 0;
  const chainMax = g ? g.maxDepth || 4 : 0;
  const inWave = g ? waveGoalIds.has(g.id) : false;

  return (
    <button
      type="button"
      onClick={onSelect}
      className={`w-full text-left rounded-2xl p-2.5 transition flex flex-col gap-1.5 cursor-pointer border ${
        selected
          ? 'bg-white/[0.11] border-white/30 shadow-[0_0_24px_rgba(255,255,255,0.07)]'
          : 'cockpit-glass-card hover:bg-white/[0.08]'
      }`}
    >
      <div className="flex items-center justify-between gap-1.5">
        <span className="inline-flex items-center gap-1.5 min-w-0">
          <span className={`w-2 h-2 rounded-full shrink-0 ${palette.dot}`} />
          <span className="font-mono text-[9.5px] uppercase tracking-wider text-white/65 truncate">{item.project}</span>
        </span>

        <div className="flex items-center gap-1 shrink-0">
          {g?.autopilot && (
            <span className="px-1.5 py-0.2 rounded border text-[8.5px] font-mono uppercase bg-emerald-500/20 border-emerald-400/40 text-emerald-200">
              AUTO
            </span>
          )}
          {gStatus ? (
            <span className={`px-1.5 py-0.2 rounded border text-[8.5px] font-mono uppercase ${gStatus.cls}`}>
              {gStatus.label}
              {(g?.reopenCount ?? 0) > 0 ? ` ↺${g?.reopenCount}` : ''}
            </span>
          ) : (
            <span className={`px-1.5 py-0.2 rounded border text-[8.5px] font-mono uppercase ${palette.badge}`}>
              {item.signal.split('·')[0].trim()}
            </span>
          )}
          {item.proposalsList && item.proposalsList.length > 0 && (
            <span className="px-1.5 py-0.2 rounded-full bg-emerald-500/20 border border-emerald-400/40 text-emerald-300 font-mono text-[9px] font-semibold">
              +{item.proposalsList.length}
            </span>
          )}
          {item.id === `goal-${item.goalId}` && unseen > 0 && (
            <span
              title="Chats in this goal finished since you last opened them"
              className={`px-1.5 py-0.2 rounded-full text-[#04070D] font-mono text-[9px] font-bold animate-pulse ${
                item.goalId != null && waveGoalIds.has(item.goalId)
                  ? 'bg-purple-400 shadow-[0_0_10px_rgba(192,132,252,0.85)]'
                  : 'bg-emerald-400 shadow-[0_0_10px_rgba(52,211,153,0.8)]'
              }`}
            >
              {unseen} new
            </span>
          )}
        </div>
      </div>

      <div className="text-xs font-medium text-white leading-snug line-clamp-2 break-words">{item.title}</div>

      <div className="text-[10.5px] text-white/55 line-clamp-1 break-words">{item.diagnosis}</div>

      {/* Goal Chain Progress Bar if item is a Goal */}
      {g && (
        <div className="space-y-1 pt-0.5">
          <div className="flex items-center gap-1 w-full">
            {Array.from({ length: chainMax }, (_, idx) => (
              <span
                key={idx}
                className={`h-1 flex-1 rounded-full ${
                  idx < chainDone
                    ? chainDone >= chainMax
                      ? 'bg-amber-400'
                      : inWave
                        ? 'bg-rose-500'
                        : 'bg-sky-400'
                    : 'bg-white/12'
                }`}
              />
            ))}
          </div>
          <div className="flex items-center justify-between text-[9px] font-mono text-white/50">
            <span>
              chain {chainDone}/{chainMax} · {g.sessions} sess
            </span>
            {g.liveSessions > 0 && (
              <span className={`inline-flex items-center gap-1 ${inWave ? 'text-rose-300' : 'text-sky-300'}`}>
                <span className={`w-1.5 h-1.5 rounded-full animate-ping ${inWave ? 'bg-rose-500' : 'bg-sky-400'}`} />
                {g.liveSessions} live
              </span>
            )}
          </div>
        </div>
      )}
    </button>
  );
}
