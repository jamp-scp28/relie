'use client';

import React, { useEffect, useRef, useState } from 'react';
import { Bot, CornerDownLeft, Loader2, Mic, Folder, X, FileText, AtSign, Slash } from 'lucide-react';

import type { Engine } from '../canvas/CanvasDashboard';
import { CLAUDE_MODELS, AGY_MODELS } from '../drawer/panels/SettingsPanel';
import { parseReminder } from '@/lib/remind';
import { askNotifyPermission } from '@/lib/notify';
import { startRecording, transcribe } from '@/lib/voice';
import { suggest, applySuggestion, type Sources } from '@/lib/suggest';

const getJson = (url: string) => fetch(url).then((r) => r.json()).catch(() => ({}));

type Voice = 'idle' | 'recording' | 'transcribing';

interface OmnibarProps {
  onRun: (prompt: string) => Promise<unknown>;
  engine: Engine;
  onEngineChange: (engine: Engine) => void;
  model: string;
  onModelChange: (model: string) => void;
  /** Extra button after Send (the Relie menu). */
  menu?: React.ReactNode;
}

// Other panels (e.g. a file's "Add to task bar") append text to the task bar with this.
export function addToOmnibar(text: string) {
  window.dispatchEvent(new CustomEvent('relie:omnibar-add', { detail: text }));
}

const TAG = /(?:^|\s)(?:p|project):([\p{L}\p{N}_-]+)(?=\s|$)/iu;

export function focusOmnibar() {
  window.dispatchEvent(new CustomEvent('relie:omnibar-focus'));
}

