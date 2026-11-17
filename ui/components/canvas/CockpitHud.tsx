'use client';

// Corner telemetry for the Cockpit: sheer HUD cards around the radar (engine usage limits, fleet, next deadlines).
// Read-only; the only action is re-reading agy's quota.
import React, { useCallback, useEffect, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import type { Session } from './nodes/DeskNode';
import { dueLabel, sortTasks, today, type Task } from '@/lib/priorities';

type LimitPool = {
  pool: string;
  window: string;
  remaining: number | null;
  status: string;
  resetsAt: string | null;
  models: string[];
  blocked: boolean;
  updatedAt: string | null;
};

type EngineLimits = {
  model: string | null;
  blocked: unknown | null;
  checkedAt: string | null;
  pools: LimitPool[];
};

type LimitsResponse = { engines: Record<string, EngineLimits> };

type HudGoal = { status: string; kind?: 'goal' | 'group' };

const LIMITS_POLL_MS = 60_000;

function untilLabel(iso: string | null, now: number): string | null {
  if (!iso) return null;
  const ms = new Date(iso).getTime() - now;
  if (!Number.isFinite(ms)) return null;
  if (ms <= 0) return 'refilling';
  const m = Math.round(ms / 60_000);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 48) return `${h}h ${m % 60}m`;
  return `${Math.round(h / 24)}d`;
}

function agoLabel(iso: string | null, now: number): string {
  if (!iso) return 'never';
  const m = Math.round((now - new Date(iso).getTime()) / 60_000);
  if (!Number.isFinite(m)) return 'never';
  if (m < 1) return 'just now';
  if (m < 60) return `${m}m ago`;
  const h = Math.round(m / 60);
  return h < 48 ? `${h}h ago` : `${Math.round(h / 24)}d ago`;
}

const POOL_NAME: Record<string, string> = { all: 'All models', opus: 'Opus', sonnet: 'Sonnet', overage: 'Extra usage' };
const WINDOW_NAME: Record<string, string> = { '5h': '5H', weekly: 'WEEK', monthly: 'MONTH', credits: 'CREDITS' };

function tone(p: LimitPool): { bar: string; text: string } {
  if (p.blocked || p.status === 'exhausted' || p.status === 'rejected') return { bar: '#F87171', text: 'text-[#FCA5A5]' };
  if (p.status === 'warning' || p.status === 'overage' || (p.remaining != null && p.remaining < 0.25))
    return { bar: '#FB923C', text: 'text-[#FDBA74]' };
  return { bar: '#7DD3FC', text: 'text-white/80' };
}

function HudCard({
  label,
  code,
  className,
  children,
  ...rest
}: {
  label: string;
  code: string;
  className: string;
  children: React.ReactNode;
} & React.HTMLAttributes<HTMLElement>) {
  return (
    <section
      {...rest}
      className={`cockpit-hud-card absolute z-10 w-[248px] px-3.5 py-3 pointer-events-auto ${className}`}
    >
      <header className="flex items-center justify-between mb-2.5 text-[9.5px] font-mono uppercase tracking-[0.22em]">
        <span className="text-white/70">{label}</span>
        <span className="text-white/30">{code}</span>
      </header>
      {children}
    </section>
  );
}

function PoolRow({ p, now }: { p: LimitPool; now: number }) {
  const t = tone(p);
  const left = p.remaining != null ? Math.max(0, Math.min(1, p.remaining)) : null;
  const reset = untilLabel(p.resetsAt, now);
  const name = POOL_NAME[p.pool] ?? p.pool;
  return (
    <li className="space-y-1" title={p.models.length ? p.models.join(', ') : undefined}>
      <div className="flex items-baseline justify-between gap-2 text-[10.5px] font-mono">
        <span className="truncate text-white/75">
          {name} <span className="text-white/35">· {WINDOW_NAME[p.window] ?? p.window.toUpperCase()}</span>
        </span>
        <span className={`shrink-0 tabular-nums ${t.text}`}>
          {left != null ? `${Math.round(left * 100)}%` : p.blocked ? 'HELD' : p.status.toUpperCase()}
        </span>
      </div>
      <div className="h-[3px] rounded-full bg-white/[0.07] overflow-hidden">
        <div
          className="h-full rounded-full"
          style={{ width: `${left != null ? left * 100 : p.blocked ? 0 : 100}%`, background: t.bar, opacity: left != null ? 0.85 : 0.25 }}
        />
      </div>
      {reset && <div className="text-[9.5px] font-mono text-white/35">resets in {reset}</div>}
    </li>
  );
}

