// Push-to-talk hotkey: hold Ctrl+S (anywhere in Relie) to talk to the agent (no Omnibar), release S or Ctrl to stop.
// Right Ctrl alone still works as the legacy hold key so muscle memory doesn't break.
// To change the combo, change PTT_CODE / PTT_LABEL only (e.g. 'KeyA' / 'Ctrl+A').
// Usage in a window keydown/keyup pair:
//   down: const t = pttKeyDown(e); if (t) e.preventDefault(); if (t === 'start') begin();
//   up:   if (pttKeyUp(e, active)) end();

export type PttKeyEvent = Pick<KeyboardEvent, 'code' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey' | 'repeat'>;

export const PTT_CODE = 'KeyS';
export const PTT_LABEL = 'Ctrl+S';

/** 'start' = begin capture, 'hold' = auto-repeat of the held combo (swallow it), null = not ours. */
export function pttKeyDown(e: PttKeyEvent): 'start' | 'hold' | null {
  const combo = e.code === PTT_CODE && e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
  const legacy = e.code === 'ControlRight' && !e.altKey && !e.shiftKey && !e.metaKey;
  if (!combo && !legacy) return null;
  return e.repeat ? 'hold' : 'start';
}

/** Keys that belong to the hotkey itself (pressing them mid-capture must not cancel it). */
export function isPttKey(code: string): boolean {
  return code === PTT_CODE || code === 'ControlLeft' || code === 'ControlRight';
}

/** True when releasing this key ends an active capture (S or either Ctrl). */
export function pttKeyUp(e: Pick<KeyboardEvent, 'code'>, active: boolean): boolean {
  return active && isPttKey(e.code);
}
