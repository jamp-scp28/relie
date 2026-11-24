'use client';

/**
 * OpsStage: the cockpit as a 3D operations table (three.js via react-three-fiber).
 *
 * - A boundless, open cosmic operations expanse under a starlit nebula and sky fog.
 *   Free from encapsulating border lines or fixed rectangular canvas enclosures.
 * - Dynamic organic layout that scales gracefully whether you have 3, 20, or 50+ projects.
 * - General View: clean, non-invasive sector tags and open orbital hubs without cluttering
 *   goal/session summaries or chips.
 * - Entered Sector View: clicking or focusing a sector smoothly glides and zooms into it, revealing
 *   its active goals, goal title tags, hovering detail cards, and orbiting session dots.
 * - Orbiting session dots stay strictly static on their radius so they are effortless to click.
 */

import { createContext, memo, Suspense, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Canvas, useFrame, useThree, type ThreeEvent } from '@react-three/fiber';
import { OrbitControls, Sparkles, Stars } from '@react-three/drei';
import * as THREE from 'three';
import type { CosmicBody, CosmicMoon, CosmicRing } from './CosmicStage';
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
  /** Project sectors in radar order: zones are laid out in this order. */
  sectors: string[];
  /** A sector picked in the filter: the other zones fade. */
  focusSector?: string | null;
  onSector?: (name: string) => void;
  onResetFocus?: () => void;
  unsortedCount: number;
  anyRunning: boolean;
  /** A card is open beside the table: stop interaction and let clicks fall through. */
  parked?: boolean;
  /** Something blurred covers the whole map (a chat, the console, a goal card): stop drawing. */
  covered?: boolean;
  onSelect: (id: string) => void;
  /** Clicking a chat dot orbiting a goal opens that conversation. */
  onOpenSession?: (sessionId: string) => void;
  /** Called once the table has drawn its first real frame (shaders compiled): the caller keeps a placeholder until then. */
  onReady?: () => void;
  /** The intake pad (Unsorted). */
  onSun: () => void;
};

// ---- Shared language ---------------------------------------------------------------------------------------

const noRaycast = () => null;
/** A click that ended a camera drag (rotate/pan) is not a click: it must not toggle focus. */
const wasDrag = (e: ThreeEvent<MouseEvent>) => e.delta > 6;
/** Fixed draw order for the stacked ground layers: transparent objects are depth-sorted per frame,
 *  and these coplanar decals swapped order as the camera moved (the flicker). renderOrder pins them. */
const LAYER = { ground: -10, disk: -6, halo: -5, rings: -4, sweep: -3, beacon: -2 } as const;
const bright = (c: string, k: number) => new THREE.Color(c).multiplyScalar(k);

// ---- Labels (DOM projected over the canvas) ------------------------------------------------------------------

// Stable for the life of the stage: hover state is NOT in here. It used to be, so every hover change re-rendered
// every consumer (each Anchor, marker and chat dot) on top of the whole scene; now the stage passes `hovered` /
// `heldMoonId` to the one marker that changed and the memoized rest skip the render.
type LabelCtxValue = {
  register: (id: string, obj: THREE.Object3D | null) => void;
  setHoverId: (id: string | null) => void;
  /** The chat dot under the pointer; read in pointer handlers (a ref, so reading it doesn't subscribe). */
  hoverMoonRef: React.RefObject<CosmicMoon | null>;
  setHoverMoon: (m: CosmicMoon | null) => void;
  dragging: React.RefObject<boolean>;
};
const LabelCtx = createContext<LabelCtxValue | null>(null);

function Anchor({ id, position }: { id: string; position: [number, number, number] }) {
  const ctx = useContext(LabelCtx);
  const ref = useCallback((o: THREE.Object3D | null) => ctx?.register(id, o), [ctx, id]);
  return <object3D position={position} ref={ref} />;
}

