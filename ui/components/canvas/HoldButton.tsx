'use client';

import React, { useEffect, useRef, useState } from 'react';
import { X } from 'lucide-react';

/// A button that only fires after being held for `ms` (mouse, touch, or Enter/Space), so a stray click can't
/// trigger it. A ring fills while holding; letting go early cancels.
export default function HoldButton({ onConfirm, ms = 3000, label }: { onConfirm: () => void; ms?: number; label: string }) {
  const [holding, setHolding] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const start = () => {
    if (timer.current) return;
    setHolding(true);
    timer.current = setTimeout(() => {
      timer.current = null;
      setHolding(false);
      onConfirm();
    }, ms);
  };
  const cancel = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    setHolding(false);
  };
  useEffect(() => cancel, []); // unmount mid-hold: no late fire

  const r = 9;
  const len = 2 * Math.PI * r;
  return (
    <button
      type="button"
      aria-label={`${label} (hold ${ms / 1000} seconds)`}
      title={`Hold ${ms / 1000} s to ${label.toLowerCase()}`}
      // nodrag/stopPropagation: inside a React Flow node, a press must not open or drag the node
      className="nodrag relative w-6 h-6 rounded-full flex items-center justify-center text-muted hover:text-red-700 hover:bg-red-50 select-none touch-none"
      onPointerDown={(e) => {
        e.stopPropagation();
        e.currentTarget.setPointerCapture(e.pointerId);
        start();
      }}
      onPointerUp={cancel}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        if ((e.key === 'Enter' || e.key === ' ') && !e.repeat) {
          e.preventDefault();
          start();
        }
      }}
      onKeyUp={(e) => (e.key === 'Enter' || e.key === ' ') && cancel()}
      onBlur={cancel}
    >
      <svg viewBox="0 0 22 22" className="absolute inset-0 w-full h-full -rotate-90" aria-hidden>
        <circle
          cx="11"
          cy="11"
          r={r}
          fill="none"
          className="stroke-red-600"
          strokeWidth="2"
          strokeLinecap="round"
          strokeDasharray={len}
          strokeDashoffset={holding ? 0 : len}
          style={{ transition: holding ? `stroke-dashoffset ${ms}ms linear` : 'none' }}
        />
      </svg>
      <X className="w-3.5 h-3.5" />
    </button>
  );
}
