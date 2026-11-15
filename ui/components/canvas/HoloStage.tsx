'use client';

/**
 * HoloStage: lays the cockpit radar on a tilted, glowing tactical table (CSS 3D, no WebGL).
 *
 * - Wrap the radar square in it; the radar keeps all its own clicks, pan and wheel zoom.
 * - Right-drag (or Shift+drag) orbits the camera: horizontal = spin, vertical = tilt.
 * - The camera follows the pointer a little and drifts slowly when idle, so the table feels alive.
 * - `beacons` raise light columns out of the table (radar units, same space as the radar viewBox).
 * - A 3D / 2D switch (remembered) flattens it back to the classic top-down radar.
 */

import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { Box, RotateCcw, Square } from 'lucide-react';
import s from './HoloStage.module.css';

export type HoloBeacon = {
  id: string;
  /** Radar units (same coordinates as the radar's SVG content). */
  x: number;
  y: number;
  color: string;
  /** Taller, brighter column (e.g. the pinned target). */
  strong?: boolean;
};

export type HoloView = { cx: number; cy: number; z: number };

type Props = {
  children: ReactNode;
  /** The radar camera, to keep beacons and the sweep glued to the rings while zooming / panning. */
  view: HoloView;
  halfW: number;
  halfH: number;
  beacons?: HoloBeacon[];
  /** Radius (radar units) of the scan sweep; omit to hide it. */
  sweepRadius?: number;
  /** A card is open over the radar: ease the table almost flat and hide the beacons. */
  parked?: boolean;
  /** Click on the empty table / background (not on the radar content). */
  onBackgroundClick?: () => void;
  /** Where to put the 3D / 2D switch; `false` hides it. */
  showControls?: boolean;
};

const MODE_KEY = 'relie.cockpit.holo';
const DEFAULT_TILT = 48;
const MIN_TILT = 8;
const MAX_TILT = 70;

type Cam = { tilt: number; yaw: number };

export function beaconColorForRing(ring: string): string | null {
  if (ring === 'now') return '#FB923C';
  if (ring === 'run') return '#38BDF8';
  return null;
}

