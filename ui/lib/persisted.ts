import { useEffect, useRef, useState } from 'react';

// useState that survives remounts and reloads via localStorage.
// Starts from `initial` so server and first client render match, then loads the saved value after mount.
export function usePersistedState<T>(key: string, initial: T, valid?: (v: unknown) => v is T) {
  const [value, setValue] = useState<T>(initial);
  const loaded = useRef(false);

  useEffect(() => {
    try {
      const raw = localStorage.getItem(key);
      if (raw !== null) {
        const parsed: unknown = JSON.parse(raw);
        // eslint-disable-next-line react-hooks/set-state-in-effect -- one-time load after mount keeps SSR markup stable
        if (!valid || valid(parsed)) setValue(parsed as T);
      }
    } catch {
      // ignore bad or missing storage
    }
    loaded.current = true;
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!loaded.current) return;
    try {
      localStorage.setItem(key, JSON.stringify(value));
    } catch {
      // ignore quota / private mode
    }
  }, [key, value]);

  return [value, setValue] as const;
}

export const oneOf =
  <T extends string>(...opts: T[]) =>
  (v: unknown): v is T =>
    typeof v === 'string' && (opts as string[]).includes(v);
