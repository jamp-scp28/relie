'use client';

import React from 'react';
import { useUnseen, markSeen } from '@/lib/unseen';
import type { Session } from './nodes/DeskNode';

export type SessionMark = 'running' | 'finished' | 'failed' | 'viewed';

/** running → finished/failed (turn ended, not opened yet) → viewed (opened, or idle from before). */
export function sessionMark(s: Session, unseen: Record<string, string>): SessionMark {
  if (s.status === 'running') return 'running';
  if (s.status === 'error') return 'failed';
  if (s.id in unseen) return 'finished';
  return 'viewed';
}

/** How many of a goal's sessions finished without you looking, per goal id. */
export function unseenByGoal(sessions: Record<string, Session>, unseen: Record<string, string>): Record<number, number> {
  const out: Record<number, number> = {};
  for (const s of Object.values(sessions)) {
    if (s.goalId != null && s.status !== 'running' && s.id in unseen) out[s.goalId] = (out[s.goalId] ?? 0) + 1;
  }
  return out;
}

const MARK: Record<SessionMark, { label: string; dot: string; text: string; row: string }> = {
  running: { label: 'running', dot: 'bg-sky-400 animate-pulse', text: 'text-sky-300', row: 'border-sky-400/25' },
  finished: {
    label: 'just finished',
    dot: 'bg-emerald-400 shadow-[0_0_10px_rgba(52,211,153,0.9)] animate-pulse',
    text: 'text-emerald-300',
    row: 'border-emerald-400/45 bg-emerald-500/[0.08] shadow-[0_0_18px_rgba(52,211,153,0.18)]',
  },
  failed: {
    label: 'failed',
    dot: 'bg-rose-400 shadow-[0_0_10px_rgba(251,113,133,0.9)] animate-pulse',
    text: 'text-rose-300',
    row: 'border-rose-400/45 bg-rose-500/[0.08]',
  },
  viewed: { label: 'viewed', dot: 'bg-white/25', text: 'text-white/45', row: 'border-white/10' },
};

const ORDER: Record<SessionMark, number> = { finished: 0, failed: 0, running: 1, viewed: 2 };

/** Open sessions sorted newest news first; clicking one opens it (which marks it viewed). */
export function SessionList({
  sessions,
  label = 'Sessions',
  onOpen,
}: {
  sessions: Session[];
  label?: string;
  onOpen: (id: string) => void;
}) {
  const unseen = useUnseen();
  const list = sessions
    .filter((s) => s.status !== 'closed')
    .map((s) => ({ s, mark: sessionMark(s, unseen) }))
    .sort(
      (a, b) =>
        ORDER[a.mark] - ORDER[b.mark] || (b.s.updatedAt || b.s.createdAt).localeCompare(a.s.updatedAt || a.s.createdAt)
    );
  if (list.length === 0) return null;

  return (
    <div className="space-y-1">
      <div className="text-[9.5px] font-mono uppercase tracking-wider text-white/55">
        {label} ({list.length})
      </div>
      {list.map(({ s, mark }) => {
        const m = MARK[mark];
        return (
          <button
            key={s.id}
            type="button"
            onClick={() => {
              markSeen(s.id);
              onOpen(s.id);
            }}
            title={s.last ?? s.title}
            className={`w-full text-left rounded-xl border px-2.5 py-1.5 flex items-center gap-2 hover:bg-white/[0.07] transition cursor-pointer ${m.row}`}
          >
            <span className={`w-2 h-2 rounded-full shrink-0 ${m.dot}`} />
            <span className="flex-1 min-w-0 text-[11px] text-white/90 truncate">{s.title}</span>
            <span className={`text-[9px] font-mono uppercase shrink-0 ${m.text}`}>{m.label}</span>
            <span className="text-[9px] font-mono text-white/35 shrink-0">
              {new Date(s.updatedAt || s.createdAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** The goal's open sessions, newest news first; clicking one opens it (which marks it viewed). */
export function GoalSessions({
  goalId,
  sessions,
  onOpen,
}: {
  goalId: number;
  sessions: Record<string, Session>;
  onOpen: (id: string) => void;
}) {
  const list = Object.values(sessions).filter((s) => s.goalId === goalId);
  return <SessionList sessions={list} onOpen={onOpen} />;
}
