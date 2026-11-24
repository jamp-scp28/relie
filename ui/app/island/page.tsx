'use client';

import React, { useCallback, useEffect, useRef, useState } from 'react';
import { BellOff, Check, Crosshair, Eye, Loader2, Mic, Moon, Send, Sparkles, X } from 'lucide-react';
import RobotFace, { type FaceMode } from '@/components/bars/RobotFace';
import {
  reportVoiceState,
  speakText,
  startRecording,
  stopSpeaking,
  subscribeSpeaking,
  transcribe,
  warmTalking,
  type SttProvider,
  type TtsProvider,
} from '@/lib/voice';
import { useDictation } from '@/lib/useDictation';

type VoicePhase = 'idle' | 'listening' | 'thinking' | 'speaking' | 'point_ask';

type PendingApproval = {
  id: string;
  sessionId?: string;
  tool?: string;
  summary?: string;
  prompt?: string;
};

type ActiveGuide = {
  stepKey: string;
  caption: string;
  detail: string;
  step: number;
  total: number;
  level: number;
  force: boolean;
};

type ScreenContext = {
  windowTitle: string;
  processName: string;
  cursorX: number;
  cursorY: number;
  cursorText: string;
  redacted: boolean;
  controls: Array<{ className: string; text: string }>;
};

