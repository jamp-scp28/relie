'use client';

import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Bot, CornerDownLeft, Loader2, Mic, Folder, X, FileText, AtSign, Slash, Sparkles, Zap, Cpu, Check } from 'lucide-react';

import type { Engine } from '../canvas/CanvasDashboard';
import { useModels } from '../../lib/models';
import { parseReminder } from '@/lib/remind';
import { pasteImages, withPiece } from '../drawer/shared';
import { askNotifyPermission } from '@/lib/notify';
import { startBrowserRecognition, startRecording, stopSpeaking, transcribe, type SttProvider } from '@/lib/voice';
import { suggest, applySuggestion, skillSuggestions, type Sources } from '@/lib/suggest';
import { chatEnter } from '@/lib/chatKeys';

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
  /** Auto-focus the textarea when mounted (e.g. inside the Omnibar modal). */
  autoFocus?: boolean;
  /** Called after a prompt or reminder is submitted (e.g. to close the modal). */
  onSubmitted?: () => void;
  /** Called when the user presses Escape with no open suggestion list. */
  onClose?: () => void;
  voiceLang?: string;
  sttProvider?: SttProvider;
}

let pendingOmnibarText: string | null = null;

// Other panels (e.g. a file's "Add to task bar") append text to the task bar with this.
export function addToOmnibar(text: string) {
  pendingOmnibarText = text;
  window.dispatchEvent(new CustomEvent('relie:omnibar-add', { detail: text }));
}

const TAG = /(?:^|\s)(?:p|project):([\p{L}\p{N}_-]+)(?=\s|$)/iu;

export function focusOmnibar() {
  window.dispatchEvent(new CustomEvent('relie:omnibar-focus'));
}

