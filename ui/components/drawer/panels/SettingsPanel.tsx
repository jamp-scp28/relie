'use client';

import React, { useState } from 'react';
import { useApi, input } from '../shared';
import Checks from '../../settings/Checks';
import Integrations from '../../settings/Integrations';
import { useModels, refreshAgyModels } from '../../../lib/models';
import {
  OPENAI_TTS_VOICES,
  speakText,
  type ServerTts,
  type SttProvider,
  type TtsProvider,
  type VoiceOption,
} from '../../../lib/voice';

const ALL_TTS_PROVIDERS: { id: ServerTts; label: string }[] = [
  { id: 'kokoro', label: 'Kokoro-82M (Local)' },
  { id: 'gemini', label: 'Gemini Natural Voices (API key)' },
  { id: 'windows', label: 'Windows Voices (Server)' },
  { id: 'openai', label: 'OpenAI Neural TTS (API key)' },
];

type VoiceKeyProvider = 'groq' | 'gemini' | 'openai' | 'anthropic';
type VoiceKeysStatus = Record<VoiceKeyProvider, { configured: boolean; source: 'saved' | 'env' | null }>;

const DIRECT_STT_MODELS: Partial<Record<SttProvider, { id: string; label: string }[]>> = {
  parakeet: [{ id: 'parakeet-tdt-0.6b-v3', label: 'parakeet-tdt-0.6b-v3 (25 languages, auto-detect)' }],
  groq: [
    { id: 'whisper-large-v3-turbo', label: 'whisper-large-v3-turbo (fastest)' },
    { id: 'whisper-large-v3', label: 'whisper-large-v3 (most accurate)' },
  ],
  gemini: [
    { id: 'gemini-3.8-flash', label: 'gemini-3.8-flash (fast inline WAV)' },
  ],
  openai: [
    { id: 'gpt-4o-mini-transcribe', label: 'gpt-4o-mini-transcribe (fast)' },
    { id: 'whisper-1', label: 'whisper-1' },
  ],
};

export type Settings = {
  workMin: number;
  pauseMin: number;
  snoozeMin: number;
  graceMin: number;
  newPerDay: number;
  newPerSession: number;
  sessionCards: number;
  engine: 'claude' | 'agy';
  claudeModel: string;
  agyModel: string;
  agentTimeoutMin: number;
  permissionMode: 'acceptEdits' | 'auto' | 'bypassPermissions';
  voiceLang: string;
  sttProvider: SttProvider;
  sttModel: string;
  sttVariant?: 'auto' | 'fp32' | 'int8';
  ttsProvider: TtsProvider;
  ttsVariant?: 'auto' | 'fp32' | 'int8';
  ttsProviders?: ServerTts[];
  ttsVoice: string;
  ttsRate: number;
  talkingEnabled: boolean;
  talkingEngine?: string;
  talkingModel?: string;
};

type SettingsInfo = { settings: Settings; firstRun: boolean; workspace: string; nextWorkspace: string | null };

const NUMBERS: { key: keyof Settings; label: string; group: string }[] = [
  { key: 'workMin', label: 'Work block (min)', group: 'Work clock' },
  { key: 'pauseMin', label: 'Pause (min)', group: 'Work clock' },
  { key: 'snoozeMin', label: '+ snooze (min)', group: 'Work clock' },
  { key: 'graceMin', label: 'Prompt waits (min)', group: 'Work clock' },
  { key: 'newPerDay', label: 'New cards / day', group: 'Learn' },
  { key: 'newPerSession', label: 'New cards / session', group: 'Learn' },
  { key: 'sessionCards', label: 'Cards / session', group: 'Learn' },
  { key: 'agentTimeoutMin', label: 'Agent idle limit (min without output)', group: 'Agents' },
];

const h = 'text-[11px] uppercase tracking-wider font-bold text-apricot';

