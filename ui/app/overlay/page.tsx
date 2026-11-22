'use client';

import React, { useEffect, useState } from 'react';

type ActiveGuide = {
  stepKey: string;
  caption: string;
  detail: string;
  rect: { x: number; y: number; width: number; height: number };
  step: number;
  total: number;
  level: number;
  force: boolean;
};

export default function OverlayPage() {
  const [guide, setGuide] = useState<ActiveGuide | null>(null);

  useEffect(() => {
    document.documentElement.style.background = 'transparent';
    document.body.style.background = 'transparent';

    const refresh = async () => {
      try {
        const r = await fetch('/api/guide');
        if (r.ok) {
          const data = await r.json();
          setGuide(data?.guide ?? null);
        }
      } catch {
        // ignore
      }
    };
    void refresh();

    const es = new EventSource('/api/events');
    es.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        if (msg.type === 'guide') {
          setGuide(msg.guide ?? null);
        }
      } catch {
        // ignore
      }
    };
    return () => es.close();
  }, []);

  if (!guide || (guide.level >= 2 && !guide.force)) {
    return <div className="w-screen h-screen bg-transparent pointer-events-none" />;
  }

  const dpr = typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1;
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1920;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 1080;
  const rawX = guide.rect.x / dpr;
  const rawY = guide.rect.y / dpr;
  const rawW = Math.max(16, guide.rect.width / dpr);
  const rawH = Math.max(16, guide.rect.height / dpr);

  // Center the click beacon on the target, clamped cleanly inside the viewport.
  const cx = Math.round(Math.min(Math.max(20, rawX + rawW / 2), Math.max(20, vw - 20)));
  const cy = Math.round(Math.min(Math.max(20, rawY + rawH / 2), Math.max(20, vh - 20)));

  const showBubble = guide.level === 0 || guide.force;
  const isSubtleOnly = guide.level === 1 && !guide.force;

  // Smartly position the floating tooltip pill so it never clips off-screen.
  const bubbleW = 276;
  const bubbleLeft = Math.round(Math.min(Math.max(12, cx - bubbleW / 2), Math.max(12, vw - bubbleW - 12)));
  const placeAbove = cy + 28 + 104 > vh && cy - 28 - 92 >= 12;
  const bubbleTop = placeAbove
    ? Math.max(12, cy - 100)
    : Math.min(cy + 26, Math.max(12, vh - 104));

  return (
    <div className="fixed inset-0 bg-transparent pointer-events-none overflow-hidden select-none">
      {/* Subtle Animated Click Beacon */}
      <div
        style={{ left: cx, top: cy }}
        className="fixed pointer-events-none"
        aria-hidden="true"
      >
        {/* Expanding concentric click ripples */}
        <span
          className={`absolute left-0 top-0 w-9 h-9 rounded-full border relie-click-ripple ${
            isSubtleOnly ? 'border-sky-400/55' : 'border-sky-400/80'
          }`}
        />
        {!isSubtleOnly && (
          <span className="absolute left-0 top-0 w-9 h-9 rounded-full border border-sky-300/60 relie-click-ripple-delayed" />
        )}

        {/* Crisp center click dot with gentle tap pulse */}
        <span
          className={`absolute left-0 top-0 rounded-full flex items-center justify-center relie-click-tap ${
            isSubtleOnly
              ? 'w-2.5 h-2.5 bg-sky-400/75 shadow-[0_0_8px_rgba(56,189,248,0.55)]'
              : 'w-3.5 h-3.5 bg-sky-400 shadow-[0_0_12px_rgba(56,189,248,0.85)]'
          }`}
        >
          <span className="w-1.5 h-1.5 rounded-full bg-white/95" />
        </span>
      </div>

      {/* Explanation Bubble (Full guidance level 0 or forced) */}
      {showBubble && (
        <div
          style={{ left: bubbleLeft, top: bubbleTop, width: bubbleW }}
          className="fixed px-3 py-2 rounded-xl bg-slate-950/90 backdrop-blur-md border border-sky-400/35 text-slate-100 shadow-[0_8px_24px_rgba(0,0,0,0.45)]"
        >
          <div className="flex items-center justify-between gap-2 text-[10px]">
            <span className="font-semibold uppercase tracking-wider text-sky-300">
              Step {guide.step}/{guide.total}
            </span>
            <span className="text-slate-400">Esc or click to close</span>
          </div>
          <div className="text-xs font-medium mt-0.5 leading-snug">{guide.caption}</div>
          {guide.detail && <div className="text-[11px] text-slate-400 mt-0.5 leading-snug">{guide.detail}</div>}
        </div>
      )}
    </div>
  );
}
