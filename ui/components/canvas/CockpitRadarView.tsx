'use client';

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  AlertTriangle,
  ArrowUpRight,
  Check,
  CheckCircle2,
  ChevronRight,
  Compass,
  Crosshair,
  Eye,
  EyeOff,
  Flame,
  HelpCircle,
  Layers,
  Maximize2,
  Minimize2,
  Play,
  Plus,
  Radio,
  Send,
  ShieldAlert,
  Sparkles,
  Target,
  Terminal,
  Zap,
} from 'lucide-react';
import type { Session } from './nodes/DeskNode';
import type { Approval } from '../drawer/AgentQuestion';
import { updateProjectContext, type ProjectContext } from '../drawer/ProjectTag';
import { postJson } from '../drawer/shared';
import { addToOmnibar, focusOmnibar } from '../bars/Omnibar';
import { sortTasks, today, type Task } from '@/lib/priorities';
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
  kind?: 'step' | 'done' | 'review';
  depth?: number;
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
};

export type OrbitRing = 'now' | 'run' | 'idle';
export type TargetKind = 'drift' | 'ask' | 'steps' | 'deadline' | 'running' | 'goal' | 'idle';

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
  doneWhen?: string;
  chips: PrescriptionChip[];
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
  onExpandRightDrawer?: () => void;
};

const RING_RADIUS: Record<OrbitRing, number> = {
  now: 168,
  run: 268,
  idle: 364,
};

const KIND_PRIORITY: Record<TargetKind, number> = {
  drift: 0,
  ask: 1,
  steps: 2,
  deadline: 3,
  running: 4,
  goal: 5,
  idle: 6,
};

const KIND_COLOR: Record<
  TargetKind,
  { hex: string; glow: string; badge: string; text: string; border: string }
