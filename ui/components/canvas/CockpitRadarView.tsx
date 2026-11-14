'use client';

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowUpRight,
  Command,
  Maximize2,
  Minimize2,
  Play,
  Plus,
  RotateCcw,
  Send,
  Sparkles,
  X,
} from 'lucide-react';
import type { Session } from './nodes/DeskNode';
import type { Approval } from '../drawer/AgentQuestion';
import { updateProjectContext, type ProjectContext } from '../drawer/ProjectTag';
import { postJson } from '../drawer/shared';
import { addToOmnibar } from '../bars/Omnibar';
import { sortTasks, today, parseStepCategory, type Task } from '@/lib/priorities';
import { plain } from '@/lib/markdown';
import type { Engine, SessionActions } from './CanvasDashboard';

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

type Goal = {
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
  kind?: 'goal' | 'group';
  reopenCount?: number;
  tasks?: number;
  parked?: number;
  gates?: number;
};

type GoalEvent = {
  id: number;
  at: string;
  kind: string;
  session: string | null;
  data: string;
};

export type OrbitRing = 'now' | 'run' | 'idle';
export type TargetKind = 'drift' | 'ask' | 'gate' | 'steps' | 'deadline' | 'running' | 'goal' | 'idle';

export type PrescriptionChip = {
  label: string;
  source: string;
  action: () => Promise<void> | void;
};

export type RadarTarget = {
  id: string;
  title: string;
  project: string;
  ring: OrbitRing;
  kind: TargetKind;
  signal: string;
  diagnosis: string;
  goalTitle?: string;
  goalStatus?: string;
  doneWhen?: string;
  nonGoals?: string;
  depthInfo?: string;
  chips: PrescriptionChip[];
  proposalsList?: Proposal[];
  evidence: string[];
  diffStat?: string;
  meter: ('f' | 'r' | 'x' | '.')[];
  sessionId?: string;
  proposalId?: number;
  taskId?: number;
  goalId?: number;
  stepIndex?: number;
};

type Props = {
  version: number;
  sessions: Record<string, Session>;
  logs: Record<string, string[]>;
  approvals: Approval[];
  projectContexts: Record<string, ProjectContext>;
  allProjectsList: string[];
  byProject: Record<string, Session[]>;
  archivedProjects: string[];
  engine: Engine;
  actions: SessionActions;
  onOpenSession: (id: string) => void;
  onFocusProject: (name: string) => void;
  onRefreshProjects: () => void;
  hyperfocus: boolean;
  onToggleHyperfocus: () => void;
  onSwitchToOffice: () => void;
  onOpenOmnibarModal?: (prefill?: string) => void;
};

const RING_RADIUS: Record<OrbitRing, number> = {
  now: 170,
  run: 274,
  idle: 372,
};

const KIND_PRIORITY: Record<TargetKind, number> = {
  drift: 0,
  ask: 1,
  gate: 2,
  steps: 3,
  deadline: 4,
  running: 5,
  goal: 6,
  idle: 7,
};

const KIND_COLOR: Record<
  TargetKind,
  { hex: string; glow: string; badge: string; text: string; border: string }
> = {
  drift: {
    hex: '#FD6E6E',
    glow: 'rgba(253, 110, 110, 0.58)',
    badge: 'bg-[#FD6E6E]/20 text-[#FE8585] border-[#FD6E6E]/50',
    text: 'text-[#FE8585]',
    border: 'border-[#FD6E6E]/50',
  },
  ask: {
    hex: '#FBBF24',
    glow: 'rgba(251, 191, 36, 0.58)',
    badge: 'bg-amber-500/20 text-amber-300 border-amber-400/50',
    text: 'text-amber-300',
    border: 'border-amber-400/50',
  },
  gate: {
    hex: '#F472B6',
    glow: 'rgba(244, 114, 182, 0.58)',
    badge: 'bg-pink-500/20 text-pink-300 border-pink-400/50',
    text: 'text-pink-300',
    border: 'border-pink-400/50',
  },
  steps: {
    hex: '#34D399',
    glow: 'rgba(52, 211, 153, 0.55)',
    badge: 'bg-emerald-500/20 text-emerald-300 border-emerald-400/50',
    text: 'text-emerald-300',
    border: 'border-emerald-400/50',
  },
  deadline: {
    hex: '#FB923C',
    glow: 'rgba(251, 146, 60, 0.52)',
    badge: 'bg-orange-500/20 text-orange-300 border-orange-400/50',
    text: 'text-orange-300',
    border: 'border-orange-400/50',
  },
  running: {
    hex: '#38BDF8',
    glow: 'rgba(56, 189, 248, 0.52)',
    badge: 'bg-sky-500/20 text-sky-300 border-sky-400/50',
    text: 'text-sky-300',
    border: 'border-sky-400/50',
  },
  goal: {
    hex: '#8ABFD3',
    glow: 'rgba(138, 191, 211, 0.38)',
    badge: 'bg-[#0A3D5C]/60 text-[#B6DFED] border-[#8ABFD3]/40',
    text: 'text-[#B6DFED]',
    border: 'border-[#8ABFD3]/40',
  },
  idle: {
    hex: '#4E7790',
    glow: 'rgba(78, 119, 144, 0.28)',
    badge: 'bg-[#002941]/60 text-[#8ABFD3] border-[#0A3D5C]',
    text: 'text-[#8ABFD3]',
    border: 'border-[#0A3D5C]',
  },
};

function polarToCartesian(angleDeg: number, radius: number): [number, number] {
  const rad = (angleDeg * Math.PI) / 180;
  return [Math.cos(rad) * radius, Math.sin(rad) * radius];
}

function describeArc(radius: number, startAngle: number, endAngle: number): string {
  const [x0, y0] = polarToCartesian(startAngle, radius);
  const [x1, y1] = polarToCartesian(endAngle, radius);
  const largeArc = endAngle - startAngle <= 180 ? 0 : 1;
  return `M ${x0.toFixed(1)} ${y0.toFixed(1)} A ${radius} ${radius} 0 ${largeArc} 1 ${x1.toFixed(1)} ${y1.toFixed(1)}`;
}

