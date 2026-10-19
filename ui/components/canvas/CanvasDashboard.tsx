'use client';

import React, { useState, useCallback, useEffect, useMemo, useRef } from 'react';
import {
  ReactFlow,
  Background,
  Controls,
  MiniMap,
  BackgroundVariant,
  Node,
  Edge,
  ConnectionLineType,
  ReactFlowProvider,
  type NodeChange,
  useReactFlow,
  type FitViewOptions,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';

import CoreMenu, { HUBS } from './nodes/CoreNode';
import { updateProject, type ProjectItem, type ProjectMeta } from '../drawer/ProjectTag';
import HomeNode from './nodes/HomeNode';
import ProjectNode from './nodes/ProjectNode';
import CategoryNode from './nodes/CategoryNode';
import { type Session } from './nodes/DeskNode';
import PriorityNode from './nodes/PriorityNode';
import Plant from './Plant';
import NotesButton from './NotesButton';
import DetailDrawer from '../drawer/DetailDrawer';
import type { Approval } from '../drawer/AgentQuestion';
import Omnibar, { addToOmnibar, focusOmnibar } from '../bars/Omnibar';
import ClockBar, { type Clock } from '../bars/ClockBar';

import StudyCard, { type Study } from '../study/StudyCard';
import SetupWizard from '../settings/SetupWizard';
import { askNotifyPermission, notify } from '@/lib/notify';

type Toast = { key: number; tone: 'done' | 'error' | 'reminder'; title: string; body: string; sessionId?: string };
const TOAST_TONE = {
  done: 'border-[#b9dcc6] bg-[#eef7f1]',
  error: 'border-red-200 bg-red-50',
  reminder: 'border-apricot-line bg-apricot-soft',
};

export type Engine = 'claude' | 'agy';
export type { Session };

const nodeTypes = { home: HomeNode, project: ProjectNode, category: CategoryNode };

const GENERAL = 'General';
// Fit below the task bar and clock, and not up close: a few nodes would otherwise fill the screen.
const FIT: FitViewOptions = { padding: { top: '190px', bottom: '60px', left: '80px', right: '80px' }, maxZoom: 1 };
// Home sits at the origin; projects or categories go around it on a ring that grows with their number.
const HOME = { w: 280, h: 176 };
const PROJECT = { w: 210, h: 158 };
const CATEGORY = { w: 225, h: 112 };

function sidesBetween(dx: number, dy: number): [string, string] {
  if (Math.abs(dx) > Math.abs(dy) * 1.4) {
    return dx > 0 ? ['right', 'left'] : ['left', 'right'];
  }
  return dy > 0 ? ['bottom', 'top'] : ['top', 'bottom'];
}

function ring(i: number, n: number, nodeW = PROJECT.w, nodeH = PROJECT.h, baseR = 360) {
  const r = Math.max(baseR, n * 75);
  const a = (i / Math.max(1, n)) * 2 * Math.PI - Math.PI / 2;
  const x = Math.cos(a) * r;
  const y = Math.sin(a) * r * 0.78;
  const side = sidesBetween(x, y);
  return {
    angle: a,
    center: { x: HOME.w / 2 + x, y: HOME.h / 2 + y },
    position: { x: HOME.w / 2 + x - nodeW / 2, y: HOME.h / 2 + y - nodeH / 2 },
    side,
  };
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
  send: (id: string, prompt: string) => Promise<void>;
  stop: (id: string) => Promise<unknown>;
  close: (id: string) => Promise<void>;
};

function InnerCanvas() {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [engine, setEngine] = useState<Engine>('claude');
  const [claudeModel, setClaudeModel] = useState<string>('');
  const [agyModel, setAgyModel] = useState<string>('');
  // Open sessions (the Office), keyed by id; closed ones drop out and live in History.
  const [sessions, setSessions] = useState<Record<string, Session>>({});
  // Recent progress lines per session (live only; the final answer is saved as a turn).
  const [logs, setLogs] = useState<Record<string, string[]>>({});
  const [approvals, setApprovals] = useState<Approval[]>([]);
  const askedRef = useRef<Set<string>>(new Set());
  const [hubData, setHubData] = useState<Record<string, object>>({});
  // Links and library items filed under projects; each shows in its project's cubicle.
  const [projectItems, setProjectItems] = useState<ProjectItem[]>([]);
  // Explicit project metadata (category, archived) + all discovered project names.
  const [projectMetaList, setProjectMetaList] = useState<ProjectMeta[]>([]);
  const [projectNames, setProjectNames] = useState<string[]>([]);
  // Canvas project filters & grouping
  const [searchQuery, setSearchQuery] = useState('');
  const [activeCategory, setActiveCategory] = useState('');
  const [groupByCategory, setGroupByCategory] = useState(true);
  const [collapsedCategories, setCollapsedCategories] = useState<Record<string, boolean>>({});
  const [showArchivedOnCanvas, setShowArchivedOnCanvas] = useState(false);

  // Bumped on every "tasks" event so the Priorities board refetches.
  const [tasksVersion, setTasksVersion] = useState(0);
  // In-app toasts (agent finished / failed, reminder due). System notifications too when the tab is hidden.
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [clock, setClock] = useState<Clock | null>(null);
  const [study, setStudy] = useState<Study | null>(null);
  // first run (no settings.json yet): the setup wizard, over everything
  const [setup, setSetup] = useState<{ workspace: string } | null>(null);
  // Last known status per session, to spot running → done/error transitions.
  const statusRef = useRef<Record<string, string>>({});

  const alertUser = useCallback((t: Omit<Toast, 'key'>) => {
    notify(t.title, t.body, t.sessionId ?? t.title, t.sessionId ? () => setSelectedId(t.sessionId!) : undefined);
    const key = Date.now() + Math.random();
    setToasts((prev) => [...prev.slice(-3), { ...t, key }]);
    setTimeout(() => setToasts((prev) => prev.filter((x) => x.key !== key)), 7000);
  }, []);

  const refreshHubs = useCallback(async () => {
    try {
      const [packs, stats, links, shortcuts, learn, projects] = await Promise.all([
        fetch('/api/packs').then((r) => r.json()).catch(() => ({ packs: [] })),
        fetch('/api/stats').then((r) => r.json()),
        fetch('/api/links').then((r) => r.json()),
        fetch('/api/shortcuts').then((r) => r.json()),
        fetch('/api/learn').then((r) => r.json()),
        fetch('/api/projects').then((r) => r.json()).catch(() => ({ projects: [], archived: [], meta: [], items: [] })),
      ]);
      setProjectItems(projects.items ?? []);
      setProjectMetaList(projects.meta ?? []);
      setProjectNames([...(projects.projects ?? []), ...(projects.archived ?? [])]);
      // rev changes on every refresh so open drawer panels refetch (renames don't change counts).
      const rev = Date.now();
      setHubData({
        projects: { count: projects.projects?.length ?? 0, rev },
        packs: { count: packs.packs?.length ?? 0, rev },
        library: { count: stats.documents ?? 0, rev },
        links: { count: links.links?.length ?? 0, rev },
        history: { count: stats.closed ?? 0, rev },
        launchpad: { count: shortcuts.shortcuts?.length ?? 0, rev },
        learn: { count: learn.subjects?.length ?? 0, rev },
        settings: { rev },
      });
    } catch (e) {
      console.error('Relie server unreachable (is relie/server running?):', e);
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

  // Live updates for every agent from the Rust server (SSE). On (re)connect, reload to catch anything missed.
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
        if (!msg.study.active) refreshHubs(); // counts changed
      } else if (msg.type === 'clock') {
        setClock(msg.clock);
        if (msg.event === 'pause_due') alertUser({ tone: 'reminder', title: '☕ Pause time', body: 'Stand up, drink water, look away from the screen.' });
        if (msg.event === 'pause_over') alertUser({ tone: 'done', title: '💪 Back to work', body: msg.clock.note ?? '' });
      } else if (msg.type === 'library' || msg.type === 'links' || msg.type === 'shortcuts' || msg.type === 'settings' || msg.type === 'packs' || msg.type === 'projects') {
        if (msg.type === 'settings') loadSettings();
        refreshHubs();
      } else if (msg.type === 'tasks') {
        setTasksVersion((v) => v + 1);
      } else if (msg.type === 'approvals') {
        const list: Approval[] = msg.approvals;
        // alert once per new question: the agent is stuck until someone answers
        for (const a of list) {
          if (askedRef.current.has(a.id)) continue;
          askedRef.current.add(a.id);
          alertUser({
            tone: 'reminder',
            title: a.tool === 'AskUserQuestion' ? '❓ An agent is asking you' : `🔐 An agent wants to use ${a.tool}`,
            body: 'Open the agent to answer.',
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

  const actions = useMemo<SessionActions>(
    () => ({
      create: async (prompt) => {
        askNotifyPermission(); // first launch asks, so "done" can notify later
        const { session } = await post('/api/sessions', { prompt, engine });
        upsert(session);
        return session.id;
      },
      send: async (id, prompt) => {
        setLogs((prev) => ({ ...prev, [id]: [] }));
        upsert((await post(`/api/sessions/${id}/messages`, { prompt })).session);
      },
      stop: (id) => post(`/api/sessions/${id}/stop`),
      close: async (id) => {
        await post(`/api/sessions/${id}/close`);
        // Leave the Office right away; the SSE event confirms it (and refreshes the History count).
        setSessions((prev) => {
          const next = { ...prev };
          delete next[id];
          return next;
        });
        setSelectedId(null);
      },
    }),
    [engine, upsert]
  );

  const metaByName = useMemo(() => {
    const map: Record<string, ProjectMeta> = {};
    for (const m of projectMetaList) {
      map[m.name.toLowerCase()] = m;
    }
    return map;
  }, [projectMetaList]);

  // Everything on the canvas is derived from data; nothing is dragged around.
  const { nodes, edges } = useMemo(() => {
    const open = Object.values(sessions);
    const byProject: Record<string, Session[]> = {};
    const canonicalName: Record<string, string> = { general: GENERAL };

    const ensureProject = (rawName: string) => {
      const trimmed = rawName.trim();
      const key = !trimmed || trimmed.toLowerCase() === 'general' ? 'general' : trimmed.toLowerCase();
      if (!canonicalName[key]) {
        canonicalName[key] = metaByName[key]?.name ?? trimmed;
      }
      const name = canonicalName[key];
      byProject[name] ??= [];
      return name;
    };

    for (const s of open) {
      const name = ensureProject(s.project ?? '');
      byProject[name].push(s);
    }
    // a project with filed links/files, explicit metadata, or discovered in /api/projects gets its node
    for (const i of projectItems) ensureProject(i.project);
    for (const pName of projectNames) {
      if (pName && pName.toLowerCase() !== 'general') ensureProject(pName);
    }
    for (const m of projectMetaList) {
      if (m.name && m.name.toLowerCase() !== 'general') ensureProject(m.name);
    }

    const allNames = Object.keys(byProject).sort((a, b) =>
      a === GENERAL ? -1 : b === GENERAL ? 1 : a.localeCompare(b)
    );

    const isArchived = (name: string) => name !== GENERAL && !!metaByName[name.toLowerCase()]?.archived;
    const categoryOf = (name: string) => (name === GENERAL ? '' : metaByName[name.toLowerCase()]?.category ?? '');

    // Categories across non-archived (or visible) projects
    const categorySet = new Set<string>();
    for (const n of allNames) {
      if (!showArchivedOnCanvas && isArchived(n)) continue;
      const c = categoryOf(n);
      if (c) categorySet.add(c);
    }
    const categories = Array.from(categorySet).sort((a, b) => a.localeCompare(b));

    const archivedProjects: ProjectMeta[] = allNames
      .filter((n) => isArchived(n))
      .map((n) => ({
        name: n,
        category: categoryOf(n),
        archived: true,
      }));

    // Filter projects for the canvas based on archive state, category filter, and search query
    const q = searchQuery.trim().toLowerCase();
    const visibleNames = allNames.filter((name) => {
      if (!showArchivedOnCanvas && isArchived(name)) return false;
      const cat = categoryOf(name);
      if (activeCategory === '__uncategorized__' && cat) return false;
      if (activeCategory && activeCategory !== '__uncategorized__' && cat !== activeCategory) return false;
      if (!q) return true;
      const pSessions = byProject[name] ?? [];
      const pItems = projectItems.filter((it) => it.project.toLowerCase() === name.toLowerCase());
      return (
        name.toLowerCase().includes(q) ||
        cat.toLowerCase().includes(q) ||
        pSessions.some((s) => s.title.toLowerCase().includes(q)) ||
        pItems.some((it) => it.ref.toLowerCase().includes(q))
      );
    });

    const activeProjectCount = allNames.filter((n) => n !== GENERAL && !isArchived(n)).length;
    const nonGeneralUncategorizedCount = visibleNames.filter((n) => n !== GENERAL && !categoryOf(n)).length;
    const groupUncategorized =
      nonGeneralUncategorizedCount > 0 && (categories.length > 0 || nonGeneralUncategorizedCount > 4);
    const groupKeys = [...categories, ...(groupUncategorized ? ['Uncategorized'] : [])];
    const allCategoriesCollapsed =
      groupKeys.length > 0 && groupKeys.every((c) => !!collapsedCategories[c]);

    const nodes: Node[] = [
      {
        id: 'home',
        type: 'home',
        position: { x: 0, y: 0 },
        initialWidth: HOME.w,
        initialHeight: HOME.h,
        data: {
          projects: activeProjectCount,
          sessions: open.length,
          working: open.filter((s) => s.status === 'running').length,
          categories,
          activeCategory,
          onCategoryChange: setActiveCategory,
          groupByCategory,
          onToggleGroupByCategory: () => setGroupByCategory((v) => !v),
          allCategoriesCollapsed,
          onToggleAllCategories: () => {
            if (allCategoriesCollapsed) {
              setCollapsedCategories({});
            } else {
              setCollapsedCategories(Object.fromEntries(groupKeys.map((c) => [c, true])));
            }
          },
          searchQuery,
          onSearchChange: setSearchQuery,
          archivedProjects,
          showArchivedOnCanvas,
          onToggleShowArchived: () => setShowArchivedOnCanvas((v) => !v),
          onUnarchiveProject: (name: string) => {
            updateProject(name, { archived: false }).catch((e) => console.error('unarchive failed', e));
          },
          onNewProject: (name: string, category: string) => {
            updateProject(name, { category, archived: false }).catch((e) => console.error('create project failed', e));
            addToOmnibar(`p:${name} `);
          },
          onOpenProjectsDrawer: () => setSelectedId('projects'),
        },
      },
    ];
    const edges: Edge[] = [];

    const makeProjectNode = (
      name: string,
      position: { x: number; y: number },
      sourceId: string,
      sourceHandle: string,
      targetHandle: string
    ) => {
      const list = (byProject[name] ?? []).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
      const busy = list.some((s) => s.status === 'running');
      const archived = isArchived(name);
      const category = categoryOf(name);
      nodes.push({
        id: `project:${name}`,
        type: 'project',
        position,
        initialWidth: PROJECT.w,
        initialHeight: PROJECT.h,
        data: {
          name,
          category,
          archived,
          sessions: list,
          items: projectItems.filter((it) => it.project.toLowerCase() === name.toLowerCase()),
          logs,
          selectedId,
          onSelect: setSelectedId,
          onClose: (id: string) => {
            if (id === selectedId) setSelectedId(null);
            actions.close(id).catch((e) => console.error('close failed', e));
          },
          onNewTask: () => (name === GENERAL ? focusOmnibar() : addToOmnibar(`p:${name} `)),
          onSetCategory:
            name === GENERAL
              ? undefined
              : (nextCat: string) => {
                  updateProject(name, { category: nextCat }).catch((e) => console.error('set category failed', e));
                },
          onToggleArchive:
            name === GENERAL
              ? undefined
              : () => {
                  updateProject(name, { archived: !archived }).catch((e) => console.error('archive toggle failed', e));
                },
        },
      });
      edges.push({
        id: `e-${sourceId}-${name}`,
        source: sourceId,
        target: `project:${name}`,
        sourceHandle,
        targetHandle,
        animated: busy,
        style: { stroke: busy ? '#d08a35' : '#5e9fd0', strokeWidth: 1.6, strokeDasharray: '4 4' },
      });
    };

    const useCategoryGrouping = groupByCategory && groupKeys.length > 0 && !activeCategory;

    if (!useCategoryGrouping) {
      // Flat ring around Home (sorted by category then name so related projects sit together)
      const sorted = [...visibleNames].sort((a, b) => {
        if (a === GENERAL) return -1;
        if (b === GENERAL) return 1;
        return categoryOf(a).localeCompare(categoryOf(b)) || a.localeCompare(b);
      });
      sorted.forEach((name, i) => {
        const { position, side } = ring(i, sorted.length);
        makeProjectNode(name, position, 'home', side[0], side[1]);
      });
    } else {
      // Grouped by Category: Category nodes + General sit on the inner ring around Home;
      // expanded categories fan their projects out on an outer arc.
      const byCat = new Map<string, string[]>();
      const directProjects: string[] = [];
      for (const name of visibleNames) {
        if (name === GENERAL) {
          directProjects.push(name);
          continue;
        }
        const c = categoryOf(name);
        if (!c) {
          if (groupUncategorized) {
            const list = byCat.get('Uncategorized') ?? [];
            list.push(name);
            byCat.set('Uncategorized', list);
          } else {
            directProjects.push(name);
          }
        } else {
          const list = byCat.get(c) ?? [];
          list.push(name);
          byCat.set(c, list);
        }
      }

      type InnerSlot =
        | { kind: 'project'; name: string }
        | { kind: 'category'; category: string; projects: string[] };

      const innerSlots: InnerSlot[] = [];
      for (const name of directProjects) {
        innerSlots.push({ kind: 'project', name });
      }
      for (const [cat, projNames] of Array.from(byCat.entries()).sort(([a], [b]) =>
        a === 'Uncategorized' ? 1 : b === 'Uncategorized' ? -1 : a.localeCompare(b)
      )) {
        innerSlots.push({ kind: 'category', category: cat, projects: projNames });
      }

      innerSlots.forEach((slot, i) => {
        if (slot.kind === 'project') {
          const { position, side } = ring(i, innerSlots.length, PROJECT.w, PROJECT.h, 360);
          makeProjectNode(slot.name, position, 'home', side[0], side[1]);
        } else {
          const { angle, center, position, side } = ring(i, innerSlots.length, CATEGORY.w, CATEGORY.h, 360);
          const catId = `category:${slot.category}`;
          const collapsed = !!collapsedCategories[slot.category] && !q;
          const summaries = slot.projects.map((pName) => ({
            name: pName,
            sessions: (byProject[pName] ?? []).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)),
            itemCount: projectItems.filter((it) => it.project.toLowerCase() === pName.toLowerCase()).length,
          }));
          const busy = summaries.some((p) => p.sessions.some((s) => s.status === 'running'));

          nodes.push({
            id: catId,
            type: 'category',
            position,
            initialWidth: CATEGORY.w,
            initialHeight: CATEGORY.h,
            data: {
              category: slot.category,
              projects: summaries,
              collapsed,
              onToggle: () =>
                setCollapsedCategories((prev) => ({
                  ...prev,
                  [slot.category]: !prev[slot.category],
                })),
              onSelectSession: setSelectedId,
              onNewProjectTask: (pName: string) => addToOmnibar(`p:${pName} `),
            },
          });

          edges.push({
            id: `e-home-${catId}`,
            source: 'home',
            target: catId,
            sourceHandle: side[0],
            targetHandle: `in-${side[1]}`,
            animated: busy,
            style: { stroke: busy ? '#d08a35' : '#5e9fd0', strokeWidth: 2, strokeDasharray: collapsed ? undefined : '4 4' },
          });

          if (!collapsed) {
            const count = slot.projects.length;
            const spread = Math.min(Math.PI * 0.65, Math.max(0.42, (count - 1) * 0.34));
            const outerDist = Math.max(290, count * 65);
            slot.projects.forEach((pName, j) => {
              const offset = count === 1 ? 0 : (j / (count - 1) - 0.5) * spread;
              const a = angle + offset;
              const px = center.x + Math.cos(a) * outerDist;
              const py = center.y + Math.sin(a) * outerDist * 0.82;
              const [outSide, inSide] = sidesBetween(px - center.x, py - center.y);
              makeProjectNode(
                pName,
                { x: px - PROJECT.w / 2, y: py - PROJECT.h / 2 },
                catId,
                `out-${outSide}`,
                inSide
              );
            });
          }
        }
      });
    }

    return { nodes: nodes.map((n) => ({ ...n, draggable: false, selectable: false })), edges };
  }, [
    sessions,
    logs,
    selectedId,
    actions,
    projectItems,
    projectNames,
    projectMetaList,
    metaByName,
    searchQuery,
    activeCategory,
    groupByCategory,
    collapsedCategories,
    showArchivedOnCanvas,
  ]);

  // The nodes above are rebuilt on every update (logs, status). React Flow keeps a node's handle positions only
  // while the node carries its `measured` size, so without this the edges vanish until a node happens to resize.
  const [measured, setMeasured] = useState<Record<string, { width: number; height: number }>>({});
  const onNodesChange = useCallback((changes: NodeChange[]) => {
    const sized = changes.flatMap((c) => (c.type === 'dimensions' && c.dimensions ? [{ id: c.id, ...c.dimensions }] : []));
    if (sized.length) setMeasured((m) => ({ ...m, ...Object.fromEntries(sized.map(({ id, ...d }) => [id, d])) }));
  }, []);
  const shownNodes = useMemo(() => nodes.map((n) => (measured[n.id] ? { ...n, measured: measured[n.id] } : n)), [nodes, measured]);

  // Refit when nodes appear or collapse/expand, so the layout stays in view.
  const { fitView } = useReactFlow();
  const nodeCount = nodes.length;
  useEffect(() => {
    const t = setTimeout(() => fitView({ ...FIT, duration: 400 }), 50);
    return () => clearTimeout(t);
  }, [nodeCount, fitView]);

  // The drawer shows a hub (or the Core's About), else a session, at a desk or picked from History.
  const hub = selectedId === 'core-brain' ? { id: 'core-brain', label: 'Relie Core' } : HUBS.find((h) => h.id === selectedId);
  const selectedNode = hub ? { id: hub.id, data: { label: hub.label, ...hubData[hub.id] } } : null;
  const isSession = !!selectedId && !selectedNode;

  return (
    <div className="relative w-screen h-screen overflow-hidden bg-paper bg-[radial-gradient(ellipse_80%_70%_at_50%_-10%,#efe4d0,#e8dcc4)] font-sans select-none">
      <div className="absolute top-8 inset-x-0 z-40 px-6 pointer-events-none flex flex-col items-center gap-2.5">
        <div className="relative z-30 pointer-events-auto w-full max-w-2xl">
          <Omnibar
            onRun={actions.create}
            engine={engine}
            onEngineChange={changeEngine}
            model={engine === 'claude' ? claudeModel : agyModel}
            onModelChange={changeModel}
            menu={<CoreMenu counts={hubData} selectedId={selectedId} onOpen={setSelectedId} />}
          />
        </div>
        <div className="relative z-10 pointer-events-auto">
          <ClockBar clock={clock} />
        </div>
        {study && (
          <div className="relative z-10 pointer-events-auto">
            <StudyCard study={study} onClose={() => setStudy(null)} />
          </div>
        )}
      </div>

      {/* Priorities float top-right like the task bar: the top one shows, hover for the rest */}
      <div className="absolute top-4 right-4 z-40">
        <PriorityNode data={{ version: tasksVersion, sessions, hire: actions.create, openSession: setSelectedId }} />
      </div>

      <ReactFlow
        nodes={shownNodes}
        edges={edges}
        onNodesChange={onNodesChange}
        onPaneClick={() => setSelectedId(null)}
        nodeTypes={nodeTypes}
        fitView
        fitViewOptions={FIT}
        minZoom={0.15}
        maxZoom={1.8}
        proOptions={{ hideAttribution: true }}
        connectionLineType={ConnectionLineType.SmoothStep}
      >
        <Background variant={BackgroundVariant.Dots} gap={24} size={1.8} color="rgba(232, 145, 45, 0.65)" />
        <Controls className="!bg-card !border !border-line !rounded-xl !overflow-hidden !shadow-[0_6px_18px_-10px_rgba(58,50,39,0.35)]" />
        <MiniMap
          // home in orange; categories in deep azure; projects light blue, apricot while one of their sessions runs
          nodeColor={(n) =>
            n.type === 'home'
              ? '#e8912d'
              : n.type === 'category'
                ? '#4c89b8'
                : (n.data as { sessions?: Session[] }).sessions?.some((s) => s.status === 'running')
                  ? '#f0b46a'
                  : '#8fbde0'
          }
          nodeStrokeColor="#c9b896"
          nodeStrokeWidth={2}
          nodeBorderRadius={12}
          className="!rounded-2xl"
          maskColor="rgba(232, 220, 196, 0.7)"
        />
      </ReactFlow>

      {/* a plant on the desk, right of the zoom controls (they sit at left 15px, 26px wide) */}
      <div className="absolute left-16 bottom-3 z-10 pointer-events-none">
        <Plant />
      </div>

      <NotesButton drawerOpen={!!selectedNode || isSession} />

      <DetailDrawer
        selectedNode={selectedNode}
        sessionId={isSession ? selectedId : null}
        liveSession={isSession && selectedId ? sessions[selectedId] : undefined}
        logs={isSession && selectedId ? logs[selectedId] ?? [] : []}
        approvals={isSession && selectedId ? approvals.filter((a) => a.session === selectedId) : []}
        actions={actions}
        onOpenSession={setSelectedId}
        onClose={() => setSelectedId(null)}
      />

      {setup && <SetupWizard workspace={setup.workspace} onDone={() => setSetup(null)} />}

      {/* Toasts: newest at the bottom; click an agent's toast to open it */}
      <div className="fixed bottom-4 left-4 z-50 flex flex-col gap-2 w-[300px] pointer-events-none">
        {toasts.map((t) => (
          <button
            key={t.key}
            onClick={() => {
              if (t.sessionId) setSelectedId(t.sessionId);
              setToasts((prev) => prev.filter((x) => x.key !== t.key));
            }}
            className={`animate-pop pointer-events-auto text-left rounded-xl border px-3 py-2 shadow-[0_8px_24px_-12px_rgba(58,50,39,0.5)] ${TOAST_TONE[t.tone]}`}
          >
            <p className="text-xs font-semibold text-ink truncate">{t.title}</p>
            {t.body && <p className="text-[11px] text-muted line-clamp-2 mt-0.5">{t.body}</p>}
          </button>
        ))}
      </div>
    </div>
  );
}

export default function CanvasDashboard() {
  return (
    <ReactFlowProvider>
      <InnerCanvas />
    </ReactFlowProvider>
  );
}
