'use client';

import React, { useEffect, useMemo, useState } from 'react';
import { Flag, Plus, Bot, Check, X, CalendarDays, Clock } from 'lucide-react';
import { dueLabel, sortTasks, today, type Task, type DueTone } from '@/lib/priorities';
import type { Session } from './DeskNode';
import { askNotifyPermission } from '@/lib/notify';

type Data = {
  version: number; // bumped by the canvas on every "tasks" SSE event
  sessions: Record<string, Session>;
  hire: (prompt: string) => Promise<string>; // starts an agent, returns its session id
  openSession: (id: string) => void;
};

const PRIORITY = {
  1: { label: 'High', bar: 'bg-sun', chip: 'bg-apricot-soft text-apricot border-apricot-line' },
  2: { label: 'Med', bar: 'bg-azure-line', chip: 'bg-azure-soft text-azure border-azure-line' },
  3: { label: 'Low', bar: 'bg-line', chip: 'bg-paper text-muted border-line' },
} as const;

const DUE_TONE: Record<DueTone, string> = {
  overdue: 'bg-red-100 text-red-700 border-red-200',
  soon: 'bg-apricot-soft text-apricot border-apricot-line',
  week: 'bg-azure-soft text-azure border-azure-line',
  later: 'bg-paper text-muted border-line',
};

