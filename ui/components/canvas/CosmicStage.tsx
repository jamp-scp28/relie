'use client';

/**
 * CosmicStage: the cockpit rings as a 3D planetary system (three.js via react-three-fiber).
 *
 * - A small black hole sits at the centre (click: opens Unsorted when it has items).
 * - Goals / targets are planets on the now (gold), run (cyan) and idle (indigo) orbits, at the same
 *   angles the 2D radar uses, so both views agree on where things are.
 * - Sessions orbit their planet as moons; running moons glow blue and leave an ion trail.
 * - Needs-you planets drop orange beacon ripples on the orbital plane, working planets raise a light column,
 *   freshly finished chats pulse green (same colour language as the 2D radar).
 * - Only the hub keeps its holo pedestal. Dust and small rocks drift beyond the outer orbit; a far galaxy and two
 *   smaller, blurred side systems (violet, teal) sit unevenly behind it as a camera-relative backdrop; clicking one
 *   brings its (empty for now) rings into view, and the system left behind takes its place in the backdrop.
 * - Drag orbits the camera, wheel zooms; it drifts slowly when left alone.
 */

import { createContext, Suspense, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { Canvas, useFrame, type ThreeEvent } from '@react-three/fiber';
import { OrbitControls, Sparkles, Stars } from '@react-three/drei';
import { Bloom, EffectComposer, Vignette } from '@react-three/postprocessing';
import * as THREE from 'three';

export type CosmicRing = 'now' | 'run' | 'idle';

export type CosmicMoon = {
  id: string;
  title: string;
  running: boolean;
  error: boolean;
  unseen: boolean;
  /** True when this session belongs to a parallel wave/batch task. */
  wave?: boolean;
};

export type CosmicBody = {
  id: string;
  /** Short label under the planet (project name, or the title). */
  label: string;
  /** Full title, shown on hover. */
  title: string;
  ring: CosmicRing;
  /** Project sector the goal sits in (same name as in `sectors`). */
  sector: string;
  /** Radar degrees (-90 = top) and radar units, as laid out by the 2D radar. */
  angle: number;
  radius: number;
  /** Accent colour of the target kind (gate, ask, drift…). */
  color: string;
  running: boolean;
  unseen: number;
  locked: boolean;
  queueRank: number | null;
  moons: CosmicMoon[];
  /** When its newest unseen chat finished (ms epoch), so the tags can say how long ago and rank the newest. */
  doneAt?: number | null;
  /** True when this goal/node represents a parallel wave/batch run. */
  wave?: boolean;
};

type Props = {
  bodies: CosmicBody[];
  /** Project sectors in radar order (the same slices as the 2D radar). */
  sectors: string[];
  /** A sector picked in the filter: the others fade. */
  focusSector?: string | null;
  onSector?: (name: string) => void;
  unsortedCount: number;
  anyRunning: boolean;
  /** A card is open beside the rings: stop interaction and let clicks fall through. */
  parked?: boolean;
  onSelect: (id: string) => void;
  /** Clicking a chat dot orbiting a goal opens that conversation. */
  onOpenSession?: (sessionId: string) => void;
  onSun: () => void;
};

/** "now", "4m", "2h", "3d": compact age for the tags. */
function ago(ms: number, now: number): string {
  const m = Math.max(0, Math.round((now - ms) / 60000));
  if (m < 1) return 'now';
  if (m < 60) return `${m}m`;
  const h = Math.round(m / 60);
  return h < 24 ? `${h}h` : `${Math.round(h / 24)}d`;
}

const RING_R: Record<CosmicRing, number> = { now: 1.48, run: 2.48, idle: 3.48 };
const RING_COLOR: Record<CosmicRing, string> = { now: '#FBBF24', run: '#38BDF8', idle: '#818CF8' };
const RUN_BLUE = '#38BDF8';
const DONE_GREEN = '#34D399';

function rng(seed: number) {
  let a = seed || 1;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

// ---- Background: nebula shell ---------------------------------------------------------------------------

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
    float t = uTime * 0.004;
    float n = fbm(d * 2.4 + vec3(t, 0.0, -t));
    float m = fbm(d * 4.1 - vec3(0.0, t, t) + n);
    vec3 deep = vec3(0.008, 0.012, 0.03);
    vec3 indigo = vec3(0.10, 0.06, 0.28);
    vec3 teal = vec3(0.02, 0.18, 0.30);
    vec3 ember = vec3(0.32, 0.10, 0.05);
    vec3 col = deep;
    col = mix(col, indigo, smoothstep(0.45, 0.85, n) * 0.85);
    col = mix(col, teal, smoothstep(0.55, 0.9, m) * 0.6);
    col += ember * smoothstep(0.68, 0.95, n * m * 1.6) * 0.7;
    // Slightly darker below the orbital plane so the rings read clearly.
    col *= mix(0.6, 1.0, smoothstep(-0.6, 0.25, d.y));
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
    <mesh>
      <sphereGeometry args={[60, 48, 32]} />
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

// ---- Labels: 3D anchors projected onto one DOM overlay (no React root per label) ---------------------

type LabelCtxValue = {
  register: (id: string, obj: THREE.Object3D | null) => void;
  hoverId: string | null;
  setHoverId: (id: string | null) => void;
  /** The chat dot under the pointer (it pauses, and the hover card names it). */
  hoverMoon: CosmicMoon | null;
  setHoverMoon: (m: CosmicMoon | null) => void;
  /** True while the user drags the camera: hover is ignored so labels and cursor don't flicker. */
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

// ---- Black hole -------------------------------------------------------------------------------------------------

const glowTexCache: Record<string, THREE.CanvasTexture> = {};
// (also caches the photon-ring texture under "__ring")
function glowTexture(inner: string, outer: string): THREE.CanvasTexture {
  const key = inner + outer;
  if (glowTexCache[key]) return glowTexCache[key];
  const c = document.createElement('canvas');
  c.width = c.height = 128;
  const g = c.getContext('2d')!;
  const grad = g.createRadialGradient(64, 64, 0, 64, 64, 64);
  grad.addColorStop(0, inner);
  grad.addColorStop(0.25, outer);
  grad.addColorStop(1, 'rgba(0,0,0,0)');
  g.fillStyle = grad;
  g.fillRect(0, 0, 128, 128);
  const t = new THREE.CanvasTexture(c);
  glowTexCache[key] = t;
  return t;
}

function ringTexture(): THREE.CanvasTexture {
  if (glowTexCache.__ring) return glowTexCache.__ring;
  const c = document.createElement('canvas');
  c.width = c.height = 256;
  const g = c.getContext('2d')!;
  const grad = g.createRadialGradient(128, 128, 0, 128, 128, 128);
  // Clear inside (the shadow), a thin hot photon ring, then a soft falloff.
  grad.addColorStop(0, 'rgba(0,0,0,0)');
  grad.addColorStop(0.4, 'rgba(0,0,0,0)');
  grad.addColorStop(0.47, 'rgba(255,236,200,0.95)');
  grad.addColorStop(0.53, 'rgba(255,190,120,0.35)');
  grad.addColorStop(0.75, 'rgba(120,150,255,0.06)');
  grad.addColorStop(1, 'rgba(0,0,0,0)');
  g.fillStyle = grad;
  g.fillRect(0, 0, 256, 256);
  const t = new THREE.CanvasTexture(c);
  glowTexCache.__ring = t;
  return t;
}

const diskVertex = /* glsl */ `
  varying vec2 vPos;
  void main() {
    vPos = position.xy;
    gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  }
`;
const diskFragment = /* glsl */ `
  varying vec2 vPos;
  uniform float uTime;
  uniform float uInner;
  uniform float uOuter;
  uniform float uBoost;
  void main() {
    float r = length(vPos);
    float a = atan(vPos.y, vPos.x);
    float t = clamp((r - uInner) / (uOuter - uInner), 0.0, 1.0);
    // Bright at the inner edge, fading out; soft start so the edge isn't a hard line.
    float falloff = pow(1.0 - t, 2.4) * smoothstep(0.0, 0.06, t);
    // Faint spiral streaks turning faster near the centre.
    float swirl = a * 3.0 + 9.0 / (r + 0.2) - uTime * (0.9 + 1.4 * (1.0 - t));
    float streak = 0.72 + 0.28 * sin(swirl) * sin(a * 5.0 - uTime * 0.6 + r * 11.0);
    vec3 hot = vec3(1.0, 0.94, 0.84);
    vec3 warm = vec3(1.0, 0.56, 0.22);
    vec3 cool = vec3(0.35, 0.42, 0.85);
    vec3 col = mix(hot, warm, smoothstep(0.0, 0.45, t));
    col = mix(col, cool, smoothstep(0.55, 1.0, t));
    float i = falloff * streak * uBoost;
    gl_FragColor = vec4(col * i * 1.8, i);
  }
`;

/** System centre: a small black hole (shadow, photon ring, thin accretion disk). Click opens Unsorted. */
function BlackHole({ active, unsorted, onClick }: { active: boolean; unsorted: number; onClick: () => void }) {
  const disk = useRef<THREE.ShaderMaterial>(null);
  const ring = useRef<THREE.Sprite>(null);
  const [hover, setHover] = useState(false);
  const ringTex = useMemo(() => ringTexture(), []);
  const haloTex = useMemo(() => glowTexture('rgba(255,200,140,0.22)', 'rgba(99,102,241,0.08)'), []);
  const uniforms = useMemo(
    () => ({ uTime: { value: 0 }, uInner: { value: 0.3 }, uOuter: { value: 0.95 }, uBoost: { value: 1 } }),
    []
  );
  useFrame((_, dt) => {
    if (!disk.current) return;
    // Slow, calm swirl: about a third of real time.
    disk.current.uniforms.uTime.value += dt * 0.35;
    const want = (active ? 1.15 : 0.85) * (hover ? 1.2 : 1);
    const u = disk.current.uniforms.uBoost;
    u.value += (want - u.value) * Math.min(1, dt * 2);
    if (ring.current) ring.current.scale.setScalar(hover ? 1.05 : 1);
  });
  return (
    <group>
      {/* Only this small sphere takes clicks. The halo sprite, disk and pedestal are much wider and always face the
          camera, so with the handlers on the whole group they sat in front of the inner orbit and swallowed clicks
          meant for goal markers behind them. */}
      <mesh
        position-y={0.14}
        onClick={(e) => {
          if (unsorted === 0) return; // nothing to open: let the click reach whatever is behind
          e.stopPropagation();
          onClick();
        }}
        onPointerOver={(e) => {
          if (unsorted === 0) return;
          e.stopPropagation();
          setHover(true);
          document.body.style.cursor = 'pointer';
        }}
        onPointerOut={() => {
          setHover(false);
          document.body.style.cursor = '';
        }}
      >
        <sphereGeometry args={[0.26, 16, 16]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>
      {/* Hub pedestal on the table, the black hole floats just above it */}
      <Pedestal color="#38BDF8" R={HUB_R} speed={0.12} />
      {/* Scaled down so the centre reads as a small, quiet accent next to the planets */}
      <group scale={0.68} position-y={0.2}>
      {/* Event horizon: pure black, drawn over the disk's far side */}
      <mesh>
        <sphereGeometry args={[0.2, 48, 48]} />
        <meshBasicMaterial color="#000000" />
      </mesh>
      {/* Photon ring: always faces the camera, like lensed light around the shadow */}
      <sprite ref={ring} scale={1}>
        <spriteMaterial map={ringTex} transparent depthWrite={false} blending={THREE.AdditiveBlending} toneMapped={false} />
      </sprite>
      {/* Accretion disk, slightly tilted off the orbital plane */}
      <mesh rotation-x={-Math.PI / 2 + 0.12}>
        <ringGeometry args={[0.3, 0.95, 160, 1]} />
        <shaderMaterial
          ref={disk}
          uniforms={uniforms}
          vertexShader={diskVertex}
          fragmentShader={diskFragment}
          transparent
          depthWrite={false}
          blending={THREE.AdditiveBlending}
          side={THREE.DoubleSide}
          toneMapped={false}
        />
      </mesh>
      <sprite scale={2.6}>
        <spriteMaterial map={haloTex} transparent depthWrite={false} blending={THREE.AdditiveBlending} opacity={0.5} />
      </sprite>
      </group>
      {/* Soft light so nearby planets still read */}
      <pointLight position-y={0.2} intensity={14} distance={12} decay={1.6} color="#FFE6C7" />
      <Anchor id="__sun" position={[0, -0.12, 0]} />
    </group>
  );
}

// ---- Hub pedestal --------------------------------------------------------------------------------------------

const HUB_R = 0.62;

/** Holographic pedestal under a planet (or the hub): a glow pool, a solid core ring and a turning dashed ring. */
function Pedestal({ color, R, speed = 0.25 }: { color: string; R: number; speed?: number }) {
  const spin = useRef<THREE.Group>(null);
  useFrame((_, dt) => {
    if (spin.current) spin.current.rotation.z += dt * speed;
  });
  const bright = useMemo(() => new THREE.Color(color).multiplyScalar(1.8), [color]);
  const pool = useMemo(() => glowTexture('rgba(255,255,255,0.55)', 'rgba(255,255,255,0.14)'), []);
  return (
    <group rotation-x={-Math.PI / 2} position-y={0.004}>
      <mesh>
        <circleGeometry args={[R * 1.3, 48]} />
        <meshBasicMaterial map={pool} color={color} transparent opacity={0.4} depthWrite={false} blending={THREE.AdditiveBlending} />
      </mesh>
      <mesh>
        <ringGeometry args={[R * 0.4, R * 0.47, 48]} />
        <meshBasicMaterial color={bright} transparent opacity={0.9} toneMapped={false} side={THREE.DoubleSide} />
      </mesh>
      <group ref={spin}>
        {Array.from({ length: 10 }, (_, i) => (
          <mesh key={i}>
            <ringGeometry args={[R * 0.74, R * 0.8, 8, 1, (i / 10) * Math.PI * 2, (Math.PI * 2) / 10 * 0.62]} />
            <meshBasicMaterial color={bright} transparent opacity={0.6} toneMapped={false} side={THREE.DoubleSide} />
          </mesh>
        ))}
      </group>
      <mesh>
        <ringGeometry args={[R * 1.07, R * 1.1, 64]} />
        <meshBasicMaterial color={color} transparent opacity={0.4} side={THREE.DoubleSide} />
      </mesh>
    </group>
  );
}

// ---- Orbits --------------------------------------------------------------------------------------------

function OrbitTrack({ ring, dim }: { ring: CosmicRing; dim: boolean }) {
  const r = RING_R[ring];
  const color = useMemo(() => new THREE.Color(RING_COLOR[ring]).multiplyScalar(dim ? 0.6 : 1.6), [ring, dim]);
  return (
    <group>
      <mesh rotation-x={-Math.PI / 2}>
        <ringGeometry args={[r - 0.008, r + 0.008, 256]} />
        <meshBasicMaterial color={color} transparent opacity={dim ? 0.35 : 0.85} toneMapped={false} side={THREE.DoubleSide} />
      </mesh>
      {/* Soft glow band around the track */}
      <mesh rotation-x={-Math.PI / 2}>
        <ringGeometry args={[r - 0.07, r + 0.07, 256]} />
        <meshBasicMaterial
          color={RING_COLOR[ring]}
          transparent
          opacity={dim ? 0.03 : 0.07}
          depthWrite={false}
          blending={THREE.AdditiveBlending}
          side={THREE.DoubleSide}
        />
      </mesh>
    </group>
  );
}

// ---- Goal markers + sectors ------------------------------------------------------------------------------
//
// A goal is a small status marker sitting on its orbit, not a planet: one colour says what it is doing
// (blue working, amber needs you, green finished and not seen yet, slate open). Its chats are tiny dots
// circling it. Project sectors split the plane like a cockpit scope; only the sectors carry text.

const STATUS_COLOR = { run: RUN_BLUE, now: '#FBBF24', done: DONE_GREEN, open: '#94A3B8', error: '#F87171' } as const;
type MarkerStatus = keyof typeof STATUS_COLOR;

function statusOf(body: CosmicBody): MarkerStatus {
  if (body.ring === 'now') return 'now';
  if (body.running) return 'run';
  if (body.unseen > 0) return 'done';
  if (body.moons.some((m) => m.error)) return 'error';
  return 'open';
}

/** Degrees as the 2D radar uses them (-90 = top) to a point on the orbital plane. */
function onPlane(deg: number, r: number): [number, number, number] {
  const a = (deg * Math.PI) / 180;
  return [Math.cos(a) * r, 0, Math.sin(a) * r];
}

/** A ring that grows and fades on the plane: the one animation that means "something is happening here". */
function Ripple({
  color,
  period = 2.4,
  max = 2.4,
  delay = 0,
  base = 0.1,
}: {
  color: string;
  period?: number;
  max?: number;
  delay?: number;
  base?: number;
}) {
  const ref = useRef<THREE.Mesh>(null);
  const mat = useRef<THREE.MeshBasicMaterial>(null);
  useFrame(({ clock }) => {
    const p = ((clock.elapsedTime + delay) % period) / period;
    if (ref.current) ref.current.scale.setScalar(1 + p * (max - 1));
    if (mat.current) mat.current.opacity = 0.6 * (1 - p);
  });
  return (
    <mesh ref={ref} rotation-x={-Math.PI / 2}>
      <ringGeometry args={[base, base * 1.12, 64]} />
      <meshBasicMaterial
        ref={mat}
        color={new THREE.Color(color).multiplyScalar(1.8)}
        transparent
        depthWrite={false}
        toneMapped={false}
        side={THREE.DoubleSide}
      />
    </mesh>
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
    // Bright at the base, fading out high above; bands of light travel upward along the column.
    float fall = pow(1.0 - y, 1.6);
    float bands = 0.55 + 0.45 * sin(y * 26.0 - uTime * 5.0);
    float flicker = 0.85 + 0.15 * sin(uTime * 2.3);
    float a = fall * bands * flicker * uPower;
    gl_FragColor = vec4(uColor * a * 2.2, a);
  }
`;
const noRaycast = () => null;

/**
 * A column of light rising from a working goal into the sky: readable from any camera angle and at a glance
 * across the whole map. Purely visual: it never takes pointer events, so it can't steal clicks.
 */
function LightColumn({ color, height = 1.7, base = 0.06 }: { color: string; height?: number; base?: number }) {
  const outer = useMemo(() => ({ uTime: { value: 0 }, uColor: { value: new THREE.Color(color) }, uPower: { value: 0.55 } }), [color]);
  const core = useMemo(() => ({ uTime: { value: 0.7 }, uColor: { value: new THREE.Color('#E0F2FE') }, uPower: { value: 0.9 } }), []);
  const sparks = useRef<THREE.Group>(null);
  const outerMat = useRef<THREE.ShaderMaterial>(null);
  const coreMat = useRef<THREE.ShaderMaterial>(null);
  useFrame((_, dt) => {
    if (outerMat.current) outerMat.current.uniforms.uTime.value += dt;
    if (coreMat.current) coreMat.current.uniforms.uTime.value += dt * 1.3;
    // Motes ride up the column and restart at the base.
    sparks.current?.children.forEach((m, i) => {
      m.position.y = (m.position.y + dt * (0.45 + i * 0.12)) % height;
      const k = 1 - m.position.y / height;
      m.scale.setScalar(0.6 + 0.6 * k);
    });
  });
  return (
    <group>
      <mesh position-y={height / 2} raycast={noRaycast}>
        <cylinderGeometry args={[base * 0.55, base, height, 24, 1, true]} />
        <shaderMaterial
          ref={outerMat}
          uniforms={outer}
          vertexShader={beamVertex}
          fragmentShader={beamFragment}
          transparent
          depthWrite={false}
          blending={THREE.AdditiveBlending}
          side={THREE.DoubleSide}
          toneMapped={false}
        />
      </mesh>
      <mesh position-y={height / 2} raycast={noRaycast}>
        <cylinderGeometry args={[base * 0.12, base * 0.28, height, 12, 1, true]} />
        <shaderMaterial
          ref={coreMat}
          uniforms={core}
          vertexShader={beamVertex}
          fragmentShader={beamFragment}
          transparent
          depthWrite={false}
          blending={THREE.AdditiveBlending}
          side={THREE.DoubleSide}
          toneMapped={false}
        />
      </mesh>
      <group ref={sparks}>
        {[0, 1, 2, 3].map((i) => (
          <mesh key={i} position={[Math.cos(i * 1.7) * base * 0.4, (i / 4) * height, Math.sin(i * 1.7) * base * 0.4]} raycast={noRaycast}>
            <sphereGeometry args={[0.012, 8, 8]} />
            <meshBasicMaterial color={new THREE.Color(color).multiplyScalar(2.2)} toneMapped={false} />
          </mesh>
        ))}
      </group>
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
  const phase = (index / Math.max(1, count)) * Math.PI * 2;
  const held = ctx?.hoverMoon?.id === moon.id;
  // Static radial position on the orbit ring so active sessions stay static and easy to click
  const staticPos: [number, number, number] = useMemo(
    () => [Math.cos(phase) * orbitR, 0, Math.sin(phase) * orbitR],
    [phase, orbitR]
  );

  useFrame(({ clock }) => {
    if (!ref.current) return;
    if (moon.running) {
      // Gentle breathing scale pulse only; position is strictly static
      const pulse = 1 + 0.15 * Math.sin(clock.getElapsedTime() * 3.5);
      const baseScale = held ? 1.6 : 1.0;
      ref.current.scale.setScalar(baseScale * pulse);
    } else {
      ref.current.scale.setScalar(held ? 1.6 : 1.0);
    }
  });

  const color = moon.running ? RUN_BLUE : moon.error ? STATUS_COLOR.error : moon.unseen ? DONE_GREEN : '#64748B';
  return (
    <mesh ref={ref} position={staticPos}>
      <sphereGeometry args={[moon.running ? 0.024 : 0.018, 14, 14]} />
      <meshBasicMaterial color={new THREE.Color(color).multiplyScalar(moon.running || moon.unseen ? 1.8 : 1)} toneMapped={false} />
      {/* Hit area: clicking a chat dot opens that conversation */}
      <mesh
        userData={{ moon }}
        onClick={(e: ThreeEvent<MouseEvent>) => {
          if (!interactive || !onOpen) return;
          e.stopPropagation();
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
        <sphereGeometry args={[0.075, 10, 10]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>
    </mesh>
  );
}

/** The chat dot (if any) under the pointer, among everything the ray hit. */
function moonUnder(e: ThreeEvent<PointerEvent | MouseEvent>): CosmicMoon | null {
  for (const i of e.intersections) {
    const m = i.object.userData?.moon as CosmicMoon | undefined;
    if (m) return m;
  }
  return null;
}

function markerSize(ring: CosmicRing): number {
  return ring === 'now' ? 0.05 : ring === 'run' ? 0.045 : 0.038;
}

function GoalMarker({
  body,
  onSelect,
  onOpenSession,
  interactive,
  dim,
}: {
  body: CosmicBody;
  onSelect: (id: string) => void;
  onOpenSession?: (sessionId: string) => void;
  interactive: boolean;
  dim: boolean;
}) {
  const ctx = useContext(LabelCtx);
  const hover = ctx?.hoverId === body.id;
  const status = statusOf(body);
  const color = STATUS_COLOR[status];
  const s = markerSize(body.ring);
  const hot = hover || body.locked;
  const glow = useMemo(() => new THREE.Color(color).multiplyScalar(status === 'open' ? 1 : 1.7), [color, status]);
  const [x, , z] = onPlane(body.angle, RING_R[body.ring]);
  const fade = dim ? 0.25 : 1;

  return (
    <group position={[x, 0.02, z]}>
      {/* Always animate like the black hole does (no reduced-motion gate): running must be visible. */}
      {!dim && body.running && <Ripple color={RUN_BLUE} period={2.2} max={2.8} base={s * 1.6} />}
      {!dim && body.running && <LightColumn color={RUN_BLUE} base={s * 1.5} />}
      {!dim && status === 'now' && <Ripple color={STATUS_COLOR.now} period={2.8} max={2.6} base={s * 1.6} delay={body.running ? 1.1 : 0} />}
      {!dim && status === 'done' && <Ripple color={DONE_GREEN} period={2.6} max={2.4} base={s * 1.6} />}

      {/* Core */}
      <mesh scale={hot ? 1.3 : 1}>
        <sphereGeometry args={[s, 24, 24]} />
        <meshBasicMaterial color={glow} toneMapped={false} transparent opacity={fade} />
      </mesh>
      {/* Status ring flat on the plane */}
      <mesh rotation-x={-Math.PI / 2} scale={hot ? 1.3 : 1}>
        <ringGeometry args={[s * 1.75, s * 1.95, 48]} />
        <meshBasicMaterial
          color={glow}
          toneMapped={false}
          transparent
          opacity={0.75 * fade}
          side={THREE.DoubleSide}
          depthWrite={false}
        />
      </mesh>
      {/* Selection bracket */}
      {body.locked && (
        <mesh rotation-x={-Math.PI / 2}>
          <ringGeometry args={[s * 3.4, s * 3.55, 4, 1, Math.PI / 4]} />
          <meshBasicMaterial color={new THREE.Color('#FFFFFF').multiplyScalar(1.6)} toneMapped={false} side={THREE.DoubleSide} />
        </mesh>
      )}

      {!dim &&
        body.moons.map((m, i) => (
          <SessionDot
            key={m.id}
            moon={m}
            index={i}
            count={body.moons.length}
            orbitR={s * 3 + (i % 2) * 0.03}
            interactive={interactive}
            onOpen={onOpenSession}
          />
        ))}

      {/* Generous invisible hit area: small markers stay easy to click. It encloses the chat dots, so a click
          that also hit a dot opens that chat instead of the goal. */}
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
        <sphereGeometry args={[0.17, 12, 12]} />
        <meshBasicMaterial transparent opacity={0} depthWrite={false} colorWrite={false} />
      </mesh>

      <Anchor id={body.id} position={[0, 0, 0]} />
    </group>
  );
}

export type SectorStats = {
  name: string;
  start: number;
  span: number;
  working: number;
  needs: number;
  done: number;
  goals: number;
};

/** Same slicing as the 2D radar: sector i spans [-90 + i*span, -90 + (i+1)*span) degrees. */
export function sectorStats(sectors: string[], bodies: CosmicBody[]): SectorStats[] {
  const span = 360 / Math.max(1, sectors.length);
  return sectors.map((name, i) => {
    const mine = bodies.filter((b) => b.sector.toLowerCase() === name.toLowerCase());
    return {
      name,
      start: -90 + i * span,
      span,
      working: mine.filter((b) => statusOf(b) === 'run').length,
      needs: mine.filter((b) => statusOf(b) === 'now').length,
      done: mine.filter((b) => statusOf(b) === 'done').length,
      goals: mine.length,
    };
  });
}

const SECTOR_IN = 0.78;
const SECTOR_OUT = 3.95;

/** Scope grid: a divider per sector boundary and an outer arc tinted by what the sector is doing. */
function SectorGrid({ sectors, focus }: { sectors: SectorStats[]; focus: string | null }) {
  if (sectors.length === 0) return null;
  const len = SECTOR_OUT - SECTOR_IN;
  return (
    <group position-y={0.003}>
      {sectors.length > 1 &&
        sectors.map((sec) => (
          <group key={'d' + sec.name} rotation-y={(-sec.start * Math.PI) / 180}>
            <mesh position={[SECTOR_IN + len / 2, 0, 0]} rotation-x={-Math.PI / 2}>
              <planeGeometry args={[len, 0.006]} />
              <meshBasicMaterial color="#7DD3FC" transparent opacity={0.22} depthWrite={false} side={THREE.DoubleSide} />
            </mesh>
          </group>
        ))}
      {sectors.map((sec) => {
        const tint = sec.needs > 0 ? STATUS_COLOR.now : sec.working > 0 ? RUN_BLUE : sec.done > 0 ? DONE_GREEN : '#475569';
        const on = focus == null || focus.toLowerCase() === sec.name.toLowerCase();
        const gap = Math.min(3, sec.span * 0.06);
        const a0 = ((sec.start + gap) * Math.PI) / 180;
        const a1 = ((sec.start + sec.span - gap) * Math.PI) / 180;
        return (
          <group key={'a' + sec.name}>
            {/* Ring geometry runs counter-clockwise in its own plane; laid flat, its angle t lands on -t. */}
            <mesh rotation-x={-Math.PI / 2}>
              <ringGeometry args={[SECTOR_OUT, SECTOR_OUT + 0.035, 96, 1, -a1, a1 - a0]} />
              <meshBasicMaterial
                color={new THREE.Color(tint).multiplyScalar(sec.goals > 0 ? 1.5 : 0.8)}
                toneMapped={false}
                transparent
                opacity={on ? (sec.goals > 0 ? 0.85 : 0.35) : 0.15}
                depthWrite={false}
                side={THREE.DoubleSide}
              />
            </mesh>
            <Anchor id={'__sec_' + sec.name} position={onPlane(sec.start + sec.span / 2, SECTOR_OUT + 0.32)} />
          </group>
        );
      })}
    </group>
  );
}

// ---- Beyond the rings: drifting debris, a far galaxy, two satellite holes ----------------------------------

/** Dust and small rocks drifting just outside the idle orbit, so the system sits in a debris field, not a void. */
function OuterBelt({ reduced }: { reduced: boolean }) {
  const group = useRef<THREE.Group>(null);
  const rocks = useRef<THREE.InstancedMesh>(null);
  const ROCKS = 220;
  const dust = useMemo(() => {
    const r = rng(41);
    const pts: number[] = [];
    const cols: number[] = [];
    const tint = [new THREE.Color('#93C5FD'), new THREE.Color('#C4B5FD'), new THREE.Color('#FCD9A8')];
    for (let i = 0; i < 1400; i++) {
      const a = r() * Math.PI * 2;
      // Thickest just past the outer orbit, thinning out into space.
      const d = 3.95 + Math.pow(r(), 1.8) * 3.4;
      pts.push(Math.cos(a) * d, (r() - 0.5) * 0.35 * (d - 3.4), Math.sin(a) * d);
      const c = tint[Math.floor(r() * 3)].clone().multiplyScalar(0.35 + r() * 0.45);
      cols.push(c.r, c.g, c.b);
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.Float32BufferAttribute(pts, 3));
    g.setAttribute('color', new THREE.Float32BufferAttribute(cols, 3));
    return g;
  }, []);
  useEffect(() => {
    const m = rocks.current;
    if (!m) return;
    const r = rng(7);
    const o = new THREE.Object3D();
    for (let i = 0; i < ROCKS; i++) {
      const a = r() * Math.PI * 2;
      const d = 4.0 + Math.pow(r(), 1.5) * 2.2;
      o.position.set(Math.cos(a) * d, (r() - 0.5) * 0.3, Math.sin(a) * d);
      o.rotation.set(r() * 6, r() * 6, r() * 6);
      o.scale.set(1 + r() * 0.6, 0.7 + r() * 0.4, 1).multiplyScalar(0.006 + r() * r() * 0.03);
      o.updateMatrix();
      m.setMatrixAt(i, o.matrix);
    }
    m.instanceMatrix.needsUpdate = true;
  }, []);
  useFrame((_, dt) => {
    if (group.current && !reduced) group.current.rotation.y += dt * 0.006;
  });
  return (
    <group ref={group}>
      <points geometry={dust}>
        <pointsMaterial size={0.026} sizeAttenuation vertexColors transparent opacity={0.85} depthWrite={false} />
      </points>
      <instancedMesh ref={rocks} args={[undefined, undefined, ROCKS]}>
        <dodecahedronGeometry args={[1, 0]} />
        <meshStandardMaterial color="#5B6478" roughness={0.95} metalness={0.05} flatShading />
      </instancedMesh>
    </group>
  );
}

/** A distant spiral galaxy, pre-blurred on a canvas, hung far behind the system. */
function galaxyTexture(): THREE.CanvasTexture {
  if (glowTexCache.__galaxy) return glowTexCache.__galaxy;
  const c = document.createElement('canvas');
  c.width = c.height = 512;
  const g = c.getContext('2d')!;
  g.translate(256, 256);
  g.scale(1, 0.42);
  g.rotate(-0.35);
  const r = rng(99);
  g.filter = 'blur(1.2px)';
  for (let i = 0; i < 2600; i++) {
    const arm = i % 2;
    const t = Math.pow(r(), 0.8) * 4.2;
    const a = t * 1.25 + arm * Math.PI + (r() - 0.5) * 0.55;
    const d = 18 + t * 52 + (r() - 0.5) * 18;
    const hot = 1 - t / 4.2;
    g.fillStyle = `rgba(${Math.round(170 + hot * 85)},${Math.round(180 + hot * 50)},255,${0.15 + hot * 0.4})`;
    g.fillRect(Math.cos(a) * d, Math.sin(a) * d, 1.6, 1.6);
  }
  g.filter = 'blur(14px)';
  const core = g.createRadialGradient(0, 0, 0, 0, 0, 70);
  core.addColorStop(0, 'rgba(255,236,210,0.9)');
  core.addColorStop(1, 'rgba(120,130,255,0)');
  g.fillStyle = core;
  g.beginPath();
  g.arc(0, 0, 70, 0, Math.PI * 2);
  g.fill();
  const t = new THREE.CanvasTexture(c);
  glowTexCache.__galaxy = t;
  return t;
}

/** A small black hole drawn as one soft, out-of-focus image: tilted glowing disk, photon ring, dark hole, halo. */
function satelliteTexture(color: string): THREE.CanvasTexture {
  const key = '__sat' + color;
  if (glowTexCache[key]) return glowTexCache[key];
  const c = document.createElement('canvas');
  c.width = c.height = 256;
  const g = c.getContext('2d')!;
  g.translate(128, 128);
  // Halo
  g.filter = 'blur(10px)';
  const halo = g.createRadialGradient(0, 0, 10, 0, 0, 110);
  halo.addColorStop(0, color + '55');
  halo.addColorStop(1, color + '00');
  g.fillStyle = halo;
  g.fillRect(-128, -128, 256, 256);
  // Tilted accretion disk
  g.filter = 'blur(5px)';
  g.save();
  g.scale(1, 0.34);
  g.strokeStyle = color + 'CC';
  g.lineWidth = 26;
  g.beginPath();
  g.arc(0, 0, 62, 0, Math.PI * 2);
  g.stroke();
  g.restore();
  // Lensed light: a soft tinted arc over the top only (a full bright ring around a dark dot reads as an eye)
  g.filter = 'blur(4px)';
  g.strokeStyle = color + '99';
  g.lineWidth = 4;
  g.beginPath();
  g.arc(0, 0, 28, Math.PI * 1.05, Math.PI * 1.95);
  g.stroke();
  // The hole: small and only partly punched out so it reads as depth, not a pupil
  g.filter = 'blur(6px)';
  g.globalCompositeOperation = 'destination-out';
  g.fillStyle = 'rgba(0,0,0,0.85)';
  g.beginPath();
  g.arc(0, 0, 18, 0, Math.PI * 2);
  g.fill();
  const t = new THREE.CanvasTexture(c);
  glowTexCache[key] = t;
  return t;
}

// ---- Side systems: placeholders for later expansion (other rings / workspaces) -------------------------

type SystemId = 'main' | 'violet' | 'teal';
const SYSTEMS: Record<SystemId, { name: string; color: string }> = {
  main: { name: 'Relie', color: '#FBBF24' },
  violet: { name: 'Violet ring', color: '#C084FC' },
  teal: { name: 'Teal ring', color: '#2DD4BF' },
};
/**
 * Two deliberately uneven backdrop slots (height, depth, size and tilt all differ) so the pair never reads as a
 * face looking back at you. Whatever systems aren't open sit in them.
 */
const SLOTS: { position: [number, number, number]; scale: number; tilt: number; phase: number }[] = [
  { position: [-8.2, 2.3, -12], scale: 2.5, tilt: 0.42, phase: 0 },
  { position: [6.4, -0.9, -7.5], scale: 1.8, tilt: -0.7, phase: 2.1 },
];

// ---- Warp: the transition between systems ----------------------------------------------------------------
//
// Two phases. 'out': the system in view shrinks and falls back into the distance while the picked satellite
// swells and the others fade. Swap. 'in': the new system grows out of where that satellite was and settles in
// the centre while the backdrop fades back. The field of view widens a little across both for a sense of travel.

type Warp = { phase: 'idle' | 'out' | 'in'; t: number; to: SystemId | null; from: [number, number, number] };
const WarpCtx = createContext<React.MutableRefObject<Warp> | null>(null);
const WARP_OUT = 0.55;
const WARP_IN = 0.85;
const BASE_FOV = 42;
const easeIn = (t: number) => t * t * t;
const easeOut = (t: number) => 1 - Math.pow(1 - t, 3);

/** 0 when nothing is moving; rises to 1 as the backdrop fades out and returns to 0 as it fades back. */
function warpFade(w: Warp) {
  if (w.phase === 'out') return easeIn(Math.min(w.t, 1));
  if (w.phase === 'in') return 1 - easeOut(Math.min(w.t, 1));
  return 0;
}

/** A backdrop slot's position in world space: the backdrop turns with the camera's heading. */
function slotWorld(slot: (typeof SLOTS)[number], camera: THREE.Camera): [number, number, number] {
  const a = Math.atan2(camera.position.x, camera.position.z);
  const [x, y, z] = slot.position;
  return [x * Math.cos(a) + z * Math.sin(a), y, -x * Math.sin(a) + z * Math.cos(a)];
}

function WarpRig({
  warp,
  content,
  reduced,
  onSwap,
  onDone,
}: {
  warp: React.MutableRefObject<Warp>;
  content: React.RefObject<THREE.Group | null>;
  reduced: boolean;
  onSwap: (id: SystemId) => void;
  onDone: () => void;
}) {
  useFrame(({ camera }, dt) => {
    const w = warp.current;
    const g = content.current;
    if (w.phase === 'idle' || !g) return;
    const speed = reduced ? 2.5 : 1;
    const cam = camera as THREE.PerspectiveCamera;
    if (w.phase === 'out') {
      w.t = Math.min(1, w.t + (dt * speed) / WARP_OUT);
      const e = easeIn(w.t);
      // Fall straight back, away from the camera, while shrinking to a speck.
      const a = Math.atan2(camera.position.x, camera.position.z);
      g.position.set(-Math.sin(a) * 9 * e, -0.6 * e, -Math.cos(a) * 9 * e);
      g.scale.setScalar(Math.max(0.001, 1 - 0.97 * e));
      if (!reduced) cam.fov = BASE_FOV + 9 * e;
      if (w.t >= 1) {
        w.phase = 'in';
        w.t = 0;
        g.scale.setScalar(0.001);
        if (w.to) onSwap(w.to);
      }
    } else {
      w.t = Math.min(1, w.t + (dt * speed) / WARP_IN);
      const e = easeOut(w.t);
      // Grow out of the satellite that was clicked and glide to the centre.
      g.position.set(w.from[0] * (1 - e), w.from[1] * (1 - e), w.from[2] * (1 - e));
      g.scale.setScalar(0.08 + 0.92 * e);
      if (!reduced) cam.fov = BASE_FOV + 9 * (1 - e);
      if (w.t >= 1) {
        w.phase = 'idle';
        w.t = 0;
        w.to = null;
        g.position.set(0, 0, 0);
        g.scale.setScalar(1);
        cam.fov = BASE_FOV;
        onDone();
      }
    }
    cam.updateProjectionMatrix();
  });
  return null;
}

function Satellite({
  id,
  color,
  slot,
  interactive,
  onPick,
}: {
  id: SystemId;
  color: string;
  slot: (typeof SLOTS)[number];
  interactive: boolean;
  onPick: (id: SystemId) => void;
}) {
  const ctx = useContext(LabelCtx);
  const tex = useMemo(() => satelliteTexture(color), [color]);
  const warp = useContext(WarpCtx);
  const mat = useRef<THREE.SpriteMaterial>(null);
  const spr = useRef<THREE.Sprite>(null);
  const [hover, setHover] = useState(false);
  useFrame(({ clock }) => {
    // Slow breathing so they feel alive while staying in the background; brighter under the cursor.
    const base = (hover ? 0.85 : 0.45) + 0.06 * Math.sin(clock.elapsedTime * 0.4 + slot.phase);
    const w = warp?.current;
    const picked = w?.phase === 'out' && w.to === id;
    const f = w ? warpFade(w) : 0;
    // The picked one swells and brightens as we head for it; the rest fade out and back in around the swap.
    if (mat.current) mat.current.opacity = picked ? base + (1 - base) * f : base * (1 - f);
    if (spr.current) spr.current.scale.setScalar(slot.scale * (hover && !w?.to ? 1.06 : 1) * (picked ? 1 + 0.5 * f : 1));
  });
  return (
    <group position={slot.position}>
      <sprite
        ref={spr}
        scale={slot.scale}
        onClick={(e) => {
          if (!interactive || ctx?.dragging.current) return;
          e.stopPropagation();
          onPick(id);
        }}
        onPointerOver={(e) => {
          if (!interactive || ctx?.dragging.current) return;
          e.stopPropagation();
          setHover(true);
          ctx?.setHoverId('__sys_' + id);
          document.body.style.cursor = 'pointer';
        }}
        onPointerOut={() => {
          setHover(false);
          ctx?.setHoverId(null);
          document.body.style.cursor = '';
        }}
      >
        <spriteMaterial
          ref={mat}
          map={tex}
          rotation={slot.tilt}
          transparent
          depthWrite={false}
          blending={THREE.AdditiveBlending}
          opacity={0.45}
        />
      </sprite>
      <Anchor id={'__sys_' + id} position={[0, -slot.scale * 0.32, 0]} />
    </group>
  );
}

/**
 * Backdrop that keeps its place relative to the camera's heading: a far galaxy and the other systems as small,
 * blurred holes behind the one in view. Click one to bring it into view.
 */
function Backdrop({ others, interactive, onPick }: { others: SystemId[]; interactive: boolean; onPick: (id: SystemId) => void }) {
  const ref = useRef<THREE.Group>(null);
  const galaxy = useMemo(() => galaxyTexture(), []);
  useFrame(({ camera }) => {
    if (ref.current) ref.current.rotation.y = Math.atan2(camera.position.x, camera.position.z);
  });
  return (
    <group ref={ref}>
      <sprite position={[-9, 7.5, -26]} scale={[11, 11, 1]}>
        <spriteMaterial map={galaxy} transparent depthWrite={false} blending={THREE.AdditiveBlending} opacity={0.45} />
      </sprite>
      {others.slice(0, SLOTS.length).map((id, i) => (
        <Satellite key={id} id={id} color={SYSTEMS[id].color} slot={SLOTS[i]} interactive={interactive} onPick={onPick} />
      ))}
    </group>
  );
}

/** A side system brought into view: its own hole on a pedestal and its three orbits, empty for now. */
function EmptySystem({ color }: { color: string }) {
  const tex = useMemo(() => satelliteTexture(color), [color]);
  return (
    <group>
      {(['now', 'run', 'idle'] as CosmicRing[]).map((ring) => (
        <OrbitTrack key={ring} ring={ring} dim />
      ))}
      <Pedestal color={color} R={HUB_R} speed={0.12} />
      <group position-y={0.2}>
        <mesh>
          <sphereGeometry args={[0.13, 32, 32]} />
          <meshBasicMaterial color="#000000" />
        </mesh>
        <sprite scale={1.5}>
          <spriteMaterial map={tex} transparent depthWrite={false} blending={THREE.AdditiveBlending} opacity={0.9} />
        </sprite>
        <pointLight intensity={6} distance={8} decay={1.6} color={color} />
      </group>
    </group>
  );
}

// ---- Scene -----------------------------------------------------------------------------------------------

function SystemDrift({ children }: { children: React.ReactNode }) {
  // The whole orrery turns very slowly so it feels alive without moving targets out from under the cursor.
  const ref = useRef<THREE.Group>(null);
  useFrame((_, dt) => {
    if (ref.current) ref.current.rotation.y += dt * 0.004;
  });
  return <group ref={ref}>{children}</group>;
}

export default function CosmicStage({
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
  const [reduced, setReduced] = useState(false);
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [hoverMoon, setHoverMoon] = useState<CosmicMoon | null>(null);
  // Ticks the "finished 3m ago" tags.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(t);
  }, []);
  // The goal that finished most recently gets a "new" tag: the one to look at first.
  const newestDone = useMemo(() => {
    let best: CosmicBody | null = null;
    for (const b of bodies) if (statusOf(b) === 'done' && b.doneAt && (!best || b.doneAt > (best.doneAt ?? 0))) best = b;
    return best?.id ?? null;
  }, [bodies]);
  const [system, setSystem] = useState<SystemId>('main');
  const others = useMemo(() => (Object.keys(SYSTEMS) as SystemId[]).filter((id) => id !== system), [system]);
  const warp = useRef<Warp>({ phase: 'idle', t: 0, to: null, from: [0, 0, 0] });
  const content = useRef<THREE.Group>(null);
  const cameraRef = useRef<THREE.Camera | null>(null);
  const [warping, setWarping] = useState(false);
  // Name shown in the top badge; kept through the fade-out when heading back to the main system.
  const lastSide = useRef<SystemId>('violet');
  if (system !== 'main') lastSide.current = system;
  const pickSystem = (id: SystemId) => {
    if (id === system || warp.current.phase !== 'idle') return;
    setHoverId(null);
    document.body.style.cursor = '';
    const slot = SLOTS[Math.max(0, others.indexOf(id))];
    warp.current = {
      phase: 'out',
      t: 0,
      to: id,
      from: cameraRef.current ? slotWorld(slot, cameraRef.current) : slot.position,
    };
    setWarping(true);
  };
  // Camera drag: hover is ignored while the user holds the view.
  const dragging = useRef(false);
  const anchors = useRef(new Map<string, THREE.Object3D>());
  const labelEls = useRef(new Map<string, HTMLDivElement>());
  useEffect(() => {
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)');
    setReduced(mq.matches);
    const on = () => setReduced(mq.matches);
    mq.addEventListener('change', on);
    return () => {
      mq.removeEventListener('change', on);
      document.body.style.cursor = '';
    };
  }, []);
  const ringsUsed = useMemo(() => new Set(bodies.map((b) => b.ring)), [bodies]);
  const sectorList = useMemo(() => sectorStats(sectors, bodies), [sectors, bodies]);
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

  return (
    <div
      className={`absolute inset-0 overflow-hidden isolate z-0 ${parked ? 'pointer-events-none' : ''}`}
      // Keep the 2D radar's pan / wheel handlers on the stage out of the 3D camera's way.
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <Canvas
        dpr={[1, 2]}
        camera={{ position: [0, 6.4, 5.6], fov: 42, near: 0.1, far: 200 }}
        gl={{ antialias: true, powerPreference: 'high-performance' }}
        onCreated={({ gl, camera }) => {
          gl.toneMapping = THREE.ACESFilmicToneMapping;
          gl.setClearColor('#02040A');
          cameraRef.current = camera;
        }}
      >
        <WarpCtx.Provider value={warp}>
        <LabelCtx.Provider value={labelCtx}>
          <Suspense fallback={null}>
            <Nebula />
            <Stars radius={45} depth={30} count={1100} factor={2.4} saturation={0.3} fade speed={reduced ? 0 : 0.4} />
            <Sparkles count={24} scale={[9, 2, 9]} size={1.4} speed={reduced ? 0 : 0.2} opacity={0.3} color="#93C5FD" />
            <Backdrop others={others} interactive={!parked && !warping} onPick={pickSystem} />
            <WarpRig
              warp={warp}
              content={content}
              reduced={reduced}
              onSwap={setSystem}
              onDone={() => setWarping(false)}
            />
            <OuterBelt reduced={reduced} />
            <ambientLight intensity={0.22} color="#93A5CF" />
            <directionalLight position={[-6, 4, -4]} intensity={0.25} color="#7DD3FC" />

            <group ref={content}>
            <SystemDrift>
              {system === 'main' ? (
                <>
                  {(['now', 'run', 'idle'] as CosmicRing[]).map((ring) => (
                    <OrbitTrack key={ring} ring={ring} dim={!ringsUsed.has(ring)} />
                  ))}
                  <BlackHole active={anyRunning} unsorted={unsortedCount} onClick={onSun} />
                  <SectorGrid sectors={sectorList} focus={focusSector} />
                  {bodies.map((b) => (
                    <GoalMarker
                      key={b.id}
                      body={b}
                      onSelect={onSelect}
                      onOpenSession={onOpenSession}
                      interactive={!parked && !warping}
                      dim={focusSector != null && focusSector.toLowerCase() !== b.sector.toLowerCase()}
                    />
                  ))}
                </>
              ) : (
                <EmptySystem key={system} color={SYSTEMS[system].color} />
              )}
              <Anchor id="__empty" position={[0, 0, RING_R.now - 0.45]} />
            </SystemDrift>
            </group>

            <OrbitControls
              enabled={!parked}
              enablePan={false}
              enableDamping
              // Firm damping + slow rotate/zoom: the view follows the hand closely and settles soon after
              // release instead of gliding far past where it was let go.
              dampingFactor={0.18}
              rotateSpeed={0.35}
              zoomSpeed={0.5}
              minDistance={3}
              maxDistance={11}
              minPolarAngle={0.15}
              maxPolarAngle={1.35}
              onStart={() => {
                dragging.current = true;
                setHoverId(null);
                document.body.style.cursor = 'grabbing';
              }}
              onEnd={() => {
                dragging.current = false;
                document.body.style.cursor = '';
              }}
              // No auto-spin: sectors keep their place on screen, so a glance always finds a project in the same spot.
              autoRotate={false}
              target={[0, 0, 0]}
            />

            <EffectComposer multisampling={0}>
              <Bloom mipmapBlur intensity={0.9} luminanceThreshold={0.55} luminanceSmoothing={0.2} radius={0.7} />
              <Vignette eskil={false} offset={0.25} darkness={0.75} />
            </EffectComposer>
            <Projector anchors={anchors} els={labelEls} />
          </Suspense>
        </LabelCtx.Provider>
        </WarpCtx.Provider>
      </Canvas>

      {/* Labels: plain DOM, moved every frame by <Projector/>; hidden while warping so they don't hang in the air */}
      <div
        className={`pointer-events-none absolute inset-0 z-10 transition-opacity ${
          warping ? 'opacity-0 duration-150' : 'opacity-100 duration-500'
        }`}
      >
        {others.map((id) => (
          <div key={id} ref={labelRef('__sys_' + id)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
            <div
              className={`whitespace-nowrap rounded-full border border-white/12 bg-black/50 px-2 py-[1px] font-mono text-[10px] tracking-wide text-white/80 backdrop-blur-sm transition-opacity ${
                hoverId === '__sys_' + id ? 'opacity-100' : 'opacity-0'
              }`}
            >
              {SYSTEMS[id].name}
            </div>
          </div>
        ))}
        {system === 'main' && unsortedCount > 0 && (
          <div ref={labelRef('__sun')} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
            <div className="whitespace-nowrap rounded-full border border-amber-200/30 bg-black/55 px-2 py-0.5 font-mono text-[10px] uppercase tracking-widest text-amber-100/85 backdrop-blur-sm">
              {unsortedCount} unsorted
            </div>
          </div>
        )}
        {(system !== 'main' || bodies.length === 0) && (
          <div key={system} ref={labelRef('__empty')} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
            <div className="font-mono text-[10px] uppercase tracking-widest text-slate-300/50">
              {system === 'main' ? 'No open goals' : 'Empty for now'}
            </div>
          </div>
        )}
        {/* Sector plates: the only always-on text. Name + what needs a glance (working / needs you / done). */}
        {system === 'main' &&
          sectorList.map((sec) => {
            const on = focusSector == null || focusSector.toLowerCase() === sec.name.toLowerCase();
            const quiet = sec.goals === 0;
            return (
              <div key={sec.name} ref={labelRef('__sec_' + sec.name)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
                <button
                  type="button"
                  tabIndex={-1}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSector?.(sec.name);
                  }}
                  title={focusSector?.toLowerCase() === sec.name.toLowerCase() ? 'Show every sector' : `Only ${sec.name}`}
                  className={`${
                    parked ? 'pointer-events-none' : 'pointer-events-auto cursor-pointer hover:bg-black/75'
                  } -translate-y-1/2 flex items-center gap-2 whitespace-nowrap border-l-2 bg-black/55 py-[3px] pl-2 pr-2.5 font-mono text-[10px] uppercase tracking-[0.18em] backdrop-blur-sm transition-opacity ${
                    sec.needs > 0
                      ? 'border-amber-300 text-amber-50'
                      : sec.working > 0
                        ? 'border-sky-400 text-sky-50'
                        : sec.done > 0
                          ? 'border-emerald-400 text-emerald-50'
                          : 'border-white/20 text-white/55'
                  } ${on ? (quiet ? 'opacity-60' : 'opacity-100') : 'opacity-30'}`}
                >
                  <span className="max-w-[140px] truncate">{sec.name}</span>
                  {sec.working > 0 && (
                    <span className="flex items-center gap-1 tracking-normal text-sky-300">
                      <span className="h-1.5 w-1.5 rounded-full bg-sky-400 animate-pulse motion-reduce:animate-none" />
                      {sec.working}
                    </span>
                  )}
                  {sec.needs > 0 && (
                    <span className="flex items-center gap-1 tracking-normal text-amber-300">
                      <span className="h-1.5 w-1.5 rotate-45 bg-amber-300" />
                      {sec.needs}
                    </span>
                  )}
                  {sec.done > 0 && (
                    <span className="flex items-center gap-1 tracking-normal text-emerald-300">
                      <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                      {sec.done}
                    </span>
                  )}
                  {sec.working + sec.needs + sec.done === 0 && (
                    <span className="tracking-normal text-white/40">{quiet ? '—' : sec.goals}</span>
                  )}
                </button>
              </div>
            );
          })}
        {/* Per goal: the full card on hover; otherwise a small always-on tag for goals that want a glance
            (working, needs you, finished and unseen), so nobody has to hover each marker to find what just ended. */}
        {system === 'main' &&
          bodies.map((b) => {
            const status = statusOf(b);
            const dim = focusSector != null && focusSector.toLowerCase() !== b.sector.toLowerCase();
            if (b.id === hoverId) {
              const moon = hoverMoon && b.moons.some((m) => m.id === hoverMoon.id) ? hoverMoon : null;
              return (
                <div key={b.id} ref={labelRef(b.id)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
                  <div className="mt-4 flex max-w-[280px] flex-col gap-0.5 rounded-md border border-white/15 bg-black/80 px-2.5 py-1.5 backdrop-blur-sm">
                    <span className="truncate text-[11.5px] font-medium text-white">{b.title}</span>
                    <span className="flex items-center gap-2 font-mono text-[9.5px] uppercase tracking-wider text-white/55">
                      <span className="truncate">{b.sector}</span>
                      {b.running && <span className="text-sky-300">working</span>}
                      {b.ring === 'now' && <span className="text-amber-300">needs you</span>}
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
            if (status === 'open' || status === 'error' || dim) return null;
            const isNew = b.id === newestDone;
            const tone =
              status === 'done'
                ? isNew
                  ? 'border-emerald-300/70 bg-emerald-950/80 text-emerald-50 shadow-[0_0_14px_rgba(52,211,153,0.45)]'
                  : 'border-emerald-400/35 bg-black/65 text-emerald-100/90'
                : status === 'now'
                  ? 'border-amber-300/45 bg-black/65 text-amber-50'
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
                  } mt-3 flex max-w-[190px] items-center gap-1.5 whitespace-nowrap rounded-full border px-2 py-[1px] text-[10px] backdrop-blur-sm ${tone}`}
                >
                  {status === 'done' ? (
                    <span className="font-mono text-emerald-300">✓</span>
                  ) : status === 'now' ? (
                    <span className="h-1.5 w-1.5 shrink-0 rotate-45 bg-amber-300" />
                  ) : (
                    <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-sky-400 animate-pulse motion-reduce:animate-none" />
                  )}
                  <span className="truncate">{b.title}</span>
                  <span className="shrink-0 font-mono text-[9px] uppercase tracking-wider opacity-70">
                    {status === 'done' ? (b.doneAt ? ago(b.doneAt, now) : 'done') : status === 'now' ? 'you' : 'working'}
                  </span>
                  {isNew && (
                    <span className="shrink-0 rounded-sm bg-emerald-400 px-1 font-mono text-[8.5px] font-bold uppercase text-emerald-950">new</span>
                  )}
                </button>
              </div>
            );
          })}
      </div>

      {/* Cockpit canopy: corner brackets, edge scales and faint scanlines frame the view like a viewport. */}
      <div aria-hidden="true" className="pointer-events-none absolute inset-0">
        <div className="absolute inset-0 opacity-[0.05] [background:repeating-linear-gradient(0deg,rgba(255,255,255,0.6)_0px,rgba(255,255,255,0.6)_1px,transparent_1px,transparent_3px)]" />
        <div className="absolute inset-0 shadow-[inset_0_0_120px_40px_rgba(1,3,8,0.85)]" />
        {(['left-3 top-3 border-l border-t', 'right-3 top-3 border-r border-t', 'left-3 bottom-3 border-l border-b', 'right-3 bottom-3 border-r border-b'] as const).map((c) => (
          <div key={c} className={`absolute h-7 w-7 border-sky-300/35 ${c}`} />
        ))}
        <div className="absolute left-1.5 top-1/2 h-[46%] w-2 -translate-y-1/2 opacity-40 [background:repeating-linear-gradient(180deg,rgba(125,211,252,0.7)_0px,rgba(125,211,252,0.7)_1px,transparent_1px,transparent_14px)]" />
        <div className="absolute right-1.5 top-1/2 h-[46%] w-2 -translate-y-1/2 opacity-40 [background:repeating-linear-gradient(180deg,rgba(125,211,252,0.7)_0px,rgba(125,211,252,0.7)_1px,transparent_1px,transparent_14px)]" />
        <div className="absolute bottom-1.5 left-1/2 h-2 w-[40%] -translate-x-1/2 opacity-30 [background:repeating-linear-gradient(90deg,rgba(125,211,252,0.7)_0px,rgba(125,211,252,0.7)_1px,transparent_1px,transparent_18px)]" />
      </div>

      <div
        className={`absolute left-1/2 top-4 flex -translate-x-1/2 items-center gap-2 transition-all duration-500 ${
          system !== 'main' && !warping ? 'translate-y-0 opacity-100' : 'pointer-events-none -translate-y-2 opacity-0'
        }`}
        aria-hidden={system === 'main'}
      >
          <button
            type="button"
            tabIndex={system === 'main' ? -1 : 0}
            onClick={() => pickSystem('main')}
            className="rounded-full border border-white/15 bg-black/55 px-3 py-1 font-mono text-[11px] text-white/80 backdrop-blur-sm transition-colors hover:border-white/35 hover:text-white"
          >
            ← Back to {SYSTEMS.main.name}
          </button>
          <span
            className="rounded-full border px-3 py-1 font-mono text-[11px] uppercase tracking-widest backdrop-blur-sm"
            style={{
              borderColor: SYSTEMS[lastSide.current].color + '66',
              color: SYSTEMS[lastSide.current].color,
              background: 'rgba(0,0,0,0.45)',
            }}
          >
            {SYSTEMS[lastSide.current].name}
          </span>
      </div>
    </div>
  );
}
