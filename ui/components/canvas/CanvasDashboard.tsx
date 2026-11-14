'use client';

import React, { useState, useCallback, useEffect, useMemo, useRef } from 'react';
import {
  Archive,
  ArchiveRestore,
  ArrowLeft,
  ArrowUpDown,
  Bot,
  Command,
  Edit3,
  FileText,
  Home,
  Link2,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Radar,
  Search,
  Sparkles,
  X,
  Zap,
} from 'lucide-react';

import CoreMenu, { HUBS } from './nodes/CoreNode';
import CockpitRadarView from './CockpitRadarView';
import {
  CategoryBadge,
  PROJECT_CATEGORIES,
  updateProject,
  updateProjectContext,
  type ProjectContext,
  type ProjectItem,
  type ProjectMeta,
} from '../drawer/ProjectTag';
import { Scene, deskStatus, BULB, type Session } from './nodes/DeskNode';
import HoldButton from './HoldButton';
import { ResizeHandle, useResizable } from './Resizable';
import NotesButton from './NotesButton';
import DetailDrawer from '../drawer/DetailDrawer';
import SessionPanel from '../drawer/panels/SessionPanel';
import { type Approval } from '../drawer/AgentQuestion';
import Omnibar, { addToOmnibar, focusOmnibar } from '../bars/Omnibar';
import ClockBar, { type Clock } from '../bars/ClockBar';
import StudyCard, { type Study } from '../study/StudyCard';
import SetupWizard from '../settings/SetupWizard';
import { askNotifyPermission, notify } from '@/lib/notify';
import { plain } from '@/lib/markdown';

type Toast = { key: number; tone: 'done' | 'error' | 'reminder'; title: string; body: string; sessionId?: string };
// Toasts sit on a solid sheet (theme tints like ok-soft are translucent); tone = colored left stripe + dot.
const TOAST_TONE = {
  done: 'border-l-emerald-500',
  error: 'border-l-red-500',
  reminder: 'border-l-sun',
};
const TOAST_DOT = { done: 'bg-emerald-500', error: 'bg-red-500', reminder: 'bg-sun' };

export type Engine = 'claude' | 'agy';
export type { Session };

const GENERAL = 'General';
type SortMode = 'recent' | 'alpha' | 'tasks';

function formatRelativeTime(iso?: string): string {
  if (!iso) return '';
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diffSec < 60) return 'just now';
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}m ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days === 1) return 'yesterday';
  if (days < 30) return `${days}d ago`;
  const months = Math.floor(days / 30);
  return `${months}mo ago`;
}

async function post(url: string, body?: object) {
  const res = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  return res.status === 204 ? null : res.json();
}

export type SessionActions = {
  /** Hires a new agent; resolves to its session id. */
  create: (prompt: string) => Promise<string>;
  send: (id: string, prompt: string, options?: { redirect?: boolean; queue?: boolean }) => Promise<void>;
  stop: (id: string) => Promise<unknown>;
  close: (id: string) => Promise<void>;
};

