'use client';

import React, { useState } from 'react';
import { Handle, Position } from '@xyflow/react';
import { Home, Plus } from 'lucide-react';

export type HomeNodeData = {
  projects: number;
  sessions: number;
  working: number;
  onNewProject: (name: string) => void;
};

const SIDES = [Position.Top, Position.Right, Position.Bottom, Position.Left];
const handle = '!bg-sun !w-2 !h-2 !border-0 !opacity-0';

// The center of the canvas: a summary of the projects around it and the way to start a new one.
export default function HomeNode({ data }: { data: HomeNodeData }) {
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState('');

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    data.onNewProject(name.trim());
    setName('');
    setAdding(false);
  };

  return (
    <div className="nodrag pointer-events-auto w-[250px] rounded-3xl bg-card border-2 border-apricot-line shadow-[0_8px_24px_-12px_rgba(58,50,39,0.35)] px-5 py-4 cursor-default">
      {SIDES.map((p) => (
        <Handle key={p} type="source" position={p} id={p} className={handle} />
      ))}

      <div className="flex items-center gap-3">
        <div className="p-2.5 bg-gradient-to-tr from-sun to-amber-300 text-ink rounded-2xl">
          <Home className="w-5 h-5" />
        </div>
        <div className="min-w-0">
          <h2 className="text-lg font-bold text-ink tracking-tight leading-tight">Home</h2>
          <p className="text-[11px] text-muted font-mono">
            {data.projects} {data.projects === 1 ? 'project' : 'projects'} · {data.sessions} open
            {data.working > 0 && <span className="text-apricot font-semibold"> · {data.working} working</span>}
          </p>
        </div>
      </div>

      {adding ? (
        <form onSubmit={submit} className="mt-3 flex items-center gap-1.5">
          <input
            autoFocus
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && setAdding(false)}
            placeholder="Project name…"
            className="flex-1 min-w-0 bg-paper/60 border border-azure-line rounded-lg px-2 py-1 text-xs text-ink focus:outline-none focus:border-azure"
          />
          <button type="submit" className="px-2 py-1 rounded-lg bg-azure text-white text-[11px] font-semibold hover:bg-azure/85 transition">
            Create
          </button>
        </form>
      ) : (
        <button
          onClick={() => setAdding(true)}
          title="Starts a task tagged p:Name; the project appears when its first agent is hired"
          className="mt-3 w-full flex items-center justify-center gap-1.5 py-1.5 rounded-xl bg-apricot-soft border border-apricot-line text-xs font-semibold text-apricot hover:bg-sun/40 transition"
        >
          <Plus className="w-3.5 h-3.5" /> New project
        </button>
      )}
    </div>
  );
}
