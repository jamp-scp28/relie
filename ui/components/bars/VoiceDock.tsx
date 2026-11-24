'use client';

import React, { useCallback, useEffect, useRef, useState } from 'react';
import { BellOff, Loader2, Mic, Moon, Send, Sparkles, Volume2, VolumeX, X, Zap } from 'lucide-react';
import {
  reportVoiceState,
  speakText,
  startRecording,
  startThinkingCue,
  stopSpeaking,
  subscribeSpeaking,
  subscribeTtsError,
  transcribeDetailed,
  warmTalking,
  type ServerTts,
  type SttProvider,
  type TalkingEngine,
  type TtsProvider,
} from '@/lib/voice';
import { addToOmnibar, focusOmnibar } from './Omnibar';
import { PTT_LABEL, isPttKey, pttKeyDown, pttKeyUp } from '../../lib/pttHotkey';

type SpokenEntry = {
  id: string;
  at: string;
  source: string;
  text: string;
  priority: string;
  engine: string;
  model: string;
  costUsd: number;
  actionTaken?: string | null;
};

type VoiceStatus = {
  enabled: boolean;
  /** Do-not-disturb: narrations are held back, then spoken as one digest when it's turned off. */
  dnd?: boolean;
  missed?: number;
  engine: TalkingEngine;
  model: string;
  sttProvider: SttProvider;
  sttModel: string;
  ttsProvider: TtsProvider;
  calls: number;
  inputTokens: number;
  outputTokens: number;
  estimatedCostUsd: number;
  history: SpokenEntry[];
};

export type VoiceConfig = {
  voiceLang: string;
  sttProvider: SttProvider;
  ttsProvider: TtsProvider;
  ttsProviders?: ServerTts[];
  ttsVoice: string;
  ttsRate: number;
  talkingEnabled: boolean;
  talkingEngine: TalkingEngine;
  talkingModel: string;
};

type CaptureMode = 'omnibar' | 'talk';

/** Where the wait went in the last spoken turn, in seconds: transcription, first reply text, first audio. */
type TurnTiming = { stt?: number; text?: number; audio?: number; total?: number };