// Each send hires a new agent in the Office and returns right away, so several can work at once.
export default function Omnibar({
  onRun,
  engine,
  onEngineChange,
  model,
  onModelChange,
  menu,
  autoFocus,
  onSubmitted,
  onClose,
  voiceLang = 'auto',
  sttProvider = 'auto',
}: OmnibarProps) {
  const [query, setQuery] = useState(() => {
    if (pendingOmnibarText) {
      const initial = `${pendingOmnibarText} `;
      pendingOmnibarText = null;
      return initial;
    }
    return '';
  });
  const [projects, setProjects] = useState<string[]>([]);
  const [showProjectPicker, setShowProjectPicker] = useState(false);
  const [showEnginePicker, setShowEnginePicker] = useState(false);
  const [showModelPicker, setShowModelPicker] = useState(false);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const barRef = useRef<HTMLFormElement>(null);
  // What @ and / can complete to; reloaded each time the bar gets focus (all local, cheap).
  const [sources, setSources] = useState<Omit<Sources, 'projects'>>({ links: [], services: [], files: [], linkFiles: {}, commands: [] });
  const [pick, setPick] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);

  // 1 line by default (28px), grows up to 4 lines (100px), then scrolls internally for 4+ lines.
  useLayoutEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = 'auto';
    const minH = 28; // 1 line (24px line-height + 4px vertical padding)
    const maxH = 100; // 4 lines (4 * 24px + 4px vertical padding)
    const sh = el.scrollHeight;
    const nextH = Math.max(minH, Math.min(sh, maxH));
    el.style.height = `${nextH}px`;
    el.style.overflowY = sh > maxH ? 'auto' : 'hidden';
  }, [query]);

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
        ],
        skills: skillSuggestions(sk.skills),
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
    if (autoFocus) {
      const id = requestAnimationFrame(() => {
        inputRef.current?.focus();
        const len = inputRef.current?.value.length ?? 0;
        inputRef.current?.setSelectionRange(len, len);
      });
      return () => cancelAnimationFrame(id);
    }
  }, [autoFocus]);

  useEffect(() => {
    const add = (e: Event) => {
      pendingOmnibarText = null;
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

  // Push-to-talk mic button (global Right Ctrl is handled by VoiceDock so it works even when Omnibar is closed).
  const [voice, setVoice] = useState<Voice>('idle');
  const stopRef = useRef<(() => Promise<Float32Array>) | null>(null);
  const stopBrowserRef = useRef<(() => void) | null>(null);
  const startedAt = useRef(0);
  const voiceStart = async () => {
    if (stopRef.current || stopBrowserRef.current) return;
    setError(null);
    stopSpeaking();
    startedAt.current = Date.now();
    setVoice('recording');
    if (sttProvider === 'browser') {
      stopBrowserRef.current = startBrowserRecognition(
        voiceLang,
        (text) => {
          stopBrowserRef.current = null;
          setVoice('idle');
          if (text) addToOmnibar(text);
          else setNote('No speech heard');
        },
        (err) => {
          stopBrowserRef.current = null;
          setVoice('idle');
          setError(err);
        }
      );
      return;
    }
    const pending = startRecording();
    stopRef.current = () => pending.then((stop) => stop()); // a quick release still closes the mic
    pending.catch((e: Error) => {
      stopRef.current = null;
      setVoice('idle');
      setError(`Microphone: ${e.message}`);
    });
  };
  const voiceEnd = async (cancel = false) => {
    if (stopBrowserRef.current) {
      const stopB = stopBrowserRef.current;
      stopBrowserRef.current = null;
      setVoice('idle');
      stopB();
      return;
    }
    const stop = stopRef.current;
    if (!stop) return;
    stopRef.current = null;
    const audio = await stop().catch(() => null);
    // a tap shorter than 300 ms is accidental, not speech
    if (cancel || !audio || Date.now() - startedAt.current < 300) return setVoice('idle');
    if (audio.length < 4000) {
      setNote('No speech heard');
      return setVoice('idle');
    }
    setVoice('transcribing');
    try {
      const text = (await transcribe(audio, voiceLang, sttProvider)).trim();
      if (text) addToOmnibar(text);
      else setNote('No speech heard');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setVoice('idle');
    }
  };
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

  const submitPrompt = async () => {
    if (!query.trim() || sending) return;
    setSending(true);
    setError(null);
    setShowProjectPicker(false);
    setShowEnginePicker(false);
    setShowModelPicker(false);
    try {
      const text = query.trim();
      await (/^\/(remind|recordar)\b/i.test(text) ? remind(text) : onRun(text));
      setQuery('');
      onSubmitted?.();
    } catch (err: unknown) {
      setError((err as Error).message);
    } finally {
      setSending(false);
    }
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      chatEnter(e); // Ctrl+Enter: new line
      return;
    }
    if (items.length > 0) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        setPick((p) => (p + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length);
        return;
      }
      if (e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey)) {
        e.preventDefault();
        choose(pick);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        setDismissed(query);
        return;
      }
    }
    if (e.key === 'Escape' && onClose) {
      e.preventDefault();
      onClose();
      return;
    }
    if (chatEnter(e) === 'send') void submitPrompt();
  };

  const removeDetectedProject = () => {
    setQuery(query.replace(TAG, '').replace(/^\s+/, ''));
    inputRef.current?.focus();
  };

  const pickProject = (proj: string) => {
    setShowProjectPicker(false);
    if (detectedProject) {
      setQuery(query.replace(TAG, ` p:${proj}`).replace(/^\s+/, ''));
    } else {
      setQuery(`p:${proj} ${query.replace(/^\s+/, '')}`);
    }
    inputRef.current?.focus();
  };

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (barRef.current && !barRef.current.contains(e.target as Node)) {
        setShowProjectPicker(false);
        setShowEnginePicker(false);
        setShowModelPicker(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, []);

  const { claude: CLAUDE_MODELS, agy: AGY_MODELS } = useModels();
  const modelList = engine === 'claude' ? CLAUDE_MODELS : AGY_MODELS;
  const activeModelLabel = modelList.find((m) => m.id === model)?.label ?? model;

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    await submitPrompt();
  };

  return (
    <div className="w-full mx-auto flex flex-col gap-1.5">
      <form ref={barRef} onSubmit={handleSubmit} className="relative z-30 w-full">
        <div className="relative w-full bg-card/85 text-ink border border-line shadow-[0_6px_18px_-12px_color-mix(in_srgb,var(--color-shadow)_40%,transparent)] focus-within:bg-card focus-within:border-azure-line transition-colors backdrop-blur-md rounded-[24px] p-2.5 flex flex-col gap-1.5">
          {/* Top input zone: 1 line by default (28px), grows up to 4 lines (100px), scrolls on 4+ lines */}
          <div className="flex gap-2.5 w-full items-center">
            {/* the assistant you're talking to: a face, not just a bar */}
            <div
              className="shrink-0 w-9 h-9 rounded-full bg-apricot-soft border border-apricot-line text-apricot flex items-center justify-center self-start"
              title="Relie"
            >
              {sending ? <Loader2 className="w-4 h-4 animate-spin" /> : <Bot className="w-5 h-5" />}
            </div>
            <textarea
              ref={inputRef}
              rows={1}
              value={query}
              onPaste={(e) => pasteImages(e, (ref) => setQuery((cur) => withPiece(cur, ref)), setError)}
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
                voice === 'recording'
                  ? 'Listening… release Right Ctrl to stop'
                  : voice === 'transcribing'
                  ? 'Transcribing…'
                  : 'Need help?'
              }
              title="p:Project · @folder or file · / commands · hold Right Ctrl to speak · Enter to send · Ctrl+Enter for new line"
              className="flex-1 min-w-0 bg-transparent text-ink placeholder-faint text-base leading-6 py-0.5 pr-1 resize-none focus:outline-none"
            />
          </div>

          {/* Controls footer bar below the input */}
          <div className="flex items-center justify-between gap-1.5 w-full pt-1.5 border-t border-line/60 pl-1">
            <span className="text-[10px] font-mono text-faint select-none hidden sm:inline">
              {query.length > 6000 ? (
                <span className="text-azure font-semibold">
                  📎 Long context ({query.length.toLocaleString()} chars) · auto-saved to workspace file
                </span>
              ) : (
                'Enter to send · Ctrl+Enter for new line'
              )}
            </span>
            <div className="flex items-center gap-1.5 ml-auto">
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
                    setShowEnginePicker(false);
                    setShowModelPicker(false);
                  }}
                  title={detectedProject ? `Assigned to: ${detectedProject}` : 'Assign to a project'}
                  className={`w-8 h-8 rounded-full border transition flex items-center justify-center ${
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
                className={`w-8 h-8 rounded-full flex items-center justify-center transition ${
                  voice === 'recording' ? 'bg-red-600 text-white animate-pulse' : 'text-muted hover:bg-sun/40'
                }`}
              >
                {voice === 'transcribing' ? <Loader2 className="w-4 h-4 animate-spin" /> : <Mic className="w-4 h-4" />}
              </button>

              {/* Engine icon picker */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => {
                    setShowEnginePicker(!showEnginePicker);
                    setShowModelPicker(false);
                    setShowProjectPicker(false);
                  }}
                  title={`Engine: ${engine === 'claude' ? 'Claude' : 'Antigravity (agy)'} (click to switch)`}
                  aria-label="Select engine"
                  className={`w-8 h-8 rounded-full border transition flex items-center justify-center ${
                    engine === 'claude'
                      ? 'bg-apricot-soft text-apricot border-apricot-line hover:bg-apricot-soft/80'
                      : 'bg-azure-soft text-azure border-azure-line hover:bg-azure-soft/80'
                  }`}
                >
                  {engine === 'claude' ? <Sparkles className="w-4 h-4" /> : <Zap className="w-4 h-4" />}
                </button>
                {showEnginePicker && (
                  <div className="absolute right-0 top-full mt-2 w-44 bg-card rounded-xl border border-line p-1.5 shadow-xl space-y-1 z-50 text-xs animate-fadeIn">
                    <p className="px-2 py-1 text-[10px] text-muted font-semibold uppercase tracking-wider">
                      Engine
                    </p>
                    <button
                      type="button"
                      onClick={() => {
                        onEngineChange('claude');
                        setShowEnginePicker(false);
                      }}
                      className={`w-full text-left px-2 py-1.5 rounded-lg text-[11px] font-mono flex items-center justify-between gap-2 transition ${
                        engine === 'claude' ? 'bg-apricot-soft text-apricot font-semibold' : 'hover:bg-paper text-ink'
                      }`}
                    >
                      <span className="flex items-center gap-1.5">
                        <Sparkles className="w-3.5 h-3.5 text-apricot shrink-0" />
                        <span>Claude</span>
                      </span>
                      {engine === 'claude' && <Check className="w-3.5 h-3.5 shrink-0" />}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        onEngineChange('agy');
                        setShowEnginePicker(false);
                      }}
                      className={`w-full text-left px-2 py-1.5 rounded-lg text-[11px] font-mono flex items-center justify-between gap-2 transition ${
                        engine === 'agy' ? 'bg-azure-soft text-azure font-semibold' : 'hover:bg-paper text-ink'
                      }`}
                    >
                      <span className="flex items-center gap-1.5">
                        <Zap className="w-3.5 h-3.5 text-azure shrink-0" />
                        <span>Antigravity (agy)</span>
                      </span>
                      {engine === 'agy' && <Check className="w-3.5 h-3.5 shrink-0" />}
                    </button>
                  </div>
                )}
              </div>

              {/* Model icon picker */}
              <div className="relative">
                <button
                  type="button"
                  onClick={() => {
                    setShowModelPicker(!showModelPicker);
                    setShowEnginePicker(false);
                    setShowProjectPicker(false);
                  }}
                  title={`Model: ${activeModelLabel} (click to switch)`}
                  aria-label="Select model"
                  className={`w-8 h-8 rounded-full border transition flex items-center justify-center ${
                    showModelPicker
                      ? 'bg-azure-soft text-azure border-azure-line'
                      : 'bg-paper text-ink border-line hover:border-azure-line hover:text-azure'
                  }`}
                >
                  <Cpu className="w-4 h-4" />
                </button>
                {showModelPicker && (
                  <div className="absolute right-0 top-full mt-2 w-52 max-h-64 overflow-y-auto bg-card rounded-xl border border-line p-1.5 shadow-xl space-y-1 z-50 text-xs animate-fadeIn">
                    <p className="px-2 py-1 text-[10px] text-muted font-semibold uppercase tracking-wider">
                      {engine === 'claude' ? 'Claude Model' : 'Antigravity Model'}
                    </p>
                    {modelList.map((m) => (
                      <button
                        key={m.id}
                        type="button"
                        onClick={() => {
                          onModelChange(m.id);
                          setShowModelPicker(false);
                        }}
                        className={`w-full text-left px-2 py-1.5 rounded-lg text-[11px] font-mono flex items-center justify-between gap-2 transition ${
                          model === m.id ? 'bg-azure-soft text-azure font-semibold' : 'hover:bg-paper text-ink'
                        }`}
                      >
                        <span className="truncate">{m.label}</span>
                        {model === m.id && <Check className="w-3.5 h-3.5 shrink-0" />}
                      </button>
                    ))}
                    {model && !modelList.some((m) => m.id === model) && (
                      <button
                        type="button"
                        onClick={() => setShowModelPicker(false)}
                        className="w-full text-left px-2 py-1.5 rounded-lg text-[11px] font-mono bg-azure-soft text-azure font-semibold flex items-center justify-between gap-2"
                      >
                        <span className="truncate">{model}</span>
                        <Check className="w-3.5 h-3.5 shrink-0" />
                      </button>
                    )}
                  </div>
                )}
              </div>

              <button
                type="submit"
                disabled={sending || !query.trim()}
                title="Send (Enter)"
                className="bg-sun hover:bg-sun/85 disabled:opacity-40 text-ink w-8 h-8 rounded-full flex items-center justify-center transition"
              >
                <CornerDownLeft className="w-4 h-4" aria-label="Send" />
              </button>
              {menu}
            </div>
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
