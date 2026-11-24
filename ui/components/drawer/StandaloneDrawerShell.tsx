'use client';

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { usePathname, useRouter, useSearchParams } from 'next/navigation';
import DetailDrawer from './DetailDrawer';
import SetupWizard from '../settings/SetupWizard';
import { HUBS } from '../canvas/nodes/CoreNode';
import type { Engine, Session, SessionActions } from '../canvas/CanvasDashboard';
import type { Approval } from './AgentQuestion';
import { reloadModels } from '@/lib/models';
import { oneOf, usePersistedState } from '@/lib/persisted';

const DEFAULT_HUB = 'projects';
const VIEW_MODES = oneOf<'office' | 'cockpit'>('office', 'cockpit');

async function post(url: string, body?: object) {
  const res = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  return res.status === 204 ? null : res.json();
}

/**
 * Standalone shell for DetailDrawer + SetupWizard driven by `?tab=`, `?goal=`, and `?session=`
 * query parameters without mounting the main canvas or radar views.
 */
export default function StandaloneDrawerShell() {
  const searchParams = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();

  const tabParam = searchParams.get('tab')?.trim() || null;
  const sessionParam = searchParams.get('session')?.trim() || null;
  const goalParamRaw = searchParams.get('goal')?.trim() || null;
  const goalParam = goalParamRaw && /^\d+$/.test(goalParamRaw) ? Number(goalParamRaw) : null;

  const [engine, setEngine] = useState<Engine>('claude');
  const [viewMode, setViewMode] = usePersistedState<'office' | 'cockpit'>('relie_view_mode', 'cockpit', VIEW_MODES);
  const [sessions, setSessions] = useState<Record<string, Session>>({});
  const [logs, setLogs] = useState<Record<string, string[]>>({});
  const [approvals, setApprovals] = useState<Approval[]>([]);
  const [hubData, setHubData] = useState<Record<string, { count?: number; rev?: number }>>({});
  const [goalVersion, setGoalVersion] = useState(0);
  const [goalTitle, setGoalTitle] = useState<string | null>(null);
  const [workspace, setWorkspace] = useState('');
  const [setup, setSetup] = useState<{ workspace: string } | null>(null);

  const returnTargetRef = useRef<{ tab?: string; goal?: number } | null>(null);

  const switchViewMode = useCallback(
    (nextMode: 'office' | 'cockpit') => {
      setViewMode(nextMode);
    },
    [setViewMode]
  );

  const navigateParams = useCallback(
    (next: { tab?: string | null; session?: string | null; goal?: number | null }) => {
      const params = new URLSearchParams();
      if (next.session) params.set('session', next.session);
      else if (next.goal != null) params.set('goal', String(next.goal));
      else if (next.tab) params.set('tab', next.tab);
      const qs = params.toString();
      router.replace(qs ? `${pathname}?${qs}` : pathname, { scroll: false });
    },
    [pathname, router]
  );

  const refreshHubs = useCallback(async () => {
    try {
      const [plugins, mcps, stats, links, shortcuts, learn, routines, memories, projects] = await Promise.all([
        fetch('/api/plugins').then((r) => r.json()).catch(() => ({ plugins: [] })),
        fetch('/api/mcps').then((r) => r.json()).catch(() => ({ servers: [] })),
        fetch('/api/stats').then((r) => r.json()).catch(() => ({})),
        fetch('/api/links').then((r) => r.json()).catch(() => ({ links: [] })),
        fetch('/api/shortcuts').then((r) => r.json()).catch(() => ({ shortcuts: [] })),
        fetch('/api/learn').then((r) => r.json()).catch(() => ({ subjects: [] })),
        fetch('/api/routines').then((r) => r.json()).catch(() => ({ routines: [] })),
        fetch('/api/memories').then((r) => r.json()).catch(() => ({ memories: [] })),
        fetch('/api/projects').then((r) => r.json()).catch(() => ({ projects: [] })),
      ]);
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
        routines: { count: routines.routines?.length ?? 0, rev },
        memories: { count: Array.isArray(memories) ? memories.length : memories.memories?.length ?? 0, rev },
        settings: { rev },
      });
    } catch {
      // ignore when server is temporarily unreachable
    }
  }, []);

  const loadSettings = useCallback(async () => {
    try {
      const v = await fetch('/api/settings').then((r) => r.json());
      if (typeof v.workspace === 'string') setWorkspace(v.workspace);
      setSetup(v.firstRun ? { workspace: v.workspace ?? '' } : null);
      if (v.settings?.engine === 'claude' || v.settings?.engine === 'agy') {
        setEngine(v.settings.engine);
      }
    } catch {
      // ignore
    }
  }, []);

  const loadSessions = useCallback(async () => {
    try {
      const { sessions: list = [] } = await fetch('/api/sessions').then((r) => r.json());
      setSessions(Object.fromEntries((list as Session[]).map((s) => [s.id, s])));
    } catch {
      // ignore
    }
  }, []);

  const upsertSession = useCallback((s: Session) => {
    setSessions((prev) => {
      const next = { ...prev };
      if (s.status === 'closed') delete next[s.id];
      else next[s.id] = s;
      return next;
    });
  }, []);

  useEffect(() => {
    const es = new EventSource('/api/events');
    es.onopen = () => {
      void refreshHubs();
      void loadSessions();
      void loadSettings();
      fetch('/api/approvals').then((r) => r.json()).then(setApprovals).catch(() => {});
    };
    es.onmessage = (e) => {
      try {
        const msg = JSON.parse(e.data);
        if (msg.type === 'session') {
          upsertSession(msg.session as Session);
          setGoalVersion((v) => v + 1);
          void refreshHubs();
        } else if (msg.type === 'sessions') {
          void loadSessions();
          setGoalVersion((v) => v + 1);
        } else if (msg.type === 'approvals') {
          setApprovals(msg.approvals as Approval[]);
          setGoalVersion((v) => v + 1);
        } else if (
          msg.type === 'goals' ||
          msg.type === 'proposals' ||
          msg.type === 'batches' ||
          msg.type === 'tasks'
        ) {
          setGoalVersion((v) => v + 1);
        } else if (msg.type === 'log') {
          setLogs((prev) => ({
            ...prev,
            [msg.session]: [...(prev[msg.session] ?? []).slice(-49), msg.text],
          }));
        } else if (
          msg.type === 'library' ||
          msg.type === 'links' ||
          msg.type === 'shortcuts' ||
          msg.type === 'settings' ||
          msg.type === 'models' ||
          msg.type === 'plugins' ||
          msg.type === 'mcps' ||
          msg.type === 'projects' ||
          msg.type === 'memories_changed'
        ) {
          if (msg.type === 'settings') void loadSettings();
          if (msg.type === 'models') reloadModels();
          void refreshHubs();
        }
      } catch {
        // ignore malformed SSE payloads
      }
    };
    return () => es.close();
  }, [refreshHubs, loadSessions, loadSettings, upsertSession]);

  const openSessionById = useCallback(
    (id: string) => {
      if (!sessionParam) {
        if (goalParam != null) {
          returnTargetRef.current = { goal: goalParam };
        } else {
          returnTargetRef.current = { tab: tabParam && tabParam !== 'setup' ? tabParam : DEFAULT_HUB };
        }
      }
      navigateParams({ session: id });
    },
    [goalParam, navigateParams, sessionParam, tabParam]
  );

  const selectHub = useCallback(
    (id: string) => {
      returnTargetRef.current = null;
      setGoalTitle(null);
      navigateParams({ tab: id });
    },
    [navigateParams]
  );

  const selectGoal = useCallback(
    (id: number) => {
      returnTargetRef.current = null;
      navigateParams({ goal: id });
    },
    [navigateParams]
  );

  const backToGoalDetails = useCallback(
    (_sid: string, gid?: number | null) => {
      if (gid != null) {
        returnTargetRef.current = null;
        navigateParams({ goal: gid });
      }
    },
    [navigateParams]
  );

  const handleClose = useCallback(() => {
    if (sessionParam && returnTargetRef.current) {
      const prev = returnTargetRef.current;
      returnTargetRef.current = null;
      if (prev.goal != null) {
        navigateParams({ goal: prev.goal });
      } else if (prev.tab) {
        navigateParams({ tab: prev.tab });
      }
      return;
    }
    document.title = 'Relie Drawer|close';
    window.setTimeout(() => {
      if (document.title === 'Relie Drawer|close') {
        document.title = 'Relie Drawer';
      }
    }, 100);
    try {
      window.close();
    } catch {
      // ignore
    }
  }, [navigateParams, sessionParam]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (document.querySelectorAll('[role="dialog"]').length > 1) return;
      handleClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [handleClose]);

  const actions = useMemo<SessionActions>(
    () => ({
      create: async (prompt) => {
        const { session } = await post('/api/sessions', { prompt, engine });
        if (session) {
          upsertSession(session as Session);
          openSessionById(session.id);
        }
        return session.id;
      },
      send: (id, prompt, options) =>
        post(`/api/sessions/${id}/messages`, {
          prompt,
          redirect: options?.redirect,
          queue: options?.queue,
        }).then((res) => {
          if (res?.session) upsertSession(res.session as Session);
        }),
      stop: (id) => post(`/api/sessions/${id}/stop`),
      close: async (id) => {
        await post(`/api/sessions/${id}/close`);
        setSessions((prev) => {
          const next = { ...prev };
          delete next[id];
          return next;
        });
        void refreshHubs();
      },
    }),
    [engine, openSessionById, refreshHubs, upsertSession]
  );

  const isSetupTab = tabParam === 'setup';
  const activeHubId = isSetupTab ? 'settings' : tabParam || DEFAULT_HUB;
  const hubEntry = HUBS.find((h) => h.id === activeHubId);
  const selectedNode =
    sessionParam || goalParam != null
      ? null
      : {
          id: activeHubId,
          data: {
            label: hubEntry?.label ?? 'Relie Core',
            ...(hubData[activeHubId] ?? {}),
          },
        };

  const activeSetup = setup ?? (isSetupTab ? { workspace } : null);

  return (
    <>
      <DetailDrawer
        selectedNode={selectedNode}
        sessionId={sessionParam}
        goalId={sessionParam ? null : goalParam}
        goalTitle={goalTitle}
        liveSession={sessionParam ? sessions[sessionParam] : undefined}
        sessions={sessions}
        allApprovals={approvals}
        engine={engine}
        goalVersion={goalVersion}
        logs={sessionParam ? logs[sessionParam] ?? [] : []}
        approvals={sessionParam ? approvals.filter((a) => a.session === sessionParam) : []}
        actions={actions}
        counts={hubData}
        viewMode={viewMode}
        onChangeViewMode={switchViewMode}
        onOpenSession={openSessionById}
        onSelectHub={selectHub}
        onSelectGoal={selectGoal}
        onGoalTitleChange={setGoalTitle}
        onBackToDetails={backToGoalDetails}
        onClose={handleClose}
        standalone
      />

      {activeSetup && (
        <SetupWizard
          workspace={activeSetup.workspace}
          onDone={() => {
            setSetup(null);
            if (isSetupTab) navigateParams({ tab: 'settings' });
          }}
        />
      )}
    </>
  );
}
