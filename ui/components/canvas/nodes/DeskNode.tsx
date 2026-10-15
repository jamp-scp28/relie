'use client';

import React from 'react';
import { FileText, PenLine, Terminal, Search, Globe, Plug, GitBranch, Music, MessageSquare, Coffee, AlertTriangle, type LucideIcon } from 'lucide-react';
import { activity, type ActivityKind } from '@/lib/activity';
import HoldButton from '../HoldButton';

export type Session = {
  id: string;
  title: string;
  engine: 'claude' | 'agy';
  status: 'running' | 'idle' | 'error' | 'closed';
  project?: string | null;
  last: string | null;
  permissionMode?: 'acceptEdits' | 'bypassPermissions' | null;
  createdAt: string;
  updatedAt: string;
};

// claude wears apricot, agy wears light blue.

export const SHIRT = { claude: '#e8912d', agy: '#5e9fd0' };
export const SCREEN = { claude: '#fdf0dc', agy: '#e6f2fb' };

const ICON: Record<ActivityKind, LucideIcon> = {
  think: MessageSquare, read: FileText, write: PenLine, search: Search, web: Globe,
  shell: Terminal, service: Plug, git: GitBranch, music: Music,
};

export type SceneState = 'working' | 'done' | 'error';

export const BULB: Record<SceneState, string> = { working: '#e8912d', done: '#10b981', error: '#dc2626' };

// The little scene: a robot at a desk with a monitor and a coffee. Pure SVG + CSS animations (globals.css).
function Scene({ id, engine, state }: { id: string; engine: Session['engine']; state: SceneState }) {
  const working = state === 'working';
  const screen = state === 'error' ? '#fde2dd' : SCREEN[engine];
  const clip = `scr-${id}`;
  return (
    <svg viewBox="0 0 120 76" className={`w-[120px] h-[76px] shrink-0 ${state === 'error' ? 'animate-shake' : ''}`} aria-hidden>
      <ellipse cx="60" cy="72" rx="50" ry="3.5" fill="#d6c6a8" opacity="0.6" />

      {/* robot behind the desk: bobs while working, leans back when done */}
      <g className={working ? 'animate-bob' : 'animate-lean'} style={{ transformBox: 'fill-box', transformOrigin: '50% 100%' }}>
        {/* body with a little chest panel */}
        <rect x="27" y="36" width="22" height="20" rx="6" fill={SHIRT[engine]} />
        <rect x="33" y="41" width="10" height="6" rx="1.5" fill="#fffaf2" opacity="0.55" />
        <circle cx="36" cy="44" r="1" fill="#3a3227" opacity="0.6" />
        <circle cx="40" cy="44" r="1" fill="#3a3227" opacity="0.6" />
        {/* neck */}
        <rect x="35.5" y="33" width="5" height="4" rx="1" fill="#8b7a63" />
        {/* antenna: the bulb is the status light */}
        <line x1="38" y1="16" x2="38" y2="11" stroke="#8b7a63" strokeWidth="1.2" strokeLinecap="round" />
        <circle cx="38" cy="10" r="2.2" fill={BULB[state]} className={working ? 'animate-glow' : ''} />
        {/* head + ear bolts */}
        <rect x="27.5" y="16" width="21" height="17" rx="6" fill="#d9cdb6" stroke="#8b7a63" strokeWidth="0.8" />
        <rect x="25.5" y="22" width="2.5" height="5" rx="1" fill="#8b7a63" />
        <rect x="48" y="22" width="2.5" height="5" rx="1" fill="#8b7a63" />
        {/* face screen */}
        <rect x="30.5" y="19.5" width="15" height="10" rx="3.5" fill="#2b2419" />
        {state === 'done' ? (
          // happy ^ ^
          <path d="M33.5 25.5 q1.5 -2.2 3 0 M39.5 25.5 q1.5 -2.2 3 0" stroke="#7ee0b0" strokeWidth="1.1" fill="none" strokeLinecap="round" />
        ) : state === 'error' ? (
          // × ×
          <path d="M33.5 22.8 l2.6 2.6 M36.1 22.8 l-2.6 2.6 M39.9 22.8 l2.6 2.6 M42.5 22.8 l-2.6 2.6" stroke="#ff8a7a" strokeWidth="1.1" strokeLinecap="round" />
        ) : (
          // glowing eyes, glancing toward the monitor
          <g className="animate-glance">
            <rect x="33.6" y="22.6" width="2.6" height="3.6" rx="1.3" fill={SCREEN[engine]} />
            <rect x="39.8" y="22.6" width="2.6" height="3.6" rx="1.3" fill={SCREEN[engine]} />
          </g>
        )}
      </g>

      {/* arms: alternate up/down = typing */}
      <rect x="44" y="45" width="14" height="4" rx="2" fill={SHIRT[engine]} className={working ? 'animate-typeL' : ''} />
      <rect x="47" y="49" width="13" height="4" rx="2" fill={SHIRT[engine]} className={working ? 'animate-typeR' : ''} />

      {/* desk + keyboard */}
      <rect x="10" y="52" width="100" height="5" rx="1.5" fill="#b88a5a" />
      <rect x="16" y="57" width="4" height="15" fill="#a47a4d" />
      <rect x="100" y="57" width="4" height="15" fill="#a47a4d" />
      <rect x="54" y="49.5" width="18" height="3" rx="1" fill="#8b7a63" />

      {/* monitor: scrolling code while working, ✓ when done, ! on error */}
      <rect x="66" y="22" width="34" height="25" rx="3" fill="#3a3227" />
      <rect x="68.5" y="24.5" width="29" height="20" rx="1.5" fill={screen} className={working ? 'animate-glow' : ''} />
      <rect x="81" y="47" width="4" height="5" fill="#3a3227" />
      <clipPath id={clip}>
        <rect x="68.5" y="24.5" width="29" height="20" rx="1.5" />
      </clipPath>
      <g clipPath={`url(#${clip})`}>
        {working && (
          <g className="animate-code">
            {[14, 20, 10, 17, 8, 19, 12, 16, 9, 15, 14, 20, 10, 17, 8, 19, 12, 16, 9, 15].map((w, i) => (
              <rect key={i} x={71 + (i % 3) * 2} y={27 + i * 4} width={w} height="1.6" rx="0.8" fill={SHIRT[engine]} opacity="0.75" />
            ))}
          </g>
        )}
        {state === 'done' && <path d="M76 35 l4 4 l8 -8" stroke="#059669" strokeWidth="2.4" fill="none" strokeLinecap="round" strokeLinejoin="round" />}
        {state === 'error' && (
          <>
            <rect x="81.8" y="28.5" width="2.4" height="8" rx="1.2" fill="#b42318" />
            <circle cx="83" cy="40" r="1.4" fill="#b42318" />
          </>
        )}
      </g>

      {/* coffee: steams while the agent takes a break */}
      <rect x="18" y="45" width="7" height="7" rx="1.5" fill="#fffaf2" stroke="#b88a5a" strokeWidth="0.8" />
      <path d="M25 47 q3 1.5 0 3" stroke="#b88a5a" strokeWidth="0.8" fill="none" />
      {!working && (
        <g className="animate-steam" stroke="#8a7d68" strokeWidth="0.8" fill="none" strokeLinecap="round">
          <path d="M20 43 q-1.5 -2.5 0 -5" />
          <path d="M23 43 q1.5 -2.5 0 -5" />
        </g>
      )}
    </svg>
  );
}

