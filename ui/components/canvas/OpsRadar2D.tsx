'use client';

/**
 * OpsRadar2D: the flat twin of the 3D operations table (OpsStage), seen straight from above.
 *
 * Same layout (opsLayout.ts), colors and behavior as the 3D map, drawn as SVG:
 * - Sector zones on a grid, each an open circular scope (now / working / open rings, crosshair, sweep).
 * - Goals on their ring with the same markers: halo, ripples, beam emitter for working goals, target rings
 *   for "needs you", a lock square on the selected goal; chat dots orbit a goal once its sector is entered.
 * - Overview shows sector tags only; clicking a sector glides and zooms into it, revealing goal tags,
 *   hover cards and chat dots. Scrolling out of a sector returns to the overview, like the 3D camera.
 * - The camera (viewBox) and the DOM labels are moved imperatively in one rAF loop that only runs during
 *   a glide, a wheel zoom or a drag; React only re-renders when data or hover changes. Ambient motion is
 *   CSS transform/opacity animation, paused while a card is open, the page is hidden or the window has
 *   been in the background for a minute.
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { CosmicBody, CosmicMoon } from './CosmicStage';
import {
  DONE_GREEN,
  NEED_AMBER,
  RUN_BLUE,
  SCOPE_R,
  STATUS_COLOR,
  WAVE_DONE,
  WAVE_RUN,
  ago,
  focusHubRadius,
  layoutZones,
  placeBodies,
  placeSessions,
  placeSideHubBox,
  splitSideHubGoals,
  statusColor,
  statusOf,
  zoneTint,
  type PlacedSession,
  type Zone,
} from './opsLayout';

type Props = {
  bodies: CosmicBody[];
  sectors: string[];
  focusSector?: string | null;
  onSector?: (name: string) => void;
  onResetFocus?: () => void;
  unsortedCount: number;
  anyRunning: boolean;
  /** A card is open over the map: stop interaction and pause the ambient motion. */
  parked?: boolean;
  onSelect: (id: string) => void;
  onOpenSession?: (sessionId: string) => void;
  /** The intake pad (Unsorted). */
  onSun: () => void;
};

// ---- Visual helpers ---------------------------------------------------------------------------------------

/** The 3D map multiplies colors past 1 and lets Bloom spread them; flat, the same idea is a whiter tint. */
function lighten(hex: string, k: number): string {
  if (k <= 1) return hex;
  const t = Math.min(0.85, (k - 1) * 0.4);
  const n = parseInt(hex.slice(1), 16);
  const ch = (v: number) => Math.round(v + (255 - v) * t);
  const r = ch((n >> 16) & 255);
  const g = ch((n >> 8) & 255);
  const b = ch(n & 255);
  return `#${((1 << 24) | (r << 16) | (g << 8) | b).toString(16).slice(1)}`;
}

const SLATE = '#64748B';
const GLOW_COLORS = Array.from(new Set([...Object.values(STATUS_COLOR), WAVE_RUN, WAVE_DONE, SLATE, '#E0F2FE']));
const glowId = (hex: string) => `ops2d-glow-${hex.slice(1).toLowerCase()}`;

/** Animations scale/rotate around the element's own center (circles drawn at the local origin). */
const SPIN_ORIGIN = { transformBox: 'fill-box', transformOrigin: 'center' } as const;
type CSSVars = React.CSSProperties & Record<`--${string}`, string | number>;

function wedge(r: number, a0: number, a1: number): string {
  const p = (a: number) => `${(Math.cos(a) * r).toFixed(4)} ${(Math.sin(a) * r).toFixed(4)}`;
  return `M 0 0 L ${p(a0)} A ${r} ${r} 0 0 1 ${p(a1)} Z`;
}

function arcPath(r: number, a0: number, a1: number): string {
  const p = (a: number) => `${(Math.cos(a) * r).toFixed(4)} ${(Math.sin(a) * r).toFixed(4)}`;
  return `M ${p(a0)} A ${r} ${r} 0 ${a1 - a0 > Math.PI ? 1 : 0} 1 ${p(a1)}`;
}

function hexagon(r: number): string {
  return Array.from({ length: 6 }, (_, i) => {
    const a = (i * Math.PI) / 3;
    return `${(Math.cos(a) * r).toFixed(4)},${(Math.sin(a) * r).toFixed(4)}`;
  }).join(' ');
}

// Calm, deterministic screen-space starfield (the sky does not move with the map, like the 3D dome).
const STARS = Array.from({ length: 110 }, (_, i) => {
  const x = ((i * 0.61803398875 + 0.11) % 1) * 100;
  const y = ((i * 0.38196601125 + ((i * 7) % 23) * 0.04348) % 1) * 100;
  const r = i % 13 === 0 ? 1.1 : i % 5 === 0 ? 0.8 : 0.55;
  const o = i % 13 === 0 ? 0.55 : 0.16 + (i % 4) * 0.06;
  return { i, x, y, r, o, twinkle: i % 9 === 0, delay: ((i * 1.7) % 7).toFixed(2) };
});

// ---- World pieces (world units are the 3D map's: x right, y = the 3D z axis, toward the viewer) -------------

function Halo({ color, r, strength, pulse }: { color: string; r: number; strength: number; pulse?: number }) {
  return (
    <circle
      r={r}
      fill={`url(#${glowId(color)})`}
      opacity={pulse ? undefined : strength}
      className={pulse ? 'ops2d-pulse' : undefined}
      style={pulse ? ({ '--lo': strength * 0.5, '--hi': strength, '--dur': `${((Math.PI * 2) / pulse).toFixed(2)}s` } as CSSVars) : undefined}
      pointerEvents="none"
    />
  );
}

function Ripple({ color, period, max, base, delay = 0 }: { color: string; period: number; max: number; base: number; delay?: number }) {
  return (
    <circle
      r={base * 1.06}
      fill="none"
      stroke={lighten(color, 1.8)}
      strokeWidth={base * 0.12}
      className="ops2d-ripple"
      style={{ ...SPIN_ORIGIN, '--dur': `${period}s`, '--max': max, '--delay': `${delay}s` } as CSSVars}
      pointerEvents="none"
    />
  );
}

