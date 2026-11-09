'use client';

import React from 'react';
import { FileText, PenLine, Terminal, Search, Globe, Plug, GitBranch, Music, MessageSquare, Coffee, AlertTriangle, type LucideIcon } from 'lucide-react';
import { activity, type ActivityKind } from '@/lib/activity';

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

// 'waiting': idle at an open project desk, calmly waiting for instructions (only used in the focused desk frame).
export type SceneState = 'working' | 'done' | 'error' | 'waiting';

export const BULB: Record<SceneState, string> = { working: '#e8912d', done: '#10b981', error: '#dc2626', waiting: '#7cb7e0' };

// The little scene: a robot at a desk with a monitor and a coffee. Pure SVG + CSS animations (globals.css).
export function Scene({ id, engine, state }: { id: string; engine: Session['engine']; state: SceneState }) {
  const working = state === 'working';
  const waiting = state === 'waiting';
  const screen = state === 'error' ? '#fde2dd' : SCREEN[engine];
  const clip = `scr-${id}`;
  const accent = SHIRT[engine];
  return (
    <svg viewBox="0 0 120 76" className={`w-[120px] h-[76px] shrink-0 overflow-visible ${state === 'error' ? 'animate-shake' : ''}`} aria-hidden>
      <ellipse cx="60" cy="72" rx="50" ry="3.5" className="fill-line" opacity="0.6" />

      {/* robot behind the desk: bobs & leans in while working, leans back when done */}
      <g className={working ? 'animate-bob' : waiting ? 'animate-breathe' : 'animate-lean'} style={{ transformBox: 'fill-box', transformOrigin: '50% 100%' }}>
        {/* body with chest panel & blinking activity LEDs */}
        <rect x="27" y="36" width="22" height="20" rx="6" fill={accent} />
        <rect x="33" y="41" width="10" height="6" rx="1.5" fill="#fffaf2" opacity="0.65" />
        <circle cx="36" cy="44" r="1.2" fill={working ? '#10b981' : '#3a3227'} className={working ? 'animate-glow' : ''} opacity={working ? '1' : '0.6'} />
        <circle cx="40" cy="44" r="1.2" fill={working ? '#e8912d' : '#3a3227'} opacity={working ? '1' : '0.6'} />
        {/* neck */}
        <rect x="35.5" y="33" width="5" height="4" rx="1" fill="#8b7a63" />
        {/* antenna: pulsing bulb + radiating signal rings when working */}
        <line x1="38" y1="16" x2="38" y2="11" stroke="#8b7a63" strokeWidth="1.2" strokeLinecap="round" />
        {working && (
          <>
            <circle cx="38" cy="10" r="2.8" fill="none" stroke={BULB.working} strokeWidth="1" className="animate-signal1" />
            <circle cx="38" cy="10" r="2.8" fill="none" stroke={BULB.working} strokeWidth="0.9" className="animate-signal2" />
          </>
        )}
        <circle cx="38" cy="10" r={working ? '2.6' : '2.2'} fill={BULB[state]} className={working ? 'animate-glow' : waiting ? 'animate-softglow' : ''} />
        {/* head + ear bolts */}
        <rect x="27.5" y="16" width="21" height="17" rx="6" fill="#d9cdb6" stroke="#8b7a63" strokeWidth="0.8" />
        <rect x="25.5" y="22" width="2.5" height="5" rx="1" fill="#8b7a63" />
        <rect x="48" y="22" width="2.5" height="5" rx="1" fill="#8b7a63" />
        {/* face screen */}
        <rect x="30.5" y="19.5" width="15" height="10" rx="3.5" fill="#2b2419" />
        {state === 'done' ? (
          // happy ^ ^
          <path d="M33.5 25.5 q1.5 -2.2 3 0 M39.5 25.5 q1.5 -2.2 3 0" stroke="#7ee0b0" strokeWidth="1.1" fill="none" strokeLinecap="round" />
        ) : waiting ? (
          // soft round eyes with a slow, sleepy blink
          <g className="animate-blink">
            <circle cx="35" cy="24.5" r="1.7" fill={SCREEN[engine]} />
            <circle cx="41" cy="24.5" r="1.7" fill={SCREEN[engine]} />
          </g>
        ) : state === 'error' ? (
          // × ×
          <path d="M33.5 22.8 l2.6 2.6 M36.1 22.8 l-2.6 2.6 M39.9 22.8 l2.6 2.6 M42.5 22.8 l-2.6 2.6" stroke="#ff8a7a" strokeWidth="1.1" strokeLinecap="round" />
        ) : (
          // focused scanning eyes + determined eyebrows while working
          <g className="animate-glance">
            <line x1="33" y1="21.6" x2="36.6" y2="22.3" stroke={SCREEN[engine]} strokeWidth="0.9" strokeLinecap="round" />
            <line x1="43" y1="21.6" x2="39.4" y2="22.3" stroke={SCREEN[engine]} strokeWidth="0.9" strokeLinecap="round" />
            <rect x="33.5" y="22.8" width="2.8" height="3.8" rx="1.3" fill={SCREEN[engine]} />
            <rect x="39.7" y="22.8" width="2.8" height="3.8" rx="1.3" fill={SCREEN[engine]} />
          </g>
        )}
      </g>

      {/* waiting: a little thought bubble with "…" dots taking turns */}
      {waiting && (
        <g pointerEvents="none">
          <circle cx="52" cy="13" r="1" className="fill-line" />
          <rect x="54" y="2" width="20" height="9" rx="4.5" fill="#fffaf2" stroke="#b8a888" strokeWidth="0.6" />
          <circle cx="59" cy="6.5" r="1.1" fill="#7cb7e0" className="animate-dot1" />
          <circle cx="64" cy="6.5" r="1.1" fill="#7cb7e0" className="animate-dot2" />
          <circle cx="69" cy="6.5" r="1.1" fill="#7cb7e0" className="animate-dot3" />
        </g>
      )}

      {/* arms: rapid alternating typing strokes onto the keyboard */}
      <rect x="44" y="44.5" width="14.5" height="4" rx="2" fill={accent} className={working ? 'animate-typeL' : ''} />
      <rect x="47" y="48.5" width="13.5" height="4" rx="2" fill={accent} className={working ? 'animate-typeR' : ''} />

      {/* flying keyboard typing sparks when working */}
      {working && (
        <g pointerEvents="none">
          <circle cx="58" cy="48" r="1.3" fill="#e8912d" className="animate-spark1" />
          <circle cx="63" cy="48" r="1.2" fill="#1e6aa3" className="animate-spark2" />
        </g>
      )}

      {/* desk + keyboard */}
      <rect x="10" y="52" width="100" height="5" rx="1.5" fill="#b88a5a" />
      <rect x="16" y="57" width="4" height="15" fill="#a47a4d" />
      <rect x="100" y="57" width="4" height="15" fill="#a47a4d" />
      <rect x="54" y="49.5" width="18" height="3" rx="1" fill="#8b7a63" />

      {/* monitor: fast scrolling code while working, ✓ when done, ! on error */}
      <rect x="66" y="22" width="34" height="25" rx="3" fill="#3a3227" />
      <rect x="68.5" y="24.5" width="29" height="20" rx="1.5" fill={screen} className={working ? 'animate-glow' : ''} />
      <rect x="81" y="47" width="4" height="5" fill="#3a3227" />
      <clipPath id={clip}>
        <rect x="68.5" y="24.5" width="29" height="20" rx="1.5" />
      </clipPath>
      <g clipPath={`url(#${clip})`}>
        {working && (
          <g className="animate-code">
            {[16, 22, 11, 19, 9, 21, 13, 18, 10, 17, 16, 22, 11, 19, 9, 21, 13, 18, 10, 17].map((w, i) => (
              <rect
                key={i}
                x={70.5 + (i % 3) * 2}
                y={26.5 + i * 4}
                width={w}
                height="2"
                rx="1"
                fill={i % 3 === 0 ? '#2b2419' : accent}
                opacity={i % 3 === 0 ? '0.65' : '0.9'}
              />
            ))}
          </g>
        )}
        {waiting && <rect x="71" y="27" width="2" height="4" rx="0.5" fill="#2b2419" opacity="0.7" className="animate-cursor" />}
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

// What an agent is up to: its scene state, the icon and the line for its speech bubble.
export function deskStatus(session: Session, log?: string) {
  const state: SceneState = session.status === 'running' ? 'working' : session.status === 'error' ? 'error' : 'done';
  const act = activity(log);
  const Icon = state === 'working' ? ICON[act.kind] : state === 'error' ? AlertTriangle : Coffee;
  const text = state === 'working' ? act.text : state === 'error' ? session.last || 'Something went wrong' : session.last || 'Done · waiting for orders';
  return { state, Icon, text };
}
