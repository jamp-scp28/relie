'use client';

import React, { useState } from 'react';
import { studyAct } from '../../study/StudyCard';
import { useApi, input } from '../shared';

type Subject = { name: string; cards: number; new: number; due: number; learned: number; newToday: number; newPerDay: number; pending: string[]; ready: number };

// Learn: one row per library/Learn/<Subject>. Sources without cards are pending: Ingest hires an agent (skills/study-cards).
export default function LearnPanel({ version, onAsk }: { version: unknown; onAsk: (prompt: string) => Promise<unknown> }) {
  const { subjects, problems } = useApi<{ subjects: Subject[]; problems: string[] }>('/api/learn', version, { subjects: [], problems: [] });
  const [want, setWant] = useState('');
  const [error, setError] = useState<string | null>(null);
  const fail = (e: Error) => setError(e.message);

  return (
    <div className="space-y-4">
      <p className="text-xs text-muted leading-relaxed">
        Drop material into <code>library/Learn/&lt;Subject&gt;/sources/</code> (or ask below) and ingest it: an agent turns each source into
        cards. Pauses and <code>/study</code> show a few cards at a time; what you know well comes back less often.
      </p>
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (!want.trim()) return;
          onAsk(`Make study material following skills/study-cards: ${want.trim()}`).catch(fail);
          setWant('');
        }}
      >
        <input value={want} onChange={(e) => setWant(e.target.value)} placeholder="Teach me… (e.g. Italian A1 greetings, git rebase)" className={input} />
        <button className="shrink-0 text-xs font-semibold rounded-xl px-3 bg-sun hover:bg-sun/85 text-ink">Create</button>
      </form>
      {error && <p className="text-[11px] text-red-700">{error}</p>}
      {problems.map((p) => (
        <p key={p} className="text-[11px] text-red-700">⚠ {p}</p>
      ))}
      <ul className="space-y-2">
        {subjects.map((s) => (
          <li key={s.name} className="rounded-xl border border-line bg-card px-3 py-2.5 space-y-1.5">
            <div className="flex items-center gap-2">
              <span className="text-sm font-semibold text-ink">{s.name}</span>
              <span className="text-[11px] text-muted">
                {s.cards} cards · {s.learned} learned · {s.due} due · {s.new} unseen ({s.newToday}/{s.newPerDay} new today)
              </span>
              <button
                disabled={!s.ready}
                onClick={() => studyAct('start', { subject: s.name }).catch(fail)}
                title={s.ready ? `${s.ready} cards ready` : 'Nothing due; new cards for today are done'}
                className="ml-auto shrink-0 text-[11px] font-semibold rounded-full px-2.5 py-0.5 bg-sun hover:bg-sun/85 disabled:opacity-40 text-ink"
              >
                Study {s.ready || ''}
              </button>
            </div>
            {s.pending.length > 0 && (
              <div className="flex items-center gap-2">
                <span className="text-[10px] font-semibold px-1 rounded bg-apricot-soft text-apricot border border-apricot-line" title={s.pending.join('\n')}>
                  {s.pending.length} not ingested
                </span>
                <button
                  onClick={() =>
                    onAsk(`Ingest library/Learn/${s.name} following skills/study-cards: make cards for ${s.pending.join(', ')}.`).catch(fail)
                  }
                  className="text-[11px] text-apricot hover:underline"
                >
                  Ingest
                </button>
              </div>
            )}
          </li>
        ))}
        {!subjects.length && <p className="text-xs text-faint">No subjects yet.</p>}
      </ul>
    </div>
  );
}