function Sweep({ r, color, speed }: { r: number; color: string; speed: number }) {
  const c = lighten(color, 1.4);
  return (
    <g className="ops2d-spin" style={{ ...SPIN_ORIGIN, '--dur': `${((Math.PI * 2) / speed).toFixed(2)}s` } as CSSVars} pointerEvents="none">
      {/* Full-size invisible disk: keeps the group's box centered so it spins around the zone center. */}
      <circle r={r} fill="none" />
      {[0.2, 0.14, 0.09, 0.05, 0.025].map((o, i) => (
        <path key={i} d={wedge(r, -(i + 1) * 0.12, -i * 0.12)} fill={c} opacity={o * 1.25} />
      ))}
      <line x1={0} y1={0} x2={r} y2={0} stroke={c} strokeOpacity={0.7} className="ops2d-hair" />
    </g>
  );
}

const BEAM_BASE = 0.075;

/** The working goal's light column, seen from above: a hot core, a breathing glow and the spinning emitter. */
function Beam({ color }: { color: string }) {
  const ec = lighten(color, 2);
  const b = BEAM_BASE;
  return (
    <g pointerEvents="none">
      <circle
        r={b * 3.2}
        fill={`url(#${glowId(color)})`}
        className="ops2d-pulse"
        style={{ '--lo': 0.45, '--hi': 0.9, '--dur': '1.25s' } as CSSVars}
      />
      <g className="ops2d-spin" style={{ ...SPIN_ORIGIN, '--dur': '7.85s' } as CSSVars}>
        <circle r={b * 1.7} fill="none" />
        <polygon points={hexagon(b * 1.075)} fill="none" stroke={ec} strokeWidth={b * 0.35} strokeOpacity={0.9} strokeLinejoin="round" />
        <path d={arcPath(b * 1.65, 0, Math.PI * 1.3)} fill="none" stroke={ec} strokeWidth={b * 0.1} strokeOpacity={0.5} />
      </g>
      <circle r={b * 0.35} fill="#F0F9FF" />
    </g>
  );
}

function ZoneFloor({
  zone,
  dim,
  focused,
  hovered,
  onHover,
  onSelect,
}: {
  zone: Zone;
  dim: boolean;
  focused: boolean;
  hovered: boolean;
  onHover: (h: boolean) => void;
  onSelect: () => void;
}) {
  const tint = zoneTint(zone);
  const quiet = zone.bodies.length === 0;
  const k = dim ? 0.16 : 1;
  const ringC = lighten(focused ? '#BAE6FD' : '#7DD3FC', focused ? 1.5 : 1.1);
  const R = SCOPE_R.idle;
  return (
    <g transform={`translate(${zone.cx} ${zone.cz})`}>
      <circle
        r={R + 0.35}
        fill={tint}
        fillOpacity={(focused ? 0.075 : hovered ? 0.055 : quiet ? 0.012 : 0.025) * k}
        className="cursor-pointer"
        style={{ transition: 'fill-opacity 220ms ease' }}
        onClick={(e) => {
          e.stopPropagation();
          onSelect();
        }}
        onPointerEnter={() => onHover(true)}
        onPointerLeave={() => onHover(false)}
      />
      {(focused || hovered) && <Halo color={tint} r={R + 0.45} strength={(focused ? 0.42 : 0.26) * k} />}
      <g pointerEvents="none" stroke={ringC}>
        {(['now', 'run', 'idle'] as const).map((ring) => (
          <circle key={ring} r={SCOPE_R[ring]} fill="none" strokeOpacity={(focused ? 0.6 : 0.32) * k} className="ops2d-hair" />
        ))}
        <line x1={-R * 1.075} x2={R * 1.075} y1={0} y2={0} strokeOpacity={(focused ? 0.3 : 0.16) * k} className="ops2d-hair" />
        <line y1={-R * 1.075} y2={R * 1.075} x1={0} x2={0} strokeOpacity={(focused ? 0.3 : 0.16) * k} className="ops2d-hair" />
      </g>
      {!dim && !quiet && <Sweep r={R + 0.04} color={tint} speed={zone.working > 0 ? 1.4 : 0.5} />}
      {focused && (
        <circle r={R + 0.19} fill="none" stroke={lighten(RUN_BLUE, 1.8)} strokeWidth={0.02} strokeOpacity={0.85} pointerEvents="none" />
      )}
    </g>
  );
}