const BUBBLE: Record<SceneState, string> = {
  working: 'bg-apricot-soft border-apricot-line text-apricot',
  error: 'bg-red-50 border-red-200 text-red-700',
  done: 'bg-[#e3f1e8] border-[#b9dcc6] text-emerald-700',
};

// What an agent is up to: its scene state, the icon and the line for its speech bubble.
export function deskStatus(session: Session, log?: string) {
  const state: SceneState = session.status === 'running' ? 'working' : session.status === 'error' ? 'error' : 'done';
  const act = activity(log);
  const Icon = state === 'working' ? ICON[act.kind] : state === 'error' ? AlertTriangle : Coffee;
  const text = state === 'working' ? act.text : state === 'error' ? session.last || 'Something went wrong' : session.last || 'Done · waiting for orders';
  return { state, Icon, text };
}

// One agent at its desk, inside its cubicle in the Office.
export function DeskView({
  session,
  log,
  selected,
  onSelect,
  close,
}: {
  session: Session;
  log?: string;
  selected?: boolean;
  onSelect?: () => void;
  close?: (id: string) => void;
}) {
  const { state, Icon, text } = deskStatus(session, log);

  return (
    <div
      onClick={onSelect}
      className={`animate-deskIn w-[236px] h-[132px] rounded-xl bg-card border cursor-pointer transition flex flex-col overflow-hidden shadow-[0_4px_14px_-8px_rgba(58,50,39,0.35)] ${
        selected ? 'border-azure ring-2 ring-azure-soft' : state === 'working' ? 'border-apricot-line' : state === 'error' ? 'border-red-200' : 'border-line hover:border-azure-line'
      }`}
    >
      <div className="flex items-end gap-1 px-2 pt-1 bg-gradient-to-b from-paper/40 to-transparent">
        <Scene id={session.id} engine={session.engine} state={state} />
        {/* speech bubble, re-keyed on every new step so it pops */}
        <div key={text} className={`animate-pop mb-6 min-w-0 flex-1 relative rounded-lg border px-1.5 py-1 text-[10px] leading-tight ${BUBBLE[state]}`} title={text}>
          <span className="flex items-start gap-1">
            <Icon className="w-3 h-3 shrink-0 mt-px" />
            <span className="line-clamp-2 break-all">{text}</span>
          </span>
          <span className={`absolute -left-1 bottom-1.5 w-2 h-2 rotate-45 border-l border-b ${BUBBLE[state]}`} />
        </div>
      </div>

      <div className="px-2.5 pb-2 pt-1 border-t border-line/70 flex items-center gap-1.5">
        <span
          className={`text-[9px] font-mono px-1 rounded border ${
            session.engine === 'claude' ? 'bg-apricot-soft text-apricot border-apricot-line' : 'bg-azure-soft text-azure border-azure-line'
          }`}
        >
          {session.engine}
        </span>
        {session.project && (
          <span className="text-[9px] font-mono px-1 rounded bg-azure-soft text-azure border border-azure-line max-w-[65px] truncate" title={`Project: ${session.project}`}>
            {session.project}
          </span>
        )}
        {session.permissionMode === 'bypassPermissions' && (
          <span className="text-[9px] font-mono px-1 rounded bg-amber-100 text-amber-800 border border-amber-300" title="Bypass permissions active">
            bypass
          </span>
        )}
        <p className="text-[11px] font-semibold text-ink truncate flex-1">{session.title}</p>
        {/* hold 1.5 s: stops it if working and moves it to History */}
        {close && <HoldButton label="Close this agent" ms={1500} onConfirm={() => close(session.id)} />}
      </div>
    </div>
  );
}