export default function CanvasDashboard() {
  // Drawer selection: either a Brain Hub id ('projects', 'plugins', etc.) or a session id when opened in slide-over
  const [selectedId, setSelectedId] = useState<string | null>(null);
  // Focused Project View (Layer 2 Deep-Dive inside the Bento workspace)
  const [focusedProject, setFocusedProject] = useState<string | null>(null);
  const [focusedSessionId, setFocusedSessionId] = useState<string | null>(null);
  const [newStepText, setNewStepText] = useState('');
  const [editingRawHandoff, setEditingRawHandoff] = useState(false);
  const [rawHandoffDraft, setRawHandoffDraft] = useState('');

  // Collapsible Left sub-column (Living Context inside Focused Project)
  const [contextCollapsed, setContextCollapsed] = useState(false);
  // Primary workspace view mode: 'office' (Bento project desks) vs 'cockpit' (Universe Radar hyperfocus view)
  const [viewMode, setViewMode] = useState<'office' | 'cockpit'>('cockpit');
  const [hyperfocus, setHyperfocus] = useState(false);
  // Omnibar Command Modal (triggered with Ctrl+K, Cmd+K, /, or clicking the top bar trigger)
  const [omnibarOpen, setOmnibarOpen] = useState(false);
  // Side panel width on wide screens (drag the strip between columns). Below lg everything stacks.
  const contextPanel = useResizable('relie_context_w', 340, 240, 600, 'left');

  useEffect(() => {
    try {
      if (localStorage.getItem('relie_context_collapsed') === '1') {
        setContextCollapsed(true);
      }
      const savedView = localStorage.getItem('relie_view_mode');
      if (savedView === 'office' || savedView === 'cockpit') {
        setViewMode(savedView);
      }
      if (localStorage.getItem('relie_hyperfocus') === '1') {
        setHyperfocus(true);
      }
    } catch {
      // ignore
    }
  }, []);

  const openOmnibarModal = useCallback((prefill?: string) => {
    if (prefill) addToOmnibar(prefill);
    setOmnibarOpen(true);
  }, []);

  useEffect(() => {
    const onAddOrFocus = () => setOmnibarOpen(true);
    window.addEventListener('relie:omnibar-add', onAddOrFocus);
    window.addEventListener('relie:omnibar-focus', onAddOrFocus);
    return () => {
      window.removeEventListener('relie:omnibar-add', onAddOrFocus);
      window.removeEventListener('relie:omnibar-focus', onAddOrFocus);
    };
  }, []);

  const switchViewMode = useCallback((nextMode: 'office' | 'cockpit') => {
    setViewMode(nextMode);
    setFocusedProject(null);
    setFocusedSessionId(null);
    try {
      localStorage.setItem('relie_view_mode', nextMode);
    } catch {
      // ignore
    }
  }, []);

  const toggleHyperfocus = useCallback(() => {
    setHyperfocus((prev) => {
      const next = !prev;
      try {
        localStorage.setItem('relie_hyperfocus', next ? '1' : '0');
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  const toggleContextPanel = useCallback((next?: boolean) => {
    setContextCollapsed((prev) => {
      const val = next !== undefined ? next : !prev;
      try {
        localStorage.setItem('relie_context_collapsed', val ? '1' : '0');
      } catch {
        // ignore
      }
      return val;
    });
  }, []);

  const [engine, setEngine] = useState<Engine>('claude');
  const [claudeModel, setClaudeModel] = useState<string>('');
  const [agyModel, setAgyModel] = useState<string>('');

  // Open sessions (the Office), keyed by id; closed ones drop out and live in History.
  const [sessions, setSessions] = useState<Record<string, Session>>({});
  // Recent progress lines per session
  const [logs, setLogs] = useState<Record<string, string[]>>({});
  const [approvals, setApprovals] = useState<Approval[]>([]);
  const askedRef = useRef<Set<string>>(new Set());
  const [hubData, setHubData] = useState<Record<string, { count?: number; rev?: number }>>({});

  // Projects metadata, items, Living Contexts (`workspace/next/<Project>.md`), and last activity timestamps
  const [projectItems, setProjectItems] = useState<ProjectItem[]>([]);
  const [projectMetaList, setProjectMetaList] = useState<ProjectMeta[]>([]);
  const [projectNames, setProjectNames] = useState<string[]>([]);
  const [archivedProjectNames, setArchivedProjectNames] = useState<string[]>([]);
  const [projectContexts, setProjectContexts] = useState<Record<string, ProjectContext>>({});
  const [projectActivity, setProjectActivity] = useState<Record<string, string>>({});

  // Bento filters, sorting & new project creation
  const [searchQuery, setSearchQuery] = useState('');
  const [activeCategory, setActiveCategory] = useState('All');
  const [sortBy, setSortBy] = useState<SortMode>('recent');
  const [showArchived, setShowArchived] = useState(false);
  const [addingProject, setAddingProject] = useState(false);
  const [newProjName, setNewProjName] = useState('');
  const [newProjCat, setNewProjCat] = useState('');

  // Bumped on every "tasks" event so the Priorities tab refetches
  const [tasksVersion, setTasksVersion] = useState(0);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [clock, setClock] = useState<Clock | null>(null);
  const [study, setStudy] = useState<Study | null>(null);
  const [setup, setSetup] = useState<{ workspace: string } | null>(null);
  const statusRef = useRef<Record<string, string>>({});

  const alertUser = useCallback((t: Omit<Toast, 'key'>) => {
    notify(t.title, t.body, t.sessionId ?? t.title, t.sessionId ? () => setSelectedId(t.sessionId!) : undefined);
    const key = Date.now() + Math.random();
    setToasts((prev) => [...prev.slice(-3), { ...t, key }]);
    setTimeout(() => setToasts((prev) => prev.filter((x) => x.key !== key)), 7000);
  }, []);

  const refreshHubs = useCallback(async () => {
    try {
      const [plugins, mcps, stats, links, shortcuts, learn, projects] = await Promise.all([
        fetch('/api/plugins').then((r) => r.json()).catch(() => ({ plugins: [] })),
        fetch('/api/mcps').then((r) => r.json()).catch(() => ({ servers: [] })),
        fetch('/api/stats').then((r) => r.json()),
        fetch('/api/links').then((r) => r.json()),
        fetch('/api/shortcuts').then((r) => r.json()),
        fetch('/api/learn').then((r) => r.json()),
        fetch('/api/projects')
          .then((r) => r.json())
          .catch(() => ({ projects: [], archived: [], meta: [], items: [], contexts: {}, activity: {} })),
      ]);
      setProjectItems(projects.items ?? []);
      setProjectMetaList(projects.meta ?? []);
      setProjectNames([...(projects.projects ?? []), ...(projects.archived ?? [])]);
      setArchivedProjectNames(projects.archived ?? []);
      setProjectContexts(projects.contexts ?? {});
      setProjectActivity(projects.activity ?? {});
      const rev = Date.now();
      setHubData({
        projects: { count: projects.projects?.length ?? 0, rev },
        plugins: { count: plugins.plugins?.length ?? 0, rev },
        mcps: { count: mcps.servers?.length ?? 0, rev },
        library: { count: stats.documents ?? 0, rev },
        links: { count: links.links?.length ?? 0, rev },
        history: { count: stats.closed ?? 0, rev },
        launchpad: { count: shortcuts.shortcuts?.length ?? 0, rev },
        learn: { count: learn.subjects?.length ?? 0, rev },
        settings: { rev },
      });
    } catch (e) {
      console.error('Relie server unreachable:', e);
    }
  }, []);

  const loadSettings = useCallback(async () => {
    try {
      const v = await fetch('/api/settings').then((r) => r.json());
      setSetup(v.firstRun ? { workspace: v.workspace } : null);
      if (v.settings) {
        if (v.settings.engine === 'claude' || v.settings.engine === 'agy') {
          setEngine(v.settings.engine);
        }
        setClaudeModel(v.settings.claudeModel ?? '');
        setAgyModel(v.settings.agyModel ?? '');
      }
    } catch {
      // ignore
    }
  }, []);

  const changeEngine = useCallback((nextEngine: Engine) => {
    setEngine(nextEngine);
    fetch('/api/settings', {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ engine: nextEngine }),
    }).catch(() => {});
  }, []);

  const changeModel = useCallback(
    (nextModel: string) => {
      if (engine === 'claude') {
        setClaudeModel(nextModel);
        fetch('/api/settings', {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ claudeModel: nextModel }),
        }).catch(() => {});
      } else {
        setAgyModel(nextModel);
        fetch('/api/settings', {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ agyModel: nextModel }),
        }).catch(() => {});
      }
    },
    [engine]
  );

  const loadSessions = useCallback(async () => {
    const { sessions: list = [] } = await fetch('/api/sessions').then((r) => r.json());
    for (const s of list as Session[]) statusRef.current[s.id] = s.status;
    setSessions(Object.fromEntries(list.map((s: Session) => [s.id, s])));
  }, []);

  const upsert = useCallback((s: Session) => {
    setSessions((prev) => {
      const next = { ...prev };
      if (s.status === 'closed') delete next[s.id];
      else next[s.id] = s;
      return next;
    });
  }, []);

  // Live SSE updates from the Rust server
  useEffect(() => {
    const es = new EventSource('/api/events');
    es.onopen = () => {
      refreshHubs();
      loadSessions().catch(() => {});
      fetch('/api/clock').then((r) => r.json()).then(setClock).catch(() => {});
      loadSettings();
      fetch('/api/approvals').then((r) => r.json()).then(setApprovals).catch(() => {});
      fetch('/api/study').then((r) => r.json()).then((s: Study) => setStudy(s.active ? s : null)).catch(() => {});
    };
    es.onmessage = (e) => {
      const msg = JSON.parse(e.data);
      if (msg.type === 'session') {
        const s: Session = msg.session;
        const was = statusRef.current[s.id];
        statusRef.current[s.id] = s.status;
        if (was === 'running' && (s.status === 'idle' || s.status === 'error')) {
          alertUser({
            tone: s.status === 'idle' ? 'done' : 'error',
            title: `${s.status === 'idle' ? '✓ Done' : '✗ Failed'}: ${s.title.slice(0, 60)}`,
            body: s.last ?? '',
            sessionId: s.id,
          });
        }
        upsert(s);
        refreshHubs();
      } else if (msg.type === 'reminder') {
        const t = msg.task;
        alertUser({ tone: 'reminder', title: `⏰ ${t.title}`, body: `Reminder · ${t.due}${t.dueTime ? ` ${t.dueTime}` : ''}` });
      } else if (msg.type === 'study') {
        setStudy(msg.study);
        if (!msg.study.active) refreshHubs();
      } else if (msg.type === 'clock') {
        setClock(msg.clock);
        if (msg.event === 'pause_due') alertUser({ tone: 'reminder', title: '☕ Pause time', body: 'Stand up, drink water, look away from the screen.' });
        if (msg.event === 'pause_over') alertUser({ tone: 'done', title: '💪 Back to work', body: msg.clock.note ?? '' });
      } else if (
        msg.type === 'library' ||
        msg.type === 'links' ||
        msg.type === 'shortcuts' ||
        msg.type === 'settings' ||
        msg.type === 'plugins' ||
        msg.type === 'mcps' ||
        msg.type === 'projects'
      ) {
        if (msg.type === 'settings') loadSettings();
        refreshHubs();
      } else if (msg.type === 'tasks' || msg.type === 'proposals' || msg.type === 'goals') {
        setTasksVersion((v) => v + 1);
      } else if (msg.type === 'approvals') {
        const list: Approval[] = msg.approvals;
        for (const a of list) {
          if (askedRef.current.has(a.id)) continue;
          askedRef.current.add(a.id);
          alertUser({
            tone: 'reminder',
            title: a.tool === 'AskUserQuestion' ? '❓ An agent is asking you' : `🔐 An agent wants to use ${a.tool}`,
            body: 'Answer in the Decisions tab.',
            sessionId: a.session,
          });
        }
        setApprovals(list);
      } else if (msg.type === 'log') {
        setLogs((prev) => ({ ...prev, [msg.session]: [...(prev[msg.session] ?? []).slice(-49), msg.text] }));
      }
    };
    return () => es.close();
  }, [refreshHubs, loadSessions, loadSettings, upsert, alertUser]);

  const resolveCanonicalProject = useCallback(
    (rawProj?: string | null): string => {
      const trimmed = rawProj?.trim();
      if (!trimmed || trimmed.toLowerCase() === 'general') return GENERAL;
      const lower = trimmed.toLowerCase();
      const matchMeta = projectMetaList.find((m) => m.name.toLowerCase() === lower);
      if (matchMeta) return matchMeta.name;
      const matchName = projectNames.find((n) => n.toLowerCase() === lower);
      if (matchName) return matchName;
      return trimmed;
    },
    [projectMetaList, projectNames]
  );

  const focusSession = useCallback(
    (s: Session) => {
      const proj = resolveCanonicalProject(s.project);
      setSelectedId(null);
      setFocusedProject(proj);
      setFocusedSessionId(s.id);
      setEditingRawHandoff(false);
    },
    [resolveCanonicalProject]
  );

  const openSessionById = useCallback(
    (id: string) => {
      const s = sessions[id];
      if (s) {
        focusSession(s);
      } else {
        setSelectedId(id);
      }
    },
    [sessions, focusSession]
  );

  const actions = useMemo<SessionActions>(
    () => ({
      create: async (prompt) => {
        askNotifyPermission();
        const { session } = await post('/api/sessions', { prompt, engine });
        upsert(session);
        focusSession(session);
        return session.id;
      },
      send: (id, prompt, options) =>
        post(`/api/sessions/${id}/messages`, { prompt, redirect: options?.redirect, queue: options?.queue }).then((res) => {
          if (res?.session) {
            upsert(res.session);
            focusSession(res.session);
          }
        }),
      stop: (id) => post(`/api/sessions/${id}/stop`),
      close: async (id) => {
        await post(`/api/sessions/${id}/close`);
        setSessions((prev) => {
          const next = { ...prev };
          delete next[id];
          return next;
        });
        refreshHubs();
      },
    }),
    [engine, upsert, focusSession, refreshHubs]
  );

  // Hotkeys: Ctrl+K / Cmd+K or / opens Omnibar modal; Escape closes modal/drawer/desk; C toggles Office/Cockpit
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && (e.key === 'k' || e.key === 'K')) {
        e.preventDefault();
        setOmnibarOpen((v) => !v);
        return;
      }

      const target = e.target as HTMLElement | null;
      const inInput =
        target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);

      if (e.key === 'Escape' && omnibarOpen) {
        e.preventDefault();
        setOmnibarOpen(false);
        return;
      }

      if (inInput) return;

      if (e.key === '/' && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        setOmnibarOpen(true);
        return;
      }

      if (e.key === 'Escape') {
        if (selectedId) {
          setSelectedId(null);
        } else if (focusedProject) {
          setFocusedProject(null);
          setFocusedSessionId(null);
          setEditingRawHandoff(false);
        }
      } else if ((e.key === 'c' || e.key === 'C') && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        switchViewMode(viewMode === 'cockpit' ? 'office' : 'cockpit');
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [omnibarOpen, selectedId, focusedProject, viewMode, switchViewMode]);

  // Active approvals: decisions waiting on user input, excluding those belonging to archived projects
  const activeApprovals = useMemo(() => {
    const archSet = new Set((archivedProjectNames ?? []).map((p) => p.toLowerCase()));
    return approvals.filter((a) => {
      if ((a as Approval & { archived?: boolean }).archived) return false;
      const sess = sessions[a.session];
      if (sess?.project && archSet.has(sess.project.toLowerCase())) return false;
      return true;
    });
  }, [approvals, archivedProjectNames, sessions]);

  // Organize projects, sessions, metadata, Living Contexts (`next/<Project>.md`), and last activity
  const { allProjectsList, byProject, metaByName, contextOf, lastActiveOf } = useMemo(() => {
    const metaMap: Record<string, ProjectMeta & { updatedAt?: string }> = {};
    for (const m of projectMetaList as (ProjectMeta & { updatedAt?: string })[]) {
      metaMap[m.name.toLowerCase()] = m;
    }

    const ctxLookup = (name: string): ProjectContext | undefined => {
      const lower = name.toLowerCase();
      for (const [k, v] of Object.entries(projectContexts)) {
        if (k.toLowerCase() === lower) return v;
      }
      return undefined;
    };

    const actMap: Record<string, string> = {};
    for (const [k, v] of Object.entries(projectActivity)) {
      if (v) actMap[k.toLowerCase()] = v;
    }

    const grouped: Record<string, Session[]> = {};
    const canonicalName: Record<string, string> = { general: GENERAL };

    const registerName = (raw: string) => {
      const key = raw.trim().toLowerCase();
      if (!key) return GENERAL;
      if (!canonicalName[key]) {
        canonicalName[key] = metaMap[key]?.name ?? raw.trim();
      }
      const name = canonicalName[key];
      grouped[name] ??= [];
      return name;
    };

    for (const n of projectNames) registerName(n);
    for (const m of projectMetaList) registerName(m.name);
    for (const it of projectItems) registerName(it.project);
    for (const k of Object.keys(projectContexts)) registerName(k);
    for (const s of Object.values(sessions)) {
      const name = registerName(s.project || GENERAL);
      grouped[name].push(s);
    }

    // Sort each project's sessions: running first, then newest updatedAt first
    for (const list of Object.values(grouped)) {
      list.sort((a, b) => {
        const aRun = a.status === 'running' ? 0 : 1;
        const bRun = b.status === 'running' ? 0 : 1;
        if (aRun !== bRun) return aRun - bRun;
        return (b.updatedAt || b.createdAt).localeCompare(a.updatedAt || a.createdAt);
      });
    }

    const getLastActive = (name: string): string => {
      const lower = name.toLowerCase();
      let best = actMap[lower] || metaMap[lower]?.updatedAt || '';
      for (const s of grouped[name] ?? []) {
        const ts = s.updatedAt || s.createdAt || '';
        if (ts > best) best = ts;
      }
      return best;
    };

    const names = Object.keys(grouped).sort((a, b) => {
      // Running agents and pending decisions always float to the very top
      const aRunning = grouped[a].some((s) => s.status === 'running') ? 1 : 0;
      const bRunning = grouped[b].some((s) => s.status === 'running') ? 1 : 0;
      if (aRunning !== bRunning) return bRunning - aRunning;

      const aHasApproval = grouped[a].some((s) => activeApprovals.some((ap) => ap.session === s.id)) ? 1 : 0;
      const bHasApproval = grouped[b].some((s) => activeApprovals.some((ap) => ap.session === s.id)) ? 1 : 0;
      if (aHasApproval !== bHasApproval) return bHasApproval - aHasApproval;

      if (a === GENERAL) return 1;
      if (b === GENERAL) return -1;

      if (sortBy === 'alpha') {
        return a.localeCompare(b);
      }

      if (sortBy === 'tasks') {
        const aTasks = (ctxLookup(a)?.next?.filter((st) => !st.done).length ?? 0) + grouped[a].length;
        const bTasks = (ctxLookup(b)?.next?.filter((st) => !st.done).length ?? 0) + grouped[b].length;
        if (aTasks !== bTasks) return bTasks - aTasks;
      }

      // Default ('recent'): sort by latest activity timestamp (sessions, handoff next/*.md, log.md, db)
      const aTime = getLastActive(a);
      const bTime = getLastActive(b);
      if (aTime !== bTime) return bTime.localeCompare(aTime);

      // Tie-breaker: number of open sessions, then pending steps, then alphabetical
      if (grouped[a].length !== grouped[b].length) return grouped[b].length - grouped[a].length;
      const aSteps = ctxLookup(a)?.next?.filter((st) => !st.done).length ?? 0;
      const bSteps = ctxLookup(b)?.next?.filter((st) => !st.done).length ?? 0;
      if (aSteps !== bSteps) return bSteps - aSteps;

      return a.localeCompare(b);
    });

    return {
      allProjectsList: names,
      byProject: grouped,
      metaByName: metaMap,
      contextOf: ctxLookup,
      lastActiveOf: getLastActive,
    };
  }, [projectNames, projectMetaList, projectItems, projectContexts, projectActivity, sessions, activeApprovals, sortBy]);

  const categoryOf = useCallback(
    (name: string) => metaByName[name.toLowerCase()]?.category?.trim() || '',
    [metaByName]
  );
  const isArchived = useCallback(
    (name: string) => name !== GENERAL && !!metaByName[name.toLowerCase()]?.archived,
    [metaByName]
  );

  // Filter projects for the Macro Bento Grid
  const visibleProjects = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return allProjectsList.filter((name) => {
      const arch = isArchived(name);
      if (arch && !showArchived && !q) return false;
      // Only show General if it has active sessions or items
      if (name === GENERAL && (byProject[GENERAL]?.length ?? 0) === 0) return false;
      const cat = categoryOf(name);
      if (activeCategory !== 'All') {
        if (activeCategory === 'Uncategorized' ? !!cat : cat.toLowerCase() !== activeCategory.toLowerCase()) {
          return false;
        }
      }
      if (q) {
        const ctx = contextOf(name);
        const matchesName = name.toLowerCase().includes(q);
        const matchesCat = cat.toLowerCase().includes(q);
        const matchesSess = (byProject[name] ?? []).some((s) => s.title.toLowerCase().includes(q));
        const matchesNext = (ctx?.next ?? []).some((st) => st.text.toLowerCase().includes(q));
        return matchesName || matchesCat || matchesSess || matchesNext;
      }
      return true;
    });
  }, [allProjectsList, isArchived, showArchived, byProject, categoryOf, activeCategory, searchQuery, contextOf]);

  const allCategories = useMemo(() => {
    const set = new Set<string>();
    for (const n of allProjectsList) {
      const c = categoryOf(n);
      if (c) set.add(c);
    }
    return ['All', ...Array.from(set).sort()];
  }, [allProjectsList, categoryOf]);

  const openProjectDesk = useCallback(
    (name: string) => {
      setFocusedProject(name);
      const projSessions = byProject[name] ?? [];
      const runningSess = projSessions.find((s) => s.status === 'running') ?? projSessions[0];
      setFocusedSessionId(runningSess?.id ?? null);
      setEditingRawHandoff(false);
    },
    [byProject]
  );

  // Keep focusedSessionId valid when sessions update
  useEffect(() => {
    if (!focusedProject) return;
    const list = byProject[focusedProject] ?? [];
    if (list.length > 0 && (!focusedSessionId || !list.some((s) => s.id === focusedSessionId))) {
      const running = list.find((s) => s.status === 'running') ?? list[0];
      setFocusedSessionId(running.id);
    }
  }, [focusedProject, byProject, focusedSessionId]);

  const isSessionDrawer = selectedId?.startsWith('sess-') ?? false;
  const hubEntry = HUBS.find((h) => h.id === selectedId);
  const selectedNode =
    selectedId && !isSessionDrawer
      ? {
          id: selectedId,
          data: {
            label: hubEntry?.label ?? 'Relie Core',
            ...(hubData[selectedId] ?? {}),
          },
        }
      : null;

  const workingTotal = Object.values(sessions).filter((s) => s.status === 'running').length;
  const archivedCount = allProjectsList.filter((n) => isArchived(n)).length;
  const totalNextStepsCount = useMemo(() => {
    let count = 0;
    for (const ctx of Object.values(projectContexts)) {
      count += ctx.next?.filter((s) => !s.done).length ?? 0;
    }
    return count;
  }, [projectContexts]);

  const focusedCtx = focusedProject ? contextOf(focusedProject) : undefined;
  const focusedSessions = useMemo(() => {
    if (!focusedProject) return [];
    if (byProject[focusedProject]) return byProject[focusedProject];
    const lower = focusedProject.toLowerCase();
    for (const [k, list] of Object.entries(byProject)) {
      if (k.toLowerCase() === lower) return list;
    }
    return [];
  }, [focusedProject, byProject]);
  const activeFocusedSession =
    focusedSessions.find((s) => s.id === focusedSessionId) ??
    (focusedSessionId ? sessions[focusedSessionId] : undefined) ??
    focusedSessions[0];
  const sessionTabs = useMemo(() => {
    if (activeFocusedSession && !focusedSessions.some((s) => s.id === activeFocusedSession.id)) {
      return [activeFocusedSession, ...focusedSessions];
    }
    return focusedSessions;
  }, [focusedSessions, activeFocusedSession]);
  const focusedItems = focusedProject
    ? projectItems.filter((it) => it.project.toLowerCase() === focusedProject.toLowerCase())
    : [];
  const focusedRemainingSteps = focusedCtx?.next?.filter((s) => !s.done).length ?? 0;

  const newTaskButton = (
    <button
      type="button"
      onClick={() => {
        addToOmnibar(`p:${focusedProject} `);
        focusOmnibar();
      }}
      className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg bg-apricot-soft border border-apricot-line text-[10px] font-semibold text-apricot hover:bg-sun/40 shrink-0 cursor-pointer"
    >
      <Plus className="w-3 h-3" /> New task
    </button>
  );

  const isFullCockpit = !focusedProject && viewMode === 'cockpit';

  return (
    <div
      className={`w-full h-full ${
        isFullCockpit ? 'cockpit-universe-bg' : 'relie-dots-bg'
      } flex flex-col relative overflow-hidden`}
    >
      {/* ================================================================= */}
      {/* TOP HEADER BAR: ClockBar + Omnibar Modal Trigger + View Switcher  */}
      {/* ================================================================= */}
      <header
        className={`shrink-0 relative z-30 transition-colors ${
          isFullCockpit
            ? 'px-4 sm:px-6 py-2 bg-[#00121E]/60 backdrop-blur-xl border-b border-[#8ABFD3]/15'
            : 'pt-2.5 pb-2 px-6'
        }`}
      >
        <div className={`${isFullCockpit ? 'w-full' : 'max-w-[1680px] mx-auto'} flex items-center justify-between gap-4`}>
          {/* Left: Back to All Projects (when focused) + ClockBar */}
          <div className="flex items-center gap-2.5 min-w-[200px]">
            {focusedProject && (
              <button
                type="button"
                onClick={() => {
                  setFocusedProject(null);
                  setFocusedSessionId(null);
                  setEditingRawHandoff(false);
                }}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full bg-card/75 backdrop-blur-md border border-line hover:border-azure-line text-xs font-semibold text-ink transition cursor-pointer shadow-2xs"
              >
                <ArrowLeft className="w-3.5 h-3.5" />
                <span>All projects</span>
                <kbd className="text-[10px] font-mono text-faint ml-1">Esc</kbd>
              </button>
            )}
            <ClockBar clock={clock} />
          </div>

          {/* Center: Sleek Omnibar Modal Trigger + Brain Menu (CoreMenu) */}
          <div className="flex-1 max-w-xl flex items-center justify-center gap-2">
            <button
              type="button"
              onClick={() => setOmnibarOpen(true)}
              title="Open Omnibar Command Modal (Ctrl+K or /)"
              className={`flex-1 max-w-md px-3.5 py-1.5 rounded-full border text-xs flex items-center justify-between gap-3 transition cursor-pointer backdrop-blur-xl ${
                isFullCockpit
                  ? 'bg-[#002941]/45 hover:bg-[#002941]/70 border-[#8ABFD3]/25 hover:border-sky-400/60 text-[#B6DFED] shadow-[0_8px_24px_-12px_rgba(0,0,0,0.65)]'
                  : 'bg-card/65 hover:bg-card/90 border-line hover:border-azure-line text-muted hover:text-ink shadow-2xs'
              }`}
            >
              <span className="flex items-center gap-2 truncate">
                <Bot className={`w-3.5 h-3.5 shrink-0 ${isFullCockpit ? 'text-sky-300' : 'text-apricot'}`} />
                <span className="truncate">
                  {focusedProject
                    ? `Ask Relie in ${focusedProject} or run /command…`
                    : 'Ask Relie, launch a goal, or run /command…'}
                </span>
              </span>
              <span className="flex items-center gap-1 shrink-0 font-mono text-[10px]">
                <kbd
                  className={`px-1.5 py-0.2 rounded border ${
                    isFullCockpit
                      ? 'bg-[#00121E]/80 border-[#8ABFD3]/25 text-sky-300'
                      : 'bg-paper/80 border-line text-faint'
                  }`}
                >
                  Ctrl+K
                </kbd>
                <kbd
                  className={`px-1.5 py-0.2 rounded border ${
                    isFullCockpit
                      ? 'bg-[#00121E]/80 border-[#8ABFD3]/25 text-sky-300'
                      : 'bg-paper/80 border-line text-faint'
                  }`}
                >
                  /
                </kbd>
              </span>
            </button>
            <CoreMenu counts={hubData} selectedId={selectedId} onOpen={setSelectedId} />
          </div>

          {/* Right: Office / Cockpit Switcher */}
          <div className="flex items-center justify-end gap-2 min-w-[200px]">
            <div
              className={`inline-flex items-center rounded-full p-0.5 text-xs font-semibold backdrop-blur-xl border ${
                isFullCockpit
                  ? 'bg-[#002941]/55 border-[#8ABFD3]/25'
                  : 'bg-card/75 border-line shadow-2xs'
              }`}
              role="group"
              aria-label="Workspace view switcher"
            >
              <button
                type="button"
                onClick={() => switchViewMode('office')}
                title="Office Desks view (press C to toggle)"
                className={`inline-flex items-center gap-1.5 px-3 py-1 rounded-full transition cursor-pointer ${
                  viewMode === 'office'
                    ? 'bg-ink text-card shadow-2xs'
                    : isFullCockpit
                      ? 'text-[#8ABFD3] hover:text-white'
                      : 'text-muted hover:text-ink'
                }`}
              >
                <Home className="w-3.5 h-3.5" />
                <span>Office</span>
              </button>
              <button
                type="button"
                onClick={() => switchViewMode('cockpit')}
                title="Cockpit Universe Radar view (press C to toggle)"
                className={`inline-flex items-center gap-1.5 px-3 py-1 rounded-full transition cursor-pointer ${
                  viewMode === 'cockpit'
                    ? 'bg-[#002941] text-white border border-sky-400/50 shadow-[0_0_16px_rgba(56,189,248,0.3)]'
                    : 'text-muted hover:text-ink'
                }`}
              >
                <Radar className={`w-3.5 h-3.5 ${viewMode === 'cockpit' ? 'text-sky-300' : 'text-apricot'}`} />
                <span>Cockpit</span>
                {(activeApprovals.length > 0 || totalNextStepsCount > 0) && (
                  <span
                    className={`px-1.5 py-0.2 rounded-full font-mono text-[10px] font-bold ${
                      viewMode === 'cockpit'
                        ? 'bg-[#FD6E6E] text-[#00121E]'
                        : 'bg-apricot-soft text-apricot border border-apricot-line'
                    }`}
                  >
                    {activeApprovals.length > 0 ? activeApprovals.length : totalNextStepsCount}
                  </span>
                )}
              </button>
            </div>
          </div>
        </div>
      </header>

      {/* Active Spaced Repetition Study Card Overlay */}
      {study && (
        <div className="fixed top-20 left-1/2 -translate-x-1/2 z-40">
          <StudyCard study={study} onClose={() => setStudy(null)} />
        </div>
      )}

      {/* ================================================================= */}
      {/* OMNIBAR COMMAND MODAL (Hotkeys: Ctrl+K, Cmd+K, or /)              */}
      {/* ================================================================= */}
      {omnibarOpen && (
        <div
          onClick={() => setOmnibarOpen(false)}
          className="fixed inset-0 z-50 bg-black/55 backdrop-blur-md flex items-start justify-center pt-[13vh] px-4 animate-backdropIn"
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="w-full max-w-2xl rounded-[28px] p-3 cockpit-glass animate-dialogIn space-y-2"
          >
            <div className="flex items-center justify-between px-2 text-[11px] font-mono text-[#B6DFED]">
              <span className="flex items-center gap-1.5">
                <Command className="w-3.5 h-3.5 text-sky-300" />
                <span className="font-bold text-white">RELIE OMNIBAR</span>
                {focusedProject && (
                  <span className="px-2 py-0.2 rounded-full bg-sky-500/20 border border-sky-400/40 text-sky-200 text-[10px]">
                    Scoped to p:{focusedProject}
                  </span>
                )}
              </span>
              <button
                type="button"
                onClick={() => setOmnibarOpen(false)}
                className="inline-flex items-center gap-1 text-[#8ABFD3] hover:text-white cursor-pointer"
              >
                <kbd className="px-1.5 py-0.2 rounded bg-black/30 border border-white/15 text-[10px]">Esc</kbd>
                <X className="w-3.5 h-3.5" />
              </button>
            </div>
            <Omnibar
              autoFocus
              onSubmitted={() => setOmnibarOpen(false)}
              onClose={() => setOmnibarOpen(false)}
              onRun={(prompt) => {
                const scopedPrompt =
                  focusedProject && !/(?:^|\s)(?:p|project):/i.test(prompt) ? `p:${focusedProject} ${prompt}` : prompt;
                return actions.create(scopedPrompt);
              }}
              engine={engine}
              onEngineChange={changeEngine}
              model={engine === 'claude' ? claudeModel : agyModel}
              onModelChange={changeModel}
            />
          </div>
        </div>
      )}

      {/* ================================================================= */}
      {/* MAIN WORKSPACE: Full-Screen Cockpit Radar OR Full-Width Office    */}
      {/* ================================================================= */}
      <main
        className={`flex-1 min-h-0 flex flex-col overflow-hidden ${
          isFullCockpit ? 'p-0 w-full h-full' : 'px-3 sm:px-6 pb-3 pt-0.5'
        }`}
      >
        <div
          className={`${
            isFullCockpit ? 'w-full h-full' : 'max-w-[1680px] w-full mx-auto'
          } flex-1 min-h-0 flex flex-col items-stretch overflow-hidden`}
        >
          <div
            className={`flex-1 min-w-0 w-full h-full min-h-0 flex flex-col ${
              focusedProject || viewMode === 'cockpit'
                ? 'overflow-hidden'
                : 'overflow-y-auto pr-1 pb-4 space-y-4'
            } transition-all`}
          >
            {!focusedProject && viewMode === 'cockpit' ? (
              <CockpitRadarView
                version={tasksVersion}
                sessions={sessions}
                logs={logs}
                approvals={activeApprovals}
                projectContexts={projectContexts}
                allProjectsList={allProjectsList}
                byProject={byProject}
                archivedProjects={archivedProjectNames}
                engine={engine}
                actions={actions}
                onOpenSession={openSessionById}
                onFocusProject={openProjectDesk}
                onRefreshProjects={refreshHubs}
                hyperfocus={hyperfocus}
                onToggleHyperfocus={toggleHyperfocus}
                onSwitchToOffice={() => switchViewMode('office')}
                onOpenOmnibarModal={openOmnibarModal}
              />
            ) : !focusedProject ? (
              /* =========================================================== */
              /* LAYER 1: MACRO BENTO GRID                                   */
              /* =========================================================== */
              <>
                {/* Warm Office Desks Header Bar (Translucent Modern Glass) */}
                <div className="rounded-2xl bg-card/65 backdrop-blur-xl border-2 border-apricot-line/80 shadow-[0_8px_24px_-14px_color-mix(in_srgb,var(--color-shadow)_35%,transparent)] px-4 py-2.5 space-y-2.5">
                  <div className="flex items-center justify-between gap-3 flex-wrap">
                    <div className="flex items-center gap-2.5">
                      <div className="p-1.5 bg-gradient-to-tr from-sun to-amber-300 text-ink rounded-xl shrink-0">
                        <Home className="w-4 h-4" />
                      </div>
                      <div>
                        <div className="flex items-center gap-2">
                          <h1 className="text-sm font-bold text-ink">Office Desks</h1>
                          <span className="text-[11px] font-mono text-muted">
                            {visibleProjects.length} projects
                            {workingTotal > 0 && <span className="text-apricot font-semibold"> · {workingTotal} working</span>}
                            {activeApprovals.length > 0 && (
                              <span className="text-amber-800 font-semibold"> · {activeApprovals.length} waiting</span>
                            )}
                          </span>
                        </div>
                      </div>
                    </div>

                    {/* Sort Toggle + Search + New Project + Archive Toggle */}
                    <div className="flex items-center gap-2 flex-wrap">
                      {/* Sort Selector: Most Active/Recent vs A-Z vs Most Tasks */}
                      <div className="inline-flex items-center rounded-xl bg-paper/75 border border-line p-0.5 text-[11px] font-mono">
                        <span className="px-1.5 text-faint inline-flex items-center gap-1" title="Sort project cards">
                          <ArrowUpDown className="w-3 h-3" />
                        </span>
                        {(
                          [
                            { id: 'recent', label: '⚡ Active & Recent' },
                            { id: 'alpha', label: 'A–Z' },
                            { id: 'tasks', label: 'Most Tasks' },
                          ] as const
                        ).map((opt) => (
                          <button
                            key={opt.id}
                            type="button"
                            onClick={() => setSortBy(opt.id)}
                            className={`px-2 py-0.5 rounded-lg transition cursor-pointer ${
                              sortBy === opt.id ? 'bg-card text-ink font-semibold shadow-2xs border border-line/80' : 'text-muted hover:text-ink'
                            }`}
                          >
                            {opt.label}
                          </button>
                        ))}
                      </div>

                      <div className="relative w-44 sm:w-52">
                        <Search className="w-3.5 h-3.5 text-muted absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
                        <input
                          value={searchQuery}
                          onChange={(e) => setSearchQuery(e.target.value)}
                          placeholder="Search projects, tasks…"
                          className="w-full pl-7 pr-6 py-1 bg-paper/70 border border-line rounded-xl text-xs text-ink placeholder:text-faint focus:outline-none focus:border-azure"
                        />
                        {searchQuery && (
                          <button
                            type="button"
                            onClick={() => setSearchQuery('')}
                            className="absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-ink"
                          >
                            <X className="w-3 h-3" />
                          </button>
                        )}
                      </div>

                      <button
                        type="button"
                        onClick={() => setAddingProject((v) => !v)}
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-xl bg-apricot-soft border border-apricot-line text-xs font-semibold text-apricot hover:bg-sun/40 transition cursor-pointer"
                      >
                        <Plus className="w-3.5 h-3.5" /> New project
                      </button>

                      {archivedCount > 0 && (
                        <button
                          type="button"
                          onClick={() => setShowArchived((v) => !v)}
                          title="Show or hide archived projects"
                          className={`px-2.5 py-1 rounded-xl border text-xs font-mono inline-flex items-center gap-1 transition cursor-pointer ${
                            showArchived
                              ? 'bg-azure-soft text-azure border-azure-line font-semibold'
                              : 'bg-paper/70 text-muted border-line hover:text-ink'
                          }`}
                        >
                          <Archive className="w-3.5 h-3.5" /> {archivedCount}
                        </button>
                      )}
                    </div>
                  </div>

                  {/* Category Filter Pills */}
                  <div className="flex items-center gap-1 flex-wrap pt-0.5">
                    {allCategories.map((cat) => (
                      <button
                        key={cat}
                        type="button"
                        onClick={() => setActiveCategory(cat)}
                        className={`px-2.5 py-0.5 rounded-full text-[11px] font-mono transition cursor-pointer ${
                          activeCategory === cat
                            ? 'bg-ink text-card font-semibold'
                            : 'bg-paper/70 text-muted hover:text-ink border border-line'
                        }`}
                      >
                        {cat}
                      </button>
                    ))}
                  </div>

                  {/* Inline New Project Form */}
                  {addingProject && (
                    <form
                      onSubmit={(e) => {
                        e.preventDefault();
                        const clean = newProjName.trim().replace(/^p:/i, '');
                        if (!clean) return;
                        updateProject(clean, { category: newProjCat.trim(), archived: false })
                          .then(() => {
                            setNewProjName('');
                            setNewProjCat('');
                            setAddingProject(false);
                            refreshHubs();
                          })
                          .catch((err) => console.error(err));
                      }}
                      className="pt-2 border-t border-line/60 flex items-center gap-2 flex-wrap"
                    >
                      <input
                        autoFocus
                        value={newProjName}
                        onChange={(e) => setNewProjName(e.target.value)}
                        placeholder="Project name (e.g. RedHuellas)"
                        className="bg-paper/80 border border-line rounded-xl px-2.5 py-1 text-xs text-ink font-mono focus:outline-none focus:border-azure"
                      />
                      <input
                        list="bento-project-categories"
                        value={newProjCat}
                        onChange={(e) => setNewProjCat(e.target.value)}
                        placeholder="Category (optional)"
                        className="bg-paper/80 border border-line rounded-xl px-2.5 py-1 text-xs text-ink focus:outline-none focus:border-azure"
                      />
                      <datalist id="bento-project-categories">
                        {PROJECT_CATEGORIES.map((c) => (
                          <option key={c} value={c} />
                        ))}
                      </datalist>
                      <button
                        type="submit"
                        className="px-3 py-1 rounded-xl bg-azure text-white text-xs font-semibold hover:bg-azure/90 cursor-pointer"
                      >
                        Create
                      </button>
                      <button
                        type="button"
                        onClick={() => setAddingProject(false)}
                        className="px-2 py-1 text-xs text-muted hover:text-ink cursor-pointer"
                      >
                        Cancel
                      </button>
                    </form>
                  )}
                </div>

                {/* Crafted Bento Grid of Project Cards — Full-Width 4 Columns */}
                <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-4">
                  {visibleProjects.map((name) => {
                    const list = byProject[name] ?? [];
                    // Always prefer the running session so the robot animates whenever any session is working!
                    const activeSess = list.find((s) => s.status === 'running') ?? list[0];
                    const workingCount = list.filter((s) => s.status === 'running').length;
                    const status = activeSess ? deskStatus(activeSess, logs[activeSess.id]?.at(-1)) : null;
                    const hasApproval = list.some((s) => activeApprovals.some((a) => a.session === s.id));
                    const ctx = contextOf(name);
                    const nextStep = ctx?.next?.find((st) => !st.done);
                    const remainingSteps = ctx?.next?.filter((st) => !st.done).length ?? 0;
                    const archived = isArchived(name);
                    const cat = categoryOf(name);
                    const isGeneral = name === GENERAL;
                    const relTime = formatRelativeTime(lastActiveOf(name));

                    const sceneState = hasApproval ? 'error' : workingCount > 0 ? 'working' : status?.state ?? 'done';
                    const sceneEngine = activeSess?.engine ?? engine;
                    const initial = name.charAt(0).toUpperCase();

                    const borderClass = hasApproval
                      ? 'border-2 border-sun ring-2 ring-apricot-soft'
                      : workingCount > 0
                        ? 'border-2 border-sun shadow-[0_10px_28px_-10px_color-mix(in_srgb,var(--color-sun)_45%,transparent)]'
                        : 'border-2 border-line hover:border-azure-line';

                    return (
                      <article
                        key={name}
                        onClick={() => openProjectDesk(name)}
                        className={`relie-project-card cursor-pointer rounded-2xl ${borderClass} p-3.5 flex flex-col justify-between gap-3 ${
                          archived ? 'opacity-70 border-dashed' : ''
                        }`}
                      >
                        {/* 1. Header: Project Name on left, Category badge + action icons on the right. The name keeps its
                            full width (basis auto); when it doesn't fit beside the actions, they wrap below instead of
                            squeezing the name down to "R…". */}
                        <div className="flex flex-wrap items-center justify-between gap-x-1.5 gap-y-2 min-w-0">
                          <h2
                            className="text-sm sm:text-base font-extrabold text-ink tracking-tight truncate min-w-0 max-w-full flex-[1_1_auto]"
                            title={name}
                          >
                            {name}
                          </h2>

                          <div className="flex items-center gap-1 sm:gap-1.5 shrink-0 ml-auto" onClick={(e) => e.stopPropagation()}>
                            {!isGeneral ? (
                              <CategoryBadge
                                category={cat}
                                onSet={(nextCat) => updateProject(name, { category: nextCat }).catch(() => {})}
                                compact
                              />
                            ) : (
                              <span className="text-[9px] font-mono font-bold uppercase tracking-wider px-1.5 py-0.5 rounded-md bg-paper border border-line text-faint shrink-0 whitespace-nowrap">
                                General
                              </span>
                            )}

                            {!isGeneral && (
                              <button
                                type="button"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  updateProject(name, { archived: !archived }).catch((err) => console.error(err));
                                }}
                                title={archived ? `Unarchive ${name}` : `Archive ${name}`}
                                className="p-1 rounded-lg bg-paper/80 text-muted border border-line hover:text-apricot hover:border-apricot-line transition cursor-pointer shrink-0"
                              >
                                {archived ? <ArchiveRestore className="w-3.5 h-3.5" /> : <Archive className="w-3.5 h-3.5" />}
                              </button>
                            )}

                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                addToOmnibar(`p:${name} `);
                              }}
                              title={`Create new task for ${name}`}
                              className="inline-flex items-center gap-1 px-2 sm:px-2.5 py-1 rounded-xl bg-paper hover:bg-card border border-line hover:border-sun text-ink text-xs font-bold transition shadow-2xs hover:shadow-sm active:scale-95 cursor-pointer whitespace-nowrap shrink-0"
                            >
                              <Zap className="w-3.5 h-3.5 fill-sun text-sun shrink-0" />
                              <span>Task</span>
                            </button>

                            <button
                              type="button"
                              onClick={() => openProjectDesk(name)}
                              title="Open Project Desk"
                              className="w-6 h-6 sm:w-7 sm:h-7 rounded-lg bg-paper border border-line text-muted hover:text-ink hover:border-azure flex items-center justify-center text-xs font-mono transition cursor-pointer shrink-0"
                            >
                              ↗
                            </button>
                          </div>
                        </div>

                        {/* 2. Integrated Cockpit Stage (Fixed 108px Height — Rock Solid!) */}
                        <div
                          className={`office-floor rounded-2xl border p-2 sm:p-2.5 grid grid-cols-[105px_1fr] sm:grid-cols-[120px_1fr] items-center gap-2 sm:gap-2.5 h-[108px] overflow-hidden ${
                            hasApproval
                              ? 'border-amber-300'
                              : workingCount > 0
                                ? 'border-apricot-line bg-apricot-soft/30'
                                : 'border-line/70'
                          }`}
                        >
                          <div className="flex justify-center items-center w-full max-w-[120px] overflow-hidden">
                            <Scene
                              id={activeSess?.id ?? `proj-${name}`}
                              engine={sceneEngine}
                              state={sceneState}
                              initial={initial}
                            />
                          </div>

                          {/* Activity HUD: Fixed Height with Locked Speech Bubble */}
                          <div className="flex flex-col justify-between h-[82px] min-w-0">
                            <div className="flex items-center justify-between gap-1 shrink-0 min-w-0">
                              <span
                                className={`inline-flex items-center gap-1 font-mono text-[9px] sm:text-[10px] font-bold px-1.5 sm:px-2 py-0.5 rounded-full whitespace-nowrap shrink-0 ${
                                  sceneEngine === 'claude'
                                    ? 'bg-apricot-soft text-apricot border border-apricot-line'
                                    : 'bg-azure-soft text-azure border border-azure-line'
                                }`}
                              >
                                <span className="shrink-0">{sceneEngine === 'claude' ? '⚡' : '🌀'}</span>
                                <span>{sceneEngine}</span>
                              </span>

                              {hasApproval ? (
                                <span className="inline-flex items-center gap-1 text-[9px] sm:text-[10px] font-bold text-amber-600 font-mono whitespace-nowrap shrink-0">
                                  <span className="w-1.5 h-1.5 sm:w-2 sm:h-2 rounded-full bg-amber-500 animate-pulse shrink-0" />
                                  <span>APPROVAL</span>
                                </span>
                              ) : workingCount > 0 ? (
                                <span className="inline-flex items-center gap-1 text-[9px] sm:text-[10px] font-bold text-apricot font-mono whitespace-nowrap shrink-0">
                                  <span className="w-1.5 h-1.5 sm:w-2 sm:h-2 rounded-full bg-sun animate-ping shrink-0" />
                                  <span>WORKING</span>
                                </span>
                              ) : (
                                <span className="inline-flex items-center gap-1 text-[9px] sm:text-[10px] font-semibold text-faint font-mono whitespace-nowrap shrink-0">
                                  <span className="w-1.5 h-1.5 rounded-full bg-emerald-600 shrink-0" />
                                  <span>READY</span>
                                </span>
                              )}
                            </div>

                            {/* FIXED HEIGHT SPEECH BUBBLE (h-[50px] — ZERO LAYOUT SHIFT!) */}
                            <div
                              className={`h-[50px] w-full bg-card rounded-xl px-2 sm:px-2.5 py-1.5 border text-xs text-ink font-medium leading-snug shadow-2xs flex items-center overflow-hidden ${
                                hasApproval
                                  ? 'border-amber-300'
                                  : workingCount > 0
                                    ? 'border-line'
                                    : 'border-line/80'
                              }`}
                            >
                              <span className="line-clamp-2 w-full text-[10.5px] sm:text-[11px] break-words">
                                {status
                                  ? plain(status.text)
                                  : nextStep
                                    ? nextStep.text
                                    : 'Click to open project desk'}
                              </span>
                            </div>
                          </div>
                        </div>

                        {/* 3. Footer: Activity relative time + desk hint / remaining steps */}
                        <div className="flex items-center justify-between px-1 text-[11px] font-mono text-faint">
                          <span>{relTime ? relTime : 'No recent activity'}</span>
                          {remainingSteps > 0 ? (
                            <span className="text-apricot font-semibold hover:underline">
                              {remainingSteps} next step{remainingSteps > 1 ? 's' : ''} →
                            </span>
                          ) : (
                            <span className="hover:text-azure">Click to open desk →</span>
                          )}
                        </div>
                      </article>
                    );
                  })}
                </div>
              </>
            ) : (
              /* =========================================================== */
              /* LAYER 2: FOCUSED PROJECT DESK (Full-Height Conversation)    */
              /* =========================================================== */
              <div className="h-full min-h-0 flex flex-col gap-2 overflow-hidden">
                {/* Project Header Bar */}
                <div className="rounded-2xl bg-card/95 border-2 border-line px-4 py-1.5 flex items-center justify-between gap-3 flex-wrap shadow-2xs shrink-0">
                  <div className="flex items-center gap-2.5 flex-wrap">
                    <h1 className="text-base font-bold text-ink tracking-tight">{focusedProject}</h1>
                    {focusedProject !== GENERAL && (
                      <CategoryBadge
                        category={categoryOf(focusedProject)}
                        onSet={(nextCat) => updateProject(focusedProject, { category: nextCat }).catch(() => {})}
                      />
                    )}
                    {/* Toggle Living Context (Next Steps) column so Conversation can take 100% space */}
                    <button
                      type="button"
                      onClick={() => toggleContextPanel()}
                      title={
                        contextCollapsed
                          ? `Show Living Context (next/${focusedProject}.md)`
                          : 'Minimize Living Context so the conversation takes full width'
                      }
                      className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-xl border text-[11px] font-mono transition cursor-pointer ${
                        contextCollapsed
                          ? 'bg-apricot-soft text-apricot border-apricot-line font-semibold'
                          : 'bg-paper/80 text-muted hover:text-ink border-line'
                      }`}
                    >
                      {contextCollapsed ? (
                        <>
                          <PanelLeftOpen className="w-3.5 h-3.5" />
                          <span>Show Next Steps ({focusedRemainingSteps})</span>
                        </>
                      ) : (
                        <>
                          <PanelLeftClose className="w-3.5 h-3.5" />
                          <span>Hide Next Steps</span>
                        </>
                      )}
                    </button>

                    {focusedItems.map((it) => {
                      const ref = it.kind === 'link' ? `@${it.ref}` : `library/${it.ref}`;
                      const Icon = it.kind === 'link' ? Link2 : FileText;
                      return (
                        <button
                          key={it.kind + it.ref}
                          type="button"
                          onClick={() => addToOmnibar(ref)}
                          title={`Add ${ref} to the Omnibar`}
                          className="inline-flex items-center gap-1 text-[10px] font-mono px-2 py-0.5 rounded-md bg-paper border border-line text-azure hover:bg-azure-soft cursor-pointer"
                        >
                          <Icon className="w-2.5 h-2.5 shrink-0" />
                          <span className="truncate max-w-[160px]">{ref}</span>
                        </button>
                      );
                    })}
                  </div>

                  {/* Quick Jump to Other Projects */}
                  <div className="flex items-center gap-1 flex-wrap">
                    {allProjectsList
                      .filter((p) => p !== focusedProject && !isArchived(p) && p !== GENERAL)
                      .slice(0, 6)
                      .map((op) => {
                        const opBusy = (byProject[op] ?? []).some((s) => s.status === 'running');
                        return (
                          <button
                            key={op}
                            type="button"
                            onClick={() => openProjectDesk(op)}
                            className="px-2.5 py-1 rounded-full text-[11px] font-medium text-muted hover:text-ink hover:bg-paper border border-transparent hover:border-line flex items-center gap-1.5 transition cursor-pointer"
                          >
                            <span className={`w-1.5 h-1.5 rounded-full ${opBusy ? 'bg-sun animate-pulse' : 'bg-emerald-700/60'}`} />
                            <span>{op}</span>
                          </button>
                        );
                      })}
                  </div>
                </div>

                {/* Deep-Dive Body: Left = Collapsible Living Context, Right = Full-Height Conversation Stream */}
                <div className="flex-1 min-h-0 flex flex-col lg:flex-row gap-2.5 lg:gap-1.5 items-stretch overflow-hidden">
                  {/* Hidden Living Context: a slim strip on the left edge brings it back */}
                  {contextCollapsed && (
                    <button
                      type="button"
                      onClick={() => toggleContextPanel(false)}
                      title={`Show Living Context (next/${focusedProject}.md)`}
                      aria-label="Show Living Context"
                      className="shrink-0 lg:w-9 rounded-2xl bg-card/95 hover:bg-card border-2 border-apricot-line px-3 py-2 lg:px-0 lg:py-3 flex lg:flex-col items-center gap-2 text-apricot shadow-2xs transition cursor-pointer"
                    >
                      <PanelLeftOpen className="w-4 h-4 shrink-0" />
                      <span className="text-[11px] font-mono font-semibold lg:[writing-mode:vertical-rl] lg:rotate-180 whitespace-nowrap">
                        Next steps{focusedRemainingSteps ? ` (${focusedRemainingSteps})` : ''}
                      </span>
                    </button>
                  )}
                  {/* LEFT SUB-COLUMN: Living Context (`workspace/next/<Project>.md`) */}
                  {!contextCollapsed && (
                    <div
                      className="w-full lg:w-(--ctx-w) lg:max-w-[50%] shrink-0 h-full max-h-full flex flex-col gap-2 min-h-0 overflow-hidden"
                      style={{ '--ctx-w': `${contextPanel.width}px` } as React.CSSProperties}
                    >
                    {/* Working agent frame, above the Living Context */}
                    {/* Always there on an open desk: working, or calmly waiting for instructions */}
                    {(() => {
                      const busy = activeFocusedSession?.status === 'running';
                      return (
                        <div className={`shrink-0 rounded-2xl bg-card/95 border-2 shadow-2xs overflow-hidden ${busy ? 'border-apricot-line' : 'border-azure-line'}`}>
                          <div className="office-floor px-4 py-2.5 flex items-center gap-3">
                            <Scene
                              id={`focus-${activeFocusedSession?.id ?? focusedProject}`}
                              engine={activeFocusedSession?.engine ?? engine}
                              state={busy ? 'working' : 'waiting'}
                              initial={focusedProject}
                            />
                            <div className="min-w-0 flex flex-col gap-1">
                              {busy ? (
                                <span className="self-start inline-flex items-center gap-1.5 px-2 py-0.5 rounded-xl bg-apricot-soft border border-apricot-line text-xs font-mono font-bold text-apricot">
                                  <span className="w-2 h-2 rounded-full bg-sun animate-pulse" />
                                  Working…
                                </span>
                              ) : (
                                <span className="self-start inline-flex items-center gap-1.5 px-2 py-0.5 rounded-xl bg-azure-soft border border-azure-line text-xs font-mono font-semibold text-azure">
                                  <span className="w-2 h-2 rounded-full bg-azure animate-softglow" />
                                  Waiting for instructions
                                </span>
                              )}
                              {activeFocusedSession && (
                                <span className="text-[11px] text-muted truncate" title={activeFocusedSession.title}>
                                  {activeFocusedSession.title}
                                </span>
                              )}
                            </div>
                          </div>
                        </div>
                      );
                    })()}
                    <div className="flex-1 min-h-0 rounded-2xl bg-card/95 border-2 border-line p-3 flex flex-col gap-2.5 overflow-hidden shadow-2xs">
                      <div className="flex items-center justify-between border-b border-line/60 pb-2 shrink-0">
                        <div>
                          <span className="text-xs font-bold text-ink">Living Context</span>
                          <span className="block text-[10px] font-mono text-faint">next/{focusedProject}.md</span>
                        </div>
                        <div className="flex items-center gap-1">
                          <button
                            type="button"
                            onClick={() => {
                              if (!editingRawHandoff) {
                                setRawHandoffDraft(
                                  focusedCtx?.raw ||
                                    `## Last done\n- \n\n## Next\n- [ ] \n\n## Notes\n- \n`
                                );
                              }
                              setEditingRawHandoff((v) => !v);
                            }}
                            title={editingRawHandoff ? 'Cancel' : 'Edit MD'}
                            aria-label={editingRawHandoff ? 'Cancel' : 'Edit MD'}
                            className="inline-flex items-center gap-1 px-2 py-1 rounded-lg bg-paper border border-line text-[10px] font-mono text-muted hover:text-ink cursor-pointer"
                          >
                            <Edit3 className="w-3 h-3" />
                          </button>
                          <button
                            type="button"
                            onClick={() => toggleContextPanel(true)}
                            title="Minimize Living Context"
                            className="p-1 rounded-lg bg-paper border border-line text-muted hover:text-ink cursor-pointer"
                          >
                            <PanelLeftClose className="w-3.5 h-3.5" />
                          </button>
                        </div>
                      </div>

                      {editingRawHandoff ? (
                        <div className="space-y-2 flex-1 min-h-0 flex flex-col">
                          <textarea
                            rows={10}
                            value={rawHandoffDraft}
                            onChange={(e) => setRawHandoffDraft(e.target.value)}
                            className="w-full flex-1 min-h-0 bg-paper/70 border border-line rounded-xl p-2.5 text-xs font-mono text-ink focus:outline-none focus:border-azure resize-none"
                          />
                          <div className="flex justify-end gap-2 shrink-0">
                            <button
                              type="button"
                              onClick={() => {
                                updateProjectContext(focusedProject, { raw: rawHandoffDraft })
                                  .then(() => {
                                    setEditingRawHandoff(false);
                                    refreshHubs();
                                  })
                                  .catch((err) => console.error(err));
                              }}
                              className="px-3 py-1.5 rounded-xl bg-sun text-ink text-xs font-semibold cursor-pointer"
                            >
                              Save next/{focusedProject}.md
                            </button>
                          </div>
                        </div>
                      ) : (
                        <div className="flex-1 min-h-0 overflow-y-auto space-y-3 pr-1">
                          {/* Next Steps Checklist */}
                          <div className="space-y-2">
                            <div className="flex items-center justify-between">
                              <span className="text-[10px] font-mono uppercase tracking-wider text-faint">Next steps</span>
                              <span className="text-[10px] font-mono text-faint">{focusedRemainingSteps} remaining</span>
                            </div>

                            <div className="space-y-1.5">
                              {(focusedCtx?.next ?? []).map((step) => (
                                <div
                                  key={step.index}
                                  className={`group flex items-start gap-2 p-2 rounded-xl bg-paper/45 border border-line/60 ${
                                    step.done ? 'opacity-55' : ''
                                  }`}
                                >
                                  <input
                                    type="checkbox"
                                    checked={step.done}
                                    onChange={() => {
                                      updateProjectContext(focusedProject, { toggleIndex: step.index })
                                        .then(() => refreshHubs())
                                        .catch((err) => console.error(err));
                                    }}
                                    className="mt-0.5 cursor-pointer accent-azure"
                                  />
                                  <span className={`text-xs text-ink flex-1 leading-snug break-words ${step.done ? 'line-through' : ''}`}>
                                    {step.text}
                                  </span>
                                  {!step.done && (
                                    <button
                                      type="button"
                                      onClick={() => {
                                        actions
                                          .create(`p:${focusedProject} ${step.text}`)
                                          .then((id) => setFocusedSessionId(id))
                                          .catch((err) => console.error(err));
                                      }}
                                      title="Assign an agent to this step"
                                      className="opacity-0 group-hover:opacity-100 text-[10px] font-mono text-apricot hover:underline shrink-0 cursor-pointer"
                                    >
                                      run →
                                    </button>
                                  )}
                                </div>
                              ))}
                            </div>

                            {/* Add Step to next/<Project>.md */}
                            <form
                              onSubmit={(e) => {
                                e.preventDefault();
                                if (!newStepText.trim()) return;
                                updateProjectContext(focusedProject, { addStep: newStepText.trim() })
                                  .then(() => {
                                    setNewStepText('');
                                    refreshHubs();
                                  })
                                  .catch((err) => console.error(err));
                              }}
                              className="flex items-center gap-1.5 pt-1"
                            >
                              <input
                                value={newStepText}
                                onChange={(e) => setNewStepText(e.target.value)}
                                placeholder={`Add step to next/${focusedProject}.md…`}
                                className="flex-1 bg-paper/60 border border-line rounded-xl px-2.5 py-1.5 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure"
                              />
                              <button
                                type="submit"
                                disabled={!newStepText.trim()}
                                className="px-2.5 py-1.5 rounded-xl bg-paper border border-line hover:border-azure text-xs font-mono text-ink disabled:opacity-40 cursor-pointer"
                              >
                                + Add
                              </button>
                            </form>
                          </div>

                          {/* Last Done */}
                          <div className="space-y-1">
                            <div className="text-[10px] font-mono uppercase tracking-wider text-faint">Last done</div>
                            <p className="text-xs text-ink leading-relaxed bg-paper/55 rounded-xl p-2.5 border border-line/60 whitespace-pre-line break-words">
                              {focusedCtx?.lastDone ||
                                'No handoff recorded yet. Agents update this automatically after completing tasks.'}
                            </p>
                          </div>

                          {/* Notes & Rules */}
                          {focusedCtx?.notes && (
                            <div className="space-y-1">
                              <div className="text-[10px] font-mono uppercase tracking-wider text-faint">Project rules & notes</div>
                              <p className="text-[11px] text-muted font-mono bg-paper/40 rounded-xl p-2.5 border border-line/60 whitespace-pre-line break-words">
                                {focusedCtx.notes}
                              </p>
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                    </div>
                  )}
                  {!contextCollapsed && <ResizeHandle label="Living Context width" {...contextPanel.handle} />}

                  {/* RIGHT SUB-COLUMN: Active Project Sessions & Conversation Stream (takes the rest) */}
                  <div
                    className={`flex-1 min-w-0 h-full min-h-0 rounded-2xl bg-card/95 border-2 border-line overflow-hidden flex flex-col shadow-2xs`}
                  >
                    {/* Session Switcher Bar: skipped when there's one session and nothing else to show, to give the chat height */}
                    {(sessionTabs.length > 1 || !activeFocusedSession) && (
                    <div className="px-3.5 py-1.5 bg-paper/65 border-b border-line flex items-center justify-between gap-2 flex-wrap shrink-0">
                      <div className="flex items-center gap-1.5 overflow-x-auto max-w-full py-0.5">
                        {sessionTabs.map((s) => {
                          const st = deskStatus(s, logs[s.id]?.at(-1));
                          const on = s.id === activeFocusedSession?.id;
                          return (
                            <div
                              key={s.id}
                              onClick={() => setFocusedSessionId(s.id)}
                              className={`group/tab pl-2.5 pr-1.5 py-1 rounded-xl text-xs flex items-center gap-1.5 transition shrink-0 cursor-pointer ${
                                on
                                  ? 'bg-ink text-card font-semibold'
                                  : 'bg-card text-muted hover:text-ink border border-line'
                              }`}
                            >
                              <span
                                className={`w-2 h-2 rounded-full shrink-0 ${st.state === 'working' ? 'animate-pulse' : ''}`}
                                style={{ background: BULB[st.state] }}
                              />
                              <span className="truncate max-w-[180px]">{s.title}</span>
                              <span className="opacity-60 group-hover/tab:opacity-100">
                                <HoldButton label="Close session" ms={1200} onConfirm={() => actions.close(s.id)} />
                              </span>
                            </div>
                          );
                        })}
                      </div>

                      <div className="flex items-center gap-2 shrink-0">
                        {!activeFocusedSession && newTaskButton}
                      </div>
                    </div>
                    )}

                    {activeFocusedSession ? (
                      <div className="flex-1 min-h-0 flex flex-col overflow-hidden">
                        <SessionPanel
                          key={activeFocusedSession.id}
                          id={activeFocusedSession.id}
                          live={activeFocusedSession}
                          logs={logs[activeFocusedSession.id] ?? []}
                          approvals={approvals.filter((a) => a.session === activeFocusedSession.id)}
                          actions={actions}
                          toolbarExtra={newTaskButton}
                        />
                      </div>
                    ) : (
                      <div className="flex-1 flex flex-col items-center justify-center p-8 text-center space-y-3">
                        <div className="office-floor rounded-2xl border border-line/70 px-6 py-3">
                          <Scene id={`empty-${focusedProject}`} engine={engine} state="done" initial={focusedProject} />
                        </div>
                        <p className="text-xs font-semibold text-ink">No active agent session for {focusedProject}</p>
                        <p className="text-[11px] text-muted max-w-sm">
                          Click &quot;run →&quot; next to any step in <code className="font-mono">next/{focusedProject}.md</code> or
                          send a prompt in the Omnibar above to hire an agent at this desk.
                        </p>
                      </div>
                    )}
                  </div>
                </div>
              </div>
            )}
          </div>
        </div>
      </main>

      {/* Floating Quick Notes Button (Bottom-Right) */}
      {!(viewMode === 'cockpit' && !focusedProject && hyperfocus) && (
        <NotesButton drawerOpen={!!selectedNode || isSessionDrawer} />
      )}

      {/* Slide-Over Detail Drawer (Brain Hubs or Standalone Session) */}
      <DetailDrawer
        selectedNode={selectedNode}
        sessionId={isSessionDrawer ? selectedId : null}
        liveSession={isSessionDrawer && selectedId ? sessions[selectedId] : undefined}
        logs={isSessionDrawer && selectedId ? logs[selectedId] ?? [] : []}
        approvals={isSessionDrawer && selectedId ? approvals.filter((a) => a.session === selectedId) : []}
        actions={actions}
        onOpenSession={openSessionById}
        onSelectHub={setSelectedId}
        onClose={() => setSelectedId(null)}
      />

      {setup && <SetupWizard workspace={setup.workspace} onDone={() => setSetup(null)} />}

      {/* Toasts */}
      <div className="fixed top-20 right-4 z-50 flex flex-col gap-2 w-[340px] max-w-[calc(100vw-2rem)] pointer-events-none">
        {toasts.map((t) => (
          <div
            key={t.key}
            className={`animate-pop pointer-events-auto rounded-xl bg-sheet border border-line border-l-4 p-2.5 shadow-[0_12px_32px_-12px_color-mix(in_srgb,var(--color-shadow)_60%,transparent)] flex items-start gap-2 ${TOAST_TONE[t.tone]}`}
          >
            <button
              type="button"
              onClick={() => {
                if (t.sessionId) openSessionById(t.sessionId);
                setToasts((prev) => prev.filter((x) => x.key !== t.key));
              }}
              className="flex-1 text-left min-w-0 cursor-pointer"
            >
              <p className="text-xs font-semibold text-ink truncate flex items-center gap-1.5">
                <span className={`w-2 h-2 rounded-full shrink-0 ${TOAST_DOT[t.tone]}`} />
                <span className="truncate">{t.title}</span>
              </p>
              {t.body && <p className="text-[11px] text-muted line-clamp-2 mt-0.5">{t.body}</p>}
            </button>
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                setToasts((prev) => prev.filter((x) => x.key !== t.key));
              }}
              className="text-muted hover:text-ink p-1 rounded-lg hover:bg-paper transition cursor-pointer shrink-0"
              title="Close notification"
              aria-label="Close notification"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}