// Each send hires a new agent in the Office and returns right away, so several can work at once.
export default function Omnibar({ onRun, engine, onEngineChange, model, onModelChange, menu }: OmnibarProps) {
  const [query, setQuery] = useState('');
  const [projects, setProjects] = useState<string[]>([]);
  const [showProjectPicker, setShowProjectPicker] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  // What @ and / can complete to; reloaded each time the bar gets focus (all local, cheap).
  const [sources, setSources] = useState<Omit<Sources, 'projects'>>({ links: [], services: [], files: [], linkFiles: {}, commands: [] });
  const [pick, setPick] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const loadSources = () =>
    Promise.all(['/api/links', '/api/services', '/api/library', '/api/shortcuts', '/api/skills'].map(getJson)).then(([l, sv, lib, sc, sk]) =>
      setSources({
        links: (l.links ?? []).map((x: { name: string }) => x.name),
        services: (sv.services ?? []).map((x: { alias: string }) => x.alias),
        files: (lib.documents ?? []).map((d: { path: string }) => d.path),
        linkFiles: {},
        commands: [
          { label: '/remind', hint: 'reminder, no agent', insert: '/remind' },
          ...(sc.shortcuts ?? [])
            .filter((x: { kind: string }) => x.kind === 'prompt')
            .map((x: { label: string; value: string }) => ({ label: `/${x.label}`, hint: 'launchpad', insert: x.value })),
          ...(sk.skills ?? []).map((x: { name: string; pack: string }) => ({ label: `/${x.name}`, hint: `skill · ${x.pack}`, insert: `Use the ${x.name} skill:` })),
        ],
      })
    );

  // Fetched on mount and again when the picker opens, so tags used since then show up.
  const loadProjects = () =>
    fetch('/api/projects')
      .then((r) => r.json())
      .then((data) => {
        if (Array.isArray(data.projects)) setProjects(data.projects);
      })
      .catch(() => {});
  useEffect(() => {
    loadProjects();
  }, []);

  useEffect(() => {
    const add = (e: Event) => {
      const text = (e as CustomEvent<string>).detail;
      setQuery((q) => (q.trim() ? `${q.trimEnd()} ${text} ` : `${text} `));
      inputRef.current?.focus();
    };
    const focus = () => inputRef.current?.focus();
    window.addEventListener('relie:omnibar-add', add);
    window.addEventListener('relie:omnibar-focus', focus);
    return () => {
      window.removeEventListener('relie:omnibar-add', add);
      window.removeEventListener('relie:omnibar-focus', focus);
    };
  }, []);

  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  // Push-to-talk: hold Right Ctrl (anywhere on the page) or the mic button. The mic is open only while held;
  // on release the server transcribes it (Whisper, offline) and the text lands in the task bar to review + Enter.
  const [voice, setVoice] = useState<Voice>('idle');
  const stopRef = useRef<(() => Promise<Float32Array>) | null>(null);
  const startedAt = useRef(0);
  const voiceStart = async () => {
    if (stopRef.current) return;
    setError(null);
    startedAt.current = Date.now();
    const pending = startRecording();
    stopRef.current = () => pending.then((stop) => stop()); // a quick release still closes the mic
    setVoice('recording');
    pending.catch((e: Error) => {
      stopRef.current = null;
      setVoice('idle');
      setError(`Microphone: ${e.message}`);
    });
  };
  const voiceEnd = async (cancel = false) => {
    const stop = stopRef.current;
    if (!stop) return;
    stopRef.current = null;
    const audio = await stop().catch(() => null);
    // a tap shorter than 300 ms is Ctrl, not speech
    if (cancel || !audio || Date.now() - startedAt.current < 300) return setVoice('idle');
    setVoice('transcribing');
    try {
      const text = (await transcribe(audio)).trim();
      if (text) addToOmnibar(text);
      else setNote('No speech heard');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setVoice('idle');
    }
  };
  const voiceRef = useRef({ voiceStart, voiceEnd });
  useEffect(() => {
    voiceRef.current = { voiceStart, voiceEnd };
  });
  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      if (e.code === 'ControlRight' && !e.repeat) voiceRef.current.voiceStart();
      else if (e.code !== 'ControlRight' && stopRef.current) voiceRef.current.voiceEnd(true); // Ctrl+key shortcut
    };
    const up = (e: KeyboardEvent) => e.code === 'ControlRight' && voiceRef.current.voiceEnd();
    const blur = () => voiceRef.current.voiceEnd(true);
    window.addEventListener('keydown', down);
    window.addEventListener('keyup', up);
    window.addEventListener('blur', blur);
    return () => {
      window.removeEventListener('keydown', down);
      window.removeEventListener('keyup', up);
      window.removeEventListener('blur', blur);
    };
  }, []);
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(null), 3000);
    return () => clearTimeout(t);
  }, [note]);

  // "/remind tomorrow 9am call the bank" goes straight to the Priorities board, no agent.
  const remind = async (text: string) => {
    const r = parseReminder(text);
    if (!r) throw new Error('Say what to remind you about, e.g. /remind tomorrow 9am call the bank');
    if (r.dueTime) askNotifyPermission();
    const res = await fetch('/api/tasks', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ ...r, priority: 2 }),
    });
    if (!res.ok) throw new Error(await res.text());
    setNote(`Reminder set: "${r.title}" · ${r.due}${r.dueTime ? ` ${r.dueTime}` : ''}`);
    setTimeout(() => setNote(null), 4000);
  };

  // Same rule as the server's extract_project: the first whole word p:Name / project:Name.
  const detectedProject = query.match(TAG)?.[1];
  const sug = suggest(query, { ...sources, projects });
  const items = dismissed === query ? [] : sug.items;
  useEffect(() => {
    // @link/… : that folder's files load the first time they're asked for
    const link = sug.need;
    if (!link) return;
    getJson(`/api/links/${encodeURIComponent(link)}/files`).then((d) =>
      setSources((s) => ({ ...s, linkFiles: { ...s.linkFiles, [link]: (d.files ?? []).map((f: { path: string }) => f.path) } }))
    );
  }, [sug.need]);

  const choose = (i: number) => {
    const it = items[i];
    if (!it) return;
    setQuery(applySuggestion(query, sug.start, it));
    setPick(0);
    inputRef.current?.focus();
  };
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (!items.length) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      setPick((p) => (p + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length);
    } else if (e.key === 'Tab' || e.key === 'Enter') {
      e.preventDefault();
      choose(pick);
    } else if (e.key === 'Escape') {
      setDismissed(query);
    }
  };

  const removeDetectedProject = () => {
    setQuery(query.replace(TAG, '').trim() + (query.endsWith(' ') ? ' ' : ''));
    inputRef.current?.focus();
  };

  const pickProject = (proj: string) => {
    setShowProjectPicker(false);
    if (detectedProject) {
      setQuery(query.replace(TAG, ` p:${proj}`).trim() + ' ');
    } else {
      setQuery(`p:${proj} ${query.trim()}`.trim() + ' ');
    }
    inputRef.current?.focus();
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!query.trim() || sending) return;
    setSending(true);
    setError(null);
    setShowProjectPicker(false);
    try {
      const text = query.trim();
      await (/^\/(remind|recordar)\b/i.test(text) ? remind(text) : onRun(text));
      setQuery('');
    } catch (err: unknown) {
      setError((err as Error).message);
    } finally {
      setSending(false);
    }
  };

  return (
    <div className="w-full mx-auto flex flex-col gap-1.5">
      <form onSubmit={handleSubmit} className="relative w-full">
        <div className="relative flex items-center">
          {/* the assistant you're talking to: a face, not just a bar */}
          <div className="absolute left-2 z-10 pointer-events-none w-9 h-9 rounded-full bg-apricot-soft border border-apricot-line text-apricot flex items-center justify-center" title="Relie">
            {sending ? <Loader2 className="w-4 h-4 animate-spin" /> : <Bot className="w-5 h-5" />}
          </div>
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setPick(0);
            }}
            onFocus={() => {
              loadSources();
              loadProjects();
            }}
            onKeyDown={onKeyDown}
            placeholder={
              voice === 'recording' ? 'Listening… release Right Ctrl to stop'
              : voice === 'transcribing' ? 'Transcribing…'
              : 'Give Relie a task…  (p:Project · @folder or file · / commands · hold Right Ctrl to speak)'
            }
            title="Each task gets its own agent in the Office"
            className="w-full bg-card/80 text-ink placeholder-faint text-base pl-14 pr-[24rem] py-3 rounded-full border border-line shadow-[0_6px_18px_-12px_rgba(58,50,39,0.4)] focus:outline-none focus:bg-card focus:border-azure-line transition backdrop-blur-md"
          />
          <div className="absolute right-2 flex items-center gap-1.5">
            {detectedProject && (
              <span className="text-[10px] font-mono px-2 py-0.5 rounded-full bg-azure-soft text-azure border border-azure-line flex items-center gap-1 shrink-0 animate-fadeIn">
                <Folder className="w-3 h-3" />
                <span>{detectedProject}</span>
                <button
                  type="button"
                  onClick={removeDetectedProject}
                  className="hover:text-red-600 transition"
                  title="Remove project tag"
                >
                  <X className="w-2.5 h-2.5" />
                </button>
              </span>
            )}
            <div className="relative">
              <button
                type="button"
                onClick={() => {
                  if (!showProjectPicker) loadProjects();
                  setShowProjectPicker(!showProjectPicker);
                }}
                title={detectedProject ? `Assigned to: ${detectedProject}` : 'Assign to a project'}
                className={`w-9 h-9 rounded-full border transition flex items-center justify-center ${
                  detectedProject
                    ? 'bg-azure-soft text-azure border-azure-line'
                    : 'text-muted hover:bg-sun/40 border-transparent hover:border-line'
                }`}
              >
                <Folder className="w-4 h-4" />
              </button>
              {showProjectPicker && (
                <div className="absolute right-0 top-full mt-2 w-48 max-h-60 overflow-y-auto bg-card rounded-xl border border-line p-1.5 shadow-xl space-y-1 z-50 text-xs animate-fadeIn">
                  <p className="px-2 py-1 text-[10px] text-muted font-semibold uppercase tracking-wider">
                    Projects
                  </p>
                  {projects.map((p) => (
                    <button
                      key={p}
                      type="button"
                      onClick={() => pickProject(p)}
                      className="w-full text-left px-2 py-1 rounded-lg text-[11px] font-mono hover:bg-paper hover:text-azure flex items-center gap-1.5 transition"
                    >
                      <Folder className="w-3 h-3 text-azure shrink-0" />
                      <span className="truncate">{p}</span>
                    </button>
                  ))}
                  {projects.length === 0 && (
                    <p className="px-2 py-1 text-[11px] text-faint">No projects yet. Type p:Name in prompt.</p>
                  )}
                </div>
              )}
            </div>
            <button
              type="button"
              onPointerDown={(e) => {
                e.currentTarget.setPointerCapture(e.pointerId); // release counts even if the pointer slides off
                voiceStart();
              }}
              onPointerUp={() => voiceEnd()}
              onPointerCancel={() => voiceEnd(true)}
              disabled={voice === 'transcribing'}
              title="Hold to speak (or hold Right Ctrl). The mic is only on while held."
              aria-label="Hold to speak"
              aria-pressed={voice === 'recording'}
              className={`w-9 h-9 rounded-full flex items-center justify-center transition ${
                voice === 'recording' ? 'bg-red-600 text-white animate-pulse' : 'text-muted hover:bg-sun/40'
              }`}
            >
              {voice === 'transcribing' ? <Loader2 className="w-4 h-4 animate-spin" /> : <Mic className="w-4 h-4" />}
            </button>
            <select
              value={engine}
              onChange={(e) => onEngineChange(e.target.value as Engine)}
              title="Engine for agents (synced with Settings & Telegram)"
              className={`text-xs font-mono rounded-full px-2.5 py-1.5 border focus:outline-none ${
                engine === 'claude' ? 'bg-apricot-soft text-apricot border-apricot-line' : 'bg-azure-soft text-azure border-azure-line'
              }`}
            >
              <option value="claude">claude</option>
              <option value="agy">agy</option>
            </select>
            <select
              value={model}
              onChange={(e) => onModelChange(e.target.value)}
              title={`Model for ${engine} (synced with Settings & Telegram)`}
              className="text-[11px] font-mono rounded-full px-2 py-1.5 border border-line bg-paper text-ink max-w-[9.5rem] truncate focus:outline-none focus:border-azure-line"
            >
              {(engine === 'claude' ? CLAUDE_MODELS : AGY_MODELS).map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label}
                </option>
              ))}
              {model && !(engine === 'claude' ? CLAUDE_MODELS : AGY_MODELS).some((m) => m.id === model) && (
                <option value={model}>{model}</option>
              )}
            </select>
            <button
              type="submit"
              disabled={sending || !query.trim()}
              title="Send"
              className="bg-sun hover:bg-sun/85 disabled:opacity-40 text-ink w-9 h-9 rounded-full flex items-center justify-center transition"
            >
              <CornerDownLeft className="w-4 h-4" aria-label="Send" />
            </button>
            {menu}
          </div>
        </div>
      </form>

      {/* Completions for the word being typed: p:Project, @mention / file, /command. Tab or Enter picks. */}
      {items.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 px-3 py-1 bg-card/95 border border-line rounded-xl shadow-lg backdrop-blur-md animate-fadeIn text-xs">
          {items.map((it, i) => {
            const Icon = it.hint === 'project' ? Folder : it.label.startsWith('/') ? Slash : it.label.startsWith('@') ? AtSign : FileText;
            return (
              <button
                key={it.label + it.hint}
                type="button"
                onMouseDown={(e) => e.preventDefault()} // keep the input focused
                onClick={() => choose(i)}
                title={it.insert}
                className={`flex items-center gap-1 text-[11px] font-mono px-2 py-0.5 rounded-md border transition max-w-[22rem] ${
                  i === pick ? 'border-azure bg-azure-soft text-azure' : 'bg-paper border-line hover:border-azure hover:text-azure'
                }`}
              >
                <Icon className="w-2.5 h-2.5 text-azure shrink-0" />
                <span className="truncate">{it.label}</span>
                <span className="text-[9px] text-faint shrink-0">{it.hint}</span>
              </button>
            );
          })}
        </div>
      )}

      {error && <p className="px-4 text-[11px] text-red-700">{error}</p>}
      {note && <p className="px-4 text-[11px] text-emerald-700">{note}</p>}
    </div>
  );
}
