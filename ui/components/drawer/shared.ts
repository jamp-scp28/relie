import { useEffect, useState, type ClipboardEvent } from 'react';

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

/** Sends one file as the raw request body (the server's upload routes take ?name=...). Resolves to the server's answer. */
export async function uploadFile(url: string, file: File) {
  const sep = url.includes('?') ? '&' : '?';
  const res = await fetch(`${url}${sep}name=${encodeURIComponent(file.name)}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: file,
  });
  if (!res.ok) throw new Error(`${file.name}: ${(await res.text()) || `HTTP ${res.status}`}`);
  return res.json();
}

/**
 * onPaste for a prompt box: pasted images (screenshots, copied pictures) are saved to downloads/attachments/ and
 * referenced as `[image: downloads/attachments/…]`, a workspace path the agent opens to see them. Text pastes are untouched.
 * `insert` adds the reference to the box; `onError` reports a failed save.
 */
export function pasteImages(
  e: ClipboardEvent<any> | React.ClipboardEvent<any>,
  insert: (text: string) => void,
  onError: (msg: string) => void
) {
  const fileList = e.clipboardData?.files ? Array.from(e.clipboardData.files) : [];
  let images = fileList.filter((f) => f.type.startsWith('image/'));
  if (!images.length && e.clipboardData?.items) {
    images = Array.from(e.clipboardData.items)
      .filter((it) => it.kind === 'file' && it.type.startsWith('image/'))
      .map((it) => it.getAsFile())
      .filter((f): f is File => f !== null);
  }
  if (!images.length) return;
  e.preventDefault();
  const stamp = new Date().toISOString().slice(0, 19).replace(/[-:]/g, '').replace('T', '-');
  Promise.all(
    images.map((f, i) => {
      const ext = f.type.split('/')[1]?.replace('jpeg', 'jpg').replace(/[^a-z0-9]/g, '') || 'png';
      const named = new File([f], `pasted-${stamp}${images.length > 1 ? `-${i + 1}` : ''}.${ext}`, { type: f.type });
      return uploadFile('/api/attachments', named).then((r: { path: string }) => `[image: ${r.path}]`);
    })
  )
    .then((refs) => insert(refs.join(' ')))
    .catch((err) => onError(`Couldn't attach the image: ${err.message}`));
}

/** Appends `piece` to a prompt, space-separated. */
export const withPiece = (text: string, piece: string) => (text && !/\s$/.test(text) ? `${text} ` : text) + piece + ' ';

/** Uploads files one by one; returns how many made it, and reports progress and the first error. */
export async function uploadAll(url: string, files: FileList | File[], onProgress: (msg: string | null) => void) {
  const list = Array.from(files);
  let ok = 0;
  for (const f of list) {
    onProgress(`Uploading ${f.name} (${ok + 1}/${list.length})…`);
    await uploadFile(url, f);
    ok++;
  }
  onProgress(null);
  return ok;
}

