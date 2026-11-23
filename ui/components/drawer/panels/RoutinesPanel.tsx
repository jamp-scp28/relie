'use client';

import React, { useState } from 'react';
import {
  Play,
  Trash2,
  Loader2,
  ChevronDown,
  ChevronRight,
  CheckCircle2,
  AlertCircle,
  Zap,
  Clock,
  RefreshCw,
} from 'lucide-react';
import { useApi } from '../shared';

export type RoutineStep = {
  tool: string;
  args: unknown;
};

export type VoiceRoutine = {
  name: string;
  steps: RoutineStep[];
  createdAt: string;
  lastRunAt?: string | null;
  runCount: number;
};

type StepRunResult = {
  tool: string;
  ok: boolean;
  result?: unknown;
  error?: string;
};

type RoutineRunResponse = {
  ok: boolean;
  routine: string;
  stepsRun: number;
  stepsSucceeded: number;
  results: StepRunResult[];
};

function formatDate(iso?: string | null): string {
  if (!iso) return 'Never';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function formatArgs(args: unknown): string {
  if (args === null || args === undefined) return '{}';
  try {
    return JSON.stringify(args);
  } catch {
    return String(args);
  }
}

export default function RoutinesPanel({
  version,
  onAsk,
}: {
  version?: unknown;
  onAsk?: (prompt: string) => void;
}) {
  const [rev, setRev] = useState(0);
  const data = useApi<{ routines: VoiceRoutine[] }>(
    '/api/routines',
    `${version}-${rev}`,
    { routines: [] }
  );
  const routines = data?.routines ?? [];

  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [runningName, setRunningName] = useState<string | null>(null);
  const [deletingName, setDeletingName] = useState<string | null>(null);
  const [lastRun, setLastRun] = useState<Record<string, RoutineRunResponse>>({});
  const [status, setStatus] = useState<{ ok: boolean; text: string } | null>(null);

  const notify = (ok: boolean, text: string) => {
    setStatus({ ok, text });
    setTimeout(() => {
      setStatus((prev) => (prev?.text === text ? null : prev));
    }, 5000);
  };

  const toggleExpand = (name: string) => {
    setExpanded((prev) => ({ ...prev, [name]: !prev[name] }));
  };

  const handleRun = async (name: string) => {
    setRunningName(name);
    setStatus(null);
    try {
      const res = await fetch(`/api/routines/${encodeURIComponent(name)}/run`, {
        method: 'POST',
      });
      if (!res.ok) {
        const errText = (await res.text()) || `HTTP ${res.status}`;
        throw new Error(errText);
      }
      const payload = (await res.json()) as RoutineRunResponse;
      setLastRun((prev) => ({ ...prev, [name]: payload }));
      setExpanded((prev) => ({ ...prev, [name]: true }));
      const allOk = payload.stepsSucceeded === payload.stepsRun;
      notify(
        allOk,
        `Ran "${payload.routine}": ${payload.stepsSucceeded}/${payload.stepsRun} steps succeeded.`
      );
      setRev((r) => r + 1);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      notify(false, `Failed to run "${name}": ${msg}`);
    } finally {
      setRunningName(null);
    }
  };

  const handleDelete = async (name: string) => {
    setDeletingName(name);
    setStatus(null);
    try {
      const res = await fetch(`/api/routines/${encodeURIComponent(name)}`, {
        method: 'DELETE',
      });
      if (!res.ok) {
        const errText = (await res.text()) || `HTTP ${res.status}`;
        throw new Error(errText);
      }
      setLastRun((prev) => {
        const next = { ...prev };
        delete next[name];
        return next;
      });
      notify(true, `Deleted routine "${name}".`);
      setRev((r) => r + 1);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      notify(false, `Failed to delete "${name}": ${msg}`);
    } finally {
      setDeletingName(null);
    }
  };

  return (
    <div className="space-y-4">
      {/* Header */}
      <div className="flex items-start justify-between gap-3">
        <div className="space-y-1">
          <div className="flex items-center gap-2">
            <Zap className="w-4 h-4 text-amber-300" />
            <h3 className="text-sm font-semibold text-ink">Voice Routines</h3>
            <span className="font-mono text-[10px] px-1.5 py-0.5 rounded bg-white/[0.06] text-muted">
              {routines.length}
            </span>
          </div>
          <p className="text-xs text-muted leading-relaxed">
            Deterministic tool macros saved from recent actions and replayed with zero LLM cost.
            Say <code className="font-mono text-apricot">&quot;save routine &lt;name&gt;&quot;</code> or{' '}
            <code className="font-mono text-azure">&quot;run routine &lt;name&gt;&quot;</code> in Talk mode.
          </p>
        </div>

        <button
          type="button"
          onClick={() => setRev((r) => r + 1)}
          title="Refresh routines"
          className="p-2 rounded-xl border border-line bg-card hover:bg-white/[0.08] text-muted hover:text-ink transition cursor-pointer shrink-0"
        >
          <RefreshCw className="w-3.5 h-3.5" />
        </button>
      </div>

      {/* Status banner */}
      {status && (
        <div
          className={`flex items-center gap-2 px-3 py-2 rounded-xl border text-xs ${
            status.ok
              ? 'bg-emerald-500/10 border-emerald-400/30 text-emerald-200'
              : 'bg-red-500/10 border-red-400/30 text-red-200'
          }`}
        >
          {status.ok ? (
            <CheckCircle2 className="w-4 h-4 shrink-0 text-emerald-300" />
          ) : (
            <AlertCircle className="w-4 h-4 shrink-0 text-red-300" />
          )}
          <span className="min-w-0 break-words">{status.text}</span>
        </div>
      )}

      {/* Routines list */}
      {routines.length === 0 ? (
        <div className="rounded-2xl border border-line bg-card/60 p-6 text-center space-y-3">
          <p className="text-xs text-muted">
            No saved routines yet. Perform a sequence of actions in Talk mode and say{' '}
            <code className="font-mono text-ink">&quot;save routine morning&quot;</code> to record one.
          </p>
          {onAsk && (
            <button
              type="button"
              onClick={() =>
                onAsk(
                  'Help me create a voice routine using the voice_routine tool from my recent actions.'
                )
              }
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-xl bg-azure-soft border border-azure-line text-xs text-azure hover:brightness-110 transition cursor-pointer"
            >
              <Zap className="w-3.5 h-3.5" />
              <span>Ask agent to save a routine</span>
            </button>
          )}
        </div>
      ) : (
        <div className="space-y-2.5">
          {routines.map((routine) => {
            const isExpanded = !!expanded[routine.name];
            const isRunning = runningName === routine.name;
            const isDeleting = deletingName === routine.name;
            const runInfo = lastRun[routine.name];

            return (
              <div
                key={routine.name}
                className="rounded-2xl border border-line bg-card/80 overflow-hidden transition"
              >
                <div className="p-3.5 flex items-center justify-between gap-3">
                  <button
                    type="button"
                    onClick={() => toggleExpand(routine.name)}
                    className="flex items-center gap-2.5 min-w-0 text-left cursor-pointer group"
                  >
                    {isExpanded ? (
                      <ChevronDown className="w-4 h-4 text-muted group-hover:text-ink shrink-0" />
                    ) : (
                      <ChevronRight className="w-4 h-4 text-muted group-hover:text-ink shrink-0" />
                    )}
                    <div className="min-w-0">
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="text-xs font-semibold text-ink truncate">
                          {routine.name}
                        </span>
                        <span className="font-mono text-[10px] px-1.5 py-0.2 rounded bg-white/[0.06] text-muted">
                          {routine.steps.length} {routine.steps.length === 1 ? 'step' : 'steps'}
                        </span>
                        <span className="font-mono text-[10px] px-1.5 py-0.2 rounded bg-amber-500/10 border border-amber-400/20 text-amber-300">
                          {routine.runCount} {routine.runCount === 1 ? 'run' : 'runs'}
                        </span>
                      </div>
                      <div className="flex items-center gap-3 mt-1 text-[11px] text-faint font-mono">
                        <span className="inline-flex items-center gap-1">
                          <Clock className="w-3 h-3" />
                          Last run: {formatDate(routine.lastRunAt)}
                        </span>
                      </div>
                    </div>
                  </button>

                  <div className="flex items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      disabled={isRunning || isDeleting}
                      onClick={() => handleRun(routine.name)}
                      className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-xl bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/30 text-emerald-200 text-xs font-medium transition disabled:opacity-50 cursor-pointer"
                    >
                      {isRunning ? (
                        <Loader2 className="w-3.5 h-3.5 animate-spin" />
                      ) : (
                        <Play className="w-3.5 h-3.5" />
                      )}
                      <span>{isRunning ? 'Running' : 'Run'}</span>
                    </button>

                    <button
                      type="button"
                      disabled={isRunning || isDeleting}
                      onClick={() => handleDelete(routine.name)}
                      title={`Delete routine ${routine.name}`}
                      className="p-1.5 rounded-xl border border-transparent hover:border-red-400/30 hover:bg-red-500/15 text-muted hover:text-red-300 transition disabled:opacity-50 cursor-pointer"
                    >
                      {isDeleting ? (
                        <Loader2 className="w-3.5 h-3.5 animate-spin" />
                      ) : (
                        <Trash2 className="w-3.5 h-3.5" />
                      )}
                    </button>
                  </div>
                </div>

                {isExpanded && (
                  <div className="px-4 pb-3.5 pt-2 border-t border-white/10 bg-black/15 space-y-2">
                    <div className="text-[10px] font-mono uppercase tracking-wider text-faint">
                      Steps ({routine.steps.length})
                    </div>
                    <ol className="space-y-1.5">
                      {routine.steps.map((step, idx) => {
                        const stepRes = runInfo?.results?.[idx];
                        return (
                          <li
                            key={`${routine.name}-step-${idx}`}
                            className="rounded-xl border border-white/10 bg-white/[0.03] px-2.5 py-2 text-xs space-y-1"
                          >
                            <div className="flex items-center justify-between gap-2">
                              <div className="flex items-center gap-2 min-w-0">
                                <span className="font-mono text-[10px] text-faint">
                                  #{idx + 1}
                                </span>
                                <code className="font-mono text-[11px] text-sky-300 truncate">
                                  {step.tool}
                                </code>
                              </div>
                              {stepRes && (
                                <span
                                  className={`inline-flex items-center gap-1 font-mono text-[10px] shrink-0 ${
                                    stepRes.ok ? 'text-emerald-300' : 'text-red-300'
                                  }`}
                                >
                                  {stepRes.ok ? (
                                    <CheckCircle2 className="w-3 h-3" />
                                  ) : (
                                    <AlertCircle className="w-3 h-3" />
                                  )}
                                  {stepRes.ok ? 'ok' : 'failed'}
                                </span>
                              )}
                            </div>
                            <pre className="font-mono text-[10px] text-muted overflow-x-auto whitespace-pre-wrap break-all">
                              {formatArgs(step.args)}
                            </pre>
                            {stepRes && !stepRes.ok && stepRes.error && (
                              <p className="text-[11px] text-red-300 font-mono break-words">
                                Error: {stepRes.error}
                              </p>
                            )}
                          </li>
                        );
                      })}
                    </ol>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
