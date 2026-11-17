'use client';
// Animated robot face for the talking agent (replaces the mic button + "Voice" pill as the thing you talk to).
// Pure SVG driven by requestAnimationFrame: attributes are written straight to the DOM each frame, so React only
// re-renders when `mode` changes. Every value eases toward its target (cur += (target - cur) * k) so nothing snaps.
//
// Wiring (VoiceDock): <RobotFace mode={...} getLevel={() => micOrPlaybackLevel} onPointerDown/Up={...} />
//   mode: recording → 'listening', waiting on ask() → 'thinking', TTS playing → 'speaking',
//         new event → 'alert' (~1.5s), session done → 'happy' (~1.5s), error/approval waiting → 'worried'.
//   getLevel: 0..1 from an AnalyserNode on the mic stream (listening) or playback (cloud TTS). Browser
//   speechSynthesis exposes no audio, so without a level the mouth flaps procedurally while speaking.
import { useEffect, useRef, type HTMLAttributes } from 'react';

export type FaceMode = 'idle' | 'listening' | 'thinking' | 'speaking' | 'alert' | 'happy' | 'worried';

type Props = {
  mode: FaceMode;
  /** 0..1 audio level, read every frame (keep it cheap; no state updates). */
  getLevel?: () => number;
  size?: number;
} & Omit<HTMLAttributes<HTMLDivElement>, 'children'>;

const PALETTE: Record<FaceMode, { glow: string; eye: string }> = {
  idle: { glow: '#60A5FA', eye: '#DBEAFE' },
  listening: { glow: '#F87171', eye: '#FEE2E2' },
  thinking: { glow: '#A78BFA', eye: '#EDE9FE' },
  speaking: { glow: '#38BDF8', eye: '#E0F2FE' },
  alert: { glow: '#FBBF24', eye: '#FEF3C7' },
  happy: { glow: '#34D399', eye: '#D1FAE5' },
  worried: { glow: '#FB923C', eye: '#FFEDD5' },
};

type Targets = { eyeOpen: number; gazeX: number; gazeY: number; mouth: number; smile: number; brow: number; glow: number; pupil: number };

function targetsFor(mode: FaceMode, level: number, t: number, cursor: { x: number; y: number }): Targets {
  const base: Targets = { eyeOpen: 1, gazeX: cursor.x * 0.8, gazeY: cursor.y * 0.6, mouth: 0.04, smile: 0.35, brow: 0, glow: 0.3, pupil: 1 };
  switch (mode) {
    case 'listening':
      return { ...base, eyeOpen: 1.15, brow: 0.35 + level * 0.65, pupil: 1 + level * 0.45, glow: 0.5 + level * 0.5, smile: 0.2 };
    case 'thinking':
      return { ...base, gazeX: 0.65, gazeY: -0.75, eyeOpen: 0.8, smile: 0, brow: 0.2, glow: 0.35 + 0.15 * Math.sin(t * 4) };
    case 'speaking': {
      // Procedural flap when there's no real level: two detuned sines + a little noise.
      const flap = level > 0.02 ? level : Math.max(0, 0.45 * Math.abs(Math.sin(t * 13)) * (0.6 + 0.4 * Math.sin(t * 3.7)) + (Math.random() - 0.5) * 0.08);
      return { ...base, mouth: 0.12 + Math.min(1, flap) * 0.88, smile: 0.25, glow: 0.45 + flap * 0.4 };
    }
    case 'alert':
      return { ...base, eyeOpen: 1.25, gazeX: -0.85, gazeY: 0.1, brow: 0.6, mouth: 0.25, smile: 0, glow: 0.6 + 0.4 * Math.abs(Math.sin(t * 6)) };
    case 'happy':
      return { ...base, eyeOpen: 0.35, smile: 1, mouth: 0.18, glow: 0.7, gazeY: 0 };
    case 'worried':
      return { ...base, brow: -0.7, smile: -0.6, eyeOpen: 0.95, glow: 0.45 };
    default:
      return base;
  }
}

