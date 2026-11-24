'use client';

import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
  Loader2,
  Square,
  Archive,
  CornerDownLeft,
  Bot,
  Shield,
  Folder,
  Plug,
  X,
  Plus,
  AlertTriangle,
  Check,
  Zap,
  Maximize2,
  Minimize2,
  ListOrdered,
  Mic,
  AtSign,
  FileText,
  Slash,
  Target,
} from 'lucide-react';
import { renderMarkdown, localFile } from '@/lib/markdown';
import FileViewer, { canView } from '../../viewer/FileViewer';
import { suggest, applySuggestion, skillSuggestions, type Sources } from '@/lib/suggest';
import type { Session, SessionActions } from '../../canvas/CanvasDashboard';
import GoalDialog, { type GoalDialogState, type GoalDialogResult, type GoalOption } from '../../canvas/GoalDialog';
import { useApi, pasteImages, withPiece } from '../shared';
import { chatEnter } from '@/lib/chatKeys';
import { useDictation } from '@/lib/useDictation';
import { replyNeedsInput } from '@/lib/goalReply';
import AgentQuestion, { type Approval } from '../AgentQuestion';
import A2UISurface from '@/components/a2ui/A2UISurface';
import {
  EMPTY_SURFACES,
  extractSurfaceMessage,
  isRenderable,
  reduceSurfaces,
  writeBinding,
  type ActionMessage,
  type JsonValue,
  type SurfacesState,
} from '@/lib/a2ui';

// Agent replies were re-parsed from Markdown on every render of this panel (each streamed log line, each
// scroll-state flip, each keystroke in the composer), for every turn in the chat. A reply's text never changes
// once it's in the transcript, so its HTML is cached by text. Bounded so a long-lived app doesn't grow forever.
const mdCache = new Map<string, string>();
const MD_CACHE_MAX = 400;
function markdownHtml(text: string): string {
  let html = mdCache.get(text);
  if (html === undefined) {
    html = renderMarkdown(text);
    if (mdCache.size >= MD_CACHE_MAX) mdCache.delete(mdCache.keys().next().value as string);
    mdCache.set(text, html);
  }
  return html;
}

type Turn = { id: number; role: 'user' | 'agent' | 'error'; text: string; createdAt: string };

type Mode = 'acceptEdits' | 'auto' | 'bypassPermissions';
type PermissionsData = {
  sessionId: string;
  engine: string;
  dirs: string[];
  mcp: string[];
  permissionMode: Mode | null;
  defaultPermissionMode: Mode;
  availableLinks: { name: string; path: string }[];
  availableServices: { server: string; alias: string }[];
};