function EngineCard({
  engine,
  data,
  now,
  className,
  onRefresh,
  refreshing,
}: {
  engine: 'claude' | 'agy';
  data: EngineLimits | undefined;
  now: number;
  className: string;
  onRefresh?: () => void;
  refreshing?: boolean;
}) {
  const pools = [...(data?.pools ?? [])].sort((a, b) => (a.remaining ?? 2) - (b.remaining ?? 2)).slice(0, 4);
  const held = !!data?.blocked;
  // Compact by default (one line of percentages); the full pool list, resets and footer only on hover/focus.
  const [open, setOpen] = useState(false);
  return (
    <HudCard
      label={`${engine} · limits`}
      code={engine === 'claude' ? 'ENG-01' : 'ENG-02'}
      className={className}
      tabIndex={0}
      onMouseEnter={() => setOpen(true)}
      onMouseLeave={() => setOpen(false)}
      onFocus={() => setOpen(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOpen(false);
      }}
    >
      <div className={`flex items-baseline justify-between ${open ? 'mb-2.5' : 'mb-1.5'}`}>
        <span className="text-[13px] font-semibold text-white/90 truncate">{data?.model ?? 'Default model'}</span>
        <span
          className={`text-[9.5px] font-mono uppercase tracking-wider ${held ? 'text-[#FCA5A5]' : 'text-emerald-300/80'}`}
        >
          {held ? '● held' : '● go'}
        </span>
      </div>
      {!open ? (
        pools.length > 0 ? (
          <div className="flex flex-wrap gap-x-3 gap-y-0.5 text-[10px] font-mono">
            {pools.map((p) => {
              const left = p.remaining != null ? Math.max(0, Math.min(1, p.remaining)) : null;
              return (
                <span key={`${p.pool}-${p.window}`} className="whitespace-nowrap">
                  <span className="text-white/35">{WINDOW_NAME[p.window] ?? p.window.toUpperCase()}</span>{' '}
                  <span className={`tabular-nums ${tone(p).text}`}>
                    {left != null ? `${Math.round(left * 100)}%` : p.blocked ? 'HELD' : p.status.toUpperCase()}
                  </span>
                </span>
              );
            })}
          </div>
        ) : (
          <p className="text-[10px] font-mono text-white/35">no reading yet</p>
        )
      ) : pools.length > 0 ? (
        <ul className="space-y-2.5">
          {pools.map((p) => (
            <PoolRow key={`${p.pool}-${p.window}`} p={p} now={now} />
          ))}
        </ul>
      ) : (
        <p className="text-[10.5px] text-white/40 leading-snug">
          {engine === 'claude' ? 'No reading yet. It shows up after the next claude turn.' : 'Quota not read yet.'}
        </p>
      )}
      {open && (
      <footer className="mt-2.5 pt-2 border-t border-white/[0.06] flex items-center justify-between text-[9.5px] font-mono text-white/35">
        <span>checked {agoLabel(data?.checkedAt ?? null, now)}</span>
        {onRefresh && (
          <button
            type="button"
            onClick={onRefresh}
            disabled={refreshing}
            className="inline-flex items-center gap-1 hover:text-white/80 disabled:opacity-50"
            title="Read agy's quota now"
          >
            <RefreshCw className={`w-3 h-3 ${refreshing ? 'animate-spin' : ''}`} />
            read
          </button>
        )}
      </footer>
      )}
    </HudCard>
  );
}

function Stat({ value, label, accent }: { value: number; label: string; accent?: string }) {
  return (
    <div>
      <div className={`text-[22px] leading-none font-light tabular-nums ${accent ?? 'text-white/90'}`}>{value}</div>
      <div className="mt-1 text-[9px] font-mono uppercase tracking-[0.16em] text-white/40">{label}</div>
    </div>
  );
}

function FleetCard({
  running,
  needsYou,
  liveCount,
  activeGoals,
  doneGoals,
  errored,
  className,
}: {
  running: number;
  needsYou: number;
  liveCount: number;
  activeGoals: number;
  doneGoals: number;
  errored: number;
  className: string;
}) {
  const [open, setOpen] = useState(false);
  const idle = Math.max(0, liveCount - running - errored);

  return (
    <HudCard
      label="Fleet"
      code="FLT-03"
      className={className}
      tabIndex={0}
      onMouseEnter={() => setOpen(true)}
      onMouseLeave={() => setOpen(false)}
      onFocus={() => setOpen(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOpen(false);
      }}
    >
      <div className={`flex items-baseline justify-between ${open ? 'mb-2.5' : 'mb-1.5'}`}>
        <span className="text-[13px] font-semibold text-white/90 truncate">
          {running > 0
            ? `${running} working`
            : liveCount > 0
            ? `${liveCount} session${liveCount === 1 ? '' : 's'}`
            : 'Fleet idle'}
        </span>
        <span
          className={`text-[9.5px] font-mono uppercase tracking-wider ${
            needsYou > 0 ? 'text-[#FDBA74]' : errored > 0 ? 'text-[#FCA5A5]' : 'text-emerald-300/80'
          }`}
        >
          {needsYou > 0 ? '● alert' : errored > 0 ? '● err' : '● go'}
        </span>
      </div>

      {!open ? (
        <div className="flex flex-wrap gap-x-3 gap-y-0.5 text-[10px] font-mono">
          <span>
            <span className="text-white/35">WORK</span>{' '}
            <span className={`tabular-nums ${running ? 'text-[#7DD3FC]' : 'text-white/80'}`}>{running}</span>
          </span>
          <span>
            <span className="text-white/35">NEED</span>{' '}
            <span className={`tabular-nums ${needsYou ? 'text-[#FDBA74]' : 'text-white/80'}`}>{needsYou}</span>
          </span>
          <span>
            <span className="text-white/35">IDLE</span>{' '}
            <span className="tabular-nums text-white/80">{idle}</span>
          </span>
          <span>
            <span className="text-white/35">GOALS</span>{' '}
            <span className="tabular-nums text-white/80">{activeGoals}</span>
          </span>
          <span>
            <span className="text-white/35">DONE</span>{' '}
            <span className="tabular-nums text-emerald-300/90">{doneGoals}</span>
          </span>
          {errored > 0 && (
            <span>
              <span className="text-white/35">ERR</span>{' '}
              <span className="tabular-nums text-[#FCA5A5]">{errored}</span>
            </span>
          )}
        </div>
      ) : (
        <div className="space-y-3 pt-2 border-t border-white/[0.06]">
          <div className="grid grid-cols-3 gap-2">
            <Stat value={running} label="Working" accent="text-[#7DD3FC]" />
            <Stat value={needsYou} label="Need you" accent={needsYou ? 'text-[#FDBA74]' : undefined} />
            <Stat value={idle} label="Idle" />
          </div>
          <div className="pt-2.5 border-t border-white/[0.06] grid grid-cols-3 gap-2">
            <Stat value={activeGoals} label="Goals" />
            <Stat value={doneGoals} label="Done" accent="text-emerald-300/90" />
            <Stat value={errored} label="Errors" accent={errored ? 'text-[#FCA5A5]' : undefined} />
          </div>
        </div>
      )}
    </HudCard>
  );
}

