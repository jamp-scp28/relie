'use client';

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  AlertTriangle,
  ArrowUpRight,
  Bot,
  Brain,
  CalendarDays,
  Check,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Clock,
  Command,
  Copy,
  FileText,
  Flag,
  HelpCircle,
  History,
  Home,
  Layers,
  Inbox,
  Lightbulb,
  Maximize2,
  MessageSquarePlus,
  Minimize2,
  PanelLeftClose,
  PanelLeftOpen,
  Pencil,
  Play,
  Plus,
  RotateCcw,
  Send,
  ShieldQuestion,
  Sparkles,
  StickyNote,
  Target,
  Trash2,
  X,
} from 'lucide-react';
import type { Session } from './nodes/DeskNode';
import type { Approval } from '../drawer/AgentQuestion';
import { updateProjectContext, type ProjectContext } from '../drawer/ProjectTag';
import { postJson, pasteImages, withPiece } from '../drawer/shared';
import GoalDialog, { type GoalDialogState, type GoalDialogResult } from './GoalDialog';
import CockpitHud from './CockpitHud';
import { dueLabel, sortTasks, today, parseStepCategory, type Task } from '@/lib/priorities';
import { renderMarkdown, plain, localFile } from '@/lib/markdown';
import FileViewer, { canView } from '../viewer/FileViewer';
import { oneOf, usePersistedState } from '@/lib/persisted';
import { chatEnter } from '@/lib/chatKeys';
import { CLAUDE_MODELS, AGY_MODELS } from '../drawer/panels/SettingsPanel';
import { useUnseen, markSeen } from '@/lib/unseen';
import { GoalSessions, unseenByGoal } from './GoalSessions';
import dynamic from 'next/dynamic';
import type { CosmicBody } from './CosmicStage';

// three.js only runs in the browser; load the 3D operations table on demand.
const OpsStage = dynamic(() => import('./OpsStage'), { ssr: false });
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

type Parked = {
  id: number;
  project: string | null;
  goal: number | null;
  session: string;
  text: string;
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
  closedAt?: string | null;
  lastEventAt?: string | null;
};

type GoalEvent = {
  id: number;
  at: string;
  kind: string;
  session: string | null;
  data: string;
};

type QuestionOption = { label: string; description?: string };
type QuestionItem = {
  question: string;
  header?: string;
  multiSelect?: boolean;
  options?: QuestionOption[];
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
  approvalItem?: Approval;
  goalObj?: Goal;
  taskObj?: Task;
  evidence: string[];
  diffStat?: string;
  meter: ('f' | 'r' | 'x' | '.')[];
  sessionId?: string;
  // Last activity (ms since epoch), so the Unsorted list can show the latest first.
  at?: number;
  proposalId?: number;
  taskId?: number;
  goalId?: number;
  stepIndex?: number;
  stepRawText?: string;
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
  onOpenBrainModal?: () => void;
  onToggleNotesModal?: () => void;
};

// Calm, deterministic starfield: few dim white/cool stars so the radar markers stay the brightest
// things on screen. Only 4 stars twinkle, slowly. No constellation lines, no glows.
const STAR_COLORS = ['#FFFFFF', '#F1F5F9', '#E0F2FE'];
const TWINKLE_STARS = new Set([5, 17, 29, 41]);
const UNIVERSE_STARS = Array.from({ length: 45 }, (_, i) => {
  const gx = ((i * 0.61803398875 + 0.13) % 1) * 96 + 2;
  const gy = ((i * 0.38196601125 + ((i * 7) % 19) * 0.05263) % 1) * 96 + 2;
  const r = i % 11 === 0 ? 1.05 : i % 4 === 0 ? 0.8 : 0.55;
  const opacity = i % 11 === 0 ? 0.42 : 0.14 + (i % 4) * 0.05;
  const color = STAR_COLORS[i % STAR_COLORS.length];
  const twinkle = TWINKLE_STARS.has(i);
  const delay = ((i * 1.7) % 9).toFixed(2);
  return { id: i, x: gx.toFixed(2), y: gy.toFixed(2), r, opacity, color, twinkle, delay };
});

const HORIZON_TICKS = Array.from({ length: 72 }, (_, i) => i * 5);

const RING_RADIUS: Record<OrbitRing, number> = {
  now: 148,
  run: 248,
  idle: 348,
};

// Radar viewBox half-extents at 1× (viewBox -420 -420 840 840, perfectly square to match aspect-square container) and deepest zoom.
const RADAR_HALF_W = 420;
const RADAR_HALF_H = 420;
const RADAR_MAX_ZOOM = 5;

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

