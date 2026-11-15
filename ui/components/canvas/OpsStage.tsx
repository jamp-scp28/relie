'use client';

/**
 * OpsStage: the cockpit as a 3D operations table (three.js via react-three-fiber).
 *
 * - A cosmic operations table under a starlit nebula and sky fog. Every project sector is its own zone on it.
 * - Each zone is a radar scope: needs-you goals on the inner ring, working goals on the middle ring, the rest
 *   on the outer ring.
 * - Goal markers use cockpit colors: amber target with ripples = needs you, blue light column = working,
 *   green pulse = finished, slate = open, red = chat failed. Chats orbit their goal as small dots.
 * - Clean sector tags: non-invasive tags showing the sector name and count.
 * - Smooth camera focus: hovering over a sector indicates focusability, and clicking smoothly glides and expands
 *   into that sector so the user can easily navigate through its goals.
 * - Hover details cards float above the circle tag with a downward pointer notch and high z-index.
 */

import { createContext, Suspense, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { Canvas, useFrame, useThree, type ThreeEvent } from '@react-three/fiber';
import { OrbitControls, Sparkles, Stars } from '@react-three/drei';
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

const noRaycast = () => null;
const bright = (c: string, k: number) => new THREE.Color(c).multiplyScalar(k);

// ---- Zones layout ----------------------------------------------------------------------------------------------

const TILE_W = 2.7;
const TILE_D = 3.3;
const GAP = 0.4;
/** The radar inside a zone sits a little toward the front, leaving the back band for the tag. */
const SCOPE_DZ = 0.6;
const SCOPE_R: Record<CosmicRing, number> = { now: 0.28, run: 0.54, idle: 0.8 };

type Zone = {
  name: string;
  cx: number;
  cz: number;
  bodies: CosmicBody[];
  working: number;
  needs: number;
  done: number;
};

function columnsFor(n: number): number {
  if (n <= 1) return 1;
  if (n <= 4) return 2;
  if (n <= 9) return 3;
  return 4;
}

function layoutZones(sectors: string[], bodies: CosmicBody[]): { zones: Zone[]; w: number; d: number } {
  const names = [...sectors];
  const known = new Set(names.map((n) => n.toLowerCase()));
  if (bodies.some((b) => !known.has(b.sector.toLowerCase()))) names.push('Other');
  const cols = columnsFor(names.length);
  const rows = Math.max(1, Math.ceil(names.length / cols));
  const w = cols * TILE_W + (cols - 1) * GAP;
  const d = rows * TILE_D + (rows - 1) * GAP;
  const zones = names.map((name, i) => {
    const col = i % cols;
    const row = Math.floor(i / cols);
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
  hoverId,
}: {
  anchors: React.RefObject<Map<string, THREE.Object3D>>;
  els: React.RefObject<Map<string, HTMLDivElement>>;
  hoverId: string | null;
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
      el.style.zIndex = id === hoverId ? '100' : String(Math.max(1, Math.min(20, Math.round((1 - v.z) * 10))));
    }
  });
  return null;
}

// ---- Cosmic Background (Nebula + Stars + Fog) --------------------------------------------------------------

