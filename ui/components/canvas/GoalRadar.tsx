'use client';

// The goal radar: every open goal as a dot. The closer to the center, the more it needs you:
// center ring = waiting on a Decision, blocked or reopened; middle = an agent is working on it; outer = open, idle.
// Projects share a slice of the circle, so one project's goals sit together. A bigger dot has more steps waiting.
import React, { useMemo } from 'react';
import type { Goal } from './nodes/PriorityNode';

const RING: Record<string, number> = { waiting: 0, blocked: 0, reopened: 0, working: 1, open: 2 };
const FILL: Record<string, string> = {
  waiting: 'fill-sun',
  blocked: 'fill-red-600',
  reopened: 'fill-apricot',
  working: 'fill-azure',
  open: 'fill-muted',
};
const SIZE = 132;
const C = SIZE / 2;
const RADII = [20, 39, 58]; // ring centers

export default function GoalRadar({ goals, onPick }: { goals: Goal[]; onPick: (id: number) => void }) {
  const dots = useMemo(() => {
    const projects = [...new Set(goals.map((g) => g.project ?? ''))].sort();
    const slice = (2 * Math.PI) / Math.max(projects.length, 1);
    return projects.flatMap((proj, pi) => {
      const mine = goals.filter((g) => (g.project ?? '') === proj);
      return mine.map((g, i) => {
        const ring = RING[g.status] ?? 2;
        // spread a project's goals across its slice, keeping clear of its edges
        const angle = pi * slice + slice * ((i + 1) / (mine.length + 1)) - Math.PI / 2;
        const r = RADII[ring];
        return { g, x: C + r * Math.cos(angle), y: C + r * Math.sin(angle), size: 3.5 + Math.min(g.openProposals, 4) };
      });
    });
  }, [goals]);
  const needYou = goals.filter((g) => (RING[g.status] ?? 2) === 0).length;
  const working = goals.filter((g) => g.status === 'working').length;
  const idle = goals.length - needYou - working;

  return (
    <div className="flex items-center gap-3 rounded-2xl border border-line bg-paper/40 p-2">
      <svg viewBox={`0 0 ${SIZE} ${SIZE}`} className="w-[118px] h-[118px] shrink-0" role="img" aria-label="Goal radar">
        {[...RADII].reverse().map((r, i) => (
          <circle key={r} cx={C} cy={C} r={r + 9.5} className={i === 2 ? 'fill-apricot-soft' : 'fill-card'} stroke="var(--color-line)" strokeWidth="1" />
        ))}
        <line x1={C} y1={C - 67} x2={C} y2={C + 67} stroke="var(--color-line)" strokeWidth="0.6" strokeDasharray="2 3" />
        <line x1={C - 67} y1={C} x2={C + 67} y2={C} stroke="var(--color-line)" strokeWidth="0.6" strokeDasharray="2 3" />
        {dots.map(({ g, x, y, size }) => (
          <g key={g.id} onClick={() => onPick(g.id)} className="cursor-pointer">
            <title>
              {`#${g.id} ${g.title}${g.project ? ` (${g.project})` : ''}: ${g.status}${g.openProposals ? `, ${g.openProposals} step(s) waiting` : ''}`}
            </title>
            {(g.status === 'waiting' || g.status === 'blocked') && (
              <circle cx={x} cy={y} r={size + 3} className={FILL[g.status]} opacity="0.25">
                <animate attributeName="r" values={`${size + 1};${size + 5};${size + 1}`} dur="2.4s" repeatCount="indefinite" />
              </circle>
            )}
            {g.status === 'working' && (
              <circle cx={x} cy={y} r={size + 3} className="fill-azure" opacity="0.35">
                <animate attributeName="r" values={`${size + 1};${size + 6};${size + 1}`} dur="2s" repeatCount="indefinite" />
                <animate attributeName="opacity" values="0.45;0.1;0.45" dur="2s" repeatCount="indefinite" />
              </circle>
            )}
            <circle cx={x} cy={y} r={size} className={FILL[g.status] ?? 'fill-muted'} stroke="var(--color-card, #fff)" strokeWidth="1.2" />
          </g>
        ))}
      </svg>
      <div className="space-y-1 text-[10.5px] font-mono text-muted min-w-0">
        <div className="text-[10px] uppercase tracking-wider text-azure font-semibold">Radar</div>
        <div className="flex items-center gap-1.5">
          <span className="w-2 h-2 rounded-full bg-sun shrink-0" /> {needYou} need{needYou === 1 ? 's' : ''} you
        </div>
        <div className="flex items-center gap-1.5">
          <span className="w-2 h-2 rounded-full bg-azure shrink-0" /> {working} working
        </div>
        <div className="flex items-center gap-1.5">
          <span className="w-2 h-2 rounded-full bg-muted shrink-0" /> {idle} idle
        </div>
        <div className="text-[9.5px] text-faint leading-snug">center = waiting, blocked or reopened</div>
      </div>
    </div>
  );
}
