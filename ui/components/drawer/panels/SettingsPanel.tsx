'use client';

import React, { useState } from 'react';
import { useApi, input } from '../shared';
import Checks from '../../settings/Checks';
import Integrations from '../../settings/Integrations';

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
};

export const CLAUDE_MODELS: { id: string; label: string }[] = [
  { id: '', label: 'Default (CLI)' },
  { id: 'opus', label: 'Opus 5.5' },
  { id: 'sonnet', label: 'Sonnet 5.5' },
  { id: 'haiku', label: 'Haiku' },
];

export const AGY_MODELS: { id: string; label: string }[] = [
  { id: '', label: 'Default (CLI)' },
  { id: 'gemini-4-argon-high', label: 'Gemini 4 Argon (High)' },
  { id: 'gemini-4-argon-medium', label: 'Gemini 4 Argon (Med)' },
  { id: 'gemini-4-argon-low', label: 'Gemini 4 Argon (Low)' },
  { id: 'gemini-3.8-flash-high', label: 'Gemini 3.8 Flash (High)' },
  { id: 'gemini-3.8-flash-medium', label: 'Gemini 3.8 Flash (Med)' },
  { id: 'gemini-3.8-flash-low', label: 'Gemini 3.8 Flash (Low)' },
  { id: 'claude-opus-5-5-high', label: 'Claude Opus 5.5 (High)' },
  { id: 'claude-opus-5-5-medium', label: 'Claude Opus 5.5 (Med)' },
  { id: 'claude-sonnet-5-5-high', label: 'Claude Sonnet 5.5 (High)' },
  { id: 'claude-sonnet-5-5-medium', label: 'Claude Sonnet 5.5 (Med)' },
  { id: 'gpt-oss-120b-medium', label: 'GPT-OSS 120B (Med)' },
];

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
                  </label>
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
        <label className="flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-1.5 text-[11px] text-muted">
          Voice language (auto = detect; or es, en, …)
          <input value={draft.voiceLang} onChange={(e) => setDraft({ ...draft, voiceLang: e.target.value.trim().toLowerCase() })} className="w-16 bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink text-right" />
        </label>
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