const nebulaVertex = /* glsl */ `
  varying vec3 vDir;
  void main() {
    vDir = normalize(position);
    gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  }
`;
const nebulaFragment = /* glsl */ `
  varying vec3 vDir;
  uniform float uTime;
  float hash(vec3 p) { return fract(sin(dot(p, vec3(12.9898, 78.233, 37.719))) * 43758.5453); }
  float noise(vec3 p) {
    vec3 i = floor(p); vec3 f = fract(p); f = f * f * (3.0 - 2.0 * f);
    float n000 = hash(i), n100 = hash(i + vec3(1,0,0)), n010 = hash(i + vec3(0,1,0)), n110 = hash(i + vec3(1,1,0));
    float n001 = hash(i + vec3(0,0,1)), n101 = hash(i + vec3(1,0,1)), n011 = hash(i + vec3(0,1,1)), n111 = hash(i + vec3(1,1,1));
    return mix(mix(mix(n000,n100,f.x), mix(n010,n110,f.x), f.y), mix(mix(n001,n101,f.x), mix(n011,n111,f.x), f.y), f.z);
  }
  float fbm(vec3 p) { float v = 0.0; float a = 0.5; for (int i = 0; i < 5; i++) { v += a * noise(p); p *= 2.03; a *= 0.5; } return v; }
  void main() {
    vec3 d = normalize(vDir);
    float t = uTime * 0.0035;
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

function Nebula() {
  const mat = useRef<THREE.ShaderMaterial>(null);
  const uniforms = useMemo(() => ({ uTime: { value: 0 } }), []);
  useFrame((_, dt) => {
    if (mat.current) mat.current.uniforms.uTime.value += dt;
  });
  return (
    <mesh raycast={noRaycast}>
      <sphereGeometry args={[75, 48, 32]} />
      <shaderMaterial
        ref={mat}
        side={THREE.BackSide}
        depthWrite={false}
        uniforms={uniforms}
        vertexShader={nebulaVertex}
        fragmentShader={nebulaFragment}
      />
    </mesh>
  );
}

// ---- The Operations Table -----------------------------------------------------------------------------------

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
    float land = fbm(p * 0.32 + 3.1);
    float mask = smoothstep(0.5, 0.56, land);
    col += vec3(0.012, 0.04, 0.07) * mask;
    float coastD = abs(land - 0.53);
    col += vec3(0.10, 0.32, 0.50) * (1.0 - smoothstep(0.0, 0.01, coastD)) * 0.28;
    float c = land * 10.0;
    float contour = 1.0 - min(abs(fract(c) - 0.5) / fwidth(c) / 1.2, 1.0);
    col += vec3(0.05, 0.15, 0.24) * contour * mask * 0.6;
    vec2 cell = floor(p * 9.0);
    vec2 f = fract(p * 9.0) - 0.5;
    float lit = step(0.78, hash(cell)) * mask;
    float dotv = 1.0 - smoothstep(0.05, 0.13, length(f));
    float tw = 0.6 + 0.4 * sin(uTime * (0.6 + hash(cell + 7.0) * 1.8) + hash(cell) * 30.0);
    col += vec3(0.25, 0.62, 0.9) * dotv * lit * tw * 0.42;
    col += vec3(0.07, 0.20, 0.32) * grid(p, 0.25, 1.0) * 0.22;
    col += vec3(0.14, 0.38, 0.58) * grid(p, 1.0, 1.3) * 0.32;
    col += vec3(0.2, 0.5, 0.75) * grid(p, 0.05, 1.0) * grid(p, 1.0, 6.0) * 0.18;
    float z = clamp(p.y / uSize.y + 0.5, 0.0, 1.0);
    float band = fract(uTime * 0.07);
    float s = exp(-pow((z - (1.0 - band)) * 60.0, 2.0));
    col += vec3(0.06, 0.2, 0.34) * s * (0.12 + 0.22 * uActive);
    vec2 e = abs(p) / (uSize * 0.5);
    col *= smoothstep(1.02, 0.86, max(e.x, e.y)) * 0.85 + 0.15;
    gl_FragColor = vec4(col, 1.0);
  }
`;

