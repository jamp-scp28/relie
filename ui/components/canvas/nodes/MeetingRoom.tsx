'use client';

import React from 'react';
import { Link2, FileText } from 'lucide-react';
import { addToOmnibar } from '../../bars/Omnibar';
import type { ProjectItem } from '../../drawer/ProjectTag';
import HoldButton from '../HoldButton';
import { seat } from '@/lib/seats';
import { deskStatus, SHIRT, SCREEN, BULB, type Session } from './DeskNode';

// A robot in a chair, drawn from the far side of the table (facing you) or the near side (its back to you).
function Sitter({ s, near }: { s?: Session; near: boolean }) {
  const chair = <rect x="10" y={near ? 20 : 6} width="28" height="20" rx="5" fill="#a47a4d" opacity={s ? 1 : 0.55} />;
  if (!s) return <svg viewBox="0 0 48 44" className="w-12 h-11">{chair}</svg>;
  const { state } = deskStatus(s);
  const working = state === 'working';
  const robot = (
    <g className={working ? 'animate-bob' : ''} style={{ transformBox: 'fill-box', transformOrigin: '50% 100%' }}>
      <line x1="24" y1="8" x2="24" y2="4" stroke="#8b7a63" strokeWidth="1.2" strokeLinecap="round" />
      <circle cx="24" cy="3.2" r="2.2" fill={BULB[state]} className={working ? 'animate-glow' : ''} />
      <rect x="13" y="24" width="22" height="16" rx="6" fill={SHIRT[s.engine]} />
      <rect x="15" y="8" width="18" height="15" rx="5" fill="#d9cdb6" stroke="#8b7a63" strokeWidth="0.8" />
      {!near && (
        <>
          <rect x="17.5" y="11" width="13" height="8.5" rx="3" fill="#2b2419" />
          {state === 'error' ? (
            <path d="M20 13.5 l2 2 M22 13.5 l-2 2 M26 13.5 l2 2 M28 13.5 l-2 2" stroke="#ff8a7a" strokeWidth="1" strokeLinecap="round" />
          ) : state === 'done' ? (
            <path d="M20 16 q1.2 -1.8 2.4 0 M25.6 16 q1.2 -1.8 2.4 0" stroke="#7ee0b0" strokeWidth="1" fill="none" strokeLinecap="round" />
          ) : (
            <>
              <rect x="20" y="13.3" width="2.2" height="3.4" rx="1.1" fill={SCREEN[s.engine]} />
              <rect x="25.8" y="13.3" width="2.2" height="3.4" rx="1.1" fill={SCREEN[s.engine]} />
            </>
          )}
          {/* hands on the table */}
          <rect x="10" y="38" width="8" height="4" rx="2" fill={SHIRT[s.engine]} className={working ? 'animate-typeL' : ''} />
          <rect x="30" y="38" width="8" height="4" rx="2" fill={SHIRT[s.engine]} className={working ? 'animate-typeR' : ''} />
        </>
      )}
    </g>
  );
  // far side: chair behind the robot; near side: the chair back hides the robot's body
  return (
    <svg viewBox="0 0 48 44" className={`w-12 h-11 animate-deskIn ${state === 'error' ? 'animate-shake' : ''}`}>
      {near ? (
        <>
          {robot}
          {chair}
        </>
      ) : (
        <>
          {chair}
          {robot}
        </>
      )}
    </svg>
  );
}

type SeatProps = {
  s?: Session;
  near: boolean;
  log?: string;
  selected: boolean;
  onSelect: (id: string) => void;
  close: (id: string) => void;
};