export default function CockpitHud({
  version,
  sessions,
  goals,
  tasks,
  needsYou,
}: {
  version: number;
  sessions: Session[];
  goals: HudGoal[];
  tasks: Task[];
  needsYou: number;
}) {
  const [limits, setLimits] = useState<LimitsResponse | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [now, setNow] = useState(() => Date.now());

  const load = useCallback(() => {
    fetch('/api/limits')
      .then((r) => (r.ok ? r.json() : null))
      .then((j: LimitsResponse | null) => j && setLimits(j))
      .catch(() => {});
  }, []);

  useEffect(() => {
    load();
  }, [load, version]);

  useEffect(() => {
    const id = setInterval(() => {
      setNow(Date.now());
      load();
    }, LIMITS_POLL_MS);
    return () => clearInterval(id);
  }, [load]);

  const refreshAgy = async () => {
    setRefreshing(true);
    try {
      const r = await fetch('/api/limits/refresh', { method: 'POST' });
      if (r.ok) setLimits(await r.json());
    } catch {
      /* keep the last reading */
    } finally {
      setRefreshing(false);
      setNow(Date.now());
    }
  };

  const live = sessions.filter((s) => s.status !== 'closed');
  const running = live.filter((s) => s.status === 'running').length;
  const errored = live.filter((s) => s.status === 'error').length;
  const realGoals = goals.filter((g) => g.kind !== 'group');
  const activeGoals = realGoals.filter((g) => g.status !== 'done' && g.status !== 'dropped').length;
  const doneGoals = realGoals.filter((g) => g.status === 'done').length;

  const nowDate = today();
  const upcoming = sortTasks(
    tasks.filter((t) => !t.doneAt && !t.archived && t.due),
    nowDate,
  ).slice(0, 4);

  return (
    <div className="hidden lg:block absolute inset-0 pointer-events-none" aria-label="Cockpit telemetry">
      <EngineCard engine="claude" data={limits?.engines.claude} now={now} className="top-16 left-16" />
      <EngineCard
        engine="agy"
        data={limits?.engines.agy}
        now={now}
        className="bottom-5 left-16"
        onRefresh={refreshAgy}
        refreshing={refreshing}
      />

      {/* Right column: fleet on top, deadlines stacked under it (the bottom-right corner belongs to the voice face). */}
      <div className="absolute top-16 right-5 z-10 flex flex-col gap-3 pointer-events-none">
      <FleetCard
        running={running}
        needsYou={needsYou}
        liveCount={live.length}
        activeGoals={activeGoals}
        doneGoals={doneGoals}
        errored={errored}
        className="relative!"
      />

      <HudCard label="Next deadlines" code="T-MINUS" className="relative!">
        {upcoming.length > 0 ? (
          <ul className="space-y-2">
            {upcoming.map((t) => {
              const lbl = dueLabel(t.due, nowDate, t.dueTime);
              const toneCls =
                lbl?.tone === 'overdue' ? 'text-[#FCA5A5]' : lbl?.tone === 'soon' ? 'text-[#FDBA74]' : 'text-white/45';
              return (
                <li key={t.id} className="flex items-baseline justify-between gap-3">
                  <span className="truncate text-[11px] text-white/80" title={t.title}>
                    {t.title}
                  </span>
                  <span className={`shrink-0 text-[9.5px] font-mono uppercase ${toneCls}`}>{lbl?.text}</span>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="text-[10.5px] text-white/40">Nothing with a date. Clear skies.</p>
        )}
      </HudCard>
      </div>
    </div>
  );
}