> = {
  drift: {
    hex: '#FD6E6E',
    glow: 'rgba(253, 110, 110, 0.55)',
    badge: 'bg-[#FD6E6E]/20 text-[#FE8585] border-[#FD6E6E]/50',
    text: 'text-[#FE8585]',
    border: 'border-[#FD6E6E]/50',
  },
  ask: {
    hex: '#FBBF24',
    glow: 'rgba(251, 191, 36, 0.55)',
    badge: 'bg-amber-500/20 text-amber-300 border-amber-400/50',
    text: 'text-amber-300',
    border: 'border-amber-400/50',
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
    glow: 'rgba(251, 146, 60, 0.5)',
    badge: 'bg-orange-500/20 text-orange-300 border-orange-400/50',
    text: 'text-orange-300',
    border: 'border-orange-400/50',
  },
  running: {
    hex: '#38BDF8',
    glow: 'rgba(56, 189, 248, 0.5)',
    badge: 'bg-sky-500/20 text-sky-300 border-sky-400/50',
    text: 'text-sky-300',
    border: 'border-sky-400/50',
  },
  goal: {
    hex: '#8ABFD3',
    glow: 'rgba(138, 191, 211, 0.35)',
    badge: 'bg-[#0A3D5C]/80 text-[#B6DFED] border-[#8ABFD3]/40',
    text: 'text-[#B6DFED]',
    border: 'border-[#8ABFD3]/40',
  },
  idle: {
    hex: '#4E7790',
    glow: 'rgba(78, 119, 144, 0.25)',
    badge: 'bg-[#002941]/80 text-[#8ABFD3] border-[#0A3D5C]',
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
  byProject,
  archivedProjects,
  engine,
  actions,
  onOpenSession,
  onFocusProject,
  onRefreshProjects,
  hyperfocus,
  onToggleHyperfocus,
  onSwitchToOffice,
  onExpandRightDrawer,
}: Props) {
  const [goals, setGoals] = useState<Goal[]>([]);
  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [pinnedId, setPinnedId] = useState<string | null>(null);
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
          chips: opts.slice(0, 3).map((o) => ({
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

    // 3. Open Proposals (<next-steps> grouped by session/goal) -> Inner Ring ('now' / 'steps')
    const proposalsByGroup = new Map<string, Proposal[]>();
    for (const p of proposals) {
      if (p.project && archivedSet.has(p.project.toLowerCase())) continue;
      const key = p.goal ? `goal-${p.goal}` : `sess-${p.session || p.id}`;
      const list = proposalsByGroup.get(key) ?? [];
      list.push(p);
      proposalsByGroup.set(key, list);
    }

    for (const [groupKey, groupProps] of proposalsByGroup.entries()) {
      const targetId = `prop-${groupKey}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const first = groupProps[0];
      const proj = matchSector(first.project, first.title || first.text);
      const linkedGoal = first.goal ? goals.find((g) => g.id === first.goal) : undefined;
      out.push({
        id: targetId,
        title: linkedGoal?.title || first.goalTitle || first.title || plain(first.text).slice(0, 48),
        project: proj,
        ring: 'now',
        kind: 'steps',
        signal:
          first.kind === 'done'
            ? 'GOAL MET · READY TO CLOSE'
            : `PROPOSES ${groupProps.length} NEXT STEP${groupProps.length > 1 ? 'S' : ''}`,
        diagnosis: plain(first.text),
        goalTitle: linkedGoal?.title || first.goalTitle || `Next up in ${proj}`,
        doneWhen: linkedGoal?.doneWhen || 'Select a proposed step to launch an autonomous agent',
        meter: ['f', 'f', 'f', 'f', '.'],
        sessionId: first.session,
        proposalId: first.id,
        goalId: first.goal ?? undefined,
        evidence: groupProps.map((p, i) => `Proposal ${i + 1}: ${plain(p.text)}`),
        chips: groupProps.slice(0, 3).map((p) => ({
          label: plain(p.text),
          source: p.kind === 'done' ? 'goal done' : 'next-steps',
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

    // 4. Urgent / Due-Today Priorities (e.g. UNAD deadlines!) -> Inner Ring ('now' / 'deadline')
    const sortedPendingTasks = sortTasks(
      tasks.filter((t) => !t.doneAt),
      nowDate
    );
    for (const t of sortedPendingTasks.slice(0, 6)) {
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
              setSteerInput('After finishing this turn, verify tests pass and update next/' + proj + '.md');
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

    // 6. Open Goals (from /api/goals) -> Middle Ring if liveSessions > 0, else Outer Ring ('idle' / 'goal')
    for (const g of goals) {
      if (g.status !== 'open') continue;
      const targetId = `goal-${g.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(g.project, g.title);
      const isWorking = g.liveSessions > 0;
      out.push({
        id: targetId,
        title: g.title,
        project: proj,
        ring: isWorking ? 'run' : 'idle',
        kind: 'goal',
        signal: isWorking ? `GOAL · ${g.liveSessions} WORKING` : `OPEN GOAL · DEPTH ${g.depth}/${g.maxDepth}`,
        diagnosis: g.doneWhen || 'Active goal tracked in Relie.',
        goalTitle: g.title,
        doneWhen: g.doneWhen || 'Goal criteria satisfied',
        meter: isWorking ? ['f', 'f', 'f', '.', '.'] : ['f', 'f', '.', '.', '.'],
        goalId: g.id,
        evidence: [
          `Goal #${g.id}: ${g.title}`,
          `Done when: ${g.doneWhen || 'not specified'}`,
          ...(g.nonGoals ? [`Out of scope: ${g.nonGoals}`] : []),
        ],
        chips: [
          {
            label: `Start next agent turn toward "${g.title.slice(0, 48)}"`,
            source: 'goal',
            action: async () => {
              setBusyAction(true);
              try {
                await fetch(`/api/goals/${g.id}/run`, {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ engine }),
                });
                markHandled(targetId, `Started agent on Goal #${g.id}`);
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

  // Currently locked target: either pinned by user click/J/K, or top of Needs You queue, or top running/goal target
  const currentTarget = useMemo<RadarTarget | null>(() => {
    if (pinnedId) {
      const found = visibleTargets.find((t) => t.id === pinnedId);
      if (found) return found;
    }
    return needsYouQueue[0] ?? runningTargets[0] ?? visibleTargets[0] ?? null;
  }, [pinnedId, visibleTargets, needsYouQueue, runningTargets]);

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

      if (e.key === 'f' || e.key === 'F') {
        e.preventDefault();
        onToggleHyperfocus();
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

      if (e.key === 'j' || e.key === 'J' || e.key === 'ArrowDown') {
        e.preventDefault();
        if (visibleTargets.length === 0) return;
        const curIdx = visibleTargets.findIndex((t) => t.id === currentTarget.id);
        const next = visibleTargets[(curIdx + 1) % visibleTargets.length];
        if (next) setPinnedId(next.id);
        return;
      }

      if (e.key === 'k' || e.key === 'K' || e.key === 'ArrowUp') {
        e.preventDefault();
        if (visibleTargets.length === 0) return;
        const curIdx = visibleTargets.findIndex((t) => t.id === currentTarget.id);
        const prev =
          visibleTargets[(curIdx - 1 + visibleTargets.length) % visibleTargets.length];
        if (prev) setPinnedId(prev.id);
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

  // System Focus / Readiness percentage (100% when 0 items need you, scales cleanly)
  const focusIntegrity = useMemo(() => {
    const urgent = needsYouQueue.length;
    if (urgent === 0) return 100;
    return Math.max(38, Math.round(100 - urgent * 11.5));
  }, [needsYouQueue.length]);

  const sectorSpan = 360 / Math.max(1, activeSectors.length);

  return (
    <div className="cockpit-universe-bg text-white w-full h-full flex-1 min-h-0 rounded-3xl border border-[#8ABFD3]/25 relative overflow-hidden flex flex-col select-none shadow-[0_24px_70px_-20px_rgba(0,0,0,0.85)]">
      {/* ================================================================= */}
      {/* TOP FUTURISTIC SPECTO+ TELEMETRY BAR                              */}
      {/* ================================================================= */}
      <div className="px-4 sm:px-6 pt-3 pb-2 border-b border-[#8ABFD3]/15 bg-[#001421]/65 backdrop-blur-md flex items-center justify-between gap-3 flex-wrap shrink-0 z-20">
        {/* Left: System Status & Radar Telemetry */}
        <div className="flex items-center gap-3">
          <div className="flex items-center gap-2 px-2.5 py-1 rounded-full bg-[#002941]/90 border border-[#38BDF8]/35 text-[11px] font-mono tracking-wider text-[#B6DFED]">
            <span
              className={`w-2 h-2 rounded-full ${
                needsYouQueue.length > 0
                  ? 'bg-[#FD6E6E] animate-ping'
                  : 'bg-emerald-400 animate-pulse'
              }`}
            />
            <span className="font-bold text-white">STATUS:</span>
            <span className={needsYouQueue.length > 0 ? 'text-[#FE8585]' : 'text-emerald-300'}>
              {needsYouQueue.length > 0
                ? `/STEERING ACTIVE (${needsYouQueue.length} NEED YOU)`
                : '/ORBIT NOMINAL · ALL CLEAR'}
            </span>
          </div>

          {!hyperfocus && (
            <div className="hidden md:flex items-center gap-2 text-[11px] font-mono text-[#8ABFD3]">
              <span>ACTIVE ORBIT:</span>
              <b className="text-sky-300">{runningTargets.length}</b>
              <span className="text-[#0A3D5C]">|</span>
              <span>SECTORS:</span>
              <b className="text-white">{activeSectors.length}</b>
            </div>
          )}
        </div>

        {/* Center: Distance / Orbit Filter Pills (Winky-inspired human-friendly filter bar) */}
        <div className="flex items-center gap-1 bg-[#001B2B]/90 border border-[#8ABFD3]/20 rounded-full p-1 text-[11px] font-mono">
          {(
            [
              { id: 'all', label: 'All Orbits', count: allTargets.length },
              { id: 'now', label: 'Needs You', count: allTargets.filter((t) => t.ring === 'now').length },
              { id: 'run', label: 'Working', count: allTargets.filter((t) => t.ring === 'run').length },
              { id: 'idle', label: 'Goals & Next', count: allTargets.filter((t) => t.ring === 'idle').length },
            ] as const
          ).map((tab) => {
            const active = orbitFilter === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                onClick={() => setOrbitFilter(tab.id)}
                className={`px-2.5 py-0.5 rounded-full transition flex items-center gap-1.5 cursor-pointer ${
                  active
                    ? 'bg-gradient-to-r from-[#0A3D5C] to-[#155E75] text-white font-semibold border border-[#38BDF8]/50 shadow-[0_0_14px_rgba(56,189,248,0.25)]'
                    : 'text-[#8ABFD3] hover:text-white'
                }`}
              >
                <span>{tab.label}</span>
                <span
                  className={`px-1.5 py-0.2 rounded-full text-[10px] ${
                    active ? 'bg-[#001B2B]/80 text-sky-300' : 'bg-[#002941] text-[#8ABFD3]'
                  }`}
                >
                  {tab.count}
                </span>
              </button>
            );
          })}
        </div>

        {/* Right: Simulate Drift + Hyperfocus Mode Toggle */}
        <div className="flex items-center gap-2">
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
                  setPinnedId('sim-drift-1');
                  showToast('Simulated watcher drift → glided onto Inner Ring (#1)');
                } else {
                  showToast('Cleared simulated drift');
                }
                return next;
              });
            }}
            title="Simulate a looping agent caught by the Drift Watcher"
            className={`px-2.5 py-1 rounded-full border text-[11px] font-mono inline-flex items-center gap-1.5 transition cursor-pointer ${
              simulatedDrift
                ? 'bg-[#FD6E6E]/20 border-[#FD6E6E]/60 text-[#FE8585]'
                : 'bg-[#002941]/70 border-[#8ABFD3]/25 text-[#8ABFD3] hover:text-white hover:border-[#8ABFD3]/50'
            }`}
          >
            <Sparkles className="w-3 h-3 text-[#FD6E6E]" />
            <span>{simulatedDrift ? 'Drift Sim Active' : 'Simulate Drift'}</span>
          </button>

          <button
            type="button"
            onClick={onToggleHyperfocus}
            title="Toggle Hyperfocus Mode (F) — hides side telemetry wings for pure focus"
            className={`px-3 py-1 rounded-full border text-[11px] font-mono font-semibold inline-flex items-center gap-1.5 transition cursor-pointer ${
              hyperfocus
                ? 'bg-[#FD6E6E] text-[#001B2B] border-[#FD6E6E] shadow-[0_0_20px_rgba(253,110,110,0.45)]'
                : 'bg-[#002941]/90 text-[#B6DFED] border-[#38BDF8]/40 hover:border-[#38BDF8]'
            }`}
          >
            {hyperfocus ? <Minimize2 className="w-3.5 h-3.5" /> : <Maximize2 className="w-3.5 h-3.5" />}
            <span>{hyperfocus ? 'Exit Hyperfocus' : 'Hyperfocus'}</span>
            <kbd className="text-[9px] opacity-80 px-1 rounded bg-black/20">F</kbd>
          </button>
        </div>
      </div>

      {/* ================================================================= */}
      {/* MAIN 3-COLUMN UNIVERSE STAGE (Collapses to Pure Center on Focus)  */}
      {/* ================================================================= */}
      <div className="flex-1 min-h-0 grid grid-cols-1 lg:grid-cols-12 gap-3 p-3 sm:p-4 overflow-hidden items-stretch">
        {/* --------------------------------------------------------------- */}
        {/* LEFT TACTICAL WING: SECTOR TELEMETRY & GOALS (Hidden in Focus)  */}
        {/* --------------------------------------------------------------- */}
        {!hyperfocus && (
          <aside className="hidden lg:flex lg:col-span-3 flex-col gap-3 min-h-0 overflow-hidden">
            {/* Sector Load & Spatial Filter Card (Vortex + Specto+ inspired) */}
            <div className="cockpit-glass rounded-2xl p-3.5 flex flex-col gap-2.5 shrink-0">
              <div className="flex items-center justify-between border-b border-[#8ABFD3]/15 pb-2">
                <div className="flex items-center gap-2">
                  <span className="w-1.5 h-4 rounded-sm bg-sky-400" />
                  <h2 className="text-xs font-mono font-bold tracking-wider uppercase text-white">
                    Sector Stats // Projects
                  </h2>
                </div>
                {sectorFilter && (
                  <button
                    type="button"
                    onClick={() => setSectorFilter(null)}
                    className="text-[10px] font-mono text-[#FE8585] hover:underline cursor-pointer"
                  >
                    Reset filter
                  </button>
                )}
              </div>

              <div className="space-y-2 max-h-[210px] overflow-y-auto pr-1">
                {activeSectors.map((sec) => {
                  const secTargets = allTargets.filter(
                    (t) => t.project.toLowerCase() === sec.toLowerCase()
                  );
                  const urgentCount = secTargets.filter((t) => t.ring === 'now').length;
                  const runCount = secTargets.filter((t) => t.ring === 'run').length;
                  const isSelected = sectorFilter?.toLowerCase() === sec.toLowerCase();
                  const totalBars = 14;
                  const activeBars = Math.min(
                    totalBars,
                    Math.max(2, urgentCount * 4 + runCount * 3 + secTargets.length)
                  );

                  return (
                    <div
                      key={sec}
                      onClick={() => setSectorFilter(isSelected ? null : sec)}
                      className={`p-2 rounded-xl border transition cursor-pointer ${
                        isSelected
                          ? 'bg-[#0A3D5C]/80 border-sky-400/60 shadow-[0_0_16px_rgba(56,189,248,0.2)]'
                          : 'bg-[#001829]/65 border-[#8ABFD3]/15 hover:border-[#8ABFD3]/40'
                      }`}
                    >
                      <div className="flex items-center justify-between text-xs mb-1.5">
                        <span className="font-bold text-white truncate">{sec}</span>
                        <div className="flex items-center gap-1.5 font-mono text-[10px]">
                          {urgentCount > 0 && (
                            <span className="px-1.5 py-0.2 rounded bg-[#FD6E6E]/20 text-[#FE8585] border border-[#FD6E6E]/40">
                              {urgentCount} alert
                            </span>
                          )}
                          {runCount > 0 && (
                            <span className="px-1.5 py-0.2 rounded bg-sky-500/20 text-sky-300 border border-sky-400/40">
                              {runCount} run
                            </span>
                          )}
                          <span className="text-[#8ABFD3]">{secTargets.length} blips</span>
                        </div>
                      </div>

                      {/* Vortex-style segmented energy bar */}
                      <div className="grid grid-cols-14 gap-0.5 h-2">
                        {Array.from({ length: totalBars }).map((_, idx) => {
                          const lit = idx < activeBars;
                          const barColor = !lit
                            ? 'bg-[#0A3D5C]/45'
                            : urgentCount > 0 && idx < urgentCount * 3
                              ? 'bg-[#FD6E6E]'
                              : runCount > 0
                                ? 'bg-sky-400'
                                : 'bg-emerald-400/80';
                          return <span key={idx} className={`rounded-[1px] ${barColor}`} />;
                        })}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>

            {/* Active Goals & Living Context Deck */}
            <div className="cockpit-glass rounded-2xl p-3.5 flex-1 min-h-0 flex flex-col gap-2.5 overflow-hidden">
              <div className="flex items-center justify-between border-b border-[#8ABFD3]/15 pb-2 shrink-0">
                <div className="flex items-center gap-2">
                  <span className="w-1.5 h-4 rounded-sm bg-[#FD6E6E]" />
                  <h2 className="text-xs font-mono font-bold tracking-wider uppercase text-white">
                    Active Goals & Handoffs
                  </h2>
                </div>
                <button
                  type="button"
                  onClick={() => {
                    const sec = sectorFilter ?? activeSectors[0] ?? 'relie';
                    addToOmnibar(`p:${sec} `);
                    focusOmnibar();
                  }}
                  className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg bg-[#FD6E6E]/20 border border-[#FD6E6E]/40 text-[#FE8585] text-[10px] font-mono hover:bg-[#FD6E6E]/30 cursor-pointer"
                >
                  <Plus className="w-3 h-3" /> Launch
                </button>
              </div>

              <div className="flex-1 min-h-0 overflow-y-auto space-y-2 pr-1">
                {allTargets
                  .filter((t) => t.kind === 'goal' || t.kind === 'steps')
                  .slice(0, 8)
                  .map((g) => {
                    const isPinned = currentTarget?.id === g.id;
                    return (
                      <button
                        key={g.id}
                        type="button"
                        onClick={() => setPinnedId(g.id)}
                        className={`w-full text-left p-2.5 rounded-xl border transition cursor-pointer ${
                          isPinned
                            ? 'bg-[#0A3D5C]/85 border-sky-400/60'
                            : 'bg-[#001829]/60 border-[#8ABFD3]/15 hover:border-[#8ABFD3]/40'
                        }`}
                      >
                        <div className="flex items-center justify-between gap-2 text-[10px] font-mono text-[#8ABFD3] mb-1">
                          <span className="px-1.5 py-0.2 rounded bg-[#002941] border border-[#8ABFD3]/25 text-[#B6DFED]">
                            {g.project}
                          </span>
                          <span className="text-emerald-300">{g.ring === 'now' ? 'NEEDS YOU' : 'QUEUED'}</span>
                        </div>
                        <p className="text-xs font-semibold text-white line-clamp-2 leading-snug">
                          {g.title}
                        </p>
                        {g.doneWhen && (
                          <p className="text-[10.5px] text-[#8ABFD3] line-clamp-1 mt-1">
                            {g.doneWhen}
                          </p>
                        )}
                      </button>
                    );
                  })}
              </div>
            </div>
          </aside>
        )}

        {/* --------------------------------------------------------------- */}
        {/* CENTER MODULE: SPECTO+ / WINKY UNIVERSE RADAR + STEERING DECK   */}
        {/* --------------------------------------------------------------- */}
        <section
          className={`${
            hyperfocus ? 'lg:col-span-12' : 'lg:col-span-6'
          } flex flex-col items-center justify-between min-h-0 h-full gap-2.5 overflow-hidden relative`}
        >
          {/* RADAR VIEWPORT */}
          <div className="relative flex-1 min-h-0 w-full flex items-center justify-center overflow-hidden">
            <div className="relative h-full max-h-[540px] aspect-square flex items-center justify-center">
              <svg
                viewBox="-470 -440 940 880"
                className="w-full h-full overflow-visible select-none"
              >
                <defs>
                  {/* Winky-inspired soft concentric aura gradients */}
                  <radialGradient id="cockpitCoreAura" cx="50%" cy="50%" r="50%">
                    <stop offset="0%" stopColor="#38BDF8" stopOpacity="0.28" />
                    <stop offset="45%" stopColor="#0E7490" stopOpacity="0.12" />
                    <stop offset="100%" stopColor="#00121E" stopOpacity="0" />
                  </radialGradient>
                  <radialGradient id="needsYouAura" cx="50%" cy="50%" r="50%">
                    <stop offset="0%" stopColor="#FD6E6E" stopOpacity="0.16" />
                    <stop offset="70%" stopColor="#FD6E6E" stopOpacity="0.05" />
                    <stop offset="100%" stopColor="#FD6E6E" stopOpacity="0" />
                  </radialGradient>
                  <linearGradient id="sweepGrad" x1="0%" y1="0%" x2="100%" y2="100%">
                    <stop offset="0%" stopColor="#38BDF8" stopOpacity="0.22" />
                    <stop offset="50%" stopColor="#38BDF8" stopOpacity="0.04" />
                    <stop offset="100%" stopColor="#38BDF8" stopOpacity="0" />
                  </linearGradient>
                </defs>

                {/* 1. Ambient Winky Concentric Glows */}
                <circle r={RING_RADIUS.idle + 24} fill="url(#cockpitCoreAura)" />
                <circle
                  r={RING_RADIUS.now + 12}
                  fill="url(#needsYouAura)"
                  className="animate-radar-aura"
                />

                {/* 2. Specto+ Technical Outer Reticle Brackets (Left / Right / Top / Bottom) */}
                <g stroke="#38BDF8" strokeOpacity="0.38" strokeWidth="1.5" fill="none">
                  {/* Left & Right Specto+ Wing Brackets */}
                  <path d="M -425 -150 L -445 -130 L -445 130 L -425 150" />
                  <path d="M 425 -150 L 445 -130 L 445 130 L 425 150" />
                  {/* Top & Bottom Technical Callout Frames */}
                  <path d="M -160 -410 L -135 -426 L 135 -426 L 160 -410" />
                  <path d="M -180 405 L -150 424 L 150 424 L 180 405" />
                  {/* Corner Crosshairs */}
                  <path d="M -410 -360 L -385 -360 M -397 -372 L -397 -348" strokeOpacity="0.25" />
                  <path d="M 385 -360 L 410 -360 M 397 -372 L 397 -348" strokeOpacity="0.25" />
                </g>

                {/* 3. Subtle Slow Radar Sweep Wedge */}
                <g className="animate-radar-sweep">
                  <path
                    d={`M 0 0 L ${ RING_RADIUS.idle } 0 A ${ RING_RADIUS.idle } ${ RING_RADIUS.idle } 0 0 1 ${
                      Math.cos(Math.PI / 5) * RING_RADIUS.idle
                    } ${Math.sin(Math.PI / 5) * RING_RADIUS.idle} Z`}
                    fill="url(#sweepGrad)"
                  />
                </g>

                {/* 4. Concentric Orbit Rings */}
                {/* Outer Ring: Deep Space / Queued */}
                <circle
                  r={RING_RADIUS.idle}
                  fill="none"
                  stroke="#8ABFD3"
                  strokeOpacity={orbitFilter === 'now' ? 0.12 : 0.25}
                  strokeWidth="1.25"
                />
                {/* Middle Ring: Active Orbit / Running */}
                <circle
                  r={RING_RADIUS.run}
                  fill="none"
                  stroke="#38BDF8"
                  strokeOpacity={orbitFilter === 'now' ? 0.18 : 0.38}
                  strokeWidth="1.5"
                  strokeDasharray="8 6"
                />
                {/* Inner Ring: Needs You Now (Dotted High-Visibility Ring) */}
                <circle
                  r={RING_RADIUS.now}
                  fill="none"
                  stroke={needsYouQueue.length > 0 ? '#FD6E6E' : '#38BDF8'}
                  strokeOpacity="0.75"
                  strokeWidth="2.2"
                  strokeDasharray="3 9"
                  strokeLinecap="round"
                />

                {/* Orbit Labels */}
                <g className="font-mono text-[10px] uppercase tracking-widest" fill="#8ABFD3" fillOpacity="0.65">
                  <text x="-8" y={-RING_RADIUS.now - 7} textAnchor="end" fill="#FE8585">
                    NEEDS YOU ({needsYouQueue.length})
                  </text>
                  <text x="-8" y={-RING_RADIUS.run - 7} textAnchor="end" fill="#7DD3FC">
                    ACTIVE ORBIT ({runningTargets.length})
                  </text>
                  <text x="-8" y={-RING_RADIUS.idle - 7} textAnchor="end">
                    GOALS & QUEUE
                  </text>
                </g>

                {/* 5. Fixed Project Sectors & Perimeter Labels */}
                {activeSectors.map((sec, idx) => {
                  const startAngle = -90 + idx * sectorSpan;
                  const midAngle = startAngle + sectorSpan / 2;
                  const [x0, y0] = polarToCartesian(startAngle, 86);
                  const [x1, y1] = polarToCartesian(startAngle, RING_RADIUS.idle + 18);
                  const [lx, ly] = polarToCartesian(midAngle, RING_RADIUS.idle + 44);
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

                {/* 6. Tether Beam from Central Eye to Locked Blip */}
                {lockedPosition && (
                  <g>
                    <line
                      x1={0}
                      y1={0}
                      x2={lockedPosition.x}
                      y2={lockedPosition.y}
                      stroke={KIND_COLOR[lockedPosition.target.kind].hex}
                      strokeWidth="2.2"
                      strokeDasharray="6 6"
                      className="animate-tether"
                    />
                    <circle
                      cx={lockedPosition.x}
                      cy={lockedPosition.y}
                      r={lockedPosition.target.ring === 'now' ? 32 : 26}
                      fill="none"
                      stroke={KIND_COLOR[lockedPosition.target.kind].hex}
                      strokeWidth="1.75"
                      strokeOpacity="0.65"
                    />
                  </g>
                )}

                {/* 7. CENTRAL SPECTO+ IRIS / EYE CORE */}
                <g
                  onClick={() => {
                    if (needsYouQueue.length > 0) setPinnedId(needsYouQueue[0].id);
                  }}
                  className="cursor-pointer"
                >
                  {/* Outer Iris Tech Frame */}
                  <circle
                    r="76"
                    fill="#001421"
                    fillOpacity="0.92"
                    stroke="#38BDF8"
                    strokeOpacity="0.45"
                    strokeWidth="1.75"
                  />
                  <circle
                    r="64"
                    fill="none"
                    stroke={needsYouQueue.length > 0 ? '#FD6E6E' : '#38BDF8'}
                    strokeOpacity="0.65"
                    strokeWidth="2.5"
                    strokeDasharray="18 10 6 10"
                  />
                  <circle
                    r="50"
                    fill={needsYouQueue.length > 0 ? 'rgba(253, 110, 110, 0.14)' : 'rgba(56, 189, 248, 0.14)'}
                    stroke="#B6DFED"
                    strokeOpacity="0.25"
                    strokeWidth="1"
                  />

                  {/* Center Readout inside the Radar Eye */}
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
                    className="font-mono text-[22px] font-extrabold"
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

                {/* 8. RADAR BLIPS (Goals, Sessions, Approvals, Proposals, Deadlines) */}
                {positionedTargets.map(({ target, x, y, queueRank }) => {
                  const isLocked = currentTarget?.id === target.id;
                  const isUrgent = target.ring === 'now';
                  const palette = KIND_COLOR[target.kind];
                  const coreR = isUrgent ? 14 : target.ring === 'run' ? 11 : 8.5;
                  const arcR = isUrgent ? 21 : 16;

                  return (
                    <g
                      key={target.id}
                      style={{
                        transform: `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`,
                        transition: 'transform 0.55s cubic-bezier(0.22, 1, 0.36, 1)',
                      }}
                      onClick={() => {
                        setPinnedId(target.id);
                        setShowEvidence(false);
                        setHotChipIndex(-1);
                      }}
                      className="cursor-pointer group"
                    >
                      {/* Soft Aura Halo */}
                      <circle
                        r={isLocked ? coreR + 14 : coreR + 8}
                        fill={palette.glow}
                        opacity={isLocked ? 0.55 : isUrgent ? 0.35 : 0.18}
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

                      {/* Floating Label Pill */}
                      <g
                        transform={`translate(0, ${y >= 0 ? arcR + 16 : -(arcR + 14)})`}
                        className={`transition-opacity ${
                          isLocked || isUrgent ? 'opacity-100' : 'opacity-75 group-hover:opacity-100'
                        }`}
                      >
                        <rect
                          x="-78"
                          y="-10"
                          width="156"
                          height="20"
                          rx="10"
                          fill="#001829"
                          fillOpacity="0.88"
                          stroke={isLocked ? palette.hex : 'rgba(138, 191, 211, 0.3)'}
                          strokeWidth={isLocked ? '1.4' : '0.8'}
                        />
                        <text
                          textAnchor="middle"
                          dominantBaseline="central"
                          fill={isLocked ? '#FFFFFF' : '#B6DFED'}
                          className="text-[10.5px] font-semibold pointer-events-none"
                        >
                          {target.title.length > 22
                            ? `${target.title.slice(0, 21)}…`
                            : target.title}
                        </text>
                      </g>
                    </g>
                  );
                })}
              </svg>
            </div>
          </div>

          {/* =============================================================== */}
          {/* DOCKED HYPERFOCUS STEERING CONSOLE (Translucent Glass HUD)      */}
          {/* =============================================================== */}
          <div className="w-full max-w-2xl cockpit-glass rounded-2xl p-3.5 sm:p-4 shrink-0 z-20 transition-all">
            {currentTarget ? (
              <div className="space-y-2.5">
                {/* 1. Signal Header + Project + Open Desk Button */}
                <div className="flex items-center justify-between gap-2 flex-wrap">
                  <div className="flex items-center gap-2 min-w-0">
                    <span
                      className={`px-2 py-0.5 rounded-md border text-[10px] font-mono font-bold uppercase tracking-wider ${
                        KIND_COLOR[currentTarget.kind].badge
                      }`}
                    >
                      {currentTarget.signal}
                    </span>
                    <span className="px-2 py-0.5 rounded-md bg-[#001829] border border-[#8ABFD3]/25 text-[10px] font-mono text-[#B6DFED]">
                      {currentTarget.project}
                    </span>
                    <span className="text-xs font-bold text-white truncate">
                      {currentTarget.title}
                    </span>
                  </div>

                  <div className="flex items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      onClick={() => setShowEvidence((v) => !v)}
                      className="px-2 py-0.5 rounded-lg bg-[#001829]/80 border border-[#8ABFD3]/25 text-[10px] font-mono text-[#B6DFED] hover:text-white cursor-pointer"
                    >
                      <kbd className="mr-1 text-sky-300">E</kbd>
                      {showEvidence ? 'Hide evidence' : 'Evidence'}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setSnoozedIds((prev) => new Set(prev).add(currentTarget.id));
                        setPinnedId(null);
                        showToast(`Snoozed "${currentTarget.title}"`);
                      }}
                      className="px-2 py-0.5 rounded-lg bg-[#001829]/80 border border-[#8ABFD3]/25 text-[10px] font-mono text-[#B6DFED] hover:text-white cursor-pointer"
                    >
                      <kbd className="mr-1 text-sky-300">S</kbd>Later
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        if (currentTarget.sessionId) onOpenSession(currentTarget.sessionId);
                        else onFocusProject(currentTarget.project);
                      }}
                      className="px-2.5 py-0.5 rounded-lg bg-sky-500/20 border border-sky-400/40 text-[10px] font-mono font-semibold text-sky-300 hover:bg-sky-500/30 inline-flex items-center gap-1 cursor-pointer"
                    >
                      <kbd className="text-white">O</kbd>
                      <span>Open Desk</span>
                      <ArrowUpRight className="w-3 h-3" />
                    </button>
                  </div>
                </div>

                {/* 2. Diagnosis & Goal Line */}
                <div>
                  <p className="text-sm font-semibold text-white leading-snug">
                    {currentTarget.diagnosis}
                  </p>
                  {(currentTarget.goalTitle || currentTarget.doneWhen) && (
                    <p className="text-[11px] text-[#8ABFD3] mt-0.5 truncate">
                      {currentTarget.goalTitle && (
                        <>
                          Goal: <b className="text-[#B6DFED]">{currentTarget.goalTitle}</b>
                        </>
                      )}
                      {currentTarget.doneWhen && (
                        <span className="ml-2 text-[#8ABFD3]/80">
                          · Done when: {currentTarget.doneWhen}
                        </span>
                      )}
                    </p>
                  )}
                </div>

                {/* 3. One-Tap Prescription Chips (1 / 2 / 3) */}
                {currentTarget.chips.length > 0 && (
                  <div className="grid grid-cols-1 gap-1.5">
                    {currentTarget.chips.map((chip, idx) => {
                      const isHot = idx === hotChipIndex;
                      return (
                        <button
                          key={idx}
                          type="button"
                          disabled={busyAction}
                          onClick={() => chip.action()}
                          className={`w-full text-left px-3 py-1.5 rounded-xl border text-xs flex items-center gap-2.5 transition cursor-pointer disabled:opacity-50 ${
                            isHot
                              ? 'bg-[#0A3D5C] border-sky-400 text-white shadow-[0_0_15px_rgba(56,189,248,0.25)]'
                              : 'bg-[#001421]/75 border-[#8ABFD3]/20 text-[#E2F1F8] hover:border-sky-400/60 hover:bg-[#0A3D5C]/60'
                          }`}
                        >
                          <kbd className="px-1.5 py-0.2 rounded bg-[#002941] border border-[#8ABFD3]/35 font-mono text-[10px] font-bold text-sky-300 shrink-0">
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
                )}

                {/* 4. Direct Steer Input */}
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    submitDirectSteer(steerInput);
                  }}
                  className="flex items-center gap-2"
                >
                  <input
                    ref={steerInputRef}
                    value={steerInput}
                    onChange={(e) => setSteerInput(e.target.value)}
                    placeholder={`Steer ${currentTarget.project} directly, or press Tab to edit a chip…`}
                    className="flex-1 bg-[#00121E]/90 border border-[#8ABFD3]/25 rounded-xl px-3 py-1.5 text-xs text-white placeholder-[#8ABFD3]/60 focus:outline-none focus:border-sky-400"
                  />
                  <button
                    type="submit"
                    disabled={busyAction || !steerInput.trim()}
                    className="px-3 py-1.5 rounded-xl bg-[#FD6E6E] hover:bg-[#FE8585] disabled:opacity-40 text-[#00121E] font-mono text-xs font-bold inline-flex items-center gap-1.5 transition cursor-pointer shrink-0"
                  >
                    <Send className="w-3 h-3" />
                    <span>Steer</span>
                  </button>
                </form>

                {/* 5. Foldable Evidence Drawer (E) */}
                {showEvidence && (
                  <div className="pt-2 border-t border-dashed border-[#8ABFD3]/25 text-[11px] font-mono text-[#B6DFED] space-y-1 max-h-28 overflow-y-auto">
                    {currentTarget.diffStat && (
                      <div className="text-emerald-300 font-semibold">{currentTarget.diffStat}</div>
                    )}
                    {currentTarget.evidence.map((line, i) => (
                      <div key={i} className="truncate text-[#8ABFD3]">
                        • {line}
                      </div>
                    ))}
                  </div>
                )}

                {/* 6. Keyboard Hint Footer */}
                <div className="flex items-center justify-between text-[10px] font-mono text-[#8ABFD3]/75 pt-0.5">
                  <span>
                    <kbd className="text-[#B6DFED]">1–3</kbd> pick chip ·{' '}
                    <kbd className="text-[#B6DFED]">Tab</kbd> edit ·{' '}
                    <kbd className="text-[#B6DFED]">J/K</kbd> cycle targets
                  </span>
                  <span>
                    <kbd className="text-[#B6DFED]">F</kbd> hyperfocus ·{' '}
                    <kbd className="text-[#B6DFED]">C</kbd> office view
                  </span>
                </div>
              </div>
            ) : (
              <div className="py-4 text-center space-y-1">
                <p className="text-sm font-bold text-emerald-300">
                  Inner ring is clear — no agents or goals need steering right now.
                </p>
                <p className="text-xs text-[#8ABFD3]">
                  Use the Omnibar above to launch a new goal, or click &ldquo;Simulate Drift&rdquo; to test radar alerts.
                </p>
              </div>
            )}
          </div>
        </section>

        {/* --------------------------------------------------------------- */}
        {/* RIGHT TACTICAL WING: STEERING QUEUE & PRIORITIES (Hidden Focus) */}
        {/* --------------------------------------------------------------- */}
        {!hyperfocus && (
          <aside className="hidden lg:flex lg:col-span-3 flex-col gap-3 min-h-0 overflow-hidden">
            {/* Focus Integrity & Radar Queue */}
            <div className="cockpit-glass rounded-2xl p-3.5 flex-1 min-h-0 flex flex-col gap-2.5 overflow-hidden">
              <div className="flex items-center justify-between border-b border-[#8ABFD3]/15 pb-2 shrink-0">
                <div className="flex items-center gap-2">
                  <span className="w-1.5 h-4 rounded-sm bg-amber-400" />
                  <h2 className="text-xs font-mono font-bold tracking-wider uppercase text-white">
                    Steering Queue ({visibleTargets.length})
                  </h2>
                </div>
                {onExpandRightDrawer && (
                  <button
                    type="button"
                    onClick={onExpandRightDrawer}
                    className="text-[10px] font-mono text-sky-300 hover:underline cursor-pointer"
                  >
                    Full board →
                  </button>
                )}
              </div>

              <div className="flex-1 min-h-0 overflow-y-auto space-y-2 pr-1">
                {visibleTargets.map((item, i) => {
                  const isSelected = currentTarget?.id === item.id;
                  const palette = KIND_COLOR[item.kind];
                  const qRank = needsYouQueue.indexOf(item);
                  return (
                    <div
                      key={item.id}
                      onClick={() => {
                        setPinnedId(item.id);
                        setShowEvidence(false);
                      }}
                      className={`p-2.5 rounded-xl border transition cursor-pointer ${
                        isSelected
                          ? 'bg-[#0A3D5C]/90 border-sky-400 shadow-[0_0_18px_rgba(56,189,248,0.2)]'
                          : 'bg-[#001829]/65 border-[#8ABFD3]/15 hover:border-[#8ABFD3]/40'
                      }`}
                    >
                      <div className="flex items-center justify-between gap-1.5 mb-1">
                        <span
                          className={`inline-flex items-center gap-1 px-1.5 py-0.2 rounded text-[9.5px] font-mono font-bold uppercase border ${palette.badge}`}
                        >
                          {qRank >= 0 ? `#${qRank + 1} · ` : ''}
                          {item.kind.toUpperCase()}
                        </span>
                        <span className="text-[10px] font-mono text-[#8ABFD3] truncate">
                          {item.project}
                        </span>
                      </div>
                      <p className="text-xs font-semibold text-white truncate">{item.title}</p>
                      <p className="text-[11px] text-[#8ABFD3] line-clamp-2 mt-0.5 leading-snug">
                        {item.diagnosis}
                      </p>
                    </div>
                  );
                })}
              </div>
            </div>
          </aside>
        )}
      </div>

      {/* Toast Feedback Banner */}
      {statusToast && (
        <div className="fixed bottom-6 left-1/2 -translate-x-1/2 z-50 px-4 py-2 rounded-full bg-[#002941] border border-sky-400/60 text-white text-xs font-mono shadow-[0_12px_30px_rgba(0,0,0,0.65)] flex items-center gap-2 animate-pop">
          <Sparkles className="w-3.5 h-3.5 text-sky-300" />
          <span>{statusToast}</span>
        </div>
      )}
    </div>
  );
}
