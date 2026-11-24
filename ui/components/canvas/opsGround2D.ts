/**
 * The 2D radar's ground, drawn on canvases instead of SVG (the flat twin of OpsStage's ground shader).
 *
 * Same idea as the 3D table: a land/coast map from 5-octave value noise, a tactical grid in three steps, circuit
 * sparkles on land while agents work, a radial fade into space, and a slow wave expanding from the map center.
 *
 * Why canvas: the old ground was three nested SVG patterns inside the same SVG as the animated markers, so every
 * ripple, sweep or pulse frame re-rasterized the whole grid. Here the static ground is baked once (noise field,
 * land raster, coast lines and dots as world-space Path2D tiles) and painted onto its own canvas only when the
 * camera moves; the wave lives on a second, low-resolution canvas that animates alone and only while it shows.
 */

export type GroundView = { x0: number; y0: number; vw: number; vh: number; W: number; H: number };

type Tile = { x0: number; y0: number; x1: number; y1: number; coast: Path2D; dots: Path2D; hasDots: boolean };
export type Ground = { radius: number; L: number; N: number; land: HTMLCanvasElement; tiles: Tile[] };

// ---- noise (value noise on an integer hash; same shape as the 3D shader's, not bit-identical) ----------------

function hash2(x: number, y: number): number {
  let h = (Math.imul(x | 0, 374761393) + Math.imul(y | 0, 668265263)) | 0;
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  h ^= h >>> 16;
  return (h >>> 0) / 4294967296;
}

function noise(px: number, py: number): number {
  const ix = Math.floor(px);
  const iy = Math.floor(py);
  let fx = px - ix;
  let fy = py - iy;
  fx = fx * fx * (3 - 2 * fx);
  fy = fy * fy * (3 - 2 * fy);
  const a = hash2(ix, iy);
  const b = hash2(ix + 1, iy);
  const c = hash2(ix, iy + 1);
  const d = hash2(ix + 1, iy + 1);
  return a + (b - a) * fx + (c - a) * fy + (a - b - c + d) * fx * fy;
}

function fbm(px: number, py: number): number {
  let v = 0;
  let a = 0.5;
  for (let i = 0; i < 5; i++) {
    v += a * noise(px, py);
    px *= 2.03;
    py *= 2.03;
    a *= 0.5;
  }
  return v;
}

const smooth = (e0: number, e1: number, x: number) => {
  const t = Math.min(1, Math.max(0, (x - e0) / (e1 - e0)));
  return t * t * (3 - 2 * t);
};

/** Distance where the ground starts fading into space (same as the 3D shader). */
export const GROUND_FADE_START = 14;
const STEP = 0.15; // noise field sample spacing (world units)
const TILE = 4; // culling tile size (world units)
const COAST = 0.53;
const DOT_CELLS = 7; // circuit cells per world unit
const DOT_R = 0.017;

const cache = new Map<number, Ground>();