export default function VoiceDock({
  config,
  statusVersion,
  notesFloatingVisible = true,
}: {
  config: VoiceConfig;
  statusVersion: number;
  notesFloatingVisible?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [speaking, setSpeaking] = useState(false);
  const [recordingMode, setRecordingMode] = useState<CaptureMode | null>(null);
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [askInput, setAskInput] = useState('');
  const [status, setStatus] = useState<VoiceStatus | null>(null);
  const [lastStt, setLastStt] = useState<{ provider?: string; model?: string; tookSecs?: number } | null>(null);
  const [lastTurn, setLastTurn] = useState<TurnTiming | null>(null);

  const stopRecRef = useRef<(() => Promise<Float32Array>) | null>(null);
  const startedAtRef = useRef(0);
  const modeRef = useRef<CaptureMode>('omnibar');
  const pressAtRef = useRef(0);

  const refreshStatus = useCallback(() => {
    fetch('/api/voice/status')
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => {
        if (d) setStatus(d);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    refreshStatus();
  }, [refreshStatus, statusVersion, config.talkingEnabled, config.talkingEngine, config.talkingModel, config.ttsProvider, config.ttsProviders?.join(','), config.sttProvider]);

  useEffect(() => subscribeSpeaking(setSpeaking), []);
  useEffect(() => subscribeTtsError(setError), []);

  const askTalkingAgent = useCallback(
    async (text: string, spoken?: { releasedAt: number; sttSecs: number }) => {
      const q = text.trim();
      if (!q) return;
      setError(null);
      setBusyLabel('Thinking…');
      reportVoiceState('thinking');
      const stopCue = config.ttsProvider !== 'off' ? startThinkingCue() : () => {};
      const askedAt = performance.now();
      const timing: TurnTiming = { stt: spoken?.sttSecs };
      const report = () => {
        setLastTurn({ ...timing });
        console.info('[voice] turn', timing);
      };
      try {
        const res = await fetch('/api/voice/ask/stream', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ text: q }),
        });
        if (!res.ok || !res.body) throw new Error((await res.text()) || `HTTP ${res.status}`);

        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buf = '';
        let eventName = '';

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
            const textAt = performance.now();
            const first = timing.text === undefined;
            if (first) timing.text = (textAt - askedAt) / 1000;
            if (sentence && config.ttsProvider !== 'off') {
              stopCue();
              setBusyLabel(null);
              void speakText(sentence, {
                provider: 'auto',
                rate: config.ttsRate,
                lang: config.voiceLang,
                voice: config.ttsVoice,
                onStart: first
                  ? () => {
                      const now = performance.now();
                      timing.audio = (now - textAt) / 1000;
                      timing.total = (now - (spoken?.releasedAt ?? askedAt)) / 1000;
                      report();
                    }
                  : undefined,
              });
            } else if (first) report();
          } else if (ev === 'done') {
            refreshStatus();
          } else if (ev === 'error') {
            const msg = typeof payload.error === 'string' ? payload.error : 'Talking agent error';
            setError(msg);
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
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        stopCue();
        setBusyLabel(null);
        reportVoiceState('idle');
      }
    },
    [config.ttsProvider, config.ttsRate, config.ttsVoice, config.voiceLang, refreshStatus]
  );

  const deliverTranscript = useCallback(
    (text: string, mode: CaptureMode, releasedAt?: number) => {
      const clean = text.trim();
      if (!clean) {
        setError('No speech heard');
        return;
      }
      if (mode === 'talk') {
        const spoken =
          releasedAt === undefined ? undefined : { releasedAt, sttSecs: (performance.now() - releasedAt) / 1000 };
        void askTalkingAgent(clean, spoken);
      } else {
        addToOmnibar(clean);
      }
    },
    [askTalkingAgent]
  );

  const beginCapture = useCallback(
    (mode: CaptureMode) => {
      if (stopRecRef.current) return;
      setError(null);
      stopSpeaking();
      reportVoiceState('listening');
      modeRef.current = mode;
      startedAtRef.current = Date.now();
      setRecordingMode(mode);
      if (mode === 'talk') warmTalking();

      const pending = startRecording();
      stopRecRef.current = () => pending.then((stop) => stop());
      pending.catch((e: Error) => {
        stopRecRef.current = null;
        setRecordingMode(null);
        reportVoiceState('idle');
        setError(`Microphone: ${e.message}`);
      });
    },
    []
  );

  const endCapture = useCallback(
    async (cancel = false) => {
      const stop = stopRecRef.current;
      if (!stop) return;
      stopRecRef.current = null;
      const mode = modeRef.current;
      setRecordingMode(null);
      const releasedAt = performance.now();

      const audio = await stop().catch(() => null);
      if (cancel || !audio || Date.now() - startedAtRef.current < 300) {
        reportVoiceState('idle');
        return;
      }
      if (audio.length < 4000) {
        reportVoiceState('idle');
        setError('No speech heard');
        return;
      }

      setBusyLabel('Transcribing…');
      reportVoiceState('thinking');
      try {
        const res = await transcribeDetailed(audio, config.voiceLang, config.sttProvider);
        if (res.provider || typeof res.tookSecs === 'number') {
          setLastStt({ provider: res.provider, model: res.model, tookSecs: res.tookSecs });
        }
        if (mode !== 'talk' || !res.text.trim()) {
          reportVoiceState('idle');
        }
        deliverTranscript(res.text, mode, releasedAt);
      } catch (e) {
        reportVoiceState('idle');
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusyLabel(null);
      }
    },
    [config.sttProvider, config.voiceLang, deliverTranscript]
  );

  const capRef = useRef({ beginCapture, endCapture });
  useEffect(() => {
    capRef.current = { beginCapture, endCapture };
  });

  // Push-to-talk (hold Ctrl+Alt+S, or legacy Right Ctrl, in Relie): talks to the agent
  // directly, never touches the Omnibar. The desktop shell also sends `relie:ptt` down/up for the same combo
  // pressed anywhere in Windows (Relie behind other apps or in the tray). Capture phase so
  // inner handlers (radar S = snooze, inputs) never see the combo first.
  useEffect(() => {
    const capturing = () => !!stopRecRef.current;
    let fromShell = false; // capture started by the system-wide hotkey
    const down = (e: KeyboardEvent) => {
      const t = pttKeyDown(e);
      if (t) {
        e.preventDefault();
        e.stopPropagation();
        if (t === 'start' && !capturing()) {
          fromShell = false;
          capRef.current.beginCapture('talk');
        }
      } else if (!isPttKey(e.code) && capturing()) {
        void capRef.current.endCapture(true);
      }
    };
    const up = (e: KeyboardEvent) => {
      if (pttKeyUp(e, capturing())) void capRef.current.endCapture();
    };
    // Losing focus cancels an in-app hold, but not one started by the system-wide hotkey (Relie isn't focused then).
    const blur = () => {
      if (!fromShell) void capRef.current.endCapture(true);
    };
    const shell = (e: Event) => {
      const phase = (e as CustomEvent<string>).detail;
      if (phase === 'down' && !capturing()) {
        fromShell = true;
        capRef.current.beginCapture('talk');
      } else if (phase === 'cancel') {
        fromShell = false;
        if (capturing()) void capRef.current.endCapture(true);
      } else if (phase === 'up') {
        fromShell = false;
        if (capturing()) void capRef.current.endCapture();
      }
    };
    window.addEventListener('keydown', down, true);
    window.addEventListener('keyup', up, true);
    window.addEventListener('blur', blur);
    window.addEventListener('relie:ptt', shell);
    return () => {
      window.removeEventListener('relie:ptt', shell);
      window.removeEventListener('keydown', down, true);
      window.removeEventListener('keyup', up, true);
      window.removeEventListener('blur', blur);
    };
  }, []);

  const toggleDnd = async () => {
    const on = !status?.dnd;
    setStatus((s) => (s ? { ...s, dnd: on } : s));
    const res = await fetch('/api/voice/dnd', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ on }),
    }).catch(() => null);
    if (res?.ok) {
      const d = (await res.json()) as { dnd: boolean; missed: number };
      setStatus((s) => (s ? { ...s, dnd: d.dnd, missed: d.missed } : s));
    } else refreshStatus();
  };
  const dndOn = !!status?.dnd;
  const missed = status?.missed ?? 0;

  const toggleTalking = async () => {
    await fetch('/api/settings', {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ talkingEnabled: !config.talkingEnabled }),
    }).catch(() => {});
  };

  return (
    <>
      {/* Global live push-to-talk / transcribing / error banner */}
      {(recordingMode || busyLabel || error) && (
        <div className="fixed bottom-16 left-1/2 -translate-x-1/2 z-[60] flex items-center gap-2 px-3.5 py-2 rounded-full bg-card/95 border border-line shadow-xl backdrop-blur-md text-xs font-medium text-ink">
          {recordingMode ? (
            <>
              <span className="w-2.5 h-2.5 rounded-full bg-red-600 animate-pulse" />
              <span>
                {recordingMode === 'talk'
                  ? `Listening for Relie… release ${PTT_LABEL} to ask`
                  : 'Listening… release to dictate into the Omnibar'}
              </span>
            </>
          ) : busyLabel ? (
            <>
              <Loader2 className="w-3.5 h-3.5 animate-spin text-azure" />
              <span>{busyLabel}</span>
            </>
          ) : error ? (
            <>
              <span className="text-red-600">{error}</span>
              <button
                type="button"
                onClick={() => setError(null)}
                className="text-muted hover:text-ink cursor-pointer"
                aria-label="Dismiss voice error"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            </>
          ) : null}
        </div>
      )}

      {/* Floating Voice & Talking Agent Pill (bottom-right) */}
      <div className={`fixed bottom-4 ${notesFloatingVisible ? 'right-28' : 'right-4'} z-40 flex items-center gap-1.5`}>
        <div className="relative group">
          {/* Hover card: voice status, live cost and the console button live here; only the face sits in the dock. */}
          {!open && !recordingMode && (
            <div className="absolute bottom-full right-0 pb-2 hidden group-hover:block group-focus-within:block">
              <div className="w-60 rounded-xl bg-card/95 border border-line shadow-xl backdrop-blur-md p-2.5 space-y-2 text-[11px] text-ink">
                <button
                  type="button"
                  onClick={() => setOpen(true)}
                  title="Talking Agent console & live cost"
                  className={`w-full inline-flex items-center justify-between gap-1.5 px-2.5 py-1.5 rounded-lg border text-xs font-semibold transition cursor-pointer ${
                    config.talkingEnabled
                      ? 'bg-azure-soft border-azure-line text-azure'
                      : 'bg-paper hover:bg-card border-line text-ink'
                  }`}
                >
                  <span className="inline-flex items-center gap-1.5">
                    {config.talkingEnabled ? <Volume2 className="w-3.5 h-3.5" /> : <VolumeX className="w-3.5 h-3.5 text-muted" />}
                    Voice console
                  </span>
                  <span className="text-[10px] font-mono opacity-80">
                    {status?.calls ?? 0} calls · ${(status?.estimatedCostUsd ?? 0).toFixed(4)}
                  </span>
                </button>
                <button
                  type="button"
                  onClick={toggleDnd}
                  title={dndOn ? 'Turn off and hear what you missed' : 'Hold narrations back until you turn this off'}
                  className={`w-full inline-flex items-center justify-between gap-1.5 px-2.5 py-1.5 rounded-lg border text-xs font-semibold transition cursor-pointer ${
                    dndOn ? 'bg-violet-500/15 border-violet-500/40 text-violet-700' : 'bg-paper hover:bg-card border-line text-ink'
                  }`}
                >
                  <span className="inline-flex items-center gap-1.5">
                    {dndOn ? <BellOff className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5 text-muted" />}
                    Do not disturb
                  </span>
                  <span className="text-[10px] font-mono opacity-80">
                    {dndOn ? (missed ? `${missed} held` : 'ON') : 'OFF'}
                  </span>
                </button>
                <ul className="space-y-0.5 text-muted leading-snug">
                  <li><span className="text-ink font-medium">Tap</span> the mic to open the Omnibar</li>
                  <li><span className="text-ink font-medium">Hold</span> the mic to dictate into it</li>
                  <li><span className="text-ink font-medium">Hold {PTT_LABEL}</span> to talk to Relie</li>
                  <li><span className="text-ink font-medium">Tap {PTT_LABEL}</span> for Point &amp; Ask</li>
                </ul>
              </div>
            </div>
          )}
          <button
            type="button"
            onPointerDown={(e) => {
              e.currentTarget.setPointerCapture(e.pointerId);
              pressAtRef.current = Date.now();
              beginCapture('omnibar');
            }}
            onPointerUp={() => {
              // Quick tap opens the Omnibar; a real hold dictates into it.
              if (Date.now() - pressAtRef.current < 250) {
                void endCapture(true);
                focusOmnibar();
              } else void endCapture();
            }}
            onPointerCancel={() => void endCapture(true)}
            aria-label="Relie voice: tap to open the Omnibar, hold to dictate"
            className={`w-10 h-10 rounded-full border shadow-lg flex items-center justify-center cursor-pointer select-none transition ${
              recordingMode
                ? 'bg-red-600 border-red-400 text-white animate-pulse'
                : speaking
                  ? 'bg-azure border-azure-line text-white'
                  : busyLabel
                    ? 'bg-card border-azure-line text-azure'
                    : dndOn
                      ? 'bg-card/80 border-line text-muted opacity-70'
                      : 'bg-card/95 hover:bg-card border-line text-ink'
            }`}
          >
            {busyLabel ? (
              <Loader2 className="w-4 h-4 animate-spin" />
            ) : speaking ? (
              <Volume2 className="w-4 h-4" />
            ) : (
              <Mic className="w-4 h-4" />
            )}
          </button>
          {/* Stop-speaking badge on the face itself when talking */}
          {speaking && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                stopSpeaking();
              }}
              title="Stop speaking"
              aria-label="Stop speaking"
              className="absolute -top-1 -right-1 z-10 inline-flex items-center justify-center w-5 h-5 rounded-full bg-slate-900/90 hover:bg-rose-600 border border-white/20 text-slate-200 hover:text-white shadow-md transition cursor-pointer"
            >
              <X className="w-3 h-3" />
            </button>
          )}
          {/* Do-not-disturb switch on the face itself: always shown while on, on hover while off. */}
          <button
            type="button"
            onClick={toggleDnd}
            title={dndOn ? `Do not disturb is on${missed ? ` · ${missed} held back` : ''}. Click to hear what you missed.` : 'Do not disturb'}
            aria-label={dndOn ? 'Turn off do not disturb' : 'Turn on do not disturb'}
            aria-pressed={dndOn}
            className={`absolute -top-1 -left-1 z-10 inline-flex items-center justify-center w-5 h-5 rounded-full border shadow-md transition cursor-pointer ${
              dndOn
                ? 'bg-violet-600 border-violet-700 text-white'
                : 'bg-card border-line text-muted hover:text-ink opacity-0 group-hover:opacity-100 focus:opacity-100'
            }`}
          >
            <Moon className="w-3 h-3" />
            {dndOn && missed > 0 && (
              <span className="absolute -top-1.5 -right-1.5 min-w-[14px] h-[14px] px-0.5 rounded-full bg-red-600 text-white text-[9px] font-bold leading-[14px] text-center">
                {missed > 9 ? '9+' : missed}
              </span>
            )}
          </button>
        </div>
      </div>

      {/* Talking Agent Popover */}
      {open && (
        <div className="fixed bottom-16 right-4 z-50 w-[360px] max-w-[calc(100vw-2rem)] rounded-2xl bg-card border border-line shadow-2xl p-3 space-y-2.5 text-xs">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              {config.talkingEngine === 'claude' || config.talkingEngine === 'anthropic' ? (
                <Sparkles className="w-3.5 h-3.5 text-apricot" />
              ) : (
                <Zap className="w-3.5 h-3.5 text-azure" />
              )}
              <span className="font-bold text-ink">Talking Agent</span>
              <span className="text-[10px] font-mono text-muted">
                {status?.engine ?? config.talkingEngine} · {status?.model || config.talkingModel || 'default'}
              </span>
            </div>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={toggleTalking}
                className={`px-2 py-0.5 rounded-full text-[10px] font-semibold border cursor-pointer ${
                  config.talkingEnabled
                    ? 'bg-emerald-500/15 border-emerald-500/40 text-emerald-700'
                    : 'bg-paper border-line text-muted'
                }`}
              >
                {config.talkingEnabled ? 'Auto: ON' : 'Auto: OFF'}
              </button>
              <button type="button" onClick={() => setOpen(false)} className="text-muted hover:text-ink p-0.5 cursor-pointer">
                <X className="w-3.5 h-3.5" />
              </button>
            </div>
          </div>

          <div className="flex items-center justify-between text-[10px] font-mono text-muted bg-paper/70 rounded-lg px-2 py-1 border border-line/70">
            <span>
              STT: {lastStt?.provider ?? config.sttProvider}
              {typeof lastStt?.tookSecs === 'number' ? ` (${lastStt.tookSecs.toFixed(1)}s)` : ''}
            </span>
            <span>
              TTS: {config.ttsProvider}
            </span>
            <span>
              {status?.calls ?? 0} calls · ${(status?.estimatedCostUsd ?? 0).toFixed(4)}
            </span>
          </div>
          {lastTurn && (
            <div
              className="text-[10px] font-mono text-muted px-2"
              title="Last spoken turn: time to transcribe, then to the first reply text, then to the first audio"
            >
              Last turn:{' '}
              {[
                lastTurn.stt !== undefined && `heard ${lastTurn.stt.toFixed(1)}s`,
                lastTurn.text !== undefined && `reply ${lastTurn.text.toFixed(1)}s`,
                lastTurn.audio !== undefined && `voice ${lastTurn.audio.toFixed(1)}s`,
                lastTurn.total !== undefined && `total ${lastTurn.total.toFixed(1)}s`,
              ]
                .filter(Boolean)
                .join(' · ')}
            </div>
          )}

          <form
            onSubmit={(e) => {
              e.preventDefault();
              const t = askInput;
              setAskInput('');
              void askTalkingAgent(t);
            }}
            className="flex gap-1.5"
          >
            <input
              value={askInput}
              onChange={(e) => setAskInput(e.target.value)}
              placeholder="Ask Relie what's running, or give a command…"
              className="flex-1 min-w-0 bg-paper border border-line rounded-xl px-2.5 py-1.5 text-xs text-ink focus:outline-none focus:border-azure"
            />
            <button
              type="button"
              onPointerDown={(e) => {
                e.currentTarget.setPointerCapture(e.pointerId);
                beginCapture('talk');
              }}
              onPointerUp={() => void endCapture()}
              onPointerCancel={() => void endCapture(true)}
              title="Hold to speak"
              className={`px-2.5 rounded-xl border cursor-pointer flex items-center justify-center ${
                recordingMode === 'talk' ? 'bg-red-600 text-white border-red-400' : 'bg-paper border-line text-muted hover:text-ink'
              }`}
            >
              <Mic className="w-3.5 h-3.5" />
            </button>
            <button
              type="submit"
              disabled={!askInput.trim() || !!busyLabel}
              className="px-2.5 rounded-xl bg-sun hover:bg-sun/85 text-ink font-semibold disabled:opacity-40 cursor-pointer flex items-center justify-center"
              aria-label="Ask talking agent"
            >
              <Send className="w-3.5 h-3.5" />
            </button>
          </form>

          <div className="max-h-48 overflow-y-auto space-y-1.5 pr-0.5">
            {(status?.history ?? []).slice().reverse().map((h) => (
              <div key={h.id} className="rounded-lg bg-paper/75 border border-line/70 px-2 py-1.5 space-y-0.5">
                <div className="flex items-center justify-between text-[10px] font-mono text-faint">
                  <span>
                    {h.source} · {h.model}
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      void speakText(h.text, {
                        provider: 'auto',
                        rate: config.ttsRate,
                        lang: config.voiceLang,
                        voice: config.ttsVoice,
                      })
                    }
                    className="hover:text-ink cursor-pointer"
                    title="Replay audio"
                  >
                    <Volume2 className="w-3 h-3" />
                  </button>
                </div>
                <p className="text-[11px] text-ink leading-snug">{h.text}</p>
                {h.actionTaken && <p className="text-[10px] font-mono text-azure">↳ {h.actionTaken}</p>}
              </div>
            ))}
            {(!status || status.history.length === 0) && (
              <p className="text-[11px] text-muted text-center py-2">
                Turn Auto ON to narrate finished sessions & approvals, or hold the mic to talk.
              </p>
            )}
          </div>
        </div>
      )}
    </>
  );
}