function Projector({
  anchors,
  els,
  hoverId,
  leaderRefs,
  hubItemRefs,
  hubSides,
  hubContainerRefs,
  focusRing,
  rootRef,
}: {
  anchors: React.RefObject<Map<string, THREE.Object3D>>;
  els: React.RefObject<Map<string, HTMLDivElement>>;
  hoverId: string | null;
  leaderRefs: React.RefObject<Map<string, { path: SVGPathElement; dot: SVGCircleElement }>>;
  hubItemRefs: React.RefObject<Map<string, HTMLButtonElement>>;
  hubSides: React.RefObject<Map<string, 'left' | 'right'>>;
  hubContainerRefs: React.RefObject<{ left: HTMLDivElement | null; right: HTMLDivElement | null }>;
  focusRing: { cx: number; cz: number; r: number } | null;
  rootRef: React.RefObject<HTMLDivElement | null>;
}) {
  const v = useMemo(() => new THREE.Vector3(), []);
  const rightVec = useMemo(() => new THREE.Vector3(), []);
  // Last values written per label: frames where the camera didn't move (ambient animation, hover) write nothing,
  // so the page doesn't restyle every label on every frame.
  const lastRef = useRef(new WeakMap<HTMLDivElement, { vis: string; tf: string; z: string }>());
  const lastHubRef = useRef(new WeakMap<HTMLDivElement, { vis: string; tf: string }>());
  const lastLeaderRef = useRef(new WeakMap<SVGPathElement, { vis: string; d: string; gx: string; gy: string }>());
  useFrame(({ camera, size }) => {
    const last = lastRef.current;
    for (const [id, el] of els.current) {
      let prev = last.get(el);
      if (!prev) {
        prev = { vis: '', tf: '', z: '' };
        last.set(el, prev);
      }
      const o = anchors.current.get(id);
      let vis = 'hidden';
      if (o) {
        o.getWorldPosition(v).project(camera);
        if (v.z <= 1) {
          vis = 'visible';
          const x = (v.x * 0.5 + 0.5) * size.width;
          const y = (-v.y * 0.5 + 0.5) * size.height;
          const tf = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px) translate(-50%, 0)`;
          const z = id === hoverId ? '100' : String(Math.max(1, Math.min(20, Math.round((1 - v.z) * 10))));
          if (tf !== prev.tf) el.style.transform = prev.tf = tf;
          if (z !== prev.z) el.style.zIndex = prev.z = z;
        }
      }
      if (vis !== prev.vis) el.style.visibility = prev.vis = vis;
    }

    const root = rootRef.current;
    const rootRect = root ? root.getBoundingClientRect() : null;
    if (focusRing && rootRect) {
      rightVec.set(1, 0, 0).applyQuaternion(camera.quaternion);
      const rLen = Math.hypot(rightVec.x, rightVec.z) || 1;
      const rx = (rightVec.x / rLen) * focusRing.r;
      const rz = (rightVec.z / rLen) * focusRing.r;
      v.set(focusRing.cx, 0.02, focusRing.cz).project(camera);
      const centerVis = v.z <= 1;
      const centerY = (-v.y * 0.5 + 0.5) * size.height;

      const lastH = lastHubRef.current;
      for (const side of ['left', 'right'] as const) {
        const box = hubContainerRefs.current[side];
        if (!box) continue;
        let prevH = lastH.get(box);
        if (!prevH) {
          prevH = { vis: '', tf: '' };
          lastH.set(box, prevH);
        }
        const sign = side === 'left' ? -1 : 1;
        v.set(focusRing.cx + sign * rx, 0.02, focusRing.cz + sign * rz).project(camera);
        let vis = 'hidden';
        if (centerVis && v.z <= 1) {
          vis = 'visible';
          const edgeX = (v.x * 0.5 + 0.5) * size.width;
          const pos = placeSideHubBox(
            side,
            edgeX,
            centerY,
            box.offsetWidth,
            box.offsetHeight,
            rootRect.width,
            rootRect.height
          );
          const tf = `translate(${pos.x.toFixed(1)}px, ${pos.y.toFixed(1)}px) translate(0, -50%)`;
          if (tf !== prevH.tf) box.style.transform = prevH.tf = tf;
        }
        if (vis !== prevH.vis) box.style.visibility = prevH.vis = vis;
      }
    }

    const lastL = lastLeaderRef.current;
    for (const [id, refs] of leaderRefs.current) {
      let prev = lastL.get(refs.path);
      if (!prev) {
        prev = { vis: '', d: '', gx: '', gy: '' };
        lastL.set(refs.path, prev);
      }
      const o = anchors.current.get(id);
      const btn = hubItemRefs.current.get(id);
      let vis = 'hidden';
      if (o && btn && rootRect) {
        o.getWorldPosition(v).project(camera);
        if (v.z <= 1) {
          vis = 'visible';
          const gx = (v.x * 0.5 + 0.5) * size.width;
          const gy = (-v.y * 0.5 + 0.5) * size.height;
          const br = btn.getBoundingClientRect();
          const side = hubSides.current.get(id) ?? 'left';
          const tx = (side === 'left' ? br.right : br.left) - rootRect.left;
          const ty = br.top + br.height / 2 - rootRect.top;
          const dx = tx - gx;
          const cx1 = gx + dx * 0.45;
          const cx2 = gx + dx * 0.55;
          const d = `M ${gx.toFixed(1)} ${gy.toFixed(1)} C ${cx1.toFixed(1)} ${gy.toFixed(1)}, ${cx2.toFixed(1)} ${ty.toFixed(1)}, ${tx.toFixed(1)} ${ty.toFixed(1)}`;
          const gxs = gx.toFixed(1);
          const gys = gy.toFixed(1);
          if (d !== prev.d) refs.path.setAttribute('d', (prev.d = d));
          if (gxs !== prev.gx) refs.dot.setAttribute('cx', (prev.gx = gxs));
          if (gys !== prev.gy) refs.dot.setAttribute('cy', (prev.gy = gys));
        }
      }
      if (vis !== prev.vis) {
        prev.vis = vis;
        refs.path.style.visibility = vis;
        refs.dot.style.visibility = vis;
      }
    }
  });
  return null;
}

// ---- Cosmic Background (Nebula + Stars + Fog) --------------------------------------------------------------

// Bake pass: a fullscreen quad over the 2:1 render target. Each texel maps back to the dome direction that
// samples it (the inverse of SphereGeometry's uv), so the dome shows the same sky the live shader drew.
const nebulaBakeVertex = /* glsl */ `
  varying vec2 vUv;
  void main() {
    vUv = uv;
    gl_Position = vec4(position.xy, 0.0, 1.0);
  }
`;
const nebulaBakeFragment = /* glsl */ `
  varying vec2 vUv;
  const float PI = 3.141592653589793;
  float hash(vec3 p) { return fract(sin(dot(p, vec3(12.9898, 78.233, 37.719))) * 43758.5453); }
  float noise(vec3 p) {
    vec3 i = floor(p); vec3 f = fract(p); f = f * f * (3.0 - 2.0 * f);
    float n000 = hash(i), n100 = hash(i + vec3(1,0,0)), n010 = hash(i + vec3(0,1,0)), n110 = hash(i + vec3(1,1,0));
    float n001 = hash(i + vec3(0,0,1)), n101 = hash(i + vec3(1,0,1)), n011 = hash(i + vec3(0,1,1)), n111 = hash(i + vec3(1,1,1));
    return mix(mix(mix(n000,n100,f.x), mix(n010,n110,f.x), f.y), mix(mix(n001,n101,f.x), mix(n011,n111,f.x), f.y), f.z);
  }
  float fbm(vec3 p) { float v = 0.0; float a = 0.5; for (int i = 0; i < 5; i++) { v += a * noise(p); p *= 2.03; a *= 0.5; } return v; }
  void main() {
    float phi = vUv.x * 2.0 * PI;
    float theta = (1.0 - vUv.y) * PI;
    vec3 d = vec3(-cos(phi) * sin(theta), cos(theta), sin(phi) * sin(theta));
    float t = 0.0;
    float n = fbm(d * 2.2 + vec3(t, 0.0, -t));
    float m = fbm(d * 3.8 - vec3(0.0, t, t) + n);
    vec3 deep = vec3(0.005, 0.009, 0.022);
    vec3 indigo = vec3(0.07, 0.05, 0.22);
    vec3 teal = vec3(0.02, 0.14, 0.25);
    vec3 ember = vec3(0.24, 0.08, 0.04);
    vec3 col = deep;
    col = mix(col, indigo, smoothstep(0.42, 0.85, n) * 0.85);
    col = mix(col, teal, smoothstep(0.52, 0.9, m) * 0.6);
    col += ember * smoothstep(0.66, 0.95, n * m * 1.6) * 0.65;
    col *= mix(0.7, 1.0, smoothstep(-0.6, 0.3, d.y));
    gl_FragColor = vec4(col, 1.0);
  }
`;

// Dome: samples the baked texture raw (no tone mapping / color space), like the live shader wrote it.
const nebulaDomeVertex = /* glsl */ `
  varying vec2 vUv;
  void main() {
    vUv = uv;
    gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  }
`;
const nebulaDomeFragment = /* glsl */ `
  varying vec2 vUv;
  uniform sampler2D uTex;
  void main() { gl_FragColor = vec4(texture2D(uTex, vUv).rgb, 1.0); }
`;

function Nebula() {
  const gl = useThree((s) => s.gl);
  const invalidate = useThree((s) => s.invalidate);
  const target = useMemo(
    () =>
      new THREE.WebGLRenderTarget(1024, 512, {
        type: THREE.UnsignedByteType,
        depthBuffer: false,
        generateMipmaps: false,
        minFilter: THREE.LinearFilter,
        magFilter: THREE.LinearFilter,
        wrapS: THREE.RepeatWrapping,
      }),
    [],
  );
  const uniforms = useMemo(() => ({ uTex: { value: target.texture } }), [target]);

  useEffect(() => {
    const bakeScene = new THREE.Scene();
    const quadGeo = new THREE.PlaneGeometry(2, 2);
    const quadMat = new THREE.ShaderMaterial({
      vertexShader: nebulaBakeVertex,
      fragmentShader: nebulaBakeFragment,
      depthTest: false,
      depthWrite: false,
    });
    const quad = new THREE.Mesh(quadGeo, quadMat);
    quad.frustumCulled = false;
    bakeScene.add(quad);
    const cam = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
    const bake = () => {
      const prev = gl.getRenderTarget();
      gl.setRenderTarget(target);
      gl.render(bakeScene, cam);
      gl.setRenderTarget(prev);
      invalidate();
    };
    bake();
    // A lost-and-restored WebGL context (driver reset, GPU switch) wipes render target contents: bake again.
    const el = gl.domElement;
    el.addEventListener('webglcontextrestored', bake);
    return () => {
      el.removeEventListener('webglcontextrestored', bake);
      quadGeo.dispose();
      quadMat.dispose();
    };
  }, [gl, target, invalidate]);
  useEffect(() => () => target.dispose(), [target]);

  return (
    <mesh raycast={noRaycast}>
      <sphereGeometry args={[95, 48, 32]} />
      <shaderMaterial
        side={THREE.BackSide}
        depthWrite={false}
        uniforms={uniforms}
        vertexShader={nebulaDomeVertex}
        fragmentShader={nebulaDomeFragment}
      />
    </mesh>
  );
}

// ---- Frame governor -----------------------------------------------------------------------------------------
//
// The Canvas runs frameloop="demand": nothing is drawn unless something asks. This drives the ambient
// animation (beams, sparkles, twinkle, ground pulse) at a rate that fits what the user is doing, instead of
// redrawing the whole scene at the display's refresh rate (144 Hz on the user's laptop) forever:
//   first 2.5 s after mount                                                      -> every display frame
//   camera glide into/out of a sector (OrbitControls drives it, not this)        -> every display frame
//   pointer/wheel/key input in the last 3 s (focused or not)                     -> 60 fps on rAF (30 if parked)
//   no input for 3 s, window focused                                             -> 30 fps ambient
//   a card or panel is open over the map (parked)                                -> 20 fps
//   no input for 10 s (focused)                                                  -> 4 fps (slow pulse)
//   no input for 60 s (focused)                                                  -> stopped
//   window not focused (another app in front)                                    -> 4 fps, frozen after 20 s
//   a chat, the console or a goal card covers the whole map (covered)           -> stopped
//   page hidden (minimized, tray, another tab)                                   -> stopped
// Anything that changes the scene through React props (hover, data refresh) still invalidates on its own,
// and OrbitControls invalidates on every camera change, so a lower ambient rate never drops a reaction.
// Between ambient frames the loop sleeps on a timer, not on requestAnimationFrame: a rAF loop that only
// draws every Nth callback still wakes the page and WebView2's compositor on every display refresh (the
// probe showed page fps ~93 with the map drawing 12). Only requested frames (camera, hover, data), the
// active tier and the hot start run on rAF. Animations read the `anim` clock, which skips the time the map
// slept, so waking up continues every motion smoothly instead of snapping it forward.

const HOT_MS = 1500;
const BLUR_FREEZE_MS = 30_000;
// No pointer, wheel or key input for 1 minute while active: smoothly fade motion & lights down, then stop.
// When no session is running, settle to static (0 fps) 3 s after the last input so idle reading costs 0% GPU.
const IDLE_STOP_MS = 60_000;
const IDLE_STATIC_MS = 3_000;
const FADE_OUT_MS = 3_000;
// Pointer-down, wheel or key input within this long: ambient animation runs at 60 fps.
const ACTIVE_MS = 2500;
const ACTIVE_FPS = 60;
// Gaps longer than this between two drawn frames (the map was asleep or stopped) count as one normal frame
// for the animations: the sweeps, ripples and the camera glide continue from where they were instead of
// jumping by however long the map slept.
const MAX_ANIM_GAP_S = 0.3;

// Animation clock shared by everything that moves in the scene. Unlike R3F's clock it doesn't run while the
// map sleeps, so waking up never makes the radar sweeps or the camera snap. Advanced once per drawn frame by
// FrameGovernor (useFrame priority -1, before every other frame callback).
// `power` (0..1) eases motion and brightness down during standby fade-out and back up on wake.
const anim = { t: 0, dt: 0, power: 1 };

// ---- Startup gate ---------------------------------------------------------------------------------------------
//
// Opening Relie with the 3D table showed a black map for seconds on some laptops (fast ones too). The first
// frame compiles every shader in the scene (ground, nebula, stars, sparkles, beams, markers...); on Windows,
// WebView2 goes through ANGLE -> D3D11, and those compiles block the main thread inside that one gl.render.
// So: compile them first with compileAsync (KHR_parallel_shader_compile, off the main thread where the driver
// supports it), draw nothing until it's done (the canvas stays transparent and the caller keeps the 2D radar
// in front), then draw and report ready. WARMUP_MAX_MS caps the wait if compileAsync never settles.
const WARMUP_MAX_MS = 6000;

// Startup timings (ms since the page started) for the FPS probe: shows on the slow machine which phase costs
// the time. `chunk` is when this module was evaluated (three.js + the table loaded), the rest are per mount.
const startup = {
  chunk: typeof performance !== 'undefined' ? performance.now() : 0,
  mounted: 0,
  created: 0,
  compiled: 0,
  compileMs: 0,
  firstFrame: 0,
  firstFrameMs: 0,
  programs: 0,
  timedOut: false,
};

function StartupGate({ onReady }: { onReady?: () => void }) {
  const gl = useThree((s) => s.gl);
  const scene = useThree((s) => s.scene);
  const camera = useThree((s) => s.camera);
  const invalidate = useThree((s) => s.invalidate);
  const warm = useRef(false);
  const reported = useRef(false);
  const onReadyRef = useRef(onReady);
  useEffect(() => {
    onReadyRef.current = onReady;
  }, [onReady]);

  useEffect(() => {
    let alive = true;
    const t0 = performance.now();
    const done = (timedOut: boolean) => {
      if (!alive || warm.current) return;
      warm.current = true;
      startup.compiled = performance.now();
      startup.compileMs = startup.compiled - t0;
      startup.timedOut = timedOut;
      invalidate();
    };
    let p: Promise<unknown>;
    try {
      p = gl.compileAsync(scene, camera);
    } catch {
      p = Promise.resolve();
    }
    p.then(
      () => done(false),
      () => done(false)
    );
    const t = window.setTimeout(() => done(true), WARMUP_MAX_MS);
    return () => {
      alive = false;
      window.clearTimeout(t);
    };
  }, [gl, scene, camera, invalidate]);

  // Priority 1: R3F stops drawing on its own and this draws, after every other frame callback (priority <= 0).
  useFrame(() => {
    if (!warm.current) return;
    const t0 = performance.now();
    gl.render(scene, camera);
    if (reported.current) return;
    reported.current = true;
    startup.firstFrame = performance.now();
    startup.firstFrameMs = startup.firstFrame - t0;
    startup.programs = gl.info.programs?.length ?? 0;
    console.info(
      `[OpsStage] startup: chunk ${startup.chunk.toFixed(0)} · mounted ${startup.mounted.toFixed(0)} · gl ${startup.created.toFixed(0)} · ` +
        `compile ${startup.compileMs.toFixed(0)} ms${startup.timedOut ? ' (timed out)' : ''} · first frame ${startup.firstFrameMs.toFixed(0)} ms · ` +
        `${startup.programs} programs`
    );
    // Hand over on the next frame, once this one is on screen.
    requestAnimationFrame(() => onReadyRef.current?.());
  }, 1);

  return null;
}
// Shortest gap between two drawn frames: cap at ~60 fps even on 144 Hz displays.
const MIN_FRAME_MS = 16;

// Debug counters for the FPS probe below. Plain module state: bumped from the render loop, read once a
// second, never through React (a re-render per frame would itself cost frames).
const fpsStats = { frames: 0, governor: 0, controls: 0, requests: 0, mode: 'idle', wakes: {} as Record<string, number> };
const countWake = (src: string) => {
  fpsStats.wakes[src] = (fpsStats.wakes[src] ?? 0) + 1;
};
// Pointer moves smaller than this (px) don't wake the map: a resting cursor on a jittery touchpad or mouse, or
// labels moving under a still cursor, otherwise kept it at full frame rate forever.
const WAKE_MOVE_PX = 3;

function FrameGovernor({
  parked,
  covered,
  anyRunning,
  wakeKey,
  root,
}: {
  parked: boolean;
  covered: boolean;
  anyRunning: boolean;
  wakeKey: unknown;
  root: React.RefObject<HTMLDivElement | null>;
}) {
  const set = useThree((s) => s.set);
  const get = useThree((s) => s.get);
  const hotUntil = useRef(performance.now() + HOT_MS);
  const parkedRef = useRef(parked);
  parkedRef.current = parked;
  const coveredRef = useRef(covered);
  coveredRef.current = covered;
  const runningRef = useRef(anyRunning);
  runningRef.current = anyRunning;
  const kick = useRef<() => void>(() => {});
  const wakeActive = useRef<() => void>(() => {});

  const targetPower = useRef(1);

  useFrame((_, raw) => {
    const rawDt = raw > MAX_ANIM_GAP_S ? 1 / 60 : raw;
    const rate = targetPower.current > anim.power ? 4.0 : 1.5;
    anim.power += (targetPower.current - anim.power) * Math.min(1, rawDt * rate);
    if (Math.abs(targetPower.current - anim.power) < 0.005) anim.power = targetPower.current;
    anim.dt = rawDt * anim.power;
    anim.t += anim.dt;
    const el = root.current;
    if (el) {
      const dim = (0.68 + 0.32 * anim.power).toFixed(3);
      if (el.style.opacity !== dim) el.style.opacity = dim;
    }
  }, -1);

  // Waking from prop changes (e.g. a new running goal landing or Omnibar closing) resets the idle clock so
  // the blue running animation starts immediately instead of staying stuck in standby.
  useEffect(() => {
    countWake('props');
    if (!covered && document.visibilityState === 'visible') {
      wakeActive.current();
    } else {
      kick.current();
    }
  }, [wakeKey, parked, covered, anyRunning]);

  useEffect(() => {
    let raf = 0;
    let sleep = 0;
    let last = 0;
    let lastInput = performance.now();
    let lastMove = 0;
    let blurredAt = document.hasFocus() ? 0 : performance.now();
    // Every redraw request in the scene (OrbitControls on each camera change, R3F on each prop change, the
    // nebula bake) goes through the store's invalidate. Swap it for one that only marks the scene dirty; the
    // loop below draws it at most once per MIN_FRAME_MS. On the 144 Hz display a drag or a sector glide drew
    // 144 frames a second; capped, it draws every other display frame (72 fps, evenly paced).
    const base = get().invalidate;
    let pending = 0;

    const fps = (now: number): number => {
      if (document.visibilityState === 'hidden' || coveredRef.current) {
        targetPower.current = 0;
        return 0;
      }
      if (now < hotUntil.current) {
        targetPower.current = 1;
        return Infinity;
      }
      const idle = now - lastInput;
      if (idle < ACTIVE_MS) {
        targetPower.current = 1;
        return parkedRef.current ? 20 : ACTIVE_FPS;
      }
      const moveIdle = now - lastMove;
      const effectiveIdle = Math.min(idle, moveIdle);
      if (!runningRef.current && effectiveIdle > IDLE_STATIC_MS) {
        targetPower.current = 1;
        return 0;
      }
      const blurElapsed = blurredAt && lastInput < blurredAt && lastMove < blurredAt ? now - blurredAt : 0;
      // While a session is running in the focused window, keep the blue ambient motion alive; only freeze when blurred.
      const timeUntilStop = blurElapsed > 0 ? BLUR_FREEZE_MS - blurElapsed : runningRef.current ? Infinity : IDLE_STOP_MS - effectiveIdle;
      if (timeUntilStop <= 0) {
        targetPower.current = 0;
        return 0;
      }
      if (timeUntilStop < FADE_OUT_MS) {
        targetPower.current = Math.max(0, timeUntilStop / FADE_OUT_MS);
        return parkedRef.current ? 15 : 20;
      }
      targetPower.current = 1;
      return parkedRef.current ? 12 : 20;
    };
    const tick = (now: number) => {
      raf = 0;
      const rate = fps(now);
      fpsStats.mode =
        rate === 0
          ? coveredRef.current ? 'stopped (covered)' : 'standby'
          : rate === Infinity
          ? 'hot'
          : targetPower.current < 1
          ? `${rate} fps (dimming)`
          : `${rate} fps${blurredAt ? ' (blurred)' : rate === ACTIVE_FPS ? ' (active)' : parkedRef.current ? ' (parked)' : ''}`;
      if (pending > 0) fpsStats.mode += ' · moving';
      const since = now - last;
      if (since >= MIN_FRAME_MS) {
        if (pending > 0) {
          // Something asked for a frame (camera, hover, data): draw it, capped.
          last = now;
          base(pending);
          pending = 0;
        } else if (rate > 0 && (rate === Infinity || since >= 1000 / rate - 4)) {
          // Nothing asked: the ambient animation (beams, sparkles, ground pulse) at the governed rate.
          last = now;
          fpsStats.governor++;
          base();
        }
      }
      if (pending > 0 || rate >= ACTIVE_FPS) {
        // Something to draw now, or the smooth active tier: run on the display refresh so frames land evenly
        // (a timer between frames lands on alternating vsync gaps, which reads as judder in the sweeps).
        raf = requestAnimationFrame(tick);
        return;
      }
      if (rate === 0) return; // stopped until a request or an event below restarts the loop
      // Ambient: sleep until the next frame is due (a few ms early, the rAF lands it on a vsync).
      const due = Math.max(last + 1000 / rate, last + MIN_FRAME_MS) - 4;
      sleep = window.setTimeout(() => {
        sleep = 0;
        raf = requestAnimationFrame(tick);
      }, Math.max(0, due - performance.now()));
    };
    const start = () => {
      if (sleep) {
        window.clearTimeout(sleep);
        sleep = 0;
      }
      if (!raf) raf = requestAnimationFrame(tick);
    };
    kick.current = start;
    wakeActive.current = () => {
      lastInput = performance.now();
      if (document.hasFocus()) blurredAt = 0;
      start();
    };
    const throttled = (frames = 1) => {
      pending = Math.max(pending, frames);
      fpsStats.requests++;
      start();
    };
    set({ invalidate: throttled });
    // Input (pointer, wheel, keys, focus) only restarts the loop at the ambient rate; it never goes hot.
    // While the user drags or zooms, OrbitControls invalidates on every camera change by itself (and keeps
    // doing so while damping settles), and hover changes invalidate through React, so going hot on input only
    // kept the whole scene at the display rate for 2.5 s after every move for nothing. Hot is for what has no
    // other driver: the camera glide after a focus change and the moment after a data refresh (props above).
    const wakeFrom = (src: string) => {
      countWake(src);
      if (src === 'pointermove') {
        lastMove = performance.now();
      } else if (src !== 'props' && src !== 'visible') {
        lastInput = performance.now();
      }
      start();
    };
    let lastX = NaN;
    let lastY = NaN;
    const onPointerMove = (e: PointerEvent) => {
      if (Math.abs(e.clientX - lastX) < WAKE_MOVE_PX && Math.abs(e.clientY - lastY) < WAKE_MOVE_PX) return;
      lastX = e.clientX;
      lastY = e.clientY;
      wakeFrom('pointermove');
    };
    const onPointerDown = (e: PointerEvent) => {
      lastX = e.clientX;
      lastY = e.clientY;
      wakeFrom('pointerdown');
    };
    const onWheel = () => wakeFrom('wheel');
    const onKey = () => wakeFrom('keydown');
    const onFocus = () => {
      blurredAt = 0;
      wakeFrom('focus');
    };
    const onBlur = () => {
      blurredAt = performance.now();
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') wakeFrom('visible');
    };

    const el = root.current;
    const opts = { passive: true } as const;
    el?.addEventListener('pointermove', onPointerMove, opts);
    el?.addEventListener('pointerdown', onPointerDown, opts);
    el?.addEventListener('wheel', onWheel, opts);
    window.addEventListener('keydown', onKey);
    window.addEventListener('focus', onFocus);
    window.addEventListener('blur', onBlur);
    document.addEventListener('visibilitychange', onVisibility);
    start();
    return () => {
      if (raf) cancelAnimationFrame(raf);
      if (sleep) window.clearTimeout(sleep);
      kick.current = () => {};
      wakeActive.current = () => {};
      set({ invalidate: base });
      el?.removeEventListener('pointermove', onPointerMove);
      el?.removeEventListener('pointerdown', onPointerDown);
      el?.removeEventListener('wheel', onWheel);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('blur', onBlur);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [set, get, root]);

  return null;
}

// ---- FPS probe (debug) ----------------------------------------------------------------------------------------
//
// Ctrl+Shift+F toggles a small overlay (remembered in localStorage `relie.fps`) that shows, per second: frames
// actually rendered, how many invalidates came from the FrameGovernor, how many OrbitControls change events
// fired, and the rest (React prop changes, Nebula bake, anything else calling invalidate). The installed
// WebView has no devtools, so this is how to see who keeps the map drawing.

function FpsProbe() {
  const gl = useThree((s) => s.gl);
  const controls = useThree((s) => s.controls) as unknown as THREE.EventDispatcher<{ change: object }> | null;

  useFrame(() => {
    fpsStats.frames++;
  });

  useEffect(() => {
    if (!controls) return;
    const onChange = () => {
      fpsStats.controls++;
    };
    controls.addEventListener('change', onChange);
    return () => controls.removeEventListener('change', onChange);
  }, [controls]);

  useEffect(() => {
    let el: HTMLDivElement | null = null;
    let timer = 0;
    let last = performance.now();
    // Page-level smoothness, independent of the 3D scene: how many requestAnimationFrame callbacks the page gets
    // (drops below the display rate when the main thread or the compositor can't keep up, e.g. a janky chat
    // scroll), and main-thread long tasks (> 50 ms of script/layout). Long tasks during a janky scroll = our
    // JavaScript/React is the cost; no long tasks but low page fps = painting/compositing (GPU) is the cost.
    let pageRaf = 0;
    let pageFrames = 0;
    // Which GPU WebGL actually got (the installed WebView has no edge://gpu): "SwiftShader" or "Microsoft Basic
    // Render" here means software rendering, and every frame costs CPU instead of GPU.
    let gpu = 'unknown';
    try {
      const ctx = gl.getContext();
      const ext = ctx.getExtension('WEBGL_debug_renderer_info');
      gpu = String(ext ? ctx.getParameter(ext.UNMASKED_RENDERER_WEBGL) : ctx.getParameter(ctx.RENDERER));
    } catch {
      /* keep unknown */
    }
    const dpr = `${gl.getPixelRatio()}x of ${window.devicePixelRatio}`;
    let longN = 0;
    let longMs = 0;
    let longObs: PerformanceObserver | null = null;
    const pageTick = () => {
      pageFrames++;
      pageRaf = requestAnimationFrame(pageTick);
    };
    const show = () => {
      if (el) return;
      el = document.createElement('div');
      el.style.cssText =
        'position:fixed;left:8px;bottom:8px;z-index:2147483647;pointer-events:none;white-space:pre;' +
        'font:11px/1.35 ui-monospace,Consolas,monospace;color:#9EF;background:rgba(0,0,0,.78);' +
        'padding:6px 8px;border:1px solid rgba(125,211,252,.35);border-radius:6px';
      el.textContent = 'fps probe: measuring…';
      document.body.appendChild(el);
      fpsStats.frames = fpsStats.governor = fpsStats.controls = fpsStats.requests = 0;
      fpsStats.wakes = {};
      last = performance.now();
      pageFrames = longN = longMs = 0;
      pageRaf = requestAnimationFrame(pageTick);
      try {
        longObs = new PerformanceObserver((list) => {
          for (const e of list.getEntries()) {
            longN++;
            longMs += e.duration;
          }
        });
        longObs.observe({ type: 'longtask', buffered: false });
      } catch {
        longObs = null; // longtask not supported: the line shows n/a
      }
      timer = window.setInterval(() => {
        const now = performance.now();
        const k = 1000 / Math.max(1, now - last);
        last = now;
        const f = fpsStats.frames * k;
        const g = fpsStats.governor * k;
        const c = fpsStats.controls * k;
        const wakes =
          Object.entries(fpsStats.wakes)
            .map(([src, n]) => `${src} ${(n * k).toFixed(0)}`)
            .join(' · ') || 'none';
        if (el)
          el.textContent =
            `frames/s    ${f.toFixed(0)}
` +
            `governor/s  ${g.toFixed(0)}  (${fpsStats.mode})
` +
            `controls/s  ${c.toFixed(0)}
` +
            `requests/s  ${(fpsStats.requests * k).toFixed(0)} asked → ${Math.max(0, f - g).toFixed(0)} drawn (cap ${Math.round(1000 / MIN_FRAME_MS)})
` +
            `wakes/s     ${wakes}
` +
            `page fps    ${(pageFrames * k).toFixed(0)} (this probe keeps rAF running) · long tasks ${
              longObs ? `${(longN * k).toFixed(0)}/s, ${(longMs * k).toFixed(0)} ms/s` : 'n/a'
            }
` +
            `focus ${document.hasFocus() ? 'yes' : 'no'} · ${document.visibilityState} · dpr ${dpr}
` +
            `gpu ${gpu}
` +
            `startup     chunk ${(startup.chunk / 1000).toFixed(2)}s · gl ${(startup.created / 1000).toFixed(2)}s · compile ${startup.compileMs.toFixed(0)} ms${
              startup.timedOut ? ' (timed out)' : ''
            } · 1st frame ${startup.firstFrameMs.toFixed(0)} ms (${startup.programs} programs) · shown ${(startup.firstFrame / 1000).toFixed(2)}s`;
        fpsStats.frames = fpsStats.governor = fpsStats.controls = fpsStats.requests = 0;
        fpsStats.wakes = {};
        pageFrames = longN = longMs = 0;
      }, 1000);
    };
    const hide = () => {
      window.clearInterval(timer);
      cancelAnimationFrame(pageRaf);
      longObs?.disconnect();
      longObs = null;
      el?.remove();
      el = null;
    };
    const read = () => {
      try {
        return !!localStorage.getItem('relie.fps');
      } catch {
        return false;
      }
    };
    if (read()) show();
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey && e.shiftKey && (e.key === 'F' || e.key === 'f'))) return;
      e.preventDefault();
      const on = !el;
      try {
        if (on) localStorage.setItem('relie.fps', '1');
        else localStorage.removeItem('relie.fps');
      } catch {
        /* storage blocked: toggle for this session only */
      }
      if (on) show();
      else hide();
    };
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('keydown', onKey);
      hide();
    };
  }, [gl]);

  return null;
}

// ---- Open Tactical Ground Expanse (Boundless & Scalable) ----------------------------------------------------

const groundVertex = /* glsl */ `
  varying vec3 vW;
  void main() {
    vec4 w = modelMatrix * vec4(position, 1.0);
    vW = w.xyz;
    gl_Position = projectionMatrix * viewMatrix * w;
  }
`;
// The land/coast pattern is static in world space, but it was a 5-octave noise (20 hashes) evaluated for every
// ground pixel on every frame, and the ground fills most of the screen. It is baked once into a half-float
// texture over the faded disk (|x|,|z| <= radius) and sampled; the coast smoothstep still runs per pixel on the
// interpolated value, so the thin coast line stays sharp. Re-baked when the radius changes or the context is lost.
const groundHashGlsl = /* glsl */ `
  float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
`;
const landBakeFragment = /* glsl */ `
  uniform float uRadius;
  varying vec2 vUv;
  ${groundHashGlsl}
  float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), f.x), mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), f.x), f.y);
  }
  float fbm(vec2 p) {
    float v = 0.0, a = 0.5;
    for (int i = 0; i < 5; i++) { v += a * noise(p); p *= 2.03; a *= 0.5; }
    return v;
  }
  void main() {
    vec2 p = (vUv * 2.0 - 1.0) * uRadius;
    gl_FragColor = vec4(fbm(p * 0.28 + 3.1), 0.0, 0.0, 1.0);
  }