// One chair and its caption: the agent's task and what it's doing right now.
function Seat({ s, near, log, selected, onSelect, close }: SeatProps) {
  const status = s && deskStatus(s, log);
  const caption = s && status && (
    <div className="w-full min-w-0 text-center leading-tight">
      <p className="text-[10px] font-semibold text-ink truncate">{s.title}</p>
      <p className={`text-[9px] truncate ${status.state === 'working' ? 'text-apricot' : status.state === 'error' ? 'text-red-700' : 'text-muted'}`}>
        {status.text}
      </p>
    </div>
  );
  return (
    <div
      onClick={s ? () => onSelect(s.id) : undefined}
      title={s ? `${s.title}\n${status?.text}` : 'Free chair: hire an agent with p:Project'}
      className={`group relative flex flex-col items-center gap-0.5 rounded-xl px-1 py-1 transition min-w-0 ${
        s ? `cursor-pointer hover:bg-paper ${selected ? 'ring-2 ring-azure bg-azure-soft/40' : ''}` : ''
      }`}
    >
      {near ? null : caption}
      <Sitter s={s} near={near} />
      {near ? caption : null}
      {s && (
        <span className="absolute top-0 right-0 opacity-0 group-hover:opacity-100" onClick={(e) => e.stopPropagation()}>
          <HoldButton label="Close this agent" ms={1500} onConfirm={() => close(s.id)} />
        </span>
      )}
    </div>
  );
}

// A project's meeting room: one table, six chairs. The newest agent sits down and the others move along a chair;
// a full table pushes the oldest off (first in, first out), still one click away. The project's filed links and files lie on the table; click one to use it in a task.
export default function MeetingRoom({
  sessions,
  items,
  logs,
  selectedId,
  onSelect,
  close,
}: {
  sessions: Session[];
  items: ProjectItem[];
  logs: Record<string, string[]>;
  selectedId: string | null;
  onSelect: (id: string) => void;
  close: (id: string) => void;
}) {
  const { seats, off } = seat(sessions);
  const at = (i: number, near: boolean) => {
    const s = seats[i];
    // keyed by agent: moving to another chair replays the sit-down animation
    return <Seat key={s?.id ?? `free-${i}`} s={s} near={near} log={s && logs[s.id]?.at(-1)} selected={s?.id === selectedId} onSelect={onSelect} close={close} />;
  };

  return (
    <div className="space-y-2">
      {/* chairs alternate sides as they fill: 0 2 4 across the table, 1 3 5 on this side */}
      <div className="grid grid-cols-3 gap-2 px-6">{[0, 2, 4].map((i) => at(i, false))}</div>
      <div className="-my-1.5 mx-2 min-h-[52px] rounded-[22px] border-2 border-[#a47a4d] bg-[#c9a274] shadow-[inset_0_2px_0_rgba(255,255,255,0.25),0_6px_14px_-8px_rgba(58,50,39,0.5)] px-4 py-2.5 flex flex-wrap items-center justify-center gap-1.5">
        {items.map((i) => {
          const ref = i.kind === 'link' ? `@${i.ref}` : /\s/.test(i.ref) ? `"library/${i.ref}"` : `library/${i.ref}`;
          const Icon = i.kind === 'link' ? Link2 : FileText;
          return (
            <button
              key={i.kind + i.ref}
              onClick={() => addToOmnibar(ref)}
              title={`Add ${ref} to the task bar`}
              className="flex items-center gap-1 text-[10px] font-mono px-2 py-0.5 rounded-sm bg-[#fffaf2] text-ink border border-[#e6d8bd] shadow-sm -rotate-1 odd:rotate-1 hover:rotate-0 hover:text-azure max-w-[14rem]"
            >
              <Icon className="w-2.5 h-2.5 text-azure shrink-0" />
              <span className="truncate">{i.kind === 'link' ? `@${i.ref}` : i.ref}</span>
            </button>
          );
        })}
        {!items.length && <span className="text-[10px] text-[#7a5a36]/70">Nothing on the table yet: file links or library items under this project</span>}
      </div>
      <div className="grid grid-cols-3 gap-2 px-6">{[1, 3, 5].map((i) => at(i, true))}</div>

      {off.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 pt-1 border-t border-line/50">
          <span className="text-[10px] text-muted font-semibold">Left the table ({off.length}):</span>
          {off.map((s) => (
            <button
              key={s.id}
              onClick={() => onSelect(s.id)}
              title={deskStatus(s, logs[s.id]?.at(-1)).text}
              className={`flex items-center gap-1 text-[10px] px-1.5 py-0.5 rounded-md border max-w-[12rem] ${
                s.id === selectedId ? 'border-azure bg-azure-soft' : 'border-line bg-paper hover:border-azure-line'
              }`}
            >
              <span className="w-1.5 h-1.5 rounded-full shrink-0" style={{ background: BULB[deskStatus(s).state] }} />
              <span className="truncate">{s.title}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
