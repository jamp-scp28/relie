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
import { OrbitControls, Sparkles, Stars, Trail } from '@react-three/drei';
import { Bloom, EffectComposer, Vignette } from '@react-three/postprocessing';
import * as THREE from 'three';

export type CosmicRing = 'now' | 'run' | 'idle';

export type CosmicMoon = {
  id: string;
  title: string;
  running: boolean;
  error: boolean;
  unseen: boolean;
};

export type CosmicBody = {
  id: string;
  /** Short label under the planet (project name, or the title). */
  label: string;
  /** Full title, shown on hover. */
  title: string;
  ring: CosmicRing;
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
};

type Props = {
  bodies: CosmicBody[];
  unsortedCount: number;
  anyRunning: boolean;
  /** A card is open beside the rings: stop interaction and let clicks fall through. */
  parked?: boolean;
  onSelect: (id: string) => void;
  onSun: () => void;
};

const RING_R: Record<CosmicRing, number> = { now: 1.48, run: 2.48, idle: 3.48 };
const RING_COLOR: Record<CosmicRing, string> = { now: '#FBBF24', run: '#38BDF8', idle: '#818CF8' };
const RUN_BLUE = '#38BDF8';
const DONE_GREEN = '#34D399';
const URGENT_ORANGE = '#FB923C';

function hash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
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

// ---- Planet surfaces (procedural canvas textures, cached per look) ---------------------------------

type PlanetLook = 'terrestrial' | 'gas' | 'ice' | 'lava';
const PALETTES: Record<PlanetLook, string[][]> = {
  terrestrial: [
    ['#0B3D91', '#1E6FD9', '#2BA84A', '#C9B37E', '#F8FAFC'],
    ['#0E4C5C', '#1595A8', '#3F8F4F', '#A3B18A', '#E2E8F0'],
  ],
  gas: [
    ['#F5D0A9', '#E9A86F', '#C97B4A', '#F7E3C3', '#B5654A'],
    ['#C4B5FD', '#A78BFA', '#F0ABFC', '#E9D5FF', '#7C3AED'],
    ['#A5F3FC', '#67E8F9', '#BAE6FD', '#E0F2FE', '#0891B2'],
  ],
  ice: [
    ['#E0F2FE', '#BAE6FD', '#93C5FD', '#F8FAFC', '#C7D2FE'],
    ['#E2E8F0', '#CBD5E1', '#A5B4FC', '#F1F5F9', '#94A3B8'],
  ],
  lava: [['#1C1917', '#7C2D12', '#EA580C', '#FDBA74', '#292524']],
};

const textureCache = new Map<string, THREE.CanvasTexture>();

function planetTexture(look: PlanetLook, variant: number): THREE.CanvasTexture {
  const key = `${look}:${variant}`;
  const hit = textureCache.get(key);
  if (hit) return hit;
  const pal = PALETTES[look][variant % PALETTES[look].length];
  const W = 256;
  const H = 128;
  const c = document.createElement('canvas');
  c.width = W;
  c.height = H;
  const g = c.getContext('2d')!;
  const r = rng(hash(key));
  if (look === 'gas') {
    // Horizontal bands with soft wobble.
    for (let y = 0; y < H; y++) {
      const band = Math.floor((y / H) * 9 + Math.sin(y * 0.21) * 0.8);
      g.fillStyle = pal[Math.abs(band) % pal.length];
      g.fillRect(0, y, W, 1);
    }
    g.globalAlpha = 0.18;
    for (let i = 0; i < 140; i++) {
      g.fillStyle = pal[Math.floor(r() * pal.length)];
      g.beginPath();
      g.ellipse(r() * W, r() * H, 6 + r() * 26, 1 + r() * 3, 0, 0, Math.PI * 2);
      g.fill();
    }
  } else {
    g.fillStyle = pal[0];
    g.fillRect(0, 0, W, H);
    const blobs = look === 'ice' ? 60 : 90;
    for (let i = 0; i < blobs; i++) {
      g.globalAlpha = look === 'lava' ? 0.5 + r() * 0.5 : 0.35 + r() * 0.5;
      g.fillStyle = pal[1 + Math.floor(r() * (pal.length - 1))];
      g.beginPath();
      g.ellipse(r() * W, H * 0.12 + r() * H * 0.76, 4 + r() * 22, 3 + r() * 12, r() * Math.PI, 0, Math.PI * 2);
      g.fill();
    }
    if (look !== 'lava') {
      // Polar caps.
      g.globalAlpha = 0.85;
      g.fillStyle = '#F8FAFC';
      g.fillRect(0, 0, W, 7);
      g.fillRect(0, H - 7, W, 7);
    }
  }
  g.globalAlpha = 1;
  const tex = new THREE.CanvasTexture(c);
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.wrapS = THREE.RepeatWrapping;
  textureCache.set(key, tex);
  return tex;
}

