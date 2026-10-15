'use client';

import React, { useEffect, useRef, useState } from 'react';
import { Sparkles, CornerDownLeft, Loader2, Mic } from 'lucide-react';

import type { Engine } from '../canvas/CanvasDashboard';
import { parseReminder } from '@/lib/remind';
import { askNotifyPermission } from '@/lib/notify';
import { startRecording, transcribe } from '@/lib/voice';

type Voice = 'idle' | 'recording' | 'transcribing';

interface OmnibarProps {
  onRun: (prompt: string) => Promise<unknown>;
  engine: Engine;
  onEngineChange: (engine: Engine) => void;
}

// Other panels (e.g. a file's "Add to task bar") append text to the task bar with this.
export function addToOmnibar(text: string) {
  window.dispatchEvent(new CustomEvent('relie:omnibar-add', { detail: text }));
}

// Each send hires a new agent in the Office and returns right away, so several can work at once.
export default function Omnibar({ onRun, engine, onEngineChange }: OmnibarProps) {
  const [query, setQuery] = useState('');
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const add = (e: Event) => {
      const text = (e as CustomEvent<string>).detail;
      setQuery((q) => (q.trim() ? `${q.trimEnd()} ${text} ` : `${text} `));
      inputRef.current?.focus();
    };
    window.addEventListener('relie:omnibar-add', add);
    return () => window.removeEventListener('relie:omnibar-add', add);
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

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!query.trim() || sending) return;
    setSending(true);
    setError(null);
    try {
      const text = query.trim();
      await (/^\/(remind|recordar)\b/i.test(text) ? remind(text) : onRun(text));
      setQuery('');
    } catch (err: any) {
      setError(err.message);
    } finally {
      setSending(false);
    }
  };

  return (
    <div className="w-full mx-auto flex flex-col gap-1">
      <form onSubmit={handleSubmit} className="relative w-full">
        <div className="relative flex items-center">
          <div className="absolute left-3.5">
            {sending ? <Loader2 className="w-4 h-4 text-apricot animate-spin" /> : <Sparkles className="w-4 h-4 text-apricot" />}
          </div>
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={
              voice === 'recording' ? 'Listening… release Right Ctrl to stop'
              : voice === 'transcribing' ? 'Transcribing…'
              : 'Give Relie a task…  (hold Right Ctrl to speak · @name for folders/services · /remind …)'
            }
            title="Each task gets its own agent in the Office"
            className="w-full bg-card/80 text-ink placeholder-faint text-sm pl-10 pr-40 py-2 rounded-full border border-line shadow-[0_6px_18px_-12px_rgba(58,50,39,0.4)] focus:outline-none focus:bg-card focus:border-azure-line transition backdrop-blur-md"
          />
          <div className="absolute right-1.5 flex items-center gap-1">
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
              className={`w-7 h-7 rounded-full flex items-center justify-center transition ${
                voice === 'recording' ? 'bg-red-600 text-white animate-pulse' : 'text-muted hover:bg-sun/40'
              }`}
            >
              {voice === 'transcribing' ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Mic className="w-3.5 h-3.5" />}
            </button>
            <select
              value={engine}
              onChange={(e) => onEngineChange(e.target.value as Engine)}
              title="Engine for new agents"
              className={`text-[11px] font-mono rounded-full px-2 py-1 border focus:outline-none ${
                engine === 'claude' ? 'bg-apricot-soft text-apricot border-apricot-line' : 'bg-azure-soft text-azure border-azure-line'
              }`}
            >
              <option value="claude">claude</option>
              <option value="agy">agy</option>
            </select>
            <button
              type="submit"
              disabled={sending || !query.trim()}
              title="Send"
              className="bg-sun hover:bg-sun/85 disabled:opacity-40 text-ink w-7 h-7 rounded-full flex items-center justify-center transition"
            >
              <CornerDownLeft className="w-3.5 h-3.5" aria-label="Send" />
            </button>
          </div>
        </div>
      </form>
      {error && <p className="px-4 text-[11px] text-red-700">{error}</p>}
      {note && <p className="px-4 text-[11px] text-emerald-700">{note}</p>}
    </div>
  );
}