/** Bakes (once per radius) the land raster, coast lines and circuit dots. ~30 ms on a laptop. */
export function buildGround(radius: number): Ground {
  const hit = cache.get(radius);
  if (hit) return hit;
  const L = radius;
  const N = Math.ceil((2 * L) / STEP) + 1;
  const field = new Float32Array(N * N);
  for (let j = 0; j < N; j++) {
    const wy = -L + j * STEP;
    for (let i = 0; i < N; i++) {
      const wx = -L + i * STEP;
      field[j * N + i] = fbm(wx * 0.28 + 3.1, wy * 0.28 + 3.1);
    }
  }

  // Land raster: one pixel per sample, drawn smoothed (the mask is soft in 3D too; the coast line stays crisp).
  const land = document.createElement('canvas');
  land.width = N;
  land.height = N;
  const lctx = land.getContext('2d');
  if (lctx) {
    const img = lctx.createImageData(N, N);
    const px = img.data;
    for (let k = 0; k < N * N; k++) {
      const m = smooth(0.5, 0.56, field[k]);
      const o = k * 4;
      px[o] = 11;
      px[o + 1] = 36;
      px[o + 2] = 64;
      px[o + 3] = Math.round(m * 165);
    }
    lctx.putImageData(img, 0, 0);
  }

  const nt = Math.ceil((2 * L) / TILE);
  const tiles: Tile[] = [];
  for (let ty = 0; ty < nt; ty++) {
    for (let tx = 0; tx < nt; tx++) {
      const x0 = -L + tx * TILE;
      const y0 = -L + ty * TILE;
      tiles.push({ x0, y0, x1: x0 + TILE, y1: y0 + TILE, coast: new Path2D(), dots: new Path2D(), hasDots: false });
    }
  }
  const tileAt = (wx: number, wy: number) => {
    const tx = Math.min(nt - 1, Math.max(0, Math.floor((wx + L) / TILE)));
    const ty = Math.min(nt - 1, Math.max(0, Math.floor((wy + L) / TILE)));
    return tiles[ty * nt + tx];
  };

  // Coast: marching squares on the field at the 3D shader's coast level, interpolated along cell edges.
  for (let j = 0; j < N - 1; j++) {
    for (let i = 0; i < N - 1; i++) {
      const a = field[j * N + i];
      const b = field[j * N + i + 1];
      const c = field[(j + 1) * N + i + 1];
      const d = field[(j + 1) * N + i];
      const idx = (a > COAST ? 8 : 0) | (b > COAST ? 4 : 0) | (c > COAST ? 2 : 0) | (d > COAST ? 1 : 0);
      if (idx === 0 || idx === 15) continue;
      const x = -L + i * STEP;
      const y = -L + j * STEP;
      const top = (): [number, number] => [x + ((COAST - a) / (b - a)) * STEP, y];
      const right = (): [number, number] => [x + STEP, y + ((COAST - b) / (c - b)) * STEP];
      const bottom = (): [number, number] => [x + ((COAST - d) / (c - d)) * STEP, y + STEP];
      const left = (): [number, number] => [x, y + ((COAST - a) / (d - a)) * STEP];
      const segs: [number, number][][] = [];
      switch (idx) {
        case 1: case 14: segs.push([left(), bottom()]); break;
        case 2: case 13: segs.push([bottom(), right()]); break;
        case 3: case 12: segs.push([left(), right()]); break;
        case 4: case 11: segs.push([top(), right()]); break;
        case 5: segs.push([left(), top()], [bottom(), right()]); break;
        case 6: case 9: segs.push([top(), bottom()]); break;
        case 7: case 8: segs.push([left(), top()]); break;
        case 10: segs.push([top(), right()], [left(), bottom()]); break;
      }
      const t = tileAt(x + STEP / 2, y + STEP / 2);
      for (const [p, q] of segs) {
        t.coast.moveTo(p[0], p[1]);
        t.coast.lineTo(q[0], q[1]);
      }
    }
  }

  // Circuit sparkles: a few lit cells on land, as in the shader (only out to where the fade leaves anything).
  const DL = Math.min(L, GROUND_FADE_START + 6);
  const n = Math.floor(DL * DOT_CELLS);
  for (let cy = -n; cy < n; cy++) {
    for (let cx = -n; cx < n; cx++) {
      if (hash2(cx * 7 + 11, cy * 13 + 5) < 0.82) continue;
      const wx = (cx + 0.5) / DOT_CELLS;
      const wy = (cy + 0.5) / DOT_CELLS;
      const fi = Math.round((wx + L) / STEP);
      const fj = Math.round((wy + L) / STEP);
      if (fi < 0 || fj < 0 || fi >= N || fj >= N || field[fj * N + fi] < 0.535) continue;
      const t = tileAt(wx, wy);
      t.dots.moveTo(wx + DOT_R, wy);
      t.dots.arc(wx, wy, DOT_R, 0, Math.PI * 2);
      t.hasDots = true;
    }
  }

  const g: Ground = { radius, L, N, land, tiles };
  cache.set(radius, g);
  return g;
}

