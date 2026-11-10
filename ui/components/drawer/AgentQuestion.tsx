'use client';

import React, { useState } from 'react';
import { Check, HelpCircle, ShieldQuestion, X } from 'lucide-react';
import { postJson } from './shared';

// An agent's open question (GET /api/approvals): a permission prompt, or AskUserQuestion with its questions.
export type Approval = { id: string; session: string; tool: string; input: Record<string, unknown> };

type Question = { question: string; header?: string; multiSelect?: boolean; options?: { label: string; description?: string }[] };

const answer = (id: string, body: { allow: boolean; answers?: Record<string, string>; message?: string }) =>
  postJson(`/api/approvals/${id}`, body);

// What the agent wants to do, in one line: the command, the file, or the raw input.
function summary(a: Approval) {
  const i = a.input;
  const v = i.command ?? i.file_path ?? i.path ?? i.url;
  return typeof v === 'string' ? v : JSON.stringify(i).slice(0, 300);
}

export default function AgentQuestion({ a }: { a: Approval }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [picked, setPicked] = useState<Record<string, string[]>>({});
  const [typed, setTyped] = useState<Record<string, string>>({});

  const send = (body: Parameters<typeof answer>[1]) => {
    setBusy(true);
    setError(null);
    answer(a.id, body).catch((e) => {
      setError(e.message);
      setBusy(false);
    });
  };

  const btn = 'cursor-pointer inline-flex items-center gap-1 px-2.5 py-1 rounded-lg border text-[11px] font-semibold transition disabled:opacity-50';

  if (a.tool === 'AskUserQuestion') {
    const questions = (Array.isArray(a.input.questions) ? a.input.questions : []) as Question[];
    // typed text wins over picked options ("Other")
    const answers = Object.fromEntries(questions.map((q) => [q.question, typed[q.question]?.trim() || (picked[q.question] ?? []).join(', ')]));
    const complete = questions.every((q) => answers[q.question]);
    const toggle = (q: Question, label: string) =>
      setPicked((p) => {
        const cur = p[q.question] ?? [];
        const next = q.multiSelect ? (cur.includes(label) ? cur.filter((l) => l !== label) : [...cur, label]) : [label];
        return { ...p, [q.question]: next };
      });
    return (
      <div className="mr-6 p-3 rounded-xl border border-azure-line bg-azure-soft/60 text-xs space-y-2.5">
        <div className="flex items-center gap-1.5 font-semibold text-azure">
          <HelpCircle className="w-3.5 h-3.5" /> The agent is asking you
        </div>
        {questions.map((q) => (
          <div key={q.question} className="space-y-1.5">
            <p className="text-ink font-medium">
              {q.header && <span className="text-[10px] font-mono uppercase text-muted mr-1.5">{q.header}</span>}
              {q.question}
            </p>
            <div className="space-y-1.5">
              {(q.options ?? []).map((o, idx) => {
                const on = (picked[q.question] ?? []).includes(o.label);
                const letter = String.fromCharCode(65 + idx);
                return (
                  <button
                    key={o.label}
                    type="button"
                    title={o.description}
                    onClick={() => {
                      if (!q.multiSelect && questions.length === 1 && !typed[q.question]?.trim()) {
                        send({ allow: true, answers: { [q.question]: o.label } });
                      } else {
                        toggle(q, o.label);
                      }
                    }}
                    className={`w-full text-left rounded-xl px-3 py-2 border text-xs transition flex items-baseline gap-2 cursor-pointer ${
                      on ? 'bg-azure text-white border-azure' : 'bg-card text-ink border-line hover:border-azure-line hover:bg-azure-soft/60'
                    }`}
                  >
                    <span className={`font-mono text-[11px] font-bold shrink-0 ${on ? 'text-white' : 'text-apricot'}`}>{letter}.</span>
                    <span className="leading-snug">{o.label}</span>
                  </button>
                );
              })}
            </div>
            <input
              value={typed[q.question] ?? ''}
              onChange={(e) => setTyped((t) => ({ ...t, [q.question]: e.target.value }))}
              placeholder="Or type your own answer"
              className="w-full bg-paper border border-line rounded-lg px-2 py-1 text-[11px] text-ink"
            />
          </div>
        ))}
        <div className="flex gap-1.5">
          <button type="button" disabled={busy || !complete} onClick={() => send({ allow: true, answers })} className={`${btn} bg-azure text-white border-azure`}>
            <Check className="w-3 h-3" /> Answer
          </button>
          <button type="button" disabled={busy} onClick={() => send({ allow: false, message: 'The user skipped the question; decide yourself or ask in your reply.' })} className={`${btn} bg-paper text-muted border-line`}>
            Skip
          </button>
        </div>
        {error && <p className="text-[10px] text-red-600">{error}</p>}
      </div>
    );
  }

  return (
    <div className="mr-6 p-3 rounded-xl border border-amber-300 dark:border-amber-800 bg-amber-50 dark:bg-amber-950/40 text-xs space-y-2">
      <div className="flex items-center gap-1.5 font-semibold text-amber-900 dark:text-amber-200">
        <ShieldQuestion className="w-3.5 h-3.5 text-amber-600 dark:text-amber-400" /> The agent wants to use {a.tool}
      </div>
      <pre className="whitespace-pre-wrap break-all font-mono text-[11px] text-ink bg-paper border border-line rounded-lg px-2 py-1.5 max-h-40 overflow-y-auto">{summary(a)}</pre>
      <div className="flex gap-1.5">
        <button type="button" disabled={busy} onClick={() => send({ allow: true })} className={`${btn} bg-emerald-600 text-white border-emerald-600`}>
          <Check className="w-3 h-3" /> Allow
        </button>
        <button type="button" disabled={busy} onClick={() => send({ allow: false })} className={`${btn} bg-paper text-red-700 dark:text-red-400 border-red-200 dark:border-red-900`}>
          <X className="w-3 h-3" /> Deny
        </button>
      </div>
      {error && <p className="text-[10px] text-red-600">{error}</p>}
    </div>
  );
}
