'use client';

import React, { useEffect, useRef, useState } from 'react';
import { Loader2, Square, Archive, CornerDownLeft, Bot } from 'lucide-react';
import type { Session, SessionActions } from '../../canvas/CanvasDashboard';
import { useApi, input } from '../shared';

type Turn = { id: number; role: 'user' | 'agent' | 'error'; text: string; createdAt: string };

// One agent's conversation: its turns, live progress while working, and a box for more orders.
export default function SessionPanel({ id, live, logs, actions }: { id: string; live?: Session; logs: string[]; actions: SessionActions }) {
  // Refetch whenever the live session changes (new turn / status); History items load once.
  const { session, turns } = useApi<{ session?: Session; turns: Turn[] }>(`/api/sessions/${id}`, live?.updatedAt, { turns: [] });
  const s = live ?? session;
  const running = s?.status === 'running';
  const [order, setOrder] = useState('');
  const [error, setError] = useState<string | null>(null);
  const bottom = useRef<HTMLDivElement>(null);

  // Braces matter: scrollIntoView returns a Promise in newer browsers, and an effect may only return a cleanup fn.
  useEffect(() => {
    bottom.current?.scrollIntoView({ block: 'end' });
  }, [turns.length, logs.length]);

  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
    } catch (e: any) {
      setError(e.message);
    }
  };

  const statusColor = running ? 'text-apricot' : s?.status === 'error' ? 'text-red-700' : s?.status === 'closed' ? 'text-faint' : 'text-emerald-700';

  return (
    <>
      <div className="px-5 py-2 border-b border-line flex items-center gap-2 text-[11px] font-mono text-muted">
        <Bot className="w-3.5 h-3.5 text-azure" />
        <span>{s?.engine}</span>
        <span className={statusColor}>{s?.status === 'idle' ? 'done · waiting for orders' : s?.status}</span>
        <div className="ml-auto flex gap-1.5">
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

      <div className="flex-1 overflow-y-auto p-5 space-y-3 select-text">
        {turns.map((t) => (
          <div
            key={t.id}
            className={`p-3 rounded-xl border text-xs whitespace-pre-wrap ${
              t.role === 'user'
                ? 'ml-10 bg-azure-soft border-azure-line text-ink'
                : t.role === 'error'
                ? 'mr-6 bg-red-50 border-red-200 text-red-700'
                : 'mr-6 bg-card border-line text-ink'
            }`}
          >
            {t.text}
          </div>
        ))}
        {running && (
          <div className="mr-6 px-3 py-2 rounded-xl border border-line text-[10px] leading-4 font-mono text-faint max-h-32 overflow-y-auto">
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
        <div ref={bottom} />
      </div>

      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!order.trim()) return;
          const text = order.trim();
          setOrder('');
          act(() => actions.send(id, text));
        }}
        className="p-4 border-t border-line space-y-1.5"
      >
        <div className="flex gap-2">
          <input
            value={order}
            onChange={(e) => setOrder(e.target.value)}
            disabled={running}
            placeholder={running ? 'Working… stop it or wait to give more orders' : s?.status === 'closed' ? 'Reopen with a new order…' : 'Give more orders…'}
            className={input}
          />
          <button disabled={running || !order.trim()} className="px-3 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white">
            <CornerDownLeft className="w-4 h-4" />
          </button>
        </div>
        {error && <p className="text-[11px] text-red-700">{error}</p>}
      </form>
    </>
  );
}
