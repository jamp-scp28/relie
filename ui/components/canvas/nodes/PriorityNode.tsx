'use client';

import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Flag, Plus, Bot, Check, X, CalendarDays, Clock, HelpCircle, PanelRightClose, Play, MessageSquarePlus, Target, Lightbulb, ChevronLeft, ChevronRight, Pencil, CheckCircle2, Layers, RotateCcw, History } from 'lucide-react';
import GoalRadar from '../GoalRadar';
import GoalDialog, { type GoalDialogState, type GoalDialogResult } from '../GoalDialog';
import { dueLabel, sortTasks, today, parseStepCategory, type Task, type DueTone } from '@/lib/priorities';
import type { Session } from './DeskNode';
import { askNotifyPermission } from '@/lib/notify';
import { chatEnter } from '@/lib/chatKeys';
import AgentQuestion, { type Approval } from '../../drawer/AgentQuestion';
import { updateProjectContext, type ProjectContext } from '../../drawer/ProjectTag';
import { pasteImages, withPiece } from '../../drawer/shared';

// A next step an agent proposed when it finished (its reply's <next-steps>), waiting for a go.
// kind: 'step' | 'done' (the agent says the goal is met) | 'review' (the chain hit its depth cap)
// | 'gate' (commit / push / promote, detected by Relie; always needs your tap).
// goal = a real goal; group = the bucket (e.g. Loose) a step without a goal lands in.
type Proposal = {
  id: number; session: string; text: string; title: string; project: string | null; engine?: string;
  goal?: number | null; goalTitle?: string | null; kind?: 'step' | 'done' | 'review' | 'gate'; depth?: number;
  group?: number | null; groupTitle?: string | null;
};
// An off-goal idea an agent parked (<parked>): never a Decision, just kept for the user to look at.
type Parked = { id: number; project: string | null; goal: number | null; session: string; text: string };
// status: open | working | waiting | blocked | done | reopened | dropped (Rust sets most; see goal-lifecycle.md).
export type Goal = {
  id: number; project: string | null; title: string; status: string; doneWhen: string; nonGoals: string;
  sessions: number; liveSessions: number; depth: number; maxDepth: number; maxOpen: number; openProposals: number;
  autopilot?: boolean;
  kind?: 'goal' | 'group'; reopenCount?: number; tasks?: number; parked?: number; gates?: number;
  closedAt?: string | null; lastEventAt?: string | null;
};
type GoalEvent = { id: number; at: string; kind: string; session: string | null; data: string };
const isClosed = (status: string) => status === 'done' || status === 'dropped';
// A goal's state as a small chip: what it's doing, or that it waits on you.
export const STATUS_STYLE: Record<string, string> = {
  open: 'bg-paper text-muted border-line',
  working: 'bg-azure-soft text-azure border-azure-line',
  waiting: 'bg-sun/25 text-ink border-sun',
  blocked: 'bg-red-100 text-red-700 border-red-200',
  reopened: 'bg-apricot-soft text-apricot border-apricot-line',
  done: 'bg-ok-soft text-emerald-700 border-ok-line',
  dropped: 'bg-paper text-faint border-line',
};
// What the Next up list shows: one bucket per open goal, one per group with steps (Loose...), plus stray steps.
type Bucket = {
  key: number | 'loose'; goal?: Goal; title: string; project: string | null; steps: Proposal[];
  needsDone: boolean; needsReview: boolean; needsGate: boolean; live: number; sessions: number; isGroup: boolean;
};

type Data = {
  version: number; // bumped by the workspace on every "tasks" / "proposals" SSE event
  sessions: Record<string, Session>;
  approvals?: (Approval & { archived?: boolean; project?: string })[];
  archivedProjects?: string[];
  projectContexts?: Record<string, ProjectContext>;
  hire: (prompt: string) => Promise<string>; // starts an agent, returns its session id
  openSession: (id: string) => void;
  onFocusProject?: (projectName: string) => void;
  onRefreshProjects?: () => void;
  onCollapse?: () => void;
};

const PRIORITY = {
  1: { label: 'High', bar: 'bg-sun', chip: 'bg-apricot-soft text-apricot border-apricot-line' },
  2: { label: 'Med', bar: 'bg-azure-line', chip: 'bg-azure-soft text-azure border-azure-line' },
  3: { label: 'Low', bar: 'bg-line', chip: 'bg-paper text-muted border-line' },
} as const;

const DUE_TONE: Record<DueTone, string> = {
  overdue: 'bg-red-100 text-red-700 border-red-200',
  soon: 'bg-apricot-soft text-apricot border-apricot-line',
  week: 'bg-azure-soft text-azure border-azure-line',
  later: 'bg-paper text-muted border-line',
};

