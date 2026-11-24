'use client';

import { useEffect, useState } from 'react';

/**
 * Boot screen shown while the 3D operations table compiles its shaders and draws its first frame.
 * There's no text: the workstation assembles itself. A tilted table brings its rings up, a light
 * chases around the sector marks, a scan sweeps across it, goal markers ping on and the core pulses.
 * Colors and the background match OpsStage (clear #02040A, sky #38BDF8 / #7DD3FC, core #E0F2FE), so
 * the handoff to the real table is a crossfade, not a cut.
 *
 * Performance: this plays exactly while the main thread is busiest (parsing the 3D chunk, compiling
 * shaders), so everything that moves is an HTML layer animating only `transform` / `opacity`. Those run
 * on the compositor and stay smooth even when JS is blocked. The SVG is static line art, painted once.
 * Reduced motion keeps the loading cues (fades, sweep, chaser, scan) and drops the big tilt and scale-ins.
 * `ready` fades it out; once the fade is done it unmounts so its layers don't linger over the 3D table.
 */
const RINGS = [46, 84, 122, 160];
const SECTORS = 24;
// Goal markers in the SVG's -180..180 space, with a stagger delay (s).
const BLIPS: [number, number, number][] = [
  [60, -28, 0.2],
  [-92, 40, 0.75],
  [24, 104, 1.3],
  [-38, -118, 1.85],
  [128, 52, 2.4],
];
const pct = (v: number) => `${((v + 180) / 360) * 100}%`;

export default function StageBoot({ ready }: { ready: boolean }) {
  const [gone, setGone] = useState(false);
  // A new `ready` value resets `gone` (state adjusted during render, React's documented pattern).
  const [prevReady, setPrevReady] = useState(ready);
  if (ready !== prevReady) {
    setPrevReady(ready);
    setGone(false);
  }
  useEffect(() => {
    if (!ready) return;
    const t = window.setTimeout(() => setGone(true), 800);
    return () => window.clearTimeout(t);
  }, [ready]);
  if (gone) return null;

  return (
    <div className={`stage-boot pointer-events-none absolute inset-0 z-[1] ${ready ? 'is-ready' : ''}`} aria-hidden>
      <div className="stage-boot-vignette" />
      <div className="stage-boot-rig">
        <div className="stage-boot-table">
          {/* static line art: floor glow, grid, sector marks (painted once) */}
          <svg viewBox="-180 -180 360 360" className="stage-boot-svg">
            <defs>
              <radialGradient id="sb-floor" r="0.5">
                <stop offset="0" stopColor="#38BDF8" stopOpacity="0.16" />
                <stop offset="0.6" stopColor="#38BDF8" stopOpacity="0.04" />
                <stop offset="1" stopColor="#38BDF8" stopOpacity="0" />
              </radialGradient>
            </defs>
            <circle r="172" fill="url(#sb-floor)" />
            <g className="sb-grid">
              <line x1="-166" y1="0" x2="166" y2="0" />
              <line x1="0" y1="-166" x2="0" y2="166" />
              <line x1="-117" y1="-117" x2="117" y2="117" />
              <line x1="-117" y1="117" x2="117" y2="-117" />
            </g>
            {Array.from({ length: SECTORS }, (_, i) => {
              const a = (i / SECTORS) * Math.PI * 2;
              const major = i % 6 === 0;
              const r0 = major ? 160 : 164;
              return (
                <line
                  key={i}
                  className={`sb-tick ${major ? 'is-major' : ''}`}
                  x1={Math.cos(a) * r0}
                  y1={Math.sin(a) * r0}
                  x2={Math.cos(a) * 172}
                  y2={Math.sin(a) * 172}
                />
              );
            })}
          </svg>
          {/* rings come up from the center outward, then breathe */}
          {RINGS.map((r, i) => (
            <span
              key={r}
              className={`stage-boot-ring ${i === RINGS.length - 1 ? 'is-outer' : ''}`}
              style={{ inset: pct(-r), animationDelay: `${0.08 + i * 0.14}s, ${1.2 + i * 0.35}s` }}
            />
          ))}
          {/* a light chasing around the sector band */}
          <span className="stage-boot-chaser" />
          {/* radar sweep */}
          <span className="stage-boot-sweep" />
          {/* goal markers pinging on where goals will land */}
          {BLIPS.map(([x, y, d], i) => (
            <span key={i} className="stage-boot-blip" style={{ left: pct(x), top: pct(y) }}>
              <i style={{ animationDelay: `${d}s` }} />
              <b style={{ animationDelay: `${d}s` }} />
            </span>
          ))}
        </div>
        {/* core: sits upright above the table */}
        <div className="stage-boot-core">
          <span className="stage-boot-halo" />
          <span className="stage-boot-beam" />
          <span className="stage-boot-orb" />
        </div>
      </div>
      <div className="stage-boot-progress">
        <span />
      </div>
    </div>
  );
}