export default function SettingsPanel({ version }: { version: unknown }) {
  const { claude: CLAUDE_MODELS, agy: AGY_MODELS } = useModels();
  const [modelsNote, setModelsNote] = useState<string | null>(null);
  const info = useApi<SettingsInfo | null>('/api/settings', version, null);
  // unsaved changes, on top of the saved settings
  const [edits, setEdits] = useState<Partial<Settings>>({});
  const [ws, setWs] = useState('');
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  if (!info) return <p className="text-xs text-muted">Loading…</p>;
  const draft: Settings = { ...info.settings, ...edits };
  const setDraft = (d: Settings) => setEdits({ ...edits, ...d });

  const say = (ok: boolean, text: string) => setMsg({ ok, text });
  const changed = JSON.stringify(draft) !== JSON.stringify(info.settings);
  const save = async () => {
    // Do-not-disturb is toggled on the robot face; don't send back a stale copy of it from this form.
    const body: Record<string, unknown> = { ...draft };
    delete body.talkingDnd;
    const res = await fetch('/api/settings', { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    if (res.ok) {
      setEdits({}); // the "settings" event reloads the saved values
      say(true, 'Saved.');
    }
    else say(false, await res.text());
  };
  const chooseWorkspace = async () => {
    const res = await fetch('/api/settings/workspace', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ path: ws }) });
    if (res.ok) say(true, 'Restart Relie to switch. Your current workspace stays where it is (copy its files over first to keep them).');
    else say(false, await res.text());
  };

  const groups = [...new Set(NUMBERS.map((n) => n.group))];
  return (
    <div className="space-y-5">
      <section className="space-y-1.5">
        <h3 className={h}>Workspace</h3>
        <p className="text-[11px] text-muted">
          Your documents, study material, database, secrets and private plugins live in <code className="text-ink">{info.workspace}</code>
          {info.nextWorkspace && info.nextWorkspace !== info.workspace && (
            <>
              {' '}
              (next start: <code className="text-ink">{info.nextWorkspace}</code>)
            </>
          )}
          .
        </p>
        <div className="flex gap-2">
          <input value={ws} onChange={(e) => setWs(e.target.value)} placeholder="Use another folder, e.g. C:\Users\you\Documents\Relie" className={input} />
          <button onClick={chooseWorkspace} disabled={!ws.trim()} className="shrink-0 text-xs font-semibold rounded-xl px-3 bg-card border border-line hover:bg-paper disabled:opacity-40">
            Use
          </button>
        </div>
      </section>

      <section className="space-y-2">
        <h3 className={h}>Preferences</h3>
        <ThemeSelect />
        {groups.map((g) => (
          <div key={g}>
            <p className="text-[11px] font-semibold text-ink mb-1">{g}</p>
            <div className="grid grid-cols-2 gap-1.5">
              {NUMBERS.filter((n) => n.group === g).map((n) => (
                <label key={n.key} className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
                  {n.label}
                  <input
                    type="number"
                    value={draft[n.key] as number}
                    onChange={(e) => setDraft({ ...draft, [n.key]: Number(e.target.value) })}
                    className="w-16 bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink text-right focus:outline-none focus:border-azure"
                  />
                </label>
              ))}
              {g === 'Agents' && (
                <>
                  <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
                    Default engine
                    <select value={draft.engine} onChange={(e) => setDraft({ ...draft, engine: e.target.value as Settings['engine'] })} className="bg-paper border border-line rounded px-1 text-xs text-ink">
                      <option value="claude">claude</option>
                      <option value="agy">agy</option>
                    </select>
                  </label>
                  <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
                    Claude model
                    <select
                      value={draft.claudeModel ?? ''}
                      onChange={(e) => setDraft({ ...draft, claudeModel: e.target.value })}
                      className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink"
                    >
                      {CLAUDE_MODELS.map((m) => (
                        <option key={m.id} value={m.id}>
                          {m.label}
                        </option>
                      ))}
                      {draft.claudeModel && !CLAUDE_MODELS.some((m) => m.id === draft.claudeModel) && (
                        <option value={draft.claudeModel}>{draft.claudeModel}</option>
                      )}
                    </select>
                  </label>
                  <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
                    AGY model
                    <select
                      value={draft.agyModel ?? ''}
                      onChange={(e) => setDraft({ ...draft, agyModel: e.target.value })}
                      className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink"
                    >
                      {AGY_MODELS.map((m) => (
                        <option key={m.id} value={m.id}>
                          {m.label}
                        </option>
                      ))}
                      {draft.agyModel && !AGY_MODELS.some((m) => m.id === draft.agyModel) && (
                        <option value={draft.agyModel}>{draft.agyModel}</option>
                      )}
                    </select>
                    <button
                      type="button"
                      title="Re-read the list from `agy models`"
                      onClick={async () => {
                        setModelsNote('Refreshing…');
                        const err = await refreshAgyModels();
                        setModelsNote(err ? `Couldn't refresh: ${err}` : 'List updated from agy');
                      }}
                      className="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] text-muted hover:text-ink"
                    >
                      ↻
                    </button>
                  </label>
                  {modelsNote && <p className="col-span-2 -mt-1 text-[10px] text-muted">{modelsNote}</p>}
                  <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
                    <div>
                      <p className="font-medium text-ink">Permission mode (Claude)</p>
                      <p className="text-[10px] text-muted font-normal">
                        {draft.permissionMode === 'bypassPermissions'
                          ? 'Unrestricted (--dangerously-skip-permissions) · Never stalls on external tool prompts'
                          : draft.permissionMode === 'auto'
                            ? "Auto · Claude's classifier approves or refuses each action; works where policy blocks bypass"
                            : 'Safe (acceptEdits) · Edits in workspace & linked folders; anything else asks you in the agent'}
                      </p>
                    </div>
                    <select
                      value={draft.permissionMode || 'acceptEdits'}
                      onChange={(e) => setDraft({ ...draft, permissionMode: e.target.value as Settings['permissionMode'] })}
                      className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink shrink-0"
                    >
                      <option value="acceptEdits">Safe (acceptEdits)</option>
                      <option value="auto">Auto (classifier)</option>
                      <option value="bypassPermissions">Unrestricted (Bypass)</option>
                    </select>
                  </label>
                </>
              )}
            </div>
          </div>
        ))}
        <div className="space-y-1.5 pt-1">
          <p className="text-[11px] font-semibold text-ink">Voice &amp; Talking Agent</p>
          <div className="grid grid-cols-2 gap-1.5">
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
              STT provider
              <select
                value={draft.sttProvider || 'auto'}
                onChange={(e) => setDraft({ ...draft, sttProvider: e.target.value as SttProvider, sttModel: '' })}
                className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink max-w-[165px]"
              >
                <option value="auto">Auto (Local → Direct API → AGY)</option>
                <option value="parakeet">Parakeet TDT 0.6B (Local GPU)</option>
                <option value="groq">Groq Whisper API (Fastest)</option>
                <option value="gemini">Gemini API (Direct WAV)</option>
                <option value="openai">OpenAI Whisper API</option>
                <option value="agy">AGY CLI (Slowest online)</option>
              </select>
            </label>
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
              Voice language
              <input
                value={draft.voiceLang}
                onChange={(e) => setDraft({ ...draft, voiceLang: e.target.value.trim().toLowerCase() })}
                placeholder="auto / es / en"
                className="w-16 bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink text-right"
              />
            </label>
            {(() => {
              const sttChoices = DIRECT_STT_MODELS[draft.sttProvider] ?? AGY_MODELS.filter((m) => m.id);
              const defaultSttLabel =
                draft.sttProvider === 'parakeet'
                  ? 'Default (parakeet-tdt-0.6b-v3)'
                  : draft.sttProvider === 'groq'
                  ? 'Default (whisper-large-v3-turbo)'
                  : draft.sttProvider === 'gemini'
                    ? 'Default (gemini-3.8-flash)'
                    : draft.sttProvider === 'openai'
                      ? 'Default (gpt-4o-mini-transcribe)'
                      : 'Default (provider automatic)';
              return (
                <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
                  STT model
                  <select
                    value={draft.sttModel ?? ''}
                    onChange={(e) => setDraft({ ...draft, sttModel: e.target.value })}
                    className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink disabled:opacity-50"
                  >
                    <option value="">{defaultSttLabel}</option>
                    {sttChoices.map((m) => (
                      <option key={m.id} value={m.id}>
                        {m.label}
                      </option>
                    ))}
                    {draft.sttModel && !sttChoices.some((m) => m.id === draft.sttModel) && (
                      <option value={draft.sttModel}>{draft.sttModel}</option>
                    )}
                  </select>
                </label>
              );
            })()}
            {(draft.sttProvider === 'parakeet' || draft.sttProvider === 'auto' || !draft.sttProvider) && (
              <LocalModelCard
                endpoint="parakeet"
                title="Parakeet TDT 0.6B v3 (Local speech-to-text)"
                variant={(draft.sttVariant as 'auto' | 'fp32' | 'int8') || 'auto'}
                onVariantChange={(v) => setDraft({ ...draft, sttVariant: v })}
                sizeHints={{
                  fp32: '~2.5 GB in workspace/models/parakeet, ~2.7 GB VRAM',
                  int8: '~640 MB in workspace/models/parakeet, CPU / low-RAM',
                }}
              />
            )}
            <VoiceKeysCard version={version} />
            {(() => {
              const primaryProvider: TtsProvider = draft.ttsProvider || 'windows';
              return (
                <>
                  <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
                    TTS provider
                    <select
                      value={primaryProvider}
                      onChange={(e) => {
                        const next = e.target.value as TtsProvider;
                        setDraft({
                          ...draft,
                          ttsProvider: next,
                          ttsProviders: next === 'off' ? [] : [next],
                          ttsVoice: '',
                        });
                      }}
                      className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink max-w-[220px]"
                    >
                      <option value="off">Off</option>
                      {ALL_TTS_PROVIDERS.map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.label}
                        </option>
                      ))}
                    </select>
                  </label>
                  <LocalModelCard
                    endpoint="kokoro"
                    title="Kokoro-82M (Local text-to-speech, on-demand)"
                    variant={(draft.ttsVariant as 'auto' | 'fp32' | 'int8') || 'auto'}
                    onVariantChange={(v) => setDraft({ ...draft, ttsVariant: v })}
                    sizeHints={{
                      fp32: '~340 MB in workspace/models/kokoro, GPU/CPU',
                      int8: '~115 MB in workspace/models/kokoro, CPU / low-RAM',
                    }}
                  />
                  <div className="col-span-2 flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
                    <span>Rate</span>
                    <div className="flex items-center gap-1.5">
                      <select
                        value={String(draft.ttsRate ?? 1.05)}
                        onChange={(e) => setDraft({ ...draft, ttsRate: Number(e.target.value) })}
                        className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink"
                      >
                        <option value="0.85">0.85×</option>
                        <option value="1">1.0×</option>
                        <option value="1.05">1.05×</option>
                        <option value="1.2">1.2×</option>
                        <option value="1.4">1.4×</option>
                      </select>
                      <button
                        type="button"
                        onClick={() =>
                          void speakText('Relie voice output is ready.', {
                            provider: primaryProvider,
                            rate: draft.ttsRate ?? 1.05,
                            lang: draft.voiceLang,
                            voice: draft.ttsVoice,
                          })
                        }
                        className="rounded border border-line px-1.5 py-0.5 text-[10px] text-ink hover:bg-paper cursor-pointer"
                      >
                        Test
                      </button>
                    </div>
                  </div>
                  {primaryProvider !== 'off' && (
                    <TtsVoiceSelect
                      provider={primaryProvider}
                      value={draft.ttsVoice ?? ''}
                      onChange={(ttsVoice) => setDraft({ ...draft, ttsVoice })}
                    />
                  )}
                </>
              );
            })()}
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
              Talking LLM (generates reply text)
              <select
                value={draft.talkingEngine || 'agy'}
                onChange={(e) => setDraft({ ...draft, talkingEngine: e.target.value, talkingModel: '' })}
                className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink max-w-[220px]"
              >
                <option value="agy">AGY CLI (gemini-3.8-flash-low)</option>
                <option value="claude">Claude CLI (haiku)</option>
                <option value="anthropic">Claude API (claude-haiku-4-5-20251001)</option>
                <option value="gemini">Gemini API (gemini-3.8-flash)</option>
                <option value="groq">Groq API (llama-3.1-8b-instant)</option>
                <option value="openai">OpenAI API (gpt-4o-mini)</option>
              </select>
            </label>
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
              <div>
                <p className="font-medium text-ink">Talking Agent (auto-narrate events)</p>
                <p className="text-[10px] text-muted font-normal">
                  Summarizes finished agents, approvals &amp; reminders aloud using the Talking LLM above and your TTS provider.
                </p>
              </div>
              <input
                type="checkbox"
                checked={!!draft.talkingEnabled}
                onChange={(e) => setDraft({ ...draft, talkingEnabled: e.target.checked })}
                className="w-4 h-4 accent-azure cursor-pointer"
              />
            </label>
          </div>
        </div>
        <div className="flex items-center gap-2">
          <button onClick={save} disabled={!changed} className="text-xs font-semibold rounded-xl px-3 py-1.5 bg-sun hover:bg-sun/85 disabled:opacity-40 text-ink">
            Save preferences
          </button>
          {changed && (
            <button onClick={() => setEdits({})} className="text-xs text-muted">
              Undo
            </button>
          )}
        </div>
      </section>

      {msg && <p className={`text-[11px] ${msg.ok ? 'text-emerald-700' : 'text-red-700'}`}>{msg.text}</p>}

      <section className="space-y-1.5">
        <h3 className={h}>Programs</h3>
        <Checks />
      </section>

      <section className="space-y-1.5">
        <h3 className={h}>Integrations</h3>
        <Integrations version={version} />
      </section>
    </div>
  );
}

