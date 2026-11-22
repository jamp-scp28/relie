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
  const x = Math.round(guide.rect.x / dpr);
  const y = Math.round(guide.rect.y / dpr);
  const w = Math.max(24, Math.round(guide.rect.width / dpr));
  const h = Math.max(24, Math.round(guide.rect.height / dpr));
  const showBubble = guide.level === 0 || guide.force;

  return (
    <div className="fixed inset-0 bg-transparent pointer-events-none overflow-hidden select-none">
      {/* Target Lasso / Ring */}
      <div
        style={{ left: x - 4, top: y - 4, width: w + 8, height: h + 8 }}
        className={`fixed rounded-xl transition-all duration-200 ${
          guide.level === 1 && !guide.force
            ? 'border-2 border-sky-400/75 shadow-[0_0_16px_rgba(56,189,248,0.45)]'
            : 'border-2 border-sky-400 shadow-[0_0_24px_rgba(56,189,248,0.65)] animate-pulse'
        }`}
      />

      {/* Explanation Bubble (Full guidance level 0 only) */}
      {showBubble && (
        <div
          style={{ left: Math.max(12, x), top: y + h + 12 }}
          className="fixed max-w-xs px-3 py-2 rounded-xl bg-slate-950/95 border border-sky-400/50 text-slate-100 shadow-2xl"
        >
          <div className="text-[10px] font-semibold uppercase tracking-wider text-sky-300">
            Step {guide.step}/{guide.total}
          </div>
          <div className="text-xs font-medium mt-0.5">{guide.caption}</div>
          {guide.detail && <div className="text-[11px] text-slate-400 mt-0.5">{guide.detail}</div>}
        </div>
      )}
    </div>
  );
}
