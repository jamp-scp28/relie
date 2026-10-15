import { useEffect, useState } from 'react';

// Small helpers every drawer panel uses.
export const input =
  'w-full bg-card border border-line rounded-xl px-3 py-2 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure';

// Fetch JSON from the Rust server whenever url or dep changes (debounced for search boxes).
export function useApi<T>(url: string, dep: unknown, fallback: T): T {
  const [data, setData] = useState<T>(fallback);
  useEffect(() => {
    const ctrl = new AbortController();
    const t = setTimeout(() => {
      fetch(url, { signal: ctrl.signal })
        .then((r) => r.json())
        .then(setData)
        .catch(() => {});
    }, 200);
    return () => {
      clearTimeout(t);
      ctrl.abort();
    };
  }, [url, dep]);
  return data;
}

export async function postJson(url: string, body: object) {
  const res = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  return res.json();
}
