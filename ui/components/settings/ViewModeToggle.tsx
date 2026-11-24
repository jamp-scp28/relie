'use client';

import React, { useEffect, useState } from 'react';
import { LayoutGrid, Radar } from 'lucide-react';

export type ViewMode = 'office' | 'cockpit';

export interface ViewModeToggleProps {
  viewMode: ViewMode;
  onChangeViewMode?: (m: ViewMode) => void;
}

const MODES: {
  id: ViewMode;
  label: string;
  description: string;
  Icon: React.ComponentType<{ className?: string }>;
}[] = [
  {
    id: 'office',
    label: 'Office Desks',
    description: 'Bento project desks',
    Icon: LayoutGrid,
  },
  {
    id: 'cockpit',
    label: 'Cockpit Radar',
    description: 'Universe radar view',
    Icon: Radar,
  },
];

/** Toggles between Office Desks and Cockpit Radar views, persisting `relie_view_mode` (also bound to hotkey C). */
export default function ViewModeToggle({ viewMode, onChangeViewMode }: ViewModeToggleProps) {
  const [mode, setMode] = useState<ViewMode>(viewMode);

  useEffect(() => {
    setMode(viewMode);
  }, [viewMode]);

  const select = (next: ViewMode) => {
    setMode(next);
    try {
      localStorage.setItem('relie_view_mode', next);
    } catch {}
    onChangeViewMode?.(next);
  };

  return (
    <div className="rounded-lg border border-line bg-card px-2.5 py-2 space-y-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] font-medium text-muted">Workspace view</span>
        <span className="inline-flex items-center gap-1 text-[10px] text-faint">
          Hotkey
          <kbd className="rounded border border-line bg-paper px-1.5 py-0.5 font-mono text-[10px] font-semibold text-ink">
            C
          </kbd>
        </span>
      </div>
      <div role="radiogroup" aria-label="Workspace view mode" className="grid grid-cols-2 gap-1.5">
        {MODES.map(({ id, label, description, Icon }) => {
          const active = mode === id;
          return (
            <button
              key={id}
              type="button"
              role="radio"
              aria-checked={active}
              onClick={() => select(id)}
              className={`flex items-center gap-2 rounded-lg border px-2.5 py-2 text-left transition cursor-pointer ${
                active
                  ? 'border-azure bg-azure-soft/60 ring-1 ring-azure/40'
                  : 'border-line bg-paper/60 hover:bg-paper hover:border-azure-line'
              }`}
            >
              <Icon className={`h-4 w-4 shrink-0 ${active ? 'text-azure' : 'text-muted'}`} />
              <div className="min-w-0">
                <div className="text-[11px] font-semibold text-ink truncate">{label}</div>
                <div className="text-[10px] text-faint truncate">{description}</div>
              </div>
            </button>
          );
        })}
      </div>
    </div>
  );
}