// ---- drawing ---------------------------------------------------------------------------------------------------

const GRID = [
  { step: 0.25, color: '27, 74, 110', alpha: 0.3, skip: 4 },
  { step: 1, color: '45, 106, 159', alpha: 0.4, skip: 5 },
  { step: 5, color: '62, 140, 203', alpha: 0.42, skip: 0 },
] as const;

/** Paints the static ground for one camera. Called only when the camera, size or activity changes. */
export function drawGround(ctx: CanvasRenderingContext2D, g: Ground, v: GroundView, dpr: number, active: boolean) {
  const cw = ctx.canvas.width;
  const ch = ctx.canvas.height;
  if (cw < 1 || ch < 1 || v.vw <= 0 || v.vh <= 0) return;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.globalCompositeOperation = 'source-over';
  ctx.clearRect(0, 0, cw, ch);
  const k = (v.W / v.vw) * dpr; // device px per world unit
  const ppu = v.W / v.vw; // css px per world unit
  const vx1 = v.x0 + v.vw;
  const vy1 = v.y0 + v.vh;

  // World space: base, land, coast, dots.
  ctx.setTransform(k, 0, 0, k, -v.x0 * k, -v.y0 * k);
  ctx.fillStyle = 'rgba(2, 6, 13, 0.78)';
  ctx.fillRect(v.x0, v.y0, v.vw, v.vh);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';
  ctx.drawImage(g.land, -g.L - STEP / 2, -g.L - STEP / 2, g.N * STEP, g.N * STEP);

  const visible = g.tiles.filter((t) => t.x1 >= v.x0 && t.x0 <= vx1 && t.y1 >= v.y0 && t.y0 <= vy1);
  ctx.lineWidth = (1.15 * dpr) / k;
  ctx.lineJoin = 'round';
  ctx.strokeStyle = `rgba(72, 168, 240, ${ppu > 30 ? 0.36 : 0.25})`;
  for (const t of visible) ctx.stroke(t.coast);
  if (active && ppu > 28) {
    ctx.fillStyle = `rgba(90, 175, 245, ${Math.min(0.55, (ppu - 28) / 60 + 0.2)})`;
    for (const t of visible) if (t.hasDots) ctx.fill(t.dots);
  }

  // Screen space: the grid, snapped to device pixels so hairlines stay crisp at every zoom.
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  const lw = Math.max(1, Math.round(dpr));
  const off = lw % 2 ? 0.5 : 0;
  ctx.lineWidth = lw;
  for (const lvl of GRID) {
    const gap = lvl.step * ppu;
    const a = lvl.alpha * Math.min(1, Math.max(0, (gap - 5) / 14));
    if (a <= 0.01) continue;
    ctx.beginPath();
    const i0 = Math.ceil(v.x0 / lvl.step);
    const i1 = Math.floor(vx1 / lvl.step);
    for (let i = i0; i <= i1; i++) {
      if (lvl.skip && i % lvl.skip === 0) continue; // the coarser level (always drawn when this one is) has it
      const sx = Math.round((i * lvl.step - v.x0) * k) + off;
      ctx.moveTo(sx, 0);
      ctx.lineTo(sx, ch);
    }
    const j0 = Math.ceil(v.y0 / lvl.step);
    const j1 = Math.floor(vy1 / lvl.step);
    for (let j = j0; j <= j1; j++) {
      if (lvl.skip && j % lvl.skip === 0) continue;
      const sy = Math.round((j * lvl.step - v.y0) * k) + off;
      ctx.moveTo(0, sy);
      ctx.lineTo(cw, sy);
    }
    ctx.strokeStyle = `rgba(${lvl.color}, ${a.toFixed(3)})`;
    ctx.stroke();
  }

  // Radial fade into space (smoothstep from GROUND_FADE_START to the radius, like the shader).
  ctx.setTransform(k, 0, 0, k, -v.x0 * k, -v.y0 * k);
  ctx.globalCompositeOperation = 'destination-in';
  const r0 = Math.min(GROUND_FADE_START, g.radius * 0.6);
  const grad = ctx.createRadialGradient(0, 0, r0, 0, 0, g.radius);
  for (const s of [0, 0.25, 0.5, 0.75, 1]) grad.addColorStop(s, `rgba(0,0,0,${(1 - smooth(0, 1, s)).toFixed(3)})`);
  ctx.fillStyle = grad;
  ctx.fillRect(v.x0, v.y0, v.vw, v.vh);
  ctx.globalCompositeOperation = 'source-over';
}