`;
const LAND_TEX = 1024;
const groundFragment = /* glsl */ `
  uniform float uTime;
  uniform float uActive;
  uniform float uRadius;
  uniform sampler2D uLand;
  varying vec3 vW;
  ${groundHashGlsl}
  float grid(vec2 p, float step, float w) {
    vec2 q = p / step;
    vec2 g = abs(fract(q - 0.5) - 0.5) / fwidth(q);
    return 1.0 - min(min(g.x, g.y) / w, 1.0);
  }
  void main() {
    vec2 p = vW.xz;
    float dist = length(p);

    // Smooth radial fade into infinite cosmic space - no encapsulating rectangle lines!
    float fade = 1.0 - smoothstep(14.0, uRadius, dist);
    if (fade <= 0.001) discard;

    vec3 col = vec3(0.007, 0.016, 0.034);
    float land = texture2D(uLand, p / (2.0 * uRadius) + 0.5).r;
    float mask = smoothstep(0.5, 0.56, land);
    col += vec3(0.012, 0.036, 0.062) * mask;

    float coastD = abs(land - 0.53);
    col += vec3(0.08, 0.26, 0.42) * (1.0 - smoothstep(0.0, 0.01, coastD)) * 0.24;

    // Tactical Coordinate Grids
    col += vec3(0.05, 0.16, 0.26) * grid(p, 0.25, 1.0) * 0.18;
    col += vec3(0.12, 0.32, 0.50) * grid(p, 1.0, 1.3) * 0.28;
    col += vec3(0.18, 0.45, 0.68) * grid(p, 5.0, 1.5) * 0.22;

    // Circuit sparkles & expanding radar wave: only compute per-pixel when active
    if (uActive > 0.005) {
      vec2 cell = floor(p * 7.0);
      vec2 f = fract(p * 7.0) - 0.5;
      float lit = step(0.82, hash(cell)) * mask;
      float dotv = 1.0 - smoothstep(0.05, 0.12, length(f));
      float tw = 0.6 + 0.4 * sin(uTime * (0.6 + hash(cell + 7.0) * 1.8) + hash(cell) * 30.0);
      col += vec3(0.22, 0.55, 0.85) * dotv * lit * tw * 0.35 * uActive;

      float waveR = fract(uTime * 0.05) * uRadius * 0.85;
      float ringD = abs(dist - waveR);
      float wavePulse = exp(-pow(ringD * 0.7, 2.0));
      col += vec3(0.08, 0.25, 0.42) * wavePulse * 0.5 * uActive;
    }

    col *= fade;
    gl_FragColor = vec4(col, fade);
  }