function Table({
  w,
  d,
  active,
  onResetFocus,
}: {
  w: number;
  d: number;
  active: boolean;
  onResetFocus?: () => void;
}) {
  const W = w + 1.6;
  const D = d + 2.4;
  const mat = useRef<THREE.ShaderMaterial>(null);
  const uniforms = useMemo(
    () => ({ uTime: { value: 0 }, uSize: { value: new THREE.Vector2(W, D) }, uActive: { value: 0 } }),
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
      <mesh
        rotation-x={-Math.PI / 2}
        position-z={0.4}
        onClick={(e) => {
          e.stopPropagation();
          onResetFocus?.();
        }}
      >
        <planeGeometry args={[W, D]} />
        <shaderMaterial ref={mat} uniforms={uniforms} vertexShader={tableVertex} fragmentShader={tableFragment} />
      </mesh>
      {/* Bezel: a dark slab with a lit rim */}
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
  useFrame(({ clock }) => {
    if (mat.current && pulse > 0) mat.current.opacity = strength * (0.75 + 0.25 * Math.sin(clock.elapsedTime * pulse));
  });
  return (
    <mesh rotation-x={-Math.PI / 2} position-y={0.004} raycast={noRaycast}>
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

// ---- Zone (Project Sector) ----------------------------------------------------------------------------------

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

function ZoneFloor({
  zone,
  dim,
  focused,
  isHovered,
  onHover,
  onSelect,
}: {
  zone: Zone;
  dim: boolean;
  focused: boolean;
  isHovered: boolean;
  onHover: (hovered: boolean) => void;
  onSelect: () => void;
}) {
  const tint = zoneTint(zone);
  const quiet = zone.bodies.length === 0;
  const k = dim ? 0.16 : 1;
  const line = useMemo(
    () => bright(tint, focused ? 2.4 : isHovered ? 1.9 : quiet ? 0.7 : 1.5),
    [tint, focused, isHovered, quiet]
  );
  const ringC = useMemo(() => bright(focused ? '#BAE6FD' : '#7DD3FC', focused ? 1.4 : 1.1), [focused]);
  const hw = TILE_W / 2;
  const hd = TILE_D / 2;
  const L = focused ? 0.44 : 0.32;
  const t = 0.014;
  const edgeO = (focused ? 0.9 : isHovered ? 0.75 : quiet ? 0.25 : 0.45) * k;
  const cornerO = (focused ? 1.0 : isHovered ? 0.95 : quiet ? 0.45 : 0.95) * k;
  const sx = zone.cx;
  const sz = zone.cz + SCOPE_DZ;

  return (
    <group>
      {/* Interactive sector area: hover indicator & clickable to focus/select */}
      <mesh
        position={[zone.cx, 0.003, zone.cz]}
        rotation-x={-Math.PI / 2}
        onClick={(e) => {
          e.stopPropagation();
          onSelect();
        }}
        onPointerOver={(e) => {
          e.stopPropagation();
          onHover(true);
          document.body.style.cursor = 'pointer';
        }}
        onPointerOut={() => {
          onHover(false);
          document.body.style.cursor = '';
        }}
      >
        <planeGeometry args={[TILE_W, TILE_D]} />
        <meshBasicMaterial
          color={tint}
          transparent
          opacity={(focused ? 0.05 : isHovered ? 0.035 : quiet ? 0.01 : 0.022) * k}
          depthWrite={false}
        />
      </mesh>

      {/* Perimeter lines */}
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

      {/* Scope rings + crosshairs */}
      <group position={[sx, 0.005, sz]}>
        {(['now', 'run', 'idle'] as CosmicRing[]).map((ring) => (
          <mesh key={ring} rotation-x={-Math.PI / 2} raycast={noRaycast}>
            <ringGeometry args={[SCOPE_R[ring] - 0.005, SCOPE_R[ring] + 0.005, 96]} />
            <meshBasicMaterial
              color={ringC}
              transparent
              opacity={(focused ? 0.5 : 0.28) * k}
              toneMapped={false}
              depthWrite={false}
              side={THREE.DoubleSide}
            />
          </mesh>
        ))}
        <Bar x={0} z={0} w={SCOPE_R.idle * 2.15} d={0.005} color={ringC} opacity={(focused ? 0.25 : 0.14) * k} />
        <Bar x={0} z={0} w={0.005} d={SCOPE_R.idle * 2.15} color={ringC} opacity={(focused ? 0.25 : 0.14) * k} />
        {!dim && !quiet && <Sweep r={SCOPE_R.idle + 0.04} color={tint} speed={zone.working > 0 ? 1.4 : 0.5} />}
      </group>

      {/* Sector tag anchor placed on the back edge of the zone */}
      <Anchor id={'__zone_' + zone.name} position={[zone.cx, 0, zone.cz - hd + 0.06]} />
    </group>
  );
}

// ---- Goal Markers ---------------------------------------------------------------------------------------------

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
  const emitter = useRef<THREE.Group>(null);
  const ec = useMemo(() => bright(color, 2), [color]);
  useFrame(({ clock }) => {
    if (!emitter.current) return;
    emitter.current.rotation.y = clock.elapsedTime * 0.8;
    emitter.current.position.y = height + 0.05 + Math.sin(clock.elapsedTime * 1.6) * 0.03;
  });
  return (
    <group>
      <group ref={emitter} position-y={height + 0.05}>
        <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <ringGeometry args={[base * 0.9, base * 1.25, 6]} />
          <meshBasicMaterial color={ec} toneMapped={false} side={THREE.DoubleSide} transparent opacity={0.9} />
        </mesh>
        <mesh rotation-x={-Math.PI / 2} raycast={noRaycast}>
          <ringGeometry args={[base * 1.6, base * 1.7, 6, 1, 0, Math.PI * 1.3]} />
          <meshBasicMaterial color={ec} toneMapped={false} side={THREE.DoubleSide} transparent opacity={0.5} />
        </mesh>
        <mesh raycast={noRaycast}>
          <sphereGeometry args={[base * 0.35, 12, 12]} />
          <meshBasicMaterial color={bright('#E0F2FE', 2.4)} toneMapped={false} />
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
      {!dim && status !== 'open' && (
        <Halo
          color={color}
          size={status === 'now' ? 0.95 : 0.7}
          strength={status === 'now' ? 0.85 : status === 'error' ? 0.5 : 0.6}
          pulse={status === 'now' ? 2.2 : 0}
        />
      )}
      {!dim && body.running && <Ripple color={RUN_BLUE} period={2.2} max={2.6} base={s * 1.5} />}
      {!dim && body.running && <LightColumn color={RUN_BLUE} base={s * 1.5} />}
      {!dim && status === 'now' && <Target color={NEED_AMBER} base={s} />}
      {!dim && status === 'now' && <Ripple color={NEED_AMBER} period={2.6} max={3.4} base={s * 1.6} delay={body.running ? 1.1 : 0} />}
      {!dim && status === 'done' && <Ripple color={DONE_GREEN} period={2.6} max={2.4} base={s * 1.5} />}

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
  dragging,
}: {
  w: number;
  d: number;
  zones: Zone[];
  focusSector: string | null;
  dragging: React.RefObject<boolean>;
}) {
  const camera = useThree((s) => s.camera);
  const controls = useThree((s) => s.controls) as unknown as { target: THREE.Vector3; update: () => void } | null;
  const size = useThree((s) => s.size);
  const aspect = size.width / Math.max(1, size.height);

  const ext = Math.max((w / Math.min(aspect, 2)) * 1.25, d * 1.25);
  const dist = ext * 1.05 + 2.2;
  const overviewTarget = useMemo(() => new THREE.Vector3(0, 0, 0.6), []);
  const overviewPos = useMemo(() => new THREE.Vector3(0, dist * 0.66, dist * 0.78 + 0.6), [dist]);

  const targetLookAt = useRef(new THREE.Vector3(0, 0, 0.6));
  const targetCamPos = useRef(new THREE.Vector3(0, dist * 0.66, dist * 0.78 + 0.6));

  useEffect(() => {
    if (!focusSector) {
      targetLookAt.current.copy(overviewTarget);
      targetCamPos.current.copy(overviewPos);
    } else {
      const z = zones.find((item) => item.name.toLowerCase() === focusSector.toLowerCase());
      if (z) {
        targetLookAt.current.set(z.cx, 0, z.cz + SCOPE_DZ);
        targetCamPos.current.set(z.cx, 2.3, z.cz + SCOPE_DZ + 2.5);
      } else {
        targetLookAt.current.copy(overviewTarget);
        targetCamPos.current.copy(overviewPos);
      }
    }
  }, [focusSector, zones, overviewTarget, overviewPos]);

  useFrame((_, dt) => {
    if (dragging.current || !controls) return;
    const factor = 1 - Math.exp(-5.5 * dt);
    controls.target.lerp(targetLookAt.current, factor);
    camera.position.lerp(targetCamPos.current, factor);
    controls.update();
  });

  return null;
}

// ---- Main Ops Stage -----------------------------------------------------------------------------------------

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
  const [hoverSector, setHoverSector] = useState<string | null>(null);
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
        camera={{ position: [0, 7, 5.4], fov: 40, near: 0.1, far: 140 }}
        gl={{ antialias: true, powerPreference: 'high-performance' }}
        onCreated={({ gl }) => {
          gl.toneMapping = THREE.ACESFilmicToneMapping;
          gl.setClearColor('#02040A');
        }}
      >
        <LabelCtx.Provider value={labelCtx}>
          <Suspense fallback={null}>
            {/* Cosmic sky fog & starlight ambiance */}
            <fog attach="fog" args={['#02040A', 16, 65]} />
            <ambientLight intensity={0.4} color="#8FB4E8" />
            <directionalLight position={[-5, 9, 4]} intensity={0.65} color="#BFE3FF" />
            <pointLight position={[0, 4, 0]} intensity={8} distance={14} decay={1.6} color="#38BDF8" />

            {/* Nebula dome + twinkling stars + stellar dust sparkles */}
            <Nebula />
            <Stars radius={60} depth={35} count={1400} factor={2.6} saturation={0.3} fade speed={0.35} />
            <Sparkles count={70} scale={[28, 8, 28]} size={2.2} speed={0.25} opacity={0.32} color="#7DD3FC" />

            {/* Operations table */}
            <Table
              w={w}
              d={d}
              active={anyRunning}
              onResetFocus={() => {
                if (focusSector) onSector?.(focusSector);
              }}
            />

            {/* Sector zones */}
            {zones.map((z) => (
              <ZoneFloor
                key={z.name}
                zone={z}
                dim={isDim(z.name)}
                focused={focusSector?.toLowerCase() === z.name.toLowerCase()}
                isHovered={hoverSector?.toLowerCase() === z.name.toLowerCase()}
                onHover={(h) => setHoverSector(h ? z.name : null)}
                onSelect={() => onSector?.(z.name)}
              />
            ))}

            {/* Goal markers */}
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

            {/* Intake Pad */}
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
              minDistance={2.2}
              maxDistance={Math.max(15, w * 2.8)}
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

            <SmoothCameraController w={w} d={d + 1.5} zones={zones} focusSector={focusSector} dragging={dragging} />

            <EffectComposer multisampling={0}>
              <Bloom mipmapBlur intensity={0.8} luminanceThreshold={0.58} luminanceSmoothing={0.2} radius={0.65} />
              <Vignette eskil={false} offset={0.28} darkness={0.8} />
            </EffectComposer>
            <Projector anchors={anchors} els={labelEls} hoverId={hoverId} />
          </Suspense>
        </LabelCtx.Provider>
      </Canvas>

      {/* Floating Focus HUD when a sector is selected */}
      {focusSector && (
        <div className="pointer-events-auto absolute top-4 left-1/2 -translate-x-1/2 z-20 flex items-center gap-2.5 rounded-full border border-sky-400/40 bg-black/85 px-4 py-1.5 shadow-[0_0_20px_rgba(56,189,248,0.3)] backdrop-blur-md">
          <span className="font-mono text-[11px] uppercase tracking-wider text-sky-300">
            Sector: <span className="text-white font-bold">{focusSector}</span>
          </span>
          <span className="text-white/30">•</span>
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onSector?.(focusSector);
            }}
            className="font-mono text-[10px] uppercase tracking-widest text-white/70 hover:text-white hover:underline cursor-pointer flex items-center gap-1"
          >
            <span>✕</span> Overview
          </button>
        </div>
      )}

      {/* Projected DOM Labels */}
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

        {/* Clean, Non-Invasive Sector Tags */}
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
                  onSector?.(z.name);
                }}
                onPointerEnter={() => setHoverSector(z.name)}
                onPointerLeave={() => setHoverSector((cur) => (cur === z.name ? null : cur))}
                title={focused ? 'Show all sectors' : `Focus ${z.name}`}
                className={`${
                  parked ? 'pointer-events-none' : 'pointer-events-auto cursor-pointer'
                } flex items-center gap-1.5 rounded-full border px-3 py-1 font-mono text-[11px] uppercase tracking-wider backdrop-blur-md transition-all ${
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
                {z.bodies.length > 0 && <span className="text-[9.5px] opacity-60">({z.bodies.length})</span>}
              </button>
            </div>
          );
        })}

        {/* Goal Hover Cards (Above Circle) & Goal Tags */}
        {bodies.map((b) => {
          const status = statusOf(b);
          const secName = zoneOf(b);
          const dim = isDim(secName);
          const inFocus = focusSector != null && focusSector.toLowerCase() === secName.toLowerCase();

          if (b.id === hoverId) {
            const moon = hoverMoon && b.moons.some((m) => m.id === hoverMoon.id) ? hoverMoon : null;
            return (
              <div key={b.id} ref={labelRef(b.id)} className="absolute left-0 top-0 pointer-events-none" style={{ visibility: 'hidden' }}>
                {/* Positioned strictly ABOVE the anchor circle with downward pointer notch */}
                <div className="relative -translate-y-full -mt-3.5 flex max-w-[280px] flex-col gap-1 rounded-md border border-white/20 bg-black/90 p-2.5 shadow-2xl backdrop-blur-md pointer-events-auto">
                  <span className="truncate text-[12px] font-medium text-white">{b.title}</span>
                  <span className="flex items-center gap-2 font-mono text-[9.5px] uppercase tracking-wider text-white/60">
                    <span className="truncate text-white/80">{b.sector}</span>
                    {b.running && <span className="text-sky-300 font-semibold">working</span>}
                    {b.ring === 'now' && <span className="text-orange-300 font-semibold">needs you</span>}
                    {b.unseen > 0 && (
                      <span className="text-emerald-300 font-semibold">
                        {b.unseen} done{b.doneAt ? ` · ${ago(b.doneAt, now)}` : ''}
                      </span>
                    )}
                    {b.moons.length > 0 && <span>{b.moons.length} chat{b.moons.length === 1 ? '' : 's'}</span>}
                  </span>
                  {moon ? (
                    <span className="mt-0.5 truncate border-t border-white/10 pt-1 text-[11px] text-sky-200">
                      ↳ {moon.title || 'Untitled chat'} <span className="text-white/45">· click to open</span>
                    </span>
                  ) : (
                    b.moons.length > 0 && <span className="text-[10px] text-white/40">Click a dot to open its chat</span>
                  )}
                  {/* Indicator notch pointing directly to the circle below */}
                  <div className="pointer-events-none absolute left-1/2 -bottom-1 -translate-x-1/2 h-2 w-2 rotate-45 border-b border-r border-white/20 bg-black/90" />
                </div>
              </div>
            );
          }

          if (dim) return null;
          if (!inFocus && status === 'open') return null;

          const tone =
            status === 'done'
              ? 'border-emerald-400/35 bg-black/65 text-emerald-100/90'
              : status === 'now'
                ? 'border-orange-300/45 bg-black/65 text-orange-50'
                : status === 'run'
                  ? 'border-sky-400/40 bg-black/65 text-sky-50'
                  : 'border-white/15 bg-black/55 text-white/70';

          return (
            <div key={b.id} ref={labelRef(b.id)} className="absolute left-0 top-0 pointer-events-none" style={{ visibility: 'hidden' }}>
              <button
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
                } mt-3 flex max-w-[170px] items-center gap-1.5 whitespace-nowrap rounded-sm border px-1.5 py-[1px] text-[10px] backdrop-blur-sm ${tone}`}
              >
                {status === 'done' ? (
                  <span className="font-mono text-emerald-300">✓</span>
                ) : status === 'now' ? (
                  <span className="h-1.5 w-1.5 shrink-0 rotate-45 bg-orange-400" />
                ) : status === 'run' ? (
                  <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-sky-400 animate-pulse motion-reduce:animate-none" />
                ) : (
                  <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-white/40" />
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

      {/* Atmospheric vignette & framing */}
      <div aria-hidden="true" className="pointer-events-none absolute inset-0">
        <div className="absolute inset-0 shadow-[inset_0_0_120px_40px_rgba(2,4,10,0.8)]" />
        {(['left-3 top-3 border-l border-t', 'right-3 top-3 border-r border-t', 'left-3 bottom-3 border-l border-b', 'right-3 bottom-3 border-r border-b'] as const).map((c) => (
          <div key={c} className={`absolute h-6 w-6 border-sky-300/30 ${c}`} />
        ))}
      </div>
    </div>
  );
}
