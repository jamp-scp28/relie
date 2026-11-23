'use client';
// Animated robot assistant bust for the floating overlay / island.
// Pure SVG driven by requestAnimationFrame: attributes are written straight to the DOM each frame, so React only
// re-renders when `mode` changes. Every value eases toward its target (cur += (target - cur) * k) so nothing snaps.
//
// Wiring: <RobotFace mode={...} getLevel={() => micOrPlaybackLevel} />
//   mode: recording -> 'listening', waiting on ask() -> 'thinking', TTS playing -> 'speaking',
//         new event -> 'alert' (~1.5s), session done -> 'happy' (~1.5s), error/approval waiting -> 'worried'.
//   getLevel: 0..1 from an AnalyserNode on the mic stream (listening) or playback (cloud TTS).
import { useEffect, useId, useRef, type HTMLAttributes } from 'react';

export type FaceMode = 'idle' | 'listening' | 'thinking' | 'speaking' | 'alert' | 'happy' | 'worried';

type Props = {
  mode: FaceMode;
  /** 0..1 audio level, read every frame (keep it cheap; no state updates). */
  getLevel?: () => number;
  size?: number;
} & Omit<HTMLAttributes<HTMLDivElement>, 'children'>;

const PALETTE: Record<FaceMode, { glow: string; eye: string; core: string }> = {
  idle: { glow: '#38BDF8', eye: '#BAE6FD', core: '#0EA5E9' },
  listening: { glow: '#60A5FA', eye: '#DBEAFE', core: '#3B82F6' },
  thinking: { glow: '#818CF8', eye: '#C7D2FE', core: '#6366F1' },
  speaking: { glow: '#22D3EE', eye: '#CFFAFE', core: '#06B6D4' },
  alert: { glow: '#FBBF24', eye: '#FDE68A', core: '#D97706' },
  happy: { glow: '#34D399', eye: '#A7F3D0', core: '#10B981' },
  worried: { glow: '#FB923C', eye: '#FED7AA', core: '#EA580C' },
};

type Targets = {
  eyeOpen: number;
  gazeX: number;
  gazeY: number;
  mouth: number;
  smile: number;
  brow: number;
  glow: number;
  pupil: number;
};

function targetsFor(mode: FaceMode, level: number, t: number, cursor: { x: number; y: number }): Targets {
  const base: Targets = {
    eyeOpen: 1,
    gazeX: cursor.x * 0.8,
    gazeY: cursor.y * 0.6,
    mouth: 0.04,
    smile: 0.25,
    brow: 0,
    glow: 0.25,
    pupil: 1,
  };
  switch (mode) {
    case 'listening':
      return {
        ...base,
        eyeOpen: 1.12,
        brow: 0.3 + level * 0.55,
        pupil: 1 + level * 0.35,
        glow: 0.45 + level * 0.45,
        smile: 0.15,
      };
    case 'thinking':
      return {
        ...base,
        gazeX: 0.65,
        gazeY: -0.7,
        eyeOpen: 0.82,
        smile: 0,
        brow: 0.18,
        glow: 0.3 + 0.12 * Math.sin(t * 4),
      };
    case 'speaking': {
      // Procedural flap when there's no real level: two detuned sines + slight jitter.
      const flap =
        level > 0.02
          ? level
          : Math.max(0, 0.45 * Math.abs(Math.sin(t * 13)) * (0.6 + 0.4 * Math.sin(t * 3.7)) + (Math.random() - 0.5) * 0.08);
      return {
        ...base,
        mouth: 0.14 + Math.min(1, flap) * 0.86,
        smile: 0.2,
        glow: 0.4 + flap * 0.35,
      };
    }
    case 'alert':
      return {
        ...base,
        eyeOpen: 1.2,
        gazeX: -0.8,
        gazeY: 0.1,
        brow: 0.55,
        mouth: 0.22,
        smile: 0,
        glow: 0.55 + 0.35 * Math.abs(Math.sin(t * 6)),
      };
    case 'happy':
      return { ...base, eyeOpen: 0.35, smile: 0.9, mouth: 0.12, glow: 0.6, gazeY: 0 };
    case 'worried':
      return { ...base, brow: -0.65, smile: -0.5, eyeOpen: 0.92, glow: 0.4 };
    default:
      return base;
  }
}