export default function CockpitRadarView({
  version,
  sessions,
  logs,
  approvals,
  projectContexts,
  allProjectsList,
  archivedProjects,
  engine,
  actions,
  onOpenSession,
  onFocusProject,
  onRefreshProjects,
  hyperfocus,
  onToggleHyperfocus,
  onOpenOmnibarModal,
}: Props) {
  const [goals, setGoals] = useState<Goal[]>([]);
  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [goalEvents, setGoalEvents] = useState<GoalEvent[]>([]);
  const [pinnedId, setPinnedId] = useState<string | null>(null);
  const [cardDismissed, setCardDismissed] = useState(false);
  const [snoozedIds, setSnoozedIds] = useState<Set<string>>(new Set());
  const [handledIds, setHandledIds] = useState<Set<string>>(new Set());
  const [orbitFilter, setOrbitFilter] = useState<'all' | 'now' | 'run' | 'idle'>('all');
  const [sectorFilter, setSectorFilter] = useState<string | null>(null);
  const [showEvidence, setShowEvidence] = useState(false);
  const [hotChipIndex, setHotChipIndex] = useState<number>(-1);
  const [steerInput, setSteerInput] = useState('');
  const [simulatedDrift, setSimulatedDrift] = useState(false);
  const [statusToast, setStatusToast] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState(false);

  const steerInputRef = useRef<HTMLInputElement | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const showToast = useCallback((msg: string) => {
    setStatusToast(msg);
    if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    toastTimerRef.current = setTimeout(() => setStatusToast(null), 2600);
  }, []);

  // Fetch live goals, proposals, and tasks whenever version changes
  const fetchRadarData = useCallback(() => {
    fetch('/api/goals')
      .then((r) => r.json())
      .then((d) => setGoals(d.goals ?? []))
      .catch(() => {});
    fetch('/api/proposals')
      .then((r) => r.json())
      .then((d) => setProposals(d.proposals ?? []))
      .catch(() => {});
    fetch('/api/tasks')
      .then((r) => r.json())
      .then((d) => setTasks(d.tasks ?? []))
      .catch(() => {});
  }, []);

  useEffect(() => {
    fetchRadarData();
  }, [version, fetchRadarData]);

  const archivedSet = useMemo(
    () => new Set((archivedProjects ?? []).map((p) => p.toLowerCase())),
    [archivedProjects]
  );

  // Build canonical list of active projects for radar sectors
  const activeSectors = useMemo(() => {
    const set = new Set<string>();
    for (const p of allProjectsList) {
      if (!archivedSet.has(p.toLowerCase()) && p !== 'General') {
        set.add(p);
      }
    }
    for (const g of goals) {
      if (g.project && !archivedSet.has(g.project.toLowerCase())) set.add(g.project);
    }
    for (const p of proposals) {
      if (p.project && !archivedSet.has(p.project.toLowerCase())) set.add(p.project);
    }
    const arr = Array.from(set);
    if (arr.length === 0) return ['relie', 'Big Data', 'Servicios en la Nube', 'Social Media'];
    return arr.slice(0, 8);
  }, [allProjectsList, archivedSet, goals, proposals]);

  const matchSector = useCallback(
    (rawProject?: string | null, fallbackTitle?: string): string => {
      if (rawProject) {
        const found = activeSectors.find((s) => s.toLowerCase() === rawProject.toLowerCase());
        if (found) return found;
      }
      if (fallbackTitle) {
        const lower = fallbackTitle.toLowerCase();
        for (const s of activeSectors) {
          if (lower.includes(s.toLowerCase())) return s;
        }
      }
      return activeSectors[0] ?? 'relie';
    },
    [activeSectors]
  );

  // Mark target handled and advance to next
  const markHandled = useCallback(
    (id: string, message: string) => {
      setHandledIds((prev) => new Set(prev).add(id));
      setPinnedId(null);
      setShowEvidence(false);
      setHotChipIndex(-1);
      setSteerInput('');
      showToast(message);
      fetchRadarData();
      onRefreshProjects();
    },
    [showToast, fetchRadarData, onRefreshProjects]
  );

  // Construct unified RadarTargets from live Relie state
  const allTargets = useMemo<RadarTarget[]>(() => {
    const out: RadarTarget[] = [];
    const nowDate = today();

    // 0. Optional Simulated Drift Target (for testing/demoing drift behavior on demand)
    if (simulatedDrift && !handledIds.has('sim-drift-1') && !snoozedIds.has('sim-drift-1')) {
      const targetProj = activeSectors[0] ?? 'relie';
      out.push({
        id: 'sim-drift-1',
        title: 'Goal lifecycle migration loop',
        project: targetProj,
        ring: 'now',
        kind: 'drift',
        signal: 'DRIFT · PAUSED BY WATCHER',
        diagnosis:
          'Edited server/src/infra/db/goals.rs 4× in a row; cargo test still fails on foreign-key constraint.',
        goalTitle: 'Step 1 of goal-lifecycle.md: schema + cleanup migration',
        doneWhen: 'goals.kind/autopilot/reopen_count + goal_events live and all server tests pass',
        diffStat: '+84 −39 · 3 files',
        meter: ['f', 'f', 'r', 'r', 'x'],
        evidence: [
          'Done when: goals.kind/autopilot/reopen_count + goal_events live and all server tests pass',
          'Action 1: Edited server/src/infra/db/goals.rs (added goal_events table)',
          'Action 2: cargo test -q → FAILED: SqliteFailure(FOREIGN KEY constraint failed)',
          'Action 3: Edited server/src/infra/db/tasks.rs (retry #4)',
        ],
        chips: [
          {
            label: 'Stop editing goals.rs; inspect the failing foreign-key row first',
            source: 'watcher',
            action: () => {
              setSimulatedDrift(false);
              markHandled('sim-drift-1', `Steered ${targetProj} → paused loop & requested FK inspection`);
            },
          },
          {
            label: 'Seed Loose group before moving open UNAD tasks into goal_id',
            source: 'watcher',
            action: () => {
              setSimulatedDrift(false);
              markHandled('sim-drift-1', `Steered ${targetProj} → seed Loose group before task migration`);
            },
          },
          {
            label: 'Revert last attempt and propose a migration plan before coding',
            source: 'watcher fallback',
            action: () => {
              setSimulatedDrift(false);
              markHandled('sim-drift-1', `Steered ${targetProj} → reverted loop & requested plan`);
            },
          },
        ],
      });
    }

    // 1. Active Approvals (AskUserQuestion or Tool Permissions) -> Inner Ring ('now')
    for (const a of approvals) {
      const targetId = `approval-${a.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const sess = sessions[a.session];
      const proj = matchSector(sess?.project, sess?.title);
      if (a.tool === 'AskUserQuestion') {
        const questions = (Array.isArray(a.input.questions) ? a.input.questions : []) as {
          question: string;
          options?: { label: string; description?: string }[];
        }[];
        const firstQ = questions[0];
        const opts = firstQ?.options ?? [];
        out.push({
          id: targetId,
          title: sess?.title || 'Agent Question',
          project: proj,
          ring: 'now',
          kind: 'ask',
          signal: 'AGENT ASKS · WAITING',
          diagnosis: firstQ?.question || 'An agent needs your decision to continue.',
          goalTitle: sess?.title || `Session ${a.session}`,
          doneWhen: 'Answer question so agent can finish turn',
          meter: ['f', 'f', 'f', '.', '.'],
          sessionId: a.session,
          evidence: [
            `Session: ${sess?.title ?? a.session}`,
            ...(logs[a.session]?.slice(-3) ?? ['Waiting for user response']),
          ],
          chips: opts.slice(0, 4).map((o) => ({
            label: o.label,
            source: 'agent option',
            action: async () => {
              setBusyAction(true);
              try {
                await postJson(`/api/approvals/${a.id}`, {
                  allow: true,
                  answers: firstQ ? { [firstQ.question]: o.label } : {},
                });
                markHandled(targetId, `Answered "${o.label}" → agent resumed`);
              } finally {
                setBusyAction(false);
              }
            },
          })),
        });
      } else {
        const cmdOrPath = String(
          a.input.command ?? a.input.file_path ?? a.input.path ?? JSON.stringify(a.input).slice(0, 120)
        );
        out.push({
          id: targetId,
          title: sess?.title || `Approve ${a.tool}`,
          project: proj,
          ring: 'now',
          kind: 'ask',
          signal: `PERMISSION · ${a.tool.toUpperCase()}`,
          diagnosis: `Wants to run: ${cmdOrPath.slice(0, 110)}`,
          goalTitle: sess?.title || a.session,
          doneWhen: 'Approve or deny tool execution',
          meter: ['f', 'f', 'r', '.', '.'],
          sessionId: a.session,
          evidence: [`Tool: ${a.tool}`, `Input: ${cmdOrPath}`],
          chips: [
            {
              label: `Allow ${a.tool} and continue`,
              source: 'permission',
              action: async () => {
                setBusyAction(true);
                try {
                  await postJson(`/api/approvals/${a.id}`, { allow: true });
                  markHandled(targetId, `Approved ${a.tool}`);
                } finally {
                  setBusyAction(false);
                }
              },
            },
            {
              label: `Deny ${a.tool} and tell agent to find a safer path`,
              source: 'permission',
              action: async () => {
                setBusyAction(true);
                try {
                  await postJson(`/api/approvals/${a.id}`, {
                    allow: false,
                    message: 'Denied from Cockpit. Use an approved tool or ask first.',
                  });
                  markHandled(targetId, `Denied ${a.tool}`);
                } finally {
                  setBusyAction(false);
                }
              },
            },
            {
              label: 'Open session transcript to inspect context',
              source: 'inspect',
              action: () => onOpenSession(a.session),
            },
          ],
        });
      }
    }

    // 2. Sessions with errors -> Inner Ring ('now' / 'drift')
    for (const s of Object.values(sessions)) {
      if (s.status !== 'error') continue;
      const targetId = `err-${s.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(s.project, s.title);
      const recentLogs = logs[s.id]?.slice(-3) ?? [];
      out.push({
        id: targetId,
        title: s.title || 'Failed Session',
        project: proj,
        ring: 'now',
        kind: 'drift',
        signal: 'DRIFT · SESSION ERROR',
        diagnosis: plain(s.last || recentLogs.at(-1) || 'Turn halted with an error.'),
        goalTitle: s.title,
        doneWhen: 'Resolve error and complete turn cleanly',
        meter: ['f', 'f', 'r', 'x', 'x'],
        sessionId: s.id,
        evidence: recentLogs.length > 0 ? recentLogs : [s.last || 'Session reported error status'],
        chips: [
          {
            label: 'Inspect the last error log and propose a fix before editing files',
            source: 'recovery',
            action: async () => {
              setBusyAction(true);
              try {
                await actions.send(
                  s.id,
                  'Inspect the error from the previous turn and state your recovery plan concisely before changing code.'
                );
                markHandled(targetId, `Sent recovery prompt to ${s.title}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: 'Retry turn cleanly from current git status',
            source: 'recovery',
            action: async () => {
              setBusyAction(true);
              try {
                await actions.send(s.id, 'Check git status and continue where the task left off.');
                markHandled(targetId, `Resumed ${s.title}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: 'Open full session desk',
            source: 'inspect',
            action: () => onOpenSession(s.id),
          },
        ],
      });
    }

    // 3. Open Proposals (<next-steps> and Gates grouped by goal/session) -> Inner Ring ('now')
    const proposalsByGroup = new Map<string, Proposal[]>();
    for (const p of proposals) {
      if (p.project && archivedSet.has(p.project.toLowerCase())) continue;
      const key = p.goal ? `goal-${p.goal}` : p.group ? `group-${p.group}` : `sess-${p.session || p.id}`;
      const list = proposalsByGroup.get(key) ?? [];
      list.push(p);
      proposalsByGroup.set(key, list);
    }

    for (const [groupKey, groupProps] of proposalsByGroup.entries()) {
      const targetId = `prop-${groupKey}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const first = groupProps[0];
      const hasGate = groupProps.some((p) => p.kind === 'gate');
      const hasDone = groupProps.some((p) => p.kind === 'done');
      const proj = matchSector(first.project, first.title || first.text);
      const linkedGoal = first.goal ? goals.find((g) => g.id === first.goal) : undefined;
      out.push({
        id: targetId,
        title:
          linkedGoal?.title ||
          first.goalTitle ||
          first.groupTitle ||
          first.title ||
          plain(first.text).slice(0, 48),
        project: proj,
        ring: 'now',
        kind: hasGate ? 'gate' : 'steps',
        signal: hasGate
          ? `GATE · APPROVAL REQUIRED`
          : hasDone
            ? 'GOAL MET · READY TO CLOSE'
            : `PROPOSES ${groupProps.length} NEXT STEP${groupProps.length > 1 ? 'S' : ''}`,
        diagnosis: plain(first.text),
        goalTitle: linkedGoal?.title || first.goalTitle || `Next up in ${proj}`,
        goalStatus: linkedGoal?.status,
        doneWhen: linkedGoal?.doneWhen || 'Select a proposed step to launch an autonomous agent',
        nonGoals: linkedGoal?.nonGoals,
        depthInfo: linkedGoal ? `Depth ${linkedGoal.depth}/${linkedGoal.maxDepth}` : undefined,
        meter: ['f', 'f', 'f', 'f', '.'],
        sessionId: first.session,
        proposalId: first.id,
        goalId: first.goal ?? undefined,
        proposalsList: groupProps,
        evidence: groupProps.map((p, i) => `${p.kind === 'gate' ? '[GATE]' : `Step ${i + 1}`}: ${plain(p.text)}`),
        chips: groupProps.slice(0, 3).map((p) => ({
          label: plain(p.text),
          source: p.kind === 'gate' ? 'gate' : p.kind === 'done' ? 'goal done' : 'next-steps',
          action: async () => {
            setBusyAction(true);
            try {
              const res = await fetch(`/api/proposals/${p.id}/approve`, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ engine: p.engine === 'agy' ? 'agy' : engine }),
              });
              if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
              markHandled(targetId, `Approved & launched: ${plain(p.text).slice(0, 46)}…`);
            } finally {
              setBusyAction(false);
            }
          },
        })),
      });
    }

    // 4. Urgent / Pending Priorities (e.g. UNAD deadlines!) -> Inner Ring if urgent, else Outer Ring
    const sortedPendingTasks = sortTasks(
      tasks.filter((t) => !t.doneAt),
      nowDate
    );
    for (const t of sortedPendingTasks.slice(0, 8)) {
      const targetId = `task-${t.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const isUrgent = (t.due && t.due <= nowDate) || t.priority === 1;
      const proj = matchSector(t.project, t.title);
      out.push({
        id: targetId,
        title: t.title,
        project: proj,
        ring: isUrgent ? 'now' : 'idle',
        kind: isUrgent ? 'deadline' : 'idle',
        signal:
          t.due && t.due < nowDate
            ? `OVERDUE · ${t.due}`
            : t.due === nowDate
              ? `DUE TODAY${t.dueTime ? ` · ${t.dueTime}` : ''}`
              : `PRIORITY P${t.priority}${t.due ? ` · ${t.due}` : ''}`,
        diagnosis: `${t.title}${t.due ? ` — due ${t.due}${t.dueTime ? ` at ${t.dueTime}` : ''}` : ''}`,
        goalTitle: `Priority task in ${proj}`,
        doneWhen: 'Task completed and marked done in Priorities',
        meter: isUrgent ? ['f', 'f', 'r', '.', '.'] : ['f', '.', '.', '.', '.'],
        taskId: t.id,
        evidence: [
          `Title: ${t.title}`,
          `Due: ${t.due ?? 'none'}${t.dueTime ? ` ${t.dueTime}` : ''}`,
          `Priority: P${t.priority}`,
        ],
        chips: [
          {
            label: `Hire agent to work on "${t.title.slice(0, 52)}"`,
            source: 'autopilot',
            action: async () => {
              setBusyAction(true);
              try {
                await actions.create(`p:${proj} Work on priority task: ${t.title}`);
                markHandled(targetId, `Hired agent for ${t.title}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: 'Mark deadline done in Priorities',
            source: 'priorities',
            action: async () => {
              setBusyAction(true);
              try {
                await fetch(`/api/tasks/${t.id}`, {
                  method: 'PATCH',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ done: true }),
                });
                markHandled(targetId, `Completed task: ${t.title}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: `Open ${proj} project desk`,
            source: 'desk',
            action: () => onFocusProject(proj),
          },
        ],
      });
    }

    // 5. Running Agent Sessions -> Middle Ring ('run' / 'running')
    for (const s of Object.values(sessions)) {
      if (s.status !== 'running') continue;
      const targetId = `run-${s.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(s.project, s.title);
      const recentLogs = logs[s.id]?.slice(-4) ?? [];
      out.push({
        id: targetId,
        title: s.title || 'Active Agent',
        project: proj,
        ring: 'run',
        kind: 'running',
        signal: `ACTIVE ORBIT · ${s.engine.toUpperCase()} WORKING`,
        diagnosis: plain(recentLogs.at(-1) || s.last || 'Agent is actively executing tools in this turn.'),
        goalTitle: `Project ${proj}`,
        doneWhen: 'Current autonomous turn finishes',
        meter: ['f', 'f', 'f', 'f', '.'],
        sessionId: s.id,
        evidence: recentLogs.length > 0 ? recentLogs : ['Agent turn in progress…'],
        chips: [
          {
            label: 'Open live session stream in desk',
            source: 'live stream',
            action: () => onOpenSession(s.id),
          },
          {
            label: 'Queue a follow-up instruction for when this turn ends',
            source: 'queue',
            action: () => {
              setSteerInput(`After finishing this turn, verify tests pass and update handoff for ${proj}`);
              steerInputRef.current?.focus();
            },
          },
          {
            label: 'Stop current turn immediately',
            source: 'control',
            action: async () => {
              setBusyAction(true);
              try {
                await actions.stop(s.id);
                showToast(`Stopped ${s.title}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
        ],
      });
    }

    // 6. Active Goals (from /api/goals — open, working, waiting, blocked, reopened)
    for (const g of goals) {
      if (g.kind === 'group') continue;
      if (g.status === 'done' || g.status === 'dropped') continue;
      // Avoid duplicating if already represented by a proposal group for this goal on the inner ring
      if (proposals.some((p) => p.goal === g.id)) continue;
      const targetId = `goal-${g.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(g.project, g.title);
      const isBlockedOrWaiting = g.status === 'blocked' || g.status === 'waiting' || (g.gates ?? 0) > 0;
      const isWorking = g.status === 'working' || g.liveSessions > 0;
      const ring: OrbitRing = isBlockedOrWaiting ? 'now' : isWorking ? 'run' : 'idle';
      out.push({
        id: targetId,
        title: g.title,
        project: proj,
        ring,
        kind: isBlockedOrWaiting ? 'ask' : isWorking ? 'running' : 'goal',
        signal: `${g.status.toUpperCase()} GOAL · DEPTH ${g.depth}/${g.maxDepth}`,
        diagnosis: g.doneWhen || 'Active goal tracked in Relie.',
        goalTitle: g.title,
        goalStatus: g.status,
        doneWhen: g.doneWhen || 'Goal criteria satisfied',
        nonGoals: g.nonGoals || undefined,
        depthInfo: `Depth ${g.depth}/${g.maxDepth}${g.reopenCount ? ` · Reopened ${g.reopenCount}×` : ''}`,
        meter: isWorking ? ['f', 'f', 'f', '.', '.'] : ['f', 'f', '.', '.', '.'],
        goalId: g.id,
        evidence: [
          `Goal #${g.id} (${g.status}): ${g.title}`,
          `Done when: ${g.doneWhen || 'not specified'}`,
          ...(g.nonGoals ? [`Out of scope: ${g.nonGoals}`] : []),
        ],
        chips: [
          {
            label: `Start next agent chat toward "${g.title.slice(0, 48)}"`,
            source: 'goal',
            action: async () => {
              setBusyAction(true);
              try {
                const res = await fetch(`/api/goals/${g.id}/start`, {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ prompt: '' }),
                });
                if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
                const data = await res.json();
                markHandled(targetId, `Started agent on Goal #${g.id}`);
                const sessId = data?.session?.id ?? data?.id;
                if (sessId) onOpenSession(sessId);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: 'Mark goal done',
            source: 'goal',
            action: async () => {
              setBusyAction(true);
              try {
                await fetch(`/api/goals/${g.id}`, {
                  method: 'PATCH',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ status: 'done' }),
                });
                markHandled(targetId, `Marked Goal #${g.id} done!`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: `Open ${proj} desk`,
            source: 'desk',
            action: () => onFocusProject(proj),
          },
        ],
      });
    }

    // 7. Project Living Context Next Steps (next/<Project>.md) -> Outer Ring ('idle' / 'goal')
    for (const proj of activeSectors) {
      const ctxKey = Object.keys(projectContexts).find((k) => k.toLowerCase() === proj.toLowerCase());
      const ctx = ctxKey ? projectContexts[ctxKey] : undefined;
      const openSteps = (ctx?.next ?? []).filter((st) => !st.done);
      for (const step of openSteps.slice(0, 2)) {
        const targetId = `ctx-${proj}-${step.index}`;
        if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
        out.push({
          id: targetId,
          title: step.text.slice(0, 56),
          project: proj,
          ring: 'idle',
          kind: 'goal',
          signal: `NEXT STEP · ${proj.toUpperCase()}`,
          diagnosis: step.text,
          goalTitle: `Living Context (next/${proj}.md)`,
          doneWhen: ctx?.lastDone ? `Last done: ${ctx.lastDone.split('\n')[0]}` : `Step checked off in next/${proj}.md`,
          meter: ['f', 'f', '.', '.', '.'],
          stepIndex: step.index,
          evidence: [
            `File: next/${proj}.md`,
            `Step: ${step.text}`,
            ...(ctx?.lastDone ? [`Last done: ${ctx.lastDone}`] : []),
          ],
          chips: [
            {
              label: `Hire agent to execute: "${step.text.slice(0, 54)}"`,
              source: `next/${proj}.md`,
              action: async () => {
                setBusyAction(true);
                try {
                  await actions.create(`p:${proj} ${step.text}`);
                  markHandled(targetId, `Hired agent for ${proj}`);
                } finally {
                  setBusyAction(false);
                }
              },
            },
            {
              label: `Check off step as completed in next/${proj}.md`,
              source: 'handoff',
              action: async () => {
                setBusyAction(true);
                try {
                  await updateProjectContext(proj, { toggleIndex: step.index });
                  markHandled(targetId, `Checked off step in next/${proj}.md`);
                } finally {
                  setBusyAction(false);
                }
              },
            },
            {
              label: `Open ${proj} desk`,
              source: 'desk',
              action: () => onFocusProject(proj),
            },
          ],
        });
      }
    }

    return out;
  }, [
    simulatedDrift,
    handledIds,
    snoozedIds,
    activeSectors,
    approvals,
    sessions,
    matchSector,
    logs,
    proposals,
    archivedSet,
    goals,
    tasks,
    projectContexts,
    markHandled,
    onOpenSession,
    actions,
    engine,
    onFocusProject,
    showToast,
  ]);

  // Filter targets by sector & orbit filter
  const visibleTargets = useMemo(() => {
    return allTargets.filter((t) => {
      if (sectorFilter && t.project.toLowerCase() !== sectorFilter.toLowerCase()) return false;
      if (orbitFilter !== 'all' && t.ring !== orbitFilter) return false;
      return true;
    });
  }, [allTargets, sectorFilter, orbitFilter]);

  // Queue of "Needs You" targets sorted by severity
  const needsYouQueue = useMemo(() => {
    return visibleTargets
      .filter((t) => t.ring === 'now')
      .sort((a, b) => KIND_PRIORITY[a.kind] - KIND_PRIORITY[b.kind]);
  }, [visibleTargets]);

  const runningTargets = useMemo(
    () => visibleTargets.filter((t) => t.ring === 'run'),
    [visibleTargets]
  );

  // Currently locked target: either pinned by user click/J/K, or (if not dismissed) top of Needs You queue
  const currentTarget = useMemo<RadarTarget | null>(() => {
    if (pinnedId) {
      const found = visibleTargets.find((t) => t.id === pinnedId);
      if (found) return found;
    }
    if (cardDismissed) return null;
    return needsYouQueue[0] ?? runningTargets[0] ?? visibleTargets[0] ?? null;
  }, [pinnedId, cardDismissed, visibleTargets, needsYouQueue, runningTargets]);

  // Load goal events when currentTarget has a goalId
  useEffect(() => {
    const gid = currentTarget?.goalId;
    if (!gid) {
      setGoalEvents([]);
      return;
    }
    fetch(`/api/goals/${gid}/events`)
      .then((r) => r.json())
      .then((d) => setGoalEvents(Array.isArray(d.events) ? d.events.slice(-6) : []))
      .catch(() => setGoalEvents([]));
  }, [currentTarget?.goalId, version]);

  // Compute spatial coordinates for each target inside its fixed project sector
  const positionedTargets = useMemo(() => {
    const sectorSpan = 360 / Math.max(1, activeSectors.length);
    return visibleTargets.map((t) => {
      const secIdx = Math.max(
        0,
        activeSectors.findIndex((s) => s.toLowerCase() === t.project.toLowerCase())
      );
      const matesInRingAndSector = visibleTargets.filter(
        (x) => x.project.toLowerCase() === t.project.toLowerCase() && x.ring === t.ring
      );
      const slotIdx = matesInRingAndSector.indexOf(t);
      const count = Math.max(1, matesInRingAndSector.length);
      const pad = sectorSpan * 0.14;
      const usableSpan = Math.max(12, sectorSpan - pad * 2);
      const angle =
        -90 + secIdx * sectorSpan + pad + usableSpan * ((slotIdx + 0.5) / count);
      const radius = RING_RADIUS[t.ring];
      const [x, y] = polarToCartesian(angle, radius);
      const queueRank = needsYouQueue.indexOf(t);
      return {
        target: t,
        angle,
        radius,
        x,
        y,
        queueRank: queueRank >= 0 ? queueRank + 1 : null,
      };
    });
  }, [visibleTargets, activeSectors, needsYouQueue]);

  const lockedPosition = useMemo(
    () => positionedTargets.find((p) => p.target.id === currentTarget?.id) ?? null,
    [positionedTargets, currentTarget]
  );

  // Send direct steer text to current target
  const submitDirectSteer = useCallback(
    async (text: string) => {
      const trimmed = text.trim();
      if (!trimmed || !currentTarget) return;
      setBusyAction(true);
      try {
        if (currentTarget.sessionId && sessions[currentTarget.sessionId]) {
          await actions.send(currentTarget.sessionId, trimmed, { queue: true });
          markHandled(
            currentTarget.id,
            `Steered ${currentTarget.title} → delivered to session`
          );
        } else if (currentTarget.goalId) {
          const res = await fetch(`/api/goals/${currentTarget.goalId}/start`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ prompt: trimmed }),
          });
          if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
          markHandled(currentTarget.id, `Started agent on Goal #${currentTarget.goalId}`);
        } else {
          await actions.create(`p:${currentTarget.project} ${trimmed}`);
          markHandled(
            currentTarget.id,
            `Launched agent in ${currentTarget.project}`
          );
        }
      } finally {
        setBusyAction(false);
      }
    },
    [currentTarget, sessions, actions, markHandled]
  );

  // Keyboard navigation inside Cockpit (1-3 chips, Tab edit chip, J/K cycle targets, E evidence, S snooze, O open, F hyperfocus)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const inInput =
        el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable);

      if (inInput) {
        if (e.key === 'Escape') {
          (el as HTMLInputElement).blur();
        }
        return;
      }

      if ((e.key === 'f' || e.key === 'F') && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        onToggleHyperfocus();
        return;
      }

      if (e.key === 'j' || e.key === 'J' || e.key === 'ArrowDown') {
        e.preventDefault();
        if (visibleTargets.length === 0) return;
        setCardDismissed(false);
        const curIdx = currentTarget
          ? visibleTargets.findIndex((t) => t.id === currentTarget.id)
          : -1;
        const next = visibleTargets[(curIdx + 1) % visibleTargets.length];
        if (next) setPinnedId(next.id);
        return;
      }

      if (e.key === 'k' || e.key === 'K' || e.key === 'ArrowUp') {
        if (e.ctrlKey || e.metaKey) return; // let Ctrl+K / Cmd+K open the Omnibar Modal
        e.preventDefault();
        if (visibleTargets.length === 0) return;
        setCardDismissed(false);
        const curIdx = currentTarget
          ? visibleTargets.findIndex((t) => t.id === currentTarget.id)
          : 0;
        const prev =
          visibleTargets[(curIdx - 1 + visibleTargets.length) % visibleTargets.length];
        if (prev) setPinnedId(prev.id);
        return;
      }

      if (!currentTarget) return;

      if (/^[1-3]$/.test(e.key)) {
        const idx = Number(e.key) - 1;
        const chip = currentTarget.chips[idx];
        if (chip) {
          e.preventDefault();
          chip.action();
        }
        return;
      }

      if (e.key === 'Tab' && currentTarget.chips.length > 0) {
        e.preventDefault();
        const nextIdx = (hotChipIndex + 1) % currentTarget.chips.length;
        setHotChipIndex(nextIdx);
        setSteerInput(currentTarget.chips[nextIdx].label);
        steerInputRef.current?.focus();
        return;
      }

      if (e.key === 'e' || e.key === 'E') {
        e.preventDefault();
        setShowEvidence((v) => !v);
        return;
      }

      if (e.key === 's' || e.key === 'S') {
        e.preventDefault();
        setSnoozedIds((prev) => new Set(prev).add(currentTarget.id));
        setPinnedId(null);
        showToast(`Snoozed "${currentTarget.title}" until next state change`);
        return;
      }

      if (e.key === 'o' || e.key === 'O') {
        e.preventDefault();
        if (currentTarget.sessionId) onOpenSession(currentTarget.sessionId);
        else onFocusProject(currentTarget.project);
        return;
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    currentTarget,
    hotChipIndex,
    onToggleHyperfocus,
    showToast,
    onOpenSession,
    onFocusProject,
    visibleTargets,
  ]);

  // System Focus / Readiness percentage
  const focusIntegrity = useMemo(() => {
    const urgent = needsYouQueue.length;
    if (urgent === 0) return 100;
    return Math.max(38, Math.round(100 - urgent * 11.5));
  }, [needsYouQueue.length]);

  const sectorSpan = 360 / Math.max(1, activeSectors.length);

  return (
    <div className="cockpit-universe-bg text-white w-full h-full flex-1 min-h-0 relative overflow-hidden flex flex-col select-none">
      {/* ================================================================= */}
      {/* FLOATING TOP TELEMETRY & ORBIT FILTER PILLS (Translucent Glass)   */}
      {/* ================================================================= */}
      <div className="absolute top-3 left-4 right-4 z-20 flex items-center justify-between gap-3 flex-wrap pointer-events-none">
        {/* Left: Live Orbit Status + Active Sector Filter Pills */}
        <div className="flex items-center gap-2 flex-wrap pointer-events-auto">
          <div className="cockpit-glass-card flex items-center gap-2 px-3 py-1.5 rounded-full text-[11px] font-mono tracking-wider text-[#B6DFED]">
            <span
              className={`w-2 h-2 rounded-full ${
                needsYouQueue.length > 0
                  ? 'bg-[#FD6E6E] animate-ping'
                  : 'bg-emerald-400 animate-pulse'
              }`}
            />
            <span className="font-bold text-white">ORBIT:</span>
            <span className={needsYouQueue.length > 0 ? 'text-[#FE8585] font-semibold' : 'text-emerald-300 font-semibold'}>
              {needsYouQueue.length > 0
                ? `${needsYouQueue.length} NEED YOU`
                : 'NOMINAL · ALL CLEAR'}
            </span>
          </div>

          {!hyperfocus && sectorFilter && (
            <button
              type="button"
              onClick={() => setSectorFilter(null)}
              className="cockpit-glass-card px-2.5 py-1 rounded-full text-[11px] font-mono text-sky-300 hover:text-white inline-flex items-center gap-1.5 cursor-pointer"
            >
              <span>Sector: {sectorFilter}</span>
              <X className="w-3 h-3 text-[#FE8585]" />
            </button>
          )}
        </div>

        {/* Center: Distance / Orbit Filter Pills */}
        {!hyperfocus && (
          <div className="cockpit-glass-card flex items-center gap-1 rounded-full p-1 text-[11px] font-mono pointer-events-auto">
            {(
              [
                { id: 'all', label: 'All Orbits', count: allTargets.length },
                { id: 'now', label: 'Needs You', count: allTargets.filter((t) => t.ring === 'now').length },
                { id: 'run', label: 'Working', count: allTargets.filter((t) => t.ring === 'run').length },
                { id: 'idle', label: 'Goals & Queue', count: allTargets.filter((t) => t.ring === 'idle').length },
              ] as const
            ).map((tab) => {
              const active = orbitFilter === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setOrbitFilter(tab.id)}
                  className={`px-2.5 py-1 rounded-full transition flex items-center gap-1.5 cursor-pointer ${
                    active
                      ? 'bg-sky-500/25 text-white font-semibold border border-sky-400/50 shadow-[0_0_16px_rgba(56,189,248,0.28)]'
                      : 'text-[#8ABFD3] hover:text-white'
                  }`}
                >
                  <span>{tab.label}</span>
                  <span
                    className={`px-1.5 py-0.2 rounded-full text-[10px] ${
                      active ? 'bg-[#001B2B]/80 text-sky-300' : 'bg-[#002941]/70 text-[#8ABFD3]'
                    }`}
                  >
                    {tab.count}
                  </span>
                </button>
              );
            })}
          </div>
        )}

        {/* Right: Simulate Drift + Hyperfocus Toggle */}
        <div className="flex items-center gap-2 pointer-events-auto">
          {!hyperfocus && (
            <button
              type="button"
              onClick={() => {
                setHandledIds((prev) => {
                  const next = new Set(prev);
                  next.delete('sim-drift-1');
                  return next;
                });
                setSnoozedIds((prev) => {
                  const next = new Set(prev);
                  next.delete('sim-drift-1');
                  return next;
                });
                setSimulatedDrift((v) => {
                  const next = !v;
                  if (next) {
                    setCardDismissed(false);
                    setPinnedId('sim-drift-1');
                    showToast('Simulated watcher drift → glided onto Inner Ring (#1)');
                  } else {
                    showToast('Cleared simulated drift');
                  }
                  return next;
                });
              }}
              title="Simulate a looping agent caught by the Drift Watcher"
              className={`cockpit-glass-card px-2.5 py-1.5 rounded-full text-[11px] font-mono inline-flex items-center gap-1.5 transition cursor-pointer ${
                simulatedDrift
                  ? 'border-[#FD6E6E]/60 text-[#FE8585]'
                  : 'text-[#8ABFD3] hover:text-white'
              }`}
            >
              <Sparkles className="w-3 h-3 text-[#FD6E6E]" />
              <span>{simulatedDrift ? 'Drift Sim Active' : 'Simulate Drift'}</span>
            </button>
          )}

          <button
            type="button"
            onClick={onToggleHyperfocus}
            title="Toggle Hyperfocus Mode (F) — pure full-screen radar"
            className={`px-3 py-1.5 rounded-full border text-[11px] font-mono font-semibold inline-flex items-center gap-1.5 transition cursor-pointer backdrop-blur-xl ${
              hyperfocus
                ? 'bg-[#FD6E6E]/90 text-[#001B2B] border-[#FD6E6E] shadow-[0_0_24px_rgba(253,110,110,0.5)]'
                : 'cockpit-glass-card text-[#B6DFED] hover:text-white'
            }`}
          >
            {hyperfocus ? <Minimize2 className="w-3.5 h-3.5" /> : <Maximize2 className="w-3.5 h-3.5" />}
            <span>{hyperfocus ? 'Exit Focus' : 'Focus'}</span>
            <kbd className="text-[9px] opacity-80 px-1 rounded bg-black/20">F</kbd>
          </button>
        </div>
      </div>

      {/* ================================================================= */}
      {/* FULL-SCREEN UNIVERSE RADAR STAGE                                  */}
      {/* ================================================================= */}
      <div
        className="relative flex-1 min-h-0 w-full h-full flex items-center justify-center overflow-hidden p-2 sm:p-6"
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            setPinnedId(null);
            setCardDismissed(true);
          }
        }}
      >
        <div
          className={`relative w-full h-full max-w-[min(94vw,88vh)] max-h-[min(94vw,88vh)] aspect-square flex items-center justify-center transition-transform duration-500 ${
            currentTarget ? 'lg:-translate-x-[12%]' : ''
          }`}
        >
          <svg
            viewBox="-490 -460 980 920"
            className="w-full h-full overflow-visible select-none"
          >
            <defs>
              <radialGradient id="cockpitCoreAura" cx="50%" cy="50%" r="50%">
                <stop offset="0%" stopColor="#38BDF8" stopOpacity="0.28" />
                <stop offset="45%" stopColor="#0E7490" stopOpacity="0.12" />
                <stop offset="100%" stopColor="#00121E" stopOpacity="0" />
              </radialGradient>
              <radialGradient id="needsYouAura" cx="50%" cy="50%" r="50%">
                <stop offset="0%" stopColor="#FD6E6E" stopOpacity="0.18" />
                <stop offset="70%" stopColor="#FD6E6E" stopOpacity="0.05" />
                <stop offset="100%" stopColor="#FD6E6E" stopOpacity="0" />
              </radialGradient>
              <linearGradient id="sweepGrad" x1="0%" y1="0%" x2="100%" y2="100%">
                <stop offset="0%" stopColor="#38BDF8" stopOpacity="0.22" />
                <stop offset="50%" stopColor="#38BDF8" stopOpacity="0.04" />
                <stop offset="100%" stopColor="#38BDF8" stopOpacity="0" />
              </linearGradient>
            </defs>

            {/* 1. Ambient Concentric Glows */}
            <circle r={RING_RADIUS.idle + 32} fill="url(#cockpitCoreAura)" />
            <circle
              r={RING_RADIUS.now + 14}
              fill="url(#needsYouAura)"
              className="animate-radar-aura"
            />

            {/* 2. Specto+ Technical Outer Reticle Brackets */}
            <g stroke="#38BDF8" strokeOpacity="0.36" strokeWidth="1.5" fill="none">
              <path d="M -440 -160 L -462 -138 L -462 138 L -440 160" />
              <path d="M 440 -160 L 462 -138 L 462 138 L 440 160" />
              <path d="M -170 -422 L -142 -440 L 142 -440 L 170 -422" />
              <path d="M -185 420 L -154 440 L 154 440 L 185 420" />
              <path d="M -425 -375 L -398 -375 M -411.5 -388.5 L -411.5 -361.5" strokeOpacity="0.25" />
              <path d="M 398 -375 L 425 -375 M 411.5 -388.5 L 411.5 -361.5" strokeOpacity="0.25" />
            </g>

            {/* 3. Subtle Slow Radar Sweep Wedge */}
            <g className="animate-radar-sweep">
              <path
                d={`M 0 0 L ${RING_RADIUS.idle} 0 A ${RING_RADIUS.idle} ${RING_RADIUS.idle} 0 0 1 ${
                  Math.cos(Math.PI / 5) * RING_RADIUS.idle
                } ${Math.sin(Math.PI / 5) * RING_RADIUS.idle} Z`}
                fill="url(#sweepGrad)"
              />
            </g>

            {/* 4. Concentric Orbit Rings */}
            <circle
              r={RING_RADIUS.idle}
              fill="none"
              stroke="#8ABFD3"
              strokeOpacity={orbitFilter === 'now' ? 0.14 : 0.28}
              strokeWidth="1.35"
            />
            <circle
              r={RING_RADIUS.run}
              fill="none"
              stroke="#38BDF8"
              strokeOpacity={orbitFilter === 'now' ? 0.18 : 0.42}
              strokeWidth="1.6"
              strokeDasharray="8 6"
            />
            <circle
              r={RING_RADIUS.now}
              fill="none"
              stroke={needsYouQueue.length > 0 ? '#FD6E6E' : '#38BDF8'}
              strokeOpacity="0.82"
              strokeWidth="2.4"
              strokeDasharray="3 9"
              strokeLinecap="round"
            />

            {/* Orbit Labels */}
            <g className="font-mono text-[10px] uppercase tracking-widest" fill="#8ABFD3" fillOpacity="0.7">
              <text x="-8" y={-RING_RADIUS.now - 8} textAnchor="end" fill="#FE8585">
                NEEDS YOU ({needsYouQueue.length})
              </text>
              <text x="-8" y={-RING_RADIUS.run - 8} textAnchor="end" fill="#7DD3FC">
                ACTIVE ORBIT ({runningTargets.length})
              </text>
              <text x="-8" y={-RING_RADIUS.idle - 8} textAnchor="end">
                GOALS & QUEUE
              </text>
            </g>

            {/* 5. Fixed Project Sectors & Perimeter Labels */}
            {activeSectors.map((sec, idx) => {
              const startAngle = -90 + idx * sectorSpan;
              const midAngle = startAngle + sectorSpan / 2;
              const [x0, y0] = polarToCartesian(startAngle, 86);
              const [x1, y1] = polarToCartesian(startAngle, RING_RADIUS.idle + 18);
              const [lx, ly] = polarToCartesian(midAngle, RING_RADIUS.idle + 46);
              const isSecSelected = sectorFilter?.toLowerCase() === sec.toLowerCase();

              return (
                <g key={sec}>
                  <line
                    x1={x0}
                    y1={y0}
                    x2={x1}
                    y2={y1}
                    stroke="#8ABFD3"
                    strokeOpacity="0.2"
                    strokeWidth="1"
                  />
                  <g
                    onClick={() => setSectorFilter(isSecSelected ? null : sec)}
                    className="cursor-pointer group"
                  >
                    <text
                      x={lx}
                      y={ly}
                      textAnchor={lx > 45 ? 'start' : lx < -45 ? 'end' : 'middle'}
                      dominantBaseline="middle"
                      fill={isSecSelected ? '#38BDF8' : '#B6DFED'}
                      className="text-[13px] font-bold tracking-wide transition-colors"
                    >
                      {sec}
                    </text>
                    <text
                      x={lx}
                      y={ly + 15}
                      textAnchor={lx > 45 ? 'start' : lx < -45 ? 'end' : 'middle'}
                      dominantBaseline="middle"
                      fill="#8ABFD3"
                      fillOpacity="0.55"
                      className="font-mono text-[9.5px]"
                    >
                      {String(Math.round((idx * sectorSpan) % 360)).padStart(3, '0')}°
                    </text>
                  </g>
                </g>
              );
            })}

            {/* 6. Tether Beam from Central Eye to Selected Blip */}
            {lockedPosition && (
              <g>
                <line
                  x1={0}
                  y1={0}
                  x2={lockedPosition.x}
                  y2={lockedPosition.y}
                  stroke={KIND_COLOR[lockedPosition.target.kind].hex}
                  strokeWidth="2.4"
                  strokeDasharray="6 6"
                  className="animate-tether"
                />
                <circle
                  cx={lockedPosition.x}
                  cy={lockedPosition.y}
                  r={lockedPosition.target.ring === 'now' ? 34 : 28}
                  fill="none"
                  stroke={KIND_COLOR[lockedPosition.target.kind].hex}
                  strokeWidth="1.85"
                  strokeOpacity="0.7"
                />
              </g>
            )}

            {/* 7. CENTRAL SPECTO+ IRIS / EYE CORE */}
            <g
              onClick={() => {
                setCardDismissed(false);
                if (needsYouQueue.length > 0) setPinnedId(needsYouQueue[0].id);
                else if (visibleTargets.length > 0) setPinnedId(visibleTargets[0].id);
                else onOpenOmnibarModal?.();
              }}
              className="cursor-pointer"
            >
              <circle
                r="76"
                fill="#001421"
                fillOpacity="0.82"
                stroke="#38BDF8"
                strokeOpacity="0.5"
                strokeWidth="1.75"
              />
              <circle
                r="64"
                fill="none"
                stroke={needsYouQueue.length > 0 ? '#FD6E6E' : '#38BDF8'}
                strokeOpacity="0.72"
                strokeWidth="2.5"
                strokeDasharray="18 10 6 10"
              />
              <circle
                r="50"
                fill={needsYouQueue.length > 0 ? 'rgba(253, 110, 110, 0.16)' : 'rgba(56, 189, 248, 0.16)'}
                stroke="#B6DFED"
                strokeOpacity="0.3"
                strokeWidth="1"
              />

              <text
                x="0"
                y="-14"
                textAnchor="middle"
                fill="#8ABFD3"
                className="font-mono text-[9px] uppercase tracking-widest"
              >
                RELIE CORE
              </text>
              <text
                x="0"
                y="9"
                textAnchor="middle"
                fill="#FFFFFF"
                className="font-mono text-[23px] font-extrabold"
              >
                {needsYouQueue.length > 0 ? needsYouQueue.length : `${focusIntegrity}%`}
              </text>
              <text
                x="0"
                y="25"
                textAnchor="middle"
                fill={needsYouQueue.length > 0 ? '#FE8585' : '#34D399'}
                className="font-mono text-[9px] font-bold uppercase tracking-wider"
              >
                {needsYouQueue.length > 0 ? 'NEED YOU' : 'NOMINAL'}
              </text>
            </g>

            {/* 8. RADAR BLIPS (Click any blip to open its translucent inspector card) */}
            {positionedTargets.map(({ target, x, y, queueRank }) => {
              const isLocked = currentTarget?.id === target.id;
              const isUrgent = target.ring === 'now';
              const palette = KIND_COLOR[target.kind];
              const coreR = isUrgent ? 15 : target.ring === 'run' ? 12 : 9.5;
              const arcR = isUrgent ? 22 : 17;

              return (
                <g
                  key={target.id}
                  style={{
                    transform: `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`,
                    transition: 'transform 0.55s cubic-bezier(0.22, 1, 0.36, 1)',
                  }}
                  onClick={(e) => {
                    e.stopPropagation();
                    setCardDismissed(false);
                    setPinnedId(target.id);
                    setShowEvidence(false);
                    setHotChipIndex(-1);
                  }}
                  className="cursor-pointer group"
                >
                  {/* Soft Aura Halo */}
                  <circle
                    r={isLocked ? coreR + 16 : coreR + 9}
                    fill={palette.glow}
                    opacity={isLocked ? 0.62 : isUrgent ? 0.38 : 0.22}
                  />

                  {/* 5-Segment Action Health Arc around the Blip */}
                  {target.meter.map((seg, i) => {
                    const a0 = -90 + i * 72 + 7;
                    const segStroke =
                      seg === 'f'
                        ? '#34D399'
                        : seg === 'r'
                          ? '#FBBF24'
                          : seg === 'x'
                            ? '#FD6E6E'
                            : 'rgba(138, 191, 211, 0.22)';
                    return (
                      <path
                        key={i}
                        d={describeArc(arcR, a0, a0 + 56)}
                        fill="none"
                        stroke={segStroke}
                        strokeWidth={isUrgent ? 3.2 : 2.4}
                        strokeLinecap="round"
                      />
                    );
                  })}

                  {/* Core Node Circle */}
                  <circle
                    r={coreR}
                    fill={palette.hex}
                    stroke="#001421"
                    strokeWidth="2"
                  />

                  {/* Queue Rank Number on Inner Ring */}
                  {queueRank !== null && (
                    <text
                      textAnchor="middle"
                      dominantBaseline="central"
                      fill="#001421"
                      className="font-mono text-[11px] font-extrabold pointer-events-none"
                    >
                      {queueRank}
                    </text>
                  )}

                  {/* Translucent Floating Label Pill */}
                  <g
                    transform={`translate(0, ${y >= 0 ? arcR + 16 : -(arcR + 14)})`}
                    className={`transition-opacity ${
                      isLocked || isUrgent ? 'opacity-100' : 'opacity-80 group-hover:opacity-100'
                    }`}
                  >
                    <rect
                      x="-84"
                      y="-11"
                      width="168"
                      height="22"
                      rx="11"
                      fill="#001829"
                      fillOpacity={isLocked ? '0.82' : '0.58'}
                      stroke={isLocked ? palette.hex : 'rgba(138, 191, 211, 0.32)'}
                      strokeWidth={isLocked ? '1.5' : '0.9'}
                    />
                    <text
                      textAnchor="middle"
                      dominantBaseline="central"
                      fill={isLocked ? '#FFFFFF' : '#B6DFED'}
                      className="text-[10.5px] font-semibold pointer-events-none"
                    >
                      {target.title.length > 23
                        ? `${target.title.slice(0, 22)}…`
                        : target.title}
                    </text>
                  </g>
                </g>
              );
            })}
          </svg>
        </div>

        {/* =============================================================== */}
        {/* FLOATING TRANSLUCENT RADAR ITEM INSPECTOR & STEERING CARD       */}
        {/* =============================================================== */}
        {currentTarget && (
          <div
            onClick={(e) => e.stopPropagation()}
            className="cockpit-glass rounded-3xl p-4 sm:p-5 w-full max-w-[440px] max-h-[calc(100vh-120px)] overflow-y-auto z-30 lg:absolute lg:right-6 lg:top-1/2 lg:-translate-y-1/2 animate-dialogIn space-y-3.5"
          >
            {/* 1. Signal Badge + Project Tag + Open Desk & Close Buttons */}
            <div className="flex items-center justify-between gap-2 flex-wrap">
              <div className="flex items-center gap-2 min-w-0 flex-wrap">
                <span
                  className={`px-2.5 py-0.5 rounded-full border text-[10px] font-mono font-bold uppercase tracking-wider ${
                    KIND_COLOR[currentTarget.kind].badge
                  }`}
                >
                  {currentTarget.signal}
                </span>
                <button
                  type="button"
                  onClick={() => onFocusProject(currentTarget.project)}
                  title={`Open ${currentTarget.project} desk`}
                  className="px-2.5 py-0.5 rounded-full bg-white/8 hover:bg-white/15 border border-[#8ABFD3]/30 text-[10px] font-mono font-semibold text-[#B6DFED] hover:text-white transition cursor-pointer"
                >
                  {currentTarget.project} ↗
                </button>
                {currentTarget.depthInfo && (
                  <span className="text-[10px] font-mono text-sky-300/90">
                    {currentTarget.depthInfo}
                  </span>
                )}
              </div>

              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  type="button"
                  onClick={() => {
                    if (currentTarget.sessionId) onOpenSession(currentTarget.sessionId);
                    else onFocusProject(currentTarget.project);
                  }}
                  className="px-2.5 py-1 rounded-full bg-sky-500/20 border border-sky-400/45 text-[10px] font-mono font-semibold text-sky-200 hover:bg-sky-500/35 inline-flex items-center gap-1 cursor-pointer"
                >
                  <kbd className="text-white">O</kbd>
                  <span>Open Desk</span>
                  <ArrowUpRight className="w-3 h-3" />
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setPinnedId(null);
                    setCardDismissed(true);
                  }}
                  title="Close card (Esc)"
                  className="p-1 rounded-full bg-white/5 hover:bg-white/15 border border-white/10 text-[#8ABFD3] hover:text-white transition cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            </div>

            {/* 2. Selected Item Title, Diagnosis & Goal Criteria */}
            <div className="space-y-1.5">
              <h3 className="text-base font-extrabold text-white leading-snug">
                {currentTarget.title}
              </h3>
              <p className="text-xs text-[#E2F1F8]/95 leading-relaxed">
                {currentTarget.diagnosis}
              </p>

              {(currentTarget.goalTitle || currentTarget.doneWhen || currentTarget.nonGoals) && (
                <div className="cockpit-glass-card rounded-2xl p-2.5 space-y-1 text-[11px]">
                  {currentTarget.goalTitle && (
                    <div className="text-[#B6DFED]">
                      <span className="font-mono text-[10px] uppercase tracking-wider text-[#8ABFD3]">
                        Goal:{' '}
                      </span>
                      <b className="text-white">{currentTarget.goalTitle}</b>
                    </div>
                  )}
                  {currentTarget.doneWhen && (
                    <div className="text-[#8ABFD3]">
                      <span className="font-mono text-[10px] uppercase tracking-wider text-emerald-300/90">
                        Done when:{' '}
                      </span>
                      <span>{currentTarget.doneWhen}</span>
                    </div>
                  )}
                  {currentTarget.nonGoals && (
                    <div className="text-[#8ABFD3]/80">
                      <span className="font-mono text-[10px] uppercase tracking-wider text-[#FE8585]/90">
                        Out of scope:{' '}
                      </span>
                      <span>{currentTarget.nonGoals}</span>
                    </div>
                  )}
                </div>
              )}
            </div>

            {/* 3. Proposed Steps / Gates List (with individual Approve & Dismiss buttons) */}
            {currentTarget.proposalsList && currentTarget.proposalsList.length > 0 && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between text-[10px] font-mono uppercase tracking-wider text-[#8ABFD3]">
                  <span>Proposed steps & gates ({currentTarget.proposalsList.length})</span>
                  <span>1–3 to launch</span>
                </div>
                <div className="space-y-1.5 max-h-48 overflow-y-auto pr-0.5">
                  {currentTarget.proposalsList.map((prop, idx) => {
                    const parsed = parseStepCategory(plain(prop.text));
                    const isGate = prop.kind === 'gate';
                    return (
                      <div
                        key={prop.id}
                        className="cockpit-glass-card rounded-2xl p-2.5 flex items-start gap-2 transition hover:border-sky-400/50"
                      >
                        <button
                          type="button"
                          disabled={busyAction}
                          onClick={async () => {
                            setBusyAction(true);
                            try {
                              const res = await fetch(`/api/proposals/${prop.id}/approve`, {
                                method: 'POST',
                                headers: { 'Content-Type': 'application/json' },
                                body: JSON.stringify({ engine: prop.engine === 'agy' ? 'agy' : engine }),
                              });
                              if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
                              markHandled(
                                currentTarget.id,
                                `Approved & launched: ${parsed.cleanText.slice(0, 42)}…`
                              );
                            } finally {
                              setBusyAction(false);
                            }
                          }}
                          className="flex-1 text-left flex items-start gap-2 min-w-0 cursor-pointer"
                        >
                          <kbd className="px-1.5 py-0.5 rounded-md bg-[#002941]/90 border border-sky-400/40 font-mono text-[10px] font-bold text-sky-300 shrink-0 mt-0.5">
                            {idx < 3 ? idx + 1 : '▶'}
                          </kbd>
                          <div className="min-w-0 flex-1">
                            {isGate && (
                              <span className="inline-block mr-1.5 px-1.5 py-0.2 rounded bg-pink-500/25 border border-pink-400/50 text-pink-200 font-mono text-[9px] font-bold uppercase">
                                GATE
                              </span>
                            )}
                            {parsed.category && !isGate && (
                              <span className="inline-block mr-1.5 px-1.5 py-0.2 rounded bg-sky-500/20 border border-sky-400/35 text-sky-200 font-mono text-[9px] font-semibold">
                                {parsed.category}
                              </span>
                            )}
                            <span className="text-xs text-white font-medium leading-snug break-words">
                              {parsed.cleanText}
                            </span>
                          </div>
                        </button>
                        <button
                          type="button"
                          title="Dismiss proposed step"
                          onClick={async () => {
                            await fetch(`/api/proposals/${prop.id}`, { method: 'DELETE' });
                            fetchRadarData();
                          }}
                          className="p-1 rounded-lg text-[#8ABFD3] hover:text-[#FE8585] hover:bg-white/10 transition cursor-pointer shrink-0"
                        >
                          <X className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            {/* 4. One-Tap Prescription Chips (when not already rendered as proposalsList) */}
            {(!currentTarget.proposalsList || currentTarget.proposalsList.length === 0) &&
              currentTarget.chips.length > 0 && (
                <div className="space-y-1.5">
                  <div className="text-[10px] font-mono uppercase tracking-wider text-[#8ABFD3]">
                    Quick Actions (press 1–3 or Tab to edit)
                  </div>
                  <div className="grid grid-cols-1 gap-1.5">
                    {currentTarget.chips.map((chip, idx) => {
                      const isHot = idx === hotChipIndex;
                      return (
                        <button
                          key={idx}
                          type="button"
                          disabled={busyAction}
                          onClick={() => chip.action()}
                          className={`w-full text-left px-3 py-2 rounded-2xl border text-xs flex items-center gap-2.5 transition cursor-pointer disabled:opacity-50 ${
                            isHot
                              ? 'bg-sky-500/25 border-sky-400 text-white shadow-[0_0_18px_rgba(56,189,248,0.3)]'
                              : 'cockpit-glass-card text-[#E2F1F8] hover:border-sky-400/60 hover:bg-white/10'
                          }`}
                        >
                          <kbd className="px-1.5 py-0.2 rounded bg-[#002941]/90 border border-[#8ABFD3]/35 font-mono text-[10px] font-bold text-sky-300 shrink-0">
                            {idx + 1}
                          </kbd>
                          <span className="truncate flex-1 font-medium">{chip.label}</span>
                          <span className="text-[10px] font-mono text-[#8ABFD3] shrink-0">
                            {chip.source}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

            {/* 5. Direct Steer / Prompt Input */}
            <form
              onSubmit={(e) => {
                e.preventDefault();
                submitDirectSteer(steerInput);
              }}
              className="flex items-center gap-2 pt-0.5"
            >
              <input
                ref={steerInputRef}
                value={steerInput}
                onChange={(e) => setSteerInput(e.target.value)}
                placeholder={`Steer ${currentTarget.project} directly…`}
                className="flex-1 bg-[#00121E]/65 backdrop-blur-md border border-[#8ABFD3]/30 rounded-2xl px-3 py-2 text-xs text-white placeholder-[#8ABFD3]/60 focus:outline-none focus:border-sky-400"
              />
              <button
                type="submit"
                disabled={busyAction || !steerInput.trim()}
                className="px-3.5 py-2 rounded-2xl bg-[#FD6E6E] hover:bg-[#FE8585] disabled:opacity-40 text-[#00121E] font-mono text-xs font-bold inline-flex items-center gap-1.5 transition cursor-pointer shrink-0"
              >
                <Send className="w-3 h-3" />
                <span>Send</span>
              </button>
            </form>

            {/* 6. Evidence & Goal Events Toggle Row */}
            <div className="flex items-center justify-between gap-2 pt-1 border-t border-white/10 text-[10px] font-mono text-[#8ABFD3]">
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => setShowEvidence((v) => !v)}
                  className="px-2 py-1 rounded-lg bg-white/5 hover:bg-white/12 border border-white/10 text-[#B6DFED] hover:text-white cursor-pointer"
                >
                  <kbd className="mr-1 text-sky-300">E</kbd>
                  {showEvidence ? 'Hide details' : 'Evidence & Logs'}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setSnoozedIds((prev) => new Set(prev).add(currentTarget.id));
                    setPinnedId(null);
                    showToast(`Snoozed "${currentTarget.title}"`);
                  }}
                  className="px-2 py-1 rounded-lg bg-white/5 hover:bg-white/12 border border-white/10 text-[#B6DFED] hover:text-white cursor-pointer"
                >
                  <kbd className="mr-1 text-sky-300">S</kbd>Snooze
                </button>
              </div>
              <span>
                <kbd className="text-[#B6DFED]">J/K</kbd> cycle ·{' '}
                <kbd className="text-[#B6DFED]">Ctrl+K</kbd> omnibar
              </span>
            </div>

            {/* 7. Expanded Evidence & Goal Events Log */}
            {showEvidence && (
              <div className="cockpit-glass-card rounded-2xl p-2.5 text-[11px] font-mono text-[#B6DFED] space-y-1.5 max-h-40 overflow-y-auto">
                {currentTarget.diffStat && (
                  <div className="text-emerald-300 font-semibold">{currentTarget.diffStat}</div>
                )}
                {currentTarget.evidence.map((line, i) => (
                  <div key={i} className="text-[#8ABFD3] break-words">
                    • {line}
                  </div>
                ))}
                {goalEvents.length > 0 && (
                  <div className="pt-1.5 border-t border-white/10 space-y-1">
                    <div className="text-[10px] uppercase tracking-wider text-sky-300">
                      Goal Events History
                    </div>
                    {goalEvents.map((ev) => (
                      <div key={ev.id} className="text-[10px] text-[#B6DFED] flex items-center gap-1.5">
                        <span className="px-1.5 py-0.2 rounded bg-sky-500/20 text-sky-300">
                          {ev.kind}
                        </span>
                        <span className="truncate opacity-85">{ev.data}</span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>
        )}
      </div>

      {/* ================================================================= */}
      {/* FLOATING BOTTOM HUD PILL: QUICK TARGET SWITCHER + OMNIBAR HOTKEY  */}
      {/* ================================================================= */}
      {!hyperfocus && (
        <div className="absolute bottom-4 left-4 right-4 z-20 flex items-center justify-between gap-3 pointer-events-none flex-wrap">
          {/* Bottom-Left: Quick Blip Selector Pills */}
          <div className="cockpit-glass-card rounded-full px-3 py-1.5 flex items-center gap-2 text-[11px] font-mono text-[#B6DFED] pointer-events-auto max-w-full overflow-x-auto">
            <span className="text-[#8ABFD3] shrink-0">BLIPS ({visibleTargets.length}):</span>
            {visibleTargets.slice(0, 5).map((t) => {
              const active = currentTarget?.id === t.id;
              return (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => {
                    setCardDismissed(false);
                    setPinnedId(t.id);
                  }}
                  className={`px-2.5 py-0.5 rounded-full text-[10.5px] truncate max-w-[150px] transition cursor-pointer ${
                    active
                      ? 'bg-sky-500/30 text-white border border-sky-400/60 font-semibold'
                      : 'bg-white/5 text-[#8ABFD3] hover:text-white border border-transparent'
                  }`}
                >
                  {t.title}
                </button>
              );
            })}
          </div>

          {/* Bottom-Right: Quick Omnibar Modal Trigger */}
          <button
            type="button"
            onClick={() => onOpenOmnibarModal?.()}
            className="cockpit-glass-card px-3.5 py-1.5 rounded-full text-xs font-mono text-[#B6DFED] hover:text-white hover:border-sky-400/60 inline-flex items-center gap-2 transition cursor-pointer pointer-events-auto"
          >
            <Command className="w-3.5 h-3.5 text-sky-300" />
            <span>Open Omnibar</span>
            <kbd className="px-1.5 py-0.2 rounded bg-black/30 border border-white/15 text-[10px] text-sky-300">
              Ctrl+K
            </kbd>
            <kbd className="px-1.5 py-0.2 rounded bg-black/30 border border-white/15 text-[10px] text-sky-300">
              /
            </kbd>
          </button>
        </div>
      )}

      {/* Toast Feedback Banner */}
      {statusToast && (
        <div className="fixed bottom-16 left-1/2 -translate-x-1/2 z-50 px-4 py-2 rounded-full cockpit-glass text-white text-xs font-mono flex items-center gap-2 animate-pop">
          <Sparkles className="w-3.5 h-3.5 text-sky-300" />
          <span>{statusToast}</span>
        </div>
      )}
    </div>
  );
}
