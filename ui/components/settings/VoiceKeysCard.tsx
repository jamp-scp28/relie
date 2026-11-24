'use client';

import React, { useState } from 'react';

export type VoiceKeyProvider = 'groq' | 'gemini' | 'openai' | 'anthropic';
export type VoiceKeysStatus = Record<VoiceKeyProvider, { configured: boolean; source: 'saved' | 'env' | null }>;

const PROVIDERS: {
  id: VoiceKeyProvider;
  label: string;
  placeholder: string;
  /** What Relie uses this key for. */
  uses: string[];
}[] = [
  {
    id: 'groq',
    label: 'Groq',
    placeholder: 'gsk_… (GROQ_API_KEY)',
    uses: ['Fast STT (Whisper, <1 s)', 'Talking agent replies'],
  },
  {
    id: 'gemini',
    label: 'Gemini',
    placeholder: 'AIza… (GEMINI_API_KEY)',
    uses: ['STT (inline audio)', 'Natural TTS voices', 'Talking agent replies'],
  },
  {
    id: 'openai',
    label: 'OpenAI',
    placeholder: 'sk-… (OPENAI_API_KEY)',
    uses: ['STT (gpt-4o-mini-transcribe / Whisper)', 'Neural TTS voices', 'Talking agent replies'],
  },
  {
    id: 'anthropic',
    label: 'Anthropic (Claude)',
    placeholder: 'sk-ant-… (ANTHROPIC_API_KEY)',
    uses: ['Talking agent replies (Claude)'],
  },
];

// Status colors: `ok-soft` / `ok-line` are theme tokens, and `.cockpit-theme` remaps the
// emerald / red / amber text shades, so these read well on light, dark and cockpit surfaces.
const OK_CHIP = 'border-ok-line bg-ok-soft text-emerald-700';
const OFF_CHIP = 'border-line bg-paper text-muted';
const OK_TEXT = 'text-emerald-700';
const ERR_TEXT = 'text-red-700';
const WARN_TEXT = 'text-amber-700';

/** Direct REST API keys for fast online STT/Talking (DPAPI-encrypted in workspace/secrets). */
export default function VoiceKeysCard({ version }: { version: unknown }) {
  const [keys, setKeys] = useState<VoiceKeysStatus | null>(null);
  const [provider, setProvider] = useState<VoiceKeyProvider>('groq');
  const [apiKey, setApiKey] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [note, setNote] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const load = React.useCallback(() => {
    fetch('/api/settings/voice-keys')
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => {
        if (d) setKeys(d as VoiceKeysStatus);
      })
      .catch(() => {});
  }, []);

  React.useEffect(load, [load, version]);

  const saveKey = async () => {
    setBusy(true);
    setNote(null);
    try {
      const res = await fetch('/api/settings/voice-keys', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ provider, apiKey: apiKey.trim() }),
      });
      if (!res.ok) throw new Error(await res.text());
      setKeys((await res.json()) as VoiceKeysStatus);
      setApiKey('');
      setShowKey(false);
      setNote({ ok: true, text: `Saved ${provider} key (DPAPI encrypted).` });
    } catch (e) {
      setNote({ ok: false, text: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
    }
  };

  const clearKey = async (p: VoiceKeyProvider) => {
    setBusy(true);
    setNote(null);
    try {
      const res = await fetch(`/api/settings/voice-keys/${p}`, { method: 'DELETE' });
      if (!res.ok) throw new Error(await res.text());
      setKeys((await res.json()) as VoiceKeysStatus);
      setNote({ ok: true, text: `Removed saved ${p} key.` });
    } catch (e) {
      setNote({ ok: false, text: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
    }
  };

  const current = PROVIDERS.find((p) => p.id === provider) ?? PROVIDERS[0];
  const currentStatus = keys?.[provider];
  const anySttKey = keys?.groq?.configured || keys?.gemini?.configured || keys?.openai?.configured;

  return (
    <div className="col-span-2 rounded-lg border border-line bg-card p-2 space-y-1.5 text-[11px]">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <span className="font-medium text-ink">Direct API Keys (Fast online STT / Talking)</span>
        <div className="flex items-center gap-1.5 text-[10px] flex-wrap">
          {PROVIDERS.map(({ id: p }) => {
            const st = keys?.[p];
            return (
              <span
                key={p}
                className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 border ${st?.configured ? OK_CHIP : OFF_CHIP}`}
              >
                {p}
                {st?.configured ? ` (${st.source})` : ''}
                {st?.source === 'saved' && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void clearKey(p)}
                    title={`Forget saved ${p} key`}
                    aria-label={`Forget saved ${p} key`}
                    className="ml-0.5 hover:text-red-700 cursor-pointer disabled:opacity-40"
                  >
                    ×
                  </button>
                )}
              </span>
            );
          })}
        </div>
      </div>
      <div className="flex gap-1.5">
        <select
          value={provider}
          onChange={(e) => setProvider(e.target.value as VoiceKeyProvider)}
          aria-label="API key provider"
          className="bg-paper border border-line rounded px-1.5 py-1 text-xs text-ink"
        >
          {PROVIDERS.map((p) => (
            <option key={p.id} value={p.id}>
              {p.label}
            </option>
          ))}
        </select>
        <div className="relative flex-1 min-w-0">
          <input
            type={showKey ? 'text' : 'password'}
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && apiKey.trim() && !busy) void saveKey();
            }}
            placeholder={current.placeholder}
            autoComplete="off"
            spellCheck={false}
            aria-label={`${current.label} API key`}
            className="w-full bg-paper border border-line rounded pl-2 pr-12 py-1 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure"
          />
          <button
            type="button"
            onClick={() => setShowKey((v) => !v)}
            disabled={!apiKey}
            aria-pressed={showKey}
            title={showKey ? 'Hide key' : 'Show key'}
            className="absolute right-1 top-1/2 -translate-y-1/2 text-[10px] font-semibold rounded px-1.5 py-0.5 text-muted hover:text-ink disabled:opacity-40 cursor-pointer"
          >
            {showKey ? 'Hide' : 'Show'}
          </button>
        </div>
        <button
          type="button"
          disabled={busy || !apiKey.trim()}
          onClick={() => void saveKey()}
          className="shrink-0 text-[11px] font-semibold rounded px-2.5 py-1 border border-line bg-paper hover:bg-card text-ink disabled:opacity-40 cursor-pointer"
        >
          Save
        </button>
      </div>
      <p className="text-[10px] text-muted">
        <span className="font-semibold text-ink">{current.label}</span> powers: {current.uses.join(' · ')}.{' '}
        {currentStatus?.configured ? (
          <span className={OK_TEXT}>
            {currentStatus.source === 'env' ? 'Set from environment variable.' : 'Saved key in use; saving again replaces it.'}
          </span>
        ) : (
          <span className={WARN_TEXT}>Not set.</span>
        )}
      </p>
      {note && <p className={`text-[10px] ${note.ok ? OK_TEXT : ERR_TEXT}`}>{note.text}</p>}
      <p className="text-[10px] text-muted">
        {anySttKey
          ? 'Direct API key ready for fast (<1s) online STT when STT provider is Auto or that provider.'
          : 'No direct key set — Auto uses the AGY CLI (~7–9s/clip). Add a free Groq/Gemini key for faster STT.'}
      </p>
    </div>
  );
}
