'use client';

import React, { useState } from 'react';
import {
  Clock,
  Play,
  Pause,
  Trash2,
  Plus,
  CheckCircle2,
  AlertCircle,
  Loader2,
  ChevronDown,
  ChevronRight,
  ShieldAlert,
  FolderKanban,
  Wrench,
  Bot,
  Terminal,
  FileText,
} from 'lucide-react';
import { useApi, input, postJson } from '../shared';

export type Job = {
  id: number;
  name: string;
  project?: string | null;
  kind: 'tool' | 'agent';
  tool?: string | null;
  args: string[];
  prompt?: string | null;
  everyMin: number;
  outDir?: string | null;
  enabled: boolean;
  approved: boolean;
  createdBy: string;
  lastRunAt?: string | null;
  nextRunAt?: number | null;
  lastStatus?: 'ok' | 'error' | 'running' | 'interrupted' | null;
  lastOutput?: string | null;
  lastSession?: string | null;
  createdAt: string;
};

export type AvailableTool = {
  name: string;
  plugin: string;
  description: string;
};

export default function JobsPanel({
  version,
  onAsk,
}: {
  version?: unknown;
  onAsk?: (prompt: string) => void;
}) {
  const [rev, setRev] = useState(0);
  const data = useApi<{ jobs: Job[]; tools: AvailableTool[] }>(
    '/api/jobs',
    `${version}-${rev}`,
    { jobs: [], tools: [] }
  );
  const jobs = data?.jobs ?? [];
  const tools = data?.tools ?? [];

  const [expandedLog, setExpandedLog] = useState<string | null>(null);
  const [runningJob, setRunningJob] = useState<string | null>(null);
  const [showCreate, setShowCreate] = useState(false);

  // New job state
  const [name, setName] = useState('');
  const [project, setProject] = useState('');
  const [kind, setKind] = useState<'tool' | 'agent'>('tool');
  const [tool, setTool] = useState(tools[0]?.name || 'jira-api.ps1');
  const [argsStr, setArgsStr] = useState('pull -Project AGIL');
  const [prompt, setPrompt] = useState('');
  const [everyMin, setEveryMin] = useState(10);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
      setRev((r) => r + 1);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const handleRunNow = (name: string) => {
    setRunningJob(name);
    act(async () => {
      await postJson(`/api/jobs/${encodeURIComponent(name)}/run`, {});
      setTimeout(() => setRunningJob(null), 1500);
    });
  };

  const handleToggleEnable = (j: Job) => {
    act(async () => {
      await fetch(`/api/jobs/${encodeURIComponent(j.name)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ enabled: !j.enabled }),
      });
    });
  };

  const handleApprove = (name: string) => {
    act(async () => {
      await fetch(`/api/jobs/${encodeURIComponent(name)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ approved: true }),
      });
    });
  };

  const handleDelete = (name: string) => {
    if (!confirm(`Delete background job "${name}"?`)) return;
    act(async () => {
      await fetch(`/api/jobs/${encodeURIComponent(name)}`, { method: 'DELETE' });
    });
  };

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setCreating(true);
    setError(null);
    try {
      const args =
        kind === 'tool'
          ? argsStr
              .trim()
              .split(/\s+/)
              .filter(Boolean)
          : [];
      await postJson('/api/jobs', {
        name: name.trim(),
        project: project.trim() || undefined,
        kind,
        tool: kind === 'tool' ? tool : undefined,
        args,
        prompt: kind === 'agent' ? prompt.trim() : undefined,
        everyMin: Number(everyMin) || 10,
        approved: true,
      });
      setName('');
      setProject('');
      setPrompt('');
      setShowCreate(false);
      setRev((r) => r + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setCreating(false);
    }
  };

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between gap-2">
        <div>
          <h3 className="text-sm font-semibold text-ink flex items-center gap-2">
            <Clock className="w-4 h-4 text-sun" />
            Background Jobs
          </h3>
          <p className="text-[11px] text-muted">
            Recurring script runs and agent schedules filed under projects.
          </p>
        </div>
        <button
          type="button"
          onClick={() => setShowCreate(!showCreate)}
          className="px-2.5 py-1 text-xs font-medium rounded-lg bg-paper border border-line text-ink hover:bg-card transition flex items-center gap-1.5 cursor-pointer shrink-0"
        >
          <Plus className="w-3.5 h-3.5" />
          {showCreate ? 'Cancel' : 'New Job'}
        </button>
      </div>

      {error && (
        <div className="p-2.5 rounded-xl bg-red-50 border border-red-200 text-red-700 text-xs flex items-center gap-2">
          <AlertCircle className="w-4 h-4 shrink-0" />
          <span className="truncate">{error}</span>
        </div>
      )}

      {showCreate && (
        <form
          onSubmit={handleCreate}
          className="p-3.5 rounded-2xl bg-card border border-line space-y-3"
        >
          <div className="flex items-center justify-between">
            <h4 className="text-xs font-semibold text-ink">Schedule a New Job</h4>
            <div className="flex rounded-lg bg-paper p-0.5 border border-line/60 text-[10px]">
              <button
                type="button"
                onClick={() => setKind('tool')}
                className={`px-2 py-0.5 rounded-md font-medium transition cursor-pointer ${
                  kind === 'tool' ? 'bg-card text-ink shadow-2xs' : 'text-muted'
                }`}
              >
                Tool (Zero tokens)
              </button>
              <button
                type="button"
                onClick={() => setKind('agent')}
                className={`px-2 py-0.5 rounded-md font-medium transition cursor-pointer ${
                  kind === 'agent' ? 'bg-card text-ink shadow-2xs' : 'text-muted'
                }`}
              >
                Agent Session
              </button>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-2">
            <div>
              <label className="text-[10px] font-mono text-faint mb-1 block">Job Name</label>
              <input
                type="text"
                placeholder="e.g. jira-agil-open"
                value={name}
                onChange={(e) => setName(e.target.value)}
                required
                className={input}
              />
            </div>
            <div>
              <label className="text-[10px] font-mono text-faint mb-1 block">Project (Optional)</label>
              <input
                type="text"
                placeholder="e.g. AGIL"
                value={project}
                onChange={(e) => setProject(e.target.value)}
                className={input}
              />
            </div>
          </div>

          {kind === 'tool' ? (
            <div className="space-y-2">
              <div>
                <label className="text-[10px] font-mono text-faint mb-1 block">Plugin Tool</label>
                <select
                  value={tool}
                  onChange={(e) => setTool(e.target.value)}
                  className={input}
                >
                  {tools.map((t) => (
                    <option key={t.name} value={t.name}>
                      {t.name} ({t.plugin})
                    </option>
                  ))}
                  <option value="jira-api.ps1">jira-api.ps1 (jira-api)</option>
                </select>
              </div>
              <div>
                <label className="text-[10px] font-mono text-faint mb-1 block">Arguments</label>
                <input
                  type="text"
                  placeholder="e.g. pull -Project AGIL"
                  value={argsStr}
                  onChange={(e) => setArgsStr(e.target.value)}
                  className={input}
                />
                <span className="text-[10px] text-faint">
                  Template tags supported: {'{out}'}, {'{out_abs}'}, {'{project}'}
                </span>
              </div>
            </div>
          ) : (
            <div>
              <label className="text-[10px] font-mono text-faint mb-1 block">Agent Prompt</label>
              <textarea
                rows={3}
                placeholder="e.g. Pull @jira-api issues and file actionable summaries under the project wiki."
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
                required
                className={input}
              />
            </div>
          )}

          <div className="flex items-center gap-3">
            <div className="w-1/2">
              <label className="text-[10px] font-mono text-faint mb-1 block">
                Interval (Minutes)
              </label>
              <input
                type="number"
                min={1}
                max={10080}
                value={everyMin}
                onChange={(e) => setEveryMin(Number(e.target.value))}
                className={input}
              />
            </div>
            <div className="w-1/2 pt-4">
              <button
                type="submit"
                disabled={creating}
                className="w-full py-2 px-3 text-xs font-semibold rounded-xl bg-ink text-card hover:bg-ink/90 transition flex items-center justify-center gap-1.5 cursor-pointer disabled:opacity-50"
              >
                {creating ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Plus className="w-3.5 h-3.5" />}
                Create Schedule
              </button>
            </div>
          </div>
        </form>
      )}

      {jobs.length === 0 ? (
        <div className="p-6 rounded-2xl bg-card border border-line text-center space-y-2">
          <Clock className="w-8 h-8 text-faint mx-auto stroke-1" />
          <p className="text-xs font-medium text-ink">No background jobs scheduled yet</p>
          <p className="text-[11px] text-muted max-w-xs mx-auto">
            You can create a job above or ask an agent: <br />
            <span className="font-mono text-ink text-[10px]">
              "hey agent, schedule a background job to pull @jira-api tickets for project AGIL every 5 min"
            </span>
          </p>
        </div>
      ) : (
        <div className="space-y-2.5">
          {jobs.map((j) => {
            const isRunning = j.lastStatus === 'running' || runningJob === j.name;
            const isLogOpen = expandedLog === j.name;

            return (
              <div
                key={j.id}
                className={`rounded-2xl border transition ${
                  !j.enabled
                    ? 'bg-paper/40 border-line/60 opacity-70'
                    : !j.approved
                    ? 'bg-amber-50/50 border-amber-200'
                    : 'bg-card border-line shadow-2xs'
                }`}
              >
                <div className="p-3.5 space-y-2.5">
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0 flex items-center gap-2 flex-wrap">
                      <span className="text-xs font-bold text-ink truncate font-mono">
                        {j.name}
                      </span>
                      {j.project && (
                        <span className="px-1.5 py-0.5 rounded-md bg-paper border border-line text-[10px] font-mono text-muted flex items-center gap-1">
                          <FolderKanban className="w-3 h-3 text-sun" />
                          {j.project}
                        </span>
                      )}
                      <span
                        className={`px-1.5 py-0.5 rounded-md text-[10px] font-mono font-medium flex items-center gap-1 ${
                          j.kind === 'tool'
                            ? 'bg-azure-soft border border-azure-line text-azure'
                            : 'bg-sun-soft border border-sun-line text-ink'
                        }`}
                      >
                        {j.kind === 'tool' ? <Wrench className="w-3 h-3" /> : <Bot className="w-3 h-3" />}
                        {j.kind}
                      </span>
                    </div>

                    <div className="flex items-center gap-1 shrink-0">
                      {!j.approved && (
                        <button
                          type="button"
                          onClick={() => handleApprove(j.name)}
                          title="Approve job"
                          className="px-2 py-0.5 rounded-md bg-amber-500 text-card text-[10px] font-semibold hover:bg-amber-600 transition flex items-center gap-1 cursor-pointer"
                        >
                          <ShieldAlert className="w-3 h-3" />
                          Approve
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => handleRunNow(j.name)}
                        disabled={isRunning || !j.approved}
                        title="Run now"
                        className="p-1 rounded-lg text-muted hover:text-ink hover:bg-paper transition cursor-pointer disabled:opacity-40"
                      >
                        {isRunning ? <Loader2 className="w-3.5 h-3.5 animate-spin text-azure" /> : <Play className="w-3.5 h-3.5" />}
                      </button>
                      <button
                        type="button"
                        onClick={() => handleToggleEnable(j)}
                        title={j.enabled ? 'Pause' : 'Resume'}
                        className="p-1 rounded-lg text-muted hover:text-ink hover:bg-paper transition cursor-pointer"
                      >
                        {j.enabled ? <Pause className="w-3.5 h-3.5" /> : <Play className="w-3.5 h-3.5 text-azure" />}
                      </button>
                      <button
                        type="button"
                        onClick={() => handleDelete(j.name)}
                        title="Delete job"
                        className="p-1 rounded-lg text-muted hover:text-red-600 hover:bg-paper transition cursor-pointer"
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </div>
                  </div>

                  {/* Tool/Prompt Details */}
                  <div className="text-[11px] text-muted flex items-center gap-1.5 font-mono">
                    <Terminal className="w-3 h-3 text-faint shrink-0" />
                    {j.kind === 'tool' ? (
                      <span className="truncate">
                        {j.tool} {j.args?.join(' ')}
                      </span>
                    ) : (
                      <span className="truncate line-clamp-1">{j.prompt}</span>
                    )}
                  </div>

                  {/* Schedule & Outcome Status */}
                  <div className="flex items-center justify-between text-[10px] font-mono text-faint pt-1 border-t border-line/50">
                    <div className="flex items-center gap-2">
                      <span>Every {j.everyMin}m</span>
                      <span>·</span>
                      {j.lastRunAt ? (
                        <span>
                          Last: {new Date(j.lastRunAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}
                        </span>
                      ) : (
                        <span>Never run</span>
                      )}
                    </div>

                    <div className="flex items-center gap-2">
                      {isRunning ? (
                        <span className="text-azure font-semibold flex items-center gap-1">
                          <Loader2 className="w-3 h-3 animate-spin" /> running…
                        </span>
                      ) : j.lastStatus === 'ok' ? (
                        <span className="text-emerald-600 flex items-center gap-1">
                          <CheckCircle2 className="w-3 h-3" /> ok
                        </span>
                      ) : j.lastStatus === 'error' ? (
                        <span className="text-red-600 flex items-center gap-1">
                          <AlertCircle className="w-3 h-3" /> error
                        </span>
                      ) : !j.approved ? (
                        <span className="text-amber-600">needs approval</span>
                      ) : (
                        <span>idle</span>
                      )}

                      <button
                        type="button"
                        onClick={() => setExpandedLog(isLogOpen ? null : j.name)}
                        className="text-muted hover:text-ink flex items-center gap-0.5 cursor-pointer"
                      >
                        <FileText className="w-3 h-3" />
                        {isLogOpen ? <ChevronDown className="w-3 h-3" /> : <ChevronRight className="w-3 h-3" />}
                      </button>
                    </div>
                  </div>
                </div>

                {/* Log Accordion */}
                {isLogOpen && (
                  <div className="p-3 bg-paper/70 border-t border-line text-[10px] font-mono text-ink/80 rounded-b-2xl max-h-48 overflow-y-auto space-y-1 whitespace-pre-wrap">
                    <div className="text-faint font-semibold mb-1 flex items-center justify-between">
                      <span>OUTPUT LOG (library/{j.outDir || j.name}):</span>
                      {onAsk && j.project && (
                        <button
                          type="button"
                          onClick={() => onAsk(`Check the output of job ${j.name} in project ${j.project} and summarize.`)}
                          className="text-azure hover:underline cursor-pointer"
                        >
                          Ask agent about this output →
                        </button>
                      )}
                    </div>
                    {j.lastOutput || 'No output recorded yet.'}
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