export default function IslandPage() {
  const [phase, setPhase] = useState<VoicePhase>('idle');
  const [speaking, setSpeaking] = useState(false);
  const [dndOn, setDndOn] = useState(false);
  const [missed, setMissed] = useState(0);
  const [approvals, setApprovals] = useState<PendingApproval[]>([]);
  const [guide, setGuide] = useState<ActiveGuide | null>(null);
  const [pointAskOpen, setPointAskOpen] = useState(false);
  const [pointCtx, setPointCtx] = useState<ScreenContext | null>(null);
  const [question, setQuestion] = useState('');
  const [answer, setAnswer] = useState('');
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const lastSizeRef = useRef<string>('');
  const pttStopRef = useRef<(() => Promise<Float32Array>) | null>(null);
  const voiceCfgRef = useRef<{
    sttProvider?: SttProvider;
    ttsProvider: TtsProvider | 'auto';
    ttsRate: number;
    voiceLang: string;
    ttsVoice?: string;
  }>({
    ttsProvider: 'auto',
    ttsRate: 1.05,
    voiceLang: 'auto',
  });

  const dictation = useDictation({
    onResult: (text) => {
      setQuestion((cur) => (cur.trimEnd() ? `${cur.trimEnd()} ${text}` : text));
      inputRef.current?.focus();
    },
    onError: (err) => {
      if (err) setAnswer(err);
    },
  });

  useEffect(() => {
    if (!pointAskOpen && dictation.voice === 'recording') {
      void dictation.stop(true);
    }
  }, [pointAskOpen, dictation.voice, dictation.stop]);

  const refreshApprovals = useCallback(async () => {
    try {
      const r = await fetch('/api/approvals');
      if (r.ok) {
        const data = await r.json();
        setApprovals(Array.isArray(data?.approvals) ? data.approvals : Array.isArray(data) ? data : []);
      }
    } catch {
      // ignore transient errors
    }
  }, []);

  const refreshGuide = useCallback(async () => {
    try {
      const r = await fetch('/api/guide');
      if (r.ok) {
        const data = await r.json();
        setGuide(data?.guide ?? null);
      }
    } catch {
      // ignore
    }
  }, []);

  const refreshVoiceStatus = useCallback(async () => {
    try {
      const r = await fetch('/api/voice/status');
      if (r.ok) {
        const d = await r.json();
        setDndOn(!!d?.dnd);
        setMissed(typeof d?.missed === 'number' ? d.missed : 0);
      }
    } catch {
      // ignore
    }
  }, []);

  const toggleDnd = async (e: React.MouseEvent) => {
    e.stopPropagation();
    const next = !dndOn;
    setDndOn(next);
    try {
      const res = await fetch('/api/voice/dnd', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ on: next }),
      });
      if (res.ok) {
        const d = (await res.json()) as { dnd: boolean; missed: number };
        setDndOn(d.dnd);
        setMissed(d.missed);
      }
    } catch {
      setDndOn(!next);
    }
  };

  const openPointAsk = useCallback(async (preCaptured?: ScreenContext | null) => {
    setPointAskOpen(true);
    setPhase('point_ask');
    setAnswer('');
    if (preCaptured) {
      setPointCtx(preCaptured);
    } else {
      try {
        const r = await fetch('/api/screen/context');
        if (r.ok) {
          const ctx: ScreenContext = await r.json();
          setPointCtx(ctx);
        }
      } catch {
        // ignore
      }
    }
    setTimeout(() => inputRef.current?.focus(), 40);
  }, []);

  useEffect(() => {
    document.documentElement.style.background = 'transparent';
    document.body.style.background = 'transparent';
    refreshApprovals();
    refreshGuide();
    refreshVoiceStatus();
    fetch('/api/settings')
      .then((r) => (r.ok ? r.json() : null))
      .then((s) => {
        if (!s) return;
        voiceCfgRef.current = {
          sttProvider: s.sttProvider === 'browser' ? 'auto' : (s.sttProvider ?? 'auto'),
          ttsProvider: s.ttsProvider ?? 'auto',
          ttsRate: typeof s.ttsRate === 'number' ? s.ttsRate : 1.05,
          voiceLang: s.voiceLang ?? 'auto',
          ttsVoice: s.ttsVoice || undefined,
        };
      })
      .catch(() => {});
    const unsubSpeaking = subscribeSpeaking(setSpeaking);

    const es = new EventSource('/api/events');
    es.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        if (msg.type === 'voice_state') {
          const next = (msg.state as VoicePhase) || 'idle';
          if (next === 'listening') stopSpeaking(false);
          setPhase(next);
        } else if (msg.type === 'approvals' || msg.type === 'approval') {
          refreshApprovals();
        } else if (msg.type === 'guide') {
          setGuide(msg.guide ?? null);
        } else if (msg.type === 'talking' || msg.type === 'speak' || msg.type === 'settings') {
          refreshVoiceStatus();
        }
      } catch {
        // ignore malformed event
      }
    };

    const onPointAsk = (ev: Event) => {
      const detail = (ev as CustomEvent<ScreenContext | undefined>).detail;
      void openPointAsk(detail ?? null);
    };
    window.addEventListener('relie:point-ask', onPointAsk);
    return () => {
      unsubSpeaking();
      es.close();
      window.removeEventListener('relie:point-ask', onPointAsk);
    };
  }, [openPointAsk, refreshApprovals, refreshGuide, refreshVoiceStatus]);

  const answerApproval = async (id: string, allow: boolean) => {
    try {
      await fetch(`/api/approvals/${encodeURIComponent(id)}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ allow }),
      });
      await refreshApprovals();
    } catch {
      // ignore
    }
  };

  const sendGuideFeedback = async (keep: boolean) => {
    try {
      await fetch('/api/guide/feedback', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ keep }),
      });
      setGuide(null);
    } catch {
      // ignore
    }
  };

  const clearGuide = useCallback(async () => {
    try {
      await fetch('/api/guide/clear', { method: 'POST' });
      setGuide(null);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    if (!guide) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        void clearGuide();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [guide, clearGuide]);

  const streamAskAndSpeak = useCallback(async (fullPrompt: string, showInBubble: boolean) => {
    const speakSentence = (text: string) => {
      const cfg = voiceCfgRef.current;
      if (!text || cfg.ttsProvider === 'off') return;
      void speakText(text, {
        provider: 'auto',
        rate: cfg.ttsRate,
        lang: cfg.voiceLang,
        voice: cfg.ttsVoice,
      });
    };
    try {
      const res = await fetch('/api/voice/ask/stream', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ text: fullPrompt }),
      });
      if (!res.ok || !res.body) {
        if (showInBubble) setAnswer('Could not get an answer.');
        return;
      }

      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buf = '';
      let eventName = '';
      let streamedAny = false;

      const handleEvent = (ev: string, dataStr: string) => {
        if (!dataStr) return;
        let payload: Record<string, unknown>;
        try {
          payload = JSON.parse(dataStr) as Record<string, unknown>;
        } catch {
          return;
        }
        if (ev === 'sentence') {
          const sentence = typeof payload.text === 'string' ? payload.text.trim() : '';
          if (sentence) {
            streamedAny = true;
            if (showInBubble) setAnswer((prev) => (prev ? `${prev} ${sentence}` : sentence));
            speakSentence(sentence);
          }
        } else if (ev === 'done' && !streamedAny) {
          const reply = typeof payload.reply === 'string' ? payload.reply.trim() : '';
          if (reply) {
            if (showInBubble) setAnswer(reply);
            speakSentence(reply);
          } else if (showInBubble) {
            setAnswer('Done.');
          }
        } else if (ev === 'error') {
          const msg = typeof payload.error === 'string' ? payload.error : 'Could not get an answer.';
          if (showInBubble) setAnswer(msg);
        }
      };

      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += decoder.decode(value, { stream: true });
        const lines = buf.split('\n');
        buf = lines.pop() ?? '';
        for (const rawLine of lines) {
          const line = rawLine.trimEnd();
          if (line.startsWith('event:')) {
            eventName = line.slice(6).trim();
          } else if (line.startsWith('data:')) {
            handleEvent(eventName, line.slice(5).trim());
            eventName = '';
          }
        }
      }
    } catch {
      if (showInBubble) setAnswer('Request failed.');
    }
  }, []);

  useEffect(() => {
    const onPtt = (ev: Event) => {
      const phase = (ev as CustomEvent<string>).detail;
      if (phase === 'down') {
        if (pttStopRef.current) return;
        stopSpeaking();
        reportVoiceState('listening');
        warmTalking();
        setPhase('listening');
        const pending = startRecording();
        pttStopRef.current = () => pending.then((stop) => stop());
        pending.catch(() => {
          pttStopRef.current = null;
          reportVoiceState('idle');
          setPhase('idle');
        });
      } else if (phase === 'cancel') {
        const stop = pttStopRef.current;
        pttStopRef.current = null;
        if (stop) void stop().catch(() => {});
        reportVoiceState('idle');
      } else if (phase === 'up') {
        const stop = pttStopRef.current;
        if (!stop) return;
        pttStopRef.current = null;
        void (async () => {
          const audio = await stop().catch(() => null);
          if (!audio || audio.length < 4000) {
            reportVoiceState('idle');
            setPhase('idle');
            return;
          }
          reportVoiceState('thinking');
          setPhase('thinking');
          try {
            const cfg = voiceCfgRef.current;
            const text = (await transcribe(audio, cfg.voiceLang, cfg.sttProvider)).trim();
            if (!text) return;
            await streamAskAndSpeak(text, false);
          } catch {
            // ignore transient PTT errors on overlay
          } finally {
            reportVoiceState('idle');
            setPhase('idle');
          }
        })();
      }
    };
    window.addEventListener('relie:ptt', onPtt);
    return () => {
      window.removeEventListener('relie:ptt', onPtt);
      void pttStopRef.current?.().catch(() => {});
      pttStopRef.current = null;
    };
  }, [streamAskAndSpeak]);

  const submitPointAsk = async (e: React.FormEvent) => {
    e.preventDefault();
    const q = question.trim();
    if (!q || busy) return;
    stopSpeaking();
    reportVoiceState('thinking');
    setBusy(true);
    setPhase('thinking');
    setAnswer('');
    setQuestion('');
    const ctxSummary = pointCtx
      ? pointCtx.redacted
        ? '[Screen context redacted by privacy denylist]'
        : `[Point & Ask context: window="${pointCtx.windowTitle}" (${pointCtx.processName}), cursor=(${pointCtx.cursorX},${pointCtx.cursorY}), under_cursor="${pointCtx.cursorText}", visible_controls=${JSON.stringify(
            pointCtx.controls.slice(0, 12).map((c) => c.text),
          )}]`
      : '';
    const fullPrompt = ctxSummary ? `${ctxSummary}\n\nUser question: ${q}` : q;
    try {
      await streamAskAndSpeak(fullPrompt, true);
    } finally {
      reportVoiceState('idle');
      setPhase('idle');
      setBusy(false);
    }
  };

  const topApproval = approvals[0];
  const showGuide = !!(guide && (guide.level < 2 || guide.force));
  const expanded = !!(topApproval || showGuide || pointAskOpen);
  const isSpeaking = speaking || phase === 'speaking';
  const faceMode: FaceMode =
    phase === 'listening' || dictation.voice === 'recording'
      ? 'listening'
      : isSpeaking
        ? 'speaking'
        : phase === 'thinking' || dictation.voice === 'transcribing'
          ? 'thinking'
          : topApproval
            ? 'worried'
            : guide
              ? 'alert'
              : pointAskOpen
                ? 'listening'
                : 'idle';

  useEffect(() => {
    const updateSize = () => {
      const w = expanded ? 280 : 84;
      const measuredH = contentRef.current
        ? Math.ceil(contentRef.current.getBoundingClientRect().height)
        : 80;
      const h = expanded ? Math.min(440, Math.max(80, measuredH)) : 80;
      const key = `${w}x${h}`;
      if (lastSizeRef.current !== key) {
        lastSizeRef.current = key;
        document.title = `Relie Island|${key}`;
      }
    };

    updateSize();
    const el = contentRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => updateSize());
    ro.observe(el);
    return () => ro.disconnect();
  }, [expanded, topApproval, showGuide, pointAskOpen, answer, question]);

  return (
    <div className="w-screen h-screen bg-transparent select-none text-slate-100 font-sans flex flex-col items-end justify-end overflow-hidden">
      <div ref={contentRef} className="w-full flex flex-col items-end gap-2 px-2 pt-2 pb-1">

      {/* Inline Ask-First Approval Card */}
      {topApproval && (
        <div className="w-full mt-1.5 p-2 rounded-xl bg-slate-950/95 border border-amber-400/35 shadow-[0_6px_18px_rgba(0,0,0,0.4)]">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <div className="text-[11px] font-semibold uppercase tracking-wider text-amber-300 flex items-center gap-1">
                <Sparkles className="w-3 h-3" /> Approval Needed
              </div>
              <p className="text-xs text-slate-200 mt-0.5 line-clamp-2">
                {topApproval.summary || topApproval.prompt || topApproval.tool || topApproval.id}
              </p>
            </div>
          </div>
          <div className="flex items-center justify-end gap-1.5 mt-2">
            <button
              type="button"
              onClick={() => void answerApproval(topApproval.id, false)}
              className="px-2.5 py-1 rounded-lg bg-rose-500/20 hover:bg-rose-500/35 text-rose-200 text-xs font-medium flex items-center gap-1"
            >
              <X className="w-3 h-3" /> Deny
            </button>
            <button
              type="button"
              onClick={() => void answerApproval(topApproval.id, true)}
              className="px-2.5 py-1 rounded-lg bg-emerald-500/25 hover:bg-emerald-500/40 text-emerald-200 text-xs font-medium flex items-center gap-1"
            >
              <Check className="w-3 h-3" /> Allow
            </button>
          </div>
        </div>
      )}

      {/* Walkthrough Fading Guidance Keep / Skip Card */}
      {showGuide && guide && (
        <div className="w-full mt-1.5 p-2 rounded-xl bg-slate-950/95 border border-sky-400/35 shadow-[0_6px_18px_rgba(0,0,0,0.4)]">
          <div className="text-[11px] font-semibold text-sky-300 flex items-center justify-between">
            <span className="flex items-center gap-1">
              <Eye className="w-3 h-3" /> Step {guide.step}/{guide.total}
            </span>
            <button
              type="button"
              onClick={() => void clearGuide()}
              title="Dismiss (Esc)"
              className="text-slate-400 hover:text-white"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
          <p className="text-xs text-slate-100 mt-0.5 font-medium">{guide.caption}</p>
          {guide.detail && <p className="text-[11px] text-slate-400 mt-0.5">{guide.detail}</p>}
          <div className="flex items-center justify-end gap-1.5 mt-2">
            <button
              type="button"
              onClick={() => void sendGuideFeedback(false)}
              className="px-2.5 py-1 rounded-lg bg-white/10 hover:bg-white/20 text-slate-200 text-xs"
            >
              Skip
            </button>
            <button
              type="button"
              onClick={() => void sendGuideFeedback(true)}
              className="px-2.5 py-1 rounded-lg bg-sky-500/30 hover:bg-sky-500/45 text-sky-100 text-xs font-medium"
            >
              Keep
            </button>
          </div>
        </div>
      )}

      {/* Point & Ask Compact Input + Answer Bubble */}
      {pointAskOpen && (
        <div className="w-full mt-1.5 p-2 rounded-xl bg-slate-950/95 border border-cyan-400/35 shadow-[0_6px_18px_rgba(0,0,0,0.4)]">
          <div className="flex items-center justify-between text-[11px] text-cyan-300 mb-1">
            <span className="truncate">
              {pointCtx?.windowTitle ? `Point & Ask · ${pointCtx.windowTitle}` : 'Point & Ask'}
            </span>
            <button
              type="button"
              onClick={() => {
                setPointAskOpen(false);
                setPhase('idle');
              }}
              className="text-slate-400 hover:text-white"
            >
              <X className="w-3 h-3" />
            </button>
          </div>
          <form onSubmit={submitPointAsk} className="flex items-center gap-1.5">
            <input
              ref={inputRef}
              value={question}
              onChange={(e) => setQuestion(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing) return;
                if (dictation.hotkeyDown(e)) return;
                if (e.key === 'Escape') {
                  e.preventDefault();
                  if (dictation.voice === 'recording') {
                    void dictation.stop(true);
                  } else {
                    setPointAskOpen(false);
                    setPhase('idle');
                  }
                }
              }}
              placeholder={
                dictation.voice === 'recording'
                  ? 'Listening… release Ctrl+D, or tap again'
                  : dictation.voice === 'transcribing'
                    ? 'Transcribing…'
                    : 'Ask or press Ctrl+D to talk…'
              }
              className="flex-1 min-w-0 bg-white/5 border border-white/10 rounded-lg px-2 py-1 text-xs text-white placeholder:text-slate-500 focus:outline-none focus:border-cyan-400/60"
            />
            <button
              type="button"
              onClick={dictation.toggle}
              disabled={dictation.voice === 'transcribing'}
              title="Dictate (Ctrl+D)"
              aria-pressed={dictation.voice === 'recording'}
              className={`p-1.5 rounded-lg transition cursor-pointer disabled:opacity-50 ${
                dictation.voice === 'recording'
                  ? 'bg-red-600 text-white animate-pulse'
                  : 'bg-white/5 hover:bg-white/15 text-slate-300'
              }`}
            >
              {dictation.voice === 'transcribing' ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <Mic className="w-3.5 h-3.5" />
              )}
            </button>
            <button
              type="submit"
              disabled={busy}
              className="p-1.5 rounded-lg bg-cyan-500/25 hover:bg-cyan-500/40 text-cyan-200 disabled:opacity-50"
            >
              {busy ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Send className="w-3.5 h-3.5" />}
            </button>
          </form>
          {answer && <p className="text-xs text-slate-200 mt-2 leading-relaxed max-h-32 overflow-y-auto">{answer}</p>}
        </div>
      )}

      {/* Bottom-right Robot Face Overlay */}
      <div className="relative group shrink-0 p-1.5" data-tauri-drag-region>
        <button
          type="button"
          onClick={() => (pointAskOpen ? setPointAskOpen(false) : void openPointAsk(null))}
          title="Relie · Click or tap Ctrl+Alt+S for Point & Ask, hold Ctrl+Alt+S to talk, drag border to move"
          aria-label="Relie overlay"
          className={`block rounded-full cursor-pointer select-none focus:outline-none drop-shadow-[0_4px_12px_rgba(0,0,0,0.45)] transition hover:scale-105 ${
            dndOn ? 'opacity-70' : ''
          }`}
        >
          <RobotFace mode={faceMode} size={56} />
        </button>
        {isSpeaking && (
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              stopSpeaking();
              setPhase('idle');
            }}
            title="Stop speaking"
            aria-label="Stop speaking"
            className="absolute -top-1 -right-1 z-10 inline-flex items-center justify-center w-5 h-5 rounded-full bg-slate-900/90 hover:bg-rose-600 border border-white/20 text-slate-200 hover:text-white shadow-md transition cursor-pointer"
          >
            <X className="w-3 h-3" />
          </button>
        )}
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            if (pointAskOpen) setPointAskOpen(false);
            else void openPointAsk();
          }}
          title="Point & Ask (tap Ctrl+Alt+S)"
          aria-label="Point and Ask"
          className="absolute -top-1 -left-1 z-10 inline-flex items-center justify-center w-5 h-5 rounded-full bg-slate-900/90 hover:bg-cyan-600 border border-white/20 text-cyan-300 hover:text-white shadow-md transition opacity-0 group-hover:opacity-100 focus:opacity-100 cursor-pointer"
        >
          <Crosshair className="w-3 h-3" />
        </button>
        <button
          type="button"
          onClick={toggleDnd}
          title={dndOn ? `Do not disturb is on${missed ? ` · ${missed} held back` : ''}. Click to hear what you missed.` : 'Do not disturb'}
          aria-label={dndOn ? 'Turn off do not disturb' : 'Turn on do not disturb'}
          aria-pressed={dndOn}
          className={`absolute -bottom-1 -left-1 z-10 inline-flex items-center justify-center w-5 h-5 rounded-full border shadow-md transition cursor-pointer ${
            dndOn
              ? 'bg-violet-600 border-violet-700 text-white'
              : 'bg-slate-900/90 hover:bg-violet-600 border-white/20 text-slate-300 hover:text-white opacity-0 group-hover:opacity-100 focus:opacity-100'
          }`}
        >
          {dndOn ? <BellOff className="w-3 h-3" /> : <Moon className="w-3 h-3" />}
          {dndOn && missed > 0 && (
            <span className="absolute -top-1.5 -right-1.5 min-w-[14px] h-[14px] px-0.5 rounded-full bg-red-600 text-white text-[9px] font-bold leading-[14px] text-center">
              {missed > 9 ? '9+' : missed}
            </span>
          )}
        </button>
      </div>
      </div>
    </div>
  );
}
