'use client';

import React, { useState } from 'react';
import { useApi, input } from '../shared';
import Checks from '../../settings/Checks';
import Integrations from '../../settings/Integrations';
import { useModels, refreshAgyModels } from '../../../lib/models';
import { speakText, type SttProvider, type TtsProvider } from '../../../lib/voice';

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
  ttsProvider: TtsProvider;
  ttsRate: number;
  talkingEnabled: boolean;
  talkingEngine: 'agy' | 'claude';
  talkingModel: string;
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
    const res = await fetch('/api/settings', { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(draft) });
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
                onChange={(e) => setDraft({ ...draft, sttProvider: e.target.value as SttProvider })}
                className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink"
              >
                <option value="auto">Auto (AGY → Whisper)</option>
                <option value="agy">AGY Online</option>
                <option value="whisper">Local Whisper</option>
                <option value="browser">Browser Speech</option>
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
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
              STT model (AGY)
              <select
                value={draft.sttModel ?? ''}
                onChange={(e) => setDraft({ ...draft, sttModel: e.target.value })}
                className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink"
              >
                <option value="">Default (gemini-3.8-flash-low)</option>
                {AGY_MODELS.filter((m) => m.id).map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
                {draft.sttModel && !AGY_MODELS.some((m) => m.id === draft.sttModel) && (
                  <option value={draft.sttModel}>{draft.sttModel}</option>
                )}
              </select>
            </label>
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
              TTS output
              <select
                value={draft.ttsProvider || 'browser'}
                onChange={(e) => setDraft({ ...draft, ttsProvider: e.target.value as TtsProvider })}
                className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink"
              >
                <option value="browser">Browser / WebView Voices</option>
                <option value="windows">Windows SAPI (Server)</option>
                <option value="off">Off</option>
              </select>
            </label>
            <div className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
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
                      provider: draft.ttsProvider || 'browser',
                      rate: draft.ttsRate ?? 1.05,
                      lang: draft.voiceLang,
                    })
                  }
                  className="rounded border border-line px-1.5 py-0.5 text-[10px] text-ink hover:bg-paper cursor-pointer"
                >
                  Test
                </button>
              </div>
            </div>
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted col-span-2">
              <div>
                <p className="font-medium text-ink">Talking Agent (auto-narrate events)</p>
                <p className="text-[10px] text-muted font-normal">
                  Summarizes finished agents, approvals &amp; reminders aloud using a cheap model.
                </p>
              </div>
              <input
                type="checkbox"
                checked={!!draft.talkingEnabled}
                onChange={(e) => setDraft({ ...draft, talkingEnabled: e.target.checked })}
                className="w-4 h-4 accent-azure cursor-pointer"
              />
            </label>
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
              Talking engine
              <select
                value={draft.talkingEngine || 'agy'}
                onChange={(e) => setDraft({ ...draft, talkingEngine: e.target.value as 'agy' | 'claude', talkingModel: '' })}
                className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink"
              >
                <option value="agy">agy (Flash / Hydrogen)</option>
                <option value="claude">claude (Haiku)</option>
              </select>
            </label>
            <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
              Talking model
              <select
                value={draft.talkingModel ?? ''}
                onChange={(e) => setDraft({ ...draft, talkingModel: e.target.value })}
                className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink max-w-[170px]"
              >
                <option value="">
                  {draft.talkingEngine === 'claude' ? 'Default (haiku)' : 'Default (gemini-3.8-flash-low)'}
                </option>
                {(draft.talkingEngine === 'claude' ? CLAUDE_MODELS : AGY_MODELS)
                  .filter((m) => m.id)
                  .map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.label}
                    </option>
                  ))}
                {draft.talkingModel &&
                  !(draft.talkingEngine === 'claude' ? CLAUDE_MODELS : AGY_MODELS).some((m) => m.id === draft.talkingModel) && (
                    <option value={draft.talkingModel}>{draft.talkingModel}</option>
                  )}
              </select>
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
