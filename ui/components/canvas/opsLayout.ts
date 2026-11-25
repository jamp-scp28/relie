/**
 * Shared layout and visual language of the operations map, used by the 3D table (OpsStage) and the flat
 * 2D radar (OpsRadar2D) so both views place zones and goals in the same spots with the same colors.
 * No three.js here: the 2D radar must not pull the WebGL bundle in.
 */

import type { CosmicBody, CosmicMoon, CosmicRing } from './CosmicStage';

export const RUN_BLUE = '#38BDF8';
export const NEED_AMBER = '#FB923C';
export const DONE_GREEN = '#34D399';
export const WAVE_RUN = '#F43F5E';
export const WAVE_DONE = '#C084FC';
export const STATUS_COLOR = { run: RUN_BLUE, now: NEED_AMBER, done: DONE_GREEN, open: '#94A3B8', error: '#F87171' } as const;
export type Status = keyof typeof STATUS_COLOR;

export function statusColor(status: Status, isWave?: boolean): string {
  if (isWave) {
    if (status === 'run') return WAVE_RUN;
    if (status === 'done') return WAVE_DONE;
  }
  return STATUS_COLOR[status];
}

export function statusOf(b: CosmicBody): Status {
  if (b.ring === 'now') return 'now';
  if (b.running) return 'run';
  if (b.unseen > 0) return 'done';
  if (b.moons.some((m) => m.error)) return 'error';
  return 'open';
}

/** "now", "4m", "2h", "3d": compact age for plates and tags. */
export function ago(ms: number, now: number): string {
  const m = Math.max(0, Math.round((now - ms) / 60000));
  if (m < 1) return 'now';
  if (m < 60) return `${m}m`;
  const h = Math.round(m / 60);
  return h < 24 ? `${h}h` : `${Math.round(h / 24)}d`;
}

// ---- Zones layout (Scalable Open Tactical Expanse) ----------------------------------------------------------

export const TILE_SIZE = 3.2; // Generous circular sector hub footprint
export const GAP = 0.65;
export const SCOPE_R: Record<CosmicRing, number> = { now: 0.35, run: 0.68, idle: 1.05 };

export type Zone = {
  name: string;
  cx: number;
  cz: number;
  bodies: CosmicBody[];
  working: number;
  needs: number;
  done: number;
};

/** Dynamic column allocation that smoothly distributes 1 to 50+ projects into an expansive, balanced field */
export function columnsFor(n: number): number {
  if (n <= 1) return 1;
  if (n <= 2) return 2;
  if (n <= 4) return 2;
  if (n <= 6) return 3;
  if (n <= 9) return 3;
  if (n <= 12) return 4;
  if (n <= 16) return 4;
  if (n <= 20) return 5;
  if (n <= 25) return 5;
  if (n <= 30) return 6;
  return Math.max(4, Math.ceil(Math.sqrt(n * 1.35)));
}