async function call(method: string, url: string, body?: object) {
  const res = await fetch(url, {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
}

const PROPOSAL_CHAR_LIMIT = 130;

function truncateAtWord(text: string, limit: number): { truncated: string; isLong: boolean } {
  if (text.length <= limit) return { truncated: text, isLong: false };
  const sub = text.slice(0, limit);
  const lastSpace = sub.lastIndexOf(' ');
  const clean = lastSpace > limit * 0.7 ? sub.slice(0, lastSpace) : sub;
  return { truncated: clean.trimEnd() + '…', isLong: true };
}

// 90%-height right-side scrollable window with instant tabs between Decisions and Priorities.
export default function PriorityNode({ data }: { data: Data }) {
  const [tasks, setTasks] = useState<Task[]>([]);
  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [busyProposal, setBusyProposal] = useState<number | null>(null);
  const [editingProposalId, setEditingProposalId] = useState<number | null>(null);
  const [proposalDetails, setProposalDetails] = useState<Record<number, string>>({});
  const [proposalEngines, setProposalEngines] = useState<Record<number, 'claude' | 'agy'>>({});
  const [expandedProposalTexts, setExpandedProposalTexts] = useState<Record<number, boolean>>({});
  const [expandedProjectSteps, setExpandedProjectSteps] = useState<Record<string, boolean>>({});
  const [goals, setGoals] = useState<Goal[]>([]);
  const [parked, setParked] = useState<Parked[]>([]);
  const [showParked, setShowParked] = useState(false);
  const [goalView, setGoalView] = useState<number | 'loose' | null>(null);
  const [dialog, setDialog] = useState<GoalDialogState | null>(null);
  const [dialogBusy, setDialogBusy] = useState(false);
  const [dialogError, setDialogError] = useState<string | null>(null);
  // "New chat" on a goal: what to tell the new agent (empty = do the next thing toward DONE WHEN).
  const [goalChat, setGoalChat] = useState<{ goal: number; text: string } | null>(null);
  const [goalChatBusy, setGoalChatBusy] = useState(false);
  const [tab, setTab] = useState<'decisions' | 'priorities'>('priorities');
  const [title, setTitle] = useState('');
  const [due, setDue] = useState('');
  const [dueTime, setDueTime] = useState('');
  const [priority, setPriority] = useState<1 | 2 | 3>(2);
  const [showDone, setShowDone] = useState(false);
  const [showArchived, setShowArchived] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const archivedSet = useMemo(
    () => new Set((data.archivedProjects ?? []).map((p) => p.toLowerCase())),
    [data.archivedProjects]
  );

  const allApprovals = data.approvals ?? [];
  const visibleApprovals = useMemo(() => {
    return allApprovals.filter((a) => {
      const isArchived = a.archived || (a.project && archivedSet.has(a.project.toLowerCase()));
      return showArchived ? true : !isArchived;
    });
  }, [allApprovals, archivedSet, showArchived]);

  const activeApprovalsCount = useMemo(() => {
    return allApprovals.filter((a) => !a.archived && (!a.project || !archivedSet.has(a.project.toLowerCase()))).length;
  }, [allApprovals, archivedSet]);

  const archivedApprovalsCount = allApprovals.length - activeApprovalsCount;

  const visibleProposals = useMemo(
    () => proposals.filter((p) => showArchived || !(p.project && archivedSet.has(p.project.toLowerCase()))),
    [proposals, showArchived, archivedSet]
  );
  const buckets = useMemo<Bucket[]>(() => {
    const isArch = (proj: string | null | undefined) => !!proj && archivedSet.has(proj.toLowerCase());
    const out: Bucket[] = [];
    const seen = new Set<number>();
    const mk = (key: number | 'loose', title: string, project: string | null, steps: Proposal[], goal?: Goal, isGroup = false): Bucket => ({
      key, goal, title, project, steps, isGroup,
      needsDone: steps.some((p) => p.kind === 'done'),
      needsReview: steps.some((p) => p.kind === 'review'),
      needsGate: steps.some((p) => p.kind === 'gate'),
      live: goal?.liveSessions ?? 0,
      sessions: new Set(steps.map((p) => p.session)).size,
    });
    for (const g of goals) {
      if (g.kind === 'group' || isClosed(g.status) || (isArch(g.project) && !showArchived)) continue;
      seen.add(g.id);
      out.push(mk(g.id, g.title, g.project, visibleProposals.filter((p) => p.goal === g.id), g));
    }
    // Steps whose goal isn't in the list (closed meanwhile, or the list hasn't caught up): a bucket of their own.
    for (const p of visibleProposals) {
      if (!p.goal || seen.has(p.goal)) continue;
      seen.add(p.goal);
      out.push(mk(p.goal, p.goalTitle || `Goal #${p.goal}`, p.project, visibleProposals.filter((q) => q.goal === p.goal)));
    }
    const rank = (b: Bucket) =>
      b.needsDone || b.needsReview || b.needsGate || b.goal?.status === 'blocked' || b.goal?.status === 'reopened' ? 0 : b.steps.length > 0 ? 1 : 2;
    out.sort((a, b) => rank(a) - rank(b) || b.steps.length - a.steps.length);
    // Groups (Loose, or ones the user made) only show while they hold steps; their deadlines live in Priorities.
    const groupIds = new Set<number>();
    for (const p of visibleProposals) {
      if (p.goal || !p.group || groupIds.has(p.group)) continue;
      groupIds.add(p.group);
      const steps = visibleProposals.filter((q) => !q.goal && q.group === p.group);
      const title = p.groupTitle || 'Loose';
      out.push(mk(p.group, p.project ? `${title} · ${p.project}` : title, p.project, steps, undefined, true));
    }
    const loose = visibleProposals.filter((p) => !p.goal && !p.group);
    if (loose.length > 0) out.push(mk('loose', 'Without a goal', null, loose, undefined, true));
    return out;
  }, [goals, visibleProposals, archivedSet, showArchived]);
  const closedGoals = useMemo(
    () => goals.filter((g) => g.kind !== 'group' && isClosed(g.status) && (showArchived || !(g.project && archivedSet.has(g.project.toLowerCase())))),
    [goals, showArchived, archivedSet]
  );
  const [showClosed, setShowClosed] = useState(false);
  const [reopening, setReopening] = useState<{ goal: number; reason: string } | null>(null);
  const [history, setHistory] = useState<{ goal: number; events: GoalEvent[] } | null>(null);
  const [autopilotBusyGoalId, setAutopilotBusyGoalId] = useState<number | null>(null);
  const toggleGoalAutopilot = (g: Goal) => {
    const next = !g.autopilot;
    setAutopilotBusyGoalId(g.id);
    setGoals((prev) => prev.map((x) => (x.id === g.id ? { ...x, autopilot: next } : x)));
    run(
      call('PATCH', `/api/goals/${g.id}`, { autopilot: next })
        .catch((e) => {
          setGoals((prev) => prev.map((x) => (x.id === g.id ? { ...x, autopilot: !next } : x)));
          throw e;
        })
        .finally(() => setAutopilotBusyGoalId(null))
    );
  };
  const reopenGoal = (id: number, reason: string) =>
    run(
      call('POST', `/api/goals/${id}/reopen`, { reason }).then(() => {
        setReopening(null);
        setGoalView(id);
      })
    );
  const loadHistory = (id: number) => {
    if (history?.goal === id) return setHistory(null);
    fetch(`/api/goals/${id}/events`)
      .then((r) => r.json())
      .then((d) => setHistory({ goal: id, events: d.events ?? [] }))
      .catch(() => {});
  };
  // A goal that was closed (or a bucket that emptied) falls back to the list.
  const openBucket = goalView === null ? null : buckets.find((b) => b.key === goalView) ?? null;
  const decisionsCount = visibleApprovals.length + visibleProposals.length;
  const activeDecisions = activeApprovalsCount + visibleProposals.length;
  const prevDecisions = useRef(0);

  // Surface the Decisions tab when a new question or proposed step arrives; Priorities stay one click away.
  useEffect(() => {
    if (activeDecisions > prevDecisions.current) {
      setTab('decisions');
    }
    prevDecisions.current = activeDecisions;
  }, [activeDecisions]);

  useEffect(() => {
    fetch('/api/proposals')
      .then((r) => r.json())
      .then((d) => setProposals(d.proposals ?? []))
      .catch(() => {});
    fetch('/api/goals')
      .then((r) => r.json())
      .then((d) => {
        setGoals(d.goals ?? []);
        setParked(d.parked ?? []);
      })
      .catch(() => {});
  }, [data.version]);

  useEffect(() => {
    fetch(`/api/tasks${showArchived ? '?all=true' : ''}`)
      .then((r) => r.json())
      .then((d) => setTasks(d.tasks ?? []))
      .catch(() => {});
  }, [data.version, showArchived]);

  const now = today();
  const sorted = useMemo(() => sortTasks(tasks, now), [tasks, now]);
  const pending = sorted.filter((t) => !t.doneAt);
  const done = sorted.filter((t) => t.doneAt);
  const overdue = pending.filter((t) => t.due && t.due < now).length;

  // Gather uncompleted next steps from workspace/next/<Project>.md across projects (filtering out archived projects)
  const projectNextSteps = useMemo(() => {
    const out: { project: string; index: number; text: string; archived?: boolean }[] = [];
    for (const [proj, ctx] of Object.entries(data.projectContexts ?? {})) {
      const isArch = archivedSet.has(proj.toLowerCase());
      if (isArch && !showArchived) continue;
      for (const step of ctx.next ?? []) {
        if (!step.done) {
          out.push({ project: proj, index: step.index, text: step.text, archived: isArch });
        }
      }
    }
    return out;
  }, [data.projectContexts, archivedSet, showArchived]);

  const archivedNextStepsCount = useMemo(() => {
    let c = 0;
    for (const [proj, ctx] of Object.entries(data.projectContexts ?? {})) {
      if (!archivedSet.has(proj.toLowerCase())) continue;
      for (const step of ctx.next ?? []) {
        if (!step.done) c++;
      }
    }
    return c;
  }, [data.projectContexts, archivedSet]);

  const run = (p: Promise<unknown>) => {
    setError(null);
    p.catch((e) => setError(e.message));
  };

  const toggleProposalEngine = (p: Proposal) => {
    setProposalEngines((prev) => {
      const cur = prev[p.id] ?? (p.engine === 'agy' ? 'agy' : 'claude');
      return { ...prev, [p.id]: cur === 'claude' ? 'agy' : 'claude' };
    });
  };

  // Go: a new agent takes the step over (with custom instructions, engine choice, the proposing agent's reply and access) in the background.
  const approveProposal = (p: Proposal, customDetails?: string, engineOverride?: 'claude' | 'agy') => {
    setBusyProposal(p.id);
    setError(null);
    const details = (customDetails ?? proposalDetails[p.id])?.trim();
    const engine = engineOverride ?? proposalEngines[p.id] ?? (p.engine === 'agy' ? 'agy' : 'claude');
    fetch(`/api/proposals/${p.id}/approve`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ details: details || undefined, engine }),
    })
      .then(async (r) => {
        if (!r.ok) throw new Error((await r.text()) || `HTTP ${r.status}`);
        // The agent starts in the background; its desk doesn't open (the session list shows it working).
        const res = await r.json();
        if (res?.continued) setError(null);
      })
      .catch((e) => setError(e.message))
      .finally(() => setBusyProposal(null));
  };
  // A goal whose steps were all dismissed (and chats closed) is still open: start a fresh chat on it.
  const startGoalChat = (goalId: number, text: string) => {
    setGoalChatBusy(true);
    fetch(`/api/goals/${goalId}/start`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ prompt: text.trim() }),
    })
      .then(async (r) => {
        if (!r.ok) throw new Error((await r.text()) || `HTTP ${r.status}`);
        await r.json();
        setGoalChat(null);
        setError(null);
      })
      .catch((e) => setError(e.message))
      .finally(() => setGoalChatBusy(false));
  };
  const dismissProposal = (p: Proposal) => run(call('DELETE', `/api/proposals/${p.id}`));
  // Scope: a step becomes a goal (its later steps must serve it, capped and reviewed); closing a goal clears its steps.
  const openDialog = (d: GoalDialogState) => {
    setDialogError(null);
    setDialog(d);
  };
  const makeGoal = (p: Proposal) =>
    openDialog({ mode: 'create', proposalId: p.id, title: parseStepCategory(p.text).cleanText, project: p.project });
  const editGoal = (g: Goal) =>
    openDialog({ mode: 'edit', goalId: g.id, title: g.title, doneWhen: g.doneWhen, nonGoals: g.nonGoals ?? '', project: g.project });
  const closeGoal = (b: Bucket) => {
    if (typeof b.key !== 'number') return;
    openDialog({ mode: 'close', goalId: b.key, title: b.title, doneWhen: b.goal?.doneWhen, openSteps: b.steps.length, project: b.project });
  };
  const submitDialog = async (r: GoalDialogResult) => {
    if (!dialog) return;
    setDialogBusy(true);
    setDialogError(null);
    try {
      if (r.mode === 'create' && dialog.mode === 'create') {
        const res = await fetch(`/api/proposals/${dialog.proposalId}/goal`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ doneWhen: r.doneWhen, nonGoals: r.nonGoals }),
        });
        if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
        const id = (await res.json())?.id;
        if (typeof id === 'number') setGoalView(id);
      } else if (r.mode === 'edit' && dialog.mode === 'edit') {
        await call('PATCH', `/api/goals/${dialog.goalId}`, { title: r.title, doneWhen: r.doneWhen, nonGoals: r.nonGoals });
      } else if (r.mode === 'close' && dialog.mode === 'close') {
        await call('PATCH', `/api/goals/${dialog.goalId}`, { status: r.status });
        setGoalView(null);
      }
      setDialog(null);
    } catch (e) {
      setDialogError(e instanceof Error ? e.message : String(e));
    } finally {
      setDialogBusy(false);
    }
  };
  // Within a bucket, steps stay grouped by the agent that proposed them.
  const bySession = (steps: Proposal[]) => {
    const m = new Map<string, Proposal[]>();
    for (const p of steps) m.set(p.session, [...(m.get(p.session) ?? []), p]);
    return [...m.values()];
  };

  const add = (e: React.FormEvent) => {
    e.preventDefault();
    if (!title.trim()) return;
    if (dueTime) askNotifyPermission();
    const day = due || (dueTime ? today() : '');
    run(call('POST', '/api/tasks', { title: title.trim(), due: day || null, dueTime: dueTime || null, priority }));
    setTitle('');
    setDue('');
    setDueTime('');
  };

  const handToAgent = (t: Task) =>
    run(
      data
        .hire(`Work on this pending priority: "${t.title}"${t.due ? ` (due ${t.due})` : ''}. Use the workspace skills if they help.`)
        .then((sessionId) => {
          data.openSession(sessionId);
          return call('PATCH', `/api/tasks/${t.id}`, { sessionId });
        })
    );

  const handProjectStep = (project: string, stepText: string) =>
    run(
      data
        .hire(`p:${project} Work on this next step from next/${project}.md: "${stepText}"`)
        .then((sessionId) => data.openSession(sessionId))
    );

  const toggleProjectStep = (project: string, index: number) =>
    run(
      updateProjectContext(project, { toggleIndex: index }).then(() => {
        data.onRefreshProjects?.();
      })
    );

  const renderProposal = (p: Proposal) => {
    const parsed = parseStepCategory(p.text);
    const isEditing = editingProposalId === p.id;
    const customText = proposalDetails[p.id] ?? '';
    const hasCustom = customText.trim().length > 0;
    const currentEngine = proposalEngines[p.id] ?? (p.engine === 'agy' ? 'agy' : 'claude');
    const isLong = parsed.cleanText.length > PROPOSAL_CHAR_LIMIT;
    const isExpanded = !!expandedProposalTexts[p.id];
    const { truncated } = truncateAtWord(parsed.cleanText, PROPOSAL_CHAR_LIMIT);
    return (
      <li key={p.id} className="rounded-xl bg-card border border-line p-2.5 space-y-2 shadow-2xs">
        {/* Step text and badge: tag smaller at top right, step text taking full available width */}
        <div className="space-y-1">
          {parsed.label && (
            <div className="flex items-center justify-end">
              <span
                className={`inline-flex items-center text-[8.5px] font-mono uppercase px-1.5 py-0.2 rounded-md border tracking-wider shrink-0 leading-tight ${parsed.badgeClass}`}
              >
                {parsed.label}
              </span>
            </div>
          )}
          <p className="text-xs leading-relaxed text-ink w-full break-words">
            {isExpanded || !isLong ? parsed.cleanText : truncated}
            {isLong && (
              <button
                type="button"
                onClick={() =>
                  setExpandedProposalTexts((prev) => ({
                    ...prev,
                    [p.id]: !prev[p.id],
                  }))
                }
                className="ml-1.5 text-[11px] font-semibold text-azure hover:underline cursor-pointer select-none inline"
              >
                {isExpanded ? 'See less' : 'See more'}
              </button>
            )}
          </p>
          {hasCustom && !isEditing && (
            <button
              type="button"
              onClick={() => setEditingProposalId(p.id)}
              title="Click to edit instructions"
              className="inline-flex items-center gap-1 text-[10px] font-mono text-azure bg-azure-soft border border-azure-line px-1.5 py-0.5 rounded cursor-pointer hover:underline text-left max-w-full truncate"
            >
              <MessageSquarePlus className="w-3 h-3 shrink-0" />
              <span className="truncate">Instructions: {customText.trim()}</span>
            </button>
          )}
        </div>

        {/* Action bar: responsive flex layout, prevent any overflow */}
        <div className="flex items-center justify-between gap-1.5 pt-1.5 border-t border-line/50 flex-wrap">
          <button
            type="button"
            onClick={() => dismissProposal(p)}
            title="Dismiss suggestion"
            aria-label="Dismiss suggestion"
            className="inline-flex items-center gap-1 text-[10px] font-mono text-muted hover:text-red-600 hover:bg-red-50 dark:hover:bg-red-950/25 px-1.5 py-0.5 rounded transition cursor-pointer shrink-0"
          >
            <X className="w-3 h-3 shrink-0" />
            <span>Dismiss</span>
          </button>
          <div className="flex items-center gap-1 sm:gap-1.5 flex-wrap ml-auto">
            <button
              type="button"
              onClick={() => toggleProposalEngine(p)}
              title={`Agent: ${currentEngine === 'claude' ? 'Claude' : 'Antigravity (agy)'} (click to switch to ${currentEngine === 'claude' ? 'agy' : 'claude'})`}
              className={`px-1.5 sm:px-2 py-0.5 rounded-lg text-[9.5px] sm:text-[10px] font-mono font-bold border transition cursor-pointer inline-flex items-center gap-1 select-none whitespace-nowrap shrink-0 ${
                currentEngine === 'agy'
                  ? 'bg-azure-soft text-azure border-azure-line hover:bg-azure/25'
                  : 'bg-apricot-soft text-apricot border-apricot-line hover:bg-apricot/25'
              }`}
            >
              <span className="shrink-0">{currentEngine === 'claude' ? '⚡' : '🌀'}</span>
              <span>{currentEngine}</span>
            </button>
            <button
              type="button"
              onClick={() => setEditingProposalId(isEditing ? null : p.id)}
              title={isEditing ? 'Hide custom context' : 'Add custom context / instructions for agent'}
              aria-label="Add custom context"
              className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-lg text-[9.5px] sm:text-[10px] font-mono border transition cursor-pointer whitespace-nowrap shrink-0 ${
                isEditing || hasCustom
                  ? 'text-azure bg-azure-soft border-azure-line'
                  : 'text-muted border-line/60 hover:text-azure hover:bg-azure-soft hover:border-azure-line/50'
              }`}
            >
              <MessageSquarePlus className="w-3 h-3 shrink-0" />
              <span>{hasCustom ? 'Context' : '+ Context'}</span>
            </button>
            <button
              type="button"
              onClick={() => approveProposal(p, customText, currentEngine)}
              disabled={busyProposal !== null}
              title={hasCustom ? `Go with ${currentEngine} & custom instructions` : `Go: a new ${currentEngine} agent takes this step over`}
              className="inline-flex items-center gap-1 px-2.5 py-0.5 sm:py-1 rounded-lg bg-azure text-white text-[10.5px] sm:text-[11px] font-semibold hover:bg-azure/85 disabled:opacity-50 cursor-pointer shadow-2xs whitespace-nowrap shrink-0"
            >
              <Play className="w-3 h-3 shrink-0" />{' '}
              <span>
                {busyProposal === p.id
                  ? 'Starting…'
                  : p.kind === 'done'
                    ? 'Mark goal done'
                    : p.kind === 'review'
                      ? 'Continue'
                      : p.kind === 'gate'
                        ? 'Approve'
                        : 'Go'}
              </span>
            </button>
            {!p.goal && (p.kind ?? 'step') === 'step' && (
              <button
                type="button"
                onClick={() => makeGoal(p)}
                title="Turn this step into a goal: its chat works toward it from now on (at most 3 open steps, a review after 4 in a row)"
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-lg text-[9.5px] sm:text-[10px] font-mono border text-muted border-line/60 hover:text-apricot hover:bg-apricot-soft hover:border-apricot-line transition cursor-pointer whitespace-nowrap shrink-0"
              >
                <Target className="w-3 h-3 shrink-0" />
                <span>Goal</span>
              </button>
            )}
          </div>
        </div>

        {isEditing && (
          <div className="pt-2 border-t border-line/60 space-y-1.5">
            <div className="flex items-center justify-between text-[10px] text-muted font-mono flex-wrap gap-1">
              <div className="flex items-center gap-1.5 flex-wrap">
                <span>Agent:</span>
                <div className="inline-flex items-center p-0.5 rounded-lg bg-paper border border-line">
                  <button
                    type="button"
                    onClick={() => setProposalEngines((prev) => ({ ...prev, [p.id]: 'claude' }))}
                    className={`px-1.5 py-0.5 rounded text-[9px] font-mono font-bold transition cursor-pointer whitespace-nowrap shrink-0 ${
                      currentEngine === 'claude'
                        ? 'bg-apricot text-white shadow-2xs'
                        : 'text-muted hover:text-ink'
                    }`}
                  >
                    ⚡ claude
                  </button>
                  <button
                    type="button"
                    onClick={() => setProposalEngines((prev) => ({ ...prev, [p.id]: 'agy' }))}
                    className={`px-1.5 py-0.5 rounded text-[9px] font-mono font-bold transition cursor-pointer whitespace-nowrap shrink-0 ${
                      currentEngine === 'agy'
                        ? 'bg-azure text-white shadow-2xs'
                        : 'text-muted hover:text-ink'
                    }`}
                  >
                    🌀 agy
                  </button>
                </div>
              </div>
              <button
                type="button"
                onClick={() => setEditingProposalId(null)}
                className="text-faint hover:text-ink cursor-pointer ml-auto"
              >
                Done
              </button>
            </div>
            <textarea
              value={customText}
              onChange={(e) => setProposalDetails((prev) => ({ ...prev, [p.id]: e.target.value }))}
              onPaste={(e) =>
                pasteImages(
                  e,
                  (ref) =>
                    setProposalDetails((prev) => ({
                      ...prev,
                      [p.id]: withPiece(prev[p.id] ?? '', ref),
                    })),
                  setError
                )
              }
              onKeyDown={(e) => {
                if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
                  e.preventDefault();
                  approveProposal(p, customText, currentEngine);
                }
              }}
              rows={2}
              placeholder="Add instructions, constraints, or specifics for the agent (Ctrl+Enter to Go)..."
              className="w-full text-xs rounded-lg border border-line bg-paper/70 px-2.5 py-1.5 text-ink placeholder:text-faint focus:outline-none focus:border-azure focus:ring-1 focus:ring-azure resize-y"
              autoFocus
            />
            <div className="flex items-center justify-between gap-1.5 flex-wrap pt-0.5">
              <span className="text-[10px] font-mono text-faint">Ctrl+Enter to Go</span>
              <div className="flex items-center gap-1.5 flex-wrap ml-auto">
                {hasCustom && (
                  <button
                    type="button"
                    onClick={() => {
                      setProposalDetails((prev) => {
                        const next = { ...prev };
                        delete next[p.id];
                        return next;
                      });
                    }}
                    className="text-[10px] text-red-600 hover:underline px-1 py-0.5 cursor-pointer"
                  >
                    Clear note
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => approveProposal(p, customText, currentEngine)}
                  disabled={busyProposal !== null}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-azure text-white text-[11px] font-semibold hover:bg-azure/85 disabled:opacity-50 cursor-pointer shadow-2xs whitespace-nowrap shrink-0"
                >
                  <Play className="w-3 h-3 shrink-0" /> <span>{busyProposal === p.id ? 'Starting…' : hasCustom ? `Go with ${currentEngine}` : 'Go'}</span>
                </button>
              </div>
            </div>
          </div>
        )}
      </li>
    );
  };

  // How far a goal's chain got (sessions run in a row) against its review cap.
  const chainOf = (g: Goal) => ({ done: g.sessions > 0 ? Math.min(g.depth + 1, g.maxDepth) : 0, max: g.maxDepth || 4 });
  const chainBar = (g: Goal) => {
    const { done, max } = chainOf(g);
    return (
      <span className="flex items-center gap-0.5 w-full" title={`Chain ${done}/${max}: a review comes after ${max} steps in a row`}>
        {Array.from({ length: max }, (_, i) => (
          <span key={i} className={`h-1 flex-1 rounded-full ${i < done ? (done >= max ? 'bg-sun' : 'bg-apricot') : 'bg-line'}`} />
        ))}
      </span>
    );
  };
  const statusChips = (b: Bucket) => (
    <>
      {b.goal && (
        <span
          className={`px-1.5 rounded-md border shrink-0 ${STATUS_STYLE[b.goal.status] ?? STATUS_STYLE.open}`}
          title={b.goal.status === 'reopened' ? `Came back after done (${b.goal.reopenCount ?? 1}×)` : `Status: ${b.goal.status}`}
        >
          {b.goal.status}
          {(b.goal.reopenCount ?? 0) > 0 && b.goal.status !== 'reopened' ? ` ↺${b.goal.reopenCount}` : ''}
        </span>
      )}
      {b.needsGate && (
        <span className="px-1.5 rounded-md bg-sun/25 border border-sun text-ink shrink-0" title="Commit / push / promote waits on your tap">
          gate
        </span>
      )}
      {b.needsDone && (
        <span className="inline-flex items-center gap-0.5 px-1.5 rounded-md bg-ok-soft border border-ok-line text-emerald-700 shrink-0">
          <CheckCircle2 className="w-2.5 h-2.5" /> met?
        </span>
      )}
      {b.needsReview && <span className="px-1.5 rounded-md bg-apricot-soft border border-apricot-line text-apricot shrink-0">review</span>}
      {b.live > 0 && (
        <span className="inline-flex items-center gap-1 shrink-0">
          <span className="w-1.5 h-1.5 rounded-full bg-sun animate-pulse" /> {b.live} running
        </span>
      )}
      {!b.isGroup && b.steps.length === 0 && b.live === 0 && !b.goal && <span className="text-faint shrink-0">idle</span>}
      {b.isGroup && <span className="shrink-0">{b.sessions} agent{b.sessions === 1 ? '' : 's'}</span>}
    </>
  );

  const renderParked = (items: Parked[], collapsible: boolean) => (
    <div className="pt-2 border-t border-line/60 space-y-1">
      <button
        type="button"
        onClick={() => collapsible && setShowParked((v) => !v)}
        className={`w-full flex items-center gap-1.5 px-1 text-[10px] font-mono uppercase tracking-wider text-muted ${collapsible ? 'hover:text-ink cursor-pointer' : 'cursor-default'}`}
        title="Off-goal ideas agents set aside instead of proposing them"
      >
        <Lightbulb className="w-3 h-3" /> Parked ideas ({items.length}) {collapsible && (showParked ? '▾' : '▸')}
      </button>
      {(!collapsible || showParked) && (
        <ul className="space-y-1">
          {items.map((i) => (
            <li key={i.id} className="flex items-start gap-1.5 rounded-lg bg-card border border-line px-2 py-1.5 text-[11px] text-ink">
              <span className="flex-1 break-words">
                {i.project && <span className="font-mono text-[9.5px] text-muted mr-1">{i.project}</span>}
                {i.text}
              </span>
              <button
                type="button"
                onClick={() =>
                  run(
                    data.hire(`${i.project ? `p:${i.project} ` : ''}${i.text}`).then((id) => {
                      data.openSession(id);
                      return call('DELETE', `/api/parked/${i.id}`);
                    })
                  )
                }
                title="Start an agent on this idea"
                className="text-azure hover:bg-azure-soft rounded p-0.5 cursor-pointer shrink-0"
              >
                <Play className="w-3 h-3" />
              </button>
              <button
                type="button"
                onClick={() => run(call('DELETE', `/api/parked/${i.id}`))}
                title="Forget this idea"
                className="text-muted hover:text-red-600 rounded p-0.5 cursor-pointer shrink-0"
              >
                <X className="w-3 h-3" />
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );

  const renderGoalList = () => {
    const goalCount = buckets.filter((b) => !b.isGroup).length;
    return (
      <>
        {goalCount > 0 && (
          <GoalRadar
            goals={buckets.filter((b) => b.goal).map((b) => ({ ...b.goal!, openProposals: b.steps.length }))}
            onPick={(id) => setGoalView(id)}
          />
        )}
        <div className="flex items-center justify-between px-1">
          <span className="text-[10px] font-mono uppercase tracking-wider text-azure font-semibold">
            Next up · {goalCount} goal{goalCount === 1 ? '' : 's'}
          </span>
          {visibleProposals.length > 0 && (
            <span className="text-[10px] font-mono text-muted">
              {visibleProposals.length} step{visibleProposals.length === 1 ? '' : 's'} waiting
            </span>
          )}
        </div>
        <ul className="space-y-1.5">
          {buckets.map((b) => {
            const loose = b.isGroup;
            const has = b.steps.length > 0;
            return (
              <li key={String(b.key)}>
                <button
                  type="button"
                  onClick={() => setGoalView(b.key)}
                  title={b.goal?.doneWhen ? `Done when: ${b.goal.doneWhen}` : undefined}
                  className={`group w-full text-left rounded-2xl border p-2.5 flex items-center gap-2.5 transition cursor-pointer ${
                    has
                      ? 'bg-card border-line hover:border-azure-line shadow-2xs hover:shadow-[0_6px_16px_-10px_color-mix(in_srgb,var(--color-shadow)_50%,transparent)]'
                      : 'bg-paper/40 border-line/70 hover:bg-card hover:border-line'
                  }`}
                >
                  <span
                    className={`w-8 h-8 rounded-xl flex items-center justify-center shrink-0 border ${
                      loose ? 'bg-paper text-muted border-line' : has ? 'bg-apricot-soft text-apricot border-apricot-line' : 'bg-paper text-faint border-line'
                    }`}
                  >
                    {loose ? <Layers className="w-4 h-4" /> : <Target className="w-4 h-4" />}
                  </span>
                  <span className="flex-1 min-w-0 space-y-1">
                    <span className={`block text-xs font-bold leading-snug line-clamp-2 break-words ${has ? 'text-ink' : 'text-muted'}`}>{b.title}</span>
                    <span className="flex items-center gap-1.5 text-[10px] font-mono text-muted min-w-0 overflow-hidden">
                      {b.project && <span className="truncate min-w-0">{b.project}</span>}
                      {b.goal?.autopilot && (
                        <span className="px-1.5 rounded-md border text-[9px] font-mono uppercase bg-ok-soft text-emerald-700 border-ok-line shrink-0">
                          AUTO
                        </span>
                      )}
                      {statusChips(b)}
                    </span>
                    {b.goal && chainBar(b.goal)}
                  </span>
                  <span
                    className={`min-w-6 h-6 px-1.5 rounded-full text-[11px] font-mono font-bold flex items-center justify-center shrink-0 ${
                      has ? 'bg-azure text-white shadow-2xs' : 'bg-paper text-faint border border-line'
                    }`}
                    title={`${b.steps.length} step${b.steps.length === 1 ? '' : 's'} waiting`}
                  >
                    {b.steps.length}
                  </span>
                  <ChevronRight className="w-4 h-4 text-faint group-hover:text-azure group-hover:translate-x-0.5 transition shrink-0" />
                </button>
              </li>
            );
          })}
        </ul>
        {closedGoals.length > 0 && (
          <div className="pt-1 space-y-1">
            <button
              type="button"
              onClick={() => setShowClosed((v) => !v)}
              className="w-full flex items-center gap-1.5 px-1 text-[10px] font-mono uppercase tracking-wider text-muted hover:text-ink cursor-pointer"
              title="Goals closed lately. A bug in one? Reopen it: the same goal comes back with its history."
            >
              <CheckCircle2 className="w-3 h-3" /> Closed ({closedGoals.length}) {showClosed ? '▾' : '▸'}
            </button>
            {showClosed && (
              <ul className="space-y-1">
                {closedGoals.map((g) => (
                  <li key={g.id} className="rounded-lg bg-card border border-line px-2 py-1.5 text-[11px] text-ink space-y-1">
                    <div className="flex items-center gap-1.5">
                      <span className={`px-1.5 rounded-md border text-[9.5px] font-mono shrink-0 ${STATUS_STYLE[g.status] ?? STATUS_STYLE.open}`}>{g.status}</span>
                      <span className="flex-1 min-w-0 truncate" title={g.doneWhen ? `Done when: ${g.doneWhen}` : undefined}>
                        {g.project && <span className="font-mono text-[9.5px] text-muted mr-1">{g.project}</span>}
                        {g.title}
                      </span>
                      <button
                        type="button"
                        onClick={() => setReopening(reopening?.goal === g.id ? null : { goal: g.id, reason: '' })}
                        title="Reopen: something about it broke or isn't really done"
                        className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10px] font-semibold text-apricot hover:bg-apricot-soft cursor-pointer shrink-0"
                      >
                        <RotateCcw className="w-3 h-3" /> Reopen
                      </button>
                    </div>
                    {reopening?.goal === g.id && (
                      <form
                        onSubmit={(e) => {
                          e.preventDefault();
                          reopenGoal(g.id, reopening.reason);
                        }}
                        className="flex items-center gap-1"
                      >
                        <input
                          autoFocus
                          value={reopening.reason}
                          onChange={(e) => setReopening({ goal: g.id, reason: e.target.value })}
                          placeholder="What's wrong? (the next agent gets it)"
                          className="flex-1 min-w-0 rounded-md border border-line bg-paper/60 px-2 py-1 text-[11px] focus:outline-none focus:border-apricot-line"
                        />
                        <button type="submit" className="px-2 py-1 rounded-md bg-apricot text-white text-[10.5px] font-semibold cursor-pointer">
                          Reopen
                        </button>
                      </form>
                    )}
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}
      </>
    );
  };

  const renderBucketDetail = (b: Bucket) => {
    const idx = buckets.findIndex((x) => x.key === b.key);
    const n = buckets.length;
    const go = (d: number) => setGoalView(buckets[(idx + d + n) % n].key);
    const g = b.goal;
    const loose = b.isGroup;
    const goalParked = b.key === 'loose' ? [] : parked.filter((i) => i.goal === b.key);
    const navBtn = 'p-1 rounded-lg text-muted hover:text-ink hover:bg-paper disabled:opacity-30 disabled:hover:bg-transparent cursor-pointer transition';
    return (
      <div key={String(b.key)} className="space-y-2.5 animate-paneIn">
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setGoalView(null)}
            className="inline-flex items-center gap-0.5 pl-0.5 pr-2 py-1 rounded-lg text-[11px] font-semibold text-azure hover:bg-azure-soft cursor-pointer transition"
          >
            <ChevronLeft className="w-4 h-4" /> All goals
          </button>
          <span className="ml-auto text-[10px] font-mono text-faint tabular-nums">
            {idx + 1}/{n}
          </span>
          <button type="button" disabled={n < 2} onClick={() => go(-1)} title="Previous goal" aria-label="Previous goal" className={navBtn}>
            <ChevronLeft className="w-4 h-4" />
          </button>
          <button type="button" disabled={n < 2} onClick={() => go(1)} title="Next goal" aria-label="Next goal" className={navBtn}>
            <ChevronRight className="w-4 h-4" />
          </button>
        </div>

        {/* The goal itself: what it is, when it's met, how far the chain got */}
        <div className={`rounded-2xl border p-3 space-y-2.5 ${loose ? 'bg-paper/55 border-line' : 'bg-apricot-soft/45 border-apricot-line'}`}>
          <div className="flex items-start gap-2.5">
            <span
              className={`w-8 h-8 rounded-xl flex items-center justify-center shrink-0 border ${
                loose ? 'bg-card text-muted border-line' : 'bg-card text-apricot border-apricot-line'
              }`}
            >
              {loose ? <Layers className="w-4 h-4" /> : <Target className="w-4 h-4" />}
            </span>
            <div className="flex-1 min-w-0 space-y-0.5">
              <p className="text-[13px] font-bold text-ink leading-snug break-words">{b.title}</p>
              <div className="flex items-center gap-1.5 flex-wrap text-[10px] font-mono text-muted">
                {b.project && <span className="px-1.5 rounded-md bg-card border border-line">{b.project}</span>}
                {g && (
                  <span>
                    {g.sessions} session{g.sessions === 1 ? '' : 's'}
                  </span>
                )}
                {statusChips(b)}
              </div>
            </div>
          </div>
          {loose ? (
            <p className="text-[11px] text-muted leading-relaxed">
              A group: steps, deadlines and ideas from chats without a goal. A chat started with <code className="font-mono">goal: …</code> (or told so
              later) keeps its steps under that goal. To scope one of these, press <b>Goal</b>: its chat works toward it from then on.
            </p>
          ) : (
            <>
              {g?.doneWhen && (
                <div className="rounded-xl bg-card/80 border border-line/80 px-2.5 py-1.5">
                  <div className="text-[9.5px] font-mono uppercase tracking-wider text-muted">Done when</div>
                  <p className="text-[11.5px] text-ink break-words">{g.doneWhen}</p>
                </div>
              )}
              {g?.nonGoals && (
                <div className="rounded-xl bg-card/80 border border-line/80 px-2.5 py-1.5">
                  <div className="text-[9.5px] font-mono uppercase tracking-wider text-muted">Out of scope</div>
                  <p className="text-[11.5px] text-ink break-words">{g.nonGoals}</p>
                </div>
              )}
              {g && (
                <div className="space-y-1">
                  {chainBar(g)}
                  <div className="flex justify-between text-[9.5px] font-mono text-muted">
                    <span>
                      chain {chainOf(g).done}/{chainOf(g).max}
                    </span>
                    <span>
                      {b.steps.length}/{g.maxOpen} open
                    </span>
                  </div>
                </div>
              )}
              {g && (
                <div className="flex items-center justify-between gap-2 rounded-xl bg-card/80 border border-line/80 px-2.5 py-1.5">
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5 text-[10.5px] font-semibold text-ink">
                      <span>Autopilot</span>
                      <span
                        className={`px-1.5 rounded-md border text-[9px] font-mono uppercase ${
                          g.autopilot ? 'bg-ok-soft text-emerald-700 border-ok-line' : 'bg-paper text-faint border-line'
                        }`}
                      >
                        {g.autopilot ? 'ON' : 'OFF'}
                      </span>
                    </div>
                    <p className="text-[10px] text-muted leading-snug">
                      {g.autopilot ? 'Runs next pending steps automatically.' : 'Manual mode — steps wait for your tap.'}
                    </p>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={Boolean(g.autopilot)}
                    aria-label={`Toggle Autopilot for Goal #${g.id}`}
                    disabled={autopilotBusyGoalId === g.id}
                    onClick={() => toggleGoalAutopilot(g)}
                    className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition cursor-pointer disabled:opacity-50 ${
                      g.autopilot ? 'bg-emerald-500 border-emerald-600' : 'bg-paper border-line hover:border-azure-line'
                    }`}
                  >
                    <span
                      className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white shadow transition ${
                        g.autopilot ? 'translate-x-[18px]' : 'translate-x-[2px]'
                      }`}
                    />
                  </button>
                </div>
              )}
              <div className="flex items-center gap-1.5 pt-0.5">
                {g && (
                  <button
                    type="button"
                    onClick={() => editGoal(g)}
                    className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[10.5px] font-semibold text-muted bg-card border border-line hover:text-ink hover:border-azure-line cursor-pointer transition"
                  >
                    <Pencil className="w-3 h-3" /> Edit
                  </button>
                )}
                {g && (
                  <button
                    type="button"
                    onClick={() => loadHistory(g.id)}
                    title="What happened to this goal: status changes, decisions, commits, reopens, lessons"
                    className={`inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[10.5px] font-semibold bg-card border cursor-pointer transition ${
                      history?.goal === g.id ? 'text-azure border-azure-line' : 'text-muted border-line hover:text-ink hover:border-azure-line'
                    }`}
                  >
                    <History className="w-3 h-3" /> History
                  </button>
                )}
                {g && (
                  <button
                    type="button"
                    onClick={() => setGoalChat(goalChat?.goal === g.id ? null : { goal: g.id, text: '' })}
                    title="Start a new chat that works toward this goal (it gets the last goal chat's folders and services)"
                    className="inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[10.5px] font-semibold text-azure bg-card border border-line hover:border-azure-line cursor-pointer transition"
                  >
                    <MessageSquarePlus className="w-3 h-3" /> New chat
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => closeGoal(b)}
                  className="ml-auto inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[10.5px] font-semibold text-emerald-700 bg-card border border-line hover:bg-ok-soft hover:border-ok-line cursor-pointer transition"
                >
                  <CheckCircle2 className="w-3 h-3" /> Close goal
                </button>
              </div>
            </>
          )}
        </div>

        {g && history?.goal === g.id && (
          <ol className="rounded-2xl border border-line bg-card p-2.5 space-y-1 max-h-56 overflow-y-auto">
            {history.events.length === 0 && <li className="text-[11px] text-muted">Nothing logged yet.</li>}
            {[...history.events].reverse().map((e) => (
              <li key={e.id} className="flex items-baseline gap-2 text-[10.5px] leading-snug">
                <span className="font-mono text-faint shrink-0 tabular-nums">{e.at.slice(5, 16).replace('T', ' ')}</span>
                <span className="font-mono font-semibold text-muted shrink-0 w-14">{e.kind}</span>
                <span className="text-ink break-words min-w-0">{e.data}</span>
              </li>
            ))}
          </ol>
        )}
        {g && goalChat?.goal === g.id && (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              startGoalChat(g.id, goalChat.text);
            }}
            className="rounded-2xl border border-azure-line bg-card p-2.5 space-y-2"
          >
            <textarea
              autoFocus
              rows={3}
              value={goalChat.text}
              onChange={(e) => setGoalChat({ goal: g.id, text: e.target.value })}
              onPaste={(e) =>
                pasteImages(
                  e,
                  (ref) =>
                    setGoalChat((cur) =>
                      cur ? { ...cur, text: withPiece(cur.text, ref) } : { goal: g.id, text: withPiece('', ref) }
                    ),
                  setError
                )
              }
              onKeyDown={(e) => {
                if (chatEnter(e) === 'send') startGoalChat(g.id, goalChat.text);
              }}
              placeholder="What should the new chat do for this goal? Leave empty to let it pick the next step toward Done when."
              className="w-full resize-none rounded-xl border border-line bg-paper/60 px-2.5 py-1.5 text-[11.5px] text-ink placeholder:text-muted focus:outline-none focus:border-azure-line"
            />
            <div className="flex items-center justify-end gap-1.5">
              <button
                type="button"
                onClick={() => setGoalChat(null)}
                className="px-2 py-1 rounded-lg text-[10.5px] font-semibold text-muted hover:text-ink cursor-pointer transition"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={goalChatBusy}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[10.5px] font-semibold text-white bg-azure hover:opacity-90 disabled:opacity-50 cursor-pointer transition"
              >
                <Play className="w-3 h-3" /> {goalChatBusy ? 'Starting…' : 'Start chat'}
              </button>
            </div>
          </form>
        )}
        {b.steps.length === 0 ? (
          <div className="rounded-2xl border border-dashed border-line p-4 text-center text-[11px] text-muted leading-relaxed space-y-2">
            <p>No steps waiting. {b.live > 0 ? 'An agent is on it; its next steps land here.' : 'Start a new chat to keep going, or close the goal once it is met.'}</p>
            {g && goalChat?.goal !== g.id && (
              <button
                type="button"
                onClick={() => setGoalChat({ goal: g.id, text: '' })}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[10.5px] font-semibold text-azure bg-card border border-azure-line hover:bg-azure-soft cursor-pointer transition"
              >
                <MessageSquarePlus className="w-3 h-3" /> New chat for this goal
              </button>
            )}
          </div>
        ) : (
          bySession(b.steps).map((group) => {
            const first = group[0];
            return (
              <div key={first.session} className="space-y-1.5">
                <div className="flex items-center gap-1.5 px-1">
                  <button
                    type="button"
                    onClick={() => data.openSession(first.session)}
                    title="Open the agent that proposed these"
                    className="flex-1 min-w-0 flex items-center gap-1.5 text-left text-[10.5px] text-muted hover:text-azure cursor-pointer"
                  >
                    <Bot className="w-3.5 h-3.5 shrink-0" />
                    {loose && <span className="font-bold shrink-0">{first.project || 'General'}</span>}
                    <span className="truncate">{first.title}</span>
                    <span className="shrink-0">↗</span>
                  </button>
                  {group.length > 1 && (
                    <button
                      type="button"
                      onClick={() => {
                        for (const p of group) dismissProposal(p);
                      }}
                      title="Dismiss all steps from this agent"
                      className="text-[10px] font-mono text-muted hover:text-red-700 hover:bg-red-50 dark:hover:bg-red-950/20 px-1.5 py-0.5 rounded transition cursor-pointer shrink-0"
                    >
                      Skip all
                    </button>
                  )}
                </div>
                <ul className="space-y-1.5">{group.map((p) => renderProposal(p))}</ul>
              </div>
            );
          })
        )}

        {goalParked.length > 0 && renderParked(goalParked, false)}
      </div>
    );
  };

  const isDecisions = tab === 'decisions';
  const totalPriorities = pending.length + projectNextSteps.length;

  return (
    <aside className="h-full max-h-full w-full flex flex-col rounded-3xl bg-card/95 backdrop-blur-md border-2 border-line shadow-[0_14px_36px_-14px_color-mix(in_srgb,var(--color-shadow)_45%,transparent)] overflow-hidden">
      {/* Segmented Tab Header: Instant switch between Decisions and Priorities + Minimize Button */}
      <div className="p-2 sm:p-2.5 bg-paper/65 border-b border-line shrink-0 flex items-center gap-1.5">
        <div className="flex-1 grid grid-cols-2 gap-1 sm:gap-1.5 p-1 rounded-2xl bg-paper/90 border border-line/80 min-w-0">
          <button
            type="button"
            onClick={() => setTab('decisions')}
            className={`cursor-pointer py-1.5 px-1.5 sm:px-2.5 rounded-xl text-xs font-bold flex items-center justify-center gap-1 sm:gap-1.5 min-w-0 transition ${
              isDecisions ? 'bg-card text-ink shadow-xs border border-line' : 'text-muted hover:text-ink'
            }`}
          >
            <HelpCircle className={`w-3.5 h-3.5 shrink-0 ${decisionsCount > 0 ? 'text-sun' : 'text-muted'}`} />
            <span className="truncate">Decisions</span>
            <div className="flex items-center gap-1 shrink-0">
              {visibleApprovals.length > 0 && (
                <span
                  title={`${visibleApprovals.length} agents waiting on your answer`}
                  className="font-mono text-[10px] px-1.5 py-0.2 rounded-full bg-sun text-ink font-semibold shrink-0 whitespace-nowrap shadow-2xs"
                >
                  {visibleApprovals.length}
                </span>
              )}
              {visibleProposals.length > 0 && (
                <span
                  title={`${visibleProposals.length} continuation steps proposed`}
                  className="font-mono text-[10px] px-1.5 py-0.2 rounded-full bg-azure-soft text-azure border border-azure-line shrink-0 whitespace-nowrap"
                >
                  +{visibleProposals.length}
                </span>
              )}
              {visibleApprovals.length === 0 && visibleProposals.length === 0 && (
                <span
                  className="font-mono text-[10px] px-1.5 py-0.2 rounded-full bg-paper text-muted border border-line shrink-0 whitespace-nowrap"
                >
                  0
                </span>
              )}
            </div>
          </button>

          <button
            type="button"
            onClick={() => setTab('priorities')}
            className={`cursor-pointer py-1.5 px-1.5 sm:px-2.5 rounded-xl text-xs font-bold flex items-center justify-center gap-1 sm:gap-1.5 min-w-0 transition ${
              !isDecisions ? 'bg-card text-ink shadow-xs border border-line' : 'text-muted hover:text-ink'
            }`}
          >
            <Flag className="w-3.5 h-3.5 shrink-0 text-apricot" />
            <span className="truncate">Priorities</span>
            <span className="font-mono text-[10px] px-1.5 py-0.2 rounded-full bg-apricot-soft text-apricot border border-apricot-line shrink-0 whitespace-nowrap">
              {totalPriorities}
            </span>
          </button>
        </div>

        {data.onCollapse && (
          <button
            type="button"
            onClick={data.onCollapse}
            title="Minimize Decisions & Priorities panel to expand cards and conversation"
            className="p-1.5 sm:p-2 rounded-xl bg-paper/90 hover:bg-card border border-line/80 text-muted hover:text-ink transition cursor-pointer shrink-0"
          >
            <PanelRightClose className="w-4 h-4" />
          </button>
        )}
      </div>

      {/* Scrollable 90% Window Body */}
      <div className="flex-1 min-h-0 overflow-y-auto p-3.5 space-y-3">
        {error && <p className="px-2 py-1 rounded-lg bg-red-50 border border-red-200 text-[11px] text-red-700">{error}</p>}

        {isDecisions ? (
          /* ==================== DECISIONS TAB ==================== */
          <>
            <div className="flex items-center justify-between px-1">
              <span className="text-[11px] font-mono text-muted">
                {visibleApprovals.length > 0
                  ? `${visibleApprovals.length} waiting on you`
                  : 'No agent is waiting on you'}
              </span>
              <button
                type="button"
                onClick={() => setTab('priorities')}
                className="text-[11px] font-mono text-azure hover:underline cursor-pointer"
              >
                Jump to Priorities →
              </button>
            </div>

            {decisionsCount === 0 && buckets.length === 0 && parked.length === 0 ? (
              <div className="rounded-2xl bg-paper/55 border border-line p-5 text-center space-y-2">
                <p className="text-xs font-semibold text-ink">No pending decisions</p>
                <p className="text-[11px] text-muted leading-relaxed">
                  <b>Waiting on you</b>: questions and tool approvals from agents still working (also on Telegram).
                  <br />
                  <b>Next up</b>: what an agent would do next, proposed when it ends its turn. Approve one and a new agent
                  continues with the context.
                </p>
                {archivedApprovalsCount > 0 && !showArchived && (
                  <div className="pt-2">
                    <p className="text-[11px] text-muted font-mono">
                      {archivedApprovalsCount} decision{archivedApprovalsCount === 1 ? '' : 's'} archived with projects.
                    </p>
                    <button
                      type="button"
                      onClick={() => setShowArchived(true)}
                      className="mt-1 text-xs text-azure font-semibold hover:underline cursor-pointer"
                    >
                      Show {archivedApprovalsCount} archived decision{archivedApprovalsCount === 1 ? '' : 's'}
                    </button>
                  </div>
                )}
                <button
                  type="button"
                  onClick={() => setTab('priorities')}
                  className="mt-1 px-3 py-1.5 rounded-xl bg-azure-soft text-azure border border-azure-line text-xs font-semibold cursor-pointer"
                >
                  View {totalPriorities} Priorities
                </button>
              </div>
            ) : (
              <div className="space-y-3">
                {visibleApprovals.length > 0 && (
                  <div className="px-1 text-[10px] font-mono uppercase tracking-wider text-apricot font-semibold">
                    Waiting on you · agent is mid-task
                  </div>
                )}
                {visibleApprovals.map((a) => {
                  const sess = data.sessions[a.session];
                  const projName = sess?.project || 'General';
                  return (
                    <div key={a.id} className="rounded-2xl bg-paper/60 border-2 border-apricot-line p-3 space-y-2 shadow-2xs">
                      <div className="flex items-center justify-between gap-2">
                        <button
                          type="button"
                          onClick={() => {
                            if (sess?.project && data.onFocusProject) {
                              data.onFocusProject(sess.project);
                            } else {
                              data.openSession(a.session);
                            }
                          }}
                          className="inline-flex items-center gap-1.5 text-xs font-bold text-apricot hover:underline truncate cursor-pointer"
                        >
                          <span className="w-2 h-2 rounded-full bg-sun animate-pulse shrink-0" />
                          <span className="truncate">{projName}</span>
                          {sess?.title && <span className="text-[10px] font-normal text-muted truncate">· {sess.title}</span>}
                        </button>
                        <button
                          type="button"
                          onClick={() => data.openSession(a.session)}
                          className="text-[10px] font-mono text-azure hover:underline shrink-0 cursor-pointer"
                        >
                          Session ↗
                        </button>
                      </div>
                      <div className="[&>div]:!mr-0">
                        <AgentQuestion a={a} />
                      </div>
                    </div>
                  );
                })}

                {/* Next up, grouped by goal: the list, or one goal drilled into */}
                {buckets.length > 0 && (
                  <div className={`space-y-2 ${visibleApprovals.length > 0 ? 'pt-2 border-t border-line/60' : ''}`}>
                    {openBucket ? renderBucketDetail(openBucket) : renderGoalList()}
                  </div>
                )}
                {!openBucket && parked.length > 0 && renderParked(parked, true)}
              </div>
            )}
          </>
        ) : (
          /* ==================== PRIORITIES TAB ==================== */
          <>
            <div className="flex items-center justify-between px-1">
              <div className="flex items-center gap-2">
                <span className="text-[11px] font-mono text-muted">{pending.length} priorities</span>
                {overdue > 0 && (
                  <span className="text-[10px] font-semibold px-1.5 py-0.5 rounded-full bg-red-100 text-red-700 border border-red-200">
                    {overdue} overdue
                  </span>
                )}
              </div>
              {visibleApprovals.length > 0 && (
                <button
                  type="button"
                  onClick={() => setTab('decisions')}
                  className="text-[10px] font-mono px-2 py-0.5 rounded-full bg-sun text-ink font-semibold cursor-pointer"
                >
                  {visibleApprovals.length} waiting decision{visibleApprovals.length === 1 ? '' : 's'}
                </button>
              )}
            </div>

            {pending.length === 0 && projectNextSteps.length === 0 ? (
              <p className="px-2 py-3 text-xs text-faint text-center">Nothing pending. Add what matters below.</p>
            ) : (
              <ul className="space-y-1.5">
                {pending.map((t) => (
                  <Row key={t.id} t={t} now={now} data={data} onRun={run} onHand={handToAgent} />
                ))}
              </ul>
            )}

            {/* Project Next Steps synced directly with workspace/next/<Project>.md */}
            {projectNextSteps.length > 0 && (
              <div className="pt-2 border-t border-line/70 space-y-1.5">
                <div className="flex items-center justify-between px-1">
                  <span className="text-[10px] font-mono uppercase tracking-wider text-muted font-semibold">
                    Project Next Steps (next/*.md)
                  </span>
                  <span className="text-[10px] font-mono text-faint">{projectNextSteps.length} steps</span>
                </div>
                <ul className="space-y-1.5">
                  {projectNextSteps.slice(0, 12).map((item) => {
                    const parsed = parseStepCategory(item.text);
                    const stepKey = `${item.project}-${item.index}`;
                    const isExpanded = !!expandedProjectSteps[stepKey];
                    const isLong = parsed.cleanText.length > PROPOSAL_CHAR_LIMIT;
                    const { truncated } = truncateAtWord(parsed.cleanText, PROPOSAL_CHAR_LIMIT);
                    return (
                      <li
                        key={stepKey}
                        className="group flex items-start gap-2 rounded-2xl bg-paper/55 hover:bg-paper/90 border border-line/80 px-2.5 py-2 transition"
                      >
                        <button
                          type="button"
                          onClick={() => toggleProjectStep(item.project, item.index)}
                          title={`Mark done in next/${item.project}.md`}
                          className="mt-0.5 w-4 h-4 shrink-0 rounded-full border border-faint hover:border-azure flex items-center justify-center cursor-pointer"
                        />
                        <div className="min-w-0 flex-1 space-y-1">
                          {parsed.label && (
                            <div className="flex items-center justify-end">
                              <span
                                className={`inline-flex items-center text-[8.5px] font-mono uppercase px-1.5 py-0.2 rounded-md border tracking-wider shrink-0 leading-tight ${parsed.badgeClass}`}
                              >
                                {parsed.label}
                              </span>
                            </div>
                          )}
                          <p className="text-xs leading-relaxed text-ink w-full break-words">
                            {isExpanded || !isLong ? parsed.cleanText : truncated}
                            {isLong && (
                              <button
                                type="button"
                                onClick={() =>
                                  setExpandedProjectSteps((prev) => ({
                                    ...prev,
                                    [stepKey]: !prev[stepKey],
                                  }))
                                }
                                className="ml-1.5 text-[11px] font-semibold text-azure hover:underline cursor-pointer select-none inline"
                              >
                                {isExpanded ? 'See less' : 'See more'}
                              </button>
                            )}
                          </p>
                          <div className="mt-1 flex items-center gap-1.5 flex-wrap">
                            <button
                              type="button"
                              onClick={() => data.onFocusProject?.(item.project)}
                              className="text-[10px] font-mono px-1.5 py-0.2 rounded-md bg-azure-soft text-azure border border-azure-line hover:underline cursor-pointer"
                            >
                              {item.project}
                            </button>
                            {item.archived && <span className="text-[9px] font-mono text-amber-700 bg-amber-100 px-1 rounded">archived</span>}
                            <span className="text-[9px] font-mono text-faint">next/{item.project}.md</span>
                          </div>
                        </div>
                        <button
                          type="button"
                          onClick={() => handProjectStep(item.project, item.text)}
                          title="Hand this step to an agent"
                          className="p-1 rounded-lg text-muted hover:text-apricot hover:bg-apricot-soft opacity-0 group-hover:opacity-100 transition cursor-pointer shrink-0"
                        >
                          <Bot className="w-3.5 h-3.5" />
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </div>
            )}

            {showDone && done.length > 0 && (
              <ul className="pt-2 border-t border-line/60 space-y-1">
                {done.map((t) => (
                  <Row key={t.id} t={t} now={now} data={data} onRun={run} onHand={handToAgent} />
                ))}
              </ul>
            )}
          </>
        )}
      </div>

      {/* Bottom Footer: Add Priority Form */}
      <div className="p-3 bg-paper/65 border-t border-line shrink-0 space-y-1.5">
        <form onSubmit={add} className="flex items-center gap-1.5 rounded-xl bg-card border border-line px-2.5 py-1.5">
          <input
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder="Add something important…"
            className="flex-1 min-w-0 bg-transparent text-xs text-ink placeholder-faint focus:outline-none"
          />
          <label className="relative flex items-center text-muted hover:text-azure cursor-pointer" title={due ? `Due ${due}` : 'Due date'}>
            <CalendarDays className={`w-3.5 h-3.5 ${due ? 'text-azure' : ''}`} />
            <input type="date" value={due} onChange={(e) => setDue(e.target.value)} className="absolute inset-0 opacity-0 cursor-pointer" />
          </label>
          <label className="relative flex items-center text-muted hover:text-azure cursor-pointer" title={dueTime ? `Remind at ${dueTime}` : 'Reminder time'}>
            <Clock className={`w-3.5 h-3.5 ${dueTime ? 'text-azure' : ''}`} />
            <input type="time" value={dueTime} onChange={(e) => setDueTime(e.target.value)} className="absolute inset-0 opacity-0 cursor-pointer" />
          </label>
          {(due || dueTime) && (
            <span className="text-[10px] font-mono text-azure whitespace-nowrap">
              {due && due.slice(5)}
              {dueTime && ` ${dueTime}`}
            </span>
          )}
          <button
            type="button"
            onClick={() => setPriority(((priority % 3) + 1) as 1 | 2 | 3)}
            title="Priority (click to change)"
            className={`text-[10px] font-semibold px-1.5 py-0.5 rounded-md border ${PRIORITY[priority].chip}`}
          >
            {PRIORITY[priority].label}
          </button>
          <button
            disabled={!title.trim()}
            className="w-6 h-6 rounded-lg bg-sun text-ink flex items-center justify-center disabled:opacity-40"
            title="Add"
          >
            <Plus className="w-3.5 h-3.5" />
          </button>
        </form>

        <div className="flex items-center justify-between px-1">
          {done.length > 0 ? (
            <button onClick={() => setShowDone(!showDone)} className="text-[11px] text-muted hover:text-azure text-left cursor-pointer">
              {showDone ? 'Hide' : 'Show'} {done.length} done
            </button>
          ) : <span />}
          {(archivedNextStepsCount > 0 || archivedApprovalsCount > 0) && (
            <button
              type="button"
              onClick={() => setShowArchived(!showArchived)}
              className="text-[11px] text-muted hover:text-azure text-right cursor-pointer"
              title="Toggle items belonging to archived projects"
            >
              {showArchived ? 'Hide' : 'Show'} archived ({archivedNextStepsCount + archivedApprovalsCount})
            </button>
          )}
          {done.length === 0 && archivedNextStepsCount === 0 && archivedApprovalsCount === 0 && (
            <span className="text-[10px] font-mono text-faint ml-auto">synced with relie.db & next/*.md</span>
          )}
        </div>
      </div>
      {dialog && (
        <GoalDialog
          key={
            dialog.mode +
            ('goalId' in dialog
              ? dialog.goalId
              : 'proposalId' in dialog
                ? dialog.proposalId
                : dialog.sessionId)
          }
          state={dialog}
          busy={dialogBusy}
          error={dialogError}
          onSubmit={submitDialog}
          onCancel={() => !dialogBusy && setDialog(null)}
        />
      )}
    </aside>
  );
}

function Row({
  t,
  now,
  data,
  onRun,
  onHand,
}: {
  t: Task;
  now: string;
  data: Data;
  onRun: (p: Promise<unknown>) => void;
  onHand: (t: Task) => void;
}) {
  const p = PRIORITY[t.priority];
  const label = dueLabel(t.due, now, t.dueTime);
  const isDone = !!t.doneAt;
  const agent = t.sessionId ? data.sessions[t.sessionId] : undefined;

  return (
    <li className={`group flex items-stretch gap-2 rounded-2xl bg-paper/55 hover:bg-paper/90 border border-line/80 px-2.5 py-2 transition ${isDone ? 'opacity-55' : ''}`}>
      <button
        onClick={() => onRun(call('PATCH', `/api/tasks/${t.id}`, { priority: (t.priority % 3) + 1 }))}
        title={`${p.label} priority (click to change)`}
        className={`w-1.5 shrink-0 rounded-full ${p.bar}`}
      />
      <button
        onClick={() => onRun(call('PATCH', `/api/tasks/${t.id}`, { done: !isDone }))}
        title={isDone ? 'Mark as pending' : 'Mark as done'}
        className={`mt-0.5 w-4 h-4 shrink-0 rounded-full border flex items-center justify-center ${
          isDone ? 'bg-emerald-600 border-emerald-600 text-white' : 'border-faint hover:border-azure'
        }`}
      >
        {isDone && <Check className="w-2.5 h-2.5" />}
      </button>

      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5 flex-wrap">
          <p className={`text-xs font-medium leading-snug text-ink flex-1 min-w-0 break-words ${isDone ? 'line-through' : ''}`}>{t.title}</p>
          {t.archived && <span className="text-[9px] font-mono text-amber-700 bg-amber-100 px-1 rounded shrink-0">archived</span>}
          {t.project && <span className="text-[9px] font-mono text-azure bg-azure-soft px-1 rounded shrink-0">{t.project}</span>}
        </div>
        {(label || t.sessionId) && (
          <div className="mt-1 flex items-center gap-1.5 flex-wrap">
            {label && <span className={`text-[10px] font-medium px-1.5 rounded-md border ${DUE_TONE[label.tone]}`}>{label.text}</span>}
            {t.sessionId && (
              <button onClick={() => data.openSession(t.sessionId!)} className="flex items-center gap-1 text-[10px] text-muted hover:text-azure" title="Open the agent">
                <span
                  className={`w-1.5 h-1.5 rounded-full ${
                    !agent ? 'bg-faint' : agent.status === 'running' ? 'bg-sun animate-pulse' : agent.status === 'error' ? 'bg-red-600' : 'bg-emerald-600'
                  }`}
                />
                {!agent ? 'agent closed' : agent.status === 'running' ? 'agent working' : agent.status === 'error' ? 'agent failed' : 'agent done'}
              </button>
            )}
          </div>
        )}
      </div>

      <div className="flex items-start gap-0.5 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition">
        {!isDone && (!t.sessionId || !agent) && (
          <button onClick={() => onHand(t)} title="Hand it to an agent" className="p-1 rounded-md text-muted hover:text-apricot hover:bg-apricot-soft">
            <Bot className="w-3.5 h-3.5" />
          </button>
        )}
        <button onClick={() => onRun(call('DELETE', `/api/tasks/${t.id}`))} title="Delete" className="p-1 rounded-md text-muted hover:text-red-700 hover:bg-red-100">
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
    </li>
  );
}
