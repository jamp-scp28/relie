'use client';

import React, { useState } from 'react';
import { X, Sparkles, Globe } from 'lucide-react';
import { blanks } from '@/lib/notify';
import { useApi, input } from '../shared';

type Shortcut = { id: number; label: string; kind: 'url' | 'prompt'; value: string };

// One-click shortcuts. Links open on the PC (server side, links only); prompts hire an agent.
// {blanks} in the value ask for input first, e.g. https://www.airbnb.com/s/{city}/homes?adults={guests}.
export default function LaunchpadPanel({ version, onPrompt }: { version: unknown; onPrompt: (prompt: string) => Promise<unknown> }) {
  const { shortcuts } = useApi<{ shortcuts: Shortcut[] }>('/api/shortcuts', version, { shortcuts: [] });
  const [filling, setFilling] = useState<{ sc: Shortcut; values: Record<string, string> } | null>(null);
  const [form, setForm] = useState({ label: '', kind: 'url' as Shortcut['kind'], value: '' });
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const say = (ok: boolean, text: string) => {
    setMsg({ ok, text });
    setTimeout(() => setMsg(null), 4000);
  };

  const launch = async (sc: Shortcut, values: Record<string, string> = {}) => {
    try {
      if (sc.kind === 'url') {
        const res = await fetch(`/api/shortcuts/${sc.id}/open`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ values }),
        });
        if (!res.ok) throw new Error(await res.text());
        say(true, `Opened ${sc.label}`);
      } else {
        const prompt = sc.value.replace(/\{([^{}]+)\}/g, (_, k) => values[k] ?? '');
        await onPrompt(prompt);
        say(true, `${sc.label}: an agent is on it in the Office`);
      }
      setFilling(null);
    } catch (e: any) {
      say(false, e.message);
    }
  };

  const start = (sc: Shortcut) => (blanks(sc.value).length ? setFilling({ sc, values: {} }) : launch(sc));

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    const res = await fetch('/api/shortcuts', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(form) });
    if (!res.ok) return say(false, await res.text());
    setForm({ label: '', kind: form.kind, value: '' });
  };

  return (
    <div className="space-y-4">
      {shortcuts.length ? (
        <div className="grid grid-cols-2 gap-2">
          {shortcuts.map((sc) => (
            <div key={sc.id} className="group relative">
              <button
                onClick={() => start(sc)}
                title={sc.value}
                className={`w-full text-left p-3 rounded-xl border bg-card hover:shadow-[0_6px_16px_-10px_color-mix(in_srgb,var(--color-shadow)_50%,transparent)] transition ${
                  sc.kind === 'url' ? 'border-azure-line hover:border-azure' : 'border-apricot-line hover:border-sun'
                }`}
              >
                <span className={`inline-flex items-center gap-1 text-[10px] font-mono ${sc.kind === 'url' ? 'text-azure' : 'text-apricot'}`}>
                  {sc.kind === 'url' ? <Globe className="w-3 h-3" /> : <Sparkles className="w-3 h-3" />}
                  {sc.kind === 'url' ? 'link' : 'agent'}
                  {blanks(sc.value).length > 0 && <span className="text-faint">· {blanks(sc.value).join(', ')}</span>}
                </span>
                <p className="text-xs font-semibold text-ink mt-1 truncate">{sc.label}</p>
              </button>
              <button
                onClick={() => fetch(`/api/shortcuts/${sc.id}`, { method: 'DELETE' })}
                title="Remove shortcut"
                className="absolute top-1.5 right-1.5 opacity-0 group-hover:opacity-100 p-0.5 rounded text-muted hover:text-red-700 hover:bg-red-100"
              >
                <X className="w-3 h-3" />
              </button>
            </div>
          ))}
        </div>
      ) : (
        <p className="text-xs text-faint">No shortcuts yet. Add the sites and routines you open all the time.</p>
      )}

      {filling && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            launch(filling.sc, filling.values);
          }}
          className="p-3 rounded-xl bg-apricot-soft/50 border border-apricot-line space-y-2"
        >
          <p className="text-xs font-semibold text-ink">{filling.sc.label}</p>
          {blanks(filling.sc.value).map((b, i) => (
            <input
              key={b}
              autoFocus={i === 0}
              value={filling.values[b] ?? ''}
              onChange={(e) => setFilling({ ...filling, values: { ...filling.values, [b]: e.target.value } })}
              placeholder={b}
              className={input}
            />
          ))}
          <div className="flex gap-2">
            <button className="flex-1 py-1.5 rounded-lg bg-sun text-ink text-xs font-semibold">Go</button>
            <button type="button" onClick={() => setFilling(null)} className="px-3 py-1.5 rounded-lg border border-line text-xs text-muted">
              Cancel
            </button>
          </div>
        </form>
      )}

      {msg && <p className={`text-[11px] ${msg.ok ? 'text-emerald-700' : 'text-red-700'}`}>{msg.text}</p>}

      <form onSubmit={add} className="pt-3 border-t border-line space-y-2">
        <h4 className="text-xs font-semibold text-ink">New shortcut</h4>
        <div className="flex gap-1 text-[11px]">
          {(['url', 'prompt'] as const).map((k) => (
            <button
              key={k}
              type="button"
              onClick={() => setForm({ ...form, kind: k })}
              className={`px-2.5 py-1 rounded-full border ${
                form.kind === k
                  ? k === 'url'
                    ? 'bg-azure-soft text-azure border-azure-line'
                    : 'bg-apricot-soft text-apricot border-apricot-line'
                  : 'border-line text-muted'
              }`}
            >
              {k === 'url' ? 'Open a link' : 'Ask an agent'}
            </button>
          ))}
        </div>
        <input value={form.label} onChange={(e) => setForm({ ...form, label: e.target.value })} placeholder="Label, e.g. Airbnb search" className={input} />
        <input
          value={form.value}
          onChange={(e) => setForm({ ...form, value: e.target.value })}
          placeholder={form.kind === 'url' ? 'https://www.airbnb.com/s/{city}/homes?adults={guests}' : 'Find Airbnbs in {city} under {budget} per night, with photos and links'}
          className={`${input} font-mono`}
        />
        <p className="text-[10px] text-faint">Use {'{blanks}'} for parts you fill in each time. Links can be https, music:// or mailto.</p>
        <button disabled={!form.label.trim() || !form.value.trim()} className="w-full py-2 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-semibold">
          Add shortcut
        </button>
      </form>
    </div>
  );
}
