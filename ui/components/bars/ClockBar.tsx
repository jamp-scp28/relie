'use client';

import React, { useEffect, useState } from 'react';
import { Timer, Coffee, Footprints } from 'lucide-react';

import { askNotifyPermission } from '@/lib/notify';
import { studyAct } from '../study/StudyCard';

/** GET /api/clock and the "clock" event: the open work/pause block (server-owned timer) + today's totals. */
export type Clock = {
  status: 'off' | 'work' | 'pause';
  note?: string;
  endsAt?: number; // unix seconds
  prompted?: boolean; // the pause prompt went out
  today: { workedMin: number; pauses: number; skipped: number; missed: number };
};

const btn = 'text-[11px] font-semibold rounded-full px-2.5 py-1 border transition';
const main = `${btn} bg-sun hover:bg-sun/85 border-sun text-ink`;
const soft = `${btn} bg-card hover:bg-paper border-line text-muted`;

const hm = (min: number) => `${Math.floor(min / 60)}h ${String(min % 60).padStart(2, '0')}m`;

// Clock in → work blocks → active pauses. Mirrors /in, /out, /pause and the buttons on Telegram.
export default function ClockBar({ clock }: { clock: Clock | null }) {
  const [note, setNote] = useState('');
  const [error, setError] = useState<string | null>(null);
  // Read the time only in the browser (Next prerenders this component, where Date.now() isn't allowed).
  const [now, setNow] = useState(0);
  useEffect(() => {
    const tick = () => setNow(Date.now() / 1000);
    const first = setTimeout(tick, 0);
    const t = setInterval(tick, 15_000);
    return () => {
      clearTimeout(first);
      clearInterval(t);
    };
  }, []);
  if (!clock) return null;

  // The new state arrives through the "clock" event.
  const act = async (action: string, body: object = {}) => {
    setError(null);
    const res = await fetch(`/api/clock/${action}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    if (!res.ok) setError(await res.text());
  };
  const left = Math.max(0, Math.ceil(((clock.endsAt ?? 0) - now) / 60));
  const today = clock.today.workedMin > 0 ? `today ${hm(clock.today.workedMin)} · ${clock.today.pauses} pauses` : '';
  const what = clock.note ? ` on ${clock.note}` : '';

  let body: React.ReactNode;
  if (clock.status === 'off') {
    body = (
      <form
        className="flex items-center gap-1.5"
        onSubmit={(e) => {
          e.preventDefault();
          askNotifyPermission(); // pause prompts notify when the tab is in the background
          act('in', { note }).then(() => setNote(''));
        }}
      >
        <Timer className="w-3.5 h-3.5 text-apricot shrink-0" />
        <input
          value={note}
          onChange={(e) => setNote(e.target.value)}
          placeholder="What are you working on? (optional)"
          className="bg-transparent text-xs text-ink placeholder-faint focus:outline-none w-56"
        />
        <button className={main}>Clock in</button>
      </form>
    );
  } else if (clock.status === 'work' && clock.prompted) {
    body = (
      <>
        <Coffee className="w-3.5 h-3.5 text-apricot shrink-0" />
        <span className="text-xs font-semibold text-ink">Pause time: stand up, water, eyes off the screen</span>
        <button className={main} onClick={() => act('pause')}>Start pause</button>
        <button className={soft} onClick={() => act('snooze')}>+10 min</button>
        <button className={soft} onClick={() => act('skip')}>Skip</button>
      </>
    );
  } else if (clock.status === 'work') {
    body = (
      <>
        <Timer className="w-3.5 h-3.5 text-apricot shrink-0" />
        <span className="text-xs text-ink truncate">
          Working{what} · <b>{left} min</b> to pause
        </span>
        <button className={soft} onClick={() => act('pause')}>Pause now</button>
        <button className={soft} onClick={() => studyAct('start').catch((e) => setError(e.message))}>Study</button>
        <button className={soft} onClick={() => act('out')}>Clock out</button>
      </>
    );
  } else {
    body = (
      <>
        <Footprints className="w-3.5 h-3.5 text-azure shrink-0" />
        <span className="text-xs text-ink">
          On a pause: step away · <b>{left} min</b> left
        </span>
        <button className={main} onClick={() => studyAct('start').catch((e) => setError(e.message))} title="A few cards, then back to work">
          I&apos;m back → study
        </button>
        <button className={soft} onClick={() => act('back')}>Back to work</button>
      </>
    );
  }

  const tone = clock.prompted ? 'border-apricot-line bg-apricot-soft' : 'border-line bg-card/80';
  return (
    <div className="flex flex-col items-center gap-0.5">
      <div className={`flex items-center gap-2 rounded-full border px-3 py-1 shadow-[0_6px_18px_-12px_color-mix(in_srgb,var(--color-shadow)_40%,transparent)] backdrop-blur-md ${tone}`}>
        {body}
      </div>
      {(error || today) && <p className={`text-[10px] ${error ? 'text-red-700' : 'text-muted'}`}>{error ?? today}</p>}
    </div>
  );
}
