'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  startBrowserRecognition,
  startRecording,
  stopSpeaking,
  transcribe,
  type SttProvider,
} from './voice';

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
  const stopBrowserRef = useRef<(() => void) | null>(null);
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
      stopBrowserRef.current?.();
      stopBrowserRef.current = null;
      void stopRef.current?.().catch(() => {});
      stopRef.current = null;
    };
  }, []);

  const start = useCallback(async () => {
    if (stopRef.current || stopBrowserRef.current) return;
    cbRef.current.onError?.('');
    stopSpeaking();
    startedAt.current = Date.now();
    setVoice('recording');
    if (resolvedProvider === 'browser') {
      stopBrowserRef.current = startBrowserRecognition(
        resolvedLang,
        (text) => {
          stopBrowserRef.current = null;
          setVoice('idle');
          if (text) cbRef.current.onResult(text);
          else cbRef.current.onNote?.('No speech heard');
        },
        (err) => {
          stopBrowserRef.current = null;
          setVoice('idle');
          cbRef.current.onError?.(err);
        }
      );
      return;
    }
    const pending = startRecording();
    stopRef.current = () => pending.then((stop) => stop());
    pending.catch((e: Error) => {
      stopRef.current = null;
      setVoice('idle');
      cbRef.current.onError?.(`Microphone: ${e.message}`);
    });
  }, [resolvedLang, resolvedProvider]);

  const stop = useCallback(
    async (cancel = false) => {
      if (stopBrowserRef.current) {
        const stopB = stopBrowserRef.current;
        stopBrowserRef.current = null;
        setVoice('idle');
        stopB();
        return;
      }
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
    if (stopRef.current || stopBrowserRef.current) {
      void stop();
    } else if (voice === 'idle') {
      void start();
    }
  }, [start, stop, voice]);

  return { voice, start, stop, toggle };
}