type LocalModelProgress = {
  stage: string;
  bytesDone: number;
  bytesTotal?: number | null;
  percent: number;
};

type LocalModelVariant = 'auto' | 'fp32' | 'int8';

type LocalModelStatus = {
  installed: boolean;
  loaded: boolean;
  executionProvider?: string | null;
  activeVariant?: 'fp32' | 'int8';
  loadedVariant?: 'fp32' | 'int8' | null;
  recommendedVariant?: 'fp32' | 'int8';
  variants?: {
    fp32?: { installed: boolean };
    int8?: { installed: boolean };
  };
  downloading: boolean;
  progress?: LocalModelProgress | null;
  gpuName?: string | null;
  gpuVramMb?: number | null;
  error?: string | null;
};

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** Download/status card for an on-demand local model served at /api/voice/<endpoint>/{status,install}. */
function LocalModelCard({
  endpoint,
  title,
  variant,
  onVariantChange,
  sizeHints,
}: {
  endpoint: 'kokoro' | 'parakeet';
  title: string;
  variant: LocalModelVariant;
  onVariantChange: (v: LocalModelVariant) => void;
  sizeHints: { fp32: string; int8: string };
}) {
  const [st, setSt] = useState<LocalModelStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const refresh = React.useCallback(async () => {
    try {
      const res = await fetch(`/api/voice/${endpoint}/status`);
      if (res.ok) setSt((await res.json()) as LocalModelStatus);
    } catch {
      // ignore
    }
  }, [endpoint]);

  React.useEffect(() => {
    void refresh();
  }, [refresh]);

  React.useEffect(() => {
    if (!busy && !st?.downloading) return;
    const id = window.setInterval(() => {
      void refresh();
    }, 400);
    return () => window.clearInterval(id);
  }, [busy, st?.downloading, refresh]);

  const effectiveVariant: 'fp32' | 'int8' =
    variant === 'int8' || variant === 'fp32'
      ? variant
      : (st?.activeVariant ?? st?.recommendedVariant ?? 'int8');
  const variantInstalled = st?.variants ? !!st.variants[effectiveVariant]?.installed : !!st?.installed;
  const variantLoaded = !!st?.loaded && (!st.loadedVariant || st.loadedVariant === effectiveVariant);

  const install = async () => {
    setBusy(true);
    setErr(null);
    try {
      const res = await fetch(`/api/voice/${endpoint}/install?variant=${effectiveVariant}`, { method: 'POST' });
      if (!res.ok) {
        setErr((await res.text()) || `HTTP ${res.status}`);
      } else {
        setSt((await res.json()) as LocalModelStatus);
      }
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      void refresh();
    }
  };

  const prog = st?.progress;
  const isDownloading = busy || !!st?.downloading;

  return (
    <div className="col-span-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <div className="min-w-0">
          <p className="font-medium text-ink">{title}</p>
          <p className="text-[10px] text-muted">
            {st
              ? st.gpuName
                ? `GPU: ${st.gpuName} (${st.gpuVramMb ?? 0} MB)`
                : 'No dedicated GPU (CPU · INT8 recommended)'
              : 'Checking hardware…'}
            {variantInstalled
              ? variantLoaded
                ? ` · Ready (${effectiveVariant.toUpperCase()} · ${st?.executionProvider ?? 'CPU'})`
                : ` · ${effectiveVariant.toUpperCase()} downloaded (loads on first use)`
              : ` · ${effectiveVariant.toUpperCase()} not downloaded (${sizeHints[effectiveVariant]})`}
          </p>
        </div>
        <div className="flex items-center gap-1.5 shrink-0">
          <select
            value={variant}
            onChange={(e) => onVariantChange(e.target.value as LocalModelVariant)}
            title="Model precision (INT8 is smaller and runs on CPU without a dedicated GPU)"
            className="bg-paper border border-line rounded px-1.5 py-1 text-[10px] text-ink"
          >
            <option value="auto">
              Auto ({(st?.recommendedVariant ?? 'int8').toUpperCase()})
            </option>
            <option value="int8">INT8 (CPU / low-resource)</option>
            <option value="fp32">FP32 (Full / GPU)</option>
          </select>
          {!variantInstalled && (
            <button
              type="button"
              disabled={isDownloading}
              onClick={() => void install()}
              className="rounded border border-line bg-paper px-2 py-1 text-[10px] font-medium text-ink hover:border-azure cursor-pointer disabled:opacity-40"
            >
              {isDownloading ? 'Downloading…' : `Download ${effectiveVariant.toUpperCase()}`}
            </button>
          )}
        </div>
      </div>
      {isDownloading && (
        <div className="space-y-1">
          <div className="flex items-center justify-between text-[10px] text-muted">
            <span>{prog?.stage ?? 'Starting download…'}</span>
            <span className="font-mono">
              {prog?.bytesTotal
                ? `${formatMb(prog.bytesDone)} / ${formatMb(prog.bytesTotal)} · ${prog.percent}%`
                : `${prog?.percent ?? 0}%`}
            </span>
          </div>
          <div className="h-1.5 w-full rounded-full bg-paper overflow-hidden border border-line">
            <div
              className="h-full bg-azure transition-all duration-200"
              style={{ width: `${Math.max(2, prog?.percent ?? 0)}%` }}
            />
          </div>
        </div>
      )}
      {(err || st?.error) && <p className="text-[10px] text-red-500">{err ?? st?.error}</p>}
    </div>
  );
}