function lookFor(body: CosmicBody): { look: PlanetLook; variant: number; ringed: boolean } {
  const h = hash(body.id);
  if (body.ring === 'idle') return { look: 'ice', variant: h % 2, ringed: h % 5 === 0 };
  if (body.ring === 'now' && body.color.toLowerCase().startsWith('#f8') === false && h % 7 === 0)
    return { look: 'lava', variant: 0, ringed: false };
  if (body.moons.length >= 3 || h % 3 === 0) return { look: 'gas', variant: h % 3, ringed: true };
  return { look: 'terrestrial', variant: h % 2, ringed: false };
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
      el.style.zIndex = String(Math.round((1 - v.z) * 10000));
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
    <group
      onClick={(e) => {
        e.stopPropagation();
        onClick();
      }}
      onPointerOver={(e) => {
        e.stopPropagation();
        setHover(true);
        document.body.style.cursor = unsorted > 0 ? 'pointer' : '';
      }}
      onPointerOut={() => {
        setHover(false);
        document.body.style.cursor = '';
      }}
    >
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

// ---- Planet + moons --------------------------------------------------------------------------------------

function Ripple({ color, period = 2.4, max = 2.4, delay = 0 }: { color: string; period?: number; max?: number; delay?: number }) {
  const ref = useRef<THREE.Mesh>(null);
  const mat = useRef<THREE.MeshBasicMaterial>(null);
  useFrame(({ clock }) => {
    const p = ((clock.elapsedTime + delay) % period) / period;
    if (ref.current) ref.current.scale.setScalar(1 + p * (max - 1));
    if (mat.current) mat.current.opacity = 0.75 * (1 - p);
  });
  return (
    <mesh ref={ref} rotation-x={-Math.PI / 2}>
      <ringGeometry args={[0.1, 0.112, 64]} />
      <meshBasicMaterial
        ref={mat}
        color={new THREE.Color(color).multiplyScalar(2)}
        transparent
        depthWrite={false}
        toneMapped={false}
        side={THREE.DoubleSide}
      />
    </mesh>
  );
}

function Beam({ color, height }: { color: string; height: number }) {
  const mat = useRef<THREE.MeshBasicMaterial>(null);
  useFrame(({ clock }) => {
    if (mat.current) mat.current.opacity = 0.14 + Math.sin(clock.elapsedTime * 2.4) * 0.05;
  });
  return (
    <mesh position-y={height / 2}>
      <cylinderGeometry args={[0.03, 0.2, height, 32, 1, true]} />
      <meshBasicMaterial
        ref={mat}
        color={color}
        transparent
        depthWrite={false}
        blending={THREE.AdditiveBlending}
        side={THREE.DoubleSide}
      />
    </mesh>
  );
}

function Moon({ moon, index, count, orbitR }: { moon: CosmicMoon; index: number; count: number; orbitR: number }) {
  const ref = useRef<THREE.Mesh>(null);
  const seed = useMemo(() => hash(moon.id), [moon.id]);
  const tilt = ((seed % 40) - 20) * (Math.PI / 180);
  const speed = moon.running ? 1.4 : 0.35;
  const phase = (index / Math.max(1, count)) * Math.PI * 2;
  useFrame(({ clock }) => {
    const a = phase + clock.elapsedTime * speed;
    if (ref.current) {
      ref.current.position.set(Math.cos(a) * orbitR, Math.sin(a) * orbitR * Math.sin(tilt), Math.sin(a) * orbitR * Math.cos(tilt));
    }
  });
  const color = moon.running ? RUN_BLUE : moon.error ? '#F87171' : moon.unseen ? DONE_GREEN : '#CBD5E1';
  const body = (
    <mesh ref={ref}>
      <sphereGeometry args={[moon.running ? 0.045 : 0.035, 20, 20]} />
      {moon.running || moon.unseen || moon.error ? (
        <meshBasicMaterial color={new THREE.Color(color).multiplyScalar(2.4)} toneMapped={false} />
      ) : (
        <meshStandardMaterial color={color} roughness={0.9} />
      )}
    </mesh>
  );
  if (!moon.running) return body;
  return (
    <Trail width={0.35} length={5} color={new THREE.Color(RUN_BLUE)} attenuation={(w) => w * w} decay={1.5}>
      {body}
    </Trail>
  );
}

function planetSize(ring: CosmicRing): number {
  return ring === 'now' ? 0.12 : ring === 'run' ? 0.11 : 0.085;
}

/**
 * Same angles as the 2D radar, but on one track per orbit and pushed apart until neighbours no longer touch
 * (the flat radar staggers crowded sectors radially; in 3D that stacks planets on top of each other).
 */
function spreadLayout(bodies: CosmicBody[]): Map<string, { x: number; z: number }> {
  const out = new Map<string, { x: number; z: number }>();
  for (const ring of ['now', 'run', 'idle'] as CosmicRing[]) {
    const list = bodies
      .filter((b) => b.ring === ring)
      .map((b) => ({ id: b.id, a: (b.angle * Math.PI) / 180 }))
      .sort((p, q) => p.a - q.a);
    const R = RING_R[ring];
    const n = list.length;
    if (n === 0) continue;
    // Wanted gap: planet + label room, capped so everything still fits around the circle.
    const gap = Math.min((Math.PI * 2) / n, (planetSize(ring) * 2 + 0.34) / R);
    for (let it = 0; it < 60 && n > 1; it++) {
      let moved = false;
      for (let i = 0; i < n; i++) {
        const p = list[i];
        const q = list[(i + 1) % n];
        let d = q.a - p.a;
        if (i === n - 1) d += Math.PI * 2;
        if (d < gap - 1e-4) {
          const push = (gap - d) / 2;
          p.a -= push;
          q.a += push;
          moved = true;
        }
      }
      if (!moved) break;
    }
    for (const p of list) out.set(p.id, { x: Math.cos(p.a) * R, z: Math.sin(p.a) * R });
  }
  return out;
}

function Planet({
  body,
  x,
  z,
  onSelect,
  interactive,
}: {
  body: CosmicBody;
  x: number;
  z: number;
  onSelect: (id: string) => void;
  interactive: boolean;
}) {
  const spin = useRef<THREE.Mesh>(null);
  const ctx = useContext(LabelCtx);
  const hover = ctx?.hoverId === body.id;
  const setHover = (on: boolean) => ctx?.setHoverId(on ? body.id : null);
  const { look, variant, ringed } = useMemo(() => lookFor(body), [body]);
  const tex = useMemo(() => planetTexture(look, variant), [look, variant]);
  const size = planetSize(body.ring);
  const axialTilt = useMemo(() => (((hash(body.id) >> 4) % 50) - 25) * (Math.PI / 180), [body.id]);
  useFrame((_, dt) => {
    if (spin.current) spin.current.rotation.y += dt * (body.running ? 0.6 : 0.18);
  });
  const lift = 0.16;
  const atmosphere = body.running ? RUN_BLUE : body.ring === 'now' ? URGENT_ORANGE : body.color;

  return (
    <group position={[x, 0, z]}>
      {body.ring === 'now' && (
        <>
          <Ripple color={URGENT_ORANGE} />
          <Ripple color={URGENT_ORANGE} delay={1.2} />
        </>
      )}
      {body.running && (
        <>
          <Ripple color={RUN_BLUE} period={1.8} max={2.6} />
          <Beam color={RUN_BLUE} height={1.6} />
        </>
      )}
      {body.unseen > 0 && <Ripple color={DONE_GREEN} period={1.6} max={2.2} delay={0.4} />}

      <group position-y={lift + size}>
        <group rotation-z={axialTilt}>
          <mesh
            ref={spin}
            onClick={(e: ThreeEvent<MouseEvent>) => {
              if (!interactive) return;
              e.stopPropagation();
              onSelect(body.id);
            }}
            onPointerOver={(e) => {
              if (!interactive || ctx?.dragging.current) return;
              e.stopPropagation();
              setHover(true);
              document.body.style.cursor = 'pointer';
            }}
            onPointerOut={() => {
              setHover(false);
              document.body.style.cursor = '';
            }}
            scale={hover || body.locked ? 1.18 : 1}
          >
            <sphereGeometry args={[size, 48, 48]} />
            <meshStandardMaterial
              map={tex}
              roughness={look === 'ice' ? 0.35 : 0.8}
              metalness={0.05}
              emissive={look === 'lava' ? '#EA580C' : '#000000'}
              emissiveIntensity={look === 'lava' ? 0.6 : 0}
            />
          </mesh>
          {/* Atmosphere rim */}
          <mesh scale={(hover || body.locked ? 1.18 : 1) * 1.14}>
            <sphereGeometry args={[size, 32, 32]} />
            <meshBasicMaterial
              color={atmosphere}
              transparent
              opacity={body.locked ? 0.3 : 0.14}
              side={THREE.BackSide}
              depthWrite={false}
              blending={THREE.AdditiveBlending}
            />
          </mesh>
          {ringed && (
            <mesh rotation-x={Math.PI / 2.3}>
              <ringGeometry args={[size * 1.35, size * 2.05, 64]} />
              <meshBasicMaterial color="#F5E6C8" transparent opacity={0.35} side={THREE.DoubleSide} depthWrite={false} />
            </mesh>
          )}
        </group>

        {body.locked && (
          <mesh rotation-x={-Math.PI / 2}>
            <ringGeometry args={[size * 1.7, size * 1.78, 64]} />
            <meshBasicMaterial color={new THREE.Color('#FFFFFF').multiplyScalar(2)} toneMapped={false} side={THREE.DoubleSide} />
          </mesh>
        )}

        {body.moons.map((m, i) => (
          <Moon key={m.id} moon={m} index={i} count={body.moons.length} orbitR={size * 1.9 + (i % 2) * 0.05} />
        ))}

        <Anchor id={body.id} position={[0, -size - 0.07, 0]} />
      </group>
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

export default function CosmicStage({ bodies, unsortedCount, anyRunning, parked = false, onSelect, onSun }: Props) {
  const [reduced, setReduced] = useState(false);
  const [hoverId, setHoverId] = useState<string | null>(null);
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
  // Camera drag: no auto-spin while the user holds it, and a short rest before it resumes.
  const dragging = useRef(false);
  const [userBusy, setUserBusy] = useState(false);
  const resumeTimer = useRef<number | null>(null);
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
      if (resumeTimer.current) window.clearTimeout(resumeTimer.current);
    };
  }, []);
  const ringsUsed = useMemo(() => new Set(bodies.map((b) => b.ring)), [bodies]);
  const layout = useMemo(() => spreadLayout(bodies), [bodies]);
  const labelCtx = useMemo<LabelCtxValue>(
    () => ({
      register: (id, obj) => {
        if (obj) anchors.current.set(id, obj);
        else anchors.current.delete(id);
      },
      hoverId,
      setHoverId,
      dragging,
    }),
    [hoverId]
  );
  const labelRef = (id: string) => (el: HTMLDivElement | null) => {
    if (el) labelEls.current.set(id, el);
    else labelEls.current.delete(id);
  };

  return (
    <div
      className={`absolute inset-0 overflow-hidden ${parked ? 'pointer-events-none' : ''}`}
      // Keep the 2D radar's pan / wheel handlers on the stage out of the 3D camera's way.
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <Canvas
        dpr={[1, 2]}
        camera={{ position: [0, 4.4, 6.2], fov: 42, near: 0.1, far: 200 }}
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
                  {bodies.map((b) => {
                    const at = layout.get(b.id) ?? { x: 0, z: 0 };
                    return <Planet key={b.id} body={b} x={at.x} z={at.z} onSelect={onSelect} interactive={!parked && !warping} />;
                  })}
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
                if (resumeTimer.current) window.clearTimeout(resumeTimer.current);
                setUserBusy(true);
                setHoverId(null);
                document.body.style.cursor = 'grabbing';
              }}
              onEnd={() => {
                dragging.current = false;
                document.body.style.cursor = '';
                resumeTimer.current = window.setTimeout(() => setUserBusy(false), 4000);
              }}
              autoRotate={!reduced && !parked && !userBusy && !warping && hoverId == null}
              autoRotateSpeed={0.12}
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
        className={`pointer-events-none absolute inset-0 transition-opacity ${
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
        {system === 'main' && bodies.map((b) => {
          const hover = hoverId === b.id;
          const shown = b.label.length > 26 ? `${b.label.slice(0, 25)}…` : b.label;
          return (
            <div key={b.id} ref={labelRef(b.id)} className="absolute left-0 top-0" style={{ visibility: 'hidden' }}>
              <div className="flex flex-col items-center gap-0.5 whitespace-nowrap">
                <div
                  className={`flex items-center gap-1 rounded-full border px-2 py-[1px] font-mono text-[10px] tracking-wide backdrop-blur-sm transition-colors ${
                    b.locked || hover ? 'border-white/45 bg-black/70 text-white' : 'border-white/12 bg-black/45 text-white/75'
                  }`}
                >
                  {b.queueRank != null && b.ring === 'now' && (
                    <span className="text-[9px] font-bold text-orange-300">{b.queueRank}</span>
                  )}
                  {b.running && <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-sky-400" />}
                  {b.unseen > 0 && (
                    <span className="rounded-full bg-emerald-400 px-1 text-[9px] font-bold text-black">{b.unseen}</span>
                  )}
                  <span>{shown}</span>
                </div>
                {hover && b.title !== b.label && (
                  <div className="max-w-[260px] truncate rounded-md bg-black/75 px-2 py-0.5 text-[10px] text-white/85">
                    {b.title}
                  </div>
                )}
              </div>
            </div>
          );
        })}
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
