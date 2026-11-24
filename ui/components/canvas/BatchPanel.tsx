'use client';

import React, { useEffect, useMemo, useState } from 'react';
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  FolderGit2,
  GitBranch,
  GitMerge,
  Layers,
  Loader2,
  MessageSquarePlus,
  Play,
  Trash2,
  Wrench,
  X,
} from 'lucide-react';

export interface BatchTask {
  id: number;
  batchId: number;
  ord: number;
  wave: number;
  title: string;
  prompt: string;
  extraContext: string;
  engine?: string | null;
  model?: string | null;
  status: 'queued' | 'running' | 'merging' | 'merged' | 'done' | 'conflict' | 'failed' | 'skipped' | string;
  sessionId?: string | null;
  worktreePath: string;
  branchName: string;
  error?: string | null;
}

export interface Batch {
  id: number;
  goalId?: number | null;
  sourceSessionId: string;
  title: string;
  project?: string | null;
  repoRoot: string;
  baseBranch: string;
  integrationBranch: string;
  status: 'running' | 'completed' | 'failed' | 'merged' | 'cancelled' | string;
  maxConcurrency: number;
  tasks: BatchTask[];
}

export interface DraftBatchTask {
  proposalId: number;
  title: string;
  prompt: string;
  extraContext: string;
  wave: number;
  engine: 'claude' | 'agy';
  skip: boolean;
  label?: string;
  proposedBy?: string;
  sourceContext?: string;
  project?: string | null;
  goalTitle?: string | null;
}

interface LinkedRepo {
  name: string;
  path: string;
}

function extractFileHints(text: string): string[] {
  const matches = text.match(/[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+)+(?:\.[A-Za-z0-9]+)?/g) || [];
  return Array.from(new Set(matches.filter((m) => !m.startsWith('http') && m.length <= 80))).slice(0, 4);
}

function guessRepoPath(links: LinkedRepo[], title: string, tasks: DraftBatchTask[]): string {
  if (links.length === 0) return '';
  const corpus = [title, ...tasks.filter((t) => !t.skip).map((t) => `${t.title} ${t.prompt} ${t.extraContext}`)]
    .join(' ')
    .toLowerCase();
  let bestPath = '';
  let bestScore = 0;
  for (const link of links) {
    let score = 0;
    const name = link.name.toLowerCase();
    if (name && corpus.includes(name)) score += 3;
    // Common Relie repo prefixes
    if (name === 'relie' && (corpus.includes('server/src') || corpus.includes('ui/components') || corpus.includes('plugins/'))) {
      score += 8;
    }
    if (score > bestScore) {
      bestScore = score;
      bestPath = link.path;
    }
  }
  return bestPath;
}

