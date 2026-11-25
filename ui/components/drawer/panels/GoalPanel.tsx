'use client';

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowUpRight,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  History,
  Layers,
  Loader2,
  MessageSquarePlus,
  Pencil,
  Play,
  RotateCcw,
  Sparkles,
  Target,
  X,
} from 'lucide-react';
import type { Engine, Session } from '../../canvas/CanvasDashboard';
import {
  BatchProgressCard,
  BatchReviewModal,
  type Batch,
  type DraftBatchTask,
} from '../../canvas/BatchPanel';
import GoalDialog, { type GoalDialogResult, type GoalDialogState } from '../../canvas/GoalDialog';
import { GoalSessions } from '../../canvas/GoalSessions';
import AgentQuestion, { type Approval } from '../AgentQuestion';
import { pasteImages, withPiece } from '../shared';
import { parseStepCategory } from '@/lib/priorities';
import { plain } from '@/lib/markdown';
import { useModels } from '@/lib/models';
import { markSeen } from '@/lib/unseen';
import { chatEnter } from '@/lib/chatKeys';

export type DrawerGoal = {
  id: number;
  project: string | null;
  title: string;
  status: string;
  doneWhen: string;
  nonGoals: string;
  sessions: number;
  liveSessions: number;
  depth: number;
  maxDepth: number;
  maxOpen: number;
  openProposals: number;
  autopilot?: boolean;
  kind?: 'goal' | 'group';
  reopenCount?: number;
  tasks?: number;
  parked?: number;
  gates?: number;
  closedAt?: string | null;
  lastEventAt?: string | null;
};

type Proposal = {
  id: number;
  session: string;
  text: string;
  title: string;
  project: string | null;
  engine?: string;
  goal?: number | null;
  goalTitle?: string | null;
  kind?: 'step' | 'done' | 'review' | 'gate';
  depth?: number;
  group?: number | null;
  groupTitle?: string | null;
};

type GoalEvent = {
  id: number;
  at: string;
  kind: string;
  data: string;
};

const STATUS_STYLE: Record<string, string> = {
  working: 'bg-sky-500/20 border-sky-400/45 text-sky-200',
  waiting: 'bg-amber-500/20 border-amber-400/45 text-amber-200',
  blocked: 'bg-rose-500/20 border-rose-400/45 text-rose-200',
  reopened: 'bg-amber-500/20 border-amber-400/45 text-amber-200',
  open: 'bg-white/10 border-white/20 text-white/80',
  done: 'bg-emerald-500/20 border-emerald-400/45 text-emerald-200',
  dropped: 'bg-white/5 border-white/15 text-white/50',
};

