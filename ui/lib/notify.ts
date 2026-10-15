// Windows notifications through the browser's Notification API (no install, no service worker).

/** Browsers only let a page ask from a user action, so call this from a click/submit handler. */
export function askNotifyPermission() {
  if (typeof Notification !== 'undefined' && Notification.permission === 'default') {
    Notification.requestPermission().catch(() => {});
  }
}

/** System notification when the Relie tab isn't in front. Returns whether one was shown. */
export function notify(title: string, body: string, tag: string, onClick?: () => void): boolean {
  if (typeof Notification === 'undefined' || Notification.permission !== 'granted' || !document.hidden) return false;
  const n = new Notification(title, { body: body.slice(0, 180), tag, icon: '/favicon.ico' });
  n.onclick = () => {
    window.focus();
    onClick?.();
    n.close();
  };
  return true;
}

/** Names of the {blanks} in a shortcut template, e.g. "https://…/{city}?adults={guests}" → ["city", "guests"]. */
export const blanks = (template: string) => [...new Set([...template.matchAll(/\{([^{}]+)\}/g)].map((m) => m[1]))];