/** Lets the user pick any installed Kokoro, Windows OneCore/SAPI, Gemini, or OpenAI neural TTS voice. */
function TtsVoiceSelect({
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
    <div className="col-span-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted space-y-1">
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

/** Direct REST API keys for fast online STT/Talking (DPAPI-encrypted in workspace/secrets). */
function VoiceKeysCard({ version }: { version: unknown }) {
  const [keys, setKeys] = useState<VoiceKeysStatus | null>(null);
  const [provider, setProvider] = useState<VoiceKeyProvider>('groq');
  const [apiKey, setApiKey] = useState('');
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
        body: JSON.stringify({ provider, apiKey }),
      });
      if (!res.ok) throw new Error(await res.text());
      setKeys((await res.json()) as VoiceKeysStatus);
      setApiKey('');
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

  return (
    <div className="col-span-2 rounded-lg border border-line bg-card p-2 space-y-1.5 text-[11px]">
      <div className="flex items-center justify-between gap-2">
        <span className="font-medium text-ink">Direct API Keys (Fast online STT / Talking)</span>
        <div className="flex items-center gap-1.5 text-[10px]">
          {(['groq', 'gemini', 'openai', 'anthropic'] as VoiceKeyProvider[]).map((p) => {
            const st = keys?.[p];
            return (
              <span
                key={p}
                className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 border ${
                  st?.configured
                    ? 'border-emerald-500/40 bg-emerald-500/10 text-emerald-700'
                    : 'border-line bg-paper text-muted'
                }`}
              >
                {p}
                {st?.configured ? ` (${st.source})` : ''}
                {st?.source === 'saved' && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void clearKey(p)}
                    title={`Forget saved ${p} key`}
                    className="ml-0.5 hover:text-red-700 cursor-pointer"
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
          className="bg-paper border border-line rounded px-1.5 py-1 text-xs text-ink"
        >
          <option value="groq">Groq</option>
          <option value="gemini">Gemini</option>
          <option value="openai">OpenAI</option>
          <option value="anthropic">Anthropic (Claude)</option>
        </select>
        <input
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={
            provider === 'groq'
              ? 'gsk_… (GROQ_API_KEY)'
              : provider === 'gemini'
                ? 'AIza… (GEMINI_API_KEY)'
                : provider === 'anthropic'
                  ? 'sk-ant-… (ANTHROPIC_API_KEY)'
                  : 'sk-… (OPENAI_API_KEY)'
          }
          autoComplete="off"
          className="flex-1 min-w-0 bg-paper border border-line rounded px-2 py-1 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure"
        />
        <button
          type="button"
          disabled={busy || !apiKey.trim()}
          onClick={() => void saveKey()}
          className="shrink-0 text-[11px] font-semibold rounded px-2.5 py-1 border border-line bg-paper hover:bg-card text-ink disabled:opacity-40 cursor-pointer"
        >
          Save
        </button>
      </div>
      {note && <p className={`text-[10px] ${note.ok ? 'text-emerald-700' : 'text-red-700'}`}>{note.text}</p>}
      <p className="text-[10px] text-muted">
        {keys?.groq?.configured || keys?.gemini?.configured || keys?.openai?.configured
          ? 'Direct API key ready for fast (<1s) online STT when STT provider is Auto or that provider.'
          : 'No direct key set — Auto uses the AGY CLI (~7–9s/clip). Add a free Groq/Gemini key for faster STT.'}
      </p>
    </div>
  );
}

/** Color theme: applies instantly, remembered on this device (app/layout.tsx re-applies it before first paint). */
function ThemeSelect() {
  const [theme, setTheme] = useState(() => (typeof document === 'undefined' ? '' : document.documentElement.dataset.theme ?? ''));
  const pick = (t: string) => {
    setTheme(t);
    if (t) document.documentElement.dataset.theme = t;
    else delete document.documentElement.dataset.theme;
    try {
      localStorage.setItem('relie-theme', t);
    } catch {}
  };
  return (
    <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
      Theme
      <select value={theme} onChange={(e) => pick(e.target.value)} className="bg-paper border border-line rounded px-1 text-xs text-ink">
        <option value="">Beige (default)</option>
        <option value="navy">Midnight Navy</option>
        <option value="soft-blue">Midnight Day (Soft Blue)</option>
      </select>
    </label>
  );
}
