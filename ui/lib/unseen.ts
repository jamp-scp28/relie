import { useSyncExternalStore } from 'react';

// Sessions whose turn ended while you weren't looking: id → when it ended (ISO). Kept in localStorage so a missed
// "Done" notification still shows on its goal after a reload; opening the session clears it.
const KEY = 'relie.unseenSessions';
const EMPTY: Record<string, string> = {};
let cache: Record<string, string> | null = null;
const listeners = new Set<() => void>();

function read(): Record<string, string> {
  if (cache) return cache;
  try {
    const v: unknown = JSON.parse(localStorage.getItem(KEY) ?? '{}');
    cache = v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, string>) : {};
  } catch {
    cache = {};
  }
  return cache;
}

function write(next: Record<string, string>) {
  cache = next;
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // ignore quota / private mode
  }
  listeners.forEach((l) => l());
}

/** A session's turn just ended; `viewing` is the session open on screen right now (that one counts as seen). */
export function markFinished(id: string, viewing?: string | null) {
  if (id === viewing) return;
  write({ ...read(), [id]: new Date().toISOString() });
}

/** You opened the session: its rings stop shining. */
export function markSeen(id: string | null | undefined) {
  if (!id || !(id in read())) return;
  const next = { ...read() };
  delete next[id];
  write(next);
}

/** Drops entries for sessions that no longer exist (closed). Call with the full live id list. */
export function pruneUnseen(liveIds: string[]) {
  if (liveIds.length === 0) return;
  const live = new Set(liveIds);
  const cur = read();
  const stale = Object.keys(cur).filter((id) => !live.has(id));
  if (stale.length === 0) return;
  const next = { ...cur };
  for (const id of stale) delete next[id];
  write(next);
}

function subscribe(l: () => void) {
  listeners.add(l);
  const onStorage = (e: StorageEvent) => {
    if (e.key === KEY) {
      cache = null;
      l();
    }
  };
  window.addEventListener('storage', onStorage);
  return () => {
    listeners.delete(l);
    window.removeEventListener('storage', onStorage);
  };
}

/** The unseen map, live. Empty during SSR. */
export function useUnseen(): Record<string, string> {
  return useSyncExternalStore(subscribe, read, () => EMPTY);
}