export default function RobotFace({ mode, getLevel, size = 56, className = '', style, ...rest }: Props) {
  const rootRef = useRef<HTMLDivElement>(null);
  const svgRef = useRef<SVGSVGElement>(null);
  const modeRef = useRef(mode);
  const levelRef = useRef(getLevel);
  useEffect(() => {
    modeRef.current = mode;
    levelRef.current = getLevel;
  }, [mode, getLevel]);

  useEffect(() => {
    const svg = svgRef.current;
    const root = rootRef.current;
    if (!svg || !root) return;
    const q = <T extends Element>(sel: string) => svg.querySelector(sel) as T;
    const eyes = [q<SVGRectElement>('[data-eye="l"]'), q<SVGRectElement>('[data-eye="r"]')];
    const pupils = [q<SVGCircleElement>('[data-pupil="l"]'), q<SVGCircleElement>('[data-pupil="r"]')];
    const brows = [q<SVGLineElement>('[data-brow="l"]'), q<SVGLineElement>('[data-brow="r"]')];
    const mouth = q<SVGPathElement>('[data-mouth]');
    const dots = q<SVGGElement>('[data-dots]');
    const head = q<SVGGElement>('[data-head]');
    const halo = q<SVGCircleElement>('[data-halo]');
    const tip = q<SVGCircleElement>('[data-tip]');

    const reduced = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
    const cursor = { x: 0, y: 0 };
    let lastMoveAt = 0;
    const onMove = (e: PointerEvent) => {
      if (reduced) return;
      lastMoveAt = performance.now();
      wake();
      const r = root.getBoundingClientRect();
      const dx = (e.clientX - (r.left + r.width / 2)) / 320;
      const dy = (e.clientY - (r.top + r.height / 2)) / 320;
      const m = Math.hypot(dx, dy);
      const k = m > 1 ? 1 / m : 1;
      cursor.x = dx * k;
      cursor.y = dy * k;
    };
    window.addEventListener('pointermove', onMove, { passive: true });

    const cur: Targets = { eyeOpen: 1, gazeX: 0, gazeY: 0, mouth: 0.04, smile: 0.35, brow: 0, glow: 0.3, pupil: 1 };
    let nextBlink = performance.now() + 1500 + Math.random() * 3000;
    let blinkUntil = 0;
    let doubleBlinkAt = 0;
    let raf = 0;
    let sleep = 0;
    let lastFrame = 0;

    // Frame pacing. The face sits on the dashboard all the time, so a plain rAF loop repainted this SVG on every
    // display refresh (144 Hz) forever and kept WebView2's compositor awake even while nothing else moved.
    // Busy (a voice mode, a blink, the cursor moving) -> ~30 fps; idle breathing -> 10 fps; page hidden -> stopped.
    // Between frames the loop sleeps on a timer, not on rAF, so idle frames don't wake the page every vsync.
    const BUSY_MS = 33;
    const IDLE_MS = 100;
    const schedule = (now: number) => {
      if (document.visibilityState === 'hidden') return; // `wake` restarts it on visibilitychange
      const busy = modeRef.current !== 'idle' || now < blinkUntil + 250 || doubleBlinkAt > 0 || now - lastMoveAt < 800;
      sleep = window.setTimeout(() => {
        sleep = 0;
        raf = requestAnimationFrame(frame);
      }, busy ? BUSY_MS : Math.max(0, Math.min(IDLE_MS, nextBlink - now)));
    };
    const wake = () => {
      if (raf || document.visibilityState === 'hidden') return;
      if (sleep) {
        // Already scheduled: only pull an idle wait forward, never push a frame back.
        if (performance.now() - lastFrame < BUSY_MS) return;
        window.clearTimeout(sleep);
        sleep = 0;
      }
      raf = requestAnimationFrame(frame);
    };
    const onVisibility = () => wake();
    document.addEventListener('visibilitychange', onVisibility);

    const frame = (now: number) => {
      raf = 0;
      // Easing is per 60 Hz frame; scale it by the real gap so slower pacing doesn't slow the motion down.
      const steps = lastFrame ? Math.min(6, Math.max(0.25, (now - lastFrame) / (1000 / 60))) : 1;
      lastFrame = now;
      const t = now / 1000;
      const m = modeRef.current;
      const level = Math.max(0, Math.min(1, levelRef.current?.() ?? 0));
      const tg = targetsFor(m, level, t, cursor);

      // Blinks: every 2-6 s, ~140 ms, 20% chance of a double blink. No blinking mid-squint.
      if (now >= nextBlink && m !== 'happy') {
        blinkUntil = now + 140;
        doubleBlinkAt = Math.random() < 0.2 ? now + 300 : 0;
        nextBlink = now + 2000 + Math.random() * 4000;
      }
      if (doubleBlinkAt && now >= doubleBlinkAt) {
        blinkUntil = now + 120;
        doubleBlinkAt = 0;
      }
      if (now < blinkUntil) tg.eyeOpen = 0.06;

      const ease = (k: keyof Targets, f: number) => {
        cur[k] += (tg[k] - cur[k]) * (1 - Math.pow(1 - f, steps));
      };
      ease('eyeOpen', now < blinkUntil ? 0.55 : 0.22);
      ease('gazeX', 0.12);
      ease('gazeY', 0.12);
      ease('mouth', m === 'speaking' ? 0.45 : 0.15);
      ease('smile', 0.12);
      ease('brow', 0.15);
      ease('glow', 0.1);
      ease('pupil', 0.2);

      // Idle life: slow float + breathing scale + a slight head tilt toward the gaze.
      const floatY = reduced ? 0 : Math.sin(t * 1.3) * 2;
      const breathe = reduced ? 1 : 1 + Math.sin(t * 1.3 + 1) * 0.012;
      const tilt = cur.gazeX * 4;
      head.setAttribute('transform', `translate(50 ${50 + floatY}) rotate(${tilt}) scale(${breathe}) translate(-50 -50)`);

      // Eyes (rounded rects whose height follows eyeOpen) + pupils that follow the gaze.
      const eyeH = Math.max(1.2, 16 * cur.eyeOpen);
      [34, 66].forEach((cx, i) => {
        eyes[i].setAttribute('y', String(46 - eyeH / 2));
        eyes[i].setAttribute('height', String(eyeH));
        eyes[i].setAttribute('ry', String(Math.min(6, eyeH / 2)));
        const px = cx + cur.gazeX * 4;
        const py = 46 + cur.gazeY * Math.min(4, eyeH / 3);
        pupils[i].setAttribute('cx', String(px));
        pupils[i].setAttribute('cy', String(py));
        pupils[i].setAttribute('r', String(Math.min(eyeH / 2, 3.6 * cur.pupil)));
        // Brows: positive = raised, negative = worried (inner ends up).
        const lift = cur.brow * 4;
        const inner = cur.brow < 0 ? -cur.brow * 4 : 0;
        const [x1, x2] = i === 0 ? [cx - 7, cx + 6] : [cx - 6, cx + 7];
        const [y1, y2] = i === 0 ? [33 - lift, 33 - lift - inner] : [33 - lift - inner, 33 - lift];
        brows[i].setAttribute('x1', String(x1));
        brows[i].setAttribute('x2', String(x2));
        brows[i].setAttribute('y1', String(y1));
        brows[i].setAttribute('y2', String(y2));
        brows[i].setAttribute('opacity', String(Math.min(1, Math.abs(cur.brow) * 1.6)));
      });

      // Mouth: upper lip curves with smile, lower lip drops with mouth openness.
      const w = 14;
      const top = 68 - cur.smile * 3;
      const corner = 68 - cur.smile * 5;
      const open = cur.mouth * 11;
      mouth.setAttribute(
        'd',
        `M ${50 - w} ${corner} Q 50 ${top + cur.smile * 6} ${50 + w} ${corner} Q 50 ${top + cur.smile * 6 + open + 1.5} ${50 - w} ${corner} Z`,
      );

      // Thinking dots run across under the mouth.
      dots.setAttribute('opacity', m === 'thinking' ? '1' : '0');
      if (m === 'thinking') {
        Array.from(dots.children).forEach((d, i) => d.setAttribute('opacity', String(0.25 + 0.75 * Math.max(0, Math.sin(t * 6 - i * 0.9)))));
      }

      halo.setAttribute('opacity', String(0.15 + cur.glow * 0.55));
      halo.setAttribute('r', String(46 + cur.glow * 3));
      tip.setAttribute('opacity', String(0.5 + cur.glow * 0.5));

      schedule(now);
    };
    raf = requestAnimationFrame(frame);
    return () => {
      cancelAnimationFrame(raf);
      if (sleep) window.clearTimeout(sleep);
      document.removeEventListener('visibilitychange', onVisibility);
      window.removeEventListener('pointermove', onMove);
    };
  }, []);

  const c = PALETTE[mode];
  return (
    <div
      ref={rootRef}
      role="img"
      aria-label={`Relie assistant (${mode})`}
      className={`select-none touch-none ${className}`}
      style={{ width: size, height: size, ...style }}
      {...rest}
    >
      <svg ref={svgRef} viewBox="0 0 100 100" width={size} height={size} style={{ overflow: 'visible' }}>
        <defs>
          <radialGradient id="rf-halo">
            <stop offset="55%" stopColor={c.glow} stopOpacity="0.55" />
            <stop offset="100%" stopColor={c.glow} stopOpacity="0" />
          </radialGradient>
          <linearGradient id="rf-head" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#1E293B" />
            <stop offset="100%" stopColor="#0B1220" />
          </linearGradient>
        </defs>
        <circle data-halo cx="50" cy="52" r="46" fill="url(#rf-halo)" style={{ transition: 'fill 300ms' }} />
        <g data-head>
          {/* antenna */}
          <line x1="50" y1="18" x2="50" y2="9" stroke="#475569" strokeWidth="2.5" strokeLinecap="round" />
          <circle data-tip cx="50" cy="7.5" r="3.5" fill={c.glow} />
          {/* ears */}
          <rect x="11" y="42" width="6" height="16" rx="3" fill="#334155" />
          <rect x="83" y="42" width="6" height="16" rx="3" fill="#334155" />
          {/* head + visor */}
          <rect x="16" y="18" width="68" height="66" rx="22" fill="url(#rf-head)" stroke={c.glow} strokeOpacity="0.55" strokeWidth="1.5" />
          <rect x="22" y="27" width="56" height="50" rx="16" fill="#020617" opacity="0.65" />
          {/* brows */}
          <line data-brow="l" stroke={c.eye} strokeWidth="2.2" strokeLinecap="round" opacity="0" />
          <line data-brow="r" stroke={c.eye} strokeWidth="2.2" strokeLinecap="round" opacity="0" />
          {/* eyes */}
          <rect data-eye="l" x="27" y="38" width="14" height="16" rx="6" fill={c.eye} style={{ filter: `drop-shadow(0 0 3px ${c.glow})` }} />
          <rect data-eye="r" x="59" y="38" width="14" height="16" rx="6" fill={c.eye} style={{ filter: `drop-shadow(0 0 3px ${c.glow})` }} />
          <circle data-pupil="l" cx="34" cy="46" r="3.6" fill="#0F172A" />
          <circle data-pupil="r" cx="66" cy="46" r="3.6" fill="#0F172A" />
          {/* mouth */}
          <path data-mouth fill={c.eye} opacity="0.9" />
          <g data-dots opacity="0">
            <circle cx="43" cy="76" r="1.6" fill={c.eye} />
            <circle cx="50" cy="76" r="1.6" fill={c.eye} />
            <circle cx="57" cy="76" r="1.6" fill={c.eye} />
          </g>
        </g>
      </svg>
    </div>
  );
}
