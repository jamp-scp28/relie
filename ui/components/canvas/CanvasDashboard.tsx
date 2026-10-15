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
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';

import CoreNode from './nodes/CoreNode';
import HubNode from './nodes/HubNode';
import type { ProjectItem } from '../drawer/ProjectTag';
import OfficeNode from './nodes/OfficeNode';
import { type Session } from './nodes/DeskNode';
import PriorityNode from './nodes/PriorityNode';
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

const nodeTypes = { core: CoreNode, hub: HubNode, office: OfficeNode, priorities: PriorityNode };

const CORE = { x: 300, y: 250 };
// Fixed hubs: lists live in the drawer, so the canvas never grows with data.
const HUBS = [
  { id: 'launchpad', label: 'Launchpad', y: 110 },
  { id: 'packs', label: 'Packs', y: 185 },
  { id: 'library', label: 'Library', y: 260 },
  { id: 'links', label: 'Links', y: 335 },
  { id: 'history', label: 'History', y: 410 },
  { id: 'learn', label: 'Learn', y: 485 },
  { id: 'settings', label: 'Settings', y: 560 },
];

// Office grid: desks (a little scene each) are 236x132, laid out 3 per row.
const DESK = { w: 236, h: 132, gap: 18, cols: 3, top: 46 };
const OFFICE_W = DESK.cols * DESK.w + (DESK.cols + 1) * DESK.gap;

// Light blue links to the hubs, apricot to the Office where agents work.
const edgeStyle = { stroke: '#5e9fd0', strokeWidth: 1.5, strokeDasharray: '4 4' };
const officeEdge = { stroke: '#d08a35', strokeWidth: 1.75, strokeDasharray: '4 4' };
const edges: Edge[] = [
  ...HUBS.map((h) => ({ id: `e-${h.id}`, source: 'core-brain', target: h.id, sourceHandle: 'right', targetHandle: 'left', style: edgeStyle })),
  { id: 'e-office', source: 'core-brain', target: 'office', sourceHandle: 'left', targetHandle: 'right', animated: true, style: officeEdge },
  { id: 'e-priorities', source: 'core-brain', target: 'priorities', sourceHandle: 'bottom', targetHandle: 'top', style: officeEdge },
];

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
      fetch('/api/settings').then((r) => r.json()).then((v) => setSetup(v.firstRun ? { workspace: v.workspace } : null)).catch(() => {});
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
        refreshHubs();
      } else if (msg.type === 'tasks') {
        setTasksVersion((v) => v + 1);
      } else if (msg.type === 'log') {
        setLogs((prev) => ({ ...prev, [msg.session]: [...(prev[msg.session] ?? []).slice(-49), msg.text] }));
      }
    };
    return () => es.close();
  }, [refreshHubs, loadSessions, upsert, alertUser]);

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
  const nodes = useMemo<Node[]>(() => {
    const open = Object.values(sessions).sort((a, b) => a.createdAt.localeCompare(b.createdAt));
    const working = open.filter((s) => s.status === 'running').length;

    const all: Node[] = [
      { id: 'core-brain', type: 'core', position: CORE, data: { label: 'Relie Core' } },
      ...HUBS.map((h) => ({ id: h.id, type: 'hub', position: { x: 700, y: h.y }, data: { label: h.label, ...hubData[h.id] } })),
      {
        id: 'office',
        type: 'office',
        position: { x: CORE.x - 80 - OFFICE_W, y: Math.min(CORE.y - 120, 80) },
        style: { width: OFFICE_W },
        selectable: false,
        data: {
          working,
          total: open.length,
          sessions: open,
          projectItems,
          logs,
          selectedId,
          onSelectSession: (id: string) => setSelectedId(id),
          onCloseSession: (id: string) => {
            if (id === selectedId) setSelectedId(null);
            actions.close(id).catch((e) => console.error('close failed', e));
          },
          onNewTask: (project?: string) => {
            if (project) {
              addToOmnibar(`p:${project} `);
            } else {
              focusOmnibar();
            }
          },
        },
      },
      // Always-open board under the core; it links tasks to agents in the Office.
      {
        id: 'priorities',
        type: 'priorities',
        position: { x: CORE.x - 50, y: CORE.y + 170 },
        selectable: false,
        data: { version: tasksVersion, sessions, hire: actions.create, openSession: setSelectedId },
      },
    ];
    return all.map((n) => ({ ...n, draggable: false, selected: n.id === selectedId }));
  }, [sessions, logs, hubData, selectedId, tasksVersion, actions, projectItems]);

  const selectedNode = nodes.find((n) => n.id === selectedId) ?? null;

  // A session opens in the drawer whether it's at a desk or picked from History.
  const isSession = !!selectedId && !selectedNode;

  return (
    <div className="relative w-screen h-screen overflow-hidden bg-paper bg-[radial-gradient(ellipse_80%_70%_at_50%_-10%,#efe4d0,#e8dcc4)] font-sans select-none">
      <div className="absolute top-4 inset-x-0 z-40 px-6 pointer-events-none flex flex-col items-center gap-2.5">
        <div className="pointer-events-auto w-full max-w-xl">
          <Omnibar onRun={actions.create} engine={engine} onEngineChange={setEngine} />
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

      <ReactFlow
        nodes={nodes}
        edges={edges}
        onNodeClick={(_, node) => {
          if (node.type !== 'office' && node.type !== 'priorities') setSelectedId(node.id);
        }}
        onPaneClick={() => setSelectedId(null)}
        nodeTypes={nodeTypes}
        fitView
        fitViewOptions={{ padding: 0.3 }}
        minZoom={0.2}
        maxZoom={1.8}
        proOptions={{ hideAttribution: true }}
        connectionLineType={ConnectionLineType.SmoothStep}
      >
        <Background variant={BackgroundVariant.Dots} gap={24} size={1.8} color="rgba(232, 145, 45, 0.65)" />
        <Controls className="!bg-card !border !border-line !rounded-xl !overflow-hidden !shadow-[0_6px_18px_-10px_rgba(58,50,39,0.35)]" />
        <MiniMap
          nodeColor={(n) => (n.type === 'core' ? '#e8912d' : n.type === 'office' ? '#f6dfb8' : '#5e9fd0')}
          className="!rounded-2xl"
          maskColor="rgba(232, 220, 196, 0.7)"
        />
      </ReactFlow>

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
