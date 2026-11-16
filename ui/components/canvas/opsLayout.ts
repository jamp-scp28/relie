/**
 * Shared layout and visual language of the operations map, used by the 3D table (OpsStage) and the flat
 * 2D radar (OpsRadar2D) so both views place zones and goals in the same spots with the same colors.
 * No three.js here: the 2D radar must not pull the WebGL bundle in.
 */

import type { CosmicBody, CosmicRing } from './CosmicStage';

export const RUN_BLUE = '#38BDF8';
export const NEED_AMBER = '#FB923C';
export const DONE_GREEN = '#34D399';
export const STATUS_COLOR = { run: RUN_BLUE, now: NEED_AMBER, done: DONE_GREEN, open: '#94A3B8', error: '#F87171' } as const;
export type Status = keyof typeof STATUS_COLOR;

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
  return z.needs > 0
    ? NEED_AMBER
    : z.working > 0
      ? RUN_BLUE
      : z.done > 0
        ? DONE_GREEN
        : z.bodies.length > 0
          ? '#93C5FD'
          : '#64748B';
}