/** Seconds for the wave to cross the ground once (3D: fract(t * 0.05)). */
export const WAVE_PERIOD = 20;
const WAVE_HALF = 2.6; // half-width of the soft band (world units)

/** Radius of the wave at time t (seconds), out to 85% of the ground like the shader. */
export function waveRadius(t: number, radius: number): number {
  return ((t / WAVE_PERIOD) % 1) * radius * 0.85;
}

/** Whether the wave band at radius r crosses the visible rectangle at all. */
export function waveVisible(r: number, v: GroundView): boolean {
  const nx = Math.max(v.x0, Math.min(0, v.x0 + v.vw));
  const ny = Math.max(v.y0, Math.min(0, v.y0 + v.vh));
  const near = Math.hypot(nx, ny);
  const far = Math.max(Math.hypot(v.x0, v.y0), Math.hypot(v.x0 + v.vw, v.y0), Math.hypot(v.x0, v.y0 + v.vh), Math.hypot(v.x0 + v.vw, v.y0 + v.vh));
  return r + WAVE_HALF >= near && r - WAVE_HALF <= far;
}

/** Paints the expanding wave: a soft trailing band with a brighter leading edge. Returns false if nothing drew
 *  (the canvas is cleared either way). `scale` is canvas px per css px. */
export function drawWave(ctx: CanvasRenderingContext2D, v: GroundView, scale: number, r: number, radius: number, strength: number) {
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  const a = strength * (1 - smooth(GROUND_FADE_START * 0.8, radius * 0.85, r)) * smooth(0, 1.2, r);
  if (a <= 0.004 || !waveVisible(r, v)) return false;
  const k = (v.W / v.vw) * scale;
  ctx.setTransform(k, 0, 0, k, -v.x0 * k, -v.y0 * k);
  const inner = Math.max(0, r - WAVE_HALF);
  const outer = r + WAVE_HALF * 0.35;
  const grad = ctx.createRadialGradient(0, 0, inner, 0, 0, outer);
  const span = outer - inner;
  const at = (x: number) => Math.min(1, Math.max(0, (x - inner) / span));
  grad.addColorStop(0, 'rgba(46, 123, 191, 0)');
  grad.addColorStop(at(r - WAVE_HALF * 0.55), `rgba(46, 123, 191, ${(0.05 * a).toFixed(3)})`);
  grad.addColorStop(at(r - 0.12), `rgba(70, 160, 230, ${(0.2 * a).toFixed(3)})`);
  grad.addColorStop(at(r), `rgba(150, 210, 255, ${(0.34 * a).toFixed(3)})`);
  grad.addColorStop(at(r + 0.1), `rgba(70, 160, 230, ${(0.1 * a).toFixed(3)})`);
  grad.addColorStop(1, 'rgba(46, 123, 191, 0)');
  ctx.beginPath();
  ctx.arc(0, 0, outer, 0, Math.PI * 2);
  if (inner > 0) ctx.arc(0, 0, inner, 0, Math.PI * 2, true);
  ctx.fillStyle = grad;
  ctx.fill('evenodd');
  return true;
}
