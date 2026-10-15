'use client';

import React, { useState } from 'react';
import type { Session } from '../../canvas/CanvasDashboard';
import { useApi, input } from '../shared';

export default function HistoryPanel({ version, onOpen }: { version: unknown; onOpen: (id: string) => void }) {
  const [q, setQ] = useState('');
  const { sessions } = useApi<{ sessions: Session[] }>(`/api/sessions?status=closed&q=${encodeURIComponent(q)}`, version, { sessions: [] });

  return (
    <div className="space-y-4">
      <input value={q} onChange={(e) => setQ(e.target.value)} placeholder="Search closed agents…" className={input} />
      <ul className="space-y-2">
        {sessions.map((s) => (
          <li key={s.id}>
            <button onClick={() => onOpen(s.id)} className="w-full text-left p-3 bg-card border border-line hover:border-azure-line rounded-xl">
              <p className="text-xs text-ink line-clamp-2">{s.title}</p>
              <p className="text-[10px] text-faint font-mono mt-1 flex items-center gap-1.5 flex-wrap">
                {s.project && (
                  <span className="text-[9px] px-1 rounded bg-azure-soft text-azure border border-azure-line">
                    {s.project}
                  </span>
                )}
                <span>{s.engine} · {new Date(s.updatedAt).toLocaleString()}</span>
              </p>

            </button>
          </li>
        ))}
        {sessions.length === 0 && <p className="text-xs text-faint">Nothing closed yet.</p>}
      </ul>
    </div>
  );
}
