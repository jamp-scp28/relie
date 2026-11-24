'use client';

import React, { useState } from 'react';
import { Check } from 'lucide-react';

interface ThemeOption {
  id: '' | 'navy' | 'soft-blue';
  label: string;
  tone: string;
  swatches: [string, string, string];
}

const THEMES: ThemeOption[] = [
  {
    id: '',
    label: 'Beige',
    tone: 'Default',
    swatches: ['#e8dcc4', '#f2e9d8', '#e8912d'],
  },
  {
    id: 'navy',
    label: 'Midnight Navy',
    tone: 'Dark',
    swatches: ['#001B2B', '#002941', '#FD6E6E'],
  },
  {
    id: 'soft-blue',
    label: 'Midnight Day',
    tone: 'Soft Blue',
    swatches: ['#B9D3DE', '#DCEAF0', '#0A3D5C'],
  },
];

function readCurrentTheme(): '' | 'navy' | 'soft-blue' {
  if (typeof document === 'undefined') return '';
  const raw = document.documentElement.dataset.theme ?? '';
  if (raw === 'navy') return 'navy';
  if (raw === 'soft-blue' || raw === 'midnight-day') return 'soft-blue';
  return '';
}

/** Color theme: applies instantly, remembered on this device (app/layout.tsx re-applies it before first paint). */
export default function ThemeSelect() {
  const [theme, setTheme] = useState<'' | 'navy' | 'soft-blue'>(readCurrentTheme);

  const pick = (t: '' | 'navy' | 'soft-blue') => {
    setTheme(t);
    if (t) document.documentElement.dataset.theme = t;
    else delete document.documentElement.dataset.theme;
    try {
      localStorage.setItem('relie-theme', t);
    } catch {}
  };

  return (
    <div className="rounded-lg border border-line bg-card px-2.5 py-2 space-y-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] font-medium text-muted">Theme</span>
        <span className="text-[10px] text-faint">Applies instantly on this device</span>
      </div>
      <div role="radiogroup" aria-label="Color theme" className="grid grid-cols-3 gap-1.5">
        {THEMES.map((opt) => {
          const active = theme === opt.id;
          return (
            <button
              key={opt.id || 'beige'}
              type="button"
              role="radio"
              aria-checked={active}
              onClick={() => pick(opt.id)}
              className={`group relative flex flex-col items-start gap-1.5 rounded-lg border px-2 py-2 text-left transition cursor-pointer ${
                active
                  ? 'border-azure bg-azure-soft/60 ring-1 ring-azure/40'
                  : 'border-line bg-paper/60 hover:bg-paper hover:border-azure-line'
              }`}
            >
              <div className="flex w-full items-center justify-between gap-1">
                <span className="flex items-center -space-x-1" aria-hidden="true">
                  {opt.swatches.map((hex, i) => (
                    <span
                      key={hex}
                      className="h-4 w-4 rounded-full border border-black/15 shadow-xs"
                      style={{ backgroundColor: hex, zIndex: 3 - i }}
                    />
                  ))}
                </span>
                {active && <Check className="h-3.5 w-3.5 text-azure shrink-0" />}
              </div>
              <div className="min-w-0 w-full">
                <div className="text-[11px] font-semibold text-ink truncate">{opt.label}</div>
                <div className="text-[10px] text-faint truncate">{opt.tone}</div>
              </div>
            </button>
          );
        })}
      </div>
    </div>
  );
}
