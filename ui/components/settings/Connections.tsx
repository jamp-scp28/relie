'use client';

import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Send, HardDrive } from 'lucide-react';

type Telegram = { configured: boolean; paired: boolean; pairCode?: string | null; bot?: string | null; tokenProblem?: string | null; lastError?: string | null };
type Drive = { configured: boolean; signedIn: boolean };

const field = 'flex-1 bg-paper border border-line rounded-lg px-2.5 py-1.5 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure';
const btn = 'shrink-0 text-[11px] font-semibold rounded-lg px-2.5 py-1 border border-line bg-card hover:bg-paper text-ink disabled:opacity-50';

async function call(url: string, init?: RequestInit) {
  const res = await fetch(url, init);
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

/** Optional connections: your own Telegram bot and your own Google OAuth client. Secrets go in once, never come back. */
export default function Connections({ version }: { version?: unknown }) {
  const [tg, setTg] = useState<Telegram | null>(null);
  const [drive, setDrive] = useState<Drive | null>(null);
  const [token, setToken] = useState('');
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const picker = useRef<HTMLInputElement>(null);

  const load = useCallback(() => {
    call('/api/settings/telegram').then(setTg).catch(() => {});
    call('/api/drive/status').then(setDrive).catch(() => {});
  }, []);
  useEffect(load, [load, version]);
  // the pairing code shows up once the bot has connected (within ~30 s of saving the token)
  useEffect(() => {
    if (!tg?.configured || tg.paired) return;
    const t = setInterval(load, 5000);
    return () => clearInterval(t);
  }, [tg?.configured, tg?.paired, load]);

  const run = (p: Promise<{ text: string }>) => {
    setBusy(true);
    setMsg(null);
    p.then((r) => setMsg({ ok: true, text: r.text }))
      .catch((e) => setMsg({ ok: false, text: e.message }))
      .finally(() => {
        setBusy(false);
        load();
      });
  };

  return (
    <div className="space-y-3">
      <div className="rounded-lg border border-line bg-card p-2.5 space-y-1.5">
        <p className="flex items-center gap-1.5 text-xs font-semibold text-ink">
          <Send className="w-3.5 h-3.5 text-azure" /> Telegram <span className="font-normal text-faint">(optional: send tasks, files and voice notes from your phone)</span>
        </p>
        {tg?.paired ? (
          <p className="text-[11px] text-emerald-700">Connected{tg.bot ? ` as ${tg.bot}` : ''}.</p>
        ) : tg?.configured ? (
          <p className="text-[11px] text-muted">
            {tg.pairCode ? (
              <>
                Token saved{tg.bot ? ` (${tg.bot})` : ''}. Send <code className="select-all font-semibold text-ink">/pair {tg.pairCode}</code> to your bot in Telegram.
              </>
            ) : (
              'Token saved; connecting to Telegram…'
            )}
            {tg.tokenProblem && <span className="text-red-700"> {tg.tokenProblem}</span>}
            {tg.lastError && <span className="text-red-700"> {tg.lastError}</span>}
          </p>
        ) : (
          <p className="text-[11px] text-muted">Create a bot with @BotFather in Telegram (/newbot) and paste its token here.</p>
        )}
        {!tg?.paired && (
          <form
            className="flex gap-1.5"
            onSubmit={(e) => {
              e.preventDefault();
              run(
                call('/api/settings/telegram/token', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ token }) }).then((v) => {
                  setToken('');
                  return { text: `Saved: ${v.bot}. The pairing code appears here in a few seconds.` };
                })
              );
            }}
          >
            <input value={token} onChange={(e) => setToken(e.target.value)} autoComplete="off" placeholder="123456789:AAH…" className={field} />
            <button disabled={busy || !token.trim()} className={btn}>
              Save
            </button>
          </form>
        )}
        {tg?.configured && (
          <button
            onClick={() => run(call('/api/settings/telegram', { method: 'DELETE' }).then(() => ({ text: 'Telegram forgotten. Restart Relie to stop the running bot.' })))}
            className="text-[11px] text-muted hover:text-red-700"
          >
            Forget this bot
          </button>
        )}
      </div>

      <div className="rounded-lg border border-line bg-card p-2.5 space-y-1.5">
        <p className="flex items-center gap-1.5 text-xs font-semibold text-ink">
          <HardDrive className="w-3.5 h-3.5 text-azure" /> Google Drive <span className="font-normal text-faint">(optional: @drive uploads files for you)</span>
        </p>
        <p className="text-[11px] text-muted">
          {drive?.signedIn
            ? 'Signed in.'
            : drive?.configured
              ? 'Client saved. Sign in once (a browser tab opens); uploads work after that.'
              : 'Needs your own OAuth client: Google Cloud Console → APIs & Services → enable Drive API → Credentials → Create OAuth client (Desktop app) → download the JSON and pick it here.'}
        </p>
        <div className="flex flex-wrap gap-1.5">
          <button onClick={() => picker.current?.click()} disabled={busy} className={btn}>
            {drive?.configured ? 'Replace client JSON' : 'Pick client JSON'}
          </button>
          <input
            ref={picker}
            type="file"
            accept=".json,application/json"
            hidden
            onChange={(e) => {
              const f = e.target.files?.[0];
              e.target.value = '';
              if (f) run(call('/api/settings/drive/client', { method: 'POST', body: f }).then(() => ({ text: 'Google OAuth client saved.' })));
            }}
          />
          {drive?.configured && !drive.signedIn && (
            <button onClick={() => run(call('/api/drive/login', { method: 'POST' }).then(() => ({ text: 'Google Drive is connected.' })))} disabled={busy} className={btn}>
              {busy ? 'Waiting for the browser…' : 'Sign in'}
            </button>
          )}
          {drive?.signedIn && (
            <button onClick={() => run(call('/api/settings/drive/token', { method: 'DELETE' }).then(() => ({ text: 'Signed out of Google Drive.' })))} disabled={busy} className={btn}>
              Sign out
            </button>
          )}
        </div>
      </div>
      {msg && <p className={`text-[11px] ${msg.ok ? 'text-emerald-700' : 'text-red-700'}`}>{msg.text}</p>}
    </div>
  );
}
