// Push-to-talk hotkey: hold Ctrl+Alt+S to talk to the agent (no Omnibar), release S (or Ctrl/Alt) to stop.
// In the desktop app the shell also registers it system-wide (desktop/src/main.rs PTT_SHORTCUT) and sends
// `relie:ptt` events, so it works from any app or with Relie in the tray; this keyboard path covers the browser.
// Right Ctrl alone still works as the legacy hold key so muscle memory doesn't break.
// To change the combo, change PTT_CODE / PTT_LABEL here and PTT_SHORTCUT in desktop/src/main.rs.
// Usage in a window keydown/keyup pair:
//   down: const t = pttKeyDown(e); if (t) e.preventDefault(); if (t === 'start') begin();
//   up:   if (pttKeyUp(e, active)) end();

export type PttKeyEvent = Pick<KeyboardEvent, 'code' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey' | 'repeat'>;

export const PTT_CODE = 'KeyS';
export const PTT_LABEL = 'Ctrl+Alt+S';

/** 'start' = begin capture, 'hold' = auto-repeat of the held combo (swallow it), null = not ours. */
export function pttKeyDown(e: PttKeyEvent): 'start' | 'hold' | null {
  const combo = e.code === PTT_CODE && e.ctrlKey && e.altKey && !e.shiftKey && !e.metaKey;
  const legacy = e.code === 'ControlRight' && !e.altKey && !e.shiftKey && !e.metaKey;
  if (!combo && !legacy) return null;
  return e.repeat ? 'hold' : 'start';
}

/** Keys that belong to the hotkey itself (pressing them mid-capture must not cancel it). */
export function isPttKey(code: string): boolean {
  return code === PTT_CODE || code === 'ControlLeft' || code === 'ControlRight' || code === 'AltLeft' || code === 'AltRight';
}

/** True when releasing this key ends an active capture (S, either Ctrl or either Alt). */
export function pttKeyUp(e: Pick<KeyboardEvent, 'code'>, active: boolean): boolean {
  return active && isPttKey(e.code);
}