const GOAL_STATUS_BADGE: Record<string, { label: string; cls: string; dot: string }> = {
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

const PRIORITY_META = {
  1: { label: 'P1 · High', cls: 'bg-orange-500/15 text-orange-300 border-orange-400/40', dot: 'bg-orange-400' },
  2: { label: 'P2 · Med', cls: 'bg-sky-500/15 text-sky-300 border-sky-400/40', dot: 'bg-sky-400' },
  3: { label: 'P3 · Low', cls: 'bg-white/[0.06] text-white/65 border-white/14', dot: 'bg-white/45' },
} as const;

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

async function apiCall(method: string, url: string, body?: object) {
  const res = await fetch(url, {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  return res.status === 204 ? null : res.json().catch(() => null);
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
  onSwitchToOffice,
  onOpenOmnibarModal,
  onOpenBrainModal,
  onToggleNotesModal,
}: Props) {
  const [goals, setGoals] = useState<Goal[]>([]);
  const unseen = useUnseen();
  // Per goal: chats that finished since you last opened them (the goal glows until you look).
  const goalUnseen = useMemo(() => unseenByGoal(sessions, unseen), [sessions, unseen]);
  // Per goal: count of sessions actively executing a turn right now.
  const goalRunning = useMemo(() => {
    const out: Record<number, number> = {};
    for (const s of Object.values(sessions)) {
      if (s.goalId != null && s.status === 'running') {
        out[s.goalId] = (out[s.goalId] ?? 0) + 1;
      }
    }
    return out;
  }, [sessions]);
  const hasAnyRunningSession = useMemo(
    () => Object.values(sessions).some((s) => s.status === 'running'),
    [sessions]
  );
  const [parked, setParked] = useState<Parked[]>([]);
  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [goalEvents, setGoalEvents] = useState<GoalEvent[]>([]);
  const [pinnedId, setPinnedId] = useState<string | null>(null);
  // Start on the global overview: the goal card only opens when a target is picked (click, J/K).
  const [cardDismissed, setCardDismissed] = useState(true);
  // Everything without a goal lives in one "Unsorted" bucket (the radar core); this opens its list in place.
  const [bucketOpen, setBucketOpen] = useState(false);
  // Radar camera: centre (svg units) + zoom. Wheel / +− / drag change it; 0 or Reset goes back to 1×.
  const [view, setView] = useState({ cx: 0, cy: 0, z: 1 });
  const viewRef = useRef(view);
  useEffect(() => {
    viewRef.current = view;
  }, [view]);
  const radarSvgRef = useRef<SVGSVGElement | null>(null);
  const radarStageRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{ x: number; y: number; cx: number; cy: number; moved: boolean } | null>(null);
  const suppressClickRef = useRef(false);
  const viewAnimRef = useRef<number | null>(null);
  const inPlaceRef = useRef(false);
  const [snoozedIds, setSnoozedIds] = useState<Set<string>>(new Set());
  const [handledIds, setHandledIds] = useState<Set<string>>(new Set());
  // Filters persist across remounts (opening a session desk unmounts the cockpit) and reloads.
  const [orbitFilter, setOrbitFilter] = usePersistedState<'all' | 'now' | 'run' | 'idle'>(
    'relie_cockpit_orbit',
    'all',
    oneOf('all', 'now', 'run', 'idle')
  );
  const [sectorFilter, setSectorFilter] = usePersistedState<string | null>(
    'relie_cockpit_sector',
    null,
    (v): v is string | null => v === null || typeof v === 'string'
  );
  // 3D universe (planets, moons, starfield) or the classic flat 2D radar.
  const [universe, setUniverse] = usePersistedState<boolean>(
    'relie_cockpit_universe',
    true,
    (v): v is boolean => typeof v === 'boolean'
  );
  const [leftTab, setLeftTab] = usePersistedState<'all' | 'decisions' | 'goals' | 'priorities'>(
    'relie_cockpit_tab',
    'all',
    oneOf('all', 'decisions', 'goals', 'priorities')
  );
  const [leftPanelOpen, setLeftPanelOpen] = useState(false);
  const [showClosedGoals, setShowClosedGoals] = usePersistedState('relie_cockpit_closed_goals', false, (v): v is boolean => typeof v === 'boolean');
  const [showParkedIdeas, setShowParkedIdeas] = usePersistedState('relie_cockpit_parked', false, (v): v is boolean => typeof v === 'boolean');
  const [showEvidence, setShowEvidence] = useState(false);
  const [evidenceExpanded, setEvidenceExpanded] = useState(false);
  const [evidenceCopied, setEvidenceCopied] = useState(false);
  const [viewingFile, setViewingFile] = useState<{ url: string; name: string } | null>(null);
  const evidenceRef = useRef<HTMLDivElement | null>(null);
  const [showGoalHistory, setShowGoalHistory] = useState(false);

  useEffect(() => {
    if (showEvidence && evidenceRef.current) {
      setTimeout(() => evidenceRef.current?.scrollIntoView({ behavior: 'smooth', block: 'nearest' }), 50);
    }
  }, [showEvidence]);

  const handleEvidenceClick = async (e: React.MouseEvent<HTMLDivElement>) => {
    const a = (e.target as HTMLElement).closest('a');
    if (!a) return;
    const href = a.getAttribute('href');
    if (!href) return;
    if (/^(https?:|mailto:)/i.test(href.trim())) return;

    e.preventDefault();
    const file = localFile(href);
    const name = file?.split(/[\\/]/).pop() ?? '';
    if (file && canView(name)) {
      const url = `/api/file?path=${encodeURIComponent(file)}`;
      const ok = await fetch(url, { method: 'HEAD' }).then((r) => r.ok).catch(() => false);
      if (ok) {
        setViewingFile({ url, name });
        return;
      }
    }
    try {
      await fetch('/api/open', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ target: href }),
      });
    } catch {
      window.open(href, '_blank');
    }
  };
  const [hotChipIndex, setHotChipIndex] = useState<number>(-1);
  const [steerInput, setSteerInput] = useState('');
  const [authMissing, setAuthMissing] = useState(false);
  const [statusToast, setStatusToast] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState(false);

  // Rich interactive states for Proposals, Goals, Questions, and Priorities inside the Inspector
  const [editingProposalId, setEditingProposalId] = useState<number | null>(null);
  const [proposalDetails, setProposalDetails] = useState<Record<number, string>>({});
  const [proposalEngines, setProposalEngines] = useState<Record<number, Engine>>({});
  const [expandedProposals, setExpandedProposals] = useState<Record<number, boolean>>({});
  const [goalDialog, setGoalDialog] = useState<GoalDialogState | null>(null);
  const [goalDialogBusy, setGoalDialogBusy] = useState(false);
  const [goalDialogError, setGoalDialogError] = useState<string | null>(null);
  const [newGoalChatText, setNewGoalChatText] = useState<string | null>(null);
  // "New chat for goal" agent + model: '' = same as the goal's last chat, else "<engine>|<model id>".
  const [newGoalChatAgent, setNewGoalChatAgent] = useState<string>('');
  const [reopenReason, setReopenReason] = useState<{ goalId: number; reason: string } | null>(null);

  // Interactive AskUserQuestion state inside Inspector
  const [questionPicked, setQuestionPicked] = useState<Record<string, string[]>>({});
  const [questionTyped, setQuestionTyped] = useState<Record<string, string>>({});

  // Quick Add Priority form state inside Left Matrix Panel
  const [newTaskTitle, setNewTaskTitle] = useState('');
  const [newTaskDue, setNewTaskDue] = useState('');
  const [newTaskPriority, setNewTaskPriority] = useState<1 | 2 | 3>(2);
  const [taskCustomEngine, setTaskCustomEngine] = useState<Engine>(engine);

  const steerInputRef = useRef<HTMLInputElement | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    setTaskCustomEngine(engine);
  }, [engine]);

  const showToast = useCallback((msg: string) => {
    setStatusToast(msg);
    if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    toastTimerRef.current = setTimeout(() => setStatusToast(null), 2800);
  }, []);

  // Fetch live goals, parked ideas, proposals, and tasks whenever version changes
  const fetchRadarData = useCallback(() => {
    fetch('/api/goals')
      .then((r) => {
        if (r.status === 401 || r.status === 403) {
          setAuthMissing(true);
          return { goals: [], parked: [] };
        }
        setAuthMissing(false);
        return r.json();
      })
      .then((d) => {
        setGoals(d.goals ?? []);
        setParked(d.parked ?? []);
      })
      .catch(() => {});
    fetch('/api/proposals')
      .then((r) => (r.ok ? r.json() : { proposals: [] }))
      .then((d) => setProposals(d.proposals ?? []))
      .catch(() => {});
    fetch('/api/tasks')
      .then((r) => (r.ok ? r.json() : { tasks: [] }))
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

  // Build canonical list of active projects for radar sectors from real Rust API data only (case-insensitive dedup)
  const activeSectors = useMemo(() => {
    const map = new Map<string, string>();
    for (const p of allProjectsList) {
      if (!archivedSet.has(p.toLowerCase()) && p.toLowerCase() !== 'general') {
        const k = p.toLowerCase();
        if (!map.has(k)) map.set(k, p);
      }
    }
    for (const g of goals) {
      if (g.project && !archivedSet.has(g.project.toLowerCase()) && g.project.toLowerCase() !== 'general') {
        const k = g.project.toLowerCase();
        if (!map.has(k)) map.set(k, g.project);
      }
    }
    for (const p of proposals) {
      if (p.project && !archivedSet.has(p.project.toLowerCase()) && p.project.toLowerCase() !== 'general') {
        const k = p.project.toLowerCase();
        if (!map.has(k)) map.set(k, p.project);
      }
    }
    for (const t of tasks) {
      if (!t.doneAt && t.project && !archivedSet.has(t.project.toLowerCase()) && t.project.toLowerCase() !== 'general') {
        const k = t.project.toLowerCase();
        if (!map.has(k)) map.set(k, t.project);
      }
    }
    for (const s of Object.values(sessions)) {
      if (s.project && !archivedSet.has(s.project.toLowerCase()) && s.project.toLowerCase() !== 'general') {
        const k = s.project.toLowerCase();
        if (!map.has(k)) map.set(k, s.project);
      }
    }
    return Array.from(map.values());
  }, [allProjectsList, archivedSet, goals, proposals, tasks, sessions]);

  const matchSector = useCallback(
    (rawProject?: string | null, fallbackTitle?: string): string => {
      if (rawProject) {
        const found = activeSectors.find((s) => s.toLowerCase() === rawProject.toLowerCase());
        if (found) return found;
        if (!archivedSet.has(rawProject.toLowerCase())) return rawProject;
      }
      if (fallbackTitle) {
        const lower = fallbackTitle.toLowerCase();
        for (const s of activeSectors) {
          if (lower.includes(s.toLowerCase())) return s;
        }
      }
      return activeSectors[0] ?? 'General';
    },
    [activeSectors, archivedSet]
  );

  const markHandled = useCallback(
    (id: string, message: string) => {
      setHandledIds((prev) => new Set(prev).add(id));
      setPinnedId(null);
      setShowEvidence(false);
      setEvidenceExpanded(false);
      setShowGoalHistory(false);
      setHotChipIndex(-1);
      setSteerInput('');
      setNewGoalChatText(null);
      showToast(message);
      fetchRadarData();
      onRefreshProjects();
    },
    [showToast, fetchRadarData, onRefreshProjects]
  );

  // Approving a step/gate or starting a goal chat launches the agent in the background: the panel stays
  // where it is (pinned, same goal) and only its contents refresh. No jump to the session, no queue advance.
  const afterAction = useCallback(
    (id: string, message: string) => {
      setPinnedId(id);
      setHotChipIndex(-1);
      setNewGoalChatText(null);
      showToast(message);
      fetchRadarData();
      onRefreshProjects();
    },
    [showToast, fetchRadarData, onRefreshProjects]
  );

  // Construct unified RadarTargets from live Relie state with full decision & status objects attached
  const allTargets = useMemo<RadarTarget[]>(() => {
    const out: RadarTarget[] = [];
    const nowDate = today();
    // A session started inside an open goal belongs to that goal, not to Unsorted.
    // A goal not in the list yet (created a moment ago, goals refetch still in flight) counts as open, so its
    // chat doesn't flash as a circle of its own; only a goal known to be closed (or a group) lets go of its items.
    const openGoalOf = (id?: number | null): number | undefined => {
      if (id == null) return undefined;
      const g = goals.find((x) => x.id === id);
      if (!g) return id;
      return g.kind !== 'group' && g.status !== 'done' && g.status !== 'dropped' ? id : undefined;
    };
    const isGoalWorking = (g?: Goal): boolean =>
      !!g &&
      (g.status === 'working' ||
        g.liveSessions > 0 ||
        Object.values(sessions).some((s) => s.goalId === g.id && s.status === 'running'));

    // 1. Active Approvals (AskUserQuestion or Tool Permissions) -> Inner Ring ('now')
    for (const a of approvals) {
      const targetId = `approval-${a.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const sess = sessions[a.session];
      const proj = matchSector(sess?.project, sess?.title);
      if (a.tool === 'AskUserQuestion') {
        const questions = (Array.isArray(a.input.questions) ? a.input.questions : []) as QuestionItem[];
        const firstQ = questions[0];
        const opts = firstQ?.options ?? [];
        out.push({
          id: targetId,
          title: sess?.title || 'Agent Question',
          project: proj,
          ring: 'now',
          kind: 'ask',
          signal: 'AGENT ASKS · DECISION',
          diagnosis: firstQ?.question || 'An agent is waiting on your answer to continue.',
          goalTitle: sess?.title || `Session ${a.session}`,
          doneWhen: 'Select an option or type a custom answer below',
          meter: ['f', 'f', 'f', '.', '.'],
          sessionId: a.session,
          goalId: openGoalOf(sess?.goalId),
          approvalItem: a,
          evidence: [
            `Session: ${sess?.title ?? a.session}`,
            ...(logs[a.session]?.slice(-4) ?? ['Waiting for user response']),
          ],
          chips: opts.slice(0, 4).map((o) => ({
            label: o.label,
            source: 'option',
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
          a.input.command ?? a.input.file_path ?? a.input.path ?? JSON.stringify(a.input).slice(0, 160)
        );
        out.push({
          id: targetId,
          title: sess?.title || `Approve ${a.tool}`,
          project: proj,
          ring: 'now',
          kind: 'ask',
          signal: `PERMISSION · ${a.tool.toUpperCase()}`,
          diagnosis: `Wants to execute: ${cmdOrPath.slice(0, 120)}`,
          goalTitle: sess?.title || a.session,
          doneWhen: 'Approve or deny tool permission',
          meter: ['f', 'f', 'r', '.', '.'],
          sessionId: a.session,
          goalId: openGoalOf(sess?.goalId),
          approvalItem: a,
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
              label: `Deny ${a.tool} and instruct agent to use a safer approach`,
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
              label: 'Open session transcript',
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
      // A goal's failed chat shows inside its goal card (GoalSessions), not as a separate ring blip.
      // A closed goal has no card, so its chats fall through instead of vanishing.
      if (openGoalOf(s.goalId) != null) continue;
      const targetId = `err-${s.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(s.project, s.title);
      const recentLogs = logs[s.id]?.slice(-4) ?? [];
      out.push({
        id: targetId,
        title: s.title || 'Failed Session',
        project: proj,
        ring: 'now',
        kind: 'drift',
        signal: 'DRIFT · SESSION ERROR',
        diagnosis: plain(s.last || recentLogs.at(-1) || 'Turn halted with an error.'),
        goalTitle: s.title,
        doneWhen: 'Inspect error and steer recovery',
        meter: ['f', 'f', 'r', 'x', 'x'],
        sessionId: s.id,
        at: Date.parse(s.updatedAt) || undefined,
        evidence: recentLogs.length > 0 ? recentLogs : [s.last || 'Session reported error status'],
        chips: [
          {
            label: 'Diagnose last error and state recovery plan before editing files',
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
            label: 'Open full session transcript',
            source: 'inspect',
            action: () => onOpenSession(s.id),
          },
        ],
      });
    }

    // 3. Open Proposals (<next-steps>, Gates, Reviews, Done) grouped by Goal or Session -> Inner/Middle Ring
    const proposalsByGroup = new Map<string, Proposal[]>();
    for (const p of proposals) {
      const openGoal = openGoalOf(p.goal);
      if (openGoal == null && p.project && archivedSet.has(p.project.toLowerCase())) continue;
      const key = openGoal != null ? `goal-${openGoal}` : p.group ? `group-${p.group}` : `sess-${p.session || p.id}`;
      const list = proposalsByGroup.get(key) ?? [];
      list.push(p);
      proposalsByGroup.set(key, list);
    }

    for (const [groupKey, groupProps] of proposalsByGroup.entries()) {
      // A goal's steps share the goal's own id, so the panel stays the same goal when its last step is approved.
      const targetId = groupKey.startsWith('goal-') ? groupKey : `prop-${groupKey}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const first = groupProps[0];
      const hasGate = groupProps.some((p) => p.kind === 'gate');
      const hasDone = groupProps.some((p) => p.kind === 'done');
      const hasReview = groupProps.some((p) => p.kind === 'review');
      const openGoal = openGoalOf(first.goal);
      const linkedGoal = openGoal != null ? goals.find((g) => g.id === openGoal) : undefined;
      const goalWorking = isGoalWorking(linkedGoal);
      const proj = matchSector(linkedGoal?.project ?? first.project, linkedGoal?.title || first.title || first.text);
      out.push({
        id: targetId,
        title:
          linkedGoal?.title ||
          first.goalTitle ||
          first.groupTitle ||
          first.title ||
          plain(first.text).slice(0, 52),
        project: proj,
        ring: goalWorking ? 'run' : 'now',
        kind: goalWorking ? 'running' : hasGate ? 'gate' : 'steps',
        signal: goalWorking
          ? `GOAL · WORKING · ${groupProps.length} STEP${groupProps.length > 1 ? 'S' : ''} READY`
          : hasGate
            ? 'GATE · APPROVAL REQUIRED'
            : hasDone
              ? 'GOAL MET · READY TO CLOSE'
              : hasReview
                ? 'CHAIN REVIEW · DEPTH CAP'
                : `${groupProps.length} NEXT STEP${groupProps.length > 1 ? 'S' : ''} READY`,
        diagnosis: plain(first.text),
        goalTitle: linkedGoal?.title || first.goalTitle || `Proposed in ${proj}`,
        goalStatus: goalWorking ? 'working' : linkedGoal?.status,
        doneWhen: linkedGoal?.doneWhen || 'Choose a proposed step below to launch an autonomous agent',
        nonGoals: linkedGoal?.nonGoals,
        depthInfo: linkedGoal ? `Chain ${Math.min(linkedGoal.depth + 1, linkedGoal.maxDepth)}/${linkedGoal.maxDepth}` : undefined,
        meter: ['f', 'f', 'f', 'f', '.'],
        sessionId: first.session,
        proposalId: first.id,
        goalId: linkedGoal?.id,
        goalObj: linkedGoal,
        proposalsList: groupProps,
        evidence: [
          ...(linkedGoal?.doneWhen ? [`**Done when**: ${linkedGoal.doneWhen}`] : []),
          ...groupProps.map((p, i) => `**${p.kind === 'gate' ? 'GATE' : p.kind === 'done' ? 'DONE' : `Step ${i + 1}`}**: ${p.text}`),
        ],
        chips: groupProps.slice(0, 3).map((p) => ({
          label: plain(p.text),
          source: p.kind === 'gate' ? 'gate' : p.kind === 'done' ? 'goal done' : 'next-steps',
          action: async () => {
            setBusyAction(true);
            try {
              const chosenEngine = proposalEngines[p.id] ?? (p.engine === 'agy' ? 'agy' : engine);
              const customDetails = proposalDetails[p.id]?.trim();
              const res = await fetch(`/api/proposals/${p.id}/approve`, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                  details: customDetails || undefined,
                  engine: chosenEngine,
                }),
              });
              if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
              afterAction(targetId, `Approved & launched (${chosenEngine}): ${plain(p.text).slice(0, 42)}…`);
            } finally {
              setBusyAction(false);
            }
          },
        })),
      });
    }

    // 4. Active Goals (from /api/goals — open, working, waiting, blocked, reopened)
    for (const g of goals) {
      if (g.kind === 'group') continue;
      if (g.status === 'done' || g.status === 'dropped') continue;
      // Avoid duplicating if already represented by a proposal group for this goal
      if (proposalsByGroup.has(`goal-${g.id}`)) continue;
      const targetId = `goal-${g.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(g.project, g.title);
      const isWorking = isGoalWorking(g);
      const isBlockedOrWaiting =
        g.status === 'blocked' || g.status === 'waiting' || g.status === 'reopened' || (g.gates ?? 0) > 0;
      const ring: OrbitRing = isWorking ? 'run' : isBlockedOrWaiting ? 'now' : 'idle';
      const gSessions = Object.values(sessions).filter((s) => s.goalId === g.id);
      const latestSess = [...gSessions].sort(
        (a, b) => (Date.parse(b.updatedAt) || 0) - (Date.parse(a.updatedAt) || 0)
      )[0];
      const sessLogs = latestSess ? logs[latestSess.id] : undefined;
      const gProps = proposals.filter((p) => openGoalOf(p.goal) === g.id);

      out.push({
        id: targetId,
        title: g.title,
        project: proj,
        ring,
        kind: isWorking ? 'running' : isBlockedOrWaiting ? 'ask' : 'goal',
        signal: `GOAL · ${(isWorking ? 'working' : g.status).toUpperCase()} · ${g.sessions} SESS`,
        diagnosis: g.doneWhen || 'Active goal tracked in Relie.',
        goalTitle: g.title,
        goalStatus: isWorking ? 'working' : g.status,
        doneWhen: g.doneWhen || 'Goal criteria satisfied',
        nonGoals: g.nonGoals || undefined,
        depthInfo: `Chain ${g.sessions > 0 ? Math.min(g.depth + 1, g.maxDepth) : 0}/${g.maxDepth}${
          g.reopenCount ? ` · ↺${g.reopenCount}` : ''
        }`,
        meter: isWorking ? ['f', 'f', 'f', '.', '.'] : ['f', 'f', '.', '.', '.'],
        goalId: g.id,
        goalObj: g,
        evidence: [
          `**Goal #${g.id} [${(isWorking ? 'working' : g.status).toUpperCase()}]**: ${g.title}`,
          `**Done when**: ${g.doneWhen || 'not specified'}`,
          ...(g.nonGoals ? [`**Out of scope**: ${g.nonGoals}`] : []),
          `**Sessions**: ${g.sessions} total · ${g.liveSessions} running · Depth ${g.depth}/${g.maxDepth}${
            g.reopenCount ? ` · Reopened ${g.reopenCount}x` : ''
          }`,
          ...(latestSess?.last ? [`**Latest Chat** (${latestSess.title}):\n\n${latestSess.last}`] : []),
          ...(gProps.length > 0
            ? gProps.map(
                (p, i) =>
                  `**${p.kind === 'gate' ? 'Gate' : p.kind === 'done' ? 'Done proposed' : `Step ${i + 1}`}**: ${p.text}`
              )
            : []),
          ...(sessLogs && sessLogs.length > 0 ? sessLogs.slice(-3).map((l) => `\`${l}\``) : []),
        ],
        chips: [
          {
            label: `Start next agent chat toward "${g.title.slice(0, 46)}"`,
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
                afterAction(targetId, `Started agent on Goal #${g.id}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: 'Edit goal criteria (Done when / Out of scope)',
            source: 'edit',
            action: () =>
              setGoalDialog({
                mode: 'edit',
                goalId: g.id,
                title: g.title,
                doneWhen: g.doneWhen ?? '',
                nonGoals: g.nonGoals ?? '',
                project: g.project,
              }),
          },
          {
            label: 'Close or mark goal done',
            source: 'close',
            action: () =>
              setGoalDialog({
                mode: 'close',
                goalId: g.id,
                title: g.title,
                doneWhen: g.doneWhen,
                openSteps: g.openProposals ?? 0,
                project: g.project,
              }),
          },
        ],
      });
    }

    // 5. Urgent / Pending Priorities (Deadlines & P1–P3 tasks)
    const sortedPendingTasks = sortTasks(
      tasks.filter((t) => !t.doneAt && !(t.project && archivedSet.has(t.project.toLowerCase()))),
      nowDate
    );
    for (const t of sortedPendingTasks) {
      const targetId = `task-${t.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const isUrgent = (t.due && t.due <= nowDate) || t.priority === 1;
      const proj = matchSector(t.project, t.title);
      const linkedSess = t.sessionId ? sessions[t.sessionId] : undefined;
      const isWorking = linkedSess?.status === 'running';
      out.push({
        id: targetId,
        title: t.title,
        project: proj,
        ring: isWorking ? 'run' : isUrgent ? 'now' : 'idle',
        kind: isWorking ? 'running' : isUrgent ? 'deadline' : 'idle',
        signal:
          t.due && t.due < nowDate
            ? `OVERDUE · ${t.due}`
            : t.due === nowDate
              ? `DUE TODAY${t.dueTime ? ` · ${t.dueTime}` : ''}`
              : `PRIORITY P${t.priority}${t.due ? ` · ${t.due}` : ''}`,
        diagnosis: `${t.title}${t.due ? ` — due ${t.due}${t.dueTime ? ` at ${t.dueTime}` : ''}` : ''}`,
        goalTitle: `Priority P${t.priority} in ${proj}`,
        doneWhen: 'Task completed and marked done in Priorities',
        meter: isUrgent ? ['f', 'f', 'r', '.', '.'] : ['f', 'f', '.', '.', '.'],
        taskId: t.id,
        taskObj: t,
        sessionId: t.sessionId ?? undefined,
        evidence: [
          `Priority: P${t.priority} (${PRIORITY_META[t.priority].label})`,
          `Due: ${t.due ?? 'no deadline'}${t.dueTime ? ` at ${t.dueTime}` : ''}`,
          ...(linkedSess ? [`Linked Agent: ${linkedSess.title} (${linkedSess.status})`] : []),
        ],
        chips: [
          {
            label: `Hire agent to work on "${t.title.slice(0, 50)}"`,
            source: 'autopilot',
            action: async () => {
              setBusyAction(true);
              try {
                const sid = await actions.create(
                  `p:${proj} Work on this pending priority: "${t.title}"${t.due ? ` (due ${t.due})` : ''}.`
                );
                await apiCall('PATCH', `/api/tasks/${t.id}`, { sessionId: sid });
                markHandled(targetId, `Hired agent for ${t.title}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: 'Mark priority done',
            source: 'priorities',
            action: async () => {
              setBusyAction(true);
              try {
                await apiCall('PATCH', `/api/tasks/${t.id}`, { done: true });
                markHandled(targetId, `Completed: ${t.title}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
          {
            label: `Cycle Priority (currently P${t.priority})`,
            source: 'priority',
            action: async () => {
              const nextP = ((t.priority % 3) + 1) as 1 | 2 | 3;
              await apiCall('PATCH', `/api/tasks/${t.id}`, { priority: nextP });
              fetchRadarData();
              showToast(`Updated priority to P${nextP}`);
            },
          },
        ],
      });
    }

    // 6. Running Agent Sessions -> Middle Ring ('run' / 'running')
    for (const s of Object.values(sessions)) {
      if (s.status !== 'running') continue;
      // A goal's running chat shows under its goal (the goal blip is on the run ring and lists its sessions).
      if (openGoalOf(s.goalId) != null) continue;
      const targetId = `run-${s.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(s.project, s.title);
      const recentLogs = logs[s.id]?.slice(-5) ?? [];
      out.push({
        id: targetId,
        title: s.title || 'Active Agent',
        project: proj,
        ring: 'run',
        kind: 'running',
        signal: `WORKING · ${s.engine.toUpperCase()}`,
        diagnosis: plain(recentLogs.at(-1) || s.last || 'Agent is actively executing tools in this turn.'),
        goalTitle: `Active Session in ${proj}`,
        doneWhen: 'Current autonomous turn finishes',
        meter: ['f', 'f', 'f', 'f', '.'],
        sessionId: s.id,
        at: Date.parse(s.updatedAt) || undefined,
        evidence: recentLogs.length > 0 ? recentLogs : ['Agent turn in progress…'],
        chips: [
          {
            label: 'Open live session transcript modal',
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

    // 6b. Idle chats without a goal (e.g. started from the omnibar with only a project).
    // Freshly finished chats stay on the NOW ring with an unseen indicator until opened;
    // once viewed with no pending steps, they retire gracefully into Unsorted.
    for (const s of Object.values(sessions)) {
      if (s.status !== 'idle') continue;
      if (openGoalOf(s.goalId) != null) continue;
      const targetId = `idle-${s.id}`;
      if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
      const proj = matchSector(s.project, s.title);
      const recentLogs = logs[s.id]?.slice(-4) ?? [];
      const isUnseen = s.id in unseen;
      out.push({
        id: targetId,
        title: s.title || 'Agent chat',
        project: proj,
        ring: isUnseen ? 'now' : 'idle',
        kind: isUnseen ? 'running' : 'idle',
        signal: isUnseen ? `CHAT · JUST FINISHED · ${s.engine.toUpperCase()}` : `CHAT · IDLE · ${s.engine.toUpperCase()}`,
        diagnosis: plain(s.last || recentLogs.at(-1) || 'Turn finished; waiting for your next message.'),
        goalTitle: `Chat in ${proj}`,
        doneWhen: 'Read the reply, then continue or close the chat',
        meter: ['f', 'f', 'f', 'f', 'f'],
        sessionId: s.id,
        at: Date.parse(s.updatedAt) || undefined,
        evidence: recentLogs.length > 0 ? recentLogs : [s.last || 'No output yet'],
        chips: [
          {
            label: 'Open the chat transcript',
            source: 'inspect',
            action: () => {
              markSeen(s.id);
              onOpenSession(s.id);
            },
          },
          {
            label: 'Close this chat',
            source: 'control',
            action: async () => {
              setBusyAction(true);
              try {
                await actions.close(s.id);
                markHandled(targetId, `Closed ${s.title || 'chat'}`);
              } finally {
                setBusyAction(false);
              }
            },
          },
        ],
      });
    }

    // 7. Project Living Context Next Steps (next/<Project>.md) -> Outer Ring ('idle' / 'goal')
    for (const proj of activeSectors) {
      const ctxKey = Object.keys(projectContexts).find((k) => k.toLowerCase() === proj.toLowerCase());
      const ctx = ctxKey ? projectContexts[ctxKey] : undefined;
      const openSteps = (ctx?.next ?? []).filter((st) => !st.done);
      for (const step of openSteps.slice(0, 3)) {
        const targetId = `ctx-${proj}-${step.index}`;
        if (handledIds.has(targetId) || snoozedIds.has(targetId)) continue;
        const parsed = parseStepCategory(step.text);
        out.push({
          id: targetId,
          title: parsed.cleanText.slice(0, 60),
          project: proj,
          ring: 'idle',
          kind: 'goal',
          signal: `${parsed.label ? `${parsed.label.toUpperCase()} · ` : ''}NEXT/${proj.toUpperCase()}.MD`,
          diagnosis: parsed.cleanText,
          goalTitle: `Living Context (next/${proj}.md)`,
          doneWhen: ctx?.lastDone
            ? `Last done: ${ctx.lastDone.split('\n')[0]}`
            : `Step checked off in next/${proj}.md`,
          meter: ['f', 'f', '.', '.', '.'],
          stepIndex: step.index,
          stepRawText: step.text,
          evidence: [
            `File: next/${proj}.md`,
            `Step: ${step.text}`,
            ...(ctx?.lastDone ? [`Last done: ${ctx.lastDone}`] : []),
          ],
          chips: [
            {
              label: `Hire agent to execute: "${parsed.cleanText.slice(0, 52)}"`,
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
              label: `Open ${proj} project desk`,
              source: 'desk',
              action: () => onFocusProject(proj),
            },
          ],
        });
      }
    }

    // A chat inside an open goal that asks something (question or permission) is that goal asking: the ask
    // rides on the goal's own circle instead of becoming a second circle named after the chat.
    const merged: RadarTarget[] = [];
    for (const t of out) {
      if (!t.approvalItem || t.goalId == null) {
        merged.push(t);
        continue;
      }
      const host = out.find((h) => h.id === `goal-${t.goalId}`);
      if (!host) {
        merged.push(t);
        continue;
      }
      if (!host.approvalItem) {
        host.approvalItem = t.approvalItem;
        host.sessionId = t.sessionId;
        host.ring = 'now';
        host.kind = 'ask';
        host.signal = `GOAL · ${t.signal}`;
        host.diagnosis = t.diagnosis;
        host.evidence = [...t.evidence, ...host.evidence];
      }
    }
    return merged;
  }, [
    afterAction,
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
    fetchRadarData,
    proposalDetails,
    proposalEngines,
    unseen,
  ]);

  // Filter targets by sector & orbit filter. "Other" is the ops table's catch-all zone for items whose
  // project isn't an active sector (General, archived, none): unless a real project is named Other, it
  // matches exactly those items.
  const visibleTargets = useMemo(() => {
    const known = new Set(activeSectors.map((s) => s.toLowerCase()));
    const f = sectorFilter?.toLowerCase() ?? null;
    const catchAll = f === 'other' && !known.has('other');
    return allTargets.filter((t) => {
      if (f) {
        const p = (t.project ?? '').toLowerCase();
        if (catchAll ? known.has(p) : p !== f) return false;
      }
      if (orbitFilter !== 'all' && t.ring !== orbitFilter) return false;
      return true;
    });
  }, [allTargets, activeSectors, sectorFilter, orbitFilter]);

  const needsYouQueue = useMemo(() => {
    return visibleTargets
      .filter((t) => t.ring === 'now')
      .sort((a, b) => KIND_PRIORITY[a.kind] - KIND_PRIORITY[b.kind]);
  }, [visibleTargets]);

  const runningTargets = useMemo(
    () => visibleTargets.filter((t) => t.ring === 'run'),
    [visibleTargets]
  );

  // The rings carry goals, active running sessions, items that need attention ('now'), and freshly finished chats.
  // Only already-viewed idle items without a goal retire into the Unsorted core bucket.
  const ringTargets = useMemo(
    () =>
      visibleTargets.filter(
        (t) =>
          t.goalId != null ||
          t.ring === 'run' ||
          t.ring === 'now' ||
          (t.sessionId != null && t.sessionId in unseen)
      ),
    [visibleTargets, unseen]
  );
  // Unsorted shows items not displayed on the rings; latest first.
  const bucketTargets = useMemo(() => {
    const when = (t: RadarTarget) =>
      t.at ?? (t.sessionId ? Date.parse(sessions[t.sessionId]?.updatedAt ?? '') || 0 : 0);
    const ringIds = new Set(ringTargets.map((r) => r.id));
    return visibleTargets
      .filter((t) => !ringIds.has(t.id))
      .sort((a, b) => when(b) - when(a) || KIND_PRIORITY[a.kind] - KIND_PRIORITY[b.kind]);
  }, [visibleTargets, ringTargets, sessions]);

  // Quick close from the Unsorted list: closes the chat behind a row (running chats are stopped first).
  const closeBucketSession = useCallback(
    async (t: RadarTarget) => {
      if (!t.sessionId) return;
      setBusyAction(true);
      try {
        if (sessions[t.sessionId]?.status === 'running') await actions.stop(t.sessionId);
        await actions.close(t.sessionId);
        markHandled(t.id, `Closed ${t.title}`);
      } catch {
        showToast(`Couldn't close ${t.title}`);
      } finally {
        setBusyAction(false);
      }
    },
    [sessions, actions, markHandled, showToast]
  );
  const ringQueue = useMemo(
    () => ringTargets.filter((t) => t.ring === 'now').sort((a, b) => KIND_PRIORITY[a.kind] - KIND_PRIORITY[b.kind]),
    [ringTargets]
  );
  const bucketUrgent = useMemo(() => bucketTargets.filter((t) => t.ring === 'now').length, [bucketTargets]);

  // Filtered list for the Left Mission & Goals Matrix Panel
  const matrixTargets = useMemo(() => {
    return visibleTargets.filter((t) => {
      if (leftTab === 'decisions') {
        return t.ring === 'now' || !!t.approvalItem || (t.proposalsList && t.proposalsList.length > 0);
      }
      if (leftTab === 'goals') {
        return !!t.goalObj || t.goalId != null;
      }
      if (leftTab === 'priorities') {
        return !!t.taskObj || t.stepIndex !== undefined;
      }
      return true;
    });
  }, [visibleTargets, leftTab]);

  // Closed goals for the "Closed Goals" collapsible section
  const closedGoalsList = useMemo(
    () =>
      goals.filter(
        (g) =>
          g.kind !== 'group' &&
          (g.status === 'done' || g.status === 'dropped') &&
          (!g.project || !archivedSet.has(g.project.toLowerCase())) &&
          (!sectorFilter || (g.project ?? '').toLowerCase() === sectorFilter.toLowerCase())
      ),
    [goals, archivedSet, sectorFilter]
  );

  // Status breakdown counts across all active goals & tasks
  const statusTelemetry = useMemo(() => {
    const activeGoals = goals.filter(
      (g) => g.kind !== 'group' && g.status !== 'done' && g.status !== 'dropped'
    );
    return {
      waiting: activeGoals.filter((g) => g.status === 'waiting').length + approvals.length,
      blocked: activeGoals.filter((g) => g.status === 'blocked').length,
      reopened: activeGoals.filter((g) => g.status === 'reopened').length,
      working:
        activeGoals.filter((g) => g.status === 'working').length +
        Object.values(sessions).filter((s) => s.status === 'running').length,
      open: activeGoals.filter((g) => g.status === 'open').length,
      gates: proposals.filter((p) => p.kind === 'gate').length,
      steps: proposals.length,
      priorities: tasks.filter((t) => !t.doneAt).length,
      parked: parked.length,
    };
  }, [goals, approvals.length, sessions, proposals, tasks, parked.length]);

  // Currently locked target
  const currentTarget = useMemo<RadarTarget | null>(() => {
    if (pinnedId) {
      const found = visibleTargets.find((t) => t.id === pinnedId) ?? allTargets.find((t) => t.id === pinnedId);
      if (found) return found;
      // The pinned item is gone (its last step was approved/skipped): back to the overview, not a jump to another item.
      return null;
    }
    if (cardDismissed) return null;
    return needsYouQueue[0] ?? runningTargets[0] ?? visibleTargets[0] ?? null;
  }, [pinnedId, cardDismissed, visibleTargets, allTargets, needsYouQueue, runningTargets]);

  // Reset question selections when currentTarget changes
  useEffect(() => {
    setQuestionPicked({});
    setQuestionTyped({});
    setNewGoalChatText(null);
  }, [currentTarget?.id]);

  // Load goal events when currentTarget has a goalId
  useEffect(() => {
    const gid = currentTarget?.goalId ?? currentTarget?.goalObj?.id;
    if (!gid) {
      setGoalEvents([]);
      return;
    }
    fetch(`/api/goals/${gid}/events`)
      .then((r) => r.json())
      .then((d) => setGoalEvents(Array.isArray(d.events) ? d.events.slice(-10) : []))
      .catch(() => setGoalEvents([]));
  }, [currentTarget?.goalId, currentTarget?.goalObj?.id, version]);

  // Compute spatial coordinates for each target with sub-ring radial staggering so high-volume goals never collide!
  const positionedTargets = useMemo(() => {
    const sectorSpan = 360 / Math.max(1, activeSectors.length);
    return ringTargets.map((t) => {
      const secIdx = Math.max(
        0,
        activeSectors.findIndex((s) => s.toLowerCase() === t.project.toLowerCase())
      );
      const matesInRingAndSector = ringTargets.filter(
        (x) => x.project.toLowerCase() === t.project.toLowerCase() && x.ring === t.ring
      );
      const slotIdx = matesInRingAndSector.indexOf(t);
      const count = Math.max(1, matesInRingAndSector.length);
      const pad = Math.min(10, sectorSpan * 0.12);
      const usableSpan = Math.max(14, sectorSpan - pad * 2);
      const angle = -90 + secIdx * sectorSpan + pad + usableSpan * ((slotIdx + 0.5) / count);

      // Stagger radius across 3 sub-tracks when a sector+ring has multiple targets so pills never overlap
      const baseRadius = RING_RADIUS[t.ring];
      const radialOffset = count <= 1 ? 0 : ((slotIdx % 3) - 1) * 24;
      const radius = baseRadius + radialOffset;

      const [x, y] = polarToCartesian(angle, radius);
      const queueRank = ringQueue.indexOf(t);
      return {
        target: t,
        angle,
        radius,
        x,
        y,
        queueRank: queueRank >= 0 ? queueRank + 1 : null,
      };
    });
  }, [ringTargets, activeSectors, ringQueue]);

  // The ops table always gets every sector's goals (only the orbit filter applies): it does the sector focus
  // itself (camera glide + fading the other zones). Feeding it the sector-filtered list made the other zones
  // empty out on focus, reflowed the grid under the camera, and left the synthetic "Other" zone with nothing.
  const opsRingTargets = useMemo(
    () =>
      allTargets.filter(
        (t) =>
          (orbitFilter === 'all' || t.ring === orbitFilter) &&
          (t.goalId != null ||
            t.ring === 'run' ||
            t.ring === 'now' ||
            (t.sessionId != null && t.sessionId in unseen))
      ),
    [allTargets, orbitFilter, unseen]
  );

  // The same layout as 3D planets: same angles / orbits, with each goal's sessions as moons.
  const cosmicBodies = useMemo<CosmicBody[]>(() => {
    if (!universe) return [];
    const placed = new Map(positionedTargets.map((p) => [p.target.id, p]));
    return opsRingTargets.map((target) => {
      const pos = placed.get(target.id);
      const angle = pos?.angle ?? 0;
      const radius = pos?.radius ?? RING_RADIUS[target.ring];
      const queueRank = pos?.queueRank ?? null;
      const own: Session[] =
        target.goalId != null
          ? Object.values(sessions).filter((s) => s.goalId === target.goalId && s.status !== 'closed')
          : target.sessionId && sessions[target.sessionId]
            ? [sessions[target.sessionId]]
            : [];
      const score = (s: Session) =>
        s.status === 'running' ? 3 : s.id in unseen ? 2 : s.status === 'error' ? 1 : 0;
      const moons = [...own]
        .sort((a, b) => score(b) - score(a) || (Date.parse(b.updatedAt) || 0) - (Date.parse(a.updatedAt) || 0))
        .slice(0, 6)
        .map((s) => ({
          id: s.id,
          title: s.title,
          running: s.status === 'running',
          error: s.status === 'error',
          unseen: s.id in unseen,
        }));
      const running =
        moons.some((m) => m.running) ||
        (target.goalId != null && (goalRunning[target.goalId] ?? 0) > 0) ||
        target.ring === 'run';
      const unseenCount =
        target.goalId != null
          ? (goalUnseen[target.goalId] ?? 0)
          : target.sessionId && target.sessionId in unseen
            ? 1
            : 0;
      const projectText = (target.project || target.goalObj?.project || '').trim();
      // When its newest unseen chat finished: drives the "✓ 3m" tag and which goal is marked new.
      const doneAt = own.reduce<number | null>((t, s) => {
        if (!(s.id in unseen)) return t;
        const at = Date.parse(s.updatedAt) || 0;
        return at && (t == null || at > t) ? at : t;
      }, null);
      return {
        id: target.id,
        doneAt,
        label: projectText || target.title,
        title: target.title,
        ring: target.ring,
        sector: target.project,
        angle,
        radius,
        color: KIND_COLOR[target.kind].hex,
        running,
        unseen: unseenCount,
        locked: currentTarget?.id === target.id,
        queueRank,
        moons,
      };
    });
  }, [universe, opsRingTargets, positionedTargets, sessions, unseen, goalRunning, goalUnseen, currentTarget?.id]);

  // ---- Radar camera (zoom + pan) ----------------------------------------------------------
  const clampView = useCallback((v: { cx: number; cy: number; z: number }) => {
    const z = Math.min(RADAR_MAX_ZOOM, Math.max(1, v.z));
    const limX = RADAR_HALF_W - RADAR_HALF_W / z;
    const limY = RADAR_HALF_H - RADAR_HALF_H / z;
    return {
      z,
      cx: Math.min(limX, Math.max(-limX, v.cx)),
      cy: Math.min(limY, Math.max(-limY, v.cy)),
    };
  }, []);

  // Eased camera move for the buttons / keys (the wheel and drag update directly).
  const animateViewTo = useCallback(
    (target: { cx: number; cy: number; z: number }) => {
      if (viewAnimRef.current) cancelAnimationFrame(viewAnimRef.current);
      const from = viewRef.current;
      const to = clampView(target);
      const t0 = performance.now();
      const step = (now: number) => {
        const p = Math.min(1, (now - t0) / 260);
        const e = 1 - Math.pow(1 - p, 3);
        setView({
          cx: from.cx + (to.cx - from.cx) * e,
          cy: from.cy + (to.cy - from.cy) * e,
          z: from.z + (to.z - from.z) * e,
        });
        viewAnimRef.current = p < 1 ? requestAnimationFrame(step) : null;
      };
      viewAnimRef.current = requestAnimationFrame(step);
    },
    [clampView]
  );

  const zoomBy = useCallback(
    (factor: number) => {
      const v = viewRef.current;
      animateViewTo({ cx: v.cx, cy: v.cy, z: v.z * factor });
    },
    [animateViewTo]
  );
  const resetView = useCallback(() => animateViewTo({ cx: 0, cy: 0, z: 1 }), [animateViewTo]);

  // Wheel zoom toward the cursor (native listener: React's onWheel is passive and can't preventDefault).
  useEffect(() => {
    const stage = radarStageRef.current;
    if (!stage) return;
    const onWheel = (e: WheelEvent) => {
      if (inPlaceRef.current) return;
      const svg = radarSvgRef.current;
      const ctm = svg?.getScreenCTM();
      if (!svg || !ctm) return;
      e.preventDefault();
      if (viewAnimRef.current) {
        cancelAnimationFrame(viewAnimRef.current);
        viewAnimRef.current = null;
      }
      const pt = new DOMPoint(e.clientX, e.clientY).matrixTransform(ctm.inverse());
      setView((v) => {
        const nz = Math.min(RADAR_MAX_ZOOM, Math.max(1, v.z * Math.exp(-e.deltaY * 0.0015)));
        const k = v.z / nz;
        return clampView({ z: nz, cx: pt.x - (pt.x - v.cx) * k, cy: pt.y - (pt.y - v.cy) * k });
      });
      if (sectorFilter && e.deltaY > 0) {
        setView((v) => {
          if (v.z <= 1.08) setSectorFilter(null);
          return v;
        });
      }
    };
    stage.addEventListener('wheel', onWheel, { passive: false });
    return () => stage.removeEventListener('wheel', onWheel);
  }, [clampView]);

  useEffect(
    () => () => {
      if (viewAnimRef.current) cancelAnimationFrame(viewAnimRef.current);
    },
    []
  );

  const radarViewBox = `${view.cx - RADAR_HALF_W / view.z} ${view.cy - RADAR_HALF_H / view.z} ${
    (RADAR_HALF_W * 2) / view.z
  } ${(RADAR_HALF_H * 2) / view.z}`;
  // Blips grow slower than the map so zooming spreads them apart instead of just enlarging them.
  const blipScale = 1 / Math.sqrt(view.z);

  const lockedPosition = useMemo(
    () => positionedTargets.find((p) => p.target.id === currentTarget?.id) ?? null,
    [positionedTargets, currentTarget]
  );

  // Submit GoalDialog (create goal from proposal, edit goal, or close/drop goal)
  const submitGoalDialog = useCallback(
    async (r: GoalDialogResult) => {
      if (!goalDialog) return;
      setGoalDialogBusy(true);
      setGoalDialogError(null);
      try {
        if (r.mode === 'create' && goalDialog.mode === 'create') {
          await apiCall('POST', `/api/proposals/${goalDialog.proposalId}/goal`, {
            doneWhen: r.doneWhen,
            nonGoals: r.nonGoals,
          });
          showToast(`Created goal: ${goalDialog.title.slice(0, 38)}`);
        } else if (r.mode === 'edit' && goalDialog.mode === 'edit') {
          await apiCall('PATCH', `/api/goals/${goalDialog.goalId}`, {
            title: r.title,
            doneWhen: r.doneWhen,
            nonGoals: r.nonGoals,
          });
          showToast(`Updated Goal #${goalDialog.goalId}`);
        } else if (r.mode === 'close' && goalDialog.mode === 'close') {
          await apiCall('PATCH', `/api/goals/${goalDialog.goalId}`, { status: r.status });
          showToast(`Goal #${goalDialog.goalId} marked ${r.status}`);
        }
        setGoalDialog(null);
        fetchRadarData();
        onRefreshProjects();
      } catch (e) {
        setGoalDialogError(e instanceof Error ? e.message : String(e));
      } finally {
        setGoalDialogBusy(false);
      }
    },
    [goalDialog, fetchRadarData, onRefreshProjects, showToast]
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
          afterAction(currentTarget.id, `Steered ${currentTarget.title} → delivered to session`);
        } else if (currentTarget.goalId) {
          const res = await fetch(`/api/goals/${currentTarget.goalId}/start`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ prompt: trimmed }),
          });
          if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
          afterAction(currentTarget.id, `Started agent on Goal #${currentTarget.goalId}`);
        } else {
          await actions.create(`p:${currentTarget.project} ${trimmed}`);
          afterAction(currentTarget.id, `Launched agent in ${currentTarget.project}`);
        }
      } finally {
        setBusyAction(false);
      }
    },
    [currentTarget, sessions, actions, afterAction]
  );

  // Quick Add Priority inside Left Matrix Panel
  const handleQuickAddPriority = useCallback(
    async (e: React.FormEvent) => {
      e.preventDefault();
      const clean = newTaskTitle.trim();
      if (!clean) return;
      await apiCall('POST', '/api/tasks', {
        title: clean,
        due: newTaskDue || null,
        priority: newTaskPriority,
        project: sectorFilter || undefined,
      });
      setNewTaskTitle('');
      setNewTaskDue('');
      fetchRadarData();
      showToast(`Added priority: ${clean.slice(0, 36)}`);
    },
    [newTaskTitle, newTaskDue, newTaskPriority, sectorFilter, fetchRadarData, showToast]
  );

  // Toggle the Mission & Goals Matrix overlay
  const toggleMatrix = useCallback(() => {
    if (hyperfocus) {
      onToggleHyperfocus();
    }
    if (currentTarget) {
      setPinnedId(null);
      setCardDismissed(true);
      setLeftPanelOpen(true);
      return;
    }
    if (bucketOpen) {
      setBucketOpen(false);
      setLeftPanelOpen(true);
      return;
    }
    setLeftPanelOpen((open) => !open);
  }, [currentTarget, bucketOpen, hyperfocus, onToggleHyperfocus]);

  // Keyboard navigation inside Cockpit
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      // Global Cockpit shortcuts with modifiers (work even inside inputs)
      if ((e.ctrlKey || e.metaKey) && (e.key === 'm' || e.key === 'M')) {
        e.preventDefault();
        toggleMatrix();
        return;
      }

      const el = e.target as HTMLElement | null;
      const inInput =
        el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable);

      if (inInput) {
        if (e.key === 'Escape') {
          (el as HTMLInputElement).blur();
        }
        return;
      }

      // Esc steps back one view: unsorted item -> bucket list -> overview, goal -> overview,
      // Mission Matrix -> overview.
      if (e.key === 'Escape' && !goalDialog) {
        if (currentTarget) {
          e.preventDefault();
          setPinnedId(null);
          setCardDismissed(true);
          if (currentTarget.goalId != null) setBucketOpen(false);
          return;
        }
        if (bucketOpen) {
          e.preventDefault();
          setBucketOpen(false);
          return;
        }
        if (leftPanelOpen) {
          e.preventDefault();
          setLeftPanelOpen(false);
          return;
        }
      }

      // Matrix toggle via 'M' key (overview or target view, when not typing in an input)
      if ((e.key === 'm' || e.key === 'M') && !e.ctrlKey && !e.metaKey && !e.altKey && !goalDialog) {
        e.preventDefault();
        toggleMatrix();
        return;
      }

      if ((e.key === 'f' || e.key === 'F') && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        onToggleHyperfocus();
        return;
      }

      // Radar zoom keys (overview only): + / = in, - out, 0 reset.
      if (!currentTarget && !bucketOpen && !e.ctrlKey && !e.metaKey && !e.altKey) {
        if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          zoomBy(1.4);
          return;
        }
        if (e.key === '-' || e.key === '_') {
          e.preventDefault();
          zoomBy(1 / 1.4);
          return;
        }
        if (e.key === '0') {
          e.preventDefault();
          resetView();
          return;
        }
      }

      if (e.key === 'j' || e.key === 'J' || e.key === 'ArrowDown') {
        e.preventDefault();
        if (visibleTargets.length === 0) return;
        setCardDismissed(false);
        const curIdx = currentTarget ? visibleTargets.findIndex((t) => t.id === currentTarget.id) : -1;
        const next = visibleTargets[(curIdx + 1) % visibleTargets.length];
        if (next) setPinnedId(next.id);
        return;
      }

      if (e.key === 'k' || e.key === 'K' || e.key === 'ArrowUp') {
        if (e.ctrlKey || e.metaKey) return;
        e.preventDefault();
        if (visibleTargets.length === 0) return;
        setCardDismissed(false);
        const curIdx = currentTarget ? visibleTargets.findIndex((t) => t.id === currentTarget.id) : 0;
        const prev = visibleTargets[(curIdx - 1 + visibleTargets.length) % visibleTargets.length];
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
    goalDialog,
    leftPanelOpen,
    hotChipIndex,
    onToggleHyperfocus,
    showToast,
    onOpenSession,
    onFocusProject,
    visibleTargets,
    bucketOpen,
    zoomBy,
    resetView,
    toggleMatrix,
  ]);

  const sectorSpan = 360 / Math.max(1, activeSectors.length);
  const currentTargetIdx = currentTarget ? visibleTargets.findIndex((t) => t.id === currentTarget.id) : -1;

  // A goal (or the Unsorted bucket) is open: its details show as a centered modal over a blurred
  // backdrop. The rings stay exactly where they are.
  const inPlace = !!currentTarget || bucketOpen;
  useEffect(() => {
    inPlaceRef.current = inPlace;
  }, [inPlace]);
  const goOverview = () => {
    setPinnedId(null);
    setCardDismissed(true);
    setBucketOpen(false);
  };
  const openBucket = () => {
    setPinnedId(null);
    setCardDismissed(true);
    setBucketOpen(true);
  };

  // Drag to pan the radar (only past a 4px threshold, so plain clicks on blips still work).
  const onRadarPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (inPlace || e.button !== 0) return;
    const v = viewRef.current;
    dragRef.current = { x: e.clientX, y: e.clientY, cx: v.cx, cy: v.cy, moved: false };
  };
  const onRadarPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d) return;
    const dx = e.clientX - d.x;
    const dy = e.clientY - d.y;
    if (!d.moved && Math.hypot(dx, dy) < 4) return;
    if (!d.moved) {
      d.moved = true;
      e.currentTarget.setPointerCapture(e.pointerId);
      if (viewAnimRef.current) {
        cancelAnimationFrame(viewAnimRef.current);
        viewAnimRef.current = null;
      }
    }
    const pxPerUnit = radarSvgRef.current?.getScreenCTM()?.a || 1;
    setView((v) => clampView({ z: v.z, cx: d.cx - dx / pxPerUnit, cy: d.cy - dy / pxPerUnit }));
  };
  const onRadarPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    dragRef.current = null;
    if (d?.moved) {
      suppressClickRef.current = true;
      if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
      setTimeout(() => {
        suppressClickRef.current = false;
      }, 0);
    }
  };

  const cycleTarget = (delta: number) => {
    if (visibleTargets.length === 0) return;
    setCardDismissed(false);
    const nextIdx = (Math.max(0, currentTargetIdx) + delta + visibleTargets.length) % visibleTargets.length;
    setPinnedId(visibleTargets[nextIdx].id);
  };

  return (
    <div className="cockpit-universe-bg text-white w-full h-full flex-1 min-h-0 relative overflow-hidden flex flex-col select-none">
      {/* ================================================================= */}
      {/* DEEP UNIVERSE STARFIELD & WARM MARTIAN NEBULA BACKDROP LAYER      */}
      {/* ================================================================= */}
      <svg
        className="absolute inset-0 w-full h-full pointer-events-none z-0"
        preserveAspectRatio="none"
        aria-hidden="true"
      >
        <defs>
          <radialGradient id="nebulaWarm" cx="22%" cy="78%" r="52%">
            <stop offset="0%" stopColor="#FB923C" stopOpacity="0.14" />
            <stop offset="50%" stopColor="#9A3412" stopOpacity="0.07" />
            <stop offset="100%" stopColor="#04070D" stopOpacity="0" />
          </radialGradient>
          {/* Dark fade in the centre so the radar reads cleanly over the sky */}
          <radialGradient id="nebulaCenter" cx="50%" cy="50%" r="42%">
            <stop offset="0%" stopColor="#04070D" stopOpacity="0.82" />
            <stop offset="60%" stopColor="#04070D" stopOpacity="0.45" />
            <stop offset="100%" stopColor="#04070D" stopOpacity="0" />
          </radialGradient>
          <radialGradient id="nebulaCool" cx="82%" cy="22%" r="46%">
            <stop offset="0%" stopColor="#38BDF8" stopOpacity="0.11" />
            <stop offset="55%" stopColor="#1E3A8A" stopOpacity="0.05" />
            <stop offset="100%" stopColor="#04070D" stopOpacity="0" />
          </radialGradient>
        </defs>
        <rect width="100%" height="100%" fill="url(#nebulaWarm)" opacity="0.7" />
        <rect width="100%" height="100%" fill="url(#nebulaCool)" opacity="0.7" />

        {/* Calm starfield */}
        {UNIVERSE_STARS.map((st) => (
          <circle
            key={st.id}
            cx={`${st.x}%`}
            cy={`${st.y}%`}
            r={st.r}
            fill={st.color}
            fillOpacity={st.opacity}
            className={st.twinkle ? 'animate-star-twinkle' : undefined}
            style={st.twinkle ? { animationDelay: `${st.delay}s` } : undefined}
          />
        ))}

        <rect width="100%" height="100%" fill="url(#nebulaCenter)" />
      </svg>

      {/* ================================================================= */}
      {/* MINIMAL TOP-CENTER ORBIT FILTER PILL (Zero Top-Left/Right Clutter) */}
      {/* ================================================================= */}
      {!hyperfocus && (
        <div className="absolute top-3.5 left-1/2 -translate-x-1/2 z-20 flex items-center gap-2 pointer-events-auto max-w-[92vw] overflow-x-auto">
          {authMissing && (
            <div className="cockpit-glass-card px-3 py-1 rounded-full text-[10.5px] font-mono border-[#FD6E6E]/50 text-[#FE8585] inline-flex items-center gap-1.5 shrink-0">
              <span>Auth cookie missing — open via /api/auth?t=…</span>
            </div>
          )}

          <div className="cockpit-glass flex items-center gap-1 rounded-full p-1 text-[11px] font-mono">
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
                  className={`px-2.5 py-1 rounded-full transition flex items-center gap-1.5 cursor-pointer whitespace-nowrap ${
                    active
                      ? 'bg-white/[0.12] text-white font-medium border border-white/20 shadow-[0_0_14px_rgba(255,255,255,0.08)]'
                      : 'text-white/65 hover:text-white'
                  }`}
                >
                  <span>{tab.label}</span>
                  <span
                    className={`px-1.5 py-0.2 rounded-full text-[10px] ${
                      active ? 'bg-black/35 text-amber-300' : 'bg-white/[0.06] text-white/60'
                    }`}
                  >
                    {tab.count}
                  </span>
                </button>
              );
            })}
          </div>

          {sectorFilter && (
            <button
              type="button"
              onClick={() => setSectorFilter(null)}
              className="cockpit-glass px-3 py-1.5 rounded-full text-[11px] font-mono text-sky-300 hover:text-white inline-flex items-center gap-1.5 cursor-pointer shrink-0"
            >
              <span>Sector: {sectorFilter}</span>
              <X className="w-3 h-3 text-[#FE8585]" />
            </button>
          )}
        </div>
      )}

      {/* ================================================================= */}
      {/* LEFT FLOATING VERTICAL TACTICAL ICON DOCK (Single Source of Nav)  */}
      {/* ================================================================= */}
      <div className="absolute left-3.5 top-1/2 -translate-y-1/2 z-30 flex flex-col gap-2 pointer-events-auto">
        <button
          type="button"
          onClick={toggleMatrix}
          title={leftPanelOpen && !currentTarget && !bucketOpen ? 'Hide Mission Matrix (Ctrl+M or M)' : 'Show Mission Matrix (Ctrl+M or M)'}
          className={`w-9 h-9 rounded-xl flex items-center justify-center transition cursor-pointer group relative ${
            leftPanelOpen && !currentTarget && !bucketOpen
              ? 'cockpit-glass text-white border-white/25'
              : 'cockpit-glass-card text-white/70 hover:text-white'
          }`}
        >
          {leftPanelOpen && !currentTarget && !bucketOpen ? (
            <PanelLeftClose className="w-4 h-4 text-amber-300" />
          ) : (
            <PanelLeftOpen className="w-4 h-4 text-amber-300" />
          )}
          <span className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity absolute left-11 px-2.5 py-1 rounded-lg cockpit-glass text-[10px] font-mono text-white whitespace-nowrap z-50">
            {leftPanelOpen && !currentTarget && !bucketOpen ? 'Hide Matrix' : 'Mission Matrix'} · <kbd className="text-amber-300">Ctrl+M</kbd>
          </span>
        </button>

        <button
          type="button"
          onClick={() => onOpenOmnibarModal?.()}
          title="Omnibar Command Modal (Ctrl+K or /)"
          className="cockpit-glass-card cockpit-glass-Interactive w-9 h-9 rounded-xl flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer group relative"
        >
          <Command className="w-4 h-4 text-sky-300" />
          <span className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity absolute left-11 px-2.5 py-1 rounded-lg cockpit-glass text-[10px] font-mono text-white whitespace-nowrap z-50">
            Omnibar · <kbd className="text-sky-300">Ctrl+K</kbd>
          </span>
        </button>

        <button
          type="button"
          onClick={() => onOpenBrainModal?.()}
          title="Relie Brain System Modal (Ctrl+B or B)"
          className="cockpit-glass-card cockpit-glass-Interactive w-9 h-9 rounded-xl flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer group relative"
        >
          <Brain className="w-4 h-4 text-[#FE8585]" />
          <span className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity absolute left-11 px-2.5 py-1 rounded-lg cockpit-glass text-[10px] font-mono text-white whitespace-nowrap z-50">
            Brain Console · <kbd className="text-sky-300">Ctrl+B</kbd>
          </span>
        </button>

        <button
          type="button"
          onClick={() => onToggleNotesModal?.()}
          title="Tactical Notes Modal (Hotkey: N or Alt+N)"
          className="cockpit-glass-card cockpit-glass-Interactive w-9 h-9 rounded-xl flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer group relative"
        >
          <StickyNote className="w-4 h-4 text-amber-300" />
          <span className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity absolute left-11 px-2.5 py-1 rounded-lg cockpit-glass text-[10px] font-mono text-white whitespace-nowrap z-50">
            Notes · <kbd className="text-sky-300">N</kbd>
          </span>
        </button>

        <button
          type="button"
          onClick={onSwitchToOffice}
          title="Switch to Office Desks (Hotkey: C)"
          className="cockpit-glass-card cockpit-glass-Interactive w-9 h-9 rounded-xl flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer group relative"
        >
          <Home className="w-4 h-4 text-white/80" />
          <span className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity absolute left-11 px-2.5 py-1 rounded-lg cockpit-glass text-[10px] font-mono text-white whitespace-nowrap z-50">
            Office View · <kbd className="text-sky-300">C</kbd>
          </span>
        </button>

        <button
          type="button"
          onClick={onToggleHyperfocus}
          title="Toggle Hyperfocus Mode (Hotkey: F)"
          className={`w-9 h-9 rounded-xl flex items-center justify-center border transition cursor-pointer group relative ${
            hyperfocus
              ? 'bg-[#FD6E6E]/85 text-[#04070D] border-[#FD6E6E] shadow-[0_0_18px_rgba(253,110,110,0.4)]'
              : 'cockpit-glass-card text-white/75 hover:text-white'
          }`}
        >
          {hyperfocus ? <Minimize2 className="w-4 h-4" /> : <Maximize2 className="w-4 h-4" />}
          <span className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity absolute left-11 px-2.5 py-1 rounded-lg cockpit-glass text-[10px] font-mono text-white whitespace-nowrap z-50">
            {hyperfocus ? 'Exit Focus' : 'Focus Mode'} · <kbd className="text-sky-300">F</kbd>
          </span>
        </button>
      </div>

      {/* ================================================================= */}
      {/* COCKPIT WORKSPACE: the radar owns the whole stage. The Mission    */}
      {/* Matrix and the goal card are centred overlays ("view switches");  */}
      {/* Esc or a click on the backdrop returns to the global overview.    */}
      {/* ================================================================= */}
      <div
        className="relative z-10 flex-1 min-h-0 w-full h-full flex items-center justify-center p-4 overflow-hidden"
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            setPinnedId(null);
            setCardDismissed(true);
          }
        }}
      >
        {/* Corner telemetry cards (limits, fleet, deadlines) so the sky around the radar isn't empty */}
        {!hyperfocus && !inPlace && (
          <CockpitHud
            version={version}
            sessions={Object.values(sessions)}
            goals={goals}
            tasks={tasks}
            needsYou={allTargets.filter((t) => t.ring === 'now').length}
          />
        )}
        {/* =============================================================== */}
        {/* MISSION MATRIX OVERLAY: GOALS, PRIORITIES & STATUS TELEMETRY    */}
        {/* =============================================================== */}
        {!hyperfocus && leftPanelOpen && !currentTarget && (
          <div
            className="absolute inset-0 z-40 flex items-center justify-center p-4 md:p-6 cockpit-focus-backdrop animate-backdropIn"
            onClick={() => setLeftPanelOpen(false)}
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
                    {visibleTargets.length}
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
                    stroke={needsYouQueue.length > 0 ? '#FB923C' : '#38BDF8'}
                    strokeWidth="1.5"
                    strokeOpacity="0.8"
                    className="animate-telemetry-wave"
                  />
                </svg>
                <button
                  type="button"
                  onClick={() => onOpenOmnibarModal?.()}
                  title="New task / goal via Omnibar (Ctrl+K)"
                  className="w-6 h-6 rounded-lg bg-white/[0.06] hover:bg-white/[0.14] border border-white/12 flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer"
                >
                  <ArrowUpRight className="w-3.5 h-3.5" />
                </button>
                <button
                  type="button"
                  onClick={() => setLeftPanelOpen(false)}
                  title="Close Mission Matrix (Esc, Ctrl+M or M)"
                  className="w-6 h-6 rounded-lg bg-white/[0.06] hover:bg-white/[0.14] border border-white/12 flex items-center justify-center text-white/75 hover:text-white transition cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            </div>

            {/* Statuses Breakdown Telemetry Strip (Shows every status clearly!) */}
            <div className="cockpit-glass-card rounded-2xl p-2.5 space-y-2">
              <div className="flex items-center justify-between text-[9.5px] font-mono uppercase tracking-wider text-white/55">
                <span>Live Status Telemetry</span>
                <span>{engine.toUpperCase()} ENGINE</span>
              </div>
              <div className="grid grid-cols-4 gap-1.5 text-center font-mono">
                <button
                  type="button"
                  onClick={() => setLeftTab('decisions')}
                  className="rounded-xl bg-white/[0.04] hover:bg-white/[0.09] border border-white/8 py-1.5 px-1 transition cursor-pointer"
                >
                  <div className="text-xs font-semibold text-amber-300">{statusTelemetry.waiting}</div>
                  <div className="text-[8.5px] text-white/55 uppercase">Waiting</div>
                </button>
                <button
                  type="button"
                  onClick={() => setLeftTab('goals')}
                  className="rounded-xl bg-white/[0.04] hover:bg-white/[0.09] border border-white/8 py-1.5 px-1 transition cursor-pointer"
                >
                  <div className="text-xs font-semibold text-sky-300">{statusTelemetry.working}</div>
                  <div className="text-[8.5px] text-white/55 uppercase">Working</div>
                </button>
                <button
                  type="button"
                  onClick={() => setLeftTab('decisions')}
                  className="rounded-xl bg-white/[0.04] hover:bg-white/[0.09] border border-white/8 py-1.5 px-1 transition cursor-pointer"
                >
                  <div className="text-xs font-semibold text-emerald-300">{statusTelemetry.steps}</div>
                  <div className="text-[8.5px] text-white/55 uppercase">Steps</div>
                </button>
                <button
                  type="button"
                  onClick={() => setLeftTab('priorities')}
                  className="rounded-xl bg-white/[0.04] hover:bg-white/[0.09] border border-white/8 py-1.5 px-1 transition cursor-pointer"
                >
                  <div className="text-xs font-semibold text-orange-300">{statusTelemetry.priorities}</div>
                  <div className="text-[8.5px] text-white/55 uppercase">Priorities</div>
                </button>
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
              {(
                [
                  { id: 'all', label: 'All' },
                  { id: 'decisions', label: 'Decide' },
                  { id: 'goals', label: 'Goals' },
                  { id: 'priorities', label: 'Tasks' },
                ] as const
              ).map((t) => (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => setLeftTab(t.id)}
                  className={`py-1 rounded-lg transition cursor-pointer ${
                    leftTab === t.id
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
              {matrixTargets.length === 0 ? (
                <div className="cockpit-glass-card rounded-2xl p-5 text-center space-y-1.5">
                  <p className="text-xs text-white/80 font-medium">No items in this view</p>
                  <p className="text-[11px] text-white/50">
                    Switch tabs above or press <kbd className="text-sky-300 font-mono">Ctrl+K</kbd> to launch a new goal or task.
                  </p>
                </div>
              ) : (
                matrixTargets.map((item) => {
                  const isSelected = pinnedId === item.id;
                  const palette = KIND_COLOR[item.kind];
                  const g = item.goalObj;
                  const gStatus = g ? GOAL_STATUS_BADGE[g.status] ?? GOAL_STATUS_BADGE.open : null;
                  const chainDone = g ? (g.sessions > 0 ? Math.min(g.depth + 1, g.maxDepth) : 0) : 0;
                  const chainMax = g ? g.maxDepth || 4 : 0;

                  return (
                    <button
                      key={item.id}
                      type="button"
                      onClick={() => {
                        setCardDismissed(false);
                        setPinnedId(item.id);
                      }}
                      className={`w-full text-left rounded-2xl p-2.5 transition flex flex-col gap-1.5 cursor-pointer border ${
                        isSelected
                          ? 'bg-white/[0.11] border-white/30 shadow-[0_0_24px_rgba(255,255,255,0.07)]'
                          : 'cockpit-glass-card hover:bg-white/[0.08]'
                      }`}
                    >
                      <div className="flex items-center justify-between gap-1.5">
                        <span className="inline-flex items-center gap-1.5 min-w-0">
                          <span className={`w-2 h-2 rounded-full shrink-0 ${palette.dot}`} />
                          <span className="font-mono text-[9.5px] uppercase tracking-wider text-white/65 truncate">
                            {item.project}
                          </span>
                        </span>

                        <div className="flex items-center gap-1 shrink-0">
                          {gStatus ? (
                            <span
                              className={`px-1.5 py-0.2 rounded border text-[8.5px] font-mono uppercase ${gStatus.cls}`}
                            >
                              {gStatus.label}
                              {(g?.reopenCount ?? 0) > 0 ? ` ↺${g?.reopenCount}` : ''}
                            </span>
                          ) : (
                            <span
                              className={`px-1.5 py-0.2 rounded border text-[8.5px] font-mono uppercase ${palette.badge}`}
                            >
                              {item.signal.split('·')[0].trim()}
                            </span>
                          )}
                          {item.proposalsList && item.proposalsList.length > 0 && (
                            <span className="px-1.5 py-0.2 rounded-full bg-emerald-500/20 border border-emerald-400/40 text-emerald-300 font-mono text-[9px] font-semibold">
                              +{item.proposalsList.length}
                            </span>
                          )}
                          {item.id === `goal-${item.goalId}` && (goalUnseen[item.goalId ?? -1] ?? 0) > 0 && (
                            <span
                              title="Chats in this goal finished since you last opened them"
                              className="px-1.5 py-0.2 rounded-full bg-emerald-400 text-[#04070D] font-mono text-[9px] font-bold animate-pulse shadow-[0_0_10px_rgba(52,211,153,0.8)]"
                            >
                              {goalUnseen[item.goalId ?? -1]} new
                            </span>
                          )}
                        </div>
                      </div>

                      <div className="text-xs font-medium text-white leading-snug line-clamp-2 break-words">
                        {item.title}
                      </div>

                      <div className="text-[10.5px] text-white/55 line-clamp-1 break-words">
                        {item.diagnosis}
                      </div>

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
                              <span className="text-sky-300 inline-flex items-center gap-1">
                                <span className="w-1.5 h-1.5 rounded-full bg-sky-400 animate-ping" />
                                {g.liveSessions} live
                              </span>
                            )}
                          </div>
                        </div>
                      )}
                    </button>
                  );
                })
              )}

              {/* Collapsible Closed Goals Section (with Reopen action) */}
              {closedGoalsList.length > 0 && (
                <div className="pt-2 border-t border-white/10 space-y-1.5">
                  <button
                    type="button"
                    onClick={() => setShowClosedGoals((v) => !v)}
                    className="w-full flex items-center justify-between px-1 text-[10px] font-mono uppercase tracking-wider text-white/55 hover:text-white cursor-pointer"
                  >
                    <span className="inline-flex items-center gap-1.5">
                      <CheckCircle2 className="w-3 h-3 text-emerald-400" />
                      <span>Closed Goals ({closedGoalsList.length})</span>
                    </span>
                    <span>{showClosedGoals ? '▾' : '▸'}</span>
                  </button>
                  {showClosedGoals && (
                    <div className="space-y-1.5">
                      {closedGoalsList.map((cg) => {
                        const badge = GOAL_STATUS_BADGE[cg.status] ?? GOAL_STATUS_BADGE.done;
                        return (
                          <div
                            key={cg.id}
                            className="cockpit-glass-card rounded-xl p-2 text-[11px] space-y-1.5"
                          >
                            <div className="flex items-center justify-between gap-1.5">
                              <span className={`px-1.5 py-0.2 rounded border text-[8.5px] font-mono ${badge.cls}`}>
                                {badge.label}
                              </span>
                              <span className="text-[9.5px] font-mono text-white/50 mr-auto">
                                {cg.project}
                              </span>
                              <button
                                type="button"
                                onClick={() =>
                                  setReopenReason(
                                    reopenReason?.goalId === cg.id ? null : { goalId: cg.id, reason: '' }
                                  )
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
                                  await apiCall('POST', `/api/goals/${cg.id}/reopen`, {
                                    reason: reopenReason.reason,
                                  });
                                  setReopenReason(null);
                                  fetchRadarData();
                                  showToast(`Reopened Goal #${cg.id}`);
                                }}
                                className="flex items-center gap-1 pt-0.5"
                              >
                                <input
                                  autoFocus
                                  value={reopenReason.reason}
                                  onChange={(e) =>
                                    setReopenReason({ goalId: cg.id, reason: e.target.value })
                                  }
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
                    <div
                      key={pk.id}
                      className="cockpit-glass-card rounded-xl p-2 flex items-start gap-2 text-[11px]"
                    >
                      <div className="flex-1 min-w-0">
                        {pk.project && (
                          <span className="font-mono text-[9.5px] text-sky-300 mr-1.5">
                            {pk.project}
                          </span>
                        )}
                        <span className="text-white/85 break-words">{pk.text}</span>
                      </div>
                      <button
                        type="button"
                        title="Launch agent on this parked idea"
                        onClick={async () => {
                          await actions.create(
                            `${pk.project ? `p:${pk.project} ` : ''}${pk.text}`
                          );
                          await apiCall('DELETE', `/api/parked/${pk.id}`);
                          fetchRadarData();
                        }}
                        className="p-1 rounded-lg bg-sky-500/20 text-sky-300 hover:bg-sky-500/35 cursor-pointer shrink-0"
                      >
                        <Play className="w-3 h-3" />
                      </button>
                      <button
                        type="button"
                        title="Dismiss parked idea"
                        onClick={async () => {
                          await apiCall('DELETE', `/api/parked/${pk.id}`);
                          fetchRadarData();
                        }}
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
            <form
              onSubmit={handleQuickAddPriority}
              className="pt-2 border-t border-white/10 flex items-center gap-1.5"
            >
              <input
                value={newTaskTitle}
                onChange={(e) => setNewTaskTitle(e.target.value)}
                placeholder="Add priority task…"
                className="flex-1 min-w-0 bg-black/25 border border-white/12 rounded-xl px-2.5 py-1.5 text-[11px] text-white placeholder-white/40 focus:outline-none focus:border-white/30"
              />
              <label
                className="p-1.5 rounded-xl bg-white/[0.05] hover:bg-white/[0.12] border border-white/10 text-white/65 hover:text-white cursor-pointer relative"
                title={newTaskDue ? `Due ${newTaskDue}` : 'Set due date'}
              >
                <CalendarDays className={`w-3.5 h-3.5 ${newTaskDue ? 'text-amber-300' : ''}`} />
                <input
                  type="date"
                  value={newTaskDue}
                  onChange={(e) => setNewTaskDue(e.target.value)}
                  className="absolute inset-0 opacity-0 cursor-pointer"
                />
              </label>
              <button
                type="button"
                onClick={() => setNewTaskPriority(((newTaskPriority % 3) + 1) as 1 | 2 | 3)}
                title="Cycle priority level"
                className={`px-2 py-1 rounded-xl border text-[10px] font-mono cursor-pointer ${PRIORITY_META[newTaskPriority].cls}`}
              >
                P{newTaskPriority}
              </button>
              <button
                type="submit"
                disabled={!newTaskTitle.trim()}
                title="Add priority"
                className="w-7 h-7 rounded-xl bg-white/15 hover:bg-white/25 disabled:opacity-35 text-white flex items-center justify-center transition cursor-pointer shrink-0"
              >
                <Plus className="w-3.5 h-3.5" />
              </button>
            </form>
          </aside>
          </div>
        )}

        {/* =============================================================== */}
        {/* CENTER STAGE: ENLARGED ORBITAL RADAR (No Center Logo Icon)      */}
        {/* =============================================================== */}
        <div
          ref={radarStageRef}
          className={`relative z-0 isolate flex-1 min-w-0 h-full flex items-center justify-center overflow-hidden ${
            inPlace ? 'cursor-pointer' : view.z > 1 ? 'cursor-grab active:cursor-grabbing' : ''
          }`}
          onPointerDown={onRadarPointerDown}
          onPointerMove={onRadarPointerMove}
          onPointerUp={onRadarPointerUp}
          onPointerCancel={onRadarPointerUp}
          onClickCapture={(e) => {
            if (suppressClickRef.current) {
              e.stopPropagation();
              e.preventDefault();
            }
          }}
          onClick={(e) => {
            if (inPlace || e.target === e.currentTarget) goOverview();
          }}
        >
          {universe && (
            <div className="absolute inset-0 z-0 isolate">
              <OpsStage
                bodies={cosmicBodies}
                sectors={activeSectors}
                focusSector={sectorFilter}
                onSector={(sec) => setSectorFilter(sectorFilter?.toLowerCase() === sec.toLowerCase() ? null : sec)}
                onResetFocus={() => setSectorFilter(null)}
                unsortedCount={bucketTargets.length}
                anyRunning={hasAnyRunningSession}
                parked={inPlace || leftPanelOpen}
                onSelect={(id) => {
                  setBucketOpen(false);
                  setCardDismissed(false);
                  setPinnedId(id);
                  setShowEvidence(false);
                  setHotChipIndex(-1);
                }}
                onOpenSession={onOpenSession}
                onSun={() => {
                  if (bucketTargets.length > 0) openBucket();
                }}
              />
            </div>
          )}
          {!inPlace && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                setUniverse(!universe);
              }}
              onPointerDown={(e) => e.stopPropagation()}
              title={universe ? 'Switch to the flat 2D radar' : 'Switch to the 3D operations table'}
              className="absolute bottom-4 left-4 z-30 flex items-center gap-1.5 rounded-full border border-white/12 bg-black/45 px-3 py-1 font-mono text-[10px] uppercase tracking-widest text-white/70 backdrop-blur-sm transition hover:border-white/30 hover:text-white cursor-pointer"
            >
              {universe ? '2D radar' : '3D ops'}
            </button>
          )}
          {!universe && (
          <div
            className={`relative h-full max-w-full aspect-square flex items-center justify-center ${
              inPlace ? '[&_svg]:pointer-events-none' : ''
            }`}
          >
            <svg
              ref={radarSvgRef}
              viewBox={radarViewBox}
              className="w-full h-full overflow-visible select-none"
            >
              <defs>
                <radialGradient id="cockpitCoreAura" cx="50%" cy="50%" r="50%">
                  <stop offset="0%" stopColor="#FB923C" stopOpacity="0.14" />
                  <stop offset="48%" stopColor="#38BDF8" stopOpacity="0.08" />
                  <stop offset="100%" stopColor="#04070D" stopOpacity="0" />
                </radialGradient>
                <linearGradient id="horizonArcGrad" x1="0%" y1="0%" x2="100%" y2="0%">
                  <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.04" />
                  <stop offset="50%" stopColor="#FFFFFF" stopOpacity="0.48" />
                  <stop offset="100%" stopColor="#FFFFFF" stopOpacity="0.04" />
                </linearGradient>

                {/* Sun Photosphere, Corona & Wave Gradients */}
                <radialGradient id="sunPhotosphere" cx="40%" cy="40%" r="60%">
                  <stop offset="0%" stopColor="#FFFFFF" stopOpacity="1" />
                  <stop offset="16%" stopColor="#FFFBEB" stopOpacity="1" />
                  <stop offset="38%" stopColor="#FDE047" stopOpacity="1" />
                  <stop offset="62%" stopColor="#F59E0B" stopOpacity="1" />
                  <stop offset="84%" stopColor="#EA580C" stopOpacity="1" />
                  <stop offset="96%" stopColor="#DC2626" stopOpacity="0.95" />
                  <stop offset="100%" stopColor="#991B1B" stopOpacity="0.85" />
                </radialGradient>

                <radialGradient id="sunCoronaAura" cx="50%" cy="50%" r="50%">
                  <stop offset="0%" stopColor="#FDE047" stopOpacity="0.5" />
                  <stop offset="30%" stopColor="#F59E0B" stopOpacity="0.25" />
                  <stop offset="65%" stopColor="#EA580C" stopOpacity="0.08" />
                  <stop offset="100%" stopColor="#7C2D12" stopOpacity="0" />
                </radialGradient>

                <radialGradient id="sunWaveGrad" cx="50%" cy="50%" r="50%">
                  <stop offset="0%" stopColor="#FEF08A" stopOpacity="0.75" />
                  <stop offset="50%" stopColor="#F59E0B" stopOpacity="0.4" />
                  <stop offset="100%" stopColor="#EA580C" stopOpacity="0" />
                </radialGradient>

                <filter id="sunCoreBloom" x="-50%" y="-50%" width="200%" height="200%">
                  <feGaussianBlur stdDeviation="2" result="blur1" />
                  <feGaussianBlur stdDeviation="5" result="blur2" />
                  <feMerge>
                    <feMergeNode in="blur2" />
                    <feMergeNode in="blur1" />
                    <feMergeNode in="SourceGraphic" />
                  </feMerge>
                </filter>
              </defs>

              {/* 1. Ambient Nebula Halo */}
              <circle r={RING_RADIUS.idle + 38} fill="url(#cockpitCoreAura)" />

              {/* 2. SpaceX-inspired Upper Horizon Dome Arc & Static 360° Degree Ticks */}
              <path
                d={describeArc(RING_RADIUS.idle + 22, -162, -18)}
                fill="none"
                stroke="url(#horizonArcGrad)"
                strokeWidth="1.6"
              />
              <g stroke="#CBD5E1" strokeOpacity="0.22">
                {HORIZON_TICKS.map((deg) => {
                  const isMajor = deg % 30 === 0;
                  const [tx0, ty0] = polarToCartesian(deg, RING_RADIUS.idle + 4);
                  const [tx1, ty1] = polarToCartesian(deg, RING_RADIUS.idle + (isMajor ? 12 : 7));
                  return (
                    <line
                      key={deg}
                      x1={tx0}
                      y1={ty0}
                      x2={tx1}
                      y2={ty1}
                      strokeWidth={isMajor ? '1.25' : '0.7'}
                      strokeOpacity={isMajor ? '0.42' : '0.16'}
                    />
                  );
                })}
              </g>

              {/* 3. Subtle Outer Corner Reticle Crosshairs */}
              <g stroke="#CBD5E1" strokeOpacity="0.2" strokeWidth="1" fill="none">
                <path d="M -395 -385 L -375 -385 M -385 -395 L -385 -375" />
                <path d="M 375 -385 L 395 -385 M 385 -395 L 385 -375" />
                <path d="M -395 385 L -375 385 M -385 375 L -385 395" />
                <path d="M 375 385 L 395 385 M 385 375 L 385 395" />
              </g>

              {/* 4. Concentric Orbit Rings (static) */}
              <circle
                r={RING_RADIUS.idle}
                fill="none"
                stroke="#CBD5E1"
                strokeOpacity={orbitFilter === 'now' ? 0.1 : 0.18}
                strokeWidth="1.1"
                vectorEffect="non-scaling-stroke"
              />
              <circle
                r={RING_RADIUS.run}
                fill="none"
                stroke="#38BDF8"
                strokeOpacity={hasAnyRunningSession ? 0.55 : orbitFilter === 'now' ? 0.14 : 0.32}
                strokeWidth={hasAnyRunningSession ? '1.8' : '1.35'}
                strokeDasharray="6 8"
                className={hasAnyRunningSession ? 'animate-radar-ring-run' : undefined}
                vectorEffect="non-scaling-stroke"
              />
              <circle
                r={RING_RADIUS.now}
                fill="none"
                stroke={ringQueue.length > 0 ? '#FB923C' : '#38BDF8'}
                strokeOpacity="0.62"
                strokeWidth="1.75"
                strokeDasharray="3 9"
                strokeLinecap="round"
                vectorEffect="non-scaling-stroke"
              />

              {/* Orbit Labels (goal counts only; loose items are in the core bucket) */}
              <g className="font-mono text-[9px] uppercase tracking-widest" fill="#CBD5E1" fillOpacity="0.55">
                <text x="-8" y={-RING_RADIUS.now - 7} textAnchor="end" fill="#FDBA74">
                  NEEDS YOU ({ringQueue.length})
                </text>
                <text x="-8" y={-RING_RADIUS.run - 7} textAnchor="end" fill="#7DD3FC">
                  WORKING ({ringTargets.filter((t) => t.ring === 'run').length})
                </text>
                <text x="-8" y={-RING_RADIUS.idle - 7} textAnchor="end">
                  OPEN GOALS ({ringTargets.filter((t) => t.ring === 'idle').length})
                </text>
              </g>

              {/* 5. Fixed Project Sectors & Perimeter Labels */}
              {activeSectors.map((sec, idx) => {
                const startAngle = -90 + idx * sectorSpan;
                const midAngle = startAngle + sectorSpan / 2;
                const [x0, y0] = polarToCartesian(startAngle, 58);
                const [x1, y1] = polarToCartesian(startAngle, RING_RADIUS.idle + 4);
                const [lx, ly] = polarToCartesian(midAngle, RING_RADIUS.idle + 40);
                const isSecSelected = sectorFilter?.toLowerCase() === sec.toLowerCase();

                return (
                  <g key={sec}>
                    <line
                      x1={x0}
                      y1={y0}
                      x2={x1}
                      y2={y1}
                      stroke="#CBD5E1"
                      strokeOpacity="0.12"
                      strokeWidth="0.85"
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
                        fill={isSecSelected ? '#38BDF8' : '#F8FAFC'}
                        className={`${
                          activeSectors.length > 16
                            ? 'text-[9.5px]'
                            : activeSectors.length > 10
                            ? 'text-[11px]'
                            : 'text-[12px]'
                        } font-medium tracking-wide transition-colors`}
                      >
                        {sec}
                      </text>
                      {activeSectors.length <= 16 && (
                        <text
                          x={lx}
                          y={ly + 13}
                          textAnchor={lx > 45 ? 'start' : lx < -45 ? 'end' : 'middle'}
                          dominantBaseline="middle"
                          fill="#CBD5E1"
                          fillOpacity="0.45"
                          className="font-mono text-[8.5px]"
                        >
                          {String(Math.round((idx * sectorSpan) % 360)).padStart(3, '0')}°
                        </text>
                      )}
                    </g>
                  </g>
                );
              })}

              {/* 6. Tether Beam from Central Core to Selected Blip */}
              {lockedPosition && (
                <g>
                  <line
                    x1={0}
                    y1={0}
                    x2={lockedPosition.x}
                    y2={lockedPosition.y}
                    stroke={KIND_COLOR[lockedPosition.target.kind].hex}
                    strokeWidth="1.8"
                    strokeDasharray="5 6"
                    vectorEffect="non-scaling-stroke"
                  />
                  <circle
                    cx={lockedPosition.x}
                    cy={lockedPosition.y}
                    r={(lockedPosition.target.ring === 'now' ? 30 : 25) * blipScale}
                    vectorEffect="non-scaling-stroke"
                    fill="none"
                    stroke={KIND_COLOR[lockedPosition.target.kind].hex}
                    strokeWidth="1.4"
                    strokeOpacity="0.65"
                  />
                </g>
              )}

              {/* 7. SOLAR CORE (Compact, elegant star with animated coronal waves & breathing plasma core) */}
              <g
                onClick={(e) => {
                  e.stopPropagation();
                  if (bucketTargets.length > 0) openBucket();
                  else onOpenOmnibarModal?.();
                }}
                className="cursor-pointer group select-none"
                role="button"
                tabIndex={0}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.stopPropagation();
                    if (bucketTargets.length > 0) openBucket();
                    else onOpenOmnibarModal?.();
                  }
                }}
                aria-label={`Sun Core: ${bucketTargets.length} item(s) without a goal`}
              >
                <title>
                  {bucketTargets.length > 0
                    ? `Relie Solar Core · ${bucketTargets.length} unsorted item(s)${bucketUrgent ? ` (${bucketUrgent} need attention)` : ''}`
                    : 'Relie Solar Core · All systems nominal (Click to open omnibar)'}
                </title>

                {/* A. Outer Corona Ambient Aura (Soft breathing heat halo) */}
                <circle
                  r="28"
                  fill="url(#sunCoronaAura)"
                  className="animate-sun-aura pointer-events-none"
                />

                {/* B. Propagating Solar Waves (Subtle expanding plasma shockwaves) */}
                <g className="pointer-events-none" stroke="url(#sunWaveGrad)" fill="none">
                  <circle r="15" className="animate-sun-wave-1" />
                  <circle r="15" className="animate-sun-wave-2" />
                </g>

                {/* C. Urgent Solar Flare Alert Ripple (Active when urgent items need attention) */}
                {bucketUrgent > 0 && (
                  <circle
                    r="26"
                    fill="none"
                    stroke="#EF4444"
                    strokeWidth="1.2"
                    className="animate-blip-ripple pointer-events-none"
                  />
                )}

                {/* D. Dual Counter-Rotating Coronal Rings (Delicate celestial telemetry) */}
                <g className="pointer-events-none">
                  {/* Outer delicate segmented coronal halo */}
                  <circle
                    r="19"
                    fill="none"
                    stroke="#FB923C"
                    strokeWidth="1"
                    strokeOpacity="0.4"
                    strokeDasharray="4 6"
                    className="animate-sun-rotate-cw"
                  />
                  {/* Inner fine coronal orbit */}
                  <circle
                    r="16.5"
                    fill="none"
                    stroke="#FDE047"
                    strokeWidth="0.8"
                    strokeOpacity="0.45"
                    strokeDasharray="2 4"
                    className="animate-sun-rotate-ccw"
                  />
                </g>

                {/* E. Selected / Focused Ring when Unsorted Bucket is Open */}
                {bucketOpen && (
                  <circle
                    r="22"
                    fill="none"
                    stroke="#38BDF8"
                    strokeWidth="1.4"
                    strokeOpacity="0.8"
                    strokeDasharray="3 3"
                    className="animate-orbit-cw pointer-events-none"
                  />
                )}

                {/* F. Photosphere (Glowing Solar Core) */}
                <circle
                  r="13.5"
                  fill="url(#sunPhotosphere)"
                  filter="url(#sunCoreBloom)"
                  className="animate-sun-core transition-transform duration-300 group-hover:scale-110"
                />

                {/* G. Solar Chromosphere Rim Ring */}
                <circle
                  r="13.5"
                  fill="none"
                  stroke="#EA580C"
                  strokeWidth="1"
                  strokeOpacity="0.6"
                  className="pointer-events-none"
                />

                {/* H. White-Hot Incandescent Solar Nucleus */}
                <circle
                  r="5.5"
                  fill="#FFFFFF"
                  fillOpacity="0.95"
                  className="animate-sun-core pointer-events-none transition-opacity duration-300 group-hover:opacity-100"
                />
              </g>

              {ringTargets.length === 0 && (
                <text
                  x="0"
                  y={RING_RADIUS.now - 40}
                  textAnchor="middle"
                  fill="#CBD5E1"
                  fillOpacity="0.5"
                  className="font-mono text-[9px] uppercase tracking-widest pointer-events-none"
                >
                  No open goals
                </text>
              )}

              {/* 8. RADAR BLIPS (Staggered Multi-Track with Ripple Animations) */}
              {positionedTargets.map(({ target, x, y, queueRank }) => {
                const isLocked = currentTarget?.id === target.id;
                const isUrgent = target.ring === 'now';
                const isWorking = target.ring === 'run';
                const palette = KIND_COLOR[target.kind];
                const coreR = isUrgent ? 13.5 : isWorking ? 11 : 8.5;
                const arcR = isUrgent ? 19.5 : 15;

                const liveSessionsCount =
                  target.goalId != null
                    ? (goalRunning[target.goalId] ?? 0) || (target.goalObj?.liveSessions ?? 0)
                    : target.sessionId && sessions[target.sessionId]?.status === 'running'
                      ? 1
                      : 0;
                const isActivelyRunning =
                  liveSessionsCount > 0 ||
                  Boolean(target.sessionId && sessions[target.sessionId]?.status === 'running') ||
                  (target.kind === 'running' && isWorking) ||
                  (target.goalId != null && (target.goalStatus === 'working' || isWorking));
                const hasUnseen =
                  (target.goalId != null && (goalUnseen[target.goalId] ?? 0) > 0) ||
                  Boolean(target.sessionId && target.sessionId in unseen);

                // Use associated project name as primary label on radar circles; fallback to title
                const projectText = (target.project || target.goalObj?.project || '').trim();
                const displayLabel = projectText || target.title;
                const maxChars = view.z > 1.2 ? Math.min(48, Math.round(20 + (view.z - 1) * 14)) : 24;
                const label =
                  displayLabel.length > maxChars ? `${displayLabel.slice(0, maxChars - 1)}…` : displayLabel;
                const pillW = Math.max(50, Math.min(260, label.length * 7.2 + 18));

                // Sessions belonging to this goal / target
                const targetSessions: Session[] =
                  target.goalId != null
                    ? Object.values(sessions).filter((s) => s.goalId === target.goalId && s.status !== 'closed')
                    : target.sessionId && sessions[target.sessionId]
                      ? [sessions[target.sessionId]]
                      : [];
                const resolvedSessions: Session[] =
                  targetSessions.length > 0
                    ? targetSessions
                    : target.goalId != null
                      ? Object.values(sessions).filter((s) => s.goalId === target.goalId)
                      : [];
                const sortedSessions = [...resolvedSessions].sort((a, b) => {
                  const score = (s: Session) =>
                    s.status === 'running' ? 3 : s.id in unseen ? 2 : s.status === 'error' ? 1 : 0;
                  return score(b) - score(a) || (Date.parse(b.updatedAt) || 0) - (Date.parse(a.updatedAt) || 0);
                });
                const displayedSessions = sortedSessions.slice(0, 6);
                const sessCount = displayedSessions.length;
                const sessOrbitR = arcR + 7.5;
                const sessDotR = sessCount === 1 ? 4.2 : 3.4;

                // Orbit angles: 1 session -> 0 rad (floating right on the side); multiple -> distributed around sides
                const sessionAngles =
                  sessCount === 1
                    ? [0]
                    : sessCount === 2
                      ? [0, Math.PI]
                      : sessCount === 3
                        ? [-0.55, 0.55, Math.PI]
                        : sessCount === 4
                          ? [-0.55, 0.55, Math.PI - 0.55, Math.PI + 0.55]
                          : sessCount === 5
                            ? [-0.7, 0, 0.7, Math.PI - 0.6, Math.PI + 0.6]
                            : [-0.75, 0, 0.75, Math.PI - 0.75, Math.PI, Math.PI + 0.75];

                return (
                  <g
                    key={target.id}
                    style={{
                      transform: `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`,
                      transition: 'transform 0.55s cubic-bezier(0.22, 1, 0.36, 1)',
                    }}
                    onClick={(e) => {
                      e.stopPropagation();
                      setBucketOpen(false);
                      setCardDismissed(false);
                      setPinnedId(target.id);
                      setShowEvidence(false);
                      setHotChipIndex(-1);
                    }}
                    className="cursor-pointer group"
                  >
                    <g transform={`scale(${blipScale.toFixed(3)})`}>
                    <title>{`${target.title}${projectText ? ` (${projectText})` : ''}`}</title>
                    {/* A chat in this goal finished and you haven't opened it yet: green ripple + count */}
                    {hasUnseen && (
                      <>
                        <circle r={coreR + 5} fill="none" stroke="#34D399" strokeWidth="1.6" className="animate-done-ping" />
                        <circle r={coreR + 5} fill="none" stroke="#34D399" strokeWidth="1.6" className="animate-done-ping animate-done-ping-late" />
                        <circle r={coreR + 4} fill="rgba(52, 211, 153, 0.08)" stroke="#34D399" className="animate-done-breathe" />
                        <g transform={`translate(${coreR + 2}, ${-coreR - 2})`}>
                          <g className="animate-done-badge">
                            <circle r="7" fill="#34D399" />
                            <text textAnchor="middle" dy="3" fontSize="9" fontWeight="700" fill="#04070D">
                              {target.goalId != null ? (goalUnseen[target.goalId] ?? 1) : 1}
                            </text>
                          </g>
                        </g>
                      </>
                    )}

                    {/* Active running agent session: electric sky-blue sonar ping ripples + breathing aura ring + tech orbit + active badge */}
                    {isActivelyRunning && (
                      <>
                        <circle
                          r={coreR + 5}
                          fill="none"
                          stroke="#38BDF8"
                          strokeWidth="1.8"
                          className="animate-run-ping"
                        />
                        <circle
                          r={coreR + 5}
                          fill="none"
                          stroke="#38BDF8"
                          strokeWidth="1.8"
                          className="animate-run-ping animate-run-ping-late"
                        />
                        <circle
                          r={coreR + 4}
                          fill="rgba(56, 189, 248, 0.14)"
                          stroke="#38BDF8"
                          strokeWidth="1.8"
                          className="animate-run-breathe"
                        />
                        <circle
                          r={coreR + 7.5}
                          fill="none"
                          stroke="#38BDF8"
                          strokeWidth="1.2"
                          strokeDasharray="4 4"
                          strokeOpacity="0.8"
                          className="animate-run-orbit"
                        />
                        <g transform={`translate(${hasUnseen ? -coreR - 2 : coreR + 2}, ${-coreR - 2})`}>
                          <g className="animate-run-badge">
                            <circle r="7" fill="#38BDF8" />
                            {liveSessionsCount > 1 ? (
                              <text textAnchor="middle" dy="3" fontSize="8.5" fontWeight="800" fill="#04070D">
                                {liveSessionsCount}
                              </text>
                            ) : (
                              <polygon points="-2,-3 3,0 -2,3" fill="#04070D" />
                            )}
                          </g>
                        </g>
                      </>
                    )}

                    {/* Slow ripple on blips that need you or are working fallback when not actively running */}
                    {(isUrgent || (isWorking && !isActivelyRunning)) && (
                      <circle
                        r={coreR + 6}
                        fill="none"
                        stroke={palette.hex}
                        strokeWidth="1.2"
                        className="animate-blip-ripple"
                      />
                    )}

                    {/* Soft Aura Halo */}
                    <circle
                      r={isLocked ? coreR + 14 : isActivelyRunning ? coreR + 12 : coreR + 7}
                      fill={isActivelyRunning ? 'rgba(56, 189, 248, 0.65)' : palette.glow}
                      opacity={isLocked ? 0.62 : isActivelyRunning ? 0.75 : isUrgent ? 0.35 : 0.2}
                      className={isActivelyRunning ? 'animate-run-halo' : undefined}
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
                              : 'rgba(203, 213, 225, 0.2)';
                      return (
                        <path
                          key={i}
                          d={describeArc(arcR, a0, a0 + 56)}
                          fill="none"
                          stroke={segStroke}
                          strokeWidth={isUrgent ? 2.8 : 2}
                          strokeLinecap="round"
                        />
                      );
                    })}

                    {/* Core Node Circle */}
                    <circle
                      r={coreR}
                      fill={isActivelyRunning ? '#38BDF8' : palette.hex}
                      stroke="#05080F"
                      strokeWidth="1.8"
                      className={isActivelyRunning ? 'animate-run-core' : undefined}
                    />

                    {/* Queue Rank Number on Inner Ring */}
                    {queueRank !== null && (
                      <text
                        textAnchor="middle"
                        dominantBaseline="central"
                        fill="#05080F"
                        className="font-mono text-[10px] font-extrabold pointer-events-none"
                      >
                        {queueRank}
                      </text>
                    )}

                    {/* Session Satellites: 1 session -> floating right on the side; multiple -> orbiting around */}
                    {sessCount > 0 && (
                      <g className="session-satellites">
                        {/* Subtle orbital guide ring */}
                        <circle
                          r={sessOrbitR}
                          fill="none"
                          stroke={isActivelyRunning ? 'rgba(56, 189, 248, 0.28)' : 'rgba(255, 255, 255, 0.12)'}
                          strokeDasharray="2 3"
                          strokeWidth="0.8"
                          className="pointer-events-none"
                        />
                        {displayedSessions.map((s, idx) => {
                          const ang = sessionAngles[idx] ?? (idx * 2 * Math.PI) / sessCount;
                          const sx = sessOrbitR * Math.cos(ang);
                          const sy = sessOrbitR * Math.sin(ang);
                          const isSessRunning = s.status === 'running';
                          const isSessUnseen = s.id in unseen;
                          const isSessError = s.status === 'error';
                          const sessColor = isSessRunning
                            ? '#38BDF8'
                            : isSessUnseen
                              ? '#34D399'
                              : isSessError
                                ? '#FB7185'
                                : s.engine === 'claude'
                                  ? '#F59E0B'
                                  : s.engine === 'agy'
                                    ? '#60A5FA'
                                    : '#94A3B8';

                          return (
                            <g
                              key={s.id}
                              transform={`translate(${sx.toFixed(1)}, ${sy.toFixed(1)})`}
                              onClick={(e) => {
                                e.stopPropagation();
                                markSeen(s.id);
                                onOpenSession(s.id);
                              }}
                              className="cursor-pointer group/sess transition-transform hover:scale-125"
                            >
                              <title>{`${s.title || 'Session'} [${s.status.toUpperCase()}] · Click to open chat`}</title>
                              {/* Transparent hit area for easy clicking */}
                              <circle r={sessDotR + 4} fill="transparent" />

                              {/* Running sonar ping ripple */}
                              {isSessRunning && (
                                <circle
                                  r={sessDotR + 2.8}
                                  fill="none"
                                  stroke="#38BDF8"
                                  strokeWidth="1.2"
                                  className="animate-run-ping"
                                />
                              )}

                              {/* Unseen / finished pulse */}
                              {isSessUnseen && !isSessRunning && (
                                <circle
                                  r={sessDotR + 2.2}
                                  fill="none"
                                  stroke="#34D399"
                                  strokeWidth="1.2"
                                  className="animate-done-ping"
                                />
                              )}

                              {/* Satellite circle */}
                              <circle
                                r={sessDotR}
                                fill={sessColor}
                                stroke="#04070D"
                                strokeWidth="1.2"
                                className={
                                  isSessRunning
                                    ? 'animate-run-core'
                                    : isSessUnseen
                                      ? 'animate-done-breathe'
                                      : undefined
                                }
                              />

                              {/* Engine / status indicator dot in center for idle sessions */}
                              {!isSessRunning && !isSessUnseen && !isSessError && (
                                <circle r={sessDotR * 0.35} fill="#04070D" opacity="0.65" />
                              )}
                            </g>
                          );
                        })}
                      </g>
                    )}

                    {/* Sheer Translucent Floating Label Pill (Associated Project) */}
                    <g
                      transform={`translate(0, ${y >= 0 ? arcR + 14 : -(arcR + 13)})`}
                      className={`transition-opacity ${
                        isLocked || isUrgent || view.z > 1.5
                          ? 'opacity-100'
                          : visibleTargets.length > 14
                            ? 'opacity-45 group-hover:opacity-100'
                            : 'opacity-80 group-hover:opacity-100'
                      }`}
                    >
                      <rect
                        x={-pillW / 2}
                        y="-10"
                        width={pillW}
                        height="20"
                        rx="10"
                        fill="rgba(8, 13, 22, 0.68)"
                        stroke={isLocked ? palette.hex : isActivelyRunning ? '#38BDF8' : 'rgba(255, 255, 255, 0.18)'}
                        strokeWidth={isLocked ? '1.3' : isActivelyRunning ? '1.1' : '0.8'}
                      />
                      <text
                        textAnchor="middle"
                        dominantBaseline="central"
                        fill={isLocked ? '#FFFFFF' : isActivelyRunning ? '#BAE6FD' : '#E2E8F0'}
                        className="text-[9.5px] font-mono font-medium tracking-wide pointer-events-none"
                      >
                        {label}
                      </text>
                    </g>
                    </g>
                  </g>
                );
              })}
            </svg>
          </div>
          )}

          {/* Zoom is handled via mouse wheel and keyboard (+ / - / 0) */}
          {!inPlace && view.z > 1.01 && (
            <div className="absolute bottom-4 left-1/2 -translate-x-1/2 z-30 pointer-events-none font-mono text-[10px] text-white/45 tracking-wide">
              drag to pan · 0 resets
            </div>
          )}
        </div>

        {/* =============================================================== */}
        {/* DETAILS MODAL: the goal (or the Unsorted bucket) opens centered */}
        {/* over a blurred backdrop; the rings never move underneath.       */}
        {/* Esc / click on the backdrop = back to the overview.             */}
        {/* =============================================================== */}
        {inPlace && (
          <div
            aria-hidden="true"
            className="absolute inset-0 z-[35] cockpit-panel-backdrop animate-backdropIn cursor-pointer"
            title="Back to the overview (Esc)"
            onClick={goOverview}
          />
        )}
        {bucketOpen && !currentTarget && (
          <div className="absolute inset-0 z-40 flex items-center justify-center px-4 pt-14 pb-4 pointer-events-none">
            <section
              aria-label="Unsorted items"
              className="pointer-events-auto cockpit-glass-solid rounded-[26px] p-5 sm:p-6 w-full max-w-[720px] max-h-full overflow-y-auto animate-paneIn flex flex-col gap-3"
            >
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <Inbox className="w-4 h-4 text-sky-300" />
                    <h2 className="text-base font-semibold text-white">Unsorted</h2>
                    <span className="px-1.5 py-0.5 rounded-md bg-white/10 text-[10px] font-mono text-white/75">
                      {bucketTargets.length}
                    </span>
                  </div>
                  <p className="text-[11.5px] text-white/55 mt-1">
                    Everything that isn&apos;t tied to a goal, latest first: loose questions, chats, steps and priorities.
                  </p>
                </div>
                <button
                  type="button"
                  onClick={goOverview}
                  title="Back to the rings (Esc)"
                  aria-label="Back to the rings"
                  className="p-1.5 rounded-lg text-white/60 hover:text-white hover:bg-white/10 transition cursor-pointer shrink-0"
                >
                  <X className="w-4 h-4" />
                </button>
              </div>

              {bucketTargets.length === 0 ? (
                <p className="text-xs text-white/55 py-6 text-center">Nothing unsorted right now.</p>
              ) : (
                <ul className="flex flex-col gap-1.5">
                  {bucketTargets.map((t) => (
                    <li key={t.id} className="relative group">
                      {t.sessionId && (t.kind === 'idle' || t.kind === 'drift' || t.kind === 'running') && (
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            closeBucketSession(t);
                          }}
                          disabled={busyAction}
                          title={t.kind === 'running' ? 'Stop and close this chat' : 'Close this chat'}
                          aria-label={`Close ${t.title}`}
                          className="absolute right-9 top-1/2 -translate-y-1/2 z-10 p-1.5 rounded-lg text-white/45 hover:text-rose-200 hover:bg-rose-500/20 opacity-60 group-hover:opacity-100 focus:opacity-100 transition cursor-pointer disabled:opacity-30"
                        >
                          <X className="w-3.5 h-3.5" />
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => {
                          setCardDismissed(false);
                          setPinnedId(t.id);
                          setShowEvidence(false);
                          setHotChipIndex(-1);
                        }}
                        className="w-full text-left cockpit-glass-card rounded-2xl px-3 py-2.5 flex items-center gap-3 cursor-pointer"
                      >
                        <span
                          className={`w-2.5 h-2.5 rounded-full shrink-0 ${t.ring === 'now' ? 'animate-pulse' : ''}`}
                          style={{ background: KIND_COLOR[t.kind].hex }}
                        />
                        <span className="min-w-0 flex-1">
                          <span className="block text-[13px] text-white truncate">{t.title}</span>
                          <span className="block text-[10px] font-mono text-white/50 truncate uppercase tracking-wide">
                            {t.signal}
                          </span>
                        </span>
                        <span className="text-[10px] font-mono text-white/45 shrink-0">{t.project}</span>
                        {t.sessionId && (t.kind === 'idle' || t.kind === 'drift' || t.kind === 'running') && (
                          <span aria-hidden="true" className="w-6 shrink-0" />
                        )}
                        <ChevronRight className="w-3.5 h-3.5 text-white/40 shrink-0" />
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </div>
        )}

        {currentTarget && (
          <div className="absolute inset-0 z-40 flex items-center justify-center px-4 pt-14 pb-4 pointer-events-none">
          <aside
            key={currentTarget.id}
            onClick={(e) => e.stopPropagation()}
            aria-label={currentTarget.title}
            className="pointer-events-auto cockpit-glass-solid rounded-[26px] p-5 sm:p-6 w-full max-w-[720px] max-h-full overflow-y-auto animate-paneIn flex flex-col gap-3.5"
          >
            {bucketOpen && currentTarget.goalId == null && (
              <button
                type="button"
                onClick={() => {
                  setPinnedId(null);
                  setCardDismissed(true);
                }}
                className="self-start inline-flex items-center gap-1 text-[11px] font-mono text-sky-300/90 hover:text-sky-200 transition cursor-pointer"
              >
                <ChevronLeft className="w-3.5 h-3.5" /> Unsorted ({bucketTargets.length})
              </button>
            )}
            {/* 1. Top Header Bar: Signal & Status Badges + Prev/Next Cycle + Open Desk ↗ + Close */}
            <div className="flex items-center justify-between gap-2 flex-wrap">
              <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                <span
                  className={`px-2 py-0.5 rounded-md border text-[9.5px] font-mono font-semibold uppercase tracking-wider ${
                    KIND_COLOR[currentTarget.kind].badge
                  }`}
                >
                  {currentTarget.signal}
                </span>

                {currentTarget.goalStatus && (
                  <span
                    className={`px-2 py-0.5 rounded-md border text-[9.5px] font-mono uppercase ${
                      (GOAL_STATUS_BADGE[currentTarget.goalStatus] ?? GOAL_STATUS_BADGE.open).cls
                    }`}
                  >
                    {(GOAL_STATUS_BADGE[currentTarget.goalStatus] ?? GOAL_STATUS_BADGE.open).label}
                  </span>
                )}

                <button
                  type="button"
                  onClick={() => onFocusProject(currentTarget.project)}
                  title={`Open ${currentTarget.project} desk`}
                  className="px-2 py-0.5 rounded-md bg-white/[0.06] hover:bg-white/[0.14] border border-white/14 text-[10px] font-mono text-white/80 hover:text-white transition cursor-pointer"
                >
                  {currentTarget.project} ↗
                </button>
              </div>

              <div className="flex items-center gap-1 shrink-0">
                {visibleTargets.length > 1 && (
                  <div className="inline-flex items-center rounded-lg bg-white/[0.05] border border-white/10 p-0.5">
                    <button
                      type="button"
                      onClick={() => cycleTarget(-1)}
                      title="Previous target (K)"
                      className="p-1 text-white/65 hover:text-white cursor-pointer"
                    >
                      <ChevronLeft className="w-3.5 h-3.5" />
                    </button>
                    <span className="px-1 font-mono text-[9.5px] text-white/60 tabular-nums">
                      {currentTargetIdx + 1}/{visibleTargets.length}
                    </span>
                    <button
                      type="button"
                      onClick={() => cycleTarget(1)}
                      title="Next target (J)"
                      className="p-1 text-white/65 hover:text-white cursor-pointer"
                    >
                      <ChevronRight className="w-3.5 h-3.5" />
                    </button>
                  </div>
                )}

                <button
                  type="button"
                  onClick={() => {
                    if (currentTarget.sessionId) onOpenSession(currentTarget.sessionId);
                    else onFocusProject(currentTarget.project);
                  }}
                  title="Open Session or Project Desk (Hotkey: O)"
                  className="w-7 h-7 rounded-lg bg-white/[0.06] hover:bg-white/[0.15] border border-white/12 flex items-center justify-center text-white/80 hover:text-white transition cursor-pointer"
                >
                  <ArrowUpRight className="w-3.5 h-3.5" />
                </button>

                <button
                  type="button"
                  onClick={goOverview}
                  title="Back to the rings (Esc)"
                  className="w-7 h-7 rounded-lg bg-white/[0.05] hover:bg-white/[0.14] border border-white/10 flex items-center justify-center text-white/65 hover:text-white transition cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            </div>

            {/* 2. Title & Diagnosis Summary */}
            <div className="space-y-1.5">
              <h3 className="text-base font-light tracking-tight text-white leading-snug">
                {currentTarget.title}
              </h3>
              <p className="text-xs text-white/80 leading-relaxed">
                {currentTarget.diagnosis}
              </p>
            </div>

            {/* =========================================================== */}
            {/* 3A. INTERACTIVE AGENT QUESTION / PERMISSION DECISION DECK   */}
            {/* =========================================================== */}
            {currentTarget.approvalItem && (
              <div className="cockpit-glass-card rounded-2xl p-3.5 space-y-3 border border-amber-400/35">
                {currentTarget.approvalItem.tool === 'AskUserQuestion' ? (
                  (() => {
                    const a = currentTarget.approvalItem!;
                    const questions = (
                      Array.isArray(a.input.questions) ? a.input.questions : []
                    ) as QuestionItem[];
                    const answers = Object.fromEntries(
                      questions.map((q) => [
                        q.question,
                        questionTyped[q.question]?.trim() ||
                          (questionPicked[q.question] ?? []).join(', '),
                      ])
                    );
                    const complete = questions.every((q) => answers[q.question]);

                    const toggleOption = (q: QuestionItem, label: string) => {
                      setQuestionPicked((prev) => {
                        const cur = prev[q.question] ?? [];
                        const next = q.multiSelect
                          ? cur.includes(label)
                            ? cur.filter((l) => l !== label)
                            : [...cur, label]
                          : [label];
                        return { ...prev, [q.question]: next };
                      });
                    };

                    return (
                      <div className="space-y-3">
                        <div className="flex items-center justify-between text-[11px] font-mono text-amber-300">
                          <span className="inline-flex items-center gap-1.5 font-semibold">
                            <HelpCircle className="w-3.5 h-3.5" />
                            <span>AGENT QUESTION · CHOOSE OPTION</span>
                          </span>
                          {currentTarget.sessionId && (
                            <button
                              type="button"
                              onClick={() => onOpenSession(currentTarget.sessionId!)}
                              className="text-[10px] text-sky-300 hover:underline cursor-pointer"
                            >
                              Session ↗
                            </button>
                          )}
                        </div>

                        {questions.map((q) => (
                          <div key={q.question} className="space-y-2">
                            <p className="text-xs text-white font-medium leading-snug">
                              {q.header && (
                                <span className="text-[10px] font-mono uppercase text-amber-300/80 mr-1.5">
                                  [{q.header}]
                                </span>
                              )}
                              {q.question}
                            </p>
                            <div className="space-y-1.5">
                              {(q.options ?? []).map((o, idx) => {
                                const selected = (questionPicked[q.question] ?? []).includes(o.label);
                                const letter = String.fromCharCode(65 + idx);
                                return (
                                  <button
                                    key={o.label}
                                    type="button"
                                    disabled={busyAction}
                                    onClick={async () => {
                                      if (
                                        !q.multiSelect &&
                                        questions.length === 1 &&
                                        !questionTyped[q.question]?.trim()
                                      ) {
                                        setBusyAction(true);
                                        try {
                                          await postJson(`/api/approvals/${a.id}`, {
                                            allow: true,
                                            answers: { [q.question]: o.label },
                                          });
                                          markHandled(
                                            `approval-${a.id}`,
                                            `Answered "${o.label}" → agent resumed`
                                          );
                                        } finally {
                                          setBusyAction(false);
                                        }
                                      } else {
                                        toggleOption(q, o.label);
                                      }
                                    }}
                                    className={`w-full text-left rounded-xl p-2.5 border text-xs transition flex items-start gap-2.5 cursor-pointer ${
                                      selected
                                        ? 'bg-sky-500/25 text-white border-sky-400/60'
                                        : 'bg-black/25 text-white/90 border-white/12 hover:bg-white/[0.08] hover:border-white/25'
                                    }`}
                                  >
                                    <kbd className="px-1.5 py-0.5 rounded bg-white/10 border border-white/15 font-mono text-[10px] font-bold text-amber-300 shrink-0">
                                      {letter}
                                    </kbd>
                                    <div className="min-w-0 flex-1">
                                      <div className="font-medium leading-snug">{o.label}</div>
                                      {o.description && (
                                        <div className="text-[10.5px] text-white/55 mt-0.5">
                                          {o.description}
                                        </div>
                                      )}
                                    </div>
                                  </button>
                                );
                              })}
                            </div>
                            <input
                              value={questionTyped[q.question] ?? ''}
                              onChange={(e) =>
                                setQuestionTyped((t) => ({ ...t, [q.question]: e.target.value }))
                              }
                              placeholder="Or type your own custom answer…"
                              className="w-full bg-black/30 border border-white/14 rounded-xl px-3 py-1.5 text-xs text-white placeholder-white/40 focus:outline-none focus:border-sky-400"
                            />
                          </div>
                        ))}

                        <div className="flex items-center gap-2 pt-1">
                          <button
                            type="button"
                            disabled={busyAction || !complete}
                            onClick={async () => {
                              setBusyAction(true);
                              try {
                                await postJson(`/api/approvals/${a.id}`, { allow: true, answers });
                                markHandled(`approval-${a.id}`, 'Submitted answer → agent resumed');
                              } finally {
                                setBusyAction(false);
                              }
                            }}
                            className="px-3.5 py-1.5 rounded-xl bg-sky-400 hover:bg-sky-300 disabled:opacity-40 text-[#04070D] font-mono text-xs font-bold inline-flex items-center gap-1.5 cursor-pointer"
                          >
                            <Check className="w-3.5 h-3.5" /> Submit Answer
                          </button>
                          <button
                            type="button"
                            disabled={busyAction}
                            onClick={async () => {
                              setBusyAction(true);
                              try {
                                await postJson(`/api/approvals/${a.id}`, {
                                  allow: false,
                                  message:
                                    'The user skipped the question; decide yourself or ask in your reply.',
                                });
                                markHandled(`approval-${a.id}`, 'Skipped question');
                              } finally {
                                setBusyAction(false);
                              }
                            }}
                            className="px-3 py-1.5 rounded-xl bg-white/[0.06] hover:bg-white/[0.12] border border-white/12 text-xs text-white/75 cursor-pointer"
                          >
                            Skip
                          </button>
                        </div>
                      </div>
                    );
                  })()
                ) : (
                  /* Tool Permission Approval UI */
                  <div className="space-y-2.5">
                    <div className="flex items-center gap-1.5 text-xs font-semibold text-amber-300">
                      <ShieldQuestion className="w-4 h-4" />
                      <span>Agent requests permission for {currentTarget.approvalItem.tool}</span>
                    </div>
                    <pre className="whitespace-pre-wrap break-all font-mono text-[11px] text-white/90 bg-black/35 border border-white/12 rounded-xl p-2.5 max-h-40 overflow-y-auto">
                      {String(
                        currentTarget.approvalItem.input.command ??
                          currentTarget.approvalItem.input.file_path ??
                          currentTarget.approvalItem.input.path ??
                          JSON.stringify(currentTarget.approvalItem.input, null, 2)
                      )}
                    </pre>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        disabled={busyAction}
                        onClick={async () => {
                          setBusyAction(true);
                          try {
                            await postJson(`/api/approvals/${currentTarget.approvalItem!.id}`, {
                              allow: true,
                            });
                            markHandled(
                              `approval-${currentTarget.approvalItem!.id}`,
                              `Allowed ${currentTarget.approvalItem!.tool}`
                            );
                          } finally {
                            setBusyAction(false);
                          }
                        }}
                        className="px-3.5 py-1.5 rounded-xl bg-emerald-400 hover:bg-emerald-300 text-[#04070D] font-mono text-xs font-bold inline-flex items-center gap-1.5 cursor-pointer"
                      >
                        <Check className="w-3.5 h-3.5" /> Allow
                      </button>
                      <button
                        type="button"
                        disabled={busyAction}
                        onClick={async () => {
                          setBusyAction(true);
                          try {
                            await postJson(`/api/approvals/${currentTarget.approvalItem!.id}`, {
                              allow: false,
                            });
                            markHandled(
                              `approval-${currentTarget.approvalItem!.id}`,
                              `Denied ${currentTarget.approvalItem!.tool}`
                            );
                          } finally {
                            setBusyAction(false);
                          }
                        }}
                        className="px-3.5 py-1.5 rounded-xl bg-[#FD6E6E]/20 hover:bg-[#FD6E6E]/30 border border-[#FD6E6E]/45 text-[#FE8585] font-mono text-xs font-semibold inline-flex items-center gap-1.5 cursor-pointer"
                      >
                        <X className="w-3.5 h-3.5" /> Deny
                      </button>
                    </div>
                  </div>
                )}
              </div>
            )}

            {/* =========================================================== */}
            {/* 3B. GOAL DETAILS, STATUS TELEMETRY, CHAIN BAR & CONTROLS    */}
            {/* =========================================================== */}
            {(currentTarget.goalObj || currentTarget.goalTitle || currentTarget.doneWhen || currentTarget.nonGoals) && (
              <div className="cockpit-glass-card rounded-2xl p-3 space-y-2.5 text-[11.5px]">
                {(() => {
                  const g = currentTarget.goalObj;
                  const chainDone = g ? (g.sessions > 0 ? Math.min(g.depth + 1, g.maxDepth) : 0) : 0;
                  const chainMax = g ? g.maxDepth || 4 : 4;
                  const openCount = currentTarget.proposalsList?.length ?? g?.openProposals ?? 0;

                  return (
                    <>
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex items-center gap-2 min-w-0">
                          <span className="w-7 h-7 rounded-xl bg-white/[0.06] border border-white/12 flex items-center justify-center text-amber-300 shrink-0">
                            <Target className="w-3.5 h-3.5" />
                          </span>
                          <div className="min-w-0">
                            <div className="text-[10px] font-mono uppercase tracking-wider text-white/55">
                              {g ? `Goal #${g.id} · ${g.sessions} sessions` : 'Mission Scope'}
                            </div>
                            <div className="text-xs font-semibold text-white truncate">
                              {g?.title || currentTarget.goalTitle}
                            </div>
                          </div>
                        </div>

                        {g && (
                          <div className="flex items-center gap-1 shrink-0">
                            <button
                              type="button"
                              onClick={() =>
                                setGoalDialog({
                                  mode: 'edit',
                                  goalId: g.id,
                                  title: g.title,
                                  doneWhen: g.doneWhen ?? '',
                                  nonGoals: g.nonGoals ?? '',
                                  project: g.project,
                                })
                              }
                              title="Edit goal title, Done when & Out of scope"
                              className="px-2 py-1 rounded-lg bg-white/[0.06] hover:bg-white/[0.12] border border-white/10 text-[10px] font-mono text-white/80 hover:text-white inline-flex items-center gap-1 cursor-pointer"
                            >
                              <Pencil className="w-3 h-3" /> Edit
                            </button>
                            <button
                              type="button"
                              onClick={() => setShowGoalHistory((v) => !v)}
                              title="View goal lifecycle events history"
                              className={`px-2 py-1 rounded-lg border text-[10px] font-mono inline-flex items-center gap-1 cursor-pointer ${
                                showGoalHistory
                                  ? 'bg-sky-500/20 border-sky-400/50 text-sky-200'
                                  : 'bg-white/[0.06] hover:bg-white/[0.12] border-white/10 text-white/80'
                              }`}
                            >
                              <History className="w-3 h-3" /> History
                            </button>
                          </div>
                        )}
                      </div>

                      {currentTarget.doneWhen && (
                        <div className="rounded-xl bg-black/25 border border-white/10 px-2.5 py-1.5">
                          <div className="text-[9.5px] font-mono uppercase tracking-wider text-emerald-300/90">
                            Done when
                          </div>
                          <p className="text-xs text-white/90 mt-0.5 break-words">
                            {currentTarget.doneWhen}
                          </p>
                        </div>
                      )}

                      {currentTarget.nonGoals && (
                        <div className="rounded-xl bg-black/25 border border-white/10 px-2.5 py-1.5">
                          <div className="text-[9.5px] font-mono uppercase tracking-wider text-[#FE8585]/90">
                            Out of scope
                          </div>
                          <p className="text-xs text-white/80 mt-0.5 break-words">
                            {currentTarget.nonGoals}
                          </p>
                        </div>
                      )}

                      {g && (
                        <div className="space-y-1.5 pt-0.5">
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
                              {openCount}/{g.maxOpen || 3} open steps
                            </span>
                          </div>

                          {/* Goal Action Bar: New Chat + Close Goal */}
                          <div className="flex items-center gap-1.5 pt-1">
                            <button
                              type="button"
                              onClick={() =>
                                setNewGoalChatText((prev) => (prev === null ? '' : null))
                              }
                              className="px-2.5 py-1 rounded-xl bg-sky-500/15 hover:bg-sky-500/25 border border-sky-400/35 text-sky-200 text-[10.5px] font-mono inline-flex items-center gap-1 cursor-pointer"
                            >
                              <MessageSquarePlus className="w-3 h-3" /> New chat for goal
                            </button>
                            <button
                              type="button"
                              onClick={() =>
                                setGoalDialog({
                                  mode: 'close',
                                  goalId: g.id,
                                  title: g.title,
                                  doneWhen: g.doneWhen,
                                  openSteps: openCount,
                                  project: g.project,
                                })
                              }
                              className="ml-auto px-2.5 py-1 rounded-xl bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/35 text-emerald-200 text-[10.5px] font-mono inline-flex items-center gap-1 cursor-pointer"
                            >
                              <CheckCircle2 className="w-3 h-3" /> Close goal
                            </button>
                          </div>

                          {/* Inline New Chat for Goal Form */}
                          {newGoalChatText !== null && (
                            <form
                              onSubmit={async (e) => {
                                e.preventDefault();
                                setBusyAction(true);
                                try {
                                  // '' keeps the last chat's agent and model; a model id of '' means the CLI default.
                                  const [pickEngine, pickModel] = newGoalChatAgent
                                    ? newGoalChatAgent.split('|')
                                    : [undefined, undefined];
                                  const res = await fetch(`/api/goals/${g.id}/start`, {
                                    method: 'POST',
                                    headers: { 'Content-Type': 'application/json' },
                                    body: JSON.stringify({
                                      prompt: newGoalChatText.trim(),
                                      engine: pickEngine,
                                      model: pickEngine ? pickModel || 'default' : undefined,
                                    }),
                                  });
                                  if (!res.ok)
                                    throw new Error((await res.text()) || `HTTP ${res.status}`);
                                  setNewGoalChatText(null);
                                  afterAction(
                                    currentTarget.id,
                                    `Started new chat for Goal #${g.id}`
                                  );
                                } finally {
                                  setBusyAction(false);
                                }
                              }}
                              className="pt-1.5 space-y-1.5"
                            >
                              <textarea
                                autoFocus
                                rows={2}
                                value={newGoalChatText}
                                onChange={(e) => setNewGoalChatText(e.target.value)}
                                onPaste={(e) =>
                                  pasteImages(
                                    e,
                                    (ref) => setNewGoalChatText((cur) => withPiece(cur ?? '', ref)),
                                    showToast
                                  )
                                }
                                onKeyDown={(e) => {
                                  if (chatEnter(e) === 'send') e.currentTarget.form?.requestSubmit();
                                }}
                                placeholder="Instructions for new goal chat (leave empty to auto-advance toward Done when)…"
                                className="w-full bg-black/35 border border-white/15 rounded-xl px-2.5 py-1.5 text-xs text-white placeholder-white/40 focus:outline-none focus:border-sky-400 resize-none"
                              />
                              <div className="flex items-center justify-end gap-1.5">
                                <select
                                  value={newGoalChatAgent}
                                  onChange={(e) => setNewGoalChatAgent(e.target.value)}
                                  title="Agent and model for the new chat"
                                  aria-label="Agent and model for the new chat"
                                  className="mr-auto max-w-[60%] bg-black/35 border border-white/15 rounded-lg px-2 py-1 text-[10.5px] font-mono text-white/80 focus:outline-none focus:border-sky-400 cursor-pointer"
                                >
                                  <option value="" className="bg-[#0B1220]">
                                    Agent · model: same as last chat
                                  </option>
                                  <optgroup label="Claude" className="bg-[#0B1220]">
                                    {CLAUDE_MODELS.map((m) => (
                                      <option key={`c-${m.id}`} value={`claude|${m.id}`} className="bg-[#0B1220]">
                                        ⚡ Claude · {m.id ? m.label : 'Default model'}
                                      </option>
                                    ))}
                                  </optgroup>
                                  <optgroup label="Antigravity (agy)" className="bg-[#0B1220]">
                                    {AGY_MODELS.map((m) => (
                                      <option key={`a-${m.id}`} value={`agy|${m.id}`} className="bg-[#0B1220]">
                                        🌀 agy · {m.id ? m.label : 'Default model'}
                                      </option>
                                    ))}
                                  </optgroup>
                                </select>
                                <button
                                  type="button"
                                  onClick={() => setNewGoalChatText(null)}
                                  className="px-2.5 py-1 rounded-lg text-[10px] font-mono text-white/60 hover:text-white cursor-pointer"
                                >
                                  Cancel
                                </button>
                                <button
                                  type="submit"
                                  disabled={busyAction}
                                  className="px-3 py-1 rounded-lg bg-sky-400 text-[#04070D] font-mono text-[10.5px] font-bold inline-flex items-center gap-1 cursor-pointer"
                                >
                                  <Play className="w-3 h-3" /> Start chat
                                </button>
                              </div>
                            </form>
                          )}

                          {/* The goal's chats: running, just finished (glows until opened), failed, viewed */}
                          <GoalSessions goalId={g.id} sessions={sessions} onOpen={onOpenSession} />

                          {/* Goal Lifecycle Events History */}
                          {showGoalHistory && (
                            <div className="rounded-xl bg-black/35 border border-white/10 p-2.5 space-y-1 max-h-40 overflow-y-auto">
                              <div className="text-[9.5px] font-mono uppercase tracking-wider text-sky-300">
                                Goal Events History
                              </div>
                              {goalEvents.length === 0 ? (
                                <div className="text-[10.5px] text-white/50">No events logged yet.</div>
                              ) : (
                                [...goalEvents].reverse().map((ev) => (
                                  <div
                                    key={ev.id}
                                    className="flex items-baseline gap-2 text-[10px] font-mono leading-snug"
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
                      )}
                    </>
                  );
                })()}
              </div>
            )}

            {/* =========================================================== */}
            {/* 3C. PROPOSED STEPS & GATES DECISION CHOOSER                 */}
            {/* Includes Engine Switcher, +Context Editor, Make Goal, Skip  */}
            {/* =========================================================== */}
            {currentTarget.proposalsList && currentTarget.proposalsList.length > 0 && (
              <div className="space-y-2">
                <div className="flex items-center justify-between text-[10px] font-mono uppercase tracking-wider text-white/65">
                  <span>
                    Choose Decision / Next Step ({currentTarget.proposalsList.length})
                  </span>
                  {currentTarget.proposalsList.length > 1 && (
                    <button
                      type="button"
                      onClick={async () => {
                        for (const p of currentTarget.proposalsList!) {
                          await apiCall('DELETE', `/api/proposals/${p.id}`);
                        }
                        afterAction(currentTarget.id, 'Dismissed all proposed steps');
                      }}
                      className="text-white/50 hover:text-[#FE8585] cursor-pointer"
                    >
                      Skip all
                    </button>
                  )}
                </div>

                <div className="space-y-2 max-h-[340px] overflow-y-auto pr-0.5">
                  {currentTarget.proposalsList.map((prop, idx) => {
                    const parsed = parseStepCategory(plain(prop.text));
                    const isGate = prop.kind === 'gate';
                    const isDone = prop.kind === 'done';
                    const isReview = prop.kind === 'review';
                    const isEditing = editingProposalId === prop.id;
                    const customText = proposalDetails[prop.id] ?? '';
                    const hasCustom = customText.trim().length > 0;
                    const curEngine =
                      proposalEngines[prop.id] ?? (prop.engine === 'agy' ? 'agy' : engine);
                    const isLong = parsed.cleanText.length > 135;
                    const expanded = !!expandedProposals[prop.id];

                    return (
                      <div
                        key={prop.id}
                        className="cockpit-glass-card rounded-2xl p-3 space-y-2 border border-white/12 hover:border-white/25"
                      >
                        <div className="flex items-start gap-2">
                          <kbd className="px-1.5 py-0.5 rounded-md bg-white/10 border border-white/15 font-mono text-[10px] font-bold text-amber-300 shrink-0 mt-0.5">
                            {idx < 3 ? idx + 1 : '▶'}
                          </kbd>
                          <div className="min-w-0 flex-1 space-y-1">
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
                                : `${parsed.cleanText.slice(0, 135)}…`}
                              {isLong && (
                                <button
                                  type="button"
                                  onClick={() =>
                                    setExpandedProposals((prev) => ({
                                      ...prev,
                                      [prop.id]: !prev[prop.id],
                                    }))
                                  }
                                  className="ml-1.5 text-[10.5px] font-mono text-sky-300 hover:underline cursor-pointer"
                                >
                                  {expanded ? 'Less' : 'More'}
                                </button>
                              )}
                            </p>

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

                        {/* Decision Action Bar for this Proposed Step */}
                        <div className="flex items-center justify-between gap-1.5 pt-1.5 border-t border-white/10 flex-wrap">
                          <button
                            type="button"
                            onClick={async () => {
                              await apiCall('DELETE', `/api/proposals/${prop.id}`);
                              fetchRadarData();
                            }}
                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg text-[10px] font-mono text-white/55 hover:text-[#FE8585] hover:bg-white/[0.06] cursor-pointer"
                          >
                            <X className="w-3 h-3" /> Dismiss
                          </button>

                          <div className="flex items-center gap-1.5 flex-wrap ml-auto">
                            {/* Switch Engine (claude vs agy) */}
                            <button
                              type="button"
                              onClick={() =>
                                setProposalEngines((prev) => ({
                                  ...prev,
                                  [prop.id]: curEngine === 'claude' ? 'agy' : 'claude',
                                }))
                              }
                              title="Click to switch engine (claude / agy)"
                              className={`px-2 py-0.5 rounded-lg text-[10px] font-mono font-semibold border transition cursor-pointer inline-flex items-center gap-1 ${
                                curEngine === 'agy'
                                  ? 'bg-sky-500/15 text-sky-200 border-sky-400/35'
                                  : 'bg-orange-500/15 text-orange-200 border-orange-400/35'
                              }`}
                            >
                              <span>{curEngine === 'claude' ? '⚡' : '🌀'}</span>
                              <span>{curEngine}</span>
                            </button>

                            {/* Add Custom Context / Instructions */}
                            <button
                              type="button"
                              onClick={() =>
                                setEditingProposalId(isEditing ? null : prop.id)
                              }
                              className={`px-2 py-0.5 rounded-lg text-[10px] font-mono border transition cursor-pointer inline-flex items-center gap-1 ${
                                isEditing || hasCustom
                                  ? 'bg-sky-500/20 text-sky-200 border-sky-400/45'
                                  : 'bg-white/[0.05] text-white/70 border-white/12 hover:text-white'
                              }`}
                            >
                              <MessageSquarePlus className="w-3 h-3" />
                              <span>{hasCustom ? 'Context' : '+ Context'}</span>
                            </button>

                            {/* Promote Step to a Tracked Goal */}
                            {!prop.goal && (prop.kind ?? 'step') === 'step' && (
                              <button
                                type="button"
                                onClick={() =>
                                  setGoalDialog({
                                    mode: 'create',
                                    proposalId: prop.id,
                                    title: parsed.cleanText,
                                    project: prop.project,
                                  })
                                }
                                title="Promote this step into a tracked Goal with Done-when criteria"
                                className="px-2 py-0.5 rounded-lg bg-white/[0.05] hover:bg-amber-500/20 border border-white/12 hover:border-amber-400/45 text-[10px] font-mono text-white/75 hover:text-amber-200 inline-flex items-center gap-1 cursor-pointer"
                              >
                                <Target className="w-3 h-3" /> Goal
                              </button>
                            )}

                            {/* Approve & Launch Step */}
                            <button
                              type="button"
                              disabled={busyAction}
                              onClick={async () => {
                                setBusyAction(true);
                                try {
                                  const res = await fetch(
                                    `/api/proposals/${prop.id}/approve`,
                                    {
                                      method: 'POST',
                                      headers: { 'Content-Type': 'application/json' },
                                      body: JSON.stringify({
                                        details: customText.trim() || undefined,
                                        engine: curEngine,
                                      }),
                                    }
                                  );
                                  if (!res.ok)
                                    throw new Error(
                                      (await res.text()) || `HTTP ${res.status}`
                                    );
                                  afterAction(
                                    currentTarget.id,
                                    `Launched (${curEngine}): ${parsed.cleanText.slice(0, 38)}…`
                                  );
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

                        {/* Expandable Custom Context / Instructions Editor */}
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
                            <div className="flex justify-end gap-1.5">
                              <button
                                type="button"
                                onClick={() => setEditingProposalId(null)}
                                className="px-2 py-0.5 text-[10px] font-mono text-white/60 hover:text-white cursor-pointer"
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

            {/* =========================================================== */}
            {/* 3D. PRIORITY TASK DECISION & STATUS CONTROLS                */}
            {/* =========================================================== */}
            {currentTarget.taskObj && (
              <div className="cockpit-glass-card rounded-2xl p-3 space-y-2.5 border border-white/12">
                {(() => {
                  const t = currentTarget.taskObj!;
                  const lbl = dueLabel(t.due, today(), t.dueTime);
                  const linkedAgent = t.sessionId ? sessions[t.sessionId] : undefined;

                  return (
                    <>
                      <div className="flex items-center justify-between gap-2 flex-wrap">
                        <span className="text-[10px] font-mono uppercase tracking-wider text-white/60">
                          Priority Task Controls
                        </span>
                        {lbl && (
                          <span className="px-2 py-0.5 rounded-md bg-orange-500/15 border border-orange-400/40 text-orange-300 font-mono text-[10px]">
                            {lbl.text}
                          </span>
                        )}
                      </div>

                      {/* Priority Level Selector (P1 / P2 / P3) */}
                      <div className="grid grid-cols-3 gap-1.5">
                        {([1, 2, 3] as const).map((pLevel) => {
                          const active = t.priority === pLevel;
                          return (
                            <button
                              key={pLevel}
                              type="button"
                              onClick={async () => {
                                await apiCall('PATCH', `/api/tasks/${t.id}`, { priority: pLevel });
                                fetchRadarData();
                                showToast(`Set priority to P${pLevel}`);
                              }}
                              className={`py-1.5 px-2 rounded-xl border font-mono text-[10.5px] transition cursor-pointer ${
                                active
                                  ? PRIORITY_META[pLevel].cls + ' font-bold'
                                  : 'bg-white/[0.04] border-white/10 text-white/55 hover:text-white'
                              }`}
                            >
                              {PRIORITY_META[pLevel].label}
                            </button>
                          );
                        })}
                      </div>

                      {/* Linked Agent Session Status */}
                      {t.sessionId && (
                        <button
                          type="button"
                          onClick={() => onOpenSession(t.sessionId!)}
                          className="w-full rounded-xl bg-black/25 hover:bg-black/40 border border-white/12 px-3 py-2 flex items-center justify-between text-xs cursor-pointer"
                        >
                          <span className="inline-flex items-center gap-2 text-white/85">
                            <Bot className="w-3.5 h-3.5 text-sky-300" />
                            <span>
                              {!linkedAgent
                                ? 'Agent session closed'
                                : linkedAgent.status === 'running'
                                  ? 'Agent actively working…'
                                  : linkedAgent.status === 'error'
                                    ? 'Agent halted with error'
                                    : 'Agent completed turn'}
                            </span>
                          </span>
                          <span className="font-mono text-[10px] text-sky-300">Open ↗</span>
                        </button>
                      )}

                      {/* Hire Agent with Engine Choice + Mark Done + Delete */}
                      <div className="flex items-center gap-1.5 flex-wrap pt-1">
                        <button
                          type="button"
                          onClick={() =>
                            setTaskCustomEngine((e) => (e === 'claude' ? 'agy' : 'claude'))
                          }
                          className="px-2.5 py-1.5 rounded-xl bg-white/[0.06] border border-white/12 font-mono text-[10.5px] text-white/85 hover:text-white cursor-pointer"
                        >
                          {taskCustomEngine === 'claude' ? '⚡ claude' : '🌀 agy'}
                        </button>
                        <button
                          type="button"
                          disabled={busyAction}
                          onClick={async () => {
                            setBusyAction(true);
                            try {
                              const sid = await actions.create(
                                `p:${currentTarget.project} Work on this priority task: "${t.title}"${
                                  t.due ? ` (due ${t.due})` : ''
                                }.`
                              );
                              await apiCall('PATCH', `/api/tasks/${t.id}`, { sessionId: sid });
                              markHandled(currentTarget.id, `Hired agent for ${t.title}`);
                            } finally {
                              setBusyAction(false);
                            }
                          }}
                          className="flex-1 px-3 py-1.5 rounded-xl bg-sky-400 hover:bg-sky-300 text-[#04070D] font-mono text-[11px] font-bold inline-flex items-center justify-center gap-1.5 cursor-pointer"
                        >
                          <Bot className="w-3.5 h-3.5" /> Hire Agent
                        </button>
                        <button
                          type="button"
                          onClick={async () => {
                            await apiCall('PATCH', `/api/tasks/${t.id}`, { done: true });
                            markHandled(currentTarget.id, `Completed: ${t.title}`);
                          }}
                          className="px-2.5 py-1.5 rounded-xl bg-emerald-500/20 hover:bg-emerald-500/30 border border-emerald-400/40 text-emerald-200 font-mono text-[11px] inline-flex items-center gap-1 cursor-pointer"
                        >
                          <Check className="w-3.5 h-3.5" /> Done
                        </button>
                        <button
                          type="button"
                          onClick={async () => {
                            await apiCall('DELETE', `/api/tasks/${t.id}`);
                            markHandled(currentTarget.id, `Deleted task: ${t.title}`);
                          }}
                          title="Delete task"
                          className="p-1.5 rounded-xl bg-white/[0.05] hover:bg-[#FD6E6E]/20 border border-white/10 text-white/55 hover:text-[#FE8585] cursor-pointer"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </>
                  );
                })()}
              </div>
            )}

            {/* 4. One-Tap Prescription Chips (when not already shown as proposalsList/approval/taskObj) */}
            {(!currentTarget.proposalsList || currentTarget.proposalsList.length === 0) &&
              !currentTarget.approvalItem &&
              !currentTarget.taskObj &&
              !currentTarget.goalObj /* a goal's actions live in its card above: one layout with or without steps */ &&
              currentTarget.chips.length > 0 && (
                <div className="space-y-1.5">
                  <div className="text-[10px] font-mono uppercase tracking-wider text-white/55">
                    Quick Decisions (1–3 or Tab to edit)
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
                              ? 'bg-sky-500/25 border-sky-400 text-white'
                              : 'cockpit-glass-card text-white/90 hover:bg-white/[0.10]'
                          }`}
                        >
                          <kbd className="px-1.5 py-0.2 rounded bg-white/10 border border-white/15 font-mono text-[10px] font-bold text-amber-300 shrink-0">
                            {idx + 1}
                          </kbd>
                          <span className="truncate flex-1 font-medium">{chip.label}</span>
                          <span className="text-[10px] font-mono text-white/50 shrink-0">
                            {chip.source}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

            {/* 5. Direct Steer: only while this target's session is actually running */}
            {currentTarget.sessionId && sessions[currentTarget.sessionId]?.status === 'running' && (
            <form
              onSubmit={(e) => {
                e.preventDefault();
                submitDirectSteer(steerInput);
              }}
              className="flex items-center gap-2 pt-0.5 mt-auto"
            >
              <input
                ref={steerInputRef}
                value={steerInput}
                onChange={(e) => setSteerInput(e.target.value)}
                onPaste={(e) =>
                  pasteImages(e, (ref) => setSteerInput((cur) => withPiece(cur, ref)), showToast)
                }
                placeholder={`Steer ${currentTarget.project} directly…`}
                className="flex-1 bg-black/30 backdrop-blur-md border border-white/14 rounded-2xl px-3 py-2 text-xs text-white placeholder-white/45 focus:outline-none focus:border-white/35"
              />
              <button
                type="submit"
                disabled={busyAction || !steerInput.trim()}
                className="px-3.5 py-2 rounded-2xl bg-[#FD6E6E]/90 hover:bg-[#FE8585] disabled:opacity-35 text-[#04070D] font-mono text-xs font-bold inline-flex items-center gap-1.5 transition cursor-pointer shrink-0"
              >
                <Send className="w-3 h-3" />
                <span>Send</span>
              </button>
            </form>
            )}

            {/* 6. Evidence & Logs Footer Row */}
            <div className="flex items-center justify-between gap-2 pt-1.5 border-t border-white/10 text-[10px] font-mono text-white/55">
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => setShowEvidence((v) => !v)}
                  className={`px-2 py-1 rounded-lg border cursor-pointer transition ${
                    showEvidence
                      ? 'bg-sky-500/20 border-sky-400/40 text-sky-200'
                      : 'bg-white/[0.05] hover:bg-white/[0.12] border-white/10 text-white/75 hover:text-white'
                  }`}
                >
                  <kbd className="mr-1 text-sky-300">E</kbd>
                  {showEvidence ? 'Hide evidence' : 'Evidence & Logs'}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setSnoozedIds((prev) => new Set(prev).add(currentTarget.id));
                    setPinnedId(null);
                    showToast(`Snoozed "${currentTarget.title}"`);
                  }}
                  className="px-2 py-1 rounded-lg bg-white/[0.05] hover:bg-white/[0.12] border border-white/10 text-white/75 hover:text-white cursor-pointer"
                >
                  <kbd className="mr-1 text-sky-300">S</kbd>Snooze
                </button>
              </div>
              <span>
                <kbd className="text-white/75">J/K</kbd> cycle ·{' '}
                <kbd className="text-white/75">O</kbd> desk
              </span>
            </div>

            {showEvidence && (
              <div
                ref={evidenceRef}
                className={`cockpit-glass-card rounded-2xl p-3.5 sm:p-4 text-[11px] font-mono text-white/80 space-y-2.5 transition-all duration-200 border border-white/15 shadow-2xl ${
                  evidenceExpanded ? 'min-h-[360px] max-h-[68vh]' : 'min-h-[220px] max-h-[420px]'
                } overflow-y-auto flex flex-col`}
              >
                {/* Header row with Title, count, copy, expand/collapse, close */}
                <div className="flex items-center justify-between gap-2 pb-2 border-b border-white/10 shrink-0 sticky top-0 bg-[#0B1220]/80 backdrop-blur-md z-10 -mx-1 px-1 pt-0.5">
                  <div className="flex items-center gap-2 min-w-0">
                    <span className="w-5 h-5 rounded-md bg-sky-500/20 text-sky-300 flex items-center justify-center shrink-0">
                      <FileText className="w-3 h-3" />
                    </span>
                    <span className="text-[11px] font-bold uppercase tracking-wider text-white truncate">
                      Evidence & Logs
                    </span>
                    <span className="px-1.5 py-0.2 rounded bg-white/10 text-[9.5px] text-white/60 shrink-0 font-mono">
                      {currentTarget.evidence.length} {currentTarget.evidence.length === 1 ? 'item' : 'items'}
                    </span>
                  </div>

                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      type="button"
                      onClick={() => {
                        const text = [
                          currentTarget.diffStat,
                          ...currentTarget.evidence,
                        ]
                          .filter(Boolean)
                          .join('\n\n');
                        navigator.clipboard.writeText(text);
                        setEvidenceCopied(true);
                        setTimeout(() => setEvidenceCopied(false), 2000);
                      }}
                      title="Copy evidence to clipboard"
                      className="px-2 py-1 rounded-lg bg-white/[0.06] hover:bg-white/[0.12] border border-white/10 text-white/70 hover:text-white transition flex items-center gap-1 text-[10px] cursor-pointer"
                    >
                      {evidenceCopied ? (
                        <>
                          <Check className="w-3 h-3 text-emerald-400" />
                          <span className="text-emerald-400">Copied</span>
                        </>
                      ) : (
                        <>
                          <Copy className="w-3 h-3" />
                          <span>Copy</span>
                        </>
                      )}
                    </button>

                    <button
                      type="button"
                      onClick={() => setEvidenceExpanded((v) => !v)}
                      title={evidenceExpanded ? 'Restore height' : 'Expand full height'}
                      className="p-1 rounded-lg bg-white/[0.06] hover:bg-white/[0.12] border border-white/10 text-white/70 hover:text-white transition cursor-pointer"
                    >
                      {evidenceExpanded ? (
                        <Minimize2 className="w-3 h-3" />
                      ) : (
                        <Maximize2 className="w-3 h-3" />
                      )}
                    </button>

                    <button
                      type="button"
                      onClick={() => setShowEvidence(false)}
                      title="Hide evidence (E)"
                      className="p-1 rounded-lg bg-white/[0.06] hover:bg-white/[0.12] border border-white/10 text-white/70 hover:text-white transition cursor-pointer"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </div>
                </div>

                {currentTarget.diffStat && (
                  <div className="px-2.5 py-1.5 rounded-xl bg-emerald-500/15 border border-emerald-400/25 text-emerald-300 font-semibold text-xs shrink-0">
                    {currentTarget.diffStat}
                  </div>
                )}

                <div
                  onClick={handleEvidenceClick}
                  className="space-y-2 flex-1 min-w-0"
                >
                  {currentTarget.evidence.length === 0 ? (
                    <div className="text-white/50 text-xs italic py-4 text-center">
                      No evidence or execution logs recorded yet.
                    </div>
                  ) : (
                    currentTarget.evidence.map((line, i) => (
                      <div
                        key={i}
                        className="p-2.5 rounded-xl bg-black/30 border border-white/8 hover:border-white/15 transition flex items-start gap-2.5"
                      >
                        <span className="text-sky-400 select-none text-xs font-mono font-bold mt-0.5 shrink-0">
                          •
                        </span>
                        <div
                          className="flex-1 min-w-0 md text-[11.5px] leading-relaxed text-white/90 [&_p]:my-0.5 [&_pre]:my-1.5 [&_pre]:p-2.5 [&_pre]:bg-black/50 [&_pre]:rounded-lg [&_code]:text-sky-200 [&_code]:bg-white/10 [&_code]:px-1 [&_code]:py-0.5 [&_code]:rounded [&_a]:text-sky-300 [&_a]:underline hover:[&_a]:text-sky-200"
                          dangerouslySetInnerHTML={{ __html: renderMarkdown(line) }}
                        />
                      </div>
                    ))
                  )}
                </div>
              </div>
            )}
          </aside>
          </div>
        )}
      </div>

      {/* ================================================================= */}
      {/* Goal Create / Edit / Close Dialog (Sheer Translucent Glass)       */}
      {/* ================================================================= */}
      {goalDialog && (
        <GoalDialog
          key={
            goalDialog.mode +
            ('goalId' in goalDialog ? goalDialog.goalId : goalDialog.proposalId)
          }
          state={goalDialog}
          busy={goalDialogBusy}
          error={goalDialogError}
          onSubmit={submitGoalDialog}
          onCancel={() => !goalDialogBusy && setGoalDialog(null)}
        />
      )}

      {/* File preview when clicking local file links in evidence/markdown */}
      {viewingFile && (
        <FileViewer
          url={viewingFile.url}
          name={viewingFile.name}
          onClose={() => setViewingFile(null)}
        />
      )}

      {/* Toast Feedback Banner */}
      {statusToast && (
        <div className="fixed bottom-6 left-1/2 -translate-x-1/2 z-50 px-4 py-2 rounded-full cockpit-glass text-white text-xs font-mono flex items-center gap-2 animate-pop">
          <Sparkles className="w-3.5 h-3.5 text-amber-300" />
          <span>{statusToast}</span>
        </div>
      )}
    </div>
  );
}
