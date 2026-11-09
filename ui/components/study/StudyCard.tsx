'use client';

import React, { useState } from 'react';
import { BookOpen, X } from 'lucide-react';

/** GET /api/study and the "study" event: the session in progress (Telegram and the UI drive the same one). */
export type Study = {
  active: boolean;
  finished?: boolean;
  subject?: string;
  via?: string;
  left?: number;
  done?: number;
  again?: number;
  revealed?: boolean;
  card?: { id: string; kind: 'recall' | 'cloze'; prompt: string; answer?: string; note?: string; fresh: boolean } | null;
  feedback?: { typed: string; correct?: boolean; answer?: string } | null;
};

export const studyAct = async (action: string, body: object = {}) => {
  const res = await fetch(`/api/study/${action}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (!res.ok) throw new Error(await res.text());
};

const GRADES = [
  { g: 1, label: 'Again', cls: 'border-red-200 bg-red-50 hover:bg-red-100' },
  { g: 2, label: 'Hard', cls: 'border-apricot-line bg-apricot-soft hover:brightness-95' },
  { g: 3, label: 'Good', cls: 'border-ok-line bg-ok-soft hover:brightness-95' },
  { g: 4, label: 'Easy', cls: 'border-azure-line bg-azure-soft hover:brightness-95' },
];

// One card at a time: type the answer (cloze is checked, recall shows it next to yours) or reveal, then grade.
export default function StudyCard({ study, onClose }: { study: Study; onClose: () => void }) {
  const [typed, setTyped] = useState('');
  const [error, setError] = useState<string | null>(null);
  const run = (action: string, body: object = {}) => {
    setError(null);
    studyAct(action, body).then(() => setTyped('')).catch((e) => setError(e.message));
  };

  const fb = study.feedback;
  const feedback = fb && (
    <p className={`text-[11px] ${fb.correct === true ? 'text-emerald-700' : fb.correct === false ? 'text-red-700' : 'text-muted'}`}>
      {fb.correct === true ? '✅ Correct' : fb.correct === false ? `❌ You wrote "${fb.typed}"; it's: ${fb.answer}` : `✍️ You wrote: ${fb.typed}`}
    </p>
  );

  let body: React.ReactNode;
  if (!study.active) {
    body = (
      <>
        {feedback}
        <p className="text-sm text-ink">
          📚 {study.subject} done: <b>{study.done}</b> cards{study.again ? `, ${study.again} to see again soon` : ''}.
        </p>
        <button onClick={onClose} className="self-end text-xs font-semibold rounded-full px-3 py-1 bg-sun hover:bg-sun/85 text-ink">
          Close
        </button>
      </>
    );
  } else {
    const card = study.card!;
    const total = (study.done ?? 0) + (study.left ?? 0);
    body = (
      <>
        {feedback}
        <div className="flex items-center gap-2 text-[11px] text-muted">
          <BookOpen className="w-3.5 h-3.5 text-azure" />
          <span className="font-semibold text-ink">{study.subject}</span>
          <span>
            card {(study.done ?? 0) + 1}/{total}
          </span>
          {card.fresh && <span className="px-1 rounded bg-apricot-soft text-apricot border border-apricot-line">new</span>}
          <button onClick={() => run('stop')} title="End the session" className="ml-auto text-muted hover:text-ink">
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
        <p className="text-base text-ink whitespace-pre-wrap leading-snug">{card.prompt}</p>
        {study.revealed ? (
          <>
            <p className="text-base font-semibold text-azure whitespace-pre-wrap">→ {card.answer}</p>
            {card.note && <p className="text-xs text-muted whitespace-pre-wrap">💡 {card.note}</p>}
            <div className="grid grid-cols-4 gap-1.5">
              {GRADES.map(({ g, label, cls }) => (
                <button key={g} onClick={() => run('grade', { grade: g })} className={`text-xs font-semibold text-ink rounded-lg border py-1.5 ${cls}`}>
                  {label}
                </button>
              ))}
            </div>
          </>
        ) : (
          <form
            className="flex gap-1.5"
            onSubmit={(e) => {
              e.preventDefault();
              if (typed.trim()) run('answer', { text: typed });
            }}
          >
            <input
              autoFocus
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
              placeholder={card.kind === 'cloze' ? 'Type the missing words…' : 'Your answer (optional)…'}
              className="flex-1 bg-paper border border-line rounded-lg px-2.5 py-1.5 text-sm text-ink placeholder-faint focus:outline-none focus:border-azure"
            />
            <button type="button" onClick={() => run('reveal')} className="text-xs font-semibold rounded-lg px-3 border border-line bg-card hover:bg-paper text-ink">
              Show answer
            </button>
          </form>
        )}
      </>
    );
  }

  return (
    <div className="w-[420px] max-w-[calc(100vw-32px)] flex flex-col gap-2 rounded-2xl border border-azure-line bg-card p-4 shadow-[0_12px_32px_-14px_color-mix(in_srgb,var(--color-shadow)_50%,transparent)] animate-pop">
      {body}
      {error && <p className="text-[11px] text-red-700">{error}</p>}
    </div>
  );
}
