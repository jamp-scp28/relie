'use client';

import React, { useCallback, useEffect, useState } from 'react';
import { Send, HardDrive } from 'lucide-react';

type Telegram = {
  configured: boolean;
  paired: boolean;
  pairCode?: string | null;
  bot?: string | null;
  tokenProblem?: string | null;
  lastError?: string | null;
};

const field =
  'flex-1 bg-paper border border-line rounded-lg px-2.5 py-1.5 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure';
const btn =
  'shrink-0 text-[11px] font-semibold rounded-lg px-2.5 py-1 border border-line bg-card hover:bg-paper text-ink disabled:opacity-50';

async function call(url: string, init?: RequestInit) {
  const res = await fetch(url, init);
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

/** External integrations: Telegram bot for mobile access, and links to cloud plugins. */
export default function Integrations({ version }: { version?: unknown }) {
  const [tg, setTg] = useState<Telegram | null>(null);
  const [token, setToken] = useState('');
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(() => {
    call('/api/settings/telegram').then(setTg).catch(() => {});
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
          <Send className="w-3.5 h-3.5 text-azure" /> Telegram{' '}
          <span className="font-normal text-faint">(optional: send tasks, files and voice notes from your phone)</span>
        </p>
        {tg?.paired ? (
          <p className="text-[11px] text-emerald-700">Connected{tg.bot ? ` as ${tg.bot}` : ''}.</p>
        ) : tg?.configured ? (
          <p className="text-[11px] text-muted">
            {tg.pairCode ? (
              <>
                Token saved{tg.bot ? ` (${tg.bot})` : ''}. Send{' '}
                <code className="select-all font-semibold text-ink">/pair {tg.pairCode}</code> to your bot in Telegram.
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
                call('/api/settings/telegram/token', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ token }),
                }).then((v) => {
                  setToken('');
                  return { text: `Saved: ${v.bot}. The pairing code appears here in a few seconds.` };
                })
              );
            }}
          >
            <input
              value={token}
              onChange={(e) => setToken(e.target.value)}
              autoComplete="off"
              placeholder="123456789:AAH…"
              className={field}
            />
            <button disabled={busy || !token.trim()} className={btn}>
              Save
            </button>
          </form>
        )}
        {tg?.configured && (
          <button
            onClick={() =>
              run(
                call('/api/settings/telegram', { method: 'DELETE' }).then(() => ({
                  text: 'Telegram forgotten. Restart Relie to stop the running bot.',
                }))
              )
            }
            className="text-[11px] text-muted hover:text-red-700"
          >
            Forget this bot
          </button>
        )}
      </div>

      <div className="rounded-lg border border-line bg-card p-2.5 space-y-1">
        <p className="flex items-center gap-1.5 text-xs font-semibold text-ink">
          <HardDrive className="w-3.5 h-3.5 text-azure" /> Google Drive
        </p>
        <p className="text-[11px] text-muted leading-relaxed">
          Google Drive client credentials and OAuth sign-in are managed directly in the{' '}
          <span className="font-semibold text-ink">google-drive</span> plugin (see <b>Plugins → google-drive → Setup / Configure</b>).
        </p>
      </div>

      {msg && <p className={`text-[11px] ${msg.ok ? 'text-emerald-700' : 'text-red-700'}`}>{msg.text}</p>}
    </div>
  );
}
