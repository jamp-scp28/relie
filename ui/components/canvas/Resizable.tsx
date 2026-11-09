'use client';
import React, { useCallback, useEffect, useRef, useState } from 'react';

/**
 * A side panel's width in px: dragged by a ResizeHandle, clamped to [min, max], remembered on this device.
 * `side`: where the panel sits relative to its handle ('left' grows when dragged right, 'right' grows when dragged left).
 */
export function useResizable(key: string, initial: number, min: number, max: number, side: 'left' | 'right') {
  const [width, setWidth] = useState(initial);
  const widthRef = useRef(initial);
  const clamp = useCallback((w: number) => Math.round(Math.min(max, Math.max(min, w))), [min, max]);
  const set = useCallback(
    (w: number, save: boolean) => {
      widthRef.current = clamp(w);
      setWidth(widthRef.current);
      if (save) {
        try {
          localStorage.setItem(key, String(widthRef.current));
        } catch {}
      }
    },
    [clamp, key]
  );

  useEffect(() => {
    try {
      const saved = Number(localStorage.getItem(key));
      if (saved) set(saved, false);
    } catch {}
  }, [key, set]);

  const onPointerDown = useCallback(
    (e: React.PointerEvent) => {
      e.preventDefault();
      const x0 = e.clientX;
      const w0 = widthRef.current;
      const move = (ev: PointerEvent) => set(side === 'left' ? w0 + ev.clientX - x0 : w0 - (ev.clientX - x0), false);
      const up = () => {
        window.removeEventListener('pointermove', move);
        window.removeEventListener('pointerup', up);
        document.body.style.cursor = '';
        document.body.style.userSelect = '';
        set(widthRef.current, true);
      };
      document.body.style.cursor = 'col-resize';
      document.body.style.userSelect = 'none';
      window.addEventListener('pointermove', move);
      window.addEventListener('pointerup', up);
    },
    [set, side]
  );

  const onKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      const step = e.shiftKey ? 64 : 16;
      const grow = side === 'left' ? 'ArrowRight' : 'ArrowLeft';
      const shrink = side === 'left' ? 'ArrowLeft' : 'ArrowRight';
      if (e.key === grow) set(widthRef.current + step, true);
      else if (e.key === shrink) set(widthRef.current - step, true);
      else return;
      e.preventDefault();
    },
    [set, side]
  );

  const handle = {
    onPointerDown,
    onKeyDown,
    onDoubleClick: () => set(initial, true),
    'aria-valuenow': width,
    'aria-valuemin': min,
    'aria-valuemax': max,
  };
  return { width, handle };
}

/** The drag strip between two columns (wide screens only; stacked layouts don't resize). */
export function ResizeHandle({ label, ...props }: { label: string } & ReturnType<typeof useResizable>['handle']) {
  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      tabIndex={0}
      title={`${label}: drag (or ←/→) to resize, double-click to reset`}
      className="group hidden lg:flex w-3 shrink-0 self-stretch cursor-col-resize items-center justify-center focus:outline-none"
      {...props}
    >
      <span className="h-12 w-1 rounded-full bg-line transition-colors group-hover:bg-azure-line group-focus-visible:bg-azure group-active:bg-azure" />
    </div>
  );
}
