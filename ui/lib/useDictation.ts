'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  startRecording,
  stopSpeaking,
  transcribe,
  type SttProvider,
} from './voice';

/** Holding Ctrl+D at least this long counts as hold-to-talk; shorter is a tap that toggles. */
const HOLD_MS = 350;

export type DictationState = 'idle' | 'recording' | 'transcribing';

export interface UseDictationOptions {
  sttProvider?: SttProvider;
  voiceLang?: string;
  onResult: (text: string) => void;
  onError?: (err: string) => void;
  onNote?: (note: string) => void;
}

/** Ctrl+D (or Cmd+D on Mac) toggles dictation inside focused chat/prompt inputs. */
export function isDictateHotkey(e: {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}): boolean {
  return (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'd';
}

export function useDictation({
  sttProvider,
  voiceLang,
  onResult,
  onError,
  onNote,
}: UseDictationOptions) {
  const [voice, setVoice] = useState<DictationState>('idle');
  const [resolvedProvider, setResolvedProvider] = useState<SttProvider | undefined>(sttProvider);
  const [resolvedLang, setResolvedLang] = useState<string>(voiceLang ?? 'auto');

  const stopRef = useRef<(() => Promise<Float32Array>) | null>(null);
  const startedAt = useRef(0);

  const cbRef = useRef({ onResult, onError, onNote });
  useEffect(() => {
    cbRef.current = { onResult, onError, onNote };
  });

  useEffect(() => {
    if (sttProvider !== undefined) setResolvedProvider(sttProvider);
  }, [sttProvider]);

  useEffect(() => {
    if (voiceLang !== undefined) setResolvedLang(voiceLang);
  }, [voiceLang]);

  // If caller didn't pass STT settings, load them once from /api/settings.
  useEffect(() => {
    if (sttProvider !== undefined && voiceLang !== undefined) return;
    let cancelled = false;
    fetch('/api/settings')
      .then((r) => (r.ok ? r.json() : null))
      .then((s) => {
        if (cancelled || !s) return;
        if (sttProvider === undefined && s.sttProvider) setResolvedProvider(s.sttProvider);
        if (voiceLang === undefined && s.voiceLang) setResolvedLang(s.voiceLang);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [sttProvider, voiceLang]);

  // Clean up active recording on unmount.
  useEffect(() => {
    return () => {
      void stopRef.current?.().catch(() => {});
      stopRef.current = null;
    };
  }, []);

  const start = useCallback(async () => {
    if (stopRef.current) return;
    cbRef.current.onError?.('');
    stopSpeaking();
    startedAt.current = Date.now();
    setVoice('recording');
    const pending = startRecording();
    stopRef.current = () => pending.then((stop) => stop());
    pending.catch((e: Error) => {
      stopRef.current = null;
      setVoice('idle');
      cbRef.current.onError?.(`Microphone: ${e.message}`);
    });
  }, []);

  const stop = useCallback(
    async (cancel = false) => {
      const s = stopRef.current;
      if (!s) return;
      stopRef.current = null;
      const audio = await s().catch(() => null);
      if (cancel || !audio || Date.now() - startedAt.current < 300) {
        setVoice('idle');
        return;
      }
      if (audio.length < 4000) {
        cbRef.current.onNote?.('No speech heard');
        setVoice('idle');
        return;
      }
      setVoice('transcribing');
      try {
        const text = (await transcribe(audio, resolvedLang, resolvedProvider)).trim();
        if (text) cbRef.current.onResult(text);
        else cbRef.current.onNote?.('No speech heard');
      } catch (e) {
        cbRef.current.onError?.(e instanceof Error ? e.message : String(e));
      } finally {
        setVoice('idle');
      }
    },
    [resolvedLang, resolvedProvider]
  );

  const toggle = useCallback(() => {
    if (stopRef.current) {
      void stop();
    } else if (voice === 'idle') {
      void start();
    }
  }, [start, stop, voice]);

  // Ctrl+D: hold to talk (release stops and transcribes) or tap to toggle (tap again to stop).
  // Auto-repeat keydowns while held are swallowed; they used to toggle the mic straight back off.
  const heldSince = useRef<number | null>(null);
  const stopLatest = useRef(stop);
  useEffect(() => {
    stopLatest.current = stop;
  });

  const hotkeyDown = useCallback(
    (e: { key: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean; repeat: boolean; preventDefault(): void }): boolean => {
      if (!isDictateHotkey(e)) return false;
      e.preventDefault();
      if (e.repeat || heldSince.current !== null) return true;
      if (stopRef.current) {
        void stop(); // tap while recording: stop and transcribe
      } else if (voice === 'idle') {
        heldSince.current = Date.now();
        void start();
      }
      return true;
    },
    [start, stop, voice]
  );

  // The release can land anywhere (focus may move), so listen on the window.
  useEffect(() => {
    const up = (e: KeyboardEvent) => {
      const since = heldSince.current;
      if (since === null) return;
      const k = e.key.toLowerCase();
      if (k !== 'd' && k !== 'control' && k !== 'meta') return;
      heldSince.current = null;
      if (Date.now() - since >= HOLD_MS) void stopLatest.current(); // it was a hold
      // a short tap leaves the mic on until the next Ctrl+D, Escape or the mic button
    };
    const blur = () => {
      if (heldSince.current === null) return;
      const since = heldSince.current;
      heldSince.current = null;
      if (Date.now() - since >= HOLD_MS) void stopLatest.current();
    };
    window.addEventListener('keyup', up, true);
    window.addEventListener('blur', blur);
    return () => {
      window.removeEventListener('keyup', up, true);
      window.removeEventListener('blur', blur);
    };
  }, []);

  return { voice, start, stop, toggle, hotkeyDown };
}