export default function RobotFace({ mode, getLevel, size = 56, className = '', style, ...rest }: Props) {
  const uid = useId().replace(/:/g, '');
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
    const happyEyes = q<SVGGElement>('[data-happy-eyes]');
    const eyesNormal = q<SVGGElement>('[data-eyes-normal]');
    const brows = [q<SVGLineElement>('[data-brow="l"]'), q<SVGLineElement>('[data-brow="r"]')];
    const mouth = q<SVGPathElement>('[data-mouth]');
    const dots = q<SVGGElement>('[data-dots]');
    const head = q<SVGGElement>('[data-head]');
    const body = q<SVGGElement>('[data-body]');
    const halo = q<SVGCircleElement>('[data-halo]');
    const earBars = [q<SVGLineElement>('[data-ear="l"]'), q<SVGLineElement>('[data-ear="r"]')];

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

    const cur: Targets = {
      eyeOpen: 1,
      gazeX: 0,
      gazeY: 0,
      mouth: 0.04,
      smile: 0.25,
      brow: 0,
      glow: 0.25,
      pupil: 1,
    };
    let nextBlink = performance.now() + 1500 + Math.random() * 3000;
    let blinkUntil = 0;
    let doubleBlinkAt = 0;
    let raf = 0;
    let sleep = 0;
    let lastFrame = 0;

    const BUSY_MS = 33;
    const IDLE_MS = 100;
    const schedule = (now: number) => {
      if (document.visibilityState === 'hidden') return;
      const busy = modeRef.current !== 'idle' || now < blinkUntil + 250 || doubleBlinkAt > 0 || now - lastMoveAt < 800;
      sleep = window.setTimeout(
        () => {
          sleep = 0;
          raf = requestAnimationFrame(frame);
        },
        busy ? BUSY_MS : Math.max(0, Math.min(IDLE_MS, nextBlink - now)),
      );
    };
    const wake = () => {
      if (raf || document.visibilityState === 'hidden') return;
      if (sleep) {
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
      const steps = lastFrame ? Math.min(6, Math.max(0.25, (now - lastFrame) / (1000 / 60))) : 1;
      lastFrame = now;
      const t = now / 1000;
      const m = modeRef.current;
      const level = Math.max(0, Math.min(1, levelRef.current?.() ?? 0));
      const tg = targetsFor(m, level, t, cursor);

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

      // Subtle idle float + breathing + gaze tilt
      const floatY = reduced ? 0 : Math.sin(t * 1.3) * 3.2;
      const breathe = reduced ? 1 : 1 + Math.sin(t * 1.3 + 1) * 0.01;
      const tilt = cur.gazeX * 3.5;
      head.setAttribute('transform', `translate(128 ${100 + floatY}) rotate(${tilt}) scale(${breathe}) translate(-128 -100)`);
      body.setAttribute('transform', `translate(0 ${floatY * 0.35})`);

      // Eyes: happy chevrons when mode === 'happy', sleek visor eyes otherwise
      const isHappy = m === 'happy';
      happyEyes.setAttribute('opacity', isHappy ? '1' : '0');
      eyesNormal.setAttribute('opacity', isHappy ? '0' : '1');

      const eyeH = Math.max(2.5, 28 * cur.eyeOpen);
      [96, 160].forEach((cx, i) => {
        eyes[i].setAttribute('y', String(100 - eyeH / 2));
        eyes[i].setAttribute('height', String(eyeH));
        eyes[i].setAttribute('rx', String(Math.min(11, eyeH / 2)));
        const px = cx + cur.gazeX * 7;
        const py = 100 + cur.gazeY * Math.min(7, eyeH / 3);
        pupils[i].setAttribute('cx', String(px));
        pupils[i].setAttribute('cy', String(py));
        pupils[i].setAttribute('r', String(Math.min(eyeH / 2 - 1, 6.2 * cur.pupil)));

        const lift = cur.brow * 7;
        const inner = cur.brow < 0 ? -cur.brow * 7 : 0;
        const [x1, x2] = i === 0 ? [cx - 13, cx + 11] : [cx - 11, cx + 13];
        const [y1, y2] = i === 0 ? [78 - lift, 78 - lift - inner] : [78 - lift - inner, 78 - lift];
        brows[i].setAttribute('x1', String(x1));
        brows[i].setAttribute('x2', String(x2));
        brows[i].setAttribute('y1', String(y1));
        brows[i].setAttribute('y2', String(y2));
        brows[i].setAttribute('opacity', isHappy ? '0' : String(Math.min(0.9, Math.abs(cur.brow) * 1.5)));
      });

      // Mouth: sleek visor arc that opens cleanly when speaking
      const w = 18;
      const top = 132 - cur.smile * 4;
      const corner = 132 - cur.smile * 7;
      const open = cur.mouth * 16;
      mouth.setAttribute(
        'd',
        `M ${128 - w} ${corner} Q 128 ${top + cur.smile * 8} ${128 + w} ${corner} Q 128 ${top + cur.smile * 8 + open + 2.8} ${128 - w} ${corner} Z`,
      );

      // Thinking dots
      dots.setAttribute('opacity', m === 'thinking' ? '1' : '0');
      if (m === 'thinking') {
        Array.from(dots.children).forEach((d, i) =>
          d.setAttribute('opacity', String(0.25 + 0.75 * Math.max(0, Math.sin(t * 6 - i * 0.9)))),
        );
      }

      halo.setAttribute('opacity', String(0.12 + cur.glow * 0.28));
      halo.setAttribute('r', String(112 + cur.glow * 8));
      earBars.forEach((b) => b.setAttribute('opacity', String(0.55 + cur.glow * 0.45)));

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
  const ids = {
    halo: `rf-halo-${uid}`,
    shell: `rf-shell-${uid}`,
    visor: `rf-visor-${uid}`,
    rim: `rf-rim-${uid}`,
    glass: `rf-glass-${uid}`,
    logo: `rf-logo-${uid}`,
    shadow: `rf-shadow-${uid}`,
    glow: `rf-glow-${uid}`,
  };

  return (
    <div
      ref={rootRef}
      role="img"
      aria-label={`Relie assistant (${mode})`}
      className={`select-none touch-none ${className}`}
      style={{ width: size, height: size, ...style }}
      {...rest}
    >
      <svg ref={svgRef} viewBox="0 0 256 256" width={size} height={size} style={{ overflow: 'visible' }}>
        <defs>
          <radialGradient id={ids.halo}>
            <stop offset="45%" stopColor={c.glow} stopOpacity="0.4" />
            <stop offset="100%" stopColor={c.glow} stopOpacity="0" />
          </radialGradient>

          {/* Brushed titanium / cool slate-silver shell for clear contrast */}
          <linearGradient id={ids.shell} x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stopColor="#E2E8F0" />
            <stop offset="45%" stopColor="#A8B8CE" />
            <stop offset="85%" stopColor="#6E82A0" />
            <stop offset="100%" stopColor="#4B5D78" />
          </linearGradient>

          <linearGradient id={ids.rim} x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.75" />
            <stop offset="100%" stopColor="#94A3B8" stopOpacity="0.2" />
          </linearGradient>

          {/* Deep navy visor so glowing eyes & mouth pop */}
          <radialGradient id={ids.visor} cx="50%" cy="35%" r="65%">
            <stop offset="0%" stopColor="#1B2B48" />
            <stop offset="68%" stopColor="#0E172A" />
            <stop offset="100%" stopColor="#070D19" />
          </radialGradient>

          <linearGradient id={ids.glass} x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stopColor="#7DD3FC" stopOpacity="0.22" />
            <stop offset="100%" stopColor="#7DD3FC" stopOpacity="0" />
          </linearGradient>

          <linearGradient id={ids.logo} gradientUnits="userSpaceOnUse" x1="10" y1="10" x2="90" y2="90">
            <stop offset="0%" stopColor="#FF5A5F" />
            <stop offset="100%" stopColor="#C8102E" />
          </linearGradient>

          <filter id={ids.glow} x="-25%" y="-25%" width="150%" height="150%">
            <feGaussianBlur stdDeviation="2.2" result="blur" />
            <feMerge>
              <feMergeNode in="blur" />
              <feMergeNode in="SourceGraphic" />
            </feMerge>
          </filter>

          <filter id={ids.shadow} x="-15%" y="-15%" width="130%" height="130%">
            <feDropShadow dx="0" dy="5" stdDeviation="5" floodColor="#020617" floodOpacity="0.55" />
          </filter>
        </defs>

        {/* Restrained ambient halo */}
        <circle data-halo cx="128" cy="126" r="112" fill={`url(#${ids.halo})`} style={{ transition: 'fill 300ms' }} />

        {/* Streamlined shoulder bust */}
        <g data-body filter={`url(#${ids.shadow})`}>
          {/* Neck */}
          <rect x="102" y="154" width="52" height="20" rx="8" fill="#475569" stroke="#334155" strokeWidth="2.5" />

          {/* Contoured armored shoulders / collar */}
          <path
            d="M 52 222 C 52 192, 74 172, 102 170 L 154 170 C 182 172, 204 192, 204 222 C 204 228, 198 232, 190 232 L 66 232 C 58 232, 52 228, 52 222 Z"
            fill={`url(#${ids.shell})`}
            stroke="#334155"
            strokeWidth="3"
          />
          {/* Subtle collar bevel */}
          <path
            d="M 78 178 Q 128 188 178 178"
            fill="none"
            stroke="#CBD5E1"
            strokeWidth="1.8"
            strokeLinecap="round"
            opacity="0.65"
          />

          {/* Relie red brain logo chest emblem */}
          <g transform="translate(128, 205)">
            <polygon
              points="0,-20 18,-10 18,10 0,20 -18,10 -18,-10"
              fill="#0E172A"
              stroke="#334155"
              strokeWidth="2.4"
            />
            <g
              transform="scale(0.34) translate(-50, -49)"
              stroke={`url(#${ids.logo})`}
              strokeWidth="7.5"
              strokeLinecap="round"
              strokeLinejoin="round"
              fill="none"
            >
              <path d="M50 15 C42 9 29 12 28 23 C17 24 12 37 18 45 C10 54 15 70 27 71 C29 83 43 88 50 81 C57 88 71 83 73 71 C85 70 90 54 82 45 C88 37 83 24 72 23 C71 12 58 9 50 15 Z" />
              <path d="M50 15 V62" />
              <path d="M18 45 C26 45 31 41 32 35" />
              <path d="M27 71 C29 64 35 60 41 61" />
              <path d="M28 23 C29 28 33 31 38 31" />
              <path d="M50 29 H61 A9.5 9.5 0 0 1 61 48 H50" />
              <path d="M58 48 L73 71" />
            </g>
          </g>
        </g>

        {/* Helmet / Visor Head */}
        <g data-head filter={`url(#${ids.shadow})`}>
          {/* Ear pods */}
          <rect x="20" y="76" width="20" height="50" rx="9" fill={`url(#${ids.shell})`} stroke="#334155" strokeWidth="2.5" />
          <line x1="28" y1="88" x2="28" y2="114" stroke="#0F172A" strokeWidth="5.5" strokeLinecap="round" />
          <line
            data-ear="l"
            x1="28"
            y1="89"
            x2="28"
            y2="113"
            stroke={c.glow}
            strokeWidth="3"
            strokeLinecap="round"
            filter={`url(#${ids.glow})`}
          />

          <rect x="216" y="76" width="20" height="50" rx="9" fill={`url(#${ids.shell})`} stroke="#334155" strokeWidth="2.5" />
          <line x1="228" y1="88" x2="228" y2="114" stroke="#0F172A" strokeWidth="5.5" strokeLinecap="round" />
          <line
            data-ear="r"
            x1="228"
            y1="89"
            x2="228"
            y2="113"
            stroke={c.glow}
            strokeWidth="3"
            strokeLinecap="round"
            filter={`url(#${ids.glow})`}
          />

          {/* Outer shell */}
          <rect x="36" y="32" width="184" height="134" rx="52" fill={`url(#${ids.shell})`} stroke="#334155" strokeWidth="3.2" />
          <rect x="40" y="35" width="176" height="128" rx="49" fill="none" stroke={`url(#${ids.rim})`} strokeWidth="2.2" />

          {/* Visor bezel */}
          <rect
            x="50"
            y="46"
            width="156"
            height="106"
            rx="40"
            fill="#24344F"
            stroke="#53688F"
            strokeWidth="2.2"
          />

          {/* Visor glass */}
          <rect x="55" y="51" width="146" height="96" rx="35" fill={`url(#${ids.visor})`} />

          {/* Subtle top glass reflection */}
          <path
            d="M 76 56 L 180 56 C 190 56, 194 64, 191 72 C 166 80, 90 80, 65 72 C 62 64, 66 56, 76 56 Z"
            fill={`url(#${ids.glass})`}
          />

          {/* Brows */}
          <line data-brow="l" stroke={c.eye} strokeWidth="4" strokeLinecap="round" opacity="0" />
          <line data-brow="r" stroke={c.eye} strokeWidth="4" strokeLinecap="round" opacity="0" />

          {/* Standard visor eyes */}
          <g data-eyes-normal>
            <rect
              data-eye="l"
              x="83"
              y="86"
              width="26"
              height="28"
              rx="10"
              fill={c.eye}
              filter={`url(#${ids.glow})`}
            />
            <rect
              data-eye="r"
              x="147"
              y="86"
              width="26"
              height="28"
              rx="10"
              fill={c.eye}
              filter={`url(#${ids.glow})`}
            />
            <circle data-pupil="l" cx="96" cy="100" r="6.2" fill="#060B16" />
            <circle data-pupil="r" cx="160" cy="100" r="6.2" fill="#060B16" />
          </g>

          {/* Happy chevron eyes (only shown in happy mode) */}
          <g
            data-happy-eyes
            opacity="0"
            fill="none"
            stroke={c.eye}
            strokeWidth="6.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            filter={`url(#${ids.glow})`}
          >
            <polyline points="84,92 104,101 84,110" />
            <polyline points="172,92 152,101 172,110" />
          </g>

          {/* Mouth */}
          <path data-mouth fill={c.eye} opacity="0.92" />

          {/* Thinking dots */}
          <g data-dots opacity="0">
            <circle cx="114" cy="138" r="3" fill={c.eye} />
            <circle cx="128" cy="138" r="3" fill={c.eye} />
            <circle cx="142" cy="138" r="3" fill={c.eye} />
          </g>
        </g>
      </svg>
    </div>
  );
}