export function BatchReviewModal({
  initialTitle,
  sourceSessionId,
  goalId,
  initialTasks,
  onClose,
  onStarted,
  apiCall,
}: {
  initialTitle: string;
  sourceSessionId?: string;
  goalId?: number | null;
  initialTasks: DraftBatchTask[];
  onClose: () => void;
  onStarted: (batch: Batch) => void;
  apiCall: (method: string, url: string, body?: object) => Promise<any>;
}) {
  const [title, setTitle] = useState(initialTitle || 'Parallel Batch');
  const [tasks, setTasks] = useState<DraftBatchTask[]>(initialTasks);
  const [maxConcurrency, setMaxConcurrency] = useState(3);
  const [links, setLinks] = useState<LinkedRepo[]>([]);
  const [repoRoot, setRepoRoot] = useState<string>('');
  const [expandedContext, setExpandedContext] = useState<Record<number, boolean>>({});
  const [expandedTasks, setExpandedTasks] = useState<Record<number, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    apiCall('GET', '/api/links')
      .then((res) => {
        if (cancelled) return;
        const list: LinkedRepo[] = Array.isArray(res?.links)
          ? res.links.map((l: any) => ({ name: String(l.name || ''), path: String(l.path || '') })).filter((l: LinkedRepo) => l.path)
          : [];
        setLinks(list);
        const guessed = guessRepoPath(list, initialTitle, initialTasks);
        if (guessed) setRepoRoot((prev) => prev || guessed);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [apiCall, initialTitle, initialTasks]);

  const activeTasks = tasks.filter((t) => !t.skip);
  const waveSummary = useMemo(() => {
    const counts = new Map<number, number>();
    for (const t of activeTasks) {
      counts.set(t.wave, (counts.get(t.wave) || 0) + 1);
    }
    return Array.from(counts.entries()).sort((a, b) => a[0] - b[0]);
  }, [activeTasks]);
  const waveCount = waveSummary.length;
  const selectedRepoLabel =
    links.find((l) => l.path === repoRoot)?.name ||
    (repoRoot ? repoRoot.split(/[\\/]/).pop() : 'Auto-detect from task paths');

  const updateTask = (idx: number, patch: Partial<DraftBatchTask>) => {
    setTasks((prev) => prev.map((t, i) => (i === idx ? { ...t, ...patch } : t)));
  };

  const removeTask = (idx: number) => {
    setTasks((prev) => prev.filter((_, i) => i !== idx));
  };

  const handleLaunch = async () => {
    if (activeTasks.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const res = await apiCall('POST', '/api/batches', {
        sourceSessionId: sourceSessionId || undefined,
        goalId: goalId ?? undefined,
        title: title.trim() || 'Parallel Batch',
        repoRoot: repoRoot || undefined,
        maxConcurrency,
        proposalIdsToConsume: tasks.map((t) => t.proposalId).filter((id) => id > 0),
        tasks: tasks.map((t) => ({
          title: t.title,
          prompt: t.prompt,
          extraContext: t.extraContext.trim() || undefined,
          wave: t.wave,
          engine: t.engine,
          skip: t.skip,
        })),
      });
      if (res?.batch) {
        onStarted(res.batch);
      }
      onClose();
    } catch (e: any) {
      setError(e?.message || 'Failed to start batch');
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !busy) {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [busy, onClose]);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        className="w-full max-w-3xl rounded-2xl border border-white/15 bg-[#0e1422] text-white shadow-2xl overflow-hidden flex flex-col max-h-[88vh]"
      >
        {/* Header */}
        <div className="px-5 py-4 border-b border-white/10 flex items-center justify-between gap-3 bg-white/[0.03]">
          <div className="flex items-center gap-2.5 min-w-0">
            <div className="w-8 h-8 rounded-xl bg-sky-500/20 border border-sky-400/40 flex items-center justify-center text-sky-300 shrink-0">
              <Layers className="w-4 h-4" />
            </div>
            <div className="min-w-0">
              <h3 className="text-sm font-semibold text-white truncate">Review Parallel Batch</h3>
              <p className="text-[11px] font-mono text-white/55 truncate">
                {activeTasks.length} task{activeTasks.length === 1 ? '' : 's'} will run in isolated git worktrees
                {waveCount > 1 ? ` across ${waveCount} waves` : ''}
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="p-1.5 rounded-lg text-white/55 hover:text-white hover:bg-white/10 cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Summary Bar */}
        <div className="px-5 py-3 border-b border-white/10 bg-white/[0.02] flex flex-wrap items-center gap-3">
          <div className="flex-1 min-w-[200px]">
            <label className="block text-[10px] font-mono uppercase tracking-wider text-white/50 mb-1">
              Batch Title
            </label>
            <input
              type="text"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              className="w-full px-2.5 py-1.5 rounded-lg bg-white/5 border border-white/15 text-xs text-white focus:outline-none focus:border-sky-400/60"
            />
          </div>
          <div className="min-w-[165px]">
            <label className="block text-[10px] font-mono uppercase tracking-wider text-white/50 mb-1">
              Target Repository
            </label>
            <div className="relative flex items-center">
              <FolderGit2 className="w-3.5 h-3.5 text-sky-300 absolute left-2.5 pointer-events-none" />
              <select
                value={repoRoot}
                onChange={(e) => setRepoRoot(e.target.value)}
                className="w-full pl-8 pr-2.5 py-1.5 rounded-lg bg-[#141c2f] border border-white/15 text-xs text-white focus:outline-none focus:border-sky-400/60 cursor-pointer"
              >
                <option value="">Auto-detect from paths</option>
                {links.map((l) => (
                  <option key={l.path} value={l.path}>
                    {l.name}
                  </option>
                ))}
              </select>
            </div>
          </div>
          <div>
            <label className="block text-[10px] font-mono uppercase tracking-wider text-white/50 mb-1">
              Concurrency
            </label>
            <div className="flex items-center gap-1">
              {[2, 3, 4].map((n) => (
                <button
                  key={n}
                  type="button"
                  onClick={() => setMaxConcurrency(n)}
                  className={`px-2.5 py-1.5 rounded-lg text-xs font-mono border cursor-pointer ${
                    maxConcurrency === n
                      ? 'bg-sky-500/25 border-sky-400/60 text-sky-200'
                      : 'bg-white/5 border-white/10 text-white/60 hover:text-white'
                  }`}
                >
                  {n}x
                </button>
              ))}
            </div>
          </div>
        </div>

        {/* Execution & Outcome Preview */}
        <div className="px-5 py-2.5 bg-sky-500/10 border-b border-sky-400/20 text-[11px] text-sky-100/90 space-y-1">
          <div className="flex items-center gap-2 flex-wrap">
            <GitBranch className="w-3.5 h-3.5 shrink-0 text-sky-300" />
            <span className="font-semibold text-white">What you&apos;re approving:</span>
            <span className="font-mono text-sky-200">
              {waveSummary.map(([w, count]) => `Wave ${w} (${count})`).join(' → ') || '0 tasks'}
            </span>
            <span className="text-white/60">·</span>
            <span className="font-mono text-emerald-200">Repo: {selectedRepoLabel}</span>
          </div>
          <p className="text-[10.5px] text-sky-200/80 pl-5.5">
            Each task runs in its own isolated git worktree, auto-commits its changes, and merges into{' '}
            <code className="font-mono text-sky-100">relie/goal-…</code>. Your <code className="font-mono text-sky-100">main</code>{' '}
            branch stays untouched until you approve the final Merge Gate.
          </p>
        </div>

        {/* Task List */}
        <div className="p-4 space-y-2.5 overflow-y-auto flex-1">
          {tasks.length === 0 ? (
            <div className="text-center py-8 text-xs text-white/50 font-mono">No tasks left in this batch.</div>
          ) : (
            tasks.map((t, idx) => {
              const showCtx = !!expandedContext[idx] || t.extraContext.trim().length > 0;
              const isLong = t.title.length > 135;
              const isExpanded = !!expandedTasks[idx];
              const fileHints = extractFileHints(`${t.title} ${t.prompt}`);
              return (
                <div
                  key={`${t.proposalId}-${idx}`}
                  className={`rounded-xl border p-3 transition-colors ${
                    t.skip
                      ? 'border-white/10 bg-white/[0.02] opacity-55'
                      : 'border-white/15 bg-white/[0.04]'
                  }`}
                >
                  <div className="flex items-start gap-2.5">
                    <button
                      type="button"
                      onClick={() => updateTask(idx, { skip: !t.skip })}
                      title={t.skip ? 'Include task' : 'Skip task'}
                      className={`mt-0.5 w-4 h-4 rounded border flex items-center justify-center shrink-0 cursor-pointer ${
                        !t.skip
                          ? 'bg-emerald-500/25 border-emerald-400 text-emerald-300'
                          : 'bg-white/5 border-white/25 text-transparent'
                      }`}
                    >
                      <Check className="w-3 h-3" />
                    </button>

                    <div className="min-w-0 flex-1 space-y-1.5">
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 flex-1 space-y-1">
                          {t.label && (
                            <span className="inline-block px-1.5 py-0.2 rounded bg-white/10 border border-white/15 text-sky-200 font-mono text-[9px] uppercase">
                              {t.label}
                            </span>
                          )}
                          <p
                            className={`text-xs font-medium leading-relaxed break-words ${
                              t.skip ? 'line-through text-white/50' : 'text-white'
                            }`}
                          >
                            {isExpanded || !isLong ? t.title : `${t.title.slice(0, 135)}…`}
                          </p>
                          {fileHints.length > 0 && (
                            <div className="flex flex-wrap items-center gap-1">
                              {fileHints.map((fh) => (
                                <span
                                  key={fh}
                                  className="px-1.5 py-0.5 rounded bg-white/[0.06] border border-white/10 font-mono text-[9.5px] text-emerald-200/90"
                                >
                                  {fh}
                                </span>
                              ))}
                            </div>
                          )}
                          <button
                            type="button"
                            onClick={() =>
                              setExpandedTasks((prev) => ({
                                ...prev,
                                [idx]: !prev[idx],
                              }))
                            }
                            className="inline-flex items-center gap-1 text-[10.5px] font-mono text-sky-300/90 hover:text-sky-200 cursor-pointer"
                          >
                            {isExpanded ? (
                              <>
                                <ChevronUp className="w-3 h-3" /> See less
                              </>
                            ) : (
                              <>
                                <ChevronDown className="w-3 h-3" /> See more
                              </>
                            )}
                          </button>
                        </div>
                        <div className="flex items-center gap-1 shrink-0">
                          <button
                            type="button"
                            onClick={() => updateTask(idx, { wave: (t.wave % 3) + 1 })}
                            title="Click to cycle execution wave"
                            className="px-1.5 py-0.5 rounded bg-white/10 border border-white/15 text-[10px] font-mono text-amber-200 hover:bg-white/15 cursor-pointer"
                          >
                            W{t.wave}
                          </button>
                          <button
                            type="button"
                            onClick={() => updateTask(idx, { engine: t.engine === 'claude' ? 'agy' : 'claude' })}
                            title="Switch engine"
                            className="px-1.5 py-0.5 rounded bg-white/10 border border-white/15 text-[10px] font-mono text-sky-200 hover:bg-white/15 cursor-pointer"
                          >
                            {t.engine}
                          </button>
                          <button
                            type="button"
                            onClick={() => setExpandedContext((p) => ({ ...p, [idx]: !p[idx] }))}
                            title="Add extra user context / options"
                            className="p-1 rounded text-white/60 hover:text-sky-300 hover:bg-white/10 cursor-pointer"
                          >
                            <MessageSquarePlus className="w-3.5 h-3.5" />
                          </button>
                          <button
                            type="button"
                            onClick={() => removeTask(idx)}
                            title="Delete task from batch"
                            className="p-1 rounded text-white/50 hover:text-[#FE8585] hover:bg-white/10 cursor-pointer"
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </button>
                        </div>
                      </div>

                      {isExpanded && (
                        <div className="rounded-xl bg-black/35 border border-white/10 p-2.5 space-y-2 text-[11px]">
                          {(t.proposedBy || t.project || t.goalTitle) && (
                            <div className="flex items-center justify-between gap-2 flex-wrap text-[10px] font-mono text-white/55">
                              {t.proposedBy && (
                                <span className="truncate">
                                  Proposed by: <span className="text-white/85">{t.proposedBy}</span>
                                </span>
                              )}
                              <div className="flex items-center gap-2 flex-wrap text-white/45">
                                {t.project && <span>Project: {t.project}</span>}
                                {t.goalTitle && <span>Goal: {t.goalTitle}</span>}
                              </div>
                            </div>
                          )}

                          {t.sourceContext && (
                            <div className="max-h-36 overflow-y-auto pr-1 text-[11px] text-white/80 leading-relaxed whitespace-pre-wrap break-words border-t border-white/10 pt-1.5">
                              {t.sourceContext}
                            </div>
                          )}

                          <div className="border-t border-white/10 pt-1.5 space-y-1">
                            <label className="block text-[9.5px] font-mono uppercase tracking-wider text-white/45">
                              Task Prompt
                            </label>
                            <textarea
                              rows={3}
                              value={t.prompt}
                              onChange={(e) => updateTask(idx, { prompt: e.target.value })}
                              className="w-full px-2.5 py-1.5 rounded-lg bg-black/30 border border-white/15 text-[11px] text-white placeholder:text-white/35 focus:outline-none focus:border-sky-400/60"
                            />
                          </div>
                        </div>
                      )}

                      {showCtx && (
                        <textarea
                          rows={2}
                          value={t.extraContext}
                          onChange={(e) => updateTask(idx, { extraContext: e.target.value })}
                          placeholder="Extra user context, constraints, or options for this task…"
                          className="w-full px-2.5 py-1.5 rounded-lg bg-black/30 border border-white/15 text-[11px] text-white placeholder:text-white/35 focus:outline-none focus:border-sky-400/60"
                        />
                      )}
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>

        {error && (
          <div className="px-5 py-2 bg-red-500/15 border-t border-red-400/30 text-xs text-red-200 flex items-center gap-2">
            <AlertTriangle className="w-3.5 h-3.5 shrink-0" />
            <span>{error}</span>
          </div>
        )}

        {/* Footer */}
        <div className="px-5 py-3.5 border-t border-white/10 bg-white/[0.03] flex items-center justify-between gap-3">
          <span className="text-[11px] font-mono text-white/55">
            {activeTasks.length} included · {tasks.length - activeTasks.length} skipped
          </span>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="px-3 py-1.5 rounded-xl text-xs font-mono text-white/70 hover:text-white hover:bg-white/10 cursor-pointer"
            >
              Cancel
            </button>
            <button
              type="button"
              disabled={busy || activeTasks.length === 0}
              onClick={handleLaunch}
              className="inline-flex items-center gap-1.5 px-4 py-1.5 rounded-xl bg-sky-500 hover:bg-sky-400 disabled:opacity-45 text-xs font-semibold text-slate-950 cursor-pointer"
            >
              {busy ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Play className="w-3.5 h-3.5" />}
              Approve &amp; Run {activeTasks.length}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

export function BatchProgressCard({
  batch,
  onRefresh,
  apiCall,
}: {
  batch: Batch;
  onRefresh: () => void;
  apiCall: (method: string, url: string, body?: object) => Promise<any>;
}) {
  const [busy, setBusy] = useState<'merge' | 'cancel' | 'resolve' | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const mergedCount = batch.tasks.filter((t) => t.status === 'merged' || t.status === 'done').length;
  const activeCount = batch.tasks.filter((t) => t.status !== 'skipped').length;
  const hasIssues = batch.tasks.some((t) => t.status === 'failed' || t.status === 'conflict');

  const handleMerge = async () => {
    setBusy('merge');
    setErr(null);
    try {
      await apiCall('POST', `/api/batches/${batch.id}/merge`);
      onRefresh();
    } catch (e: any) {
      setErr(e?.message || 'Merge failed');
    } finally {
      setBusy(null);
    }
  };

  const handleCancel = async () => {
    setBusy('cancel');
    setErr(null);
    try {
      await apiCall('POST', `/api/batches/${batch.id}/cancel`);
      onRefresh();
    } catch (e: any) {
      setErr(e?.message || 'Cancel failed');
    } finally {
      setBusy(null);
    }
  };

  const handleResolve = async () => {
    setBusy('resolve');
    setErr(null);
    try {
      await apiCall('POST', `/api/batches/${batch.id}/resolve`);
      onRefresh();
    } catch (e: any) {
      setErr(e?.message || 'Resolve failed');
    } finally {
      setBusy(null);
    }
  };

  const isDone = batch.status === 'completed' || batch.status === 'merged';
  const isFailed = batch.status === 'failed';
  const cardBorder = isDone
    ? 'border-purple-400/40'
    : isFailed
      ? 'border-red-400/40'
      : 'border-rose-500/45';
  const accentText = isDone ? 'text-purple-300' : isFailed ? 'text-red-300' : 'text-rose-400';
  const badgeTone = isDone
    ? 'bg-purple-500/20 text-purple-200'
    : isFailed
      ? 'bg-red-500/20 text-red-200'
      : 'bg-rose-500/20 text-rose-200';

  return (
    <div className={`cockpit-glass-card rounded-2xl p-3 space-y-2.5 border ${cardBorder}`}>
      <div className="flex items-center justify-between gap-2">
        <div className="min-w-0">
          <div className="flex items-center gap-1.5">
            <Layers className={`w-3.5 h-3.5 shrink-0 ${accentText}`} />
            <span className="text-xs font-semibold text-white truncate">{batch.title}</span>
            <span className={`px-1.5 py-0.5 rounded font-mono text-[9.5px] uppercase ${badgeTone}`}>
              {batch.status}
            </span>
          </div>
          {batch.integrationBranch && (
            <div className="text-[10px] font-mono text-white/55 truncate mt-0.5">
              {batch.repoRoot ? `${batch.repoRoot.split(/[\\/]/).pop()} · ` : ''}
              {batch.integrationBranch} → {batch.baseBranch || 'main'} · {mergedCount}/{activeCount} merged
            </div>
          )}
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          {batch.status !== 'running' && hasIssues && (
            <button
              type="button"
              disabled={busy !== null}
              onClick={handleResolve}
              title="Launch an agent to audit and resolve failed/conflicted tasks and unblock remaining waves"
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-amber-500/20 border border-amber-400/50 text-[10.5px] font-mono text-amber-200 hover:bg-amber-500/30 cursor-pointer disabled:opacity-50"
            >
              {busy === 'resolve' ? <Loader2 className="w-3 h-3 animate-spin" /> : <Wrench className="w-3 h-3" />}
              Resolve &amp; Unblock
            </button>
          )}
          {batch.status === 'completed' && batch.integrationBranch && (
            <button
              type="button"
              disabled={busy !== null}
              onClick={handleMerge}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-emerald-500/20 border border-emerald-400/50 text-[10.5px] font-mono text-emerald-200 hover:bg-emerald-500/30 cursor-pointer"
            >
              {busy === 'merge' ? <Loader2 className="w-3 h-3 animate-spin" /> : <GitMerge className="w-3 h-3" />}
              Merge to {batch.baseBranch || 'main'}
            </button>
          )}
          {batch.status === 'running' && (
            <button
              type="button"
              disabled={busy !== null}
              onClick={handleCancel}
              className="inline-flex items-center gap-1 px-2 py-1 rounded-lg bg-red-500/15 border border-red-400/40 text-[10.5px] font-mono text-red-200 hover:bg-red-500/25 cursor-pointer"
            >
              {busy === 'cancel' ? <Loader2 className="w-3 h-3 animate-spin" /> : <X className="w-3 h-3" />}
              Cancel
            </button>
          )}
        </div>
      </div>

      <div className="space-y-1">
        {batch.tasks.map((t) => (
          <div
            key={t.id}
            className="px-2 py-1 rounded-lg bg-white/[0.03] border border-white/10 text-[11px] space-y-0.5"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 min-w-0">
                <span className="text-[9.5px] font-mono text-white/45 shrink-0">W{t.wave}</span>
                {t.status === 'running' || t.status === 'merging' ? (
                  <Loader2 className="w-3 h-3 text-rose-400 animate-spin shrink-0" />
                ) : t.status === 'merged' || t.status === 'done' ? (
                  <CheckCircle2 className="w-3 h-3 text-purple-400 shrink-0" />
                ) : t.status === 'conflict' || t.status === 'failed' ? (
                  <AlertTriangle className="w-3 h-3 text-red-400 shrink-0" />
                ) : (
                  <span className="w-2 h-2 rounded-full bg-white/25 shrink-0" />
                )}
                <span className={`truncate ${t.status === 'skipped' ? 'line-through text-white/40' : 'text-white/90'}`}>
                  {t.title}
                </span>
              </div>
              <span className="text-[9.5px] font-mono text-white/55 shrink-0">
                {t.status === 'merged' ? 'merged · cleaned' : t.status === 'done' ? 'done · no changes' : t.status}
              </span>
            </div>
            {t.error && (
              <div className="text-[10px] font-mono text-red-300/90 pl-5 truncate" title={t.error}>
                {t.error}
              </div>
            )}
          </div>
        ))}
      </div>

      {err && <div className="text-[10.5px] font-mono text-red-300">{err}</div>}
    </div>
  );
}