export default function HoloStage({
  children,
  view,
  halfW,
  halfH,
  beacons = [],
  sweepRadius,
  parked = false,
  onBackgroundClick,
  showControls = true,
}: Props) {
  const [mode, setMode] = useState<'3d' | '2d'>('3d');
  const rigRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);

  // Camera: user-set base, live (eased) value, pointer parallax, idle drift.
  const baseRef = useRef<Cam>({ tilt: DEFAULT_TILT, yaw: 0 });
  const curRef = useRef<Cam>({ tilt: 0, yaw: 0 });
  const parallaxRef = useRef({ x: 0, y: 0 });
  const driftAmpRef = useRef(0);
  const lastInteractRef = useRef(0);
  const orbitRef = useRef<{ x: number; y: number; tilt: number; yaw: number; moved: boolean; id: number } | null>(null);
  const suppressClickRef = useRef(false);
  const reducedMotionRef = useRef(false);
  const modeRef = useRef(mode);
  const parkedRef = useRef(parked);
  useEffect(() => {
    modeRef.current = mode;
    parkedRef.current = parked;
  }, [mode, parked]);

  useEffect(() => {
    try {
      const saved = localStorage.getItem(MODE_KEY);
      // eslint-disable-next-line react-hooks/set-state-in-effect -- restore the saved mode after hydration
      if (saved === '2d' || saved === '3d') setMode(saved);
    } catch {
      /* storage unavailable */
    }
    reducedMotionRef.current = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
  }, []);

  const apply = useCallback(() => {
    const rig = rigRef.current;
    if (!rig) return;
    const { tilt, yaw } = curRef.current;
    const k = tilt / DEFAULT_TILT;
    const scale = 1 + k * 0.14;
    const ty = k * 3;
    rig.style.transform =
      tilt < 0.05 && Math.abs(yaw) < 0.05
        ? ''
        : `translateY(${ty.toFixed(2)}%) scale(${scale.toFixed(4)}) rotateX(${tilt.toFixed(3)}deg) rotateZ(${yaw.toFixed(3)}deg)`;
    rig.style.setProperty('--holo-yaw', yaw.toFixed(3));
  }, []);

  // Camera loop: eases toward the target; stops once flat in 2D mode.
  useEffect(() => {
    let raf: number | null = null;
    const tick = (t: number) => {
      const is3d = modeRef.current === '3d';
      const reduced = reducedMotionRef.current;
      const idle = t - lastInteractRef.current > 4000 && !orbitRef.current;
      driftAmpRef.current += ((is3d && idle && !reduced ? 1 : 0) - driftAmpRef.current) * 0.01;
      const drift = Math.sin(t / 9000) * 5 * driftAmpRef.current;
      const par = reduced ? { x: 0, y: 0 } : parallaxRef.current;
      const base = baseRef.current;
      const target: Cam = is3d
        ? parkedRef.current
          ? { tilt: 16, yaw: 0 }
          : { tilt: base.tilt + par.y * 2, yaw: base.yaw + drift + par.x * 3 }
        : { tilt: 0, yaw: 0 };
      const cur = curRef.current;
      const ease = reduced ? 1 : orbitRef.current ? 0.35 : 0.09;
      cur.tilt += (target.tilt - cur.tilt) * ease;
      cur.yaw += (target.yaw - cur.yaw) * ease;
      apply();
      if (!is3d && Math.abs(cur.tilt) < 0.02 && Math.abs(cur.yaw) < 0.02) {
        cur.tilt = 0;
        cur.yaw = 0;
        apply();
        raf = null;
        return;
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => {
      if (raf) cancelAnimationFrame(raf);
    };
  }, [mode, parked, apply]);

  const toggleMode = () => {
    const next = mode === '3d' ? '2d' : '3d';
    setMode(next);
    try {
      localStorage.setItem(MODE_KEY, next);
    } catch {
      /* storage unavailable */
    }
  };

  const resetCamera = () => {
    baseRef.current = { tilt: DEFAULT_TILT, yaw: 0 };
    lastInteractRef.current = performance.now();
  };

  // ---- Pointer: orbit (right-drag / Shift+drag), parallax, background clicks ----------------
  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    lastInteractRef.current = performance.now();
    if (mode !== '3d' || parked) return;
    const orbit = e.button === 2 || (e.button === 0 && e.shiftKey);
    if (!orbit) return;
    e.stopPropagation(); // keep the radar's own drag-to-pan out of it
    e.preventDefault();
    const b = baseRef.current;
    orbitRef.current = { x: e.clientX, y: e.clientY, tilt: b.tilt, yaw: b.yaw, moved: false, id: e.pointerId };
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const vp = viewportRef.current;
    if (vp) {
      const r = vp.getBoundingClientRect();
      parallaxRef.current = {
        x: Math.max(-1, Math.min(1, ((e.clientX - r.left) / r.width) * 2 - 1)),
        y: Math.max(-1, Math.min(1, ((e.clientY - r.top) / r.height) * 2 - 1)),
      };
    }
    const o = orbitRef.current;
    if (!o) return;
    lastInteractRef.current = performance.now();
    const dx = e.clientX - o.x;
    const dy = e.clientY - o.y;
    if (!o.moved && Math.hypot(dx, dy) > 3) o.moved = true;
    baseRef.current = {
      yaw: o.yaw + dx * 0.3,
      tilt: Math.max(MIN_TILT, Math.min(MAX_TILT, o.tilt - dy * 0.25)),
    };
    e.stopPropagation();
  };

  const endOrbit = (e: React.PointerEvent<HTMLDivElement>) => {
    const o = orbitRef.current;
    if (!o) return;
    orbitRef.current = null;
    if (e.currentTarget.hasPointerCapture(o.id)) e.currentTarget.releasePointerCapture(o.id);
    if (o.moved) {
      suppressClickRef.current = true;
      setTimeout(() => {
        suppressClickRef.current = false;
      }, 0);
    }
    e.stopPropagation();
  };

  const isBackground = (el: EventTarget) =>
    el instanceof HTMLElement && el.dataset.holoBg === '1';

  // ---- Beacon / sweep placement in the radar's current viewBox --------------------------------
  const vbW = (halfW * 2) / view.z;
  const vbH = (halfH * 2) / view.z;
  const x0 = view.cx - halfW / view.z;
  const y0 = view.cy - halfH / view.z;
  const pctX = (x: number) => ((x - x0) / vbW) * 100;
  const pctY = (y: number) => ((y - y0) / vbH) * 100;
  const is3d = mode === '3d';

  return (
    <div
      ref={viewportRef}
      data-holo-bg="1"
      className={s.viewport}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endOrbit}
      onPointerCancel={endOrbit}
      onPointerLeave={() => {
        parallaxRef.current = { x: 0, y: 0 };
      }}
      onContextMenu={(e) => {
        if (is3d) e.preventDefault();
      }}
      onClickCapture={(e) => {
        if (suppressClickRef.current) {
          e.stopPropagation();
          e.preventDefault();
        }
      }}
      onClick={(e) => {
        if (isBackground(e.target)) onBackgroundClick?.();
      }}
      title={is3d && !parked ? 'Right-drag or Shift+drag to orbit the table' : undefined}
    >
      <div ref={rigRef} data-holo-bg="1" className={s.rig}>
        <div data-holo-bg="1" className={s.plane}>
          {is3d && (
            <>
              <div className={s.floorGlow} aria-hidden="true" />
              <div className={s.slab} aria-hidden="true">
                <div className={s.slabInner} />
                <div className={`${s.corner} ${s.cornerTL}`} />
                <div className={`${s.corner} ${s.cornerTR}`} />
                <div className={`${s.corner} ${s.cornerBL}`} />
                <div className={`${s.corner} ${s.cornerBR}`} />
                <div className={`${s.led} ${s.ledBottomLeft}`} />
                <div className={`${s.led} ${s.ledBottomRight}`} />
                <div className={`${s.led} ${s.ledTop}`} />
                <div className={`${s.edge} ${s.edgeFront}`} />
                <div className={`${s.edge} ${s.edgeBack}`} />
                <div className={`${s.edge} ${s.edgeLeft}`} />
                <div className={`${s.edge} ${s.edgeRight}`} />
              </div>
            </>
          )}

          <div data-holo-bg="1" className={s.content}>
            {children}
          </div>

          {is3d && !parked && sweepRadius ? (
            <div
              className={s.sweep}
              aria-hidden="true"
              style={{
                left: `${pctX(0)}%`,
                top: `${pctY(0)}%`,
                width: `${((sweepRadius * 2) / vbW) * 100}%`,
                height: `${((sweepRadius * 2) / vbH) * 100}%`,
              }}
            >
              <div className={s.sweepDisc} />
            </div>
          ) : null}

          {is3d && !parked && beacons.length > 0 && (
            <div className={s.beacons} aria-hidden="true">
              {beacons.map((b) => {
                const left = pctX(b.x);
                const top = pctY(b.y);
                if (left < -2 || left > 102 || top < -2 || top > 102) return null;
                return (
                  <div
                    key={b.id}
                    className={s.beacon}
                    style={{ left: `${left}%`, top: `${top}%`, ['--beacon-color' as string]: b.color }}
                  >
                    <div className={s.pad} />
                    <div className={s.padPing} />
                    <div className={s.beam} style={{ height: b.strong ? 'min(24vh, 190px)' : 'min(14vh, 110px)' }}>
                      <div className={s.beamCore} />
                      <div className={s.beamThread} />
                      <div className={s.beamTip} />
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>

      {showControls && (
        <div className={s.controls} onPointerDown={(e) => e.stopPropagation()} onClick={(e) => e.stopPropagation()}>
          <button
            type="button"
            className={`${s.controlBtn} ${is3d ? s.controlBtnOn : ''}`}
            onClick={toggleMode}
            title={is3d ? 'Flatten to the top-down radar' : 'Tilt into the 3D holo table'}
          >
            {is3d ? <Box size={12} /> : <Square size={12} />}
            {is3d ? '3D' : '2D'}
          </button>
          {is3d && (
            <button type="button" className={s.controlBtn} onClick={resetCamera} title="Reset the camera angle">
              <RotateCcw size={12} />
            </button>
          )}
        </div>
      )}
    </div>
  );
}
