'use client';

/**
 * OpsStage: the cockpit as a 3D operations table (three.js via react-three-fiber). Drop-in replacement for
 * CosmicStage (same props, same CosmicBody data).
 *
 * The one job: a glance tells you, per project, what happened last and what is going on now.
 *
 * - A dark holographic map table with a grid. Every project sector is its own rectangular zone on it, always in
 *   the same place (sector order), laid out in reading order (left→right, back→front). No pie slices to rotate.
 * - Each zone is a small radar scope: needs-you goals on the inner ring, working goals on the middle ring, the
 *   rest on the outer ring. A sweep turns over it; it turns faster while something there is working.
 * - Goal markers use the cockpit colour language: amber target with ripples = needs you, blue light column =
 *   working, green pulse = finished and not seen yet, slate = open, red = a chat failed. Chats orbit their goal as
 *   small dots (click one to open that chat).
 * - Each zone has a plate on its back edge: project name, counts, and its headline (the newest thing to look
 *   at: needs you > working > newest finished), so scanning the plates top to bottom answers "what's latest where".
 * - Unsorted items wait on an amber intake pad at the front edge of the table (click: opens Unsorted).
 * - Drag tilts / turns the view a little (the layout never spins away), wheel zooms, right-drag pans.
 */

import { createContext, Suspense, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { Canvas, useFrame, useThree, type ThreeEvent } from '@react-three/fiber';
import { OrbitControls } from '@react-three/drei';
import { Bloom, EffectComposer, Vignette } from '@react-three/postprocessing';
import * as THREE from 'three';
import type { CosmicBody, CosmicMoon, CosmicRing } from './CosmicStage';

type Props = {
  bodies: CosmicBody[];
  /** Project sectors in radar order: zones are laid out in this order. */
  sectors: string[];
  /** A sector picked in the filter: the other zones fade. */
  focusSector?: string | null;
  onSector?: (name: string) => void;
  unsortedCount: number;
  anyRunning: boolean;
  /** A card is open beside the table: stop interaction and let clicks fall through. */
  parked?: boolean;
  onSelect: (id: string) => void;
  /** Clicking a chat dot orbiting a goal opens that conversation. */
  onOpenSession?: (sessionId: string) => void;
  /** The intake pad (Unsorted). */
  onSun: () => void;
};

// ---- Shared language ---------------------------------------------------------------------------------------

const RUN_BLUE = '#38BDF8';
const NEED_AMBER = '#FB923C';
const DONE_GREEN = '#34D399';
const STATUS_COLOR = { run: RUN_BLUE, now: NEED_AMBER, done: DONE_GREEN, open: '#94A3B8', error: '#F87171' } as const;
type Status = keyof typeof STATUS_COLOR;

function statusOf(b: CosmicBody): Status {
  if (b.ring === 'now') return 'now';
  if (b.running) return 'run';
  if (b.unseen > 0) return 'done';
  if (b.moons.some((m) => m.error)) return 'error';
  return 'open';
}

/** "now", "4m", "2h", "3d": compact age for plates and tags. */
function ago(ms: number, now: number): string {
  const m = Math.max(0, Math.round((now - ms) / 60000));
  if (m < 1) return 'now';
  if (m < 60) return `${m}m`;
  const h = Math.round(m / 60);
  return h < 24 ? `${h}h` : `${Math.round(h / 24)}d`;
}

function rng(seed: number) {
  let a = seed || 1;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const noRaycast = () => null;
const bright = (c: string, k: number) => new THREE.Color(c).multiplyScalar(k);

// ---- Zones layout ----------------------------------------------------------------------------------------------

const TILE_W = 2.7;
const TILE_D = 2.7;
const GAP = 0.4;
/** The radar inside a zone sits a little toward the front, leaving the back band for the plate. */
const SCOPE_DZ = 0.36;
const SCOPE_R: Record<CosmicRing, number> = { now: 0.28, run: 0.54, idle: 0.8 };

type Zone = {
  name: string;
  cx: number;
  cz: number;
  bodies: CosmicBody[];
  working: number;
  needs: number;
  done: number;
  /** The one thing to look at in this zone, and why. */
  head: { body: CosmicBody; status: Status } | null;
};

function columnsFor(n: number): number {
  if (n <= 1) return 1;
  if (n <= 4) return 2;
  if (n <= 9) return 3;
  return 4;
}

function headline(bodies: CosmicBody[]): Zone['head'] {
  const by = (s: Status) => bodies.filter((b) => statusOf(b) === s);
  const newest = (list: CosmicBody[]) =>
    list.reduce<CosmicBody | null>((best, b) => (!best || (b.doneAt ?? 0) > (best.doneAt ?? 0) ? b : best), null);
  for (const s of ['now', 'run', 'done', 'error'] as Status[]) {
    const pick = newest(by(s));
    if (pick) return { body: pick, status: s };
  }
  return null;
}

function layoutZones(sectors: string[], bodies: CosmicBody[]): { zones: Zone[]; w: number; d: number } {
  const names = [...sectors];
  const known = new Set(names.map((n) => n.toLowerCase()));
  // Goals whose project isn't a sector still need a home.
  if (bodies.some((b) => !known.has(b.sector.toLowerCase()))) names.push('Other');
  const cols = columnsFor(names.length);
  const rows = Math.max(1, Math.ceil(names.length / cols));
  const w = cols * TILE_W + (cols - 1) * GAP;
  const d = rows * TILE_D + (rows - 1) * GAP;
  const zones = names.map((name, i) => {
    const col = i % cols;
    const row = Math.floor(i / cols);
    // The last row is centred when it isn't full, so the table stays balanced.
    const inRow = row === rows - 1 ? names.length - row * cols : cols;
    const rowW = inRow * TILE_W + (inRow - 1) * GAP;
    const cx = -rowW / 2 + TILE_W / 2 + col * (TILE_W + GAP);
    const cz = -d / 2 + TILE_D / 2 + row * (TILE_D + GAP);
    const mine =
      name === 'Other' && !known.has('other')
        ? bodies.filter((b) => !known.has(b.sector.toLowerCase()))
        : bodies.filter((b) => b.sector.toLowerCase() === name.toLowerCase());
    return {
      name,
      cx,
      cz,
      bodies: mine,
      working: mine.filter((b) => statusOf(b) === 'run').length,
      needs: mine.filter((b) => statusOf(b) === 'now').length,
      done: mine.filter((b) => statusOf(b) === 'done').length,
      head: headline(mine),
    };
  });
  return { zones, w, d };
}

/** Where each goal sits inside its zone's scope: spread evenly per ring, in a stable order. */
function placeBodies(zone: Zone): Map<string, [number, number, number]> {
  const out = new Map<string, [number, number, number]>();
  const offset: Record<CosmicRing, number> = { now: -90, run: -60, idle: -75 };
  for (const ring of ['now', 'run', 'idle'] as CosmicRing[]) {
    const list = zone.bodies.filter((b) => b.ring === ring).sort((a, b) => a.id.localeCompare(b.id));
    list.forEach((b, i) => {
      const n = list.length;
      const deg = n === 1 && ring === 'now' ? 0 : offset[ring] + (360 / n) * i;
      const r = n === 1 && ring === 'now' ? 0 : SCOPE_R[ring];
      const a = (deg * Math.PI) / 180;
      out.set(b.id, [zone.cx + Math.cos(a) * r, 0.02, zone.cz + SCOPE_DZ + Math.sin(a) * r]);
    });
  }
  return out;
}

// ---- Labels (DOM projected over the canvas) ------------------------------------------------------------------

type LabelCtxValue = {
  register: (id: string, obj: THREE.Object3D | null) => void;
  hoverId: string | null;
  setHoverId: (id: string | null) => void;
  hoverMoon: CosmicMoon | null;
  setHoverMoon: (m: CosmicMoon | null) => void;
  dragging: React.RefObject<boolean>;
};
const LabelCtx = createContext<LabelCtxValue | null>(null);

function Anchor({ id, position }: { id: string; position: [number, number, number] }) {
  const ctx = useContext(LabelCtx);
  return <object3D position={position} ref={(o: THREE.Object3D | null) => ctx?.register(id, o)} />;
}

function Projector({
  anchors,
  els,
}: {
  anchors: React.RefObject<Map<string, THREE.Object3D>>;
  els: React.RefObject<Map<string, HTMLDivElement>>;
}) {
  const v = useMemo(() => new THREE.Vector3(), []);
  useFrame(({ camera, size }) => {
    for (const [id, el] of els.current) {
      const o = anchors.current.get(id);
      if (!o) {
        el.style.visibility = 'hidden';
        continue;
      }
      o.getWorldPosition(v).project(camera);
      if (v.z > 1) {
        el.style.visibility = 'hidden';
        continue;
      }
      const x = (v.x * 0.5 + 0.5) * size.width;
      const y = (-v.y * 0.5 + 0.5) * size.height;
      el.style.visibility = 'visible';
      el.style.transform = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px) translate(-50%, 0)`;
      el.style.zIndex = String(Math.max(1, Math.min(20, Math.round((1 - v.z) * 10))));
    }
  });
  return null;
}

// ---- The room -----------------------------------------------------------------------------------------------------

const tableVertex = /* glsl */ `
  varying vec3 vW;
  void main() {
    vec4 w = modelMatrix * vec4(position, 1.0);
    vW = w.xyz;
    gl_Position = projectionMatrix * viewMatrix * w;
  }
`;
const tableFragment = /* glsl */ `
  uniform float uTime;
  uniform vec2 uSize;
  uniform float uActive;
  varying vec3 vW;
  float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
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
  float grid(vec2 p, float step, float w) {
    vec2 q = p / step;
    vec2 g = abs(fract(q - 0.5) - 0.5) / fwidth(q);
    return 1.0 - min(min(g.x, g.y) / w, 1.0);
  }
  void main() {
    vec2 p = vW.xz;
    vec3 col = vec3(0.010, 0.022, 0.045);
    // Faint terrain: a map under the glass, never louder than the markers on it.
    float land = fbm(p * 0.32 + 3.1);
    float mask = smoothstep(0.5, 0.56, land);
    col += vec3(0.01, 0.032, 0.055) * mask;
    float c = land * 10.0;
    float contour = 1.0 - min(abs(fract(c) - 0.5) / fwidth(c) / 1.2, 1.0);
    col += vec3(0.05, 0.15, 0.24) * contour * mask * 0.5;
    col += vec3(0.07, 0.20, 0.32) * grid(p, 0.25, 1.0) * 0.22;
    col += vec3(0.14, 0.38, 0.58) * grid(p, 1.0, 1.3) * 0.3;
    // A scan band rolls front to back; brighter while agents are working.
    float z = clamp(p.y / uSize.y + 0.5, 0.0, 1.0);
    float band = fract(uTime * 0.07);
    float s = exp(-pow((z - (1.0 - band)) * 60.0, 2.0));
    col += vec3(0.06, 0.2, 0.34) * s * (0.12 + 0.22 * uActive);
    vec2 e = abs(p) / (uSize * 0.5);
    col *= smoothstep(1.02, 0.86, max(e.x, e.y)) * 0.85 + 0.15;
    gl_FragColor = vec4(col, 1.0);
  }
`;

function Table({ w, d, active }: { w: number; d: number; active: boolean }) {
  const W = w + 1.6;
  const D = d + 2.4;
  const mat = useRef<THREE.ShaderMaterial>(null);
  const uniforms = useMemo(
    () => ({ uTime: { value: 0 }, uSize: { value: new THREE.Vector2(W, D) }, uActive: { value: 0 } }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    []
  );
  useFrame((_, dt) => {
    if (!mat.current) return;
    mat.current.uniforms.uTime.value += dt;
    mat.current.uniforms.uSize.value.set(W, D);
    const u = mat.current.uniforms.uActive;
    u.value += ((active ? 1 : 0) - u.value) * Math.min(1, dt * 2);
  });
  const rim = bright('#7DD3FC', 1.3);
  return (
    <group>
      <mesh rotation-x={-Math.PI / 2} position-z={0.4} raycast={noRaycast}>
        <planeGeometry args={[W, D]} />
        <shaderMaterial ref={mat} uniforms={uniforms} vertexShader={tableVertex} fragmentShader={tableFragment} />
      </mesh>
      {/* Bezel: a dark slab with a lit rim, so it reads as a table, not a floor */}
      <mesh position={[0, -0.09, 0.4]} raycast={noRaycast}>
        <boxGeometry args={[W + 0.24, 0.16, D + 0.24]} />
        <meshStandardMaterial color="#0B1220" metalness={0.7} roughness={0.45} />
      </mesh>
      {[
        [0, -D / 2 - 0.12 + 0.4, W + 0.24, 0.012],
        [0, D / 2 + 0.12 + 0.4, W + 0.24, 0.012],
      ].map(([x, z, lw, ld], i) => (
        <mesh key={'h' + i} position={[x, 0.004, z]} rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <planeGeometry args={[lw, ld]} />
          <meshBasicMaterial color={rim} transparent opacity={0.55} toneMapped={false} />
        </mesh>
      ))}
      {[-1, 1].map((s) => (
        <mesh key={'v' + s} position={[s * (W / 2 + 0.12), 0.004, 0.4]} rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <planeGeometry args={[0.012, D + 0.24]} />
          <meshBasicMaterial color={rim} transparent opacity={0.55} toneMapped={false} />
        </mesh>
      ))}
    </group>
  );
}

function screenTexture(seed: number): THREE.CanvasTexture {
  const c = document.createElement('canvas');
  c.width = 256;
  c.height = 160;
  const g = c.getContext('2d')!;
  const r = rng(seed);
  g.fillStyle = '#04101e';
  g.fillRect(0, 0, 256, 160);
  g.strokeStyle = 'rgba(125,211,252,0.18)';
  g.lineWidth = 1;
  for (let x = 0; x <= 256; x += 32) {
    g.beginPath();
    g.moveTo(x, 0);
    g.lineTo(x, 160);
    g.stroke();
  }
  for (let y = 0; y <= 160; y += 32) {
    g.beginPath();
    g.moveTo(0, y);
    g.lineTo(256, y);
    g.stroke();
  }
  // A trace or two and some blips: just enough to read as live screens at the edge of the room.
  g.strokeStyle = 'rgba(56,189,248,0.7)';
  g.lineWidth = 1.5;
  g.beginPath();
  let y = 80 + (r() - 0.5) * 60;
  g.moveTo(0, y);
  for (let x = 8; x <= 256; x += 8) {
    y = Math.max(12, Math.min(148, y + (r() - 0.5) * 22));
    g.lineTo(x, y);
  }
  g.stroke();
  for (let i = 0; i < 6; i++) {
    g.fillStyle = r() > 0.75 ? 'rgba(251,146,60,0.9)' : 'rgba(125,211,252,0.8)';
    g.beginPath();
    g.arc(r() * 256, r() * 160, 1.5 + r() * 2, 0, Math.PI * 2);
    g.fill();
  }
  g.strokeStyle = 'rgba(125,211,252,0.5)';
  g.strokeRect(1, 1, 254, 158);
  const t = new THREE.CanvasTexture(c);
  t.colorSpace = THREE.SRGBColorSpace;
  return t;
}

/** A wall of dim monitors behind the table, out of focus: atmosphere only, never clickable. */
function MonitorWall({ w, d }: { w: number; d: number }) {
  const texes = useMemo(() => [11, 23, 37, 41, 53].map(screenTexture), []);
  const n = Math.max(5, Math.round(w / 1.6) + 2);
  const radius = Math.max(w, d) * 0.7 + 4;
  return (
    <group position-z={0.4}>
      {Array.from({ length: n }, (_, i) => {
        const a = -Math.PI / 2 + ((i - (n - 1) / 2) / n) * Math.PI * 0.8;
        const x = Math.cos(a) * radius;
        const z = Math.sin(a) * radius;
        return (
          <group key={i} position={[x, 1.6, z]} rotation-y={-a - Math.PI / 2}>
            <mesh raycast={noRaycast}>
              <planeGeometry args={[2.2, 1.35]} />
              <meshBasicMaterial map={texes[i % texes.length]} transparent opacity={0.5} toneMapped={false} fog={false} />
            </mesh>
            <mesh position-z={-0.03} raycast={noRaycast}>
              <boxGeometry args={[2.32, 1.47, 0.04]} />
              <meshStandardMaterial color="#0A111C" metalness={0.6} roughness={0.5} />
            </mesh>
          </group>
        );
      })}
    </group>
  );
}

// ---- Zone (a project sector as a radar scope) -------------------------------------------------------------------

function Bar({ x, z, w, d, color, opacity }: { x: number; z: number; w: number; d: number; color: THREE.Color; opacity: number }) {
  return (
    <mesh position={[x, 0.006, z]} rotation-x={-Math.PI / 2} raycast={noRaycast}>
      <planeGeometry args={[w, d]} />
      <meshBasicMaterial color={color} transparent opacity={opacity} toneMapped={false} depthWrite={false} />
    </mesh>
  );
}

function zoneTint(z: Zone): string {
  return z.needs > 0 ? NEED_AMBER : z.working > 0 ? RUN_BLUE : z.done > 0 ? DONE_GREEN : '#64748B';
}

function Sweep({ r, color, speed }: { r: number; color: string; speed: number }) {
  const ref = useRef<THREE.Group>(null);
  useFrame((_, dt) => {
    if (ref.current) ref.current.rotation.z -= dt * speed;
  });
  const c = useMemo(() => bright(color, 1.4), [color]);
  // A short fan of wedges fading behind the leading edge: the classic radar sweep, cheap and shader-free.
  return (
    <group rotation-x={-Math.PI / 2}>
      <group ref={ref}>
        {[0.2, 0.14, 0.09, 0.05, 0.025].map((o, i) => (
          <mesh key={i} raycast={noRaycast}>
            <ringGeometry args={[0.04, r, 24, 1, i * 0.12, 0.12]} />
            <meshBasicMaterial color={c} transparent opacity={o} depthWrite={false} toneMapped={false} side={THREE.DoubleSide} blending={THREE.AdditiveBlending} />
          </mesh>
        ))}
        <mesh position={[r / 2, 0, 0]} raycast={noRaycast}>
          <planeGeometry args={[r, 0.008]} />
          <meshBasicMaterial color={c} transparent opacity={0.6} toneMapped={false} depthWrite={false} side={THREE.DoubleSide} />
        </mesh>
      </group>
    </group>
  );
}

function ZoneFloor({ zone, dim }: { zone: Zone; dim: boolean }) {
  const tint = zoneTint(zone);
  const quiet = zone.bodies.length === 0;
  const k = dim ? 0.35 : 1;
  const line = useMemo(() => bright(tint, quiet ? 0.7 : 1.5), [tint, quiet]);
  const ringC = useMemo(() => bright('#7DD3FC', 1.1), []);
  const hw = TILE_W / 2;
  const hd = TILE_D / 2;
  const L = 0.32; // corner bracket length
  const t = 0.014;
  const edgeO = (quiet ? 0.25 : 0.45) * k;
  const cornerO = (quiet ? 0.45 : 0.95) * k;
  const sx = zone.cx;
  const sz = zone.cz + SCOPE_DZ;
  return (
    <group>
      {/* Faint fill, tinted by what the zone is doing */}
      <mesh position={[zone.cx, 0.003, zone.cz]} rotation-x={-Math.PI / 2} raycast={noRaycast}>
        <planeGeometry args={[TILE_W, TILE_D]} />
        <meshBasicMaterial color={tint} transparent opacity={(quiet ? 0.01 : 0.022) * k} depthWrite={false} />
      </mesh>
      {/* Outline */}
      <Bar x={zone.cx} z={zone.cz - hd} w={TILE_W} d={t * 0.6} color={line} opacity={edgeO} />
      <Bar x={zone.cx} z={zone.cz + hd} w={TILE_W} d={t * 0.6} color={line} opacity={edgeO} />
      <Bar x={zone.cx - hw} z={zone.cz} w={t * 0.6} d={TILE_D} color={line} opacity={edgeO} />
      <Bar x={zone.cx + hw} z={zone.cz} w={t * 0.6} d={TILE_D} color={line} opacity={edgeO} />
      {/* Corner brackets */}
      {[-1, 1].flatMap((ix) =>
        [-1, 1].map((iz) => (
          <group key={`${ix}${iz}`}>
            <Bar x={zone.cx + ix * (hw - L / 2)} z={zone.cz + iz * hd} w={L} d={t * 2} color={line} opacity={cornerO} />
            <Bar x={zone.cx + ix * hw} z={zone.cz + iz * (hd - L / 2)} w={t * 2} d={L} color={line} opacity={cornerO} />
          </group>
        ))
      )}
      {/* Scope rings + crosshair */}
      <group position={[sx, 0.005, sz]}>
        {(['now', 'run', 'idle'] as CosmicRing[]).map((ring) => (
          <mesh key={ring} rotation-x={-Math.PI / 2} raycast={noRaycast}>
            <ringGeometry args={[SCOPE_R[ring] - 0.005, SCOPE_R[ring] + 0.005, 96]} />
            <meshBasicMaterial color={ringC} transparent opacity={0.28 * k} toneMapped={false} depthWrite={false} side={THREE.DoubleSide} />
          </mesh>
        ))}
        <Bar x={0} z={0} w={SCOPE_R.idle * 2.15} d={0.005} color={ringC} opacity={0.14 * k} />
        <Bar x={0} z={0} w={0.005} d={SCOPE_R.idle * 2.15} color={ringC} opacity={0.14 * k} />
        {!dim && !quiet && <Sweep r={SCOPE_R.idle + 0.04} color={tint} speed={zone.working > 0 ? 1.4 : 0.5} />}
      </group>
      {/* The plate hangs from the zone's back edge */}
      <Anchor id={'__zone_' + zone.name} position={[zone.cx, 0, zone.cz - hd + 0.06]} />
    </group>
  );
}

// ---- Goal markers ---------------------------------------------------------------------------------------------

function Ripple({ color, period = 2.4, max = 2.4, delay = 0, base = 0.1 }: { color: string; period?: number; max?: number; delay?: number; base?: number }) {
  const ref = useRef<THREE.Mesh>(null);
  const mat = useRef<THREE.MeshBasicMaterial>(null);
  const c = useMemo(() => bright(color, 1.8), [color]);
  useFrame(({ clock }) => {
    const p = ((clock.elapsedTime + delay) % period) / period;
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

/** Static concentric target rings: the "here, look" mark of a goal that needs you. */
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

/** A column of light over a working goal: visible from any angle, across the whole table. Never clickable. */
function LightColumn({ color, height = 1.9, base = 0.08 }: { color: string; height?: number; base?: number }) {
  const outer = useMemo(() => ({ uTime: { value: 0 }, uColor: { value: new THREE.Color(color) }, uPower: { value: 0.5 } }), [color]);
  const core = useMemo(() => ({ uTime: { value: 0.7 }, uColor: { value: new THREE.Color('#E0F2FE') }, uPower: { value: 0.85 } }), []);
  const outerMat = useRef<THREE.ShaderMaterial>(null);
  const coreMat = useRef<THREE.ShaderMaterial>(null);
  useFrame((_, dt) => {
    if (outerMat.current) outerMat.current.uniforms.uTime.value += dt;
    if (coreMat.current) coreMat.current.uniforms.uTime.value += dt * 1.3;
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
  return (
    <group>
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

function SessionDot({
  moon,
  index,
  count,
  orbitR,
  interactive,
  onOpen,
}: {
  moon: CosmicMoon;
  index: number;
  count: number;
  orbitR: number;
  interactive: boolean;
  onOpen?: (sessionId: string) => void;
}) {
  const ref = useRef<THREE.Mesh>(null);
  const ctx = useContext(LabelCtx);
  const speed = moon.running ? 0.9 : 0.2;
  const phase = (index / Math.max(1, count)) * Math.PI * 2;
  const held = ctx?.hoverMoon?.id === moon.id;
  const angle = useRef(phase);
  useFrame((_, dt) => {
    if (!held) angle.current += dt * speed;
    const a = angle.current;
    if (ref.current) ref.current.position.set(Math.cos(a) * orbitR, 0.01, Math.sin(a) * orbitR);
  });
  const color = moon.running ? RUN_BLUE : moon.error ? STATUS_COLOR.error : moon.unseen ? DONE_GREEN : '#64748B';
  const c = useMemo(() => bright(color, moon.running || moon.unseen ? 1.8 : 1), [color, moon.running, moon.unseen]);
  return (
    <mesh ref={ref} position={[Math.cos(phase) * orbitR, 0.01, Math.sin(phase) * orbitR]} scale={held ? 1.6 : 1}>
      <sphereGeometry args={[moon.running ? 0.024 : 0.019, 12, 12]} />
      <meshBasicMaterial color={c} toneMapped={false} />
      <mesh
        userData={{ moon }}
        onClick={(e: ThreeEvent<MouseEvent>) => {
          if (!interactive || !onOpen) return;
          e.stopPropagation();
          onOpen(moon.id);
        }}
      >
        <sphereGeometry args={[0.06, 10, 10]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>
    </mesh>
  );
}

function moonUnder(e: ThreeEvent<PointerEvent | MouseEvent>): CosmicMoon | null {
  for (const i of e.intersections) {
    const m = i.object.userData?.moon as CosmicMoon | undefined;
    if (m) return m;
  }
  return null;
}

function GoalMarker({
  body,
  position,
  onSelect,
  onOpenSession,
  interactive,
  dim,
}: {
  body: CosmicBody;
  position: [number, number, number];
  onSelect: (id: string) => void;
  onOpenSession?: (sessionId: string) => void;
  interactive: boolean;
  dim: boolean;
}) {
  const ctx = useContext(LabelCtx);
  const hover = ctx?.hoverId === body.id;
  const status = statusOf(body);
  const color = STATUS_COLOR[status];
  const s = status === 'now' ? 0.055 : status === 'open' ? 0.04 : 0.05;
  const hot = hover || body.locked;
  const glow = useMemo(() => bright(color, status === 'open' ? 1 : 1.8), [color, status]);
  const fade = dim ? 0.25 : 1;

  return (
    <group position={position}>
      {!dim && body.running && <Ripple color={RUN_BLUE} period={2.2} max={2.6} base={s * 1.5} />}
      {!dim && body.running && <LightColumn color={RUN_BLUE} base={s * 1.5} />}
      {!dim && status === 'now' && <Target color={NEED_AMBER} base={s} />}
      {!dim && status === 'now' && <Ripple color={NEED_AMBER} period={2.6} max={3.4} base={s * 1.6} delay={body.running ? 1.1 : 0} />}
      {!dim && status === 'done' && <Ripple color={DONE_GREEN} period={2.6} max={2.4} base={s * 1.5} />}

      {/* Core: a small glowing dome sitting on the glass */}
      <mesh scale={hot ? 1.35 : 1} raycast={noRaycast}>
        <sphereGeometry args={[s, 24, 24]} />
        <meshBasicMaterial color={glow} toneMapped={false} transparent opacity={fade} />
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

      {!dim &&
        body.moons.map((m, i) => (
          <SessionDot
            key={m.id}
            moon={m}
            index={i}
            count={body.moons.length}
            orbitR={s * 3 + (i % 2) * 0.035}
            interactive={interactive}
            onOpen={onOpenSession}
          />
        ))}

      {/* Generous invisible hit area; it encloses the chat dots, so a click on a dot opens that chat instead. */}
      <mesh
        onClick={(e: ThreeEvent<MouseEvent>) => {
          if (!interactive) return;
          e.stopPropagation();
          const m = onOpenSession ? moonUnder(e) : null;
          if (m) onOpenSession!(m.id);
          else onSelect(body.id);
        }}
        onPointerOver={(e) => {
          if (!interactive || ctx?.dragging.current) return;
          e.stopPropagation();
          ctx?.setHoverId(body.id);
          document.body.style.cursor = 'pointer';
        }}
        onPointerMove={(e) => {
          if (!interactive || ctx?.dragging.current) return;
          const m = moonUnder(e);
          if ((m?.id ?? null) !== (ctx?.hoverMoon?.id ?? null)) ctx?.setHoverMoon(m);
        }}
        onPointerOut={() => {
          ctx?.setHoverId(null);
          ctx?.setHoverMoon(null);
          document.body.style.cursor = '';
        }}
      >
        <sphereGeometry args={[0.19, 12, 12]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>

      <Anchor id={body.id} position={[0, 0, 0]} />
    </group>
  );
}

/** Unsorted items wait on an amber intake pad at the front edge of the table. */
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

/** Frames the table whenever the number of zones changes (not on every data tick: the view stays put). */
function CameraFit({ w, d }: { w: number; d: number }) {
  const camera = useThree((s) => s.camera);
  const controls = useThree((s) => s.controls) as unknown as { target: THREE.Vector3; update: () => void } | null;
  const size = useThree((s) => s.size);
  const aspect = size.width / Math.max(1, size.height);
  useEffect(() => {
    const ext = Math.max(w / Math.min(aspect, 2) * 1.25, d * 1.25);
    const dist = ext * 1.05 + 2.2;
    camera.position.set(0, dist * 0.66, dist * 0.78 + 0.6);
    camera.lookAt(0, 0, 0.6);
    if (controls) {
      controls.target.set(0, 0, 0.6);
      controls.update();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [w, d, controls, camera]);
  return null;
}

// ---- Stage ------------------------------------------------------------------------------------------------------

export default function OpsStage({
  bodies,
  sectors,
  focusSector = null,
  onSector,
  unsortedCount,
  anyRunning,
  parked = false,
  onSelect,
  onOpenSession,
  onSun,
}: Props) {
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [hoverMoon, setHoverMoon] = useState<CosmicMoon | null>(null);
  const [now, setNow] = useState(() => Date.now());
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
  const newestDone = useMemo(() => {
    let best: CosmicBody | null = null;
    for (const b of bodies) if (statusOf(b) === 'done' && b.doneAt && (!best || b.doneAt > (best.doneAt ?? 0))) best = b;
    return best?.id ?? null;
  }, [bodies]);
  const isDim = (sector: string) => focusSector != null && focusSector.toLowerCase() !== sector.toLowerCase();
  const zoneOf = (b: CosmicBody) => zones.find((z) => z.bodies.includes(b))?.name ?? b.sector;

  const dragging = useRef(false);
  const anchors = useRef(new Map<string, THREE.Object3D>());
  const labelEls = useRef(new Map<string, HTMLDivElement>());
  const labelCtx = useMemo<LabelCtxValue>(
    () => ({
      register: (id, obj) => {
        if (obj) anchors.current.set(id, obj);
        else anchors.current.delete(id);
      },
      hoverId,
      setHoverId,
      hoverMoon,
      setHoverMoon,
      dragging,
    }),
    [hoverId, hoverMoon]
  );
  const labelRef = (id: string) => (el: HTMLDivElement | null) => {
    if (el) labelEls.current.set(id, el);
    else labelEls.current.delete(id);
  };
  const interactive = !parked;
  const intakeZ = d / 2 + 0.75;

  return (
    <div
      className={`absolute inset-0 overflow-hidden isolate z-0 ${parked ? 'pointer-events-none' : ''}`}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <Canvas
        dpr={[1, 2]}
        camera={{ position: [0, 7, 5.4], fov: 40, near: 0.1, far: 120 }}
        gl={{ antialias: true, powerPreference: 'high-performance' }}
        onCreated={({ gl }) => {
          gl.toneMapping = THREE.ACESFilmicToneMapping;
          gl.setClearColor('#02050B');
        }}
      >
        <LabelCtx.Provider value={labelCtx}>
          <Suspense fallback={null}>
            <fog attach="fog" args={['#02050B', 12, 34]} />
            <ambientLight intensity={0.35} color="#8FB4E8" />
            <directionalLight position={[-5, 8, 4]} intensity={0.6} color="#BFE3FF" />
            <pointLight position={[0, 4, 0]} intensity={8} distance={14} decay={1.6} color="#38BDF8" />

            <MonitorWall w={w} d={d} />
            <Table w={w} d={d} active={anyRunning} />

            {zones.map((z) => (
              <ZoneFloor key={z.name} zone={z} dim={isDim(z.name)} />
            ))}
            {zones.flatMap((z) =>
              z.bodies.map((b) => (
                <GoalMarker
                  key={b.id}
                  body={b}
                  position={places.get(b.id) ?? [z.cx, 0.02, z.cz]}
                  onSelect={onSelect}
                  onOpenSession={onOpenSession}
                  interactive={interactive}
                  dim={isDim(z.name)}
                />
              ))
            )}
            <IntakePad z={intakeZ} count={unsortedCount} interactive={interactive} onClick={onSun} />
            {zones.length === 0 && <Anchor id="__empty" position={[0, 0, 0]} />}

            <OrbitControls
              makeDefault
              enabled={!parked}
              enableDamping
              dampingFactor={0.18}
              rotateSpeed={0.35}
              zoomSpeed={0.6}
              panSpeed={0.6}
              screenSpacePanning={false}
              minDistance={2.5}
              maxDistance={Math.max(14, w * 2.6)}
              // The table keeps facing you: a little tilt and turn for depth, never far enough to lose your bearings.
              minPolarAngle={0.25}
              maxPolarAngle={1.15}
              minAzimuthAngle={-0.6}
              maxAzimuthAngle={0.6}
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
            <CameraFit w={w} d={d + 1.5} />

            <EffectComposer multisampling={0}>
              <Bloom mipmapBlur intensity={0.85} luminanceThreshold={0.6} luminanceSmoothing={0.2} radius={0.65} />
              <Vignette eskil={false} offset={0.28} darkness={0.8} />
            </EffectComposer>
            <Projector anchors={anchors} els={labelEls} />
          </Suspense>
        </LabelCtx.Provider>
      </Canvas>

      {/* Labels: plain DOM, moved every frame by <Projector/> */}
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
            } mt-1 whitespace-nowrap rounded-sm border px-2 py-0.5 font-mono text-[10px] uppercase tracking-[0.2em] backdrop-blur-sm ${
              unsortedCount > 0 ? 'border-orange-300/40 bg-black/60 text-orange-100' : 'border-white/10 bg-black/40 text-white/35'
            }`}
          >
            {unsortedCount > 0 ? `Intake · ${unsortedCount} unsorted` : 'Intake · clear'}
          </button>
        </div>

        {/* Zone plates: the scan path. Name, counts, and the newest thing to look at in that project. */}
        {zones.map((z) => {
          const on = !isDim(z.name);
          const quiet = z.bodies.length === 0;
          const focused = focusSector?.toLowerCase() === z.name.toLowerCase();
          const head = z.head;
          const headTone =
            head?.status === 'now'
              ? 'text-orange-200'
              : head?.status === 'run'
                ? 'text-sky-200'
                : head?.status === 'done'
                  ? 'text-emerald-200'
                  : 'text-red-200';
          const headWord =
            head?.status === 'now'
              ? 'needs you'
              : head?.status === 'run'
                ? 'working'
                : head?.status === 'done'
                  ? head.body.doneAt
                    ? `done ${ago(head.body.doneAt, now)}`
                    : 'done'
                  : 'failed';
          return (
            <div key={z.name} ref={labelRef('__zone_' + z.name)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
              <div
                className={`${
                  parked ? 'pointer-events-none' : 'pointer-events-auto'
                } flex w-[230px] flex-col overflow-hidden border-l-2 bg-black/65 backdrop-blur-sm transition-opacity ${
                  z.needs > 0
                    ? 'border-orange-400'
                    : z.working > 0
                      ? 'border-sky-400'
                      : z.done > 0
                        ? 'border-emerald-400'
                        : 'border-white/20'
                } ${on ? (quiet ? 'opacity-60' : 'opacity-100') : 'opacity-30'}`}
              >
                <button
                  type="button"
                  tabIndex={-1}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSector?.(z.name);
                  }}
                  title={focused ? 'Show every project' : `Only ${z.name}`}
                  className="flex items-center gap-2 px-2 pt-1 font-mono text-[10.5px] uppercase tracking-[0.18em] text-white hover:bg-white/5"
                >
                  <span className="min-w-0 flex-1 truncate text-left">{z.name}</span>
                  {z.needs > 0 && (
                    <span className="flex items-center gap-1 tracking-normal text-orange-300">
                      <span className="h-1.5 w-1.5 rotate-45 bg-orange-400" />
                      {z.needs}
                    </span>
                  )}
                  {z.working > 0 && (
                    <span className="flex items-center gap-1 tracking-normal text-sky-300">
                      <span className="h-1.5 w-1.5 rounded-full bg-sky-400 animate-pulse motion-reduce:animate-none" />
                      {z.working}
                    </span>
                  )}
                  {z.done > 0 && (
                    <span className="flex items-center gap-1 tracking-normal text-emerald-300">
                      <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                      {z.done}
                    </span>
                  )}
                  {z.needs + z.working + z.done === 0 && (
                    <span className="tracking-normal text-white/40">{quiet ? '—' : z.bodies.length}</span>
                  )}
                </button>
                {head ? (
                  <button
                    type="button"
                    tabIndex={-1}
                    onClick={(e) => {
                      e.stopPropagation();
                      onSelect(head.body.id);
                    }}
                    title={head.body.title}
                    className="flex items-center gap-1.5 px-2 pb-1 text-left text-[11px] hover:bg-white/5"
                  >
                    <span className="min-w-0 flex-1 truncate text-white/85">{head.body.title}</span>
                    <span className={`shrink-0 font-mono text-[9px] uppercase tracking-wider ${headTone}`}>{headWord}</span>
                    {head.body.id === newestDone && (
                      <span className="shrink-0 rounded-sm bg-emerald-400 px-1 font-mono text-[8.5px] font-bold uppercase text-emerald-950">new</span>
                    )}
                  </button>
                ) : (
                  <span className="px-2 pb-1 font-mono text-[9.5px] uppercase tracking-wider text-white/35">
                    {quiet ? 'quiet' : `${z.bodies.length} open · nothing new`}
                  </span>
                )}
              </div>
            </div>
          );
        })}

        {/* Per goal: the full card on hover; otherwise a small tag only for goals that want a glance and aren't
            already the zone's headline (it's on the plate). */}
        {bodies.map((b) => {
          const status = statusOf(b);
          const dim = isDim(zoneOf(b));
          const isHead = zones.some((z) => z.head?.body.id === b.id);
          if (b.id === hoverId) {
            const moon = hoverMoon && b.moons.some((m) => m.id === hoverMoon.id) ? hoverMoon : null;
            return (
              <div key={b.id} ref={labelRef(b.id)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
                <div className="mt-4 flex max-w-[280px] flex-col gap-0.5 rounded-md border border-white/15 bg-black/85 px-2.5 py-1.5 backdrop-blur-sm">
                  <span className="truncate text-[11.5px] font-medium text-white">{b.title}</span>
                  <span className="flex items-center gap-2 font-mono text-[9.5px] uppercase tracking-wider text-white/55">
                    <span className="truncate">{b.sector}</span>
                    {b.running && <span className="text-sky-300">working</span>}
                    {b.ring === 'now' && <span className="text-orange-300">needs you</span>}
                    {b.unseen > 0 && (
                      <span className="text-emerald-300">
                        {b.unseen} done{b.doneAt ? ` · ${ago(b.doneAt, now)}` : ''}
                      </span>
                    )}
                    {b.moons.length > 0 && <span>{b.moons.length} chat{b.moons.length === 1 ? '' : 's'}</span>}
                  </span>
                  {moon ? (
                    <span className="mt-0.5 truncate border-t border-white/10 pt-1 text-[11px] text-sky-100">
                      ↳ {moon.title || 'Untitled chat'} <span className="text-white/45">· click to open</span>
                    </span>
                  ) : (
                    b.moons.length > 0 && <span className="text-[10px] text-white/40">Click a dot to open its chat</span>
                  )}
                </div>
              </div>
            );
          }
          if (status === 'open' || status === 'error' || dim || isHead) return null;
          const tone =
            status === 'done'
              ? 'border-emerald-400/35 bg-black/65 text-emerald-100/90'
              : status === 'now'
                ? 'border-orange-300/45 bg-black/65 text-orange-50'
                : 'border-sky-400/40 bg-black/65 text-sky-50';
          return (
            <div key={b.id} ref={labelRef(b.id)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
              <button
                type="button"
                tabIndex={-1}
                onClick={(e) => {
                  e.stopPropagation();
                  onSelect(b.id);
                }}
                title={b.title}
                className={`${
                  parked ? 'pointer-events-none' : 'pointer-events-auto cursor-pointer hover:brightness-125'
                } mt-3 flex max-w-[170px] items-center gap-1.5 whitespace-nowrap rounded-sm border px-1.5 py-[1px] text-[10px] backdrop-blur-sm ${tone}`}
              >
                {status === 'done' ? (
                  <span className="font-mono text-emerald-300">✓</span>
                ) : status === 'now' ? (
                  <span className="h-1.5 w-1.5 shrink-0 rotate-45 bg-orange-400" />
                ) : (
                  <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-sky-400 animate-pulse motion-reduce:animate-none" />
                )}
                <span className="truncate">{b.title}</span>
                {status === 'done' && b.doneAt && (
                  <span className="shrink-0 font-mono text-[9px] opacity-70">{ago(b.doneAt, now)}</span>
                )}
              </button>
            </div>
          );
        })}
      </div>

      {/* Ops-room glass: corner brackets, edge scales and faint scanlines frame the view. */}
      <div aria-hidden="true" className="pointer-events-none absolute inset-0">
        <div className="absolute inset-0 opacity-[0.04] [background:repeating-linear-gradient(0deg,rgba(255,255,255,0.6)_0px,rgba(255,255,255,0.6)_1px,transparent_1px,transparent_3px)]" />
        <div className="absolute inset-0 shadow-[inset_0_0_140px_50px_rgba(1,3,8,0.85)]" />
        {(['left-3 top-3 border-l border-t', 'right-3 top-3 border-r border-t', 'left-3 bottom-3 border-l border-b', 'right-3 bottom-3 border-r border-b'] as const).map((c) => (
          <div key={c} className={`absolute h-7 w-7 border-sky-300/35 ${c}`} />
        ))}
        <div className="absolute bottom-1.5 left-1/2 h-2 w-[40%] -translate-x-1/2 opacity-30 [background:repeating-linear-gradient(90deg,rgba(125,211,252,0.7)_0px,rgba(125,211,252,0.7)_1px,transparent_1px,transparent_18px)]" />
      </div>
    </div>
  );
}
