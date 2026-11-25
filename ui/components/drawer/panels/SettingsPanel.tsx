'use client';

import React, { useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, RotateCcw, Search, Shield, Sparkles, Volume2, X, Zap } from 'lucide-react';
import { useApi, input } from '../shared';
import Checks from '../../settings/Checks';
import Integrations from '../../settings/Integrations';
import LocalModelCard from '../../settings/LocalModelCard';
import ThemeSelect from '../../settings/ThemeSelect';
import TtsVoiceSelect from '../../settings/TtsVoiceSelect';
import ViewModeToggle, { type ViewMode } from '../../settings/ViewModeToggle';
import VoiceKeysCard from '../../settings/VoiceKeysCard';
import { SETTINGS_REGISTRY, SETTINGS_TABS, type SettingsEntry } from '../../settings/settingsRegistry';
import {
  ALL_TTS_PROVIDERS,
  DIRECT_STT_MODELS,
  type Settings,
  type SettingsInfo,
  type SettingsTabId,
} from '../../settings/types';
import { useModels, refreshAgyModels } from '../../../lib/models';
import { speakText, type SttProvider, type TtsProvider } from '../../../lib/voice';

export type { Settings };

const sectionHeading = 'text-[11px] uppercase tracking-wider font-bold text-apricot';

type NumericBounds = { min: number; max: number };

const NUMBER_BOUNDS: Partial<Record<keyof Settings, NumericBounds>> = {
  workMin: { min: 5, max: 240 },
  pauseMin: { min: 1, max: 60 },
  snoozeMin: { min: 1, max: 60 },
  graceMin: { min: 0, max: 30 },
  agentTimeoutMin: { min: 1, max: 120 },
  newPerDay: { min: 0, max: 500 },
  newPerSession: { min: 1, max: 200 },
  sessionCards: { min: 1, max: 500 },
};

const TAB_KEYS: Record<SettingsTabId, (keyof Settings)[]> = {
  general: ['workMin', 'pauseMin', 'snoozeMin', 'graceMin'],
  agents: ['engine', 'claudeModel', 'agyModel', 'permissionMode', 'agentTimeoutMin'],
  voice: [
    'voiceLang',
    'sttProvider',
    'sttModel',
    'sttVariant',
    'ttsProvider',
    'ttsProviders',
    'ttsVariant',
    'ttsVoice',
    'ttsRate',
    'talkingEnabled',
    'talkingEngine',
    'talkingModel',
  ],
  learn: ['newPerDay', 'newPerSession', 'sessionCards'],
  integrations: [],
  programs: [],
};

const PERMISSION_OPTIONS: {
  id: Settings['permissionMode'];
  title: string;
  badge: string;
  description: string;
  Icon: React.ComponentType<{ className?: string }>;
}[] = [
  {
    id: 'acceptEdits',
    title: 'Safe (acceptEdits)',
    badge: 'Default',
    description: 'Edits in workspace & linked folders; anything else asks you in the agent.',
    Icon: Shield,
  },
  {
    id: 'auto',
    title: 'Auto (classifier)',
    badge: 'Smart',
    description: "Claude's classifier approves or refuses each action; works where policy blocks bypass.",
    Icon: Sparkles,
  },
  {
    id: 'bypassPermissions',
    title: 'Unrestricted (Bypass)',
    badge: 'No prompts',
    description: 'Runs with --dangerously-skip-permissions. Never stalls on external tool prompts.',
    Icon: Zap,
  },
];

function clampSetting(key: keyof Settings, raw: number): number {
  const bounds = NUMBER_BOUNDS[key];
  const safe = Number.isFinite(raw) ? Math.round(raw) : bounds?.min ?? 0;
  if (!bounds) return safe;
  return Math.min(bounds.max, Math.max(bounds.min, safe));
}

function isTabDirty(tab: SettingsTabId, draft: Settings, saved: Settings): boolean {
  return TAB_KEYS[tab].some((k) => JSON.stringify(draft[k]) !== JSON.stringify(saved[k]));
}