function SessionNode2D({
  session,
  held,
  interactive,
  onOpen,
  onHover,
}: {
  session: PlacedSession;
  held: boolean;
  interactive: boolean;
  onOpen?: (sessionId: string) => void;
  onHover: (m: CosmicMoon | null) => void;
}) {
  const { moon, goalX, goalZ, cx, cz, x, z } = session;
  const color = moon.running
    ? moon.wave
      ? WAVE_RUN
      : RUN_BLUE
    : moon.error
      ? STATUS_COLOR.error
      : moon.unseen
        ? moon.wave
          ? WAVE_DONE
          : DONE_GREEN
        : '#7DD3FC';
  const ringC = lighten(color, held ? 2.0 : moon.running || moon.unseen ? 1.6 : 1.15);
  const coreC = moon.running
    ? moon.wave
      ? '#FFE4E6'
      : '#E0F2FE'
    : moon.error
      ? '#FECACA'
      : moon.unseen
        ? moon.wave
          ? '#F3E8FF'
          : '#A7F3D0'
        : '#FDE68A';

  return (
    <g>
      {/* Curved dotted link from goal to session character */}
      <path
        d={`M ${goalX.toFixed(4)} ${goalZ.toFixed(4)} Q ${cx.toFixed(4)} ${cz.toFixed(4)} ${x.toFixed(4)} ${z.toFixed(4)}`}
        fill="none"
        stroke={ringC}
        strokeWidth={held ? 0.016 : 0.011}
        strokeOpacity={held ? 0.92 : 0.5}
        strokeDasharray="0.03 0.04"
        strokeLinecap="round"
        pointerEvents="none"
      />
      <g transform={`translate(${x.toFixed(4)} ${z.toFixed(4)})`}>
        <g
          className={moon.running ? 'ops2d-breathe' : undefined}
          style={{
            transform: `scale(${held ? 1.24 : 1})`,
            transition: 'transform 160ms ease-out',
            ...(moon.running ? ({ ...SPIN_ORIGIN, '--dur': '1.8s' } as CSSVars) : {}),
          }}
          pointerEvents="none"
        >
          {/* Dark backing disc */}
          <circle r={0.088} fill="#050914" fillOpacity={0.86} />
          {/* Glowing outer ring */}
          <circle r={0.088} fill="none" stroke={ringC} strokeWidth={0.016} strokeOpacity={held ? 1 : 0.84} />
          {/* Inner character/agent emblem: head + shoulders arc */}
          <circle cx={0} cy={-0.018} r={0.02} fill={coreC} />
          <path
            d="M -0.038 0.03 A 0.038 0.032 0 0 1 0.038 0.03"
            fill="none"
            stroke={coreC}
            strokeWidth={0.015}
            strokeLinecap="round"
          />
        </g>
        <circle
          r={0.135}
          fill="transparent"
          className={interactive && onOpen ? 'cursor-pointer' : undefined}
          onClick={(e) => {
            if (!interactive || !onOpen) return;
            e.stopPropagation();
            onOpen(moon.id);
          }}
          onPointerEnter={() => interactive && onHover(moon)}
          onPointerLeave={() => onHover(null)}
        />
      </g>
    </g>
  );
}

function GoalMarker({
  body,
  zoneName,
  position,
  hover,
  interactive,
  dim,
  inFocus,
  onSelect,
  onFocusSector,
  setHoverId,
}: {
  body: CosmicBody;
  zoneName: string;
  position: [number, number];
  hover: boolean;
  interactive: boolean;
  dim: boolean;
  inFocus: boolean;
  onSelect: (id: string) => void;
  onFocusSector?: (sec: string) => void;
  setHoverId: (id: string | null) => void;
}) {
  const status = statusOf(body);
  const color = statusColor(status, body.wave);
  const runColor = body.wave ? WAVE_RUN : RUN_BLUE;
  const doneColor = body.wave ? WAVE_DONE : DONE_GREEN;
  const s = status === 'now' ? 0.055 : status === 'open' ? 0.045 : 0.05;
  const hot = hover || body.locked;
  const glow = lighten(color, status === 'open' ? 1.15 : 1.8);
  const fade = dim ? 0.25 : 1;

  return (
    <g transform={`translate(${position[0].toFixed(4)} ${position[1].toFixed(4)})`}>
      {!dim && (
        <Halo
          color={color}
          r={(status === 'now' ? 0.95 : status === 'open' ? 0.5 : 0.7) / 2}
          strength={status === 'now' ? 0.85 : status === 'error' ? 0.5 : status === 'open' ? 0.28 : 0.6}
          pulse={status === 'now' ? 2.2 : 0}
        />
      )}
      {!dim && body.running && <Ripple color={runColor} period={2.2} max={2.6} base={BEAM_BASE} />}
      {!dim && status === 'now' && (
        <g pointerEvents="none" stroke={lighten(NEED_AMBER, 1.6)} fill="none">
          {[2.6, 3.6, 4.8].map((m, i) => (
            <circle key={m} r={s * m + 0.004} strokeWidth={0.008} strokeOpacity={0.7 - i * 0.18} />
          ))}
        </g>
      )}
      {!dim && status === 'now' && (
        <Ripple color={NEED_AMBER} period={2.6} max={3.4} base={s * 1.6} delay={body.running ? 1.1 : 0} />
      )}
      {!dim && status === 'done' && <Ripple color={doneColor} period={2.6} max={2.4} base={s * 1.5} />}

      <g pointerEvents="none" style={{ transform: `scale(${hot ? 1.35 : 1})`, transition: 'transform 180ms ease-out' }}>
        <circle r={s} fill={glow} opacity={fade} />
        <circle r={s * 1.8} fill="none" stroke={glow} strokeWidth={s * 0.2} strokeOpacity={0.75 * fade} />
      </g>
      {!dim && body.running && <Beam color={runColor} />}
      {body.locked && (
        <rect
          x={-s * 2.32}
          y={-s * 2.32}
          width={s * 4.64}
          height={s * 4.64}
          fill="none"
          stroke="#FFFFFF"
          strokeWidth={s * 0.15}
          pointerEvents="none"
        />
      )}

      {/* Hit area: a click on the goal selects it (or enters its sector first). */}
      <circle
        r={inFocus ? s * 2.1 : 0.19}
        fill="transparent"
        className={interactive ? 'cursor-pointer' : undefined}
        onClick={(e) => {
          if (!interactive) return;
          e.stopPropagation();
          if (!inFocus) onFocusSector?.(zoneName);
          else onSelect(body.id);
        }}
        onPointerEnter={() => {
          if (interactive && inFocus) setHoverId(body.id);
        }}
        onPointerLeave={() => {
          if (inFocus) setHoverId(null);
        }}
      />
    </g>
  );
}

function IntakePad({ y, count, interactive, onClick }: { y: number; count: number; interactive: boolean; onClick: () => void }) {
  const has = count > 0;
  const c = has ? lighten(NEED_AMBER, 1.6) : SLATE;
  const side = 0.266 * Math.SQRT2;
  return (
    <g transform={`translate(0 ${y})`}>
      {has && <Ripple color={NEED_AMBER} period={3} max={2.2} base={0.16} />}
      <circle r={0.17} fill="none" stroke={c} strokeWidth={0.02} strokeOpacity={has ? 0.9 : 0.4} pointerEvents="none" />
      <rect x={-side / 2} y={-side / 2} width={side} height={side} fill="none" stroke={c} strokeWidth={0.012} strokeOpacity={has ? 0.6 : 0.25} pointerEvents="none" />
      <circle
        r={0.3}
        fill="transparent"
        className={interactive && has ? 'cursor-pointer' : undefined}
        onClick={(e) => {
          if (!interactive || !has) return;
          e.stopPropagation();
          onClick();
        }}
      />
    </g>
  );
}