async function apiCall(method: string, url: string, body?: object) {
  const res = await fetch(url, {
    method,
    headers: body !== undefined ? { 'Content-Type': 'application/json' } : undefined,
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  if (res.status === 204) return null;
  const text = await res.text();
  return text ? JSON.parse(text) : null;
}

export default function GoalPanel({
  goalId,
  sessions,
  approvals,
  engine,
  version,
  onOpenSession,
  onSelectGoal,
  onTitleChange,
}: {
  goalId: number;
  sessions: Record<string, Session>;
  approvals: Approval[];
  engine: Engine;
  version: number;
  onOpenSession: (id: string) => void;
  onSelectGoal?: (id: number) => void;
  onTitleChange?: (title: string | null) => void;
}) {
  const { claude: claudeModels, agy: agyModels } = useModels();

  const [goals, setGoals] = useState<DrawerGoal[]>([]);
  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [batches, setBatches] = useState<Batch[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);

  const [busyAction, setBusyAction] = useState(false);
  const [autopilotBusy, setAutopilotBusy] = useState(false);

  const [showHistory, setShowHistory] = useState(false);
  const [goalEvents, setGoalEvents] = useState<GoalEvent[]>([]);

  const [newChatText, setNewChatText] = useState<string | null>(null);
  const [newChatAgent, setNewChatAgent] = useState('');
  const [reopenReason, setReopenReason] = useState<string | null>(null);

  const [proposalEngines, setProposalEngines] = useState<Record<number, Engine>>({});
  const [proposalDetails, setProposalDetails] = useState<Record<number, string>>({});
  const [editingProposalId, setEditingProposalId] = useState<number | null>(null);
  const [expandedProposals, setExpandedProposals] = useState<Record<number, boolean>>({});

  const [goalDialog, setGoalDialog] = useState<GoalDialogState | null>(null);
  const [goalDialogBusy, setGoalDialogBusy] = useState(false);
  const [goalDialogError, setGoalDialogError] = useState<string | null>(null);

  const [batchModal, setBatchModal] = useState<{
    title: string;
    sourceSessionId?: string;
    goalId?: number | null;
    tasks: DraftBatchTask[];
  } | null>(null);

  const toastTimerRef = useRef<number | null>(null);
  const showToast = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToast(null), 3200);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    };
  }, []);

  const fetchSeqRef = useRef(0);
  const fetchData = useCallback(async () => {
    const seq = ++fetchSeqRef.current;
    try {
      const [gRes, pRes, bRes] = await Promise.all([
        fetch('/api/goals').then((r) => (r.ok ? r.json() : { goals: [] })),
        fetch('/api/proposals').then((r) => (r.ok ? r.json() : { proposals: [] })),
        fetch('/api/batches').then((r) => (r.ok ? r.json() : { batches: [] })),
      ]);
      if (seq !== fetchSeqRef.current) return;
      setGoals(Array.isArray(gRes?.goals) ? gRes.goals : []);
      setProposals(Array.isArray(pRes?.proposals) ? pRes.proposals : []);
      setBatches(Array.isArray(bRes?.batches) ? bRes.batches : []);
      setError(null);
    } catch (e) {
      if (seq !== fetchSeqRef.current) return;
      setError(e instanceof Error ? e.message : 'Failed to load goal details');
    } finally {
      if (seq === fetchSeqRef.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void fetchData();
  }, [fetchData, goalId, version]);

  useEffect(() => {
    setShowHistory(false);
    setGoalEvents([]);
    setNewChatText(null);
    setReopenReason(null);
    setEditingProposalId(null);
  }, [goalId]);

  useEffect(() => {
    if (!showHistory) return;
    let cancelled = false;
    fetch(`/api/goals/${goalId}/events`)
      .then((r) => (r.ok ? r.json() : { events: [] }))
      .then((d) => {
        if (!cancelled) setGoalEvents(Array.isArray(d?.events) ? d.events : []);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [showHistory, goalId, version]);

  const goal = useMemo(() => goals.find((g) => g.id === goalId) ?? null, [goals, goalId]);

  useEffect(() => {
    onTitleChange?.(goal?.title ?? null);
  }, [goal?.title, onTitleChange]);

  const goalSessionsList = useMemo(
    () => Object.values(sessions).filter((s) => s.goalId === goalId && s.status !== 'closed'),
    [sessions, goalId]
  );

  const goalSessionIds = useMemo(
    () => new Set(goalSessionsList.map((s) => s.id)),
    [goalSessionsList]
  );

  const goalApprovals = useMemo(
    () => approvals.filter((a) => goalSessionIds.has(a.session)),
    [approvals, goalSessionIds]
  );

  const goalProposals = useMemo(
    () =>
      proposals.filter(
        (p) => p.goal === goalId || (goal?.kind === 'group' && p.group === goalId)
      ),
    [proposals, goalId, goal?.kind]
  );

  const parallelSteps = useMemo(
    () =>
      goalProposals.filter(
        (p) => p.kind !== 'gate' && p.kind !== 'done' && p.kind !== 'review'
      ),
    [goalProposals]
  );

  const canRunParallel = useMemo(
    () =>
      parallelSteps.length > 1 ||
      parallelSteps.some((p) => parseStepCategory(p.text).wave != null),
    [parallelSteps]
  );

  const goalBatches = useMemo(
    () =>
      batches.filter(
        (b) => b.goalId === goalId || (b.sourceSessionId && goalSessionIds.has(b.sourceSessionId))
      ),
    [batches, goalId, goalSessionIds]
  );

  const openGoals = useMemo(
    () =>
      goals.filter(
        (g) => (g.kind ?? 'goal') === 'goal' && g.status !== 'done' && g.status !== 'dropped'
      ),
    [goals]
  );

  const openParallelModal = useCallback(() => {
    if (!canRunParallel) return;
    setBatchModal({
      title: goal?.title || `Goal #${goalId} Parallel Batch`,
      sourceSessionId: parallelSteps[0]?.session || goalSessionsList[0]?.id,
      goalId,
      tasks: parallelSteps.map((p) => {
        const parsed = parseStepCategory(p.text);
        const sourceSess = p.session ? sessions[p.session] : undefined;
        const sourceText = sourceSess?.last ? plain(sourceSess.last, 801) : '';
        return {
          proposalId: p.id,
          title: plain(parsed.cleanText, 160),
          prompt: parsed.cleanText,
          extraContext: proposalDetails[p.id] ?? '',
          wave: parsed.wave ?? 1,
          engine: proposalEngines[p.id] ?? (p.engine === 'agy' ? 'agy' : engine),
          skip: false,
          label: parsed.label || undefined,
          proposedBy: sourceSess?.title || p.session || 'Agent',
          sourceContext: sourceText
            ? `${sourceText.slice(0, 800)}${sourceText.length > 800 ? '…' : ''}`
            : undefined,
          project: p.project,
          goalTitle: p.goalTitle,
        };
      }),
    });
  }, [engine, goal?.title, goalId, goalSessionsList, parallelSteps, proposalDetails, proposalEngines, sessions]);

  const toggleAutopilot = useCallback(async () => {
    if (!goal || autopilotBusy) return;
    const next = !goal.autopilot;
    setAutopilotBusy(true);
    setGoals((prev) => prev.map((g) => (g.id === goal.id ? { ...g, autopilot: next } : g)));
    try {
      await apiCall('PATCH', `/api/goals/${goal.id}`, { autopilot: next });
      showToast(`Autopilot ${next ? 'ON' : 'OFF'} for Goal #${goal.id}`);
      void fetchData();
    } catch (e) {
      setGoals((prev) => prev.map((g) => (g.id === goal.id ? { ...g, autopilot: !next } : g)));
      showToast(e instanceof Error ? e.message : 'Failed to toggle autopilot');
    } finally {
      setAutopilotBusy(false);
    }
  }, [autopilotBusy, fetchData, goal, showToast]);

  const submitGoalDialog = useCallback(
    async (r: GoalDialogResult) => {
      if (!goalDialog) return;
      setGoalDialogBusy(true);
      setGoalDialogError(null);
      try {
        if (r.mode === 'edit' && goalDialog.mode === 'edit') {
          await apiCall('PATCH', `/api/goals/${goalDialog.goalId}`, {
            title: r.title,
            doneWhen: r.doneWhen,
            nonGoals: r.nonGoals,
          });
          showToast(`Updated Goal #${goalDialog.goalId}`);
        } else if (r.mode === 'close' && goalDialog.mode === 'close') {
          await apiCall('PATCH', `/api/goals/${goalDialog.goalId}`, { status: r.status });
          showToast(`Goal #${goalDialog.goalId} marked ${r.status}`);
        } else if (r.mode === 'create' && goalDialog.mode === 'create') {
          await apiCall('POST', `/api/proposals/${goalDialog.proposalId}/goal`, {
            doneWhen: r.doneWhen,
            nonGoals: r.nonGoals,
          });
          showToast(`Promoted step to goal`);
        }
        setGoalDialog(null);
        void fetchData();
      } catch (e) {
        setGoalDialogError(e instanceof Error ? e.message : String(e));
      } finally {
        setGoalDialogBusy(false);
      }
    },
    [fetchData, goalDialog, showToast]
  );

  if (loading && !goal) {
    return (
      <div className="flex-1 flex items-center justify-center p-8 text-xs font-mono text-white/55 gap-2">
        <Loader2 className="w-4 h-4 animate-spin text-sky-300" />
        <span>Loading Goal #{goalId}…</span>
      </div>
    );
  }

  if (!goal) {
    return (
      <div className="flex-1 overflow-y-auto p-6">
        <div className="max-w-2xl mx-auto space-y-4">
          <div className="cockpit-glass-card rounded-2xl p-5 border border-white/12 space-y-2">
            <div className="flex items-center gap-2 text-amber-300 font-mono text-xs font-semibold">
              <AlertTriangle className="w-4 h-4" />
              <span>Goal #{goalId} not found</span>
            </div>
            <p className="text-xs text-white/65">
              {error ?? 'This goal may have been removed or has not synced yet.'}
            </p>
          </div>
          {openGoals.length > 0 && onSelectGoal && (
            <div className="space-y-2">
              <div className="text-[10px] font-mono uppercase tracking-wider text-white/55">
                Open Goals ({openGoals.length})
              </div>
              <div className="space-y-1.5">
                {openGoals.map((g) => (
                  <button
                    key={g.id}
                    type="button"
                    onClick={() => onSelectGoal(g.id)}
                    className="w-full text-left cockpit-glass-card hover:border-sky-400/45 rounded-xl px-3.5 py-2.5 flex items-center gap-2.5 cursor-pointer transition"
                  >
                    <Target className="w-3.5 h-3.5 text-amber-300 shrink-0" />
                    <span className="font-mono text-[11px] text-white/55 shrink-0">#{g.id}</span>
                    <span className="flex-1 text-xs text-white truncate">{g.title}</span>
                    {g.project && (
                      <span className="px-1.5 py-0.5 rounded bg-white/10 font-mono text-[10px] text-white/70 shrink-0">
                        {g.project}
                      </span>
                    )}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      </div>
    );
  }

  const isClosed = goal.status === 'done' || goal.status === 'dropped';
  const isWorking =
    goal.status === 'working' ||
    goal.liveSessions > 0 ||
    goalSessionsList.some((s) => s.status === 'running');
  const displayStatus = isWorking && !isClosed ? 'working' : goal.status;
  const chainMax = goal.maxDepth || 4;
  const chainDone = goal.sessions > 0 ? Math.min(goal.depth + 1, chainMax) : 0;
  const openCount = goalProposals.length || goal.openProposals || 0;

  return (
    <div className="flex-1 min-h-0 overflow-y-auto p-5 bg-transparent">
      <div className="max-w-4xl mx-auto space-y-4">
        {/* Open Goals Quick Switcher when there are multiple open goals */}
        {openGoals.length > 1 && onSelectGoal && (
          <div className="flex items-center gap-1.5 overflow-x-auto pb-1">
            {openGoals.map((g) => {
              const active = g.id === goalId;
              return (
                <button
                  key={g.id}
                  type="button"
                  onClick={() => onSelectGoal(g.id)}
                  className={`shrink-0 max-w-[220px] px-2.5 py-1 rounded-xl border text-[11px] font-mono inline-flex items-center gap-1.5 transition cursor-pointer ${
                    active
                      ? 'bg-amber-500/20 border-amber-400/50 text-amber-100 font-semibold'
                      : 'bg-white/[0.04] border-white/10 text-white/65 hover:text-white hover:bg-white/[0.08]'
                  }`}
                >
                  <span className="text-amber-300/90">#{g.id}</span>
                  <span className="truncate">{g.title}</span>
                  {g.openProposals > 0 && (
                    <span className="px-1 rounded bg-white/10 text-[9.5px] text-sky-200">
                      {g.openProposals}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        )}

        {/* 1. Goal Scope, Status & Controls */}
        <div className="cockpit-glass-card rounded-2xl p-4 space-y-3 border border-white/12">
          <div className="flex items-start justify-between gap-3 flex-wrap">
            <div className="flex items-start gap-2.5 min-w-0 flex-1">
              <span className="w-8 h-8 rounded-xl bg-amber-500/15 border border-amber-400/35 flex items-center justify-center text-amber-300 shrink-0 mt-0.5">
                <Target className="w-4 h-4" />
              </span>
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2 flex-wrap">
                  <span className="text-[10.5px] font-mono uppercase tracking-wider text-white/60">
                    Goal #{goal.id} · {goal.sessions} session{goal.sessions === 1 ? '' : 's'}
                  </span>
                  <span
                    className={`px-1.5 py-0.5 rounded border font-mono text-[9.5px] uppercase ${
                      STATUS_STYLE[displayStatus] ?? STATUS_STYLE.open
                    }`}
                  >
                    {displayStatus}
                  </span>
                  {goal.project && (
                    <span className="px-1.5 py-0.5 rounded bg-white/8 border border-white/12 font-mono text-[9.5px] text-sky-200">
                      {goal.project}
                    </span>
                  )}
                </div>
                <h3 className="text-sm font-semibold text-white mt-0.5 break-words leading-snug">
                  {goal.title}
                </h3>
              </div>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={() => {
                  setGoalDialogError(null);
                  setGoalDialog({
                    mode: 'edit',
                    goalId: goal.id,
                    title: goal.title,
                    doneWhen: goal.doneWhen ?? '',
                    nonGoals: goal.nonGoals ?? '',
                    project: goal.project,
                  });
                }}
                title="Edit goal title, Done when & Out of scope"
                className="px-2.5 py-1 rounded-lg bg-white/[0.06] hover:bg-white/[0.12] border border-white/10 text-[10.5px] font-mono text-white/80 hover:text-white inline-flex items-center gap-1 cursor-pointer"
              >
                <Pencil className="w-3 h-3" /> Edit
              </button>
              <button
                type="button"
                onClick={() => setShowHistory((v) => !v)}
                title="View goal lifecycle events history"
                className={`px-2.5 py-1 rounded-lg border text-[10.5px] font-mono inline-flex items-center gap-1 cursor-pointer ${
                  showHistory
                    ? 'bg-sky-500/20 border-sky-400/50 text-sky-200'
                    : 'bg-white/[0.06] hover:bg-white/[0.12] border-white/10 text-white/80'
                }`}
              >
                <History className="w-3 h-3" /> History
              </button>
            </div>
          </div>

          {goal.doneWhen && (
            <div className="rounded-xl bg-black/25 border border-white/10 px-3 py-2">
              <div className="text-[9.5px] font-mono uppercase tracking-wider text-emerald-300/90">
                Done when
              </div>
              <p className="text-xs text-white/90 mt-0.5 break-words">{goal.doneWhen}</p>
            </div>
          )}

          {goal.nonGoals && (
            <div className="rounded-xl bg-black/25 border border-white/10 px-3 py-2">
              <div className="text-[9.5px] font-mono uppercase tracking-wider text-[#FE8585]/90">
                Out of scope
              </div>
              <p className="text-xs text-white/80 mt-0.5 break-words">{goal.nonGoals}</p>
            </div>
          )}

          {/* Chain Progress Bar */}
          <div className="space-y-1.5">
            <div className="flex items-center gap-1 w-full">
              {Array.from({ length: chainMax }, (_, idx) => (
                <span
                  key={idx}
                  className={`h-1.5 flex-1 rounded-full ${
                    idx < chainDone
                      ? chainDone >= chainMax
                        ? 'bg-amber-400'
                        : 'bg-sky-400'
                      : 'bg-white/12'
                  }`}
                />
              ))}
            </div>
            <div className="flex items-center justify-between text-[10px] font-mono text-white/60">
              <span>
                Chain {chainDone}/{chainMax} (review every {chainMax} turns)
              </span>
              <span>
                {openCount}/{goal.maxOpen || 3} open steps
              </span>
            </div>
          </div>

          {/* Autopilot Toggle */}
          {!isClosed && (
            <div className="flex items-center justify-between gap-2 rounded-xl bg-black/25 border border-white/10 px-3 py-2">
              <div className="min-w-0">
                <div className="text-[11px] font-semibold text-white flex items-center gap-1.5">
                  <span>Autopilot</span>
                  <span
                    className={`text-[9px] font-mono uppercase px-1.5 py-0.2 rounded border ${
                      goal.autopilot
                        ? 'bg-emerald-500/20 border-emerald-400/40 text-emerald-200'
                        : 'bg-white/[0.05] border-white/10 text-white/50'
                    }`}
                  >
                    {goal.autopilot ? 'ON' : 'OFF'}
                  </span>
                </div>
                <p className="text-[10.5px] text-white/55 leading-snug">
                  {goal.autopilot
                    ? 'Automatically runs next pending steps until a gate, review, or question.'
                    : 'Manual mode — steps wait for your approval.'}
                </p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={Boolean(goal.autopilot)}
                aria-label={`Toggle Autopilot for Goal #${goal.id}`}
                disabled={autopilotBusy}
                onClick={toggleAutopilot}
                className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition cursor-pointer disabled:opacity-50 ${
                  goal.autopilot
                    ? 'bg-emerald-500/80 border-emerald-400'
                    : 'bg-white/10 border-white/20 hover:border-white/35'
                }`}
              >
                <span
                  className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white shadow transition ${
                    goal.autopilot ? 'translate-x-[18px]' : 'translate-x-[2px]'
                  }`}
                />
              </button>
            </div>
          )}

          {/* Goal Action Bar */}
          <div className="flex items-center gap-2 flex-wrap pt-0.5">
            {!isClosed ? (
              <>
                <button
                  type="button"
                  onClick={() => setNewChatText((prev) => (prev === null ? '' : null))}
                  className="px-2.5 py-1.5 rounded-xl bg-sky-500/15 hover:bg-sky-500/25 border border-sky-400/35 text-sky-200 text-[11px] font-mono inline-flex items-center gap-1.5 cursor-pointer"
                >
                  <MessageSquarePlus className="w-3.5 h-3.5" /> New chat for goal
                </button>
                {canRunParallel && (
                  <button
                    type="button"
                    onClick={openParallelModal}
                    className="px-2.5 py-1.5 rounded-xl bg-sky-400/20 hover:bg-sky-400/30 border border-sky-400/50 text-sky-100 text-[11px] font-mono font-semibold inline-flex items-center gap-1.5 cursor-pointer"
                  >
                    <Layers className="w-3.5 h-3.5 text-sky-300" />
                    Run All in Parallel ({parallelSteps.length})
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => {
                    setGoalDialogError(null);
                    setGoalDialog({
                      mode: 'close',
                      goalId: goal.id,
                      title: goal.title,
                      doneWhen: goal.doneWhen,
                      openSteps: openCount,
                      project: goal.project,
                    });
                  }}
                  className="ml-auto px-2.5 py-1.5 rounded-xl bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/35 text-emerald-200 text-[11px] font-mono inline-flex items-center gap-1.5 cursor-pointer"
                >
                  <CheckCircle2 className="w-3.5 h-3.5" /> Close goal
                </button>
              </>
            ) : (
              <button
                type="button"
                onClick={() => setReopenReason((prev) => (prev === null ? '' : null))}
                className="px-2.5 py-1.5 rounded-xl bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/35 text-amber-200 text-[11px] font-mono inline-flex items-center gap-1.5 cursor-pointer"
              >
                <RotateCcw className="w-3.5 h-3.5" /> Reopen goal
              </button>
            )}
          </div>

          {/* Inline New Chat for Goal Form */}
          {newChatText !== null && (
            <form
              onSubmit={async (e) => {
                e.preventDefault();
                setBusyAction(true);
                try {
                  const [pickEngine, pickModel] = newChatAgent
                    ? newChatAgent.split('|')
                    : [undefined, undefined];
                  const res = await fetch(`/api/goals/${goal.id}/start`, {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({
                      prompt: newChatText.trim(),
                      engine: pickEngine,
                      model: pickEngine ? pickModel || 'default' : undefined,
                    }),
                  });
                  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
                  setNewChatText(null);
                  showToast(`Started new chat for Goal #${goal.id}`);
                  void fetchData();
                } catch (err) {
                  showToast(err instanceof Error ? err.message : 'Failed to start chat');
                } finally {
                  setBusyAction(false);
                }
              }}
              className="pt-1.5 space-y-2 border-t border-white/10"
            >
              <textarea
                autoFocus
                rows={2}
                value={newChatText}
                onChange={(e) => setNewChatText(e.target.value)}
                onPaste={(e) =>
                  pasteImages(e, (ref) => setNewChatText((cur) => withPiece(cur ?? '', ref)), showToast)
                }
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing) return;
                  if (chatEnter(e) === 'send') e.currentTarget.form?.requestSubmit();
                }}
                placeholder="Instructions for new goal chat (leave empty to auto-advance toward Done when)…"
                className="w-full bg-black/35 border border-white/15 rounded-xl px-3 py-2 text-xs text-white placeholder-white/40 focus:outline-none focus:border-sky-400 resize-none"
              />
              <div className="flex items-center justify-end gap-2 flex-wrap">
                <select
                  value={newChatAgent}
                  onChange={(e) => setNewChatAgent(e.target.value)}
                  aria-label="Agent and model for the new chat"
                  className="mr-auto max-w-[60%] bg-black/35 border border-white/15 rounded-lg px-2 py-1 text-[10.5px] font-mono text-white/80 focus:outline-none focus:border-sky-400 cursor-pointer"
                >
                  <option value="" className="bg-[#0B1220]">
                    Agent · model: same as last chat
                  </option>
                  <optgroup label="Claude" className="bg-[#0B1220]">
                    {claudeModels.map((m) => (
                      <option key={`c-${m.id}`} value={`claude|${m.id}`} className="bg-[#0B1220]">
                        ⚡ Claude · {m.id ? m.label : 'Default model'}
                      </option>
                    ))}
                  </optgroup>
                  <optgroup label="Antigravity (agy)" className="bg-[#0B1220]">
                    {agyModels.map((m) => (
                      <option key={`a-${m.id}`} value={`agy|${m.id}`} className="bg-[#0B1220]">
                        🌀 agy · {m.id ? m.label : 'Default model'}
                      </option>
                    ))}
                  </optgroup>
                </select>
                <button
                  type="button"
                  onClick={() => setNewChatText(null)}
                  className="px-2.5 py-1 rounded-lg text-[10.5px] font-mono text-white/60 hover:text-white cursor-pointer"
                >
                  Cancel
                </button>
                <button
                  type="submit"
                  disabled={busyAction}
                  className="px-3 py-1 rounded-lg bg-sky-400 hover:bg-sky-300 disabled:opacity-50 text-[#04070D] font-mono text-[10.5px] font-bold inline-flex items-center gap-1 cursor-pointer"
                >
                  <Play className="w-3 h-3" /> Start chat
                </button>
              </div>
            </form>
          )}

          {/* Inline Reopen Goal Form */}
          {reopenReason !== null && (
            <form
              onSubmit={async (e) => {
                e.preventDefault();
                setBusyAction(true);
                try {
                  await apiCall('POST', `/api/goals/${goal.id}/reopen`, {
                    reason: reopenReason.trim(),
                  });
                  setReopenReason(null);
                  showToast(`Reopened Goal #${goal.id}`);
                  void fetchData();
                } catch (err) {
                  showToast(err instanceof Error ? err.message : 'Failed to reopen goal');
                } finally {
                  setBusyAction(false);
                }
              }}
              className="pt-1.5 space-y-2 border-t border-white/10"
            >
              <input
                autoFocus
                value={reopenReason}
                onChange={(e) => setReopenReason(e.target.value)}
                placeholder="Why is this goal being reopened? (recorded as a lesson)"
                className="w-full bg-black/35 border border-white/15 rounded-xl px-3 py-1.5 text-xs text-white placeholder-white/40 focus:outline-none focus:border-amber-400"
              />
              <div className="flex justify-end gap-2">
                <button
                  type="button"
                  onClick={() => setReopenReason(null)}
                  className="px-2.5 py-1 rounded-lg text-[10.5px] font-mono text-white/60 hover:text-white cursor-pointer"
                >
                  Cancel
                </button>
                <button
                  type="submit"
                  disabled={busyAction}
                  className="px-3 py-1 rounded-lg bg-amber-400 hover:bg-amber-300 disabled:opacity-50 text-[#04070D] font-mono text-[10.5px] font-bold cursor-pointer"
                >
                  Reopen
                </button>
              </div>
            </form>
          )}

          {/* Goal's Sessions */}
          <GoalSessions goalId={goal.id} sessions={sessions} onOpen={onOpenSession} />

          {/* Goal Events History */}
          {showHistory && (
            <div className="rounded-xl bg-black/35 border border-white/10 p-3 space-y-1 max-h-48 overflow-y-auto">
              <div className="text-[9.5px] font-mono uppercase tracking-wider text-sky-300">
                Goal Events History
              </div>
              {goalEvents.length === 0 ? (
                <div className="text-[10.5px] text-white/50">No events logged yet.</div>
              ) : (
                [...goalEvents].reverse().map((ev) => (
                  <div
                    key={ev.id}
                    className="flex items-baseline gap-2 text-[10.5px] font-mono leading-snug"
                  >
                    <span className="text-white/45 shrink-0">
                      {ev.at.slice(5, 16).replace('T', ' ')}
                    </span>
                    <span className="px-1.5 py-0.2 rounded bg-white/8 text-sky-300 shrink-0">
                      {ev.kind}
                    </span>
                    <span className="text-white/85 break-words">{ev.data}</span>
                  </div>
                ))
              )}
            </div>
          )}
        </div>

        {/* 2. Pending Approvals for this Goal's Sessions */}
        {goalApprovals.length > 0 && (
          <div className="space-y-2">
            <div className="text-[10px] font-mono uppercase tracking-wider text-amber-300">
              Pending Approvals ({goalApprovals.length})
            </div>
            {goalApprovals.map((a) => (
              <div key={a.id} className="space-y-1">
                <div className="flex items-center justify-between text-[10px] font-mono text-white/55 px-1">
                  <span>{sessions[a.session]?.title ?? a.session}</span>
                  <button
                    type="button"
                    onClick={() => onOpenSession(a.session)}
                    className="text-sky-300 hover:underline inline-flex items-center gap-0.5 cursor-pointer"
                  >
                    Open session <ArrowUpRight className="w-3 h-3" />
                  </button>
                </div>
                <AgentQuestion a={a} />
              </div>
            ))}
          </div>
        )}

        {/* 3. Proposed Steps & Gates Decision Chooser */}
        {goalProposals.length > 0 && (
          <div className="space-y-2.5">
            <div className="flex items-center justify-between gap-2 flex-wrap text-[10.5px] font-mono uppercase tracking-wider text-white/65">
              <span>Choose Decision / Next Step ({goalProposals.length})</span>
              <div className="flex items-center gap-2.5">
                {canRunParallel && (
                  <button
                    type="button"
                    onClick={openParallelModal}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-sky-500/20 border border-sky-400/45 text-sky-200 hover:bg-sky-500/30 cursor-pointer font-semibold"
                  >
                    <Layers className="w-3.5 h-3.5" />
                    Run All in Parallel
                  </button>
                )}
                {goalProposals.length > 1 && (
                  <button
                    type="button"
                    disabled={busyAction}
                    onClick={async () => {
                      setBusyAction(true);
                      try {
                        for (const p of goalProposals) {
                          await apiCall('DELETE', `/api/proposals/${p.id}`);
                        }
                        showToast('Dismissed all proposed steps');
                        void fetchData();
                      } finally {
                        setBusyAction(false);
                      }
                    }}
                    className="text-white/50 hover:text-[#FE8585] cursor-pointer disabled:opacity-45"
                  >
                    Skip all
                  </button>
                )}
              </div>
            </div>

            <div className="space-y-2">
              {goalProposals.map((prop, idx) => {
                const parsed = parseStepCategory(plain(prop.text, Number.MAX_SAFE_INTEGER));
                const isGate = prop.kind === 'gate';
                const isDone = prop.kind === 'done';
                const isReview = prop.kind === 'review';
                const isEditing = editingProposalId === prop.id;
                const customText = proposalDetails[prop.id] ?? '';
                const hasCustom = customText.trim().length > 0;
                const curEngine =
                  proposalEngines[prop.id] ?? (prop.engine === 'agy' ? 'agy' : engine);
                const isLong = parsed.cleanText.length > 160;
                const expanded = !!expandedProposals[prop.id];
                const sourceSess = prop.session ? sessions[prop.session] : undefined;

                return (
                  <div
                    key={prop.id}
                    className="cockpit-glass-card rounded-2xl p-3.5 space-y-2.5 border border-white/12 hover:border-white/25"
                  >
                    <div className="flex items-start gap-2.5">
                      <kbd className="px-1.5 py-0.5 rounded-md bg-white/10 border border-white/15 font-mono text-[10px] font-bold text-amber-300 shrink-0 mt-0.5">
                        {idx < 9 ? idx + 1 : '▶'}
                      </kbd>
                      <div className="min-w-0 flex-1 space-y-1.5">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          {isGate && (
                            <span className="px-1.5 py-0.2 rounded bg-pink-500/20 border border-pink-400/50 text-pink-200 font-mono text-[9px] font-bold uppercase">
                              GATE · NEEDS APPROVAL
                            </span>
                          )}
                          {isDone && (
                            <span className="px-1.5 py-0.2 rounded bg-emerald-500/20 border border-emerald-400/50 text-emerald-200 font-mono text-[9px] font-bold uppercase">
                              GOAL MET
                            </span>
                          )}
                          {isReview && (
                            <span className="px-1.5 py-0.2 rounded bg-amber-500/20 border border-amber-400/50 text-amber-200 font-mono text-[9px] font-bold uppercase">
                              REVIEW CHAIN
                            </span>
                          )}
                          {parsed.label && !isGate && (
                            <span className="px-1.5 py-0.2 rounded bg-white/10 border border-white/15 text-sky-200 font-mono text-[9px] uppercase">
                              {parsed.label}
                            </span>
                          )}
                        </div>

                        <p className="text-xs text-white leading-relaxed break-words">
                          {expanded || !isLong
                            ? parsed.cleanText
                            : `${parsed.cleanText.slice(0, 160)}…`}
                        </p>

                        <button
                          type="button"
                          onClick={() =>
                            setExpandedProposals((prev) => ({
                              ...prev,
                              [prop.id]: !prev[prop.id],
                            }))
                          }
                          className="inline-flex items-center gap-1 text-[10.5px] font-mono text-sky-300/90 hover:text-sky-200 cursor-pointer"
                        >
                          {expanded ? (
                            <>
                              <ChevronUp className="w-3 h-3" /> See less
                            </>
                          ) : (
                            <>
                              <ChevronDown className="w-3 h-3" /> See more
                            </>
                          )}
                        </button>

                        {expanded && (
                          <div className="rounded-xl bg-black/35 border border-white/10 p-2.5 space-y-1.5 text-[11px]">
                            <div className="flex items-center justify-between gap-2 flex-wrap text-[10px] font-mono text-white/55">
                              <span className="truncate">
                                Proposed by:{' '}
                                <span className="text-white/85">
                                  {sourceSess?.title || prop.session || 'Agent'}
                                </span>
                              </span>
                              {prop.session && (
                                <button
                                  type="button"
                                  onClick={() => {
                                    markSeen(prop.session);
                                    onOpenSession(prop.session);
                                  }}
                                  className="inline-flex items-center gap-0.5 text-sky-300 hover:underline shrink-0 cursor-pointer"
                                >
                                  Open chat <ArrowUpRight className="w-3 h-3" />
                                </button>
                              )}
                            </div>
                            {sourceSess?.last && (
                              <div className="max-h-36 overflow-y-auto pr-1 text-[11px] text-white/80 leading-relaxed whitespace-pre-wrap break-words border-t border-white/10 pt-1.5">
                                {plain(sourceSess.last, 801).slice(0, 800)}
                                {plain(sourceSess.last, 801).length > 800 ? '…' : ''}
                              </div>
                            )}
                            <div className="flex items-center gap-2 flex-wrap text-[9.5px] font-mono text-white/45 pt-0.5">
                              {prop.project && <span>Project: {prop.project}</span>}
                              {prop.goalTitle && <span>Goal: {prop.goalTitle}</span>}
                              <span>Engine: {curEngine}</span>
                            </div>
                          </div>
                        )}

                        {hasCustom && !isEditing && (
                          <button
                            type="button"
                            onClick={() => setEditingProposalId(prop.id)}
                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg bg-sky-500/15 border border-sky-400/35 text-[10px] font-mono text-sky-200 max-w-full truncate cursor-pointer"
                          >
                            <MessageSquarePlus className="w-3 h-3 shrink-0" />
                            <span className="truncate">Context: {customText.trim()}</span>
                          </button>
                        )}
                      </div>
                    </div>

                    {/* Action Bar */}
                    <div className="flex items-center justify-between gap-1.5 pt-2 border-t border-white/10 flex-wrap">
                      <button
                        type="button"
                        onClick={async () => {
                          await apiCall('DELETE', `/api/proposals/${prop.id}`);
                          void fetchData();
                        }}
                        className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg text-[10.5px] font-mono text-white/55 hover:text-[#FE8585] hover:bg-white/[0.06] cursor-pointer"
                      >
                        <X className="w-3 h-3" /> Dismiss
                      </button>

                      <div className="flex items-center gap-1.5 flex-wrap ml-auto">
                        <button
                          type="button"
                          onClick={() =>
                            setProposalEngines((prev) => ({
                              ...prev,
                              [prop.id]: curEngine === 'claude' ? 'agy' : 'claude',
                            }))
                          }
                          title="Click to switch engine (claude / agy)"
                          className={`px-2 py-0.5 rounded-lg text-[10.5px] font-mono font-semibold border transition cursor-pointer inline-flex items-center gap-1 ${
                            curEngine === 'agy'
                              ? 'bg-sky-500/15 text-sky-200 border-sky-400/35'
                              : 'bg-orange-500/15 text-orange-200 border-orange-400/35'
                          }`}
                        >
                          <span>{curEngine === 'claude' ? '⚡' : '🌀'}</span>
                          <span>{curEngine}</span>
                        </button>

                        <button
                          type="button"
                          onClick={() => setEditingProposalId(isEditing ? null : prop.id)}
                          className={`px-2 py-0.5 rounded-lg text-[10.5px] font-mono border transition cursor-pointer inline-flex items-center gap-1 ${
                            isEditing || hasCustom
                              ? 'bg-sky-500/20 text-sky-200 border-sky-400/45'
                              : 'bg-white/[0.05] text-white/70 border-white/12 hover:text-white'
                          }`}
                        >
                          <MessageSquarePlus className="w-3 h-3" />
                          <span>{hasCustom ? 'Context' : '+ Context'}</span>
                        </button>

                        {!prop.goal && (prop.kind ?? 'step') === 'step' && (
                          <button
                            type="button"
                            onClick={() => {
                              setGoalDialogError(null);
                              setGoalDialog({
                                mode: 'create',
                                proposalId: prop.id,
                                title: parsed.cleanText,
                                project: prop.project,
                              });
                            }}
                            title="Promote this step into a tracked Goal"
                            className="px-2 py-0.5 rounded-lg bg-white/[0.05] hover:bg-amber-500/20 border border-white/12 hover:border-amber-400/45 text-[10.5px] font-mono text-white/75 hover:text-amber-200 inline-flex items-center gap-1 cursor-pointer"
                          >
                            <Target className="w-3 h-3" /> Goal
                          </button>
                        )}

                        <button
                          type="button"
                          disabled={busyAction}
                          onClick={async () => {
                            setBusyAction(true);
                            try {
                              const res = await fetch(`/api/proposals/${prop.id}/approve`, {
                                method: 'POST',
                                headers: { 'Content-Type': 'application/json' },
                                body: JSON.stringify({
                                  details: customText.trim() || undefined,
                                  engine: curEngine,
                                }),
                              });
                              if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
                              showToast(
                                `Launched (${curEngine}): ${parsed.cleanText.slice(0, 40)}…`
                              );
                              void fetchData();
                            } catch (err) {
                              showToast(err instanceof Error ? err.message : 'Approve failed');
                            } finally {
                              setBusyAction(false);
                            }
                          }}
                          className="px-2.5 py-1 rounded-lg bg-sky-400 hover:bg-sky-300 disabled:opacity-40 text-[#04070D] font-mono text-[10.5px] font-bold inline-flex items-center gap-1 cursor-pointer"
                        >
                          <Play className="w-3 h-3" />
                          <span>
                            {isDone
                              ? 'Mark done'
                              : isGate
                                ? 'Approve'
                                : isReview
                                  ? 'Continue'
                                  : 'Go'}
                          </span>
                        </button>
                      </div>
                    </div>

                    {isEditing && (
                      <div className="pt-2 border-t border-white/10 space-y-1.5">
                        <textarea
                          autoFocus
                          rows={2}
                          value={customText}
                          onChange={(e) =>
                            setProposalDetails((prev) => ({
                              ...prev,
                              [prop.id]: e.target.value,
                            }))
                          }
                          onPaste={(e) =>
                            pasteImages(
                              e,
                              (ref) =>
                                setProposalDetails((prev) => ({
                                  ...prev,
                                  [prop.id]: withPiece(prev[prop.id] ?? '', ref),
                                })),
                              showToast
                            )
                          }
                          placeholder="Add extra instructions, constraints, or context for the agent…"
                          className="w-full bg-black/35 border border-white/15 rounded-xl px-2.5 py-1.5 text-xs text-white placeholder-white/40 focus:outline-none focus:border-sky-400 resize-y"
                        />
                        <div className="flex justify-end">
                          <button
                            type="button"
                            onClick={() => setEditingProposalId(null)}
                            className="px-2 py-0.5 text-[10.5px] font-mono text-white/60 hover:text-white cursor-pointer"
                          >
                            Done
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {/* 4. Active / Recent Parallel Batches */}
        {goalBatches.length > 0 && (
          <div className="space-y-2">
            <div className="text-[10.5px] font-mono uppercase tracking-wider text-sky-300/85">
              Parallel Batches ({goalBatches.length})
            </div>
            {goalBatches.slice(0, 5).map((b) => (
              <BatchProgressCard
                key={b.id}
                batch={b}
                apiCall={apiCall}
                onRefresh={() => void fetchData()}
              />
            ))}
          </div>
        )}

        {goalProposals.length === 0 && goalBatches.length === 0 && goalApprovals.length === 0 && (
          <div className="rounded-2xl border border-white/10 bg-white/[0.02] p-5 text-center text-xs text-white/55 font-mono">
            No pending steps or parallel batches for Goal #{goal.id}. Start a new chat above to keep
            moving it forward.
          </div>
        )}
      </div>

      {/* Goal Edit / Close / Promote Dialog */}
      {goalDialog && (
        <GoalDialog
          key={
            goalDialog.mode +
            ('goalId' in goalDialog
              ? goalDialog.goalId
              : 'proposalId' in goalDialog
                ? goalDialog.proposalId
                : goalDialog.sessionId)
          }
          state={goalDialog}
          busy={goalDialogBusy}
          error={goalDialogError}
          onSubmit={submitGoalDialog}
          onCancel={() => !goalDialogBusy && setGoalDialog(null)}
        />
      )}

      {/* Parallel Batch Review & Launch Modal */}
      {batchModal && (
        <BatchReviewModal
          initialTitle={batchModal.title}
          sourceSessionId={batchModal.sourceSessionId}
          goalId={batchModal.goalId}
          initialTasks={batchModal.tasks}
          apiCall={apiCall}
          onClose={() => setBatchModal(null)}
          onStarted={(b) => {
            showToast(`Started parallel batch #${b.id}`);
            void fetchData();
          }}
        />
      )}

      {/* Toast */}
      {toast && (
        <div className="fixed bottom-5 left-1/2 -translate-x-1/2 z-50 px-4 py-2 rounded-full cockpit-glass border border-white/15 text-white text-xs font-mono flex items-center gap-2 shadow-xl">
          <Sparkles className="w-3.5 h-3.5 text-amber-300" />
          <span>{toast}</span>
        </div>
      )}
    </div>
  );
}