// One agent's conversation: its turns, live progress while working, permissions manager, and a box for more orders.
export default function SessionPanel({
  id,
  live,
  logs,
  approvals,
  actions,
  toolbarExtra,
  onGoalChanged,
  onBackToDetails,
  showInlineBack = false,
}: {
  id: string;
  live?: Session;
  logs: string[];
  approvals: Approval[];
  actions: SessionActions;
  toolbarExtra?: React.ReactNode; // e.g. the project desk's "New task" button, shown beside Permissions
  onGoalChanged?: (goalId: number) => void;
  onBackToDetails?: (sessionId: string, goalId?: number | null) => void;
  showInlineBack?: boolean;
}) {
  // Refetch whenever the live session changes (new turn / status); History items load once.
  const { session, turns } = useApi<{ session?: Session; turns: Turn[] }>(`/api/sessions/${id}`, live?.updatedAt, { turns: [] });
  const s = live ?? session;
  const running = s?.status === 'running';
  const [order, setOrder] = useState('');
  const [expandedOrder, setExpandedOrder] = useState(false);
  const [collapsedOrder, setCollapsedOrder] = useState(false);
  const [queue, setQueue] = useState<string[]>([]);
  const [surfaces, setSurfaces] = useState<SurfacesState>(EMPTY_SURFACES);
  const [isRedirecting, setIsRedirecting] = useState(false);
  // The order just sent, shown right away until the server records it as a turn (that can take a few seconds).
  // `after`: how many turns existed when it was sent; a new user turn past that replaces it.
  const [pending, setPending] = useState<{ text: string; after: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [expandedTurns, setExpandedTurns] = useState<Record<number, boolean>>({});
  const [showJumpToBottom, setShowJumpToBottom] = useState(false);
  const scrollContainerRef = useRef<HTMLDivElement>(null);
  const logsBoxRef = useRef<HTMLDivElement>(null);
  const stickToBottomRef = useRef(true);
  const orderRef = useRef<HTMLTextAreaElement>(null);

  const loadQueue = useCallback(async () => {
    try {
      const res = await fetch(`/api/sessions/${id}/queue`);
      if (res.ok) {
        const data = await res.json();
        if (Array.isArray(data.queue)) {
          setQueue(data.queue);
        }
      }
    } catch {}
  }, [id]);

  useEffect(() => {
    loadQueue();
  }, [loadQueue]);

  useEffect(() => {
    const es = new EventSource('/api/events');
    es.onmessage = (e) => {
      try {
        const msg = JSON.parse(e.data);
        if (msg.type === 'queue' && msg.session === id) {
          setQueue(msg.queue ?? []);
        }
        const surfaceMsg = extractSurfaceMessage(msg, id);
        if (surfaceMsg) {
          setSurfaces((prev) => reduceSurfaces(prev, surfaceMsg));
        }
      } catch {}
    };
    return () => es.close();
  }, [id]);

  useEffect(() => {
    if (!running) {
      setIsRedirecting(false);
    }
  }, [running]);

  const removeQueueItem = async (index: number) => {
    try {
      const res = await fetch(`/api/sessions/${id}/queue/${index}`, { method: 'DELETE' });
      if (res.ok) {
        const data = await res.json();
        if (Array.isArray(data.queue)) {
          setQueue(data.queue);
        }
      }
    } catch {}
  };

  const handleSend = (text: string, options?: { redirect?: boolean; queue?: boolean }) => {
    if (!text.trim()) return;
    setOrder('');
    setExpandedOrder(false);
    setCollapsedOrder(false);
    scrollToBottom(true);
    if (running && options?.redirect) {
      setIsRedirecting(true);
    }
    // Queued orders show in the queue list instead.
    if (!options?.queue) {
      setPending({ text, after: turns.length });
      requestAnimationFrame(() => scrollToBottom(true)); // once the bubble is on screen
    }
    act(() => actions.send(id, text, options)).then((ok) => {
      if (!ok) {
        // Not sent: take the bubble back and give the text back, so nothing is lost.
        setPending(null);
        setOrder((cur) => cur || text);
      }
    });
  };

  // The recorded turn arrived: drop the placeholder.
  if (pending && turns.slice(pending.after).some((t) => t.role === 'user')) setPending(null);

  // Mentions (@ / p: / /) autocomplete
  const [sources, setSources] = useState<Omit<Sources, 'projects'>>({
    links: [],
    services: [],
    files: [],
    linkFiles: {},
    commands: [{ label: '/compact', hint: 'compact conversation', insert: '/compact' }],
  });
  const [projects, setProjects] = useState<string[]>([]);
  const [pick, setPick] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);

  const loadSources = useCallback(() => {
    Promise.all([
      fetch('/api/links').then((r) => r.json()).catch(() => ({})),
      fetch('/api/services').then((r) => r.json()).catch(() => ({})),
      fetch('/api/library').then((r) => r.json()).catch(() => ({})),
      fetch('/api/skills').then((r) => r.json()).catch(() => ({})),
    ]).then(([l, sv, lib, sk]) => {
      setSources((prev) => ({
        ...prev,
        links: (l.links ?? []).map((x: { name: string }) => x.name),
        services: (sv.services ?? []).map((x: { alias: string }) => x.alias),
        files: (lib.documents ?? []).map((d: { path: string }) => d.path),
        skills: skillSuggestions(sk.skills),
      }));
    });
  }, []);

  const loadProjects = useCallback(() => {
    fetch('/api/projects')
      .then((r) => r.json())
      .then((d) => {
        if (Array.isArray(d.projects)) setProjects(d.projects);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    loadSources();
    loadProjects();
  }, [loadSources, loadProjects]);

  const sug = suggest(order, { ...sources, projects });
  const items = dismissed === order ? [] : sug.items;

  useEffect(() => {
    const link = sug.need;
    if (!link) return;
    fetch(`/api/links/${encodeURIComponent(link)}/files`)
      .then((r) => r.json())
      .then((d) => {
        setSources((s) => ({
          ...s,
          linkFiles: { ...s.linkFiles, [link]: (d.files ?? []).map((f: { path: string }) => f.path) },
        }));
      })
      .catch(() => {});
  }, [sug.need]);

  const chooseSuggestion = (i: number) => {
    const it = items[i];
    if (!it) return;
    setOrder(applySuggestion(order, sug.start, it));
    setPick(0);
    orderRef.current?.focus();
  };

  // A file an agent's reply links to, open in Relie's viewer.
  const [viewing, setViewing] = useState<{ url: string; name: string } | null>(null);

  const handleTurnClick = async (e: React.MouseEvent<HTMLDivElement>) => {
    const a = (e.target as HTMLElement).closest('a');
    if (!a) return;
    const href = a.getAttribute('href');
    if (!href) return;

    // Web links (http, https, mailto): let the browser or desktop shell open them natively
    // in the user's default browser (via target="_blank" in browser, or on_new_window in Tauri).
    if (/^(https?:|mailto:)/i.test(href.trim())) {
      return;
    }

    e.preventDefault();
    // Files in the workspace, linked repos, or referenced by agents preview in Relie's viewer.
    const file = localFile(href);
    const name = file?.split(/[\\/]/).pop() ?? '';
    if (file && canView(name)) {
      const url = `/api/file?path=${encodeURIComponent(file)}`;
      const ok = await fetch(url, { method: 'HEAD' }).then((r) => r.ok).catch(() => false);
      if (ok) {
        setViewing({ url, name });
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

  const scrollToBottom = useCallback((force = false) => {
    const el = scrollContainerRef.current;
    if (!el) return;
    if (force) {
      stickToBottomRef.current = true;
      setShowJumpToBottom(false);
    }
    if (stickToBottomRef.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, []);

  const handleChatScroll = useCallback(() => {
    const el = scrollContainerRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const atBottom = distanceFromBottom <= 12;
    stickToBottomRef.current = atBottom;
    setShowJumpToBottom(!atBottom);
  }, []);

  const handleChatWheel = useCallback((e: React.WheelEvent<HTMLDivElement>) => {
    if (e.deltaY < 0) {
      stickToBottomRef.current = false;
      setShowJumpToBottom(true);
    }
  }, []);

  useLayoutEffect(() => {
    const el = orderRef.current;
    if (!el) return;
    if (collapsedOrder) {
      el.style.height = '38px';
      el.style.overflowY = 'auto';
      return;
    }
    if (!order && !expandedOrder) {
      el.style.height = '38px';
      el.style.overflowY = 'hidden';
      return;
    }
    el.style.height = 'auto';
    const minH = expandedOrder ? 120 : 38;
    const maxH = expandedOrder ? 260 : 160;
    const sh = el.scrollHeight;
    const nextH = Math.max(minH, Math.min(sh, maxH));
    el.style.height = `${nextH}px`;
    el.style.overflowY = sh > maxH ? 'auto' : 'hidden';
  }, [order, expandedOrder, collapsedOrder]);

  // Permissions state
  const [showPermissions, setShowPermissions] = useState(false);
  const [permissions, setPermissions] = useState<PermissionsData | null>(null);
  const [loadingPerms, setLoadingPerms] = useState(false);
  const [savingPerms, setSavingPerms] = useState(false);
  const [draftDirs, setDraftDirs] = useState<string[]>([]);
  const [draftMcp, setDraftMcp] = useState<string[]>([]);
  const [draftMode, setDraftMode] = useState<Mode | null>(null);
  const [customPath, setCustomPath] = useState('');
  const [selectedLink, setSelectedLink] = useState('');
  const [selectedService, setSelectedService] = useState('');
  const [permSuccessMsg, setPermSuccessMsg] = useState<string | null>(null);
  const [dismissedStuck, setDismissedStuck] = useState<string | null>(null);

  const dictation = useDictation({
    onResult: (text) => {
      setOrder((cur) => (cur.trimEnd() ? `${cur.trimEnd()} ${text}` : text));
      orderRef.current?.focus();
    },
    onError: (err) => setError(err || null),
  });

  // Close permissions on Escape key
  useEffect(() => {
    if (!showPermissions) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setShowPermissions(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [showPermissions]);

  const loadPermissions = useCallback(async () => {
    setLoadingPerms(true);
    try {
      const res = await fetch(`/api/sessions/${id}/permissions`);
      if (res.ok) {
        const data: PermissionsData = await res.json();
        setPermissions(data);
        setDraftDirs(data.dirs);
        setDraftMcp(data.mcp);
        setDraftMode(data.permissionMode);
      }
    } catch {
      // ignore
    } finally {
      setLoadingPerms(false);
    }
  }, [id]);

  useEffect(() => {
    let ignore = false;
    fetch(`/api/sessions/${id}/permissions`)
      .then((r) => (r.ok ? r.json() : null))
      .then((data: PermissionsData | null) => {
        if (!ignore && data) {
          setPermissions(data);
          setDraftDirs(data.dirs);
          setDraftMcp(data.mcp);
          setDraftMode(data.permissionMode);
        }
      })
      .catch(() => {});
    return () => {
      ignore = true;
    };
  }, [id]);

  const togglePermissions = () => {
    setShowPermissions((prev) => {
      if (!prev) void loadPermissions();
      return !prev;
    });
  };

  const openPermissions = () => {
    setShowPermissions(true);
    void loadPermissions();
  };

  const renderableSurfaces = Object.values(surfaces).filter(isRenderable);

  // Reset stick-to-bottom and surfaces when switching to a different session
  useEffect(() => {
    stickToBottomRef.current = true;
    setShowJumpToBottom(false);
    setSurfaces(EMPTY_SURFACES);
  }, [id]);

  // Only auto-scroll the conversation container if the user hasn't scrolled up to read earlier messages
  useEffect(() => {
    scrollToBottom(false);
  }, [turns.length, approvals.length, renderableSurfaces.length, running, scrollToBottom]);

  // Keep the inner live-progress log box scrolled to its own bottom without moving the outer chat scroll
  useEffect(() => {
    if (logsBoxRef.current) {
      logsBoxRef.current.scrollTop = logsBoxRef.current.scrollHeight;
    }
  }, [logs.length]);

  /** Runs an action; resolves true when it went through, false after showing its error. */
  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
      return true;
    } catch (e: unknown) {
      setError((e as Error).message);
      return false;
    }
  };

  const savePermissions = async (resumePrompt?: string) => {
    setSavingPerms(true);
    setPermSuccessMsg(null);
    setError(null);
    try {
      const res = await fetch(`/api/sessions/${id}/permissions`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          dirs: draftDirs,
          mcp: draftMcp,
          permissionMode: draftMode,
          resumePrompt,
        }),
      });
      if (res.ok) {
        const updated: PermissionsData = await res.json();
        setPermissions(updated);
        setDraftDirs(updated.dirs);
        setDraftMcp(updated.mcp);
        setDraftMode(updated.permissionMode);
        setPermSuccessMsg(resumePrompt ? 'Permissions applied & agent resumed!' : 'Permissions updated.');
        setTimeout(() => setPermSuccessMsg(null), 3500);
        if (resumePrompt) {
          setShowPermissions(false);
        }
      } else {
        const errText = await res.text();
        setError(errText);
      }
    } catch (e: unknown) {
      setError((e as Error).message);
    } finally {
      setSavingPerms(false);
    }
  };

  const addDir = (dirPath: string) => {
    const trimmed = dirPath.trim();
    if (trimmed && !draftDirs.includes(trimmed)) {
      setDraftDirs([...draftDirs, trimmed]);
      setCustomPath('');
      setSelectedLink('');
    }
  };

  const removeDir = (dirPath: string) => {
    setDraftDirs(draftDirs.filter((d) => d !== dirPath));
  };

  const addService = (srv: string) => {
    const trimmed = srv.trim();
    if (trimmed && !draftMcp.includes(trimmed)) {
      setDraftMcp([...draftMcp, trimmed]);
      setSelectedService('');
    }
  };

  const removeService = (srv: string) => {
    setDraftMcp(draftMcp.filter((m) => m !== srv));
  };

  const quickUnblockBypass = async () => {
    await savePermissions(
      'Permissions updated: unrestricted mode enabled (--dangerously-skip-permissions). Please proceed with the previous task.'
    );
  };

  const lastTurn = turns[turns.length - 1];
  const isPermissionStuck =
    s?.status === 'error' ||
    (lastTurn && lastTurn.role === 'error') ||
    (lastTurn &&
      lastTurn.role === 'agent' &&
      /(permission|denied|outside the workspace|not allowed|say @|allowedTools)/i.test(lastTurn.text));

  const stuckKey = `${id}-${lastTurn?.id ?? s?.status ?? 'stuck'}`;
  const isStuckDismissed = dismissedStuck === stuckKey;

  const effectiveMode = draftMode ?? permissions?.defaultPermissionMode ?? 'acceptEdits';
  const isBypass = (permissions?.permissionMode ?? s?.permissionMode) === 'bypassPermissions';
  const totalGrants = (permissions?.dirs.length ?? 0) + (permissions?.mcp.length ?? 0);

  const awaitingReply = s?.status === 'idle' && replyNeedsInput(s.last);
  const [goalDialog, setGoalDialog] = useState<GoalDialogState | null>(null);
  const [goalDialogBusy, setGoalDialogBusy] = useState(false);
  const [goalDialogError, setGoalDialogError] = useState<string | null>(null);
  const [localGoalId, setLocalGoalId] = useState<number | null | undefined>(undefined);
  const [linkedGoalTitle, setLinkedGoalTitle] = useState<string | null>(null);
  const effectiveGoalId = localGoalId !== undefined ? localGoalId : (s?.goalId ?? null);

  useEffect(() => {
    setLocalGoalId(undefined);
    setLinkedGoalTitle(null);
  }, [id, s?.goalId]);

  const openGoalDialog = () => {
    setGoalDialogError(null);
    setGoalDialog({
      mode: 'session',
      sessionId: id,
      title: s?.title ?? '',
      project: s?.project ?? null,
      existingGoals: [],
    });
    fetch('/api/goals')
      .then((res) => (res.ok ? res.json() : null))
      .then((data) => {
        if (!data) return;
        const raw = Array.isArray(data.goals) ? data.goals : [];
        const existingGoals: GoalOption[] = raw
          .filter(
            (g: { kind?: string; status?: string }) =>
              (g.kind ?? 'goal') === 'goal' && g.status !== 'done' && g.status !== 'dropped'
          )
          .map((g: { id: number; title: string; project?: string | null; status: string }) => ({
            id: g.id,
            title: g.title,
            project: g.project ?? null,
            status: g.status,
          }));
        setGoalDialog((cur) =>
          cur && cur.mode === 'session' && cur.sessionId === id ? { ...cur, existingGoals } : cur
        );
      })
      .catch(() => {});
  };

  const submitGoalDialog = async (r: GoalDialogResult) => {
    setGoalDialogBusy(true);
    setGoalDialogError(null);
    try {
      if (r.mode === 'session-create') {
        const res = await fetch('/api/goals', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            title: r.title,
            project: s?.project ?? null,
            doneWhen: r.doneWhen,
            nonGoals: r.nonGoals,
            session: id,
          }),
        });
        if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
        const data = await res.json();
        if (typeof data?.id === 'number') {
          setLocalGoalId(data.id);
          setLinkedGoalTitle(r.title);
          onGoalChanged?.(data.id);
        }
        setGoalDialog(null);
      } else if (r.mode === 'session-link') {
        const res = await fetch(`/api/sessions/${id}/goal`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ goalId: r.goalId }),
        });
        if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
        const matched =
          goalDialog?.mode === 'session'
            ? goalDialog.existingGoals.find((g) => g.id === r.goalId)?.title ?? null
            : null;
        setLocalGoalId(r.goalId);
        setLinkedGoalTitle(matched);
        onGoalChanged?.(r.goalId);
        setGoalDialog(null);
      }
    } catch (e) {
      setGoalDialogError(e instanceof Error ? e.message : String(e));
    } finally {
      setGoalDialogBusy(false);
    }
  };
  const statusColor = running
    ? 'text-apricot'
    : s?.status === 'error'
      ? 'text-red-700'
      : s?.status === 'closed'
        ? 'text-faint'
        : awaitingReply
          ? 'text-amber-600 dark:text-amber-300'
          : 'text-emerald-700';

  return (
    <>
      <div className="px-4 py-1.5 border-b border-line flex items-center gap-2 text-[11px] font-mono text-muted flex-wrap shrink-0">
        <Bot className="w-3.5 h-3.5 text-azure" />
        <span>{s?.engine}</span>
        {s?.project && (
          <span className="text-[10px] px-1.5 py-0.5 rounded font-mono bg-azure-soft text-azure border border-azure-line">
            {s.project}
          </span>
        )}
        <span className={statusColor}>
          {s?.status === 'idle' ? (awaitingReply ? 'waiting for reply' : 'done · waiting for orders') : s?.status}
        </span>

        {/* Permissions manager button */}
        <button
          type="button"
          onClick={togglePermissions}
          className={`flex items-center gap-1 px-2 py-0.5 rounded font-mono text-[10px] border transition cursor-pointer ${
            showPermissions
              ? 'bg-azure text-white border-azure shadow-2xs'
              : isBypass
              ? 'bg-amber-100 dark:bg-amber-950/60 text-amber-900 dark:text-amber-200 border-amber-300 dark:border-amber-800 hover:border-amber-400'
              : 'bg-card hover:bg-paper text-muted border-line hover:text-ink'
          }`}
          title="Inspect and manage permissions (linked folders, MCP services, bypass mode)"
        >
          <Shield className="w-3 h-3" />
          <span>{isBypass ? 'Bypass' : 'Permissions'}</span>
          {totalGrants > 0 && <span className="px-1 rounded bg-black/10 dark:bg-white/10 font-bold">{totalGrants}</span>}
        </button>
        {s && s.status !== 'closed' && effectiveGoalId == null && (
          <button
            type="button"
            onClick={openGoalDialog}
            className="flex items-center gap-1 px-2 py-0.5 rounded font-mono text-[10px] border transition cursor-pointer bg-apricot-soft/70 hover:bg-apricot-soft text-apricot border-apricot-line"
            title="Convert this session into a new goal or link it to an existing goal"
          >
            <Target className="w-3 h-3" />
            <span>Set Goal</span>
          </button>
        )}
        {effectiveGoalId != null && (
          onBackToDetails ? (
            <button
              type="button"
              onClick={() => onBackToDetails(id, effectiveGoalId)}
              className="flex items-center gap-1 px-2 py-0.5 rounded font-mono text-[10px] border bg-azure-soft hover:bg-azure/20 text-azure border-azure-line transition cursor-pointer"
              title={
                linkedGoalTitle
                  ? `Back to Goal #${effectiveGoalId}: ${linkedGoalTitle} (G)`
                  : `Back to Goal #${effectiveGoalId} details (G)`
              }
            >
              <Target className="w-3 h-3" />
              <span>Goal #{effectiveGoalId}</span>
            </button>
          ) : (
            <span
              className="flex items-center gap-1 px-2 py-0.5 rounded font-mono text-[10px] border bg-azure-soft text-azure border-azure-line"
              title={linkedGoalTitle ? `Goal #${effectiveGoalId}: ${linkedGoalTitle}` : `Linked to Goal #${effectiveGoalId}`}
            >
              <Target className="w-3 h-3" />
              <span>Goal #{effectiveGoalId}</span>
            </span>
          )
        )}
        {showInlineBack && onBackToDetails && effectiveGoalId == null && (
          <button
            type="button"
            onClick={() => onBackToDetails(id, null)}
            className="flex items-center gap-1 px-2 py-0.5 rounded font-mono text-[10px] border bg-card hover:bg-paper text-ink border-line transition cursor-pointer"
            title="Back to session details panel (G)"
          >
            <Target className="w-3 h-3 text-azure" />
            <span>Details</span>
            <kbd className="text-[9px] px-1 rounded bg-paper border border-line">G</kbd>
          </button>
        )}
        {toolbarExtra}

        <div className="ml-auto flex gap-1.5">
          {s?.engine === 'claude' && !running && s.status !== 'closed' && turns.length > 0 && (
            <button
              onClick={() => act(() => actions.send(id, '/compact'))}
              title="Summarize this conversation so it uses less context (same as sending /compact)"
              className="flex items-center gap-1 px-2 py-1 rounded-lg border border-line hover:border-azure text-ink"
            >
              <Minimize2 className="w-3 h-3" /> Compact
            </button>
          )}
          {running && (
            <button
              onClick={() => act(() => actions.stop(id))}
              className="flex items-center gap-1 px-2 py-1 rounded-lg border border-line hover:border-apricot text-ink"
            >
              <Square className="w-3 h-3" /> Stop
            </button>
          )}
          {s && s.status !== 'closed' && (
            <button
              onClick={() => act(() => actions.close(id))}
              title="Terminate and move to History"
              className="flex items-center gap-1 px-2 py-1 rounded-lg border border-line hover:border-red-400 text-ink"
            >
              <Archive className="w-3 h-3" /> Close
            </button>
          )}
        </div>
      </div>

      {/* Permissions Stuck / Alert Banner */}
      {isPermissionStuck && !isStuckDismissed && !showPermissions && (
        <div className="mx-4 sm:mx-5 my-2.5 p-3 rounded-2xl border border-amber-200 dark:border-amber-900/60 bg-amber-50/95 dark:bg-amber-950/40 flex items-start gap-3 text-xs text-amber-900 dark:text-amber-200 shadow-sm animate-fadeIn">
          <AlertTriangle className="w-4 h-4 text-amber-600 dark:text-amber-400 shrink-0 mt-0.5" />
          <div className="flex-1 space-y-1.5 min-w-0">
            <div className="flex items-start justify-between gap-2">
              <p className="font-semibold text-[11px] text-amber-950 dark:text-amber-200">
                Agent stuck or permission issue detected
              </p>
              <button
                type="button"
                onClick={() => setDismissedStuck(stuckKey)}
                className="p-1 -mr-1 -mt-1 rounded-lg text-amber-700/70 hover:text-amber-900 dark:text-amber-400 dark:hover:text-amber-200 hover:bg-amber-200/50 dark:hover:bg-amber-900/50 transition cursor-pointer shrink-0"
                title="Dismiss warning"
                aria-label="Dismiss warning"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            </div>
            <p className="text-[10px] text-amber-800 dark:text-amber-300 leading-tight">
              The agent may be blocked by missing folder access, MCP service grants, or tool confirmation prompts.
            </p>
            <div className="pt-0.5 flex items-center gap-2 flex-wrap">
              <button
                type="button"
                onClick={openPermissions}
                className="text-[10px] font-semibold px-2.5 py-1 rounded-lg bg-amber-700 hover:bg-amber-800 dark:bg-amber-600 dark:hover:bg-amber-500 text-white flex items-center gap-1 shadow-2xs transition cursor-pointer"
              >
                <Shield className="w-3 h-3" /> Manage Permissions
              </button>
              {s?.engine === 'claude' && (
                <button
                  type="button"
                  onClick={quickUnblockBypass}
                  disabled={savingPerms || running}
                  className="text-[10px] font-semibold px-2.5 py-1 rounded-lg border border-amber-300 dark:border-amber-800 bg-white/90 dark:bg-amber-900/40 hover:bg-white dark:hover:bg-amber-900/60 text-amber-900 dark:text-amber-200 flex items-center gap-1 shadow-2xs disabled:opacity-40 transition cursor-pointer"
                >
                  <Zap className="w-3 h-3 text-amber-600 dark:text-amber-400" /> Grant Bypass & Resume
                </button>
              )}
              <button
                type="button"
                onClick={() => setDismissedStuck(stuckKey)}
                className="text-[10px] font-medium px-2 py-1 rounded-lg border border-amber-200/80 dark:border-amber-900/80 bg-white/60 dark:bg-amber-950/30 hover:bg-white dark:hover:bg-amber-900/50 text-amber-800 dark:text-amber-300 transition cursor-pointer"
              >
                Dismiss
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Permissions Management Drawer / Card */}
      {showPermissions && (
        <div className="border-b-2 border-azure-line/70 bg-card/95 backdrop-blur-md p-4 space-y-3.5 text-xs select-text max-h-[min(65vh,540px)] overflow-y-auto overscroll-contain pr-3 scrollbar-thin shadow-inner animate-fadeIn">
          {/* Sticky Header */}
          <div className="flex items-center justify-between sticky top-0 -mt-1 pt-1 pb-2.5 bg-card/95 backdrop-blur z-10 border-b border-line/60">
            <div className="flex items-center gap-2 font-semibold text-ink">
              <div className="p-1 rounded-lg bg-azure-soft text-azure border border-azure-line">
                <Shield className="w-4 h-4" />
              </div>
              <div>
                <div className="flex items-center gap-1.5">
                  <span className="font-bold text-ink">Agent Permissions & Access</span>
                  {isBypass ? (
                    <span className="px-1.5 py-0.2 rounded-md bg-amber-100 text-amber-900 dark:bg-amber-950 dark:text-amber-300 border border-amber-300 font-mono text-[9px] font-bold">
                      Bypass Active
                    </span>
                  ) : (
                    <span className="px-1.5 py-0.2 rounded-md bg-azure-soft text-azure border border-azure-line font-mono text-[9px] font-semibold">
                      {effectiveMode}
                    </span>
                  )}
                </div>
                <p className="text-[10px] text-muted font-normal">Folders, MCP services, and execution policy for this agent</p>
              </div>
            </div>
            <button
              type="button"
              onClick={() => setShowPermissions(false)}
              className="p-1.5 rounded-xl hover:bg-paper text-muted hover:text-ink transition cursor-pointer"
              title="Close permissions (Esc)"
            >
              <X className="w-4 h-4" />
            </button>
          </div>

          {loadingPerms && !permissions ? (
            <div className="flex items-center gap-2 py-8 text-muted justify-center text-[11px]">
              <Loader2 className="w-4 h-4 animate-spin text-azure" />
              <span>Loading permissions…</span>
            </div>
          ) : (
            <>
              {/* Linked Folders Card */}
              <div className="rounded-xl border border-line bg-paper/40 p-3 space-y-2.5">
                <div className="flex items-center justify-between flex-wrap gap-1">
                  <span className="font-semibold text-ink text-[11px] flex items-center gap-1.5">
                    <Folder className="w-3.5 h-3.5 text-apricot shrink-0" />
                    <span>Linked Folders ({draftDirs.length})</span>
                  </span>
                  <span className="text-[10px] text-muted">Agent can read & edit files inside granted paths</span>
                </div>

                <div className="flex flex-wrap gap-1.5 min-h-[26px]">
                  {draftDirs.length === 0 ? (
                    <span className="text-[11px] text-faint italic py-0.5">Workspace only (no outside folders granted)</span>
                  ) : (
                    draftDirs.map((dir) => {
                      const linkMatch = permissions?.availableLinks.find((l) => l.path.toLowerCase() === dir.toLowerCase());
                      return (
                        <span
                          key={dir}
                          className="inline-flex items-center gap-1.5 px-2 py-1 rounded-lg border border-line bg-card text-[11px] font-mono text-ink shadow-2xs"
                          title={dir}
                        >
                          <Folder className="w-3 h-3 text-apricot shrink-0" />
                          <span className="truncate max-w-[200px]">{linkMatch ? `@${linkMatch.name}` : dir}</span>
                          <button
                            type="button"
                            onClick={() => removeDir(dir)}
                            className="text-muted hover:text-red-600 p-0.5 rounded cursor-pointer transition"
                            title="Revoke access"
                          >
                            <X className="w-2.5 h-2.5" />
                          </button>
                        </span>
                      );
                    })
                  )}
                </div>

                {/* Add folder controls */}
                <div className="flex items-center gap-1.5 pt-1 flex-wrap">
                  {permissions && permissions.availableLinks.filter((l) => !draftDirs.includes(l.path)).length > 0 && (
                    <div className="flex items-center gap-1 flex-1 min-w-[200px]">
                      <select
                        value={selectedLink}
                        onChange={(e) => setSelectedLink(e.target.value)}
                        className="bg-card border border-line rounded-lg px-2 py-1 text-[11px] text-ink flex-1 truncate"
                      >
                        <option value="">-- Add Registered Link --</option>
                        {permissions.availableLinks
                          .filter((l) => !draftDirs.includes(l.path))
                          .map((l) => (
                            <option key={l.name} value={l.path}>
                              @{l.name} ({l.path})
                            </option>
                          ))}
                      </select>
                      <button
                        type="button"
                        onClick={() => selectedLink && addDir(selectedLink)}
                        disabled={!selectedLink}
                        className="px-2.5 py-1 rounded-lg bg-card border border-line hover:border-azure text-[11px] font-semibold text-ink disabled:opacity-40 transition cursor-pointer shrink-0"
                      >
                        <Plus className="w-3 h-3 inline mr-0.5" /> Add
                      </button>
                    </div>
                  )}

                  <div className="flex items-center gap-1 flex-1 min-w-[220px]">
                    <input
                      value={customPath}
                      onChange={(e) => setCustomPath(e.target.value)}
                      placeholder="Or enter path e.g. C:\repos\my-proj"
                      className="bg-card border border-line rounded-lg px-2.5 py-1 text-[11px] text-ink flex-1 placeholder-faint focus:outline-none focus:border-azure"
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          addDir(customPath);
                        }
                      }}
                    />
                    <button
                      type="button"
                      onClick={() => addDir(customPath)}
                      disabled={!customPath.trim()}
                      className="px-2.5 py-1 rounded-lg bg-card border border-line hover:border-azure text-[11px] font-semibold text-ink disabled:opacity-40 transition cursor-pointer shrink-0"
                    >
                      <Plus className="w-3 h-3 inline mr-0.5" /> Add Path
                    </button>
                  </div>
                </div>
              </div>

              {/* Connected Services & MCP Card */}
              <div className="rounded-xl border border-line bg-paper/40 p-3 space-y-2.5">
                <div className="flex items-center justify-between flex-wrap gap-1">
                  <span className="font-semibold text-ink text-[11px] flex items-center gap-1.5">
                    <Plug className="w-3.5 h-3.5 text-azure shrink-0" />
                    <span>Connected Services & MCP ({draftMcp.length})</span>
                  </span>
                  <span className="text-[10px] text-muted">MCP servers and plugin tool integrations</span>
                </div>

                <div className="flex flex-wrap gap-1.5 min-h-[26px]">
                  {draftMcp.length === 0 ? (
                    <span className="text-[11px] text-faint italic py-0.5">None (basic agent tools only)</span>
                  ) : (
                    draftMcp.map((srv) => (
                      <span
                        key={srv}
                        className="inline-flex items-center gap-1.5 px-2 py-1 rounded-lg border border-line bg-card text-[11px] font-mono text-ink shadow-2xs"
                      >
                        <Plug className="w-3 h-3 text-azure shrink-0" />
                        <span>@{srv}</span>
                        <button
                          type="button"
                          onClick={() => removeService(srv)}
                          className="text-muted hover:text-red-600 p-0.5 rounded cursor-pointer transition"
                          title="Revoke service"
                        >
                          <X className="w-2.5 h-2.5" />
                        </button>
                      </span>
                    ))
                  )}
                </div>

                {permissions && permissions.availableServices.filter((s) => !draftMcp.includes(s.server)).length > 0 && (
                  <div className="flex items-center gap-1.5 pt-1 flex-wrap">
                    <select
                      value={selectedService}
                      onChange={(e) => setSelectedService(e.target.value)}
                      className="bg-card border border-line rounded-lg px-2 py-1 text-[11px] text-ink flex-1 min-w-[200px] truncate"
                    >
                      <option value="">-- Add Service / MCP Server --</option>
                      {permissions.availableServices
                        .filter((s) => !draftMcp.includes(s.server))
                        .map((s) => (
                          <option key={s.server} value={s.server}>
                            @{s.alias} ({s.server})
                          </option>
                        ))}
                    </select>
                    <button
                      type="button"
                      onClick={() => selectedService && addService(selectedService)}
                      disabled={!selectedService}
                      className="px-2.5 py-1 rounded-lg bg-card border border-line hover:border-azure text-[11px] font-semibold text-ink disabled:opacity-40 transition cursor-pointer shrink-0"
                    >
                      <Plus className="w-3 h-3 inline mr-0.5" /> Grant Service
                    </button>
                  </div>
                )}
              </div>

              {/* Execution Permission Mode (Claude) Card */}
              {s?.engine === 'claude' && (
                <div className="rounded-xl border border-line bg-paper/40 p-3 space-y-2.5">
                  <div className="flex items-center justify-between flex-wrap gap-1">
                    <span className="font-semibold text-ink text-[11px] flex items-center gap-1.5">
                      <Shield className="w-3.5 h-3.5 text-azure shrink-0" />
                      <span>Execution Mode (Claude)</span>
                    </span>
                    <span className="text-[10px] text-muted">How Claude handles tool/command permissions</span>
                  </div>

                  <div className="grid grid-cols-1 sm:grid-cols-3 gap-2 text-[11px]">
                    <label
                      className={`flex flex-col gap-1 p-2.5 rounded-xl border cursor-pointer transition ${
                        effectiveMode === 'acceptEdits'
                          ? 'border-azure bg-azure-soft text-azure shadow-2xs font-medium'
                          : 'border-line bg-card text-muted hover:border-azure-line hover:text-ink'
                      }`}
                    >
                      <div className="flex items-center gap-1.5 font-semibold text-ink">
                        <input
                          type="radio"
                          name="permMode"
                          checked={effectiveMode === 'acceptEdits'}
                          onChange={() => setDraftMode('acceptEdits')}
                          className="text-azure cursor-pointer"
                        />
                        <span>Safe</span>
                      </div>
                      <span className="text-[10px] text-muted leading-tight">
                        Allows edits inside workspace & linked dirs; asks before external tools.
                      </span>
                    </label>

                    <label
                      className={`flex flex-col gap-1 p-2.5 rounded-xl border cursor-pointer transition ${
                        effectiveMode === 'auto'
                          ? 'border-azure bg-azure-soft text-azure shadow-2xs font-medium'
                          : 'border-line bg-card text-muted hover:border-azure-line hover:text-ink'
                      }`}
                    >
                      <div className="flex items-center gap-1.5 font-semibold text-ink">
                        <input
                          type="radio"
                          name="permMode"
                          checked={effectiveMode === 'auto'}
                          onChange={() => setDraftMode('auto')}
                          className="text-azure cursor-pointer"
                        />
                        <span>Auto</span>
                      </div>
                      <span className="text-[10px] text-muted leading-tight">
                        Claude classifier auto-approves routine actions; prompts on high risk.
                      </span>
                    </label>

                    <label
                      className={`flex flex-col gap-1 p-2.5 rounded-xl border cursor-pointer transition ${
                        effectiveMode === 'bypassPermissions'
                          ? 'border-amber-400 dark:border-amber-700 bg-amber-50 dark:bg-amber-950/40 text-amber-900 dark:text-amber-200 shadow-2xs font-medium'
                          : 'border-line bg-card text-muted hover:border-amber-300 hover:text-ink'
                      }`}
                    >
                      <div className="flex items-center gap-1.5 font-semibold text-ink">
                        <input
                          type="radio"
                          name="permMode"
                          checked={effectiveMode === 'bypassPermissions'}
                          onChange={() => setDraftMode('bypassPermissions')}
                          className="text-amber-600 cursor-pointer"
                        />
                        <span className="flex items-center gap-1">
                          <Zap className="w-3 h-3 text-amber-600 shrink-0" />
                          <span>Bypass (Unrestricted)</span>
                        </span>
                      </div>
                      <span className="text-[10px] text-muted leading-tight">
                        Skips permission prompts via --dangerously-skip-permissions.
                      </span>
                    </label>
                  </div>
                </div>
              )}

              {/* Actions & Feedback - Sticky bottom toolbar */}
              <div className="pt-2.5 pb-1 flex items-center justify-between flex-wrap gap-2 border-t border-line/70 sticky bottom-0 bg-card/95 backdrop-blur z-10 -mb-1">
                <div className="flex items-center gap-2 flex-wrap">
                  <button
                    type="button"
                    onClick={() => savePermissions()}
                    disabled={savingPerms}
                    className="px-3.5 py-1.5 rounded-xl bg-azure hover:bg-azure/90 text-white font-semibold text-xs shadow-2xs transition cursor-pointer disabled:opacity-40"
                  >
                    {savingPerms ? 'Saving…' : 'Save Grants'}
                  </button>

                  {!running && (
                    <button
                      type="button"
                      onClick={() =>
                        savePermissions(
                          `Permissions updated. Granted access to ${
                            draftDirs.length > 0 ? `${draftDirs.length} folders, ` : ''
                          }${draftMcp.length > 0 ? `${draftMcp.map((m) => `@${m}`).join(', ')}, ` : ''}${
                            draftMode === 'bypassPermissions' ? 'unrestricted bypass mode enabled. ' : ''
                          }Please continue.`
                        )
                      }
                      disabled={savingPerms}
                      className="px-3.5 py-1.5 rounded-xl bg-emerald-600 hover:bg-emerald-700 text-white font-semibold text-xs flex items-center gap-1.5 shadow-sm transition cursor-pointer disabled:opacity-40"
                      title="Save permissions and immediately prompt agent to resume"
                    >
                      <Zap className="w-3.5 h-3.5" /> Save & Resume Agent
                    </button>
                  )}
                </div>

                <button
                  type="button"
                  onClick={() => setShowPermissions(false)}
                  className="px-3 py-1.5 rounded-xl border border-line hover:bg-paper text-xs text-muted hover:text-ink transition cursor-pointer"
                >
                  Close
                </button>
              </div>

              {permSuccessMsg && (
                <div className="p-2.5 rounded-xl bg-emerald-50 dark:bg-emerald-950/40 border border-emerald-200 dark:border-emerald-800 text-emerald-800 dark:text-emerald-300 text-[11px] flex items-center gap-1.5 animate-fadeIn">
                  <Check className="w-3.5 h-3.5 text-emerald-600 dark:text-emerald-400 shrink-0" />
                  <span>{permSuccessMsg}</span>
                </div>
              )}
            </>
          )}
        </div>
      )}

      {/* Turns conversation history */}
      <div
        ref={scrollContainerRef}
        onScroll={handleChatScroll}
        onWheel={handleChatWheel}
        onClick={handleTurnClick}
        className="flex-1 min-h-0 overflow-y-auto p-5 space-y-3 select-text relative"
      >
        {turns.map((t) => {
          const isLongUser = t.role === 'user' && t.text.length > 1400;
          const isExpanded = !!expandedTurns[t.id];
          const displayUserText = isLongUser && !isExpanded ? `${t.text.slice(0, 700)}…` : t.text;
          return (
            <div
              key={t.id}
              className={`p-3 rounded-xl border text-xs ${
                t.role === 'user'
                  ? 'ml-10 bg-azure-soft border-azure-line text-ink whitespace-pre-wrap'
                  : t.role === 'error'
                  ? 'mr-6 bg-red-50 border-red-200 text-red-700 whitespace-pre-wrap'
                  : 'mr-6 bg-card border-line text-ink md'
              }`}
            >
              {t.role === 'user' || t.role === 'error' ? (
                <>
                  <div>{displayUserText}</div>
                  {isLongUser && (
                    <div className="mt-2 pt-1.5 border-t border-azure-line/60 flex items-center justify-between gap-2 text-[10px] font-mono">
                      <span className="text-azure/80">
                        📎 Long pasted context ({t.text.length.toLocaleString()} chars · {t.text.split('\n').length} lines)
                      </span>
                      <button
                        type="button"
                        onClick={() => setExpandedTurns((prev) => ({ ...prev, [t.id]: !prev[t.id] }))}
                        className="px-2 py-0.5 rounded bg-card border border-azure-line text-azure font-semibold hover:bg-white cursor-pointer"
                      >
                        {isExpanded ? 'Show less' : 'Show full text'}
                      </button>
                    </div>
                  )}
                </>
              ) : (
                // agent replies are Markdown; renderMarkdown escapes raw HTML and drops unsafe links
                <div dangerouslySetInnerHTML={{ __html: markdownHtml(t.text) }} />
              )}
            </div>
          );
        })}
        {pending && (
          <div className="ml-10 p-3 rounded-xl border border-dashed border-azure-line bg-azure-soft/60 text-xs text-ink whitespace-pre-wrap opacity-80 animate-pop" aria-live="polite">
            <div>{pending.text.length > 1400 ? `${pending.text.slice(0, 700)}…` : pending.text}</div>
            <div className="mt-1.5 flex items-center justify-end gap-1.5 text-[10px] font-mono text-faint">
              <Loader2 className="w-3 h-3 animate-spin" />
              {pending.text.length > 1400 ? `Sending ${pending.text.length.toLocaleString()} chars…` : 'Sending…'}
            </div>
          </div>
        )}
        {running && !pending && (
          <div
            ref={logsBoxRef}
            className="mr-6 px-3 py-2 rounded-xl border border-line text-[10px] leading-4 font-mono text-faint max-h-32 overflow-y-auto"
          >
            {logs.length ? (
              logs.map((l, i) => (
                <div key={i} className="truncate" title={l}>
                  {l}
                </div>
              ))
            ) : (
              <div>Thinking…</div>
            )}
            <Loader2 className="w-3 h-3 mt-1 animate-spin text-apricot" />
          </div>
        )}
        {approvals.map((a) => (
          <AgentQuestion key={a.id} a={a} />
        ))}
        {renderableSurfaces.map((surface) => (
          <div key={surface.surfaceId} className="mr-6">
            <A2UISurface
              surface={surface}
              onDataChange={(surfaceId: string, path: string, value: JsonValue) => {
                setSurfaces((prev) => writeBinding(prev, surfaceId, path, value));
              }}
              onAction={async (actionMsg: ActionMessage) => {
                await act(() => actions.send(id, JSON.stringify(actionMsg)));
              }}
            />
          </div>
        ))}

        {showJumpToBottom && (
          <div className="sticky bottom-1 flex justify-center pointer-events-none pt-1">
            <button
              type="button"
              onClick={() => scrollToBottom(true)}
              className="pointer-events-auto px-3 py-1 rounded-full bg-ink/90 hover:bg-ink text-card text-[11px] font-mono shadow-md border border-line transition cursor-pointer"
            >
              ↓ Jump to latest{running ? ' (agent working…)' : ''}
            </button>
          </div>
        )}
      </div>

      {viewing && <FileViewer url={viewing.url} name={viewing.name} onClose={() => setViewing(null)} />}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!order.trim()) return;
          const text = order.trim();
          if (running) {
            handleSend(text, { redirect: true });
          } else {
            handleSend(text);
          }
        }}
        className="shrink-0 p-3.5 border-t border-line bg-card/40 space-y-2"
      >
        {isRedirecting && (
          <div className="flex items-center gap-2 px-3 py-1.5 rounded-xl bg-amber-500/10 border border-amber-500/30 text-amber-900 text-xs animate-pulse">
            <Loader2 className="w-3.5 h-3.5 animate-spin text-amber-600 shrink-0" />
            <span>Redirecting agent midway — interrupting current task and resuming with your redirection…</span>
          </div>
        )}

        {queue.length > 0 && (
          <div className="p-2.5 rounded-xl bg-card border border-line space-y-1.5 shadow-xs">
            <div className="flex items-center justify-between text-[11px] font-semibold text-ink px-1">
              <span className="flex items-center gap-1.5">
                <ListOrdered className="w-3.5 h-3.5 text-azure" />
                Queued follow-ups ({queue.length})
              </span>
              <span className="text-[10px] font-mono text-faint">Runs automatically in order</span>
            </div>
            <div className="space-y-1 max-h-24 overflow-y-auto pr-1">
              {queue.map((item, idx) => (
                <div key={idx} className="flex items-center justify-between gap-2 px-2.5 py-1 rounded-lg bg-paper/70 border border-line/60 text-xs text-ink">
                  <span className="truncate flex-1 font-mono text-[11px] text-muted">
                    <span className="font-semibold text-azure mr-1.5">#{idx + 1}</span>
                    {item}
                  </span>
                  <button
                    type="button"
                    onClick={() => removeQueueItem(idx)}
                    title="Cancel queued order"
                    className="w-4 h-4 rounded text-muted hover:text-rose-600 hover:bg-rose-50 flex items-center justify-center shrink-0 transition cursor-pointer"
                  >
                    <X className="w-3 h-3" />
                  </button>
                </div>
              ))}
            </div>
          </div>
        )}

        {/* Completions for the word being typed: @mention / file, p:Project, /command. Tab or Enter picks. */}
        {items.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 px-3 py-1.5 bg-card/95 border border-line rounded-xl shadow-lg backdrop-blur-md animate-fadeIn text-xs max-h-36 overflow-y-auto">
            {items.map((it, i) => {
              const Icon = it.hint === 'project' ? Folder : it.label.startsWith('/') ? Slash : it.label.startsWith('@') ? AtSign : FileText;
              return (
                <button
                  key={it.label + it.hint}
                  type="button"
                  onMouseDown={(e) => e.preventDefault()} // keep the input focused
                  onClick={() => chooseSuggestion(i)}
                  title={it.insert}
                  className={`flex items-center gap-1 text-[11px] font-mono px-2 py-0.5 rounded-md border transition max-w-[22rem] cursor-pointer ${
                    i === pick ? 'border-azure bg-azure-soft text-azure' : 'bg-paper border-line hover:border-azure hover:text-azure'
                  }`}
                >
                  <Icon className="w-2.5 h-2.5 text-azure shrink-0" />
                  <span className="truncate">{it.label}</span>
                  <span className="text-[9px] text-faint shrink-0">{it.hint}</span>
                </button>
              );
            })}
          </div>
        )}

        <div className="flex items-end gap-2">
          <div className="relative flex-1 min-w-0 flex items-end bg-card border border-line rounded-xl focus-within:border-azure transition-colors">
            <textarea
              ref={orderRef}
              rows={1}
              value={order}
              onPaste={(e) => pasteImages(e, (ref) => setOrder((cur) => withPiece(cur, ref)), setError)}
              onChange={(e) => {
                const v = e.target.value;
                setOrder(v);
                if (!v.trim()) {
                  setExpandedOrder(false);
                  setCollapsedOrder(false);
                } else if (collapsedOrder && v.length > order.length) {
                  setCollapsedOrder(false);
                }
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing) return;
                if (dictation.hotkeyDown(e)) return;
                if (e.key === 'Escape' && dictation.voice === 'recording') {
                  e.preventDefault();
                  void dictation.stop(true);
                  return;
                }
                if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
                  chatEnter(e); // Ctrl+Enter: new line
                  return;
                }
                if (items.length > 0) {
                  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                    e.preventDefault();
                    setPick((p) => (p + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length);
                    return;
                  }
                  if (e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey)) {
                    e.preventDefault();
                    chooseSuggestion(pick);
                    return;
                  }
                  if (e.key === 'Escape') {
                    e.preventDefault();
                    setDismissed(order);
                    return;
                  }
                }
                if (e.key === 'Enter' && !e.shiftKey) {
                  chatEnter(e);
                  if (!order.trim()) return;
                  const text = order.trim();
                  if (running) {
                    handleSend(text, { redirect: true });
                  } else {
                    handleSend(text);
                  }
                } else if (e.key === 'Escape' && expandedOrder && !order.trim()) {
                  setExpandedOrder(false);
                }
              }}
              placeholder={
                running
                  ? 'Redirect agent midway… (Enter) or click Queue'
                  : s?.status === 'closed'
                  ? 'Reopen with a new order… (Ctrl+Enter for new line)'
                  : 'Give more orders… (Ctrl+Enter for new line)'
              }
              className="flex-1 min-w-0 bg-transparent px-3 py-2 text-xs text-ink placeholder-faint leading-5 resize-none focus:outline-none"
            />
            <button
              type="button"
              onClick={dictation.toggle}
              disabled={dictation.voice === 'transcribing'}
              title="Dictate into reply (Ctrl+D)"
              aria-pressed={dictation.voice === 'recording'}
              className={`m-1.5 mr-0 w-6 h-6 rounded-lg transition flex items-center justify-center shrink-0 cursor-pointer disabled:opacity-50 ${
                dictation.voice === 'recording'
                  ? 'bg-red-600 text-white animate-pulse'
                  : 'text-muted hover:text-ink hover:bg-paper'
              }`}
            >
              {dictation.voice === 'transcribing' ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <Mic className="w-3.5 h-3.5" />
              )}
            </button>
            <button
              type="button"
              onClick={() => {
                const isTall = expandedOrder || (!collapsedOrder && (order.includes('\n') || order.length > 80));
                if (isTall) {
                  setExpandedOrder(false);
                  setCollapsedOrder(Boolean(order.trim()));
                } else {
                  setExpandedOrder(true);
                  setCollapsedOrder(false);
                }
                orderRef.current?.focus();
              }}
              title={
                expandedOrder || (!collapsedOrder && (order.includes('\n') || order.length > 80))
                  ? 'Collapse reply box'
                  : 'Expand reply box for long messages'
              }
              className="m-1.5 w-6 h-6 rounded-lg text-muted hover:text-ink hover:bg-paper transition flex items-center justify-center shrink-0 cursor-pointer"
            >
              {expandedOrder || (!collapsedOrder && (order.includes('\n') || order.length > 80)) ? (
                <Minimize2 className="w-3.5 h-3.5" />
              ) : (
                <Maximize2 className="w-3.5 h-3.5" />
              )}
            </button>
          </div>

          {running ? (
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={() => handleSend(order.trim(), { queue: true })}
                disabled={!order.trim()}
                title="Queue next (runs automatically when agent finishes current turn)"
                className="h-[38px] px-2.5 rounded-xl border border-line bg-card hover:bg-paper text-ink disabled:opacity-40 flex items-center gap-1 shrink-0 text-xs font-medium transition shadow-xs cursor-pointer disabled:cursor-not-allowed"
              >
                <ListOrdered className="w-3.5 h-3.5 text-azure" />
                Queue
              </button>
              <button
                type="submit"
                disabled={!order.trim()}
                title="Redirect agent midway (Enter)"
                className="h-[38px] px-3 rounded-xl bg-amber-500 hover:bg-amber-600 disabled:opacity-40 text-white flex items-center gap-1 shrink-0 text-xs font-semibold shadow-xs transition cursor-pointer disabled:cursor-not-allowed"
              >
                <span>Redirect</span>
                <CornerDownLeft className="w-3.5 h-3.5" />
              </button>
            </div>
          ) : (
            <button
              type="submit"
              disabled={!order.trim()}
              title="Send (Enter)"
              className="h-[38px] px-3.5 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white flex items-center justify-center shrink-0 transition cursor-pointer disabled:cursor-not-allowed"
            >
              <CornerDownLeft className="w-4 h-4" />
            </button>
          )}
        </div>
        <div className="flex items-center justify-between px-1 gap-2 flex-wrap">
          <span className="text-[10px] font-mono text-faint">
            {running ? 'Enter to redirect mid-turn · Queue to run next' : 'Enter to send · Ctrl+Enter for new line'}
          </span>
          {order.length > 0 && (
            <span className={`text-[10px] font-mono ${order.length > 6000 ? 'text-azure font-semibold' : 'text-faint'}`}>
              {order.split('\n').length > 1 ? `${order.split('\n').length} lines · ` : ''}
              {order.length.toLocaleString()} chars
              {order.length > 6000 ? ' · 📎 auto-saved as workspace file for agent' : ''}
            </span>
          )}
        </div>
        {error && <p className="text-[11px] text-red-700">{error}</p>}
      </form>
      {goalDialog && (
        <GoalDialog
          key={`session-goal-${id}`}
          state={goalDialog}
          busy={goalDialogBusy}
          error={goalDialogError}
          onSubmit={submitGoalDialog}
          onCancel={() => !goalDialogBusy && setGoalDialog(null)}
        />
      )}
    </>
  );
}
