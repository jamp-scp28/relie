'use client';

import React from 'react';
import { Brain, Wrench, FolderKanban, FolderTree, History, Link2, Rocket, GraduationCap, Settings } from 'lucide-react';

// Everything that isn't an agent: each opens its list in the drawer.
export const HUBS = [
  { id: 'projects', label: 'Projects', icon: FolderKanban },
  { id: 'launchpad', label: 'Launchpad', icon: Rocket },
  { id: 'packs', label: 'Packs', icon: Wrench },
  { id: 'library', label: 'Library', icon: FolderTree },
  { id: 'links', label: 'Links', icon: Link2 },
  { id: 'history', label: 'History', icon: History },
  { id: 'learn', label: 'Learn', icon: GraduationCap },
  { id: 'settings', label: 'Settings', icon: Settings },
];

// The brain button at the end of the task bar: hovering drops down the hubs.
export default function CoreMenu({
  counts,
  selectedId,
  onOpen,
}: {
  counts: Record<string, { count?: number }>;
  selectedId: string | null;
  onOpen: (id: string) => void;
}) {
  return (
    <div className="group relative">
      <button
        type="button"
        onClick={() => onOpen('core-brain')}
        title="Relie: Launchpad, Packs, Library…"
        className="w-9 h-9 cursor-pointer rounded-full flex items-center justify-center bg-gradient-to-tr from-sun to-amber-300 text-ink hover:brightness-105 transition"
      >
        <Brain className="w-4 h-4" />
      </button>

      {/* pt-2 bridges the gap so the hover survives the move into the menu; rows 0fr → 1fr animate the height */}
      <div className="absolute right-0 top-full pt-2 w-[200px] z-50 grid grid-rows-[0fr] group-hover:grid-rows-[1fr] group-focus-within:grid-rows-[1fr] transition-[grid-template-rows] duration-300 ease-out pointer-events-none group-hover:pointer-events-auto group-focus-within:pointer-events-auto">
        <div className="min-h-0 overflow-hidden opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity duration-300">
          <ul className="rounded-2xl bg-card/95 backdrop-blur border border-line shadow-[0_16px_36px_-16px_rgba(58,50,39,0.55)] p-1.5 space-y-0.5">
            {HUBS.map(({ id, label, icon: Icon }) => (
              <li key={id}>
                <button
                  onClick={() => onOpen(id)}
                  className={`w-full cursor-pointer flex items-center gap-2 px-2 py-1.5 rounded-lg text-xs text-left transition ${
                    selectedId === id ? 'bg-azure-soft text-azure' : 'text-ink hover:bg-paper/70'
                  }`}
                >
                  <Icon className="w-3.5 h-3.5 text-azure shrink-0" />
                  <span className="font-semibold flex-1">{label}</span>
                  {counts[id]?.count !== undefined && <span className="font-mono text-[10px] px-1.5 rounded-md bg-apricot-soft text-apricot">{counts[id].count}</span>}
                </button>
              </li>
            ))}
          </ul>
        </div>
      </div>
    </div>
  );
}