export function layoutZones(sectors: string[], bodies: CosmicBody[]): { zones: Zone[]; w: number; d: number } {
  const dedupedMap = new Map<string, string>();
  for (const s of sectors) {
    const k = s.toLowerCase();
    if (!dedupedMap.has(k)) dedupedMap.set(k, s);
  }
  const names = Array.from(dedupedMap.values());
  const known = new Set(names.map((n) => n.toLowerCase()));
  if (bodies.some((b) => !known.has(b.sector.toLowerCase()))) names.push('Other');
  const cols = columnsFor(names.length);
  const rows = Math.max(1, Math.ceil(names.length / cols));
  const w = cols * TILE_SIZE + (cols - 1) * GAP;
  const d = rows * TILE_SIZE + (rows - 1) * GAP;
  const zones = names.map((name, i) => {
    const col = i % cols;
    const row = Math.floor(i / cols);
    const inRow = row === rows - 1 ? names.length - row * cols : cols;
    const rowW = inRow * TILE_SIZE + (inRow - 1) * GAP;
    const cx = -rowW / 2 + TILE_SIZE / 2 + col * (TILE_SIZE + GAP);
    const cz = -d / 2 + TILE_SIZE / 2 + row * (TILE_SIZE + GAP);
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

/** Where each goal sits inside its zone's scope: centered concentrically per ring */
export function placeBodies(zone: Zone): Map<string, [number, number, number]> {
  const out = new Map<string, [number, number, number]>();
  const offset: Record<CosmicRing, number> = { now: -90, run: -60, idle: -75 };
  for (const ring of ['now', 'run', 'idle'] as CosmicRing[]) {
    const list = zone.bodies.filter((b) => b.ring === ring).sort((a, b) => a.id.localeCompare(b.id));
    list.forEach((b, i) => {
      const n = list.length;
      const deg = n === 1 && ring === 'now' ? 0 : offset[ring] + (360 / n) * i;
      const r = n === 1 && ring === 'now' ? 0 : SCOPE_R[ring];
      const a = (deg * Math.PI) / 180;
      out.set(b.id, [zone.cx + Math.cos(a) * r, 0.02, zone.cz + Math.sin(a) * r]);
    });
  }
  return out;
}

export function zoneTint(z: Zone): string {
  if (z.needs > 0) return NEED_AMBER;
  if (z.working > 0) {
    return z.bodies.some((b) => statusOf(b) === 'run' && b.wave) ? WAVE_RUN : RUN_BLUE;
  }
  if (z.done > 0) {
    return z.bodies.some((b) => statusOf(b) === 'done' && b.wave) ? WAVE_DONE : DONE_GREEN;
  }
  return z.bodies.length > 0 ? '#93C5FD' : '#64748B';
}

export type PlacedSession = {
  moon: CosmicMoon;
  body: CosmicBody;
  goalX: number;
  goalZ: number;
  x: number;
  z: number;
  cx: number;
  cz: number;
  angle: number;
};

export const MAX_SESSIONS_PER_GOAL = 3;

/**
 * Places up to the latest 3 session nodes per goal for a focused sector on the outer perimeter around
 * the sector ring, near the side of their parent goal, with curved Bezier control points for dotted links.
 */
export function placeSessions(zone: Zone, bodyPos: Map<string, [number, number, number]>): PlacedSession[] {
  type Raw = { moon: CosmicMoon; body: CosmicBody; gx: number; gz: number; desired: number };
  const raw: Raw[] = [];
  const sortedBodies = [...zone.bodies].sort((a, b) => a.id.localeCompare(b.id));
  for (const body of sortedBodies) {
    const moons = body.moons.slice(0, MAX_SESSIONS_PER_GOAL);
    if (moons.length === 0) continue;
    const [gx, , gz] = bodyPos.get(body.id) ?? [zone.cx, 0.02, zone.cz];
    const dx = gx - zone.cx;
    const dz = gz - zone.cz;
    const baseAngle = Math.hypot(dx, dz) < 0.02 ? -Math.PI / 6 : Math.atan2(dz, dx);
    const n = moons.length;
    moons.forEach((moon, idx) => {
      const spread = (idx - (n - 1) / 2) * 0.24;
      raw.push({ moon, body, gx, gz, desired: baseAngle + spread });
    });
  }
  if (raw.length === 0) return [];

  // Normalize angles to [-PI, PI) and sort so links don't tangle
  const norm = (a: number) => {
    let x = (a + Math.PI) % (Math.PI * 2);
    if (x < 0) x += Math.PI * 2;
    return x - Math.PI;
  };
  raw.sort((a, b) => norm(a.desired) - norm(b.desired) || a.body.id.localeCompare(b.body.id) || a.moon.id.localeCompare(b.moon.id));

  const n = raw.length;
  const minGap = Math.min(0.32, (Math.PI * 2) / n);
  const angles = raw.map((r) => norm(r.desired));

  // Relax angles forward to guarantee minimum angular separation
  for (let i = 1; i < n; i++) {
    if (angles[i] - angles[i - 1] < minGap) {
      angles[i] = angles[i - 1] + minGap;
    }
  }
  // If the last node wrapped past the first node, distribute evenly around the mean
  if (n > 1 && angles[n - 1] - angles[0] > Math.PI * 2 - minGap) {
    const step = (Math.PI * 2) / n;
    const start = angles[0];
    for (let i = 0; i < n; i++) angles[i] = start + i * step;
  }

  return raw.map((item, i) => {
    const angle = angles[i];
    const r = n > 14 ? SCOPE_R.idle + (i % 2 === 0 ? 0.44 : 0.72) : SCOPE_R.idle + 0.46;
    const x = zone.cx + Math.cos(angle) * r;
    const z = zone.cz + Math.sin(angle) * r;
    const mx = (item.gx + x) / 2;
    const mz = (item.gz + z) / 2;
    const vx = x - item.gx;
    const vz = z - item.gz;
    const len = Math.hypot(vx, vz) || 1;
    let px = -vz / len;
    let pz = vx / len;
    // Bow outward away from sector center
    if (px * (mx - zone.cx) + pz * (mz - zone.cz) < 0) {
      px = -px;
      pz = -pz;
    }
    const bend = Math.min(0.28, len * 0.22);
    return {
      moon: item.moon,
      body: item.body,
      goalX: item.gx,
      goalZ: item.gz,
      x,
      z,
      cx: mx + px * bend,
      cz: mz + pz * bend,
      angle,
    };
  });
}

/** Splits a focused zone's goals into left and right side-hub lists, sorted top-to-bottom. */
export function splitSideHubGoals(
  zone: Zone,
  bodyPos: Map<string, [number, number, number]>
): { left: CosmicBody[]; right: CosmicBody[] } {
  const left: CosmicBody[] = [];
  const right: CosmicBody[] = [];
  const center: CosmicBody[] = [];

  for (const b of zone.bodies) {
    const [gx] = bodyPos.get(b.id) ?? [zone.cx, 0.02, zone.cz];
    if (gx < zone.cx - 0.02) left.push(b);
    else if (gx > zone.cx + 0.02) right.push(b);
    else center.push(b);
  }
  for (const b of center) {
    if (right.length <= left.length) right.push(b);
    else left.push(b);
  }

  const byZ = (a: CosmicBody, b: CosmicBody) => {
    const az = bodyPos.get(a.id)?.[2] ?? zone.cz;
    const bz = bodyPos.get(b.id)?.[2] ?? zone.cz;
    return az - bz || a.id.localeCompare(b.id);
  };
  left.sort(byZ);
  right.sort(byZ);
  return { left, right };
}

/** World-space radius outside the focused sector's session ring where the side title hubs anchor. */
export function focusHubRadius(sessionCount: number): number {
  if (sessionCount === 0) return SCOPE_R.idle + 0.18;
  return SCOPE_R.idle + (sessionCount > 14 ? 0.84 : 0.58);
}

/** Clamps a side-hub container's screen-space (x, y) next to the focused sector ring, clear of edge HUDs. */
export function placeSideHubBox(
  side: 'left' | 'right',
  ringEdgeX: number,
  ringCenterY: number,
  boxW: number,
  boxH: number,
  viewW: number,
  viewH: number
): { x: number; y: number } {
  const padLeft = 68; // Clear the left-3.5 vertical toolbar
  const padRight = 16;
  const gap = 10;
  const rawX = side === 'left' ? ringEdgeX - gap - boxW : ringEdgeX + gap;
  const maxX = Math.max(padLeft, viewW - boxW - padRight);
  const x = Math.max(padLeft, Math.min(maxX, rawX));

  const padTop = 64;
  const padBottom = 76;
  const halfH = boxH / 2;
  const minY = padTop + halfH;
  const maxY = viewH - padBottom - halfH;
  const y = minY <= maxY ? Math.max(minY, Math.min(maxY, ringCenterY)) : viewH / 2;

  return { x, y };
}
