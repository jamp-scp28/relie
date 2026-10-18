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
  useReactFlow,
  type FitViewOptions,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';

import CoreMenu, { HUBS } from './nodes/CoreNode';
import type { ProjectItem } from '../drawer/ProjectTag';
import HomeNode from './nodes/HomeNode';
import ProjectNode from './nodes/ProjectNode';
import { type Session } from './nodes/DeskNode';
import PriorityNode from './nodes/PriorityNode';
import Plant from './Plant';
import DetailDrawer from '../drawer/DetailDrawer';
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

const nodeTypes = { home: HomeNode, project: ProjectNode };

const GENERAL = 'General';
// Fit below the task bar and clock, and not up close: a few nodes would otherwise fill the screen.
const FIT: FitViewOptions = { padding: { top: '190px', bottom: '60px', left: '80px', right: '80px' }, maxZoom: 1 };
// Home sits at the origin; projects go around it on a ring that grows with their number.
const HOME = { w: 250, h: 132 };
const PROJECT = { w: 210, h: 148 };
function ring(i: number, n: number) {
  const r = Math.max(340, n * 70);
  const a = (i / n) * 2 * Math.PI - Math.PI / 2;
  const x = Math.cos(a) * r;
  const y = Math.sin(a) * r * 0.75;
  // the edge leaves Home on the side facing the project and enters the project on the opposite side
  const side = Math.abs(x) > Math.abs(y) * 1.4 ? (x > 0 ? ['right', 'left'] : ['left', 'right']) : y > 0 ? ['bottom', 'top'] : ['top', 'bottom'];
  return { position: { x: HOME.w / 2 + x - PROJECT.w / 2, y: HOME.h / 2 + y - PROJECT.h / 2 }, side };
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
  const [hubData, setHubData] = useState<Record<string, object>>({});
  // Links and library items filed under projects; each shows in its project's cubicle.
  const [projectItems, setProjectItems] = useState<ProjectItem[]>([]);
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
        fetch('/api/projects').then((r) => r.json()).catch(() => ({ items: [] })),
      ]);
      setProjectItems(projects.items ?? []);
      // rev changes on every refresh so open drawer panels refetch (renames don't change counts).
      const rev = Date.now();
      setHubData({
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

  // Everything on the canvas is derived from data; nothing is dragged around.
  const { nodes, edges } = useMemo(() => {
    const open = Object.values(sessions);
    const byProject: Record<string, Session[]> = {};
    for (const s of open) {
      const p = s.project?.trim();
      (byProject[!p || p.toLowerCase() === 'general' ? GENERAL : p] ??= []).push(s);
    }
    // a project with filed links/files but no agents still gets its node
    for (const i of projectItems) byProject[i.project] ??= [];
    const names = Object.keys(byProject).sort((a, b) => (a === GENERAL ? -1 : b === GENERAL ? 1 : a.localeCompare(b)));

    const nodes: Node[] = [
      {
        id: 'home',
        type: 'home',
        position: { x: 0, y: 0 },
        // the MiniMap only draws nodes with a size on the node itself (measured sizes stay internal here)
        initialWidth: HOME.w,
        initialHeight: HOME.h,
        data: {
          projects: names.filter((n) => n !== GENERAL).length,
          sessions: open.length,
          working: open.filter((s) => s.status === 'running').length,
          onNewProject: (name: string) => addToOmnibar(`p:${name} `),
        },
      },
    ];
    const edges: Edge[] = [];
    names.forEach((name, i) => {
      const { position, side } = ring(i, names.length);
      const list = byProject[name].sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
      const busy = list.some((s) => s.status === 'running');
      nodes.push({
        id: `project:${name}`,
        type: 'project',
        position,
        initialWidth: PROJECT.w,
        initialHeight: PROJECT.h,
        data: {
          name,
          sessions: list,
          items: projectItems.filter((it) => it.project === name),
          logs,
          selectedId,
          onSelect: setSelectedId,
          onClose: (id: string) => {
            if (id === selectedId) setSelectedId(null);
            actions.close(id).catch((e) => console.error('close failed', e));
          },
          onNewTask: () => (name === GENERAL ? focusOmnibar() : addToOmnibar(`p:${name} `)),
        },
      });
      edges.push({
        id: `e-${name}`,
        source: 'home',
        target: `project:${name}`,
        sourceHandle: side[0],
        targetHandle: side[1],
        animated: busy,
        style: { stroke: busy ? '#d08a35' : '#5e9fd0', strokeWidth: 1.6, strokeDasharray: '4 4' },
      });
    });
    return { nodes: nodes.map((n) => ({ ...n, draggable: false, selectable: false })), edges };
  }, [sessions, logs, selectedId, actions, projectItems]);

  // Refit when a project appears or goes, so the ring stays in view.
  const { fitView } = useReactFlow();
  const projectCount = nodes.length;
  useEffect(() => {
    const t = setTimeout(() => fitView({ ...FIT, duration: 400 }), 50);
    return () => clearTimeout(t);
  }, [projectCount, fitView]);

  // The drawer shows a hub (or the Core's About), else a session, at a desk or picked from History.
  const hub = selectedId === 'core-brain' ? { id: 'core-brain', label: 'Relie Core' } : HUBS.find((h) => h.id === selectedId);
  const selectedNode = hub ? { id: hub.id, data: { label: hub.label, ...hubData[hub.id] } } : null;
  const isSession = !!selectedId && !selectedNode;

  return (
    <div className="relative w-screen h-screen overflow-hidden bg-paper bg-[radial-gradient(ellipse_80%_70%_at_50%_-10%,#efe4d0,#e8dcc4)] font-sans select-none">
      <div className="absolute top-8 inset-x-0 z-40 px-6 pointer-events-none flex flex-col items-center gap-2.5">
        <div className="pointer-events-auto w-full max-w-2xl">
          <Omnibar
            onRun={actions.create}
            engine={engine}
            onEngineChange={changeEngine}
            model={engine === 'claude' ? claudeModel : agyModel}
            onModelChange={changeModel}
            menu={<CoreMenu counts={hubData} selectedId={selectedId} onOpen={setSelectedId} />}
          />
        </div>
        <div className="pointer-events-auto">
          <ClockBar clock={clock} />
        </div>
        {study && (
          <div className="pointer-events-auto">
            <StudyCard study={study} onClose={() => setStudy(null)} />
          </div>
        )}
      </div>

      {/* Priorities float top-right like the task bar: the top one shows, hover for the rest */}
      <div className="absolute top-4 right-4 z-40">
        <PriorityNode data={{ version: tasksVersion, sessions, hire: actions.create, openSession: setSelectedId }} />
      </div>

      <ReactFlow
        nodes={nodes}
        edges={edges}
        onPaneClick={() => setSelectedId(null)}
        nodeTypes={nodeTypes}
        fitView
        fitViewOptions={FIT}
        minZoom={0.2}
        maxZoom={1.8}
        proOptions={{ hideAttribution: true }}
        connectionLineType={ConnectionLineType.SmoothStep}
      >
        <Background variant={BackgroundVariant.Dots} gap={24} size={1.8} color="rgba(232, 145, 45, 0.65)" />
        <Controls className="!bg-card !border !border-line !rounded-xl !overflow-hidden !shadow-[0_6px_18px_-10px_rgba(58,50,39,0.35)]" />
        <MiniMap
          // home in orange; projects light blue, apricot while one of their sessions runs
          nodeColor={(n) =>
            n.type === 'home' ? '#e8912d' : (n.data as { sessions?: Session[] }).sessions?.some((s) => s.status === 'running') ? '#f0b46a' : '#8fbde0'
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

      <DetailDrawer
        selectedNode={selectedNode}
        sessionId={isSession ? selectedId : null}
        liveSession={isSession && selectedId ? sessions[selectedId] : undefined}
        logs={isSession && selectedId ? logs[selectedId] ?? [] : []}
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
