'use client';

import React, { useState } from 'react';
import { OPENAI_TTS_VOICES, type TtsProvider, type VoiceOption } from '../../lib/voice';

/** Lets the user pick any installed Kokoro, Windows OneCore/SAPI, Gemini, or OpenAI neural TTS voice. */
export default function TtsVoiceSelect({
  provider,
  value,
  onChange,
}: {
  provider: TtsProvider;
  value: string;
  onChange: (voice: string) => void;
}) {
  const [voices, setVoices] = useState<VoiceOption[]>([]);
  const [loading, setLoading] = useState(false);

  const load = React.useCallback(async () => {
    if (provider === 'openai') {
      setVoices(OPENAI_TTS_VOICES);
      return;
    }
    if (provider === 'windows' || provider === 'gemini' || provider === 'kokoro') {
      setLoading(true);
      try {
        const res = await fetch(`/api/voice/voices?provider=${provider}`);
        if (res.ok) {
          const data = (await res.json()) as { voices?: VoiceOption[] };
          setVoices(data.voices ?? []);
        }
      } catch {
        setVoices([]);
      } finally {
        setLoading(false);
      }
    }
  }, [provider]);

  React.useEffect(() => {
    void load();
  }, [load, provider]);

  return (
    <div className="col-span-2 rounded-xl border border-white/10 bg-white/[0.03] px-2.5 py-1.5 text-[11px] text-muted space-y-1">
      <div className="flex items-center justify-between gap-2">
        <span>TTS voice</span>
        <div className="flex items-center gap-1 min-w-0">
          <select
            value={value}
            onChange={(e) => onChange(e.target.value)}
            className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink max-w-[260px]"
          >
            <option value="">
              {provider === 'openai'
                ? 'Default (nova · warm neural)'
                : provider === 'gemini'
                  ? 'Default (Puck · upbeat)'
                  : 'Auto (match spoken language)'}
            </option>
            {voices.map((v) => (
              <option key={v.id} value={v.id}>
                {v.name}
                {v.gender && (provider === 'windows' || provider === 'gemini') ? ` · ${v.gender}` : ''}
              </option>
            ))}
            {value && !voices.some((v) => v.id === value) && <option value={value}>{value}</option>}
          </select>
          {provider !== 'openai' && (
            <button
              type="button"
              onClick={() => void load()}
              disabled={loading}
              title="Reload installed voices"
              className="rounded border border-line px-1.5 py-0.5 text-[10px] text-ink hover:bg-paper cursor-pointer disabled:opacity-40"
            >
              ↻
            </button>
          )}
        </div>
      </div>
      {provider === 'kokoro' && (
        <div className="flex items-center justify-between gap-2 pt-0.5">
          <span className="text-[10px] text-muted shrink-0">Custom blend</span>
          <input
            type="text"
            value={value}
            onChange={(e) => onChange(e.target.value)}
            placeholder="e.g. af_heart:0.65,af_bella:0.35"
            className="w-full max-w-[260px] bg-paper border border-line rounded px-1.5 py-0.5 text-[11px] font-mono text-ink placeholder:text-faint"
          />
        </div>
      )}
      {provider === 'openai' && (
        <p className="text-[10px] text-muted">
          Uses your OpenAI Direct API key above (`gpt-4o-mini-tts`). Studio-quality human voices.
        </p>
      )}
      {provider === 'gemini' && (
        <p className="text-[10px] text-muted">
          Uses your Gemini Direct API key above. Human-sounding voices, ~1-3 s per sentence; falls back to a Windows voice if Gemini is down.
        </p>
      )}
      {provider !== 'openai' && provider !== 'gemini' && voices.length > 0 && voices.length <= 6 && (
        <p className="text-[10px] text-muted">
          {voices.length} system voice{voices.length === 1 ? '' : 's'} found. Add more in Windows Settings → Time &amp; language → Speech, or pick OpenAI Neural TTS.
        </p>
      )}
    </div>
  );
}
