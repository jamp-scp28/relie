'use client';

import React, { useEffect, useRef, useState } from 'react';
import { Brain, ChevronDown, Puzzle, Network, FolderKanban, FolderTree, History, Link2, Rocket, GraduationCap, Settings, Clock, Zap } from 'lucide-react';

// Everything that isn't an agent: each opens its list in the drawer.
export const HUBS = [
  { id: 'projects', label: 'Projects', icon: FolderKanban },
  { id: 'jobs', label: 'Jobs', icon: Clock },
  { id: 'launchpad', label: 'Launchpad', icon: Rocket },
  { id: 'plugins', label: 'Plugins', icon: Puzzle },
  { id: 'mcps', label: 'MCPs', icon: Network },
  { id: 'library', label: 'Library', icon: FolderTree },
  { id: 'links', label: 'Links', icon: Link2 },
  { id: 'history', label: 'History', icon: History },
  { id: 'learn', label: 'Learn', icon: GraduationCap },
  { id: 'routines', label: 'Routines', icon: Zap },
  { id: 'memories', label: 'Memories', icon: Brain },
  { id: 'settings', label: 'Settings', icon: Settings },
];

// The brain button at the end of the task bar: hovering OR clicking drops down the hubs.
export default function CoreMenu({
  counts,
  selectedId,
  onOpen,
}: {
  counts: Record<string, { count?: number }>;
  selectedId: string | null;
  onOpen: (id: string) => void;
}) {
  const [pinnedOpen, setPinnedOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onDocClick = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setPinnedOpen(false);
      }
    };
    document.addEventListener('mousedown', onDocClick);
    return () => document.removeEventListener('mousedown', onDocClick);
  }, []);

  return (
    <div ref={rootRef} data-keeps-drawer className="group relative">
      <button
        type="button"
        onClick={() => setPinnedOpen((v) => !v)}
        onDoubleClick={() => {
          setPinnedOpen(false);
          onOpen('core-brain');
        }}
        title="Relie Brain: Projects, Launchpad, Plugins, MCPs, Library, Links, History, Learn, Settings"
        className="h-9 px-2.5 cursor-pointer rounded-full flex items-center gap-1 bg-gradient-to-tr from-sun to-amber-300 text-ink hover:brightness-105 transition border border-apricot-line/60 shadow-2xs"
      >
        <Brain className="w-4 h-4 shrink-0" />
        <ChevronDown className="w-3 h-3 text-ink/75 shrink-0" />
      </button>

      {/* pt-2 bridges the gap so the hover survives the move into the menu; also stays open when clicked */}
      <div
        className={`absolute right-0 top-full pt-2 w-[216px] z-50 transition-[grid-template-rows] duration-200 ease-out grid ${
          pinnedOpen
            ? 'grid-rows-[1fr] pointer-events-auto'
            : 'grid-rows-[0fr] group-hover:grid-rows-[1fr] group-focus-within:grid-rows-[1fr] pointer-events-none group-hover:pointer-events-auto group-focus-within:pointer-events-auto'
        }`}
      >
        <div
          className={`min-h-0 overflow-hidden transition-opacity duration-200 ${
            pinnedOpen ? 'opacity-100' : 'opacity-0 group-hover:opacity-100 group-focus-within:opacity-100'
          }`}
        >
          <div className="rounded-2xl bg-card/98 backdrop-blur-md border-2 border-line shadow-[0_16px_36px_-16px_color-mix(in_srgb,var(--color-shadow)_55%,transparent)] p-1.5 space-y-0.5">
            <div className="px-2.5 py-1 flex items-center justify-between border-b border-line/60 mb-0.5">
              <span className="text-[10px] font-mono uppercase tracking-wider text-muted font-semibold">Relie Brain</span>
              <button
                type="button"
                onClick={() => {
                  setPinnedOpen(false);
                  onOpen('core-brain');
                }}
                className="text-[10px] font-mono text-azure hover:underline cursor-pointer"
              >
                Core info
              </button>
            </div>
            <ul className="space-y-0.5">
              {HUBS.map(({ id, label, icon: Icon }) => (
                <li key={id}>
                  <button
                    type="button"
                    onClick={() => {
                      setPinnedOpen(false);
                      onOpen(id);
                    }}
                    className={`w-full cursor-pointer flex items-center gap-2 px-2.5 py-1.5 rounded-lg text-xs text-left transition ${
                      selectedId === id ? 'bg-azure-soft text-azure' : 'text-ink hover:bg-paper/75'
                    }`}
                  >
                    <Icon className="w-3.5 h-3.5 text-azure shrink-0" />
                    <span className="font-semibold flex-1">{label}</span>
                    {counts[id]?.count !== undefined && (
                      <span className="font-mono text-[10px] px-1.5 rounded-md bg-apricot-soft text-apricot">
                        {counts[id].count}
                      </span>
                    )}
                  </button>
                </li>
              ))}
            </ul>
          </div>
        </div>
      </div>
    </div>
  );
}