async function call(method: string, url: string, body?: object) {
  const res = await fetch(url, {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
}

// Floating board of what's pending: the top task shows; hovering (or focusing) slides open the rest and the add form.
export default function PriorityNode({ data }: { data: Data }) {
  const [tasks, setTasks] = useState<Task[]>([]);
  const [title, setTitle] = useState('');
  const [due, setDue] = useState('');
  const [dueTime, setDueTime] = useState('');
  const [priority, setPriority] = useState<1 | 2 | 3>(2);
  const [showDone, setShowDone] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    fetch('/api/tasks')
      .then((r) => r.json())
      .then((d) => setTasks(d.tasks ?? []))
      .catch(() => {});
  }, [data.version]);

  const now = today();
  const sorted = useMemo(() => sortTasks(tasks, now), [tasks, now]);
  const pending = sorted.filter((t) => !t.doneAt);
  const done = sorted.filter((t) => t.doneAt);
  const overdue = pending.filter((t) => t.due && t.due < now).length;

  // Every change refetches via the server's "tasks" event; errors show inline.
  const run = (p: Promise<unknown>) => {
    setError(null);
    p.catch((e) => setError(e.message));
  };

  const add = (e: React.FormEvent) => {
    e.preventDefault();
    if (!title.trim()) return;
    if (dueTime) askNotifyPermission(); // so the reminder can pop up
    // A time needs a day; picking only a time means today.
    const day = due || (dueTime ? today() : '');
    run(call('POST', '/api/tasks', { title: title.trim(), due: day || null, dueTime: dueTime || null, priority }));
    setTitle('');
    setDue('');
    setDueTime('');
  };

  const handToAgent = (t: Task) =>
    run(
      data
        .hire(`Work on this pending priority: "${t.title}"${t.due ? ` (due ${t.due})` : ''}. Use the workspace skills if they help.`)
        .then((sessionId) => call('PATCH', `/api/tasks/${t.id}`, { sessionId }))
    );

  const [top, ...rest] = pending;
  const row = (t: Task) => <Row key={t.id} t={t} now={now} data={data} onRun={run} onHand={handToAgent} />;

  return (
    <div className="group w-[280px] rounded-2xl bg-card/95 backdrop-blur border border-line shadow-[0_8px_24px_-14px_rgba(58,50,39,0.45)] transition-shadow duration-300 hover:shadow-[0_16px_36px_-16px_rgba(58,50,39,0.55)]">
      <div className="flex items-center gap-2 px-4 pt-3 pb-1.5">
        <Flag className="w-4 h-4 text-apricot" />
        <h3 className="text-sm font-bold text-ink">Priorities</h3>
        <span className="text-[11px] font-mono text-muted">{pending.length} pending</span>
        {overdue > 0 && (
          <span className="ml-auto text-[10px] font-semibold px-1.5 py-0.5 rounded-full bg-red-100 text-red-700 border border-red-200">
            {overdue} overdue
          </span>
        )}
      </div>

      <ul className="px-2 pb-1.5">
        {top ? row(top) : <li className="px-2 py-1.5 text-[11px] text-faint">Nothing pending. Hover to add what matters.</li>}
      </ul>
      {error && <p className="px-4 pb-1 text-[11px] text-red-700">{error}</p>}

      {/* grid rows 0fr → 1fr animates to the content's real height */}
      <div className="grid grid-rows-[0fr] group-hover:grid-rows-[1fr] group-focus-within:grid-rows-[1fr] transition-[grid-template-rows] duration-300 ease-out">
        <div className="min-h-0 overflow-hidden opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity duration-300">
          {(rest.length > 0 || showDone) && (
            <ul className="max-h-[320px] overflow-y-auto px-2 pb-2 space-y-1 border-t border-line/60 pt-1.5">
              {rest.map(row)}
              {showDone && done.map(row)}
            </ul>
          )}

          <form onSubmit={add} className="mx-3 mb-2 flex items-center gap-1.5 rounded-xl bg-paper/60 border border-line px-2 py-1.5">
            <input
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              placeholder="Add something important…"
              className="flex-1 min-w-0 bg-transparent text-xs text-ink placeholder-faint focus:outline-none"
            />
            <label className="relative flex items-center text-muted hover:text-azure cursor-pointer" title={due ? `Due ${due}` : 'Due date'}>
              <CalendarDays className={`w-3.5 h-3.5 ${due ? 'text-azure' : ''}`} />
              <input type="date" value={due} onChange={(e) => setDue(e.target.value)} className="absolute inset-0 opacity-0 cursor-pointer" />
            </label>
            <label className="relative flex items-center text-muted hover:text-azure cursor-pointer" title={dueTime ? `Remind at ${dueTime}` : 'Reminder time'}>
              <Clock className={`w-3.5 h-3.5 ${dueTime ? 'text-azure' : ''}`} />
              <input type="time" value={dueTime} onChange={(e) => setDueTime(e.target.value)} className="absolute inset-0 opacity-0 cursor-pointer" />
            </label>
            {(due || dueTime) && (
              <span className="text-[10px] font-mono text-azure whitespace-nowrap">
                {due && due.slice(5)}
                {dueTime && ` ${dueTime}`}
              </span>
            )}
            <button
              type="button"
              onClick={() => setPriority(((priority % 3) + 1) as 1 | 2 | 3)}
              title="Priority (click to change)"
              className={`text-[10px] font-semibold px-1.5 py-0.5 rounded-md border ${PRIORITY[priority].chip}`}
            >
              {PRIORITY[priority].label}
            </button>
            <button disabled={!title.trim()} className="w-6 h-6 rounded-lg bg-sun text-ink flex items-center justify-center disabled:opacity-40" title="Add">
              <Plus className="w-3.5 h-3.5" />
            </button>
          </form>

          {done.length > 0 && (
            <button onClick={() => setShowDone(!showDone)} className="w-full px-4 py-2 border-t border-line text-[11px] text-muted hover:text-azure text-left">
              {showDone ? 'Hide' : 'Show'} {done.length} done
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

function Row({
  t,
  now,
  data,
  onRun,
  onHand,
}: {
  t: Task;
  now: string;
  data: Data;
  onRun: (p: Promise<unknown>) => void;
  onHand: (t: Task) => void;
}) {
  const p = PRIORITY[t.priority];
  const label = dueLabel(t.due, now, t.dueTime);
  const isDone = !!t.doneAt;
  const agent = t.sessionId ? data.sessions[t.sessionId] : undefined;

  return (
    <li className={`group flex items-stretch gap-2 rounded-xl px-2 py-1.5 hover:bg-paper/50 ${isDone ? 'opacity-55' : ''}`}>
      <button
        onClick={() => onRun(call('PATCH', `/api/tasks/${t.id}`, { priority: (t.priority % 3) + 1 }))}
        title={`${p.label} priority (click to change)`}
        className={`w-1 shrink-0 rounded-full ${p.bar}`}
      />
      <button
        onClick={() => onRun(call('PATCH', `/api/tasks/${t.id}`, { done: !isDone }))}
        title={isDone ? 'Mark as pending' : 'Mark as done'}
        className={`mt-0.5 w-4 h-4 shrink-0 rounded-full border flex items-center justify-center ${
          isDone ? 'bg-emerald-600 border-emerald-600 text-white' : 'border-faint hover:border-azure'
        }`}
      >
        {isDone && <Check className="w-2.5 h-2.5" />}
      </button>

      <div className="min-w-0 flex-1">
        <p className={`text-xs leading-snug text-ink ${isDone ? 'line-through' : ''}`}>{t.title}</p>
        {(label || t.sessionId) && (
          <div className="mt-1 flex items-center gap-1.5">
            {label && <span className={`text-[10px] font-medium px-1.5 rounded-md border ${DUE_TONE[label.tone]}`}>{label.text}</span>}
            {t.sessionId && (
              <button onClick={() => data.openSession(t.sessionId!)} className="flex items-center gap-1 text-[10px] text-muted hover:text-azure" title="Open the agent">
                <span
                  className={`w-1.5 h-1.5 rounded-full ${
                    !agent ? 'bg-faint' : agent.status === 'running' ? 'bg-sun animate-pulse' : agent.status === 'error' ? 'bg-red-600' : 'bg-emerald-600'
                  }`}
                />
                {!agent ? 'agent closed' : agent.status === 'running' ? 'agent working' : agent.status === 'error' ? 'agent failed' : 'agent done'}
              </button>
            )}
          </div>
        )}
      </div>

      <div className="flex items-start gap-0.5 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition">
        {!isDone && (!t.sessionId || !agent) && (
          <button onClick={() => onHand(t)} title="Hand it to an agent" className="p-1 rounded-md text-muted hover:text-apricot hover:bg-apricot-soft">
            <Bot className="w-3.5 h-3.5" />
          </button>
        )}
        <button onClick={() => onRun(call('DELETE', `/api/tasks/${t.id}`))} title="Delete" className="p-1 rounded-md text-muted hover:text-red-700 hover:bg-red-100">
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
    </li>
  );
}