`;

function OpenGroundField({
  radius,
  active,
  onResetFocus,
}: {
  radius: number;
  active: boolean;
  onResetFocus?: () => void;
}) {
  const mat = useRef<THREE.ShaderMaterial>(null);
  const gl = useThree((s) => s.gl);
  const invalidate = useThree((s) => s.invalidate);
  const land = useMemo(
    () =>
      new THREE.WebGLRenderTarget(LAND_TEX, LAND_TEX, {
        type: THREE.UnsignedByteType,
        depthBuffer: false,
        generateMipmaps: false,
        minFilter: THREE.LinearFilter,
        magFilter: THREE.LinearFilter,
      }),
    []
  );
  useEffect(() => () => land.dispose(), [land]);
  const uniforms = useMemo(
    () => ({ uTime: { value: 0 }, uRadius: { value: radius }, uActive: { value: 0 }, uLand: { value: land.texture } }),
    [radius, land]
  );
  useEffect(() => {
    const scene = new THREE.Scene();
    const geo = new THREE.PlaneGeometry(2, 2);
    const bakeMat = new THREE.ShaderMaterial({
      vertexShader: nebulaBakeVertex,
      fragmentShader: landBakeFragment,
      uniforms: { uRadius: { value: radius } },
      depthTest: false,
      depthWrite: false,
    });
    const quad = new THREE.Mesh(geo, bakeMat);
    quad.frustumCulled = false;
    scene.add(quad);
    const cam = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
    const bake = () => {
      const prev = gl.getRenderTarget();
      gl.setRenderTarget(land);
      gl.render(scene, cam);
      gl.setRenderTarget(prev);
      invalidate();
    };
    bake();
    const el = gl.domElement;
    el.addEventListener('webglcontextrestored', bake);
    return () => {
      el.removeEventListener('webglcontextrestored', bake);
      geo.dispose();
      bakeMat.dispose();
    };
  }, [gl, land, radius, invalidate]);
  useFrame(() => {
    if (!mat.current) return;
    const dt = anim.dt;
    mat.current.uniforms.uTime.value += dt;
    mat.current.uniforms.uRadius.value = radius;
    const u = mat.current.uniforms.uActive;
    u.value += ((active ? 1 : 0) * anim.power - u.value) * Math.min(1, dt * 2);
  });

  return (
    <mesh
      rotation-x={-Math.PI / 2}
      position={[0, 0, 0]}
      renderOrder={LAYER.ground}
      onClick={(e) => {
        e.stopPropagation();
        if (wasDrag(e)) return;
        onResetFocus?.();
      }}
    >
      <planeGeometry args={[radius * 2.3, radius * 2.3]} />
      <shaderMaterial
        ref={mat}
        uniforms={uniforms}
        vertexShader={groundVertex}
        fragmentShader={groundFragment}
        transparent
        depthWrite={false}
      />
    </mesh>
  );
}

/** A soft radial glow texture for marker halos. */
let glowTex: THREE.CanvasTexture | null = null;
function glowTexture(): THREE.CanvasTexture {
  if (glowTex) return glowTex;
  const c = document.createElement('canvas');
  c.width = c.height = 128;
  const g = c.getContext('2d')!;
  const grad = g.createRadialGradient(64, 64, 0, 64, 64, 64);
  grad.addColorStop(0, 'rgba(255,255,255,1)');
  grad.addColorStop(0.18, 'rgba(255,255,255,0.55)');
  grad.addColorStop(0.45, 'rgba(255,255,255,0.14)');
  grad.addColorStop(1, 'rgba(255,255,255,0)');
  g.fillStyle = grad;
  g.fillRect(0, 0, 128, 128);
  glowTex = new THREE.CanvasTexture(c);
  return glowTex;
}

function Halo({ color, size, strength = 1, pulse = 0 }: { color: string; size: number; strength?: number; pulse?: number }) {
  const mat = useRef<THREE.MeshBasicMaterial>(null);
  const tex = useMemo(() => glowTexture(), []);
  const c = useMemo(() => new THREE.Color(color), [color]);
  useFrame(() => {
    if (mat.current && pulse > 0) mat.current.opacity = strength * (0.75 + 0.25 * Math.sin(anim.t * pulse));
  });
  return (
    <mesh rotation-x={-Math.PI / 2} position-y={0.004} raycast={noRaycast} renderOrder={LAYER.halo}>
      <planeGeometry args={[size, size]} />
      <meshBasicMaterial
        ref={mat}
        map={tex}
        color={c}
        transparent
        opacity={strength}
        depthWrite={false}
        blending={THREE.AdditiveBlending}
        toneMapped={false}
      />
    </mesh>
  );
}

// ---- Zone (Open Circular Project Sector - No Encapsulating Box Lines) ----------------------------------------

function Bar({ x, z, w, d, color, opacity }: { x: number; z: number; w: number; d: number; color: THREE.Color; opacity: number }) {
  return (
    <mesh position={[x, 0.006, z]} rotation-x={-Math.PI / 2} raycast={noRaycast} renderOrder={LAYER.rings}>
      <planeGeometry args={[w, d]} />
      <meshBasicMaterial color={color} transparent opacity={opacity} toneMapped={false} depthWrite={false} />
    </mesh>
  );
}

function Sweep({ r, color, speed }: { r: number; color: string; speed: number }) {
  const ref = useRef<THREE.Group>(null);
  useFrame(() => {
    if (ref.current) ref.current.rotation.z -= anim.dt * speed;
  });
  const c = useMemo(() => bright(color, 1.4), [color]);
  return (
    <group rotation-x={-Math.PI / 2}>
      <group ref={ref}>
        {[0.2, 0.14, 0.09, 0.05, 0.025].map((o, i) => (
          <mesh key={i} raycast={noRaycast} renderOrder={LAYER.sweep}>
            <ringGeometry args={[0.04, r, 24, 1, i * 0.12, 0.12]} />
            <meshBasicMaterial color={c} transparent opacity={o} depthWrite={false} toneMapped={false} side={THREE.DoubleSide} blending={THREE.AdditiveBlending} />
          </mesh>
        ))}
        <mesh position={[r / 2, 0, 0]} raycast={noRaycast} renderOrder={LAYER.sweep}>
          <planeGeometry args={[r, 0.008]} />
          <meshBasicMaterial color={c} transparent opacity={0.6} toneMapped={false} depthWrite={false} side={THREE.DoubleSide} />
        </mesh>
      </group>
    </group>
  );
}

const ZoneFloor = memo(function ZoneFloor({
  zone,
  dim,
  focused,
  isHovered,
  onHoverSector,
  onPickSector,
}: {
  zone: Zone;
  dim: boolean;
  focused: boolean;
  isHovered: boolean;
  onHoverSector: (name: string | null) => void;
  onPickSector: (name: string, focused: boolean) => void;
}) {
  const tint = zoneTint(zone);
  const quiet = zone.bodies.length === 0;
  const k = dim ? 0.16 : 1;
  const ringC = useMemo(() => bright(focused ? '#BAE6FD' : '#7DD3FC', focused ? 1.5 : 1.1), [focused]);

  return (
    <group position={[zone.cx, 0, zone.cz]}>
      {/* Interactive sector area: circular floor disk with soft hover glow */}
      <mesh
        position={[0, 0.003, 0]}
        rotation-x={-Math.PI / 2}
        renderOrder={LAYER.disk}
        onClick={(e) => {
          e.stopPropagation();
          if (wasDrag(e)) return;
          onPickSector(zone.name, focused);
        }}
        onPointerOver={(e) => {
          e.stopPropagation();
          onHoverSector(zone.name);
          document.body.style.cursor = 'pointer';
        }}
        onPointerOut={() => {
          onHoverSector(null);
          document.body.style.cursor = '';
        }}
      >
        <circleGeometry args={[SCOPE_R.idle + 0.35, 48]} />
        <meshBasicMaterial
          color={tint}
          transparent
          opacity={(focused ? 0.065 : isHovered ? 0.045 : quiet ? 0.01 : 0.02) * k}
          depthWrite={false}
        />
      </mesh>

      {/* Soft circular aura on the ground when focused or hovered */}
      {(focused || isHovered) && (
        <Halo
          color={tint}
          size={(SCOPE_R.idle + 0.45) * 2}
          strength={(focused ? 0.35 : 0.2) * k}
        />
      )}

      {/* Concentric Scope rings + crosshairs */}
      <group position={[0, 0.005, 0]}>
        {(['now', 'run', 'idle'] as CosmicRing[]).map((ring) => (
          <mesh key={ring} rotation-x={-Math.PI / 2} raycast={noRaycast} renderOrder={LAYER.rings}>
            <ringGeometry args={[SCOPE_R[ring] - 0.005, SCOPE_R[ring] + 0.005, 96]} />
            <meshBasicMaterial
              color={ringC}
              transparent
              opacity={(focused ? 0.55 : 0.28) * k}
              toneMapped={false}
              depthWrite={false}
              side={THREE.DoubleSide}
            />
          </mesh>
        ))}
        <Bar x={0} z={0} w={SCOPE_R.idle * 2.15} d={0.005} color={ringC} opacity={(focused ? 0.28 : 0.14) * k} />
        <Bar x={0} z={0} w={0.005} d={SCOPE_R.idle * 2.15} color={ringC} opacity={(focused ? 0.28 : 0.14) * k} />
        {!dim && !quiet && <Sweep r={SCOPE_R.idle + 0.04} color={tint} speed={zone.working > 0 ? 1.4 : 0.5} />}
      </group>

      {/* Focused outer orbital beacon ring */}
      {focused && (
        <mesh position={[0, 0.006, 0]} rotation-x={-Math.PI / 2} raycast={noRaycast} renderOrder={LAYER.beacon}>
          <ringGeometry args={[SCOPE_R.idle + 0.18, SCOPE_R.idle + 0.20, 96]} />
          <meshBasicMaterial color={bright('#38BDF8', 1.8)} transparent opacity={0.8} toneMapped={false} depthWrite={false} side={THREE.DoubleSide} />
        </mesh>
      )}

      {/* Sector tag anchor placed on the outer edge */}
      <Anchor id={'__zone_' + zone.name} position={[0, 0, -(SCOPE_R.idle + 0.28)]} />
    </group>
  );
});

// ---- Goal Markers & Orbiting Sessions ------------------------------------------------------------------------

function Ripple({ color, period = 2.4, max = 2.4, delay = 0, base = 0.1 }: { color: string; period?: number; max?: number; delay?: number; base?: number }) {
  const ref = useRef<THREE.Mesh>(null);
  const mat = useRef<THREE.MeshBasicMaterial>(null);
  const c = useMemo(() => bright(color, 1.8), [color]);
  useFrame(() => {
    const p = ((anim.t + delay) % period) / period;
    if (ref.current) ref.current.scale.setScalar(1 + p * (max - 1));
    if (mat.current) mat.current.opacity = 0.65 * (1 - p);
  });
  return (
    <mesh ref={ref} rotation-x={-Math.PI / 2} raycast={noRaycast}>
      <ringGeometry args={[base, base * 1.12, 64]} />
      <meshBasicMaterial ref={mat} color={c} transparent depthWrite={false} toneMapped={false} side={THREE.DoubleSide} />
    </mesh>
  );
}

function Target({ color, base }: { color: string; base: number }) {
  const c = useMemo(() => bright(color, 1.6), [color]);
  return (
    <group rotation-x={-Math.PI / 2}>
      {[2.6, 3.6, 4.8].map((k, i) => (
        <mesh key={k} raycast={noRaycast}>
          <ringGeometry args={[base * k, base * k + 0.008, 64]} />
          <meshBasicMaterial color={c} transparent opacity={0.7 - i * 0.18} toneMapped={false} depthWrite={false} side={THREE.DoubleSide} />
        </mesh>
      ))}
    </group>
  );
}

const beamVertex = /* glsl */ `
  varying vec2 vUv;
  void main() {
    vUv = uv;
    gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  }