// ---- Camera ------------------------------------------------------------------------------------------------

type Cam = { x: number; y: number; span: number }; // span = visible world width
const GLIDE_RATE = 6.5;
const DRAG_PX = 4;
const BLUR_FREEZE_MS = 60_000;

export default function OpsRadar2D({
  bodies,
  sectors,
  focusSector = null,
  onSector,
  onResetFocus,
  unsortedCount,
  anyRunning,
  parked = false,
  onSelect,
  onOpenSession,
  onSun,
}: Props) {
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [hoverMoon, setHoverMoon] = useState<CosmicMoon | null>(null);
  const [hoverSector, setHoverSector] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [frozen, setFrozen] = useState(false);

  const resetFocus = useCallback(() => {
    if (onResetFocus) onResetFocus();
    else if (focusSector) onSector?.(focusSector);
  }, [onResetFocus, onSector, focusSector]);

  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(t);
  }, []);

  const { zones, w, d } = useMemo(() => layoutZones(sectors, bodies), [sectors, bodies]);
  const places3d = useMemo(() => {
    const m = new Map<string, [number, number, number]>();
    for (const z of zones) for (const [id, p] of placeBodies(z)) m.set(id, p);
    return m;
  }, [zones]);
  const places = useMemo(() => {
    const m = new Map<string, [number, number]>();
    for (const [id, p] of places3d) m.set(id, [p[0], p[2]]);
    return m;
  }, [places3d]);
  const focusedZone = useMemo(
    () => (focusSector ? zones.find((z) => z.name.toLowerCase() === focusSector.toLowerCase()) ?? null : null),
    [zones, focusSector]
  );
  const focusedSessions = useMemo(
    () => (focusedZone ? placeSessions(focusedZone, places3d) : []),
    [focusedZone, places3d]
  );
  const sideHub = useMemo(
    () => (focusedZone ? splitSideHubGoals(focusedZone, places3d) : { left: [], right: [] }),
    [focusedZone, places3d]
  );
  const intakeY = d / 2 + 1.2;
  const groundR = Math.max(30, Math.max(w, d) * 1.6);
  const isDim = (sector: string) => focusSector != null && focusSector.toLowerCase() !== sector.toLowerCase();
  const interactive = !parked;

  // World anchor of every DOM label, read by the camera loop.
  const labelPos = useMemo(() => {
    const m = new Map<string, [number, number]>();
    m.set('__intake', [0, intakeY + 0.3]);
    m.set('__empty', [0, 0]);
    for (const z of zones) m.set('__zone_' + z.name, [z.cx, z.cz - (SCOPE_R.idle + 0.28)]);
    for (const [id, p] of places) m.set(id, p);
    return m;
  }, [zones, places, intakeY]);
  const labelPosRef = useRef(labelPos);
  const focusRef = useRef(focusSector);
  const parkedRef = useRef(parked);
  const resetRef = useRef(resetFocus);
  const leaderRefs = useRef(new Map<string, { path: SVGPathElement; dot: SVGCircleElement }>());
  const hubItemRefs = useRef(new Map<string, HTMLButtonElement>());
  const hubSides = useRef(new Map<string, 'left' | 'right'>());
  const hubContainerRefs = useRef<{ left: HTMLDivElement | null; right: HTMLDivElement | null }>({
    left: null,
    right: null,
  });
  const focusRingRef = useRef<{ cx: number; cz: number; r: number } | null>(null);
  focusRingRef.current = focusedZone
    ? { cx: focusedZone.cx, cz: focusedZone.cz, r: focusHubRadius(focusedSessions.length) }
    : null;

  useLayoutEffect(() => {
    const m = hubSides.current;
    m.clear();
    for (const b of sideHub.left) m.set(b.id, 'left');
    for (const b of sideHub.right) m.set(b.id, 'right');
  }, [sideHub]);

  // ---- camera state lives in refs: moving it never re-renders React ----
  const rootRef = useRef<HTMLDivElement>(null);
  const svgRef = useRef<SVGSVGElement>(null);
  const size = useRef({ w: 1, h: 1 });
  const cam = useRef<Cam>({ x: 0, y: 0, span: 10 });
  const goal = useRef<Cam>({ x: 0, y: 0, span: 10 });
  const placed = useRef(false); // first layout snaps instead of gliding in
  const free = useRef(false); // the user zoomed or dragged: don't re-fit until focus changes
  const arrived = useRef(false);
  const raf = useRef(0);
  const hoverIdRef = useRef(hoverId);

  const fz = focusSector ? zones.find((z) => z.name.toLowerCase() === focusSector.toLowerCase()) : undefined;
  const fx = fz?.cx ?? null;
  const fzz = fz?.cz ?? null;

  const fit = useCallback((bw: number, bh: number) => {
    const aspect = size.current.w / Math.max(1, size.current.h);
    return Math.max(bw, bh * aspect);
  }, []);
  const overviewTop = -d / 2 - 0.5;
  const overviewBottom = intakeY + 0.7;
  const overviewCam = useCallback(
    (): Cam => ({ x: 0, y: (overviewTop + overviewBottom) / 2, span: fit((w + 0.8) * 1.12, (overviewBottom - overviewTop) * 1.12) }),
    [fit, w, overviewTop, overviewBottom]
  );
  const focusSpan = useCallback(() => fit((SCOPE_R.idle + 0.8) * 2, (SCOPE_R.idle + 0.95) * 2), [fit]);
  const camRef = useRef({ overviewCam, focusSpan });

  const apply = useCallback(() => {
    const svg = svgRef.current;
    if (!svg) return;
    const { w: W, h: H } = size.current;
    const c = cam.current;
    const vw = c.span;
    const vh = (c.span * H) / Math.max(1, W);
    const x0 = c.x - vw / 2;
    const y0 = c.y - vh / 2;
    svg.setAttribute('viewBox', `${x0.toFixed(4)} ${y0.toFixed(4)} ${vw.toFixed(4)} ${vh.toFixed(4)}`);
    svg.style.setProperty('--upx', String(vw / Math.max(1, W)));
    const k = W / vw;
    const pos = labelPosRef.current;
    const els = rootRef.current?.querySelectorAll<HTMLElement>('[data-ops-label]') ?? [];
    for (const el of els) {
      const id = el.dataset.opsLabel ?? '';
      const p = pos.get(id);
      if (!p) {
        el.style.visibility = 'hidden';
        continue;
      }
      const px = (p[0] - x0) * k;
      const py = (p[1] - y0) * k;
      const off = px < -300 || px > W + 300 || py < -200 || py > H + 200;
      el.style.visibility = off ? 'hidden' : 'visible';
      el.style.transform = `translate(${px.toFixed(1)}px, ${py.toFixed(1)}px) translate(-50%, 0)`;
      el.style.zIndex = id === hoverIdRef.current ? '100' : '10';
    }

    const root = rootRef.current;
    const rootRect = root ? root.getBoundingClientRect() : null;
    const ring = focusRingRef.current;
    if (ring && rootRect) {
      const centerY = (ring.cz - y0) * k;
      for (const side of ['left', 'right'] as const) {
        const box = hubContainerRefs.current[side];
        if (!box) continue;
        const sign = side === 'left' ? -1 : 1;
        const edgeX = (ring.cx + sign * ring.r - x0) * k;
        const hp = placeSideHubBox(side, edgeX, centerY, box.offsetWidth, box.offsetHeight, rootRect.width, rootRect.height);
        box.style.transform = `translate(${hp.x.toFixed(1)}px, ${hp.y.toFixed(1)}px) translate(0, -50%)`;
        box.style.visibility = 'visible';
      }
    }

    for (const [id, refs] of leaderRefs.current) {
      const p = pos.get(id);
      const btn = hubItemRefs.current.get(id);
      if (!p || !btn || !rootRect) {
        refs.path.style.visibility = 'hidden';
        refs.dot.style.visibility = 'hidden';
        continue;
      }
      const gx = (p[0] - x0) * k;
      const gy = (p[1] - y0) * k;
      const off = gx < -300 || gx > W + 300 || gy < -200 || gy > H + 200;
      if (off) {
        refs.path.style.visibility = 'hidden';
        refs.dot.style.visibility = 'hidden';
        continue;
      }
      const br = btn.getBoundingClientRect();
      const side = hubSides.current.get(id) ?? 'left';
      const tx = (side === 'left' ? br.right : br.left) - rootRect.left;
      const ty = br.top + br.height / 2 - rootRect.top;
      const dx = tx - gx;
      const cx1 = gx + dx * 0.45;
      const cx2 = gx + dx * 0.55;
      refs.path.setAttribute(
        'd',
        `M ${gx.toFixed(1)} ${gy.toFixed(1)} C ${cx1.toFixed(1)} ${gy.toFixed(1)}, ${cx2.toFixed(1)} ${ty.toFixed(1)}, ${tx.toFixed(1)} ${ty.toFixed(1)}`
      );
      refs.dot.setAttribute('cx', gx.toFixed(1));
      refs.dot.setAttribute('cy', gy.toFixed(1));
      refs.path.style.visibility = 'visible';
      refs.dot.style.visibility = 'visible';
    }
  }, []);

  const stopGlide = useCallback(() => {
    if (raf.current) cancelAnimationFrame(raf.current);
    raf.current = 0;
  }, []);

  const glide = useCallback(() => {
    if (raf.current) return;
    let last = performance.now();
    const step = (t: number) => {
      const dt = Math.min(0.05, (t - last) / 1000);
      last = t;
      const f = 1 - Math.exp(-GLIDE_RATE * dt);
      const c = cam.current;
      const g = goal.current;
      c.x += (g.x - c.x) * f;
      c.y += (g.y - c.y) * f;
      c.span = Math.exp(Math.log(c.span) + (Math.log(g.span) - Math.log(c.span)) * f);
      const done = Math.abs(g.x - c.x) < g.span * 0.002 && Math.abs(g.y - c.y) < g.span * 0.002 && Math.abs(g.span / c.span - 1) < 0.003;
      if (done) cam.current = { ...g };
      apply();
      if (done) {
        raf.current = 0;
        arrived.current = true;
        return;
      }
      raf.current = requestAnimationFrame(step);
    };
    raf.current = requestAnimationFrame(step);
  }, [apply]);

  const retarget = useCallback(
    (snap: boolean) => {
      const { overviewCam: ov, focusSpan: fs } = camRef.current;
      goal.current = fx != null && fzz != null ? { x: fx, y: fzz, span: fs() } : ov();
      arrived.current = false;
      if (snap) {
        stopGlide();
        cam.current = { ...goal.current };
        arrived.current = true;
        apply();
      } else glide();
    },
    [fx, fzz, apply, glide, stopGlide]
  );

  // Focus change: glide (the user's own zoom/pan is dropped on purpose, like the 3D camera).
  useEffect(() => {
    free.current = false;
    retarget(!placed.current);
  }, [fx, fzz, retarget]);

  // Layout change (sectors added/removed): re-fit the overview unless the user is driving.
  useEffect(() => {
    if (placed.current && !free.current) retarget(false);
  }, [w, d, retarget]);

  // Latest props/derived values for the event handlers and the camera loop (synced before other effects).
  useLayoutEffect(() => {
    labelPosRef.current = labelPos;
    hoverIdRef.current = hoverId;
    camRef.current = { overviewCam, focusSpan };
    focusRef.current = focusSector;
    parkedRef.current = parked;
    resetRef.current = resetFocus;
  });

  // Container size: measure, then re-fit (snap: a resize glide looks like a wobble).
  useLayoutEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const measure = () => {
      const r = el.getBoundingClientRect();
      if (r.width < 2 || r.height < 2) return;
      size.current = { w: r.width, h: r.height };
      if (!placed.current) {
        placed.current = true;
        retarget(true);
      } else if (!free.current) retarget(true);
      else apply();
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [retarget, apply]);

  // New or moved labels get their screen position before paint (no flash at the top-left corner).
  useLayoutEffect(() => {
    apply();
  });

  useEffect(() => () => stopGlide(), [stopGlide]);

  // ---- wheel: zoom toward the cursor; zooming out of an entered sector returns to the overview ----

  const zoomAt = useCallback(
    (factor: number, sx: number, sy: number) => {
      const { w: W, h: H } = size.current;
      const c = cam.current;
      const ov = camRef.current.overviewCam().span;
      const fs = camRef.current.focusSpan();
      const span = Math.min(ov * 1.6, Math.max(fs * 0.45, c.span * factor));
      const vh = (c.span * H) / Math.max(1, W);
      const wx = c.x - c.span / 2 + (sx / W) * c.span;
      const wy = c.y - vh / 2 + (sy / H) * vh;
      const r = span / c.span;
      cam.current = { x: wx - (wx - c.x) * r, y: wy - (wy - c.y) * r, span };
      apply();
      if (focusRef.current && factor > 1 && arrived.current && span > fs * 1.9) resetRef.current();
    },
    [apply]
  );

  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      // Keep the wheel inside the map: the old radar camera behind listens on the stage too.
      e.stopPropagation();
      if (parkedRef.current) return;
      e.preventDefault();
      stopGlide();
      free.current = true;
      arrived.current = true;
      const r = el.getBoundingClientRect();
      zoomAt(Math.exp(e.deltaY * 0.0015), e.clientX - r.left, e.clientY - r.top);
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [zoomAt, stopGlide]);

  // Keys: + / - zoom on the center, 0 back to the overview.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (parkedRef.current || e.ctrlKey || e.metaKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return;
      const { w: W, h: H } = size.current;
      if (e.key === '+' || e.key === '=') {
        stopGlide();
        free.current = true;
        zoomAt(1 / 1.4, W / 2, H / 2);
      } else if (e.key === '-' || e.key === '_') {
        stopGlide();
        free.current = true;
        zoomAt(1.4, W / 2, H / 2);
      } else if (e.key === '0') {
        free.current = false;
        if (focusRef.current) resetRef.current();
        else retarget(false);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [zoomAt, stopGlide, retarget]);

  // ---- drag to pan (past a small threshold, so clicks on markers still work) ----
  const drag = useRef<{ x: number; y: number; cx: number; cy: number; moved: boolean; id: number } | null>(null);
  const suppressClick = useRef(false);
  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (parked || e.button !== 0) return;
    drag.current = { x: e.clientX, y: e.clientY, cx: cam.current.x, cy: cam.current.y, moved: false, id: e.pointerId };
  };
  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const g = drag.current;
    if (!g) return;
    const dx = e.clientX - g.x;
    const dy = e.clientY - g.y;
    if (!g.moved) {
      if (Math.hypot(dx, dy) < DRAG_PX) return;
      g.moved = true;
      stopGlide();
      free.current = true;
      arrived.current = true;
      e.currentTarget.setPointerCapture(e.pointerId);
      setHoverId(null);
      setHoverMoon(null);
    }
    const k = cam.current.span / Math.max(1, size.current.w);
    cam.current = { ...cam.current, x: g.cx - dx * k, y: g.cy - dy * k };
    apply();
  };
  const endDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    const g = drag.current;
    drag.current = null;
    if (!g?.moved) return;
    suppressClick.current = true;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
    window.setTimeout(() => {
      suppressClick.current = false;
    }, 0);
  };

  // ---- ambient motion governor: paused while parked, hidden, or a minute behind another app ----
  useEffect(() => {
    let timer = 0;
    const onBlur = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => setFrozen(true), BLUR_FREEZE_MS);
    };
    const onFocus = () => {
      window.clearTimeout(timer);
      setFrozen(false);
    };
    const onVis = () => {
      if (document.visibilityState === 'hidden') setFrozen(true);
      else if (document.hasFocus()) onFocus();
      else onBlur();
    };
    if (!document.hasFocus()) onBlur();
    window.addEventListener('blur', onBlur);
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVis);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVis);
    };
  }, []);

  const paused = parked || frozen;

  return (
    <div
      ref={rootRef}
      className={`absolute inset-0 overflow-hidden isolate z-0 ops2d-sky ${parked ? 'pointer-events-none' : ''} ${
        paused ? 'ops2d-paused' : ''
      }`}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onClickCapture={(e) => {
        if (suppressClick.current) {
          e.stopPropagation();
          e.preventDefault();
        }
      }}
      onClick={(e) => e.stopPropagation()}
    >
      {/* Static starfield in screen space (the sky stays put while the map moves). */}
      <svg aria-hidden="true" className="pointer-events-none absolute inset-0 h-full w-full">
        {STARS.map((st) => (
          <circle
            key={st.i}
            cx={`${st.x.toFixed(2)}%`}
            cy={`${st.y.toFixed(2)}%`}
            r={st.r}
            fill="#E0F2FE"
            opacity={st.twinkle ? undefined : st.o}
            className={st.twinkle ? 'ops2d-twinkle' : undefined}
            style={st.twinkle ? ({ '--o': st.o, animationDelay: `${st.delay}s` } as CSSVars) : undefined}
          />
        ))}
      </svg>

      <svg ref={svgRef} className="absolute inset-0 h-full w-full select-none" preserveAspectRatio="xMidYMid meet">
        <defs>
          {GLOW_COLORS.map((c) => (
            <radialGradient key={c} id={glowId(c)}>
              <stop offset="0%" stopColor={c} stopOpacity="1" />
              <stop offset="18%" stopColor={c} stopOpacity="0.55" />
              <stop offset="45%" stopColor={c} stopOpacity="0.14" />
              <stop offset="100%" stopColor={c} stopOpacity="0" />
            </radialGradient>
          ))}
          <pattern id="ops2d-grid-fine" width="0.25" height="0.25" patternUnits="userSpaceOnUse">
            <path d="M 0.25 0 L 0 0 0 0.25" fill="none" stroke="#1B4A6E" strokeOpacity="0.32" className="ops2d-hair" />
          </pattern>
          <pattern id="ops2d-grid" width="1" height="1" patternUnits="userSpaceOnUse">
            <rect width="1" height="1" fill="url(#ops2d-grid-fine)" />
            <path d="M 1 0 L 0 0 0 1" fill="none" stroke="#2D6A9F" strokeOpacity="0.42" className="ops2d-hair" />
          </pattern>
          <pattern id="ops2d-grid-major" width="5" height="5" patternUnits="userSpaceOnUse" x="-2.5" y="-2.5">
            <rect width="5" height="5" fill="url(#ops2d-grid)" />
            <path d="M 5 0 L 0 0 0 5" fill="none" stroke="#3E8CCB" strokeOpacity="0.4" className="ops2d-hair" />
          </pattern>
        </defs>

        {/* Open ground: tactical grid; a click on empty ground leaves the entered sector. */}
        <circle
          r={groundR}
          fill="url(#ops2d-grid-major)"
          onClick={(e) => {
            e.stopPropagation();
            if (focusSector) resetFocus();
          }}
        />
        {/* Slow radar wave from the center while any agent works. */}
        <circle
          r={groundR * 0.85}
          fill="none"
          stroke="#2E7BBF"
          strokeWidth={0.5}
          strokeOpacity={anyRunning ? 0.16 : 0.06}
          className="ops2d-wave"
          style={SPIN_ORIGIN}
          pointerEvents="none"
        />

        {zones.map((z) => {
          const focused = focusSector?.toLowerCase() === z.name.toLowerCase();
          return (
            <ZoneFloor
              key={z.name}
              zone={z}
              dim={isDim(z.name)}
              focused={focused}
              hovered={hoverSector?.toLowerCase() === z.name.toLowerCase()}
              onHover={(h) => setHoverSector((cur) => (h ? z.name : cur === z.name ? null : cur))}
              onSelect={() => {
                if (focused) resetFocus();
                else onSector?.(z.name);
              }}
            />
          );
        })}

        {zones.flatMap((z) => {
          const focused = focusSector?.toLowerCase() === z.name.toLowerCase();
          return z.bodies.map((b) => (
            <GoalMarker
              key={b.id}
              body={b}
              zoneName={z.name}
              position={places.get(b.id) ?? [z.cx, z.cz]}
              hover={focused && hoverId === b.id}
              interactive={interactive}
              dim={isDim(z.name)}
              inFocus={focused}
              onSelect={onSelect}
              onFocusSector={onSector}
              setHoverId={setHoverId}
            />
          ));
        })}

        {/* Focused sector sessions: little character tokens on the outer perimeter linked by curved dotted lines */}
        {focusedSessions.map((s) => (
          <SessionNode2D
            key={s.moon.id}
            session={s}
            held={hoverMoon?.id === s.moon.id}
            interactive={interactive}
            onOpen={onOpenSession}
            onHover={setHoverMoon}
          />
        ))}

        <IntakePad y={intakeY} count={unsortedCount} interactive={interactive} onClick={onSun} />
      </svg>

      {/* Focus HUD (same as the 3D table) */}
      {focusSector && (
        <div className="pointer-events-auto absolute top-4 left-1/2 -translate-x-1/2 z-20 flex items-center gap-2.5 rounded-full border border-sky-400/40 bg-black/90 px-4 py-1.5 shadow-[0_0_20px_rgba(56,189,248,0.3)]">
          <span className="font-mono text-[11px] uppercase tracking-wider text-sky-300">
            Sector: <span className="text-white font-bold">{focusSector}</span>
          </span>
          <span className="text-white/30">•</span>
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              resetFocus();
            }}
            className="font-mono text-[10px] uppercase tracking-widest text-white/70 hover:text-white hover:underline cursor-pointer flex items-center gap-1"
          >
            <span>✕</span> Overview
          </button>
        </div>
      )}

      {/* DOM labels, positioned by the camera loop */}
      <div className="pointer-events-none absolute inset-0 z-10">
        {zones.length === 0 && (
          <div data-ops-label={'__empty'} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
            <div className="font-mono text-[10px] uppercase tracking-widest text-slate-300/50">No open goals</div>
          </div>
        )}

        <div data-ops-label={'__intake'} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
          <button
            type="button"
            tabIndex={-1}
            onClick={(e) => {
              e.stopPropagation();
              if (unsortedCount > 0) onSun();
            }}
            className={`${
              parked || unsortedCount === 0 ? 'pointer-events-none' : 'pointer-events-auto cursor-pointer hover:bg-black/90'
            } mt-1 whitespace-nowrap rounded-sm border px-2 py-0.5 font-mono text-[10px] uppercase tracking-[0.2em] ${
              unsortedCount > 0 ? 'border-orange-300/40 bg-black/80 text-orange-100' : 'border-white/10 bg-black/70 text-white/35'
            }`}
          >
            {unsortedCount > 0 ? `Intake · ${unsortedCount} unsorted` : 'Intake · clear'}
          </button>
        </div>

        {zones.map((z) => {
          const on = !isDim(z.name);
          const focused = focusSector?.toLowerCase() === z.name.toLowerCase();
          const isHovered = hoverSector?.toLowerCase() === z.name.toLowerCase();
          return (
            <div key={z.name} data-ops-label={'__zone_' + z.name} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
              <button
                type="button"
                tabIndex={-1}
                onClick={(e) => {
                  e.stopPropagation();
                  if (focused) resetFocus();
                  else onSector?.(z.name);
                }}
                onPointerEnter={() => setHoverSector(z.name)}
                onPointerLeave={() => setHoverSector((cur) => (cur === z.name ? null : cur))}
                title={focused ? 'Show all sectors' : `Focus ${z.name}`}
                className={`${
                  parked ? 'pointer-events-none' : 'pointer-events-auto cursor-pointer'
                } -translate-y-1/2 flex items-center gap-1.5 rounded-full border px-3 py-1 font-mono text-[11px] uppercase tracking-wider transition-colors ${
                  focused
                    ? 'border-sky-400 bg-sky-950/95 text-white shadow-[0_0_15px_rgba(56,189,248,0.45)] ring-1 ring-sky-400'
                    : isHovered
                      ? 'border-white/50 bg-black/90 text-white shadow-lg'
                      : on
                        ? 'border-white/20 bg-black/80 text-white/80 hover:border-white/40 hover:text-white'
                        : 'border-white/10 bg-black/65 text-white/40'
                }`}
              >
                <span className="h-1.5 w-1.5 rounded-full" style={{ backgroundColor: zoneTint(z) }} />
                <span className="font-semibold">{z.name}</span>
              </button>
            </div>
          );
        })}

      </div>

      {/* Dotted leader lines from focused goals to their side-hub titles */}
      {focusedZone && focusedZone.bodies.length > 0 && (
        <svg className="pointer-events-none absolute inset-0 z-10 h-full w-full overflow-visible">
          {focusedZone.bodies.map((b) => {
            const status = statusOf(b);
            const stroke = statusColor(status, b.wave);
            const hot = hoverId === b.id || b.locked;
            return (
              <g
                key={b.id}
                ref={(el) => {
                  if (el) {
                    const path = el.querySelector('path');
                    const dot = el.querySelector('circle');
                    if (path && dot) leaderRefs.current.set(b.id, { path, dot });
                  } else {
                    leaderRefs.current.delete(b.id);
                  }
                }}
              >
                <path
                  fill="none"
                  stroke={stroke}
                  strokeWidth={hot ? 1.5 : 1}
                  strokeOpacity={hot ? 0.9 : 0.42}
                  strokeDasharray="3 4"
                  strokeLinecap="round"
                  style={{ visibility: 'hidden' }}
                />
                <circle r={hot ? 3 : 2} fill={stroke} fillOpacity={hot ? 0.95 : 0.65} style={{ visibility: 'hidden' }} />
              </g>
            );
          })}
        </svg>
      )}

      {/* Side title hubs: ONLY for the entered sector's goal titles */}
      {focusedZone &&
        (['left', 'right'] as const).map((side) => {
          const list = sideHub[side];
          if (list.length === 0) return null;
          return (
            <div
              key={side}
              ref={(el) => {
                hubContainerRefs.current[side] = el;
              }}
              style={{ visibility: 'hidden' }}
              className={`pointer-events-none absolute left-0 top-0 z-20 flex max-h-[72vh] flex-col gap-1.5 overflow-y-auto py-1 ${
                side === 'left' ? 'items-end' : 'items-start'
              }`}
            >
              {list.map((b) => {
                const status = statusOf(b);
                const hot = hoverId === b.id || b.locked;
                const tone =
                  status === 'done'
                    ? b.wave
                      ? 'border-purple-400/50 bg-black/75 text-purple-100/95'
                      : 'border-emerald-400/40 bg-black/75 text-emerald-100/95'
                    : status === 'now'
                      ? 'border-orange-300/50 bg-black/75 text-orange-50'
                      : status === 'run'
                        ? b.wave
                          ? 'border-rose-500/55 bg-black/75 text-rose-50'
                          : 'border-sky-400/45 bg-black/75 text-sky-50'
                        : 'border-white/15 bg-black/70 text-white/75';
                return (
                  <button
                    key={b.id}
                    ref={(el) => {
                      if (el) hubItemRefs.current.set(b.id, el);
                      else hubItemRefs.current.delete(b.id);
                    }}
                    type="button"
                    tabIndex={-1}
                    onClick={(e) => {
                      e.stopPropagation();
                      onSelect(b.id);
                    }}
                    onPointerEnter={() => setHoverId(b.id)}
                    onPointerLeave={() => setHoverId(null)}
                    title={b.title}
                    className={`${
                      parked ? 'pointer-events-none' : 'pointer-events-auto cursor-pointer hover:brightness-125'
                    } flex max-w-[210px] items-center gap-1.5 whitespace-nowrap rounded-sm border px-2 py-1 text-[11px] transition-all ${tone} ${
                      hot ? 'ring-1 ring-white/40 brightness-125' : ''
                    }`}
                  >
                    {status === 'done' ? (
                      <span className={`font-mono ${b.wave ? 'text-purple-300' : 'text-emerald-300'}`}>✓</span>
                    ) : status === 'now' ? (
                      <span className="h-1.5 w-1.5 shrink-0 rotate-45 bg-orange-400" />
                    ) : status === 'run' ? (
                      <span
                        className={`h-1.5 w-1.5 shrink-0 rounded-full animate-pulse motion-reduce:animate-none ${
                          b.wave ? 'bg-rose-500' : 'bg-sky-400'
                        }`}
                      />
                    ) : (
                      <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-white/40" />
                    )}
                    <span className="truncate">{b.title}</span>
                    {status === 'done' && b.doneAt && <span className="shrink-0 font-mono text-[9px] opacity-70">{ago(b.doneAt, now)}</span>}
                  </button>
                );
              })}
            </div>
          );
        })}

      {/* Atmospheric vignette (same as the 3D table) */}
      <div aria-hidden="true" className="pointer-events-none absolute inset-0 shadow-[inset_0_0_140px_50px_rgba(2,4,10,0.85)]" />
    </div>
  );
}