export default function SettingsPanel({
  version,
  viewMode,
  onChangeViewMode,
  onNavigateHub,
}: {
  version: unknown;
  viewMode?: ViewMode;
  onChangeViewMode?: (m: ViewMode) => void;
  onNavigateHub?: (hubId: string) => void;
}) {
  const { claude: CLAUDE_MODELS, agy: AGY_MODELS } = useModels();
  const [activeTab, setActiveTab] = useState<SettingsTabId>('general');
  const [query, setQuery] = useState('');
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const [voiceAdvancedOpen, setVoiceAdvancedOpen] = useState(false);
  const [modelsNote, setModelsNote] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [localViewMode, setLocalViewMode] = useState<ViewMode>(() => {
    if (typeof window === 'undefined') return 'cockpit';
    try {
      const saved = localStorage.getItem('relie_view_mode');
      return saved === 'office' || saved === 'cockpit' ? saved : 'cockpit';
    } catch {
      return 'cockpit';
    }
  });

  const info = useApi<SettingsInfo | null>('/api/settings', version, null);
  const [edits, setEdits] = useState<Partial<Settings>>({});
  const [ws, setWs] = useState('');
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const searchResults = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return [];
    return SETTINGS_REGISTRY.filter(
      (entry) =>
        entry.title.toLowerCase().includes(q) ||
        entry.description.toLowerCase().includes(q) ||
        entry.id.toLowerCase().includes(q) ||
        entry.keywords.some((kw) => kw.toLowerCase().includes(q)),
    );
  }, [query]);

  if (!info) return <p className="p-5 text-xs text-muted">Loading…</p>;

  const draft: Settings = { ...info.settings, ...edits };
  const setDraft = (next: Settings) => {
    setEdits({ ...edits, ...next });
    if (msg) setMsg(null);
  };
  const setBoundedNumber = (key: keyof Settings, value: string) => {
    const parsed = Number(value);
    if (Number.isNaN(parsed)) return;
    setDraft({ ...draft, [key]: clampSetting(key, parsed) });
  };

  const say = (ok: boolean, text: string) => setMsg({ ok, text });
  const changed = JSON.stringify(draft) !== JSON.stringify(info.settings);

  const save = async () => {
    setSaving(true);
    try {
      // Do-not-disturb is toggled on the robot face; don't send back a stale copy of it from this form.
      const body: Record<string, unknown> = { ...draft };
      delete body.talkingDnd;
      const res = await fetch('/api/settings', {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      });
      if (res.ok) {
        setEdits({});
        say(true, 'Saved.');
      } else {
        say(false, await res.text());
      }
    } finally {
      setSaving(false);
    }
  };

  const discard = () => {
    setEdits({});
    setMsg(null);
  };

  const chooseWorkspace = async () => {
    const res = await fetch('/api/settings/workspace', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path: ws }),
    });
    if (res.ok) {
      say(true, 'Restart Relie to switch. Your current workspace stays where it is (copy its files over first to keep them).');
    } else {
      say(false, await res.text());
    }
  };

  const jumpToSetting = (entry: SettingsEntry) => {
    setQuery('');
    setActiveTab(entry.tab);
    if (entry.id === 'stt-model' || entry.id === 'voice-keys' || entry.id === 'kokoro-local') {
      setVoiceAdvancedOpen(true);
    }
    setHighlightId(entry.id);
    window.setTimeout(() => {
      document.getElementById(entry.id)?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    }, 50);
    window.setTimeout(() => {
      setHighlightId((prev) => (prev === entry.id ? null : prev));
    }, 1800);
  };

  const ringIfTarget = (id: string) =>
    highlightId === id ? 'ring-2 ring-azure/70 rounded-xl transition-shadow' : '';

  const primaryTtsProvider: TtsProvider = draft.ttsProvider || 'windows';
  const showParakeetCard =
    draft.sttProvider === 'parakeet' || draft.sttProvider === 'auto' || !draft.sttProvider;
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

  const showStickySaveBar =
    changed || msg !== null || ['general', 'agents', 'voice', 'learn'].includes(activeTab);

  return (
    <div className="flex flex-col flex-1 min-h-0">
      {/* Fixed Search + 6 Tabs */}
      <div className="shrink-0 px-5 pt-4 pb-3 bg-white/[0.03] border-b border-line space-y-2.5">
        <div className="relative">
          <Search className="w-3.5 h-3.5 text-muted absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search settings (theme, permission, parakeet, work clock…)"
            aria-label="Search settings"
            className={`${input} pl-8 pr-7`}
          />
          {query && (
            <button
              type="button"
              onClick={() => setQuery('')}
              aria-label="Clear search"
              className="absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-ink cursor-pointer"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          )}
        </div>

        <div role="tablist" aria-label="Settings sections" className="flex flex-wrap gap-1">
          {SETTINGS_TABS.map((tab) => {
            const active = activeTab === tab.id && !query.trim();
            const dirty = isTabDirty(tab.id, draft, info.settings);
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => {
                  setQuery('');
                  setActiveTab(tab.id);
                }}
                className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[11px] font-semibold transition cursor-pointer ${
                  active
                    ? 'bg-azure-soft text-azure border border-azure-line'
                    : 'text-muted hover:text-ink hover:bg-card border border-transparent'
                }`}
              >
                <span>{tab.label}</span>
                {dirty && (
                  <span
                    className="w-1.5 h-1.5 rounded-full bg-apricot shrink-0"
                    title="Unsaved changes in this tab"
                    aria-label="Unsaved changes"
                  />
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Main Body */}
      <div className="flex-1 min-h-0 overflow-y-auto px-5 py-4 space-y-5">
        {query.trim() ? (
          <section className="space-y-2">
            <p className="text-[11px] text-muted">
              {searchResults.length} {searchResults.length === 1 ? 'match' : 'matches'} for &ldquo;{query.trim()}&rdquo;
            </p>
            {searchResults.length === 0 ? (
              <div className="rounded-xl border border-line bg-card p-4 text-center text-xs text-muted">
                No settings match that search. Try &ldquo;theme&rdquo;, &ldquo;permission&rdquo;, &ldquo;voice&rdquo;, or &ldquo;cards&rdquo;.
              </div>
            ) : (
              <div className="space-y-1.5">
                {searchResults.map((entry) => {
                  const tabLabel = SETTINGS_TABS.find((t) => t.id === entry.tab)?.label ?? entry.tab;
                  return (
                    <button
                      key={entry.id}
                      type="button"
                      onClick={() => jumpToSetting(entry)}
                      className="w-full text-left rounded-xl border border-line bg-card hover:bg-paper hover:border-azure-line px-3 py-2 transition cursor-pointer"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-xs font-semibold text-ink">{entry.title}</span>
                        <span className="text-[10px] font-medium uppercase tracking-wider px-1.5 py-0.5 rounded bg-paper border border-line text-muted shrink-0">
                          {tabLabel}
                        </span>
                      </div>
                      <p className="text-[11px] text-muted mt-0.5">{entry.description}</p>
                    </button>
                  );
                })}
              </div>
            )}
          </section>
        ) : (
          <>
            {/* TAB 1: GENERAL */}
            {activeTab === 'general' && (
              <div className="space-y-5">
                <section id="workspace" className={`space-y-1.5 ${ringIfTarget('workspace')}`}>
                  <h3 className={sectionHeading}>Workspace</h3>
                  <p className="text-[11px] text-muted">
                    Your documents, study material, database, secrets and private plugins live in{' '}
                    <code className="text-ink">{info.workspace}</code>
                    {info.nextWorkspace && info.nextWorkspace !== info.workspace && (
                      <>
                        {' '}
                        (next start: <code className="text-ink">{info.nextWorkspace}</code>)
                      </>
                    )}
                    .
                  </p>
                  <div className="flex gap-2">
                    <input
                      value={ws}
                      onChange={(e) => setWs(e.target.value)}
                      placeholder="Use another folder, e.g. C:\Users\you\Documents\Relie"
                      className={input}
                    />
                    <button
                      type="button"
                      onClick={chooseWorkspace}
                      disabled={!ws.trim()}
                      className="shrink-0 text-xs font-semibold rounded-xl px-3 bg-card border border-line hover:bg-paper disabled:opacity-40 cursor-pointer disabled:cursor-default"
                    >
                      Use
                    </button>
                  </div>
                </section>

                <section className="space-y-2">
                  <h3 className={sectionHeading}>Appearance &amp; Layout</h3>
                  <div id="theme" className={ringIfTarget('theme')}>
                    <ThemeSelect />
                  </div>
                  <div id="office-mode" className={ringIfTarget('office-mode')}>
                    <ViewModeToggle
                      viewMode={viewMode ?? localViewMode}
                      onChangeViewMode={(m) => {
                        setLocalViewMode(m);
                        onChangeViewMode?.(m);
                      }}
                    />
                  </div>
                </section>

                <section className="space-y-2">
                  <div className="flex items-center justify-between">
                    <h3 className={sectionHeading}>Work Clock</h3>
                    <span className="text-[10px] text-faint">Bounded minutes</span>
                  </div>
                  <div className="grid grid-cols-2 gap-2">
                    {(
                      [
                        { id: 'work-block', key: 'workMin', label: 'Work block', hint: '5–240 min' },
                        { id: 'pause', key: 'pauseMin', label: 'Pause', hint: '1–60 min' },
                        { id: 'snooze', key: 'snoozeMin', label: '+ snooze', hint: '1–60 min' },
                        { id: 'grace', key: 'graceMin', label: 'Prompt waits', hint: '0–30 min' },
                      ] as const
                    ).map((item) => {
                      const bounds = NUMBER_BOUNDS[item.key]!;
                      return (
                        <label
                          key={item.key}
                          id={item.id}
                          className={`flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget(item.id)}`}
                        >
                          <div className="min-w-0">
                            <div className="font-medium text-ink truncate">{item.label}</div>
                            <div className="text-[10px] text-faint">{item.hint}</div>
                          </div>
                          <input
                            type="number"
                            min={bounds.min}
                            max={bounds.max}
                            value={draft[item.key] as number}
                            onChange={(e) => setBoundedNumber(item.key, e.target.value)}
                            className="w-16 bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink text-right focus:outline-none focus:border-azure"
                          />
                        </label>
                      );
                    })}
                  </div>
                </section>
              </div>
            )}

            {/* TAB 2: AGENTS */}
            {activeTab === 'agents' && (
              <div className="space-y-5">
                <section className="space-y-2">
                  <h3 className={sectionHeading}>Engine &amp; Models</h3>
                  <div className="space-y-2">
                    <label
                      id="engine"
                      className={`flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('engine')}`}
                    >
                      <div>
                        <div className="font-medium text-ink">Default engine</div>
                        <div className="text-[10px] text-faint">CLI runner used for new agent sessions</div>
                      </div>
                      <select
                        value={draft.engine}
                        onChange={(e) => setDraft({ ...draft, engine: e.target.value as Settings['engine'] })}
                        className="bg-paper border border-line rounded px-2 py-1 text-xs text-ink"
                      >
                        <option value="claude">claude</option>
                        <option value="agy">agy</option>
                      </select>
                    </label>

                    <label
                      id="claude-model"
                      className={`flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('claude-model')}`}
                    >
                      <span className="font-medium text-ink">Claude model</span>
                      <select
                        value={draft.claudeModel ?? ''}
                        onChange={(e) => setDraft({ ...draft, claudeModel: e.target.value })}
                        className="bg-paper border border-line rounded px-2 py-1 text-xs text-ink max-w-[230px]"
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

                    <div
                      id="agy-model"
                      className={`flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('agy-model')}`}
                    >
                      <span className="font-medium text-ink">AGY model</span>
                      <div className="flex items-center gap-1.5 min-w-0">
                        <select
                          value={draft.agyModel ?? ''}
                          onChange={(e) => setDraft({ ...draft, agyModel: e.target.value })}
                          className="bg-paper border border-line rounded px-2 py-1 text-xs text-ink max-w-[210px]"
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
                          className="shrink-0 rounded border border-line px-1.5 py-1 text-[10px] text-muted hover:text-ink cursor-pointer"
                        >
                          ↻
                        </button>
                      </div>
                    </div>
                    {modelsNote && <p className="-mt-1 text-[10px] text-muted">{modelsNote}</p>}
                  </div>
                </section>

                <section id="permission-mode" className={`space-y-2 ${ringIfTarget('permission-mode')}`}>
                  <div className="flex items-center justify-between">
                    <h3 className={sectionHeading}>Permission Mode (Claude)</h3>
                    <span className="text-[10px] text-faint">Tool approval policy</span>
                  </div>
                  <div role="radiogroup" aria-label="Permission mode" className="grid grid-cols-1 gap-1.5">
                    {PERMISSION_OPTIONS.map(({ id, title, badge, description, Icon }) => {
                      const active = (draft.permissionMode || 'acceptEdits') === id;
                      return (
                        <button
                          key={id}
                          type="button"
                          role="radio"
                          aria-checked={active}
                          onClick={() => setDraft({ ...draft, permissionMode: id })}
                          className={`flex items-start gap-2.5 rounded-xl border px-3 py-2 text-left transition cursor-pointer ${
                            active
                              ? 'border-azure bg-azure-soft/60 ring-1 ring-azure/40'
                              : 'border-line bg-card hover:bg-paper hover:border-azure-line'
                          }`}
                        >
                          <Icon className={`w-4 h-4 mt-0.5 shrink-0 ${active ? 'text-azure' : 'text-muted'}`} />
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center justify-between gap-2">
                              <span className="text-xs font-semibold text-ink">{title}</span>
                              <span
                                className={`text-[10px] px-1.5 py-0.5 rounded font-medium ${
                                  active ? 'bg-azure/15 text-azure' : 'bg-paper text-faint border border-line'
                                }`}
                              >
                                {badge}
                              </span>
                            </div>
                            <p className="text-[11px] text-muted mt-0.5 leading-snug">{description}</p>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </section>

                <section className="space-y-2">
                  <h3 className={sectionHeading}>Safety Limits</h3>
                  <label
                    id="agent-timeout"
                    className={`flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('agent-timeout')}`}
                  >
                    <div>
                      <div className="font-medium text-ink">Agent idle limit</div>
                      <div className="text-[10px] text-faint">Minutes without output before stopping (1–120 min)</div>
                    </div>
                    <input
                      type="number"
                      min={NUMBER_BOUNDS.agentTimeoutMin!.min}
                      max={NUMBER_BOUNDS.agentTimeoutMin!.max}
                      value={draft.agentTimeoutMin}
                      onChange={(e) => setBoundedNumber('agentTimeoutMin', e.target.value)}
                      className="w-16 bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink text-right focus:outline-none focus:border-azure"
                    />
                  </label>
                </section>
              </div>
            )}

            {/* TAB 3: VOICE */}
            {activeTab === 'voice' && (
              <div className="space-y-4">
                <section className="space-y-2">
                  <div className="flex items-center gap-1.5">
                    <Volume2 className="w-3.5 h-3.5 text-apricot" />
                    <h3 className={sectionHeading}>Speech &amp; Narration</h3>
                  </div>

                  <div className="grid grid-cols-2 gap-2">
                    <label
                      id="stt-provider"
                      className={`flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('stt-provider')}`}
                    >
                      <span className="font-medium text-ink">STT provider</span>
                      <select
                        value={draft.sttProvider || 'auto'}
                        onChange={(e) =>
                          setDraft({ ...draft, sttProvider: e.target.value as SttProvider, sttModel: '' })
                        }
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

                    <label
                      id="voice-lang"
                      className={`flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('voice-lang')}`}
                    >
                      <span className="font-medium text-ink">Voice language</span>
                      <input
                        value={draft.voiceLang}
                        onChange={(e) => setDraft({ ...draft, voiceLang: e.target.value.trim().toLowerCase() })}
                        placeholder="auto / es / en"
                        className="w-20 bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink text-right"
                      />
                    </label>

                    <label
                      id="tts-providers"
                      className={`col-span-2 flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('tts-providers')}`}
                    >
                      <span className="font-medium text-ink">TTS provider</span>
                      <select
                        value={primaryTtsProvider}
                        onChange={(e) => {
                          const next = e.target.value as TtsProvider;
                          setDraft({
                            ...draft,
                            ttsProvider: next,
                            ttsProviders: next === 'off' ? [] : [next],
                            ttsVoice: '',
                          });
                        }}
                        className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink max-w-[230px]"
                      >
                        <option value="off">Off</option>
                        {ALL_TTS_PROVIDERS.map((p) => (
                          <option key={p.id} value={p.id}>
                            {p.label}
                          </option>
                        ))}
                      </select>
                    </label>

                    {primaryTtsProvider !== 'off' && (
                      <div id="tts-voice" className={`col-span-2 ${ringIfTarget('tts-voice')}`}>
                        <TtsVoiceSelect
                          provider={primaryTtsProvider}
                          value={draft.ttsVoice ?? ''}
                          onChange={(ttsVoice) => setDraft({ ...draft, ttsVoice })}
                        />
                      </div>
                    )}

                    <div
                      id="tts-rate"
                      className={`col-span-2 flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('tts-rate')}`}
                    >
                      <span className="font-medium text-ink">Speech rate</span>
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
                              provider: primaryTtsProvider,
                              rate: draft.ttsRate ?? 1.05,
                              lang: draft.voiceLang,
                              voice: draft.ttsVoice,
                            })
                          }
                          className="rounded border border-line px-2 py-0.5 text-[10px] font-medium text-ink hover:bg-paper cursor-pointer"
                        >
                          Test
                        </button>
                      </div>
                    </div>

                    <label
                      id="talking-agent"
                      className={`col-span-2 flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted cursor-pointer ${ringIfTarget('talking-agent')}`}
                    >
                      <div>
                        <p className="font-medium text-ink">Talking Agent (auto-narrate events)</p>
                        <p className="text-[10px] text-muted font-normal">
                          Summarizes finished agents, approvals &amp; reminders aloud using your TTS provider.
                        </p>
                      </div>
                      <input
                        type="checkbox"
                        checked={!!draft.talkingEnabled}
                        onChange={(e) => setDraft({ ...draft, talkingEnabled: e.target.checked })}
                        className="w-4 h-4 accent-azure cursor-pointer shrink-0"
                      />
                    </label>
                  </div>
                </section>

                {/* Progressive Disclosure: Local Models & Advanced Audio */}
                <section className="space-y-2">
                  <button
                    type="button"
                    onClick={() => setVoiceAdvancedOpen((o) => !o)}
                    aria-expanded={voiceAdvancedOpen}
                    className="w-full flex items-center justify-between rounded-xl border border-line bg-card hover:bg-paper px-3 py-2 text-left transition cursor-pointer"
                  >
                    <div>
                      <div className="text-xs font-semibold text-ink">Local models, API keys &amp; advanced audio</div>
                      <div className="text-[10px] text-muted">
                        Parakeet/Kokoro downloads, STT model override, Talking LLM, and provider keys
                      </div>
                    </div>
                    {voiceAdvancedOpen ? (
                      <ChevronDown className="w-4 h-4 text-muted shrink-0" />
                    ) : (
                      <ChevronRight className="w-4 h-4 text-muted shrink-0" />
                    )}
                  </button>

                  {voiceAdvancedOpen && (
                    <div className="grid grid-cols-2 gap-2 pt-1">
                      <label
                        id="stt-model"
                        className={`col-span-2 flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted ${ringIfTarget('stt-model')}`}
                      >
                        <span className="font-medium text-ink">STT model</span>
                        <select
                          value={draft.sttModel ?? ''}
                          onChange={(e) => setDraft({ ...draft, sttModel: e.target.value })}
                          className="bg-paper border border-line rounded px-1.5 py-0.5 text-xs text-ink max-w-[240px]"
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

                      <label className="col-span-2 flex items-center justify-between gap-2 rounded-lg border border-line bg-card px-2.5 py-2 text-[11px] text-muted">
                        <span className="font-medium text-ink">Talking LLM (generates reply text)</span>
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

                      {showParakeetCard && (
                        <div id="parakeet-local" className={`col-span-2 ${ringIfTarget('parakeet-local')}`}>
                          <LocalModelCard
                            endpoint="parakeet"
                            title="Parakeet TDT 0.6B v3 (Local speech-to-text)"
                            variant={(draft.sttVariant as 'auto' | 'fp32' | 'fp16' | 'int8') || 'auto'}
                            onVariantChange={(v) => setDraft({ ...draft, sttVariant: v })}
                            sizeHints={{
                              fp32: '~2.5 GB in workspace/models/parakeet, ~2.7 GB VRAM',
                              fp16: '~1.25 GB in workspace/models/parakeet, ~1.4 GB VRAM',
                              int8: '~640 MB in workspace/models/parakeet, CPU / low-RAM',
                            }}
                          />
                        </div>
                      )}

                      <div id="kokoro-local" className={`col-span-2 ${ringIfTarget('kokoro-local')}`}>
                        <LocalModelCard
                          endpoint="kokoro"
                          title="Kokoro-82M (Local text-to-speech, on-demand)"
                          variant={(draft.ttsVariant as 'auto' | 'fp32' | 'fp16' | 'int8') || 'auto'}
                          onVariantChange={(v) => setDraft({ ...draft, ttsVariant: v })}
                          sizeHints={{
                            fp32: '~340 MB in workspace/models/kokoro, GPU/CPU',
                            fp16: '~170 MB in workspace/models/kokoro, GPU/CPU',
                            int8: '~115 MB in workspace/models/kokoro, CPU / low-RAM',
                          }}
                        />
                      </div>

                      <div id="voice-keys" className={`col-span-2 ${ringIfTarget('voice-keys')}`}>
                        <VoiceKeysCard version={version} />
                      </div>
                    </div>
                  )}
                </section>
              </div>
            )}

            {/* TAB 4: LEARN */}
            {activeTab === 'learn' && (
              <div className="space-y-3">
                <div className="flex items-center justify-between">
                  <h3 className={sectionHeading}>Spaced-Repetition Session Limits</h3>
                  <span className="text-[10px] text-faint">Bounded card counts</span>
                </div>
                <div className="space-y-2">
                  {(
                    [
                      {
                        id: 'new-per-day',
                        key: 'newPerDay',
                        label: 'New cards per day',
                        description: 'Maximum new study cards introduced each day (0–500).',
                      },
                      {
                        id: 'new-per-session',
                        key: 'newPerSession',
                        label: 'New cards per session',
                        description: 'Maximum new cards introduced in a single session (1–200).',
                      },
                      {
                        id: 'session-cards',
                        key: 'sessionCards',
                        label: 'Cards per session',
                        description: 'Total review + new cards in one study session (1–500).',
                      },
                    ] as const
                  ).map((item) => {
                    const bounds = NUMBER_BOUNDS[item.key]!;
                    return (
                      <label
                        key={item.key}
                        id={item.id}
                        className={`flex items-center justify-between gap-3 rounded-xl border border-line bg-card px-3 py-2.5 text-[11px] text-muted ${ringIfTarget(item.id)}`}
                      >
                        <div className="min-w-0">
                          <div className="text-xs font-semibold text-ink">{item.label}</div>
                          <div className="text-[10px] text-muted mt-0.5">{item.description}</div>
                        </div>
                        <input
                          type="number"
                          min={bounds.min}
                          max={bounds.max}
                          value={draft[item.key] as number}
                          onChange={(e) => setBoundedNumber(item.key, e.target.value)}
                          className="w-20 shrink-0 bg-paper border border-line rounded-lg px-2 py-1 text-xs text-ink text-right focus:outline-none focus:border-azure"
                        />
                      </label>
                    );
                  })}
                </div>
              </div>
            )}

            {/* TAB 5: INTEGRATIONS */}
            {activeTab === 'integrations' && (
              <section id="integrations" className={`space-y-2 ${ringIfTarget('integrations')}`}>
                <h3 className={sectionHeading}>Integrations</h3>
                <Integrations version={version} onNavigateHub={onNavigateHub} />
              </section>
            )}

            {/* TAB 6: PROGRAMS */}
            {activeTab === 'programs' && (
              <section id="programs" className={`space-y-2 ${ringIfTarget('programs')}`}>
                <h3 className={sectionHeading}>Programs</h3>
                <Checks />
              </section>
            )}
          </>
        )}
      </div>

      {/* Fixed Discard / Save Preferences Bar */}
      {showStickySaveBar && (
        <div className="shrink-0 px-5 py-3 bg-white/[0.03] border-t border-line flex items-center justify-between gap-2">
          <div className="min-w-0 text-[11px]">
            {msg ? (
              <span className={msg.ok ? 'text-emerald-600 dark:text-emerald-400' : 'text-red-600 dark:text-red-400'}>
                {msg.text}
              </span>
            ) : changed ? (
              <span className="text-apricot font-medium">Unsaved preference changes</span>
            ) : (
              <span className="text-faint">All preferences saved</span>
            )}
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={discard}
              disabled={!changed || saving}
              className="inline-flex items-center gap-1 rounded-xl border border-line bg-card px-3 py-1.5 text-xs font-medium text-muted hover:text-ink hover:bg-paper disabled:opacity-40 cursor-pointer disabled:cursor-default transition"
            >
              <RotateCcw className="w-3 h-3" />
              Discard
            </button>
            <button
              type="button"
              onClick={() => void save()}
              disabled={!changed || saving}
              className="rounded-xl bg-sun hover:bg-sun/85 px-3.5 py-1.5 text-xs font-semibold text-ink disabled:opacity-40 cursor-pointer disabled:cursor-default transition"
            >
              {saving ? 'Saving…' : 'Save preferences'}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
