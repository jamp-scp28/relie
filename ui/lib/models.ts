import { useSyncExternalStore } from 'react';

// The model menus, from the server (GET /api/models, kept in workspace/models.json and refreshed from
// `agy models`). Nothing here is hardcoded: a new agy model appears without a UI release.

export type ModelOption = { id: string; label: string };
export type Models = { claude: ModelOption[]; agy: ModelOption[] };

const DEFAULT: ModelOption = { id: '', label: 'Default (CLI)' };
const EMPTY: Models = { claude: [DEFAULT], agy: [DEFAULT] };

let current: Models = EMPTY;
let loaded = false;
const listeners = new Set<() => void>();

function set(raw: { claude?: ModelOption[]; agy?: ModelOption[] }) {
  current = { claude: [DEFAULT, ...(raw.claude ?? [])], agy: [DEFAULT, ...(raw.agy ?? [])] };
  listeners.forEach((l) => l());
}

/** Re-reads the lists (call on the server's `models` event). */
export function reloadModels() {
  loaded = true;
  fetch('/api/models')
    .then((r) => (r.ok ? r.json() : Promise.reject()))
    .then(set)
    .catch(() => {});
}

/** Asks the server to re-read `agy models` now; resolves to an error message or null. */
export async function refreshAgyModels(): Promise<string | null> {
  const res = await fetch('/api/models/refresh', { method: 'POST' });
  if (!res.ok) return (await res.text()) || `HTTP ${res.status}`;
  set(await res.json());
  return null;
}

function subscribe(l: () => void) {
  listeners.add(l);
  if (!loaded) reloadModels();
  return () => listeners.delete(l);
}

/** Both engines' menus, each starting with "Default (CLI)" (id ''). */
export function useModels(): Models {
  return useSyncExternalStore(subscribe, () => current, () => EMPTY);
}