`;
const beamFragment = /* glsl */ `
  uniform float uTime;
  uniform vec3 uColor;
  uniform float uPower;
  varying vec2 vUv;
  void main() {
    float y = vUv.y;
    float fall = pow(1.0 - y, 1.5);
    float bands = 0.6 + 0.4 * sin(y * 24.0 - uTime * 5.0);
    float a = fall * bands * uPower;
    gl_FragColor = vec4(uColor * a * 2.2, a);
  }
`;

/** Every working goal gets the same beam: same size, and its animation runs on the shared scene clock
 *  (not a per-mount timer), so all beams pulse in sync whatever the sector or when they appeared. */
const BEAM_BASE = 0.075;
const BEAM_HEIGHT = 1.9;
function LightColumn({ color, height = BEAM_HEIGHT, base = BEAM_BASE }: { color: string; height?: number; base?: number }) {
  const outer = useMemo(() => ({ uTime: { value: 0 }, uColor: { value: new THREE.Color(color) }, uPower: { value: 0.5 } }), [color]);
  const core = useMemo(() => ({ uTime: { value: 0 }, uColor: { value: new THREE.Color('#E0F2FE') }, uPower: { value: 0.85 } }), []);
  const outerMat = useRef<THREE.ShaderMaterial>(null);
  const coreMat = useRef<THREE.ShaderMaterial>(null);
  useFrame(() => {
    const t = anim.t;
    if (outerMat.current) outerMat.current.uniforms.uTime.value = t;
    if (coreMat.current) coreMat.current.uniforms.uTime.value = 0.7 + t * 1.3;
  });
  const common = {
    vertexShader: beamVertex,
    fragmentShader: beamFragment,
    transparent: true,
    depthWrite: false,
    blending: THREE.AdditiveBlending,
    side: THREE.DoubleSide,
    toneMapped: false,
  } as const;
  const emitter = useRef<THREE.Group>(null);
  const ec = useMemo(() => bright(color, 2), [color]);
  useFrame(() => {
    if (!emitter.current) return;
    emitter.current.rotation.y = anim.t * 0.8;
    emitter.current.position.y = height + 0.05 + Math.sin(anim.t * 1.6) * 0.03;
  });
  return (
    <group>
      <group ref={emitter} position-y={height + 0.05}>
        <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <ringGeometry args={[base * 0.9, base * 1.25, 6]} />
          <meshBasicMaterial color={ec} toneMapped={false} side={THREE.DoubleSide} transparent opacity={0.9} fog={false} />
        </mesh>
        <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <ringGeometry args={[base * 1.6, base * 1.7, 6, 1, 0, Math.PI * 1.3]} />
          <meshBasicMaterial color={ec} toneMapped={false} side={THREE.DoubleSide} transparent opacity={0.5} fog={false} />
        </mesh>
        <mesh raycast={noRaycast}>
          <sphereGeometry args={[base * 0.35, 12, 12]} />
          <meshBasicMaterial color={bright('#E0F2FE', 2.4)} toneMapped={false} fog={false} />
        </mesh>
      </group>
      <mesh position-y={height / 2} raycast={noRaycast}>
        <cylinderGeometry args={[base * 0.5, base, height, 24, 1, true]} />
        <shaderMaterial ref={outerMat} uniforms={outer} {...common} />
      </mesh>
      <mesh position-y={height / 2} raycast={noRaycast}>
        <cylinderGeometry args={[base * 0.1, base * 0.25, height, 12, 1, true]} />
        <shaderMaterial ref={coreMat} uniforms={core} {...common} />
      </mesh>
    </group>
  );
}

function SessionLink3D({ session, held }: { session: PlacedSession; held: boolean }) {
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
  const c = useMemo(() => bright(color, held ? 2.0 : moon.running || moon.unseen ? 1.5 : 1.05), [color, held, moon.running, moon.unseen]);

  const dots = useMemo(() => {
    const pts: [number, number, number][] = [];
    const count = 15;
    for (let i = 1; i <= count; i++) {
      const t = 0.08 + (i / (count + 1)) * 0.82;
      const mt = 1 - t;
      const px = mt * mt * goalX + 2 * mt * t * cx + t * t * x;
      const pz = mt * mt * goalZ + 2 * mt * t * cz + t * t * z;
      pts.push([px, 0.014, pz]);
    }
    return pts;
  }, [goalX, goalZ, cx, cz, x, z]);

  return (
    <group>
      {dots.map((pos, i) => (
        <mesh key={i} position={pos} rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <circleGeometry args={[held ? 0.011 : 0.008, 8]} />
          <meshBasicMaterial color={c} transparent opacity={held ? 0.95 : 0.55} toneMapped={false} depthWrite={false} />
        </mesh>
      ))}
    </group>
  );
}

function SessionNode3D({
  session,
  interactive,
  held,
  onOpen,
}: {
  session: PlacedSession;
  interactive: boolean;
  held: boolean;
  onOpen?: (sessionId: string) => void;
}) {
  const { moon, x, z } = session;
  const ref = useRef<THREE.Group>(null);
  const ctx = useContext(LabelCtx);

  useFrame(() => {
    if (!ref.current) return;
    if (moon.running) {
      const pulse = 1 + 0.1 * Math.sin(anim.t * 3.5);
      const baseScale = held ? 1.24 : 1.0;
      ref.current.scale.setScalar(baseScale * pulse);
    } else {
      ref.current.scale.setScalar(held ? 1.24 : 1.0);
    }
  });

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
  const ringC = useMemo(() => bright(color, held ? 2.1 : moon.running || moon.unseen ? 1.7 : 1.15), [color, held, moon.running, moon.unseen]);
  const coreHex = moon.running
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
  const coreC = useMemo(() => bright(coreHex, 1.6), [coreHex]);

  return (
    <group ref={ref} position={[x, 0.016, z]}>
      {/* Dark tactical disc base */}
      <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
        <circleGeometry args={[0.086, 24]} />
        <meshBasicMaterial color="#050914" transparent opacity={0.86} depthWrite={false} />
      </mesh>
      {/* Glowing outer ring */}
      <mesh rotation-x={-Math.PI / 2} position={[0, 0.001, 0]} raycast={noRaycast}>
        <ringGeometry args={[0.08, 0.098, 32]} />
        <meshBasicMaterial color={ringC} transparent opacity={held ? 1 : 0.82} toneMapped={false} side={THREE.DoubleSide} depthWrite={false} />
      </mesh>
      {/* Inner character/agent emblem: glowing core + shoulders arc */}
      <mesh position={[0, 0.014, -0.012]} raycast={noRaycast}>
        <sphereGeometry args={[0.022, 14, 14]} />
        <meshBasicMaterial color={coreC} toneMapped={false} />
      </mesh>
      <mesh rotation-x={-Math.PI / 2} position={[0, 0.004, 0.016]} raycast={noRaycast}>
        <ringGeometry args={[0.024, 0.044, 16, 1, 0, Math.PI]} />
        <meshBasicMaterial color={coreC} transparent opacity={0.9} toneMapped={false} side={THREE.DoubleSide} depthWrite={false} />
      </mesh>
      {/* Generous hit area */}
      <mesh
        onClick={(e: ThreeEvent<MouseEvent>) => {
          if (!interactive || !onOpen) return;
          e.stopPropagation();
          if (wasDrag(e)) return;
          onOpen(moon.id);
        }}
        onPointerOver={(e) => {
          if (!interactive || ctx?.dragging.current) return;
          e.stopPropagation();
          ctx?.setHoverMoon(moon);
          document.body.style.cursor = 'pointer';
        }}
        onPointerOut={(e) => {
          e.stopPropagation();
          ctx?.setHoverMoon(null);
          document.body.style.cursor = '';
        }}
      >
        <sphereGeometry args={[0.135, 12, 12]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>
    </group>
  );
}

const GoalMarker = memo(function GoalMarker({
  body,
  zoneName,
  position,
  onSelect,
  onFocusSector,
  interactive,
  dim,
  inFocus,
  hovered,
}: {
  body: CosmicBody;
  /** The zone this goal is drawn in: "Other" when its project isn't a sector. */
  zoneName: string;
  position: [number, number, number];
  onSelect: (id: string) => void;
  onFocusSector?: (sec: string) => void;
  interactive: boolean;
  dim: boolean;
  inFocus: boolean;
  hovered: boolean;
}) {
  const ctx = useContext(LabelCtx);
  const hover = inFocus && hovered;
  const status = statusOf(body);
  const color = statusColor(status, body.wave);
  const runColor = body.wave ? WAVE_RUN : RUN_BLUE;
  const doneColor = body.wave ? WAVE_DONE : DONE_GREEN;
  const s = status === 'now' ? 0.055 : status === 'open' ? 0.045 : 0.05;
  const hot = hover || body.locked;
  const glow = useMemo(() => bright(color, status === 'open' ? 1.15 : 1.8), [color, status]);
  const fade = dim ? 0.25 : 1;

  return (
    <group position={position}>
      {!dim && (
        <Halo
          color={color}
          size={status === 'now' ? 0.95 : status === 'open' ? 0.5 : 0.7}
          strength={status === 'now' ? 0.85 : status === 'error' ? 0.5 : status === 'open' ? 0.28 : 0.6}
          pulse={status === 'now' ? 2.2 : 0}
        />
      )}
      {!dim && body.running && <Ripple color={runColor} period={2.2} max={2.6} base={BEAM_BASE} />}
      {!dim && body.running && <LightColumn color={runColor} />}
      {!dim && status === 'now' && <Target color={NEED_AMBER} base={s} />}
      {!dim && status === 'now' && <Ripple color={NEED_AMBER} period={2.6} max={3.4} base={s * 1.6} delay={body.running ? 1.1 : 0} />}
      {!dim && status === 'done' && <Ripple color={doneColor} period={2.6} max={2.4} base={s * 1.5} />}

      <mesh scale={hot ? 1.35 : 1} raycast={noRaycast}>
        <sphereGeometry args={[s, 24, 24]} />
        <meshBasicMaterial color={glow} toneMapped={false} transparent={dim} opacity={fade} />
      </mesh>
      <mesh rotation-x={-Math.PI / 2} scale={hot ? 1.35 : 1} raycast={noRaycast}>
        <ringGeometry args={[s * 1.7, s * 1.9, 48]} />
        <meshBasicMaterial color={glow} toneMapped={false} transparent opacity={0.75 * fade} side={THREE.DoubleSide} depthWrite={false} />
      </mesh>
      {body.locked && (
        <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <ringGeometry args={[s * 3.2, s * 3.35, 4, 1, Math.PI / 4]} />
          <meshBasicMaterial color={bright('#FFFFFF', 1.6)} toneMapped={false} side={THREE.DoubleSide} />
        </mesh>
      )}

      <mesh
        onClick={(e: ThreeEvent<MouseEvent>) => {
          if (!interactive) return;
          e.stopPropagation();
          if (wasDrag(e)) return;
          if (!inFocus) {
            onFocusSector?.(zoneName);
            return;
          }
          onSelect(body.id);
        }}
        onPointerOver={(e) => {
          if (!interactive || ctx?.dragging.current) return;
          if (!inFocus) return; // In general view, do not hover individual goals
          e.stopPropagation();
          ctx?.setHoverId(body.id);
          document.body.style.cursor = 'pointer';
        }}
        onPointerOut={() => {
          if (!inFocus) return;
          ctx?.setHoverId(null);
          document.body.style.cursor = '';
        }}
      >
        <sphereGeometry args={[inFocus ? s * 2.1 : 0.19, 12, 12]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>

      <Anchor id={body.id} position={[0, 0, 0]} />
    </group>
  );
});

function IntakePad({ z, count, interactive, onClick }: { z: number; count: number; interactive: boolean; onClick: () => void }) {
  const has = count > 0;
  const c = useMemo(() => bright(has ? NEED_AMBER : '#64748B', has ? 1.6 : 0.8), [has]);
  return (
    <group position={[0, 0.01, z]}>
      {has && <Ripple color={NEED_AMBER} period={3} max={2.2} base={0.16} />}
      <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
        <ringGeometry args={[0.16, 0.18, 48]} />
        <meshBasicMaterial color={c} transparent opacity={has ? 0.9 : 0.4} toneMapped={false} side={THREE.DoubleSide} />
      </mesh>
      <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
        <ringGeometry args={[0.26, 0.272, 4, 1, Math.PI / 4]} />
        <meshBasicMaterial color={c} transparent opacity={has ? 0.6 : 0.25} toneMapped={false} side={THREE.DoubleSide} />
      </mesh>
      <mesh
        rotation-x={-Math.PI / 2}
        onClick={(e: ThreeEvent<MouseEvent>) => {
          if (!interactive || !has) return;
          e.stopPropagation();
          onClick();
        }}
        onPointerOver={() => {
          if (interactive && has) document.body.style.cursor = 'pointer';
        }}
        onPointerOut={() => {
          document.body.style.cursor = '';
        }}
      >
        <circleGeometry args={[0.3, 24]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>
      <Anchor id="__intake" position={[0, 0, 0.3]} />
    </group>
  );
}

/** Smooth camera animator: smoothly transitions to focus on a sector or returns to overview */
function SmoothCameraController({
  w,
  d,
  zones,
  focusSector,
  onResetFocus,
  dragging,
}: {
  w: number;
  d: number;
  zones: Zone[];
  focusSector: string | null;
  onResetFocus?: () => void;
  dragging: React.RefObject<boolean>;
}) {
  const camera = useThree((s) => s.camera);
  const controls = useThree((s) => s.controls) as unknown as { target: THREE.Vector3; update: () => void } | null;
  const gl = useThree((s) => s.gl);
  const size = useThree((s) => s.size);
  const aspect = size.width / Math.max(1, size.height);

  const ext = Math.max((w / Math.min(aspect, 2)) * 1.25, d * 1.25);
  const dist = ext * 1.1 + 2.4;
  const overviewTarget = useMemo(() => new THREE.Vector3(0, 0, 0.2), []);
  const overviewPos = useMemo(() => new THREE.Vector3(0, dist * 0.72, dist * 0.78 + 0.2), [dist]);

  const targetLookAt = useRef(new THREE.Vector3(0, 0, 0.2));
  const targetCamPos = useRef(new THREE.Vector3(0, dist * 0.72, dist * 0.78 + 0.2));
  const animating = useRef(true);
  const hasArrivedInSector = useRef(false);
  const userZoomOutTicks = useRef(0);

  // Depend on the focused zone's coordinates (numbers), not the zones array: that array is rebuilt on
  // every data refresh, which restarted the glide and yanked the camera back while the user moved it.
  const fz = focusSector ? zones.find((item) => item.name.toLowerCase() === focusSector.toLowerCase()) : undefined;
  const fx = fz?.cx ?? null;
  const fzz = fz?.cz ?? null;
  useEffect(() => {
    userZoomOutTicks.current = 0;
    hasArrivedInSector.current = false;
    animating.current = true;

    if (fx != null && fzz != null) {
      targetLookAt.current.set(fx, 0, fzz);
      targetCamPos.current.set(fx, 2.3, fzz + 2.5);
    } else {
      targetLookAt.current.copy(overviewTarget);
      targetCamPos.current.copy(overviewPos);
    }
  }, [fx, fzz, overviewTarget, overviewPos]);

  // Listen to mouse wheel zoom on the canvas to detect deliberate zoom out
  useEffect(() => {
    const el = gl.domElement;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      // The user took over the zoom: stop the glide instead of fighting it (jitter).
      animating.current = false;
      if (focusSector && e.deltaY > 0) {
        userZoomOutTicks.current += 1;
        if (hasArrivedInSector.current || userZoomOutTicks.current >= 3) {
          userZoomOutTicks.current = 0;
          hasArrivedInSector.current = false;
          onResetFocus?.();
        }
      } else if (e.deltaY < 0) {
        userZoomOutTicks.current = 0;
      }
    };
    el.addEventListener('wheel', onWheel, { passive: true });
    return () => el.removeEventListener('wheel', onWheel);
  }, [gl, focusSector, onResetFocus]);

  useFrame(() => {
    if (!controls) return;
    const dt = anim.dt;
    if (dragging.current) {
      animating.current = false;
      return;
    }

    if (animating.current) {
      const factor = 1 - Math.exp(-5.5 * dt);
      controls.target.lerp(targetLookAt.current, factor);
      camera.position.lerp(targetCamPos.current, factor);
      controls.update();

      const distPos = camera.position.distanceTo(targetCamPos.current);
      const distTarget = controls.target.distanceTo(targetLookAt.current);
      if (distPos < 0.08 && distTarget < 0.08) {
        animating.current = false;
        if (focusSector) {
          hasArrivedInSector.current = true;
        }
      }
    } else if (focusSector) {
      // While a sector is in focus, detect continuous zoom out past threshold
      const currentDist = camera.position.distanceTo(controls.target);
      if (currentDist < 3.8) {
        hasArrivedInSector.current = true;
      }
      if (hasArrivedInSector.current && currentDist > 4.75) {
        hasArrivedInSector.current = false;
        onResetFocus?.();
      }
    }
  });

  return null;
}

// ---- Main Ops Stage -----------------------------------------------------------------------------------------

export default function OpsStage({
  bodies,
  sectors,
  focusSector = null,
  onSector,
  onResetFocus,
  unsortedCount,
  anyRunning,
  parked = false,
  covered = false,
  onSelect,
  onOpenSession,
  onSun,
  onReady,
}: Props) {
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [hoverMoon, setHoverMoon] = useState<CosmicMoon | null>(null);
  const [hoverSector, setHoverSector] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  // Startup timing for the FPS probe: when this mount began (the canvas and the shader warm-up follow).
  useState(() => {
    if (typeof performance !== 'undefined') startup.mounted = performance.now();
    return 0;
  });

  const resetFocus = useCallback(() => {
    if (onResetFocus) onResetFocus();
    else if (focusSector) onSector?.(focusSector);
  }, [onResetFocus, onSector, focusSector]);

  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => {
      window.clearInterval(t);
      document.body.style.cursor = '';
    };
  }, []);

  const { zones, w, d } = useMemo(() => layoutZones(sectors, bodies), [sectors, bodies]);
  const places = useMemo(() => {
    const m = new Map<string, [number, number, number]>();
    for (const z of zones) for (const [id, p] of placeBodies(z)) m.set(id, p);
    return m;
  }, [zones]);

  const focusedZone = useMemo(
    () => (focusSector ? zones.find((z) => z.name.toLowerCase() === focusSector.toLowerCase()) ?? null : null),
    [zones, focusSector]
  );
  const focusedSessions = useMemo(
    () => (focusedZone ? placeSessions(focusedZone, places) : []),
    [focusedZone, places]
  );
  const sideHub = useMemo(
    () => (focusedZone ? splitSideHubGoals(focusedZone, places) : { left: [], right: [] }),
    [focusedZone, places]
  );
  const focusRing = useMemo(
    () => (focusedZone ? { cx: focusedZone.cx, cz: focusedZone.cz, r: focusHubRadius(focusedSessions.length) } : null),
    [focusedZone, focusedSessions.length]
  );

  const groundRadius = useMemo(() => Math.max(30, Math.max(w, d) * 1.6), [w, d]);
  const isDim = (sector: string) => focusSector != null && focusSector.toLowerCase() !== sector.toLowerCase();

  const dragging = useRef(false);
  const anchors = useRef(new Map<string, THREE.Object3D>());
  const labelEls = useRef(new Map<string, HTMLDivElement>());
  const leaderRefs = useRef(new Map<string, { path: SVGPathElement; dot: SVGCircleElement }>());
  const hubItemRefs = useRef(new Map<string, HTMLButtonElement>());
  const hubSides = useRef(new Map<string, 'left' | 'right'>());
  const hubContainerRefs = useRef<{ left: HTMLDivElement | null; right: HTMLDivElement | null }>({
    left: null,
    right: null,
  });

  useLayoutEffect(() => {
    const m = hubSides.current;
    m.clear();
    for (const b of sideHub.left) m.set(b.id, 'left');
    for (const b of sideHub.right) m.set(b.id, 'right');
  }, [sideHub]);
  // Kept current by setHoverMoon below (the only writer), so pointer handlers can read it without subscribing.
  const hoverMoonRef = useRef<CosmicMoon | null>(null);
  const labelCtx = useMemo<LabelCtxValue>(
    () => ({
      register: (id, obj) => {
        if (obj) anchors.current.set(id, obj);
        else anchors.current.delete(id);
      },
      setHoverId,
      hoverMoonRef,
      setHoverMoon: (m) => {
        hoverMoonRef.current = m;
        setHoverMoon(m);
      },
      dragging,
    }),
    []
  );
  // One ref callback per label id for the life of the stage: a fresh closure each render made React detach and
  // re-attach every label on every render (hover, data refresh).
  const labelRef = useMemo(() => {
    const fns = new Map<string, (el: HTMLDivElement | null) => void>();
    return (id: string) => {
      let fn = fns.get(id);
      if (!fn) {
        fn = (el: HTMLDivElement | null) => {
          if (el) labelEls.current.set(id, el);
          else labelEls.current.delete(id);
        };
        fns.set(id, fn);
      }
      return fn;
    };
  }, []);

  // The parent passes fresh inline callbacks on every one of its renders. Route them through a ref so the
  // memoized markers and zones get the same functions every time and skip re-rendering.
  const cb = useRef({ onSelect, onOpenSession, onSector, resetFocus });
  useLayoutEffect(() => {
    cb.current = { onSelect, onOpenSession, onSector, resetFocus };
  });
  const selectGoal = useCallback((id: string) => cb.current.onSelect(id), []);
  const openSession = useCallback((sid: string) => cb.current.onOpenSession?.(sid), []);
  const focusSectorCb = useCallback((name: string) => cb.current.onSector?.(name), []);
  const pickSector = useCallback((name: string, isFocused: boolean) => {
    if (isFocused) cb.current.resetFocus();
    else cb.current.onSector?.(name);
  }, []);

  const interactive = !parked;
  const intakeZ = d / 2 + 1.2;

  // Keep wheel events inside the table: the 2D radar behind listens for the wheel natively and dropped the
  // sector focus on the first scroll-out tick, cutting the camera glide short (a visible jump).
  const rootRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const stop = (e: WheelEvent) => e.stopPropagation();
    el.addEventListener('wheel', stop, { passive: true });
    return () => el.removeEventListener('wheel', stop);
  }, []);

  return (
    <div
      ref={rootRef}
      className={`absolute inset-0 overflow-hidden isolate z-0 ${parked ? 'pointer-events-none' : ''}`}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <Canvas
        frameloop="demand"
        dpr={1}
        camera={{ position: [0, 7, 5.4], fov: 40, near: 0.1, far: 180 }}
        gl={{ antialias: true, powerPreference: 'default', stencil: false }}
        onCreated={({ gl }) => {
          startup.created = performance.now();
          gl.toneMapping = THREE.ACESFilmicToneMapping;
          gl.setClearColor('#02040A');
        }}
      >
        <FrameGovernor
          parked={!!parked}
          covered={covered}
          anyRunning={!!anyRunning}
          wakeKey={`${focusSector ?? ''}:${bodies.length}:${bodies.filter((b) => b.running).length}`}
          root={rootRef}
        />
        <LabelCtx.Provider value={labelCtx}>
          <Suspense fallback={null}>
            {/* Cosmic sky fog & starlight ambiance */}
            <fog attach="fog" args={['#02040A', 16, 75]} />
            <ambientLight intensity={0.4} color="#8FB4E8" />
            <directionalLight position={[-5, 9, 4]} intensity={0.65} color="#BFE3FF" />
            <pointLight position={[0, 4, 0]} intensity={8} distance={16} decay={1.6} color="#38BDF8" />

            {/* Nebula dome + twinkling stars + stellar dust sparkles */}
            <Nebula />
            <Stars radius={75} depth={40} count={900} factor={2.6} saturation={0.3} fade speed={0.35} />
            <Sparkles count={40} scale={[36, 10, 36]} size={2.2} speed={0.25} opacity={0.32} color="#7DD3FC" />

            {/* Boundless Open Ground Field: no encapsulating boxes, soft radial fade */}
            <OpenGroundField
              radius={groundRadius}
              active={anyRunning}
              onResetFocus={resetFocus}
            />

            {/* Sector zones: open circular hubs */}
            {zones.map((z) => {
              const focused = focusSector?.toLowerCase() === z.name.toLowerCase();
              return (
                <ZoneFloor
                  key={z.name}
                  zone={z}
                  dim={isDim(z.name)}
                  focused={focused}
                  isHovered={hoverSector?.toLowerCase() === z.name.toLowerCase()}
                  onHoverSector={setHoverSector}
                  onPickSector={pickSector}
                />
              );
            })}

            {/* Goal markers */}
            {zones.flatMap((z) => {
              const focused = focusSector?.toLowerCase() === z.name.toLowerCase();
              return z.bodies.map((b) => (
                <GoalMarker
                  key={b.id}
                  body={b}
                  zoneName={z.name}
                  position={places.get(b.id) ?? [z.cx, 0.02, z.cz]}
                  onSelect={selectGoal}
                  onFocusSector={focusSectorCb}
                  interactive={interactive}
                  dim={isDim(z.name)}
                  inFocus={focused}
                  hovered={hoverId === b.id}
                />
              ));
            })}

            {/* Focused sector sessions: little character tokens on the outer perimeter linked by curved dotted lines */}
            {focusedSessions.map((s) => (
              <group key={s.moon.id}>
                <SessionLink3D session={s} held={hoverMoon?.id === s.moon.id} />
                <SessionNode3D
                  session={s}
                  interactive={interactive}
                  held={hoverMoon?.id === s.moon.id}
                  onOpen={onOpenSession ? openSession : undefined}
                />
              </group>
            ))}

            {/* Intake Pad */}
            <IntakePad z={intakeZ} count={unsortedCount} interactive={interactive} onClick={onSun} />
            {zones.length === 0 && <Anchor id="__empty" position={[0, 0, 0]} />}

            <OrbitControls
              makeDefault
              enabled={!parked}
              enableDamping
              // Damping is per drawn frame, not per second: 0.18 was tuned at 144 fps. Frames are capped at ~72 now
              // (MIN_FRAME_MS), so 1 - 0.82^2 keeps the same glide-out time after a drag.
              dampingFactor={0.32}
              rotateSpeed={0.35}
              zoomSpeed={0.6}
              panSpeed={0.65}
              screenSpacePanning={true}
              minDistance={2.0}
              maxDistance={Math.max(25, Math.max(w, d) * 3)}
              minPolarAngle={0.25}
              maxPolarAngle={1.15}
              minAzimuthAngle={-0.8}
              maxAzimuthAngle={0.8}
              onStart={() => {
                dragging.current = true;
                setHoverId(null);
                document.body.style.cursor = 'grabbing';
              }}
              onEnd={() => {
                dragging.current = false;
                document.body.style.cursor = '';
              }}
            />

            <SmoothCameraController
              w={w}
              d={d + 1.5}
              zones={zones}
              focusSector={focusSector}
              onResetFocus={resetFocus}
              dragging={dragging}
            />

            <Projector
              anchors={anchors}
              els={labelEls}
              hoverId={hoverId}
              leaderRefs={leaderRefs}
              hubItemRefs={hubItemRefs}
              hubSides={hubSides}
              hubContainerRefs={hubContainerRefs}
              focusRing={focusRing}
              rootRef={rootRef}
            />
            <FpsProbe />
            <StartupGate onReady={onReady} />
          </Suspense>
        </LabelCtx.Provider>
      </Canvas>

      {/* Floating Focus HUD when a sector is selected */}
      {focusSector && (
        <div className="pointer-events-auto absolute top-4 left-1/2 -translate-x-1/2 z-20 flex items-center gap-2.5 rounded-full border border-sky-400/40 bg-black/85 px-4 py-1.5 shadow-[0_0_20px_rgba(56,189,248,0.3)]">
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

      {/* Projected DOM Labels. No backdrop-filter on these: they move with the camera over a canvas that changes
          every frame, so each blurred label made the compositor re-blur its patch of the map on every frame of a
          drag or glide. Their dark fills already keep the text readable. */}
      <div className="pointer-events-none absolute inset-0 z-10">
        {zones.length === 0 && (
          <div ref={labelRef('__empty')} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
            <div className="font-mono text-[10px] uppercase tracking-widest text-slate-300/50">No open goals</div>
          </div>
        )}

        <div ref={labelRef('__intake')} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
          <button
            type="button"
            tabIndex={-1}
            onClick={(e) => {
              e.stopPropagation();
              if (unsortedCount > 0) onSun();
            }}
            className={`${
              parked || unsortedCount === 0 ? 'pointer-events-none' : 'pointer-events-auto cursor-pointer hover:bg-black/80'
            } mt-1 whitespace-nowrap rounded-sm border px-2 py-0.5 font-mono text-[10px] uppercase tracking-[0.2em] ${
              unsortedCount > 0 ? 'border-orange-300/40 bg-black/60 text-orange-100' : 'border-white/10 bg-black/40 text-white/35'
            }`}
          >
            {unsortedCount > 0 ? `Intake · ${unsortedCount} unsorted` : 'Intake · clear'}
          </button>
        </div>

        {/* Clean, Non-Invasive Sector Tags: only tag name & status dot; no summary numbers in general view */}
        {zones.map((z) => {
          const on = !isDim(z.name);
          const focused = focusSector?.toLowerCase() === z.name.toLowerCase();
          const isHovered = hoverSector?.toLowerCase() === z.name.toLowerCase();

          return (
            <div key={z.name} ref={labelRef('__zone_' + z.name)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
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
                } flex items-center gap-1.5 rounded-full border px-3 py-1 font-mono text-[11px] uppercase tracking-wider transition-colors ${
                  focused
                    ? 'border-sky-400 bg-sky-950/90 text-white shadow-[0_0_15px_rgba(56,189,248,0.45)] ring-1 ring-sky-400'
                    : isHovered
                    ? 'border-white/50 bg-black/85 text-white shadow-lg'
                    : on
                    ? 'border-white/20 bg-black/70 text-white/80 hover:border-white/40 hover:text-white'
                    : 'border-white/10 bg-black/40 text-white/40'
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
                        className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                          b.wave
                            ? 'bg-rose-500 shadow-[0_0_5px_rgba(244,63,94,0.95)]'
                            : 'bg-sky-400 shadow-[0_0_4px_rgba(56,189,248,0.9)]'
                        }`}
                      />
                    ) : (
                      <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-white/40" />
                    )}
                    <span className="truncate">{b.title}</span>
                    {status === 'done' && b.doneAt && (
                      <span className="shrink-0 font-mono text-[9px] opacity-70">{ago(b.doneAt, now)}</span>
                    )}
                  </button>
                );
              })}
            </div>
          );
        })}

      {/* Atmospheric vignette */}
      <div aria-hidden="true" className="pointer-events-none absolute inset-0">
        <div className="absolute inset-0 shadow-[inset_0_0_140px_50px_rgba(2,4,10,0.85)]" />
      </div>
    </div>
  );
}
