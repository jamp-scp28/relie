'use client';

import React, { useState } from 'react';

type LocalModelProgress = {
  stage: string;
  bytesDone: number;
  bytesTotal?: number | null;
  percent: number;
};

export type LocalModelVariant = 'auto' | 'fp32' | 'fp16' | 'int8';

export type LocalModelStatus = {
  installed: boolean;
  loaded: boolean;
  executionProvider?: string | null;
  activeVariant?: 'fp32' | 'fp16' | 'int8';
  loadedVariant?: 'fp32' | 'fp16' | 'int8' | null;
  recommendedVariant?: 'fp32' | 'fp16' | 'int8';
  variants?: {
    fp32?: { installed: boolean };
    fp16?: { installed: boolean };
    int8?: { installed: boolean };
  };
  downloading: boolean;
  progress?: LocalModelProgress | null;
  gpuName?: string | null;
  gpuVramMb?: number | null;
  error?: string | null;
};

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** Download/status card for an on-demand local model served at /api/voice/<endpoint>/{status,install}. */
export default function LocalModelCard({
  endpoint,
  title,
  variant,
  onVariantChange,
  sizeHints,
}: {
  endpoint: 'kokoro' | 'parakeet';
  title: string;
  variant: LocalModelVariant;
  onVariantChange: (v: LocalModelVariant) => void;
  sizeHints: { fp32: string; fp16: string; int8: string };
}) {
  const [st, setSt] = useState<LocalModelStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const refresh = React.useCallback(async () => {
    try {
      const res = await fetch(`/api/voice/${endpoint}/status`);
      if (res.ok) setSt((await res.json()) as LocalModelStatus);
    } catch {
      // ignore
    }
  }, [endpoint]);

  React.useEffect(() => {
    void refresh();
  }, [refresh]);

  React.useEffect(() => {
    if (!busy && !st?.downloading) return;
    const id = window.setInterval(() => {
      void refresh();
    }, 400);
    return () => window.clearInterval(id);
  }, [busy, st?.downloading, refresh]);

  const effectiveVariant: 'fp32' | 'fp16' | 'int8' =
    variant === 'int8' || variant === 'fp16' || variant === 'fp32'
      ? variant
      : (st?.activeVariant ?? st?.recommendedVariant ?? 'int8');
  const variantInstalled = st?.variants ? !!st.variants[effectiveVariant]?.installed : !!st?.installed;
  const variantLoaded = !!st?.loaded && (!st.loadedVariant || st.loadedVariant === effectiveVariant);

  const install = async () => {
    setBusy(true);
    setErr(null);
    try {
      const res = await fetch(`/api/voice/${endpoint}/install?variant=${effectiveVariant}`, { method: 'POST' });
      if (!res.ok) {
        setErr((await res.text()) || `HTTP ${res.status}`);
      } else {
        setSt((await res.json()) as LocalModelStatus);
      }
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      void refresh();
    }
  };

  const prog = st?.progress;
  const isDownloading = busy || !!st?.downloading;

  return (
    <div className="col-span-2 rounded-xl border border-white/10 bg-white/[0.03] px-2.5 py-2 text-[11px] text-muted space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <div className="min-w-0">
          <p className="font-medium text-ink">{title}</p>
          <p className="text-[10px] text-muted">
            {st
              ? st.gpuName
                ? `GPU: ${st.gpuName} (${st.gpuVramMb ?? 0} MB)`
                : 'No dedicated GPU (CPU · INT8 recommended)'
              : 'Checking hardware…'}
            {variantInstalled
              ? variantLoaded
                ? ` · Ready (${effectiveVariant.toUpperCase()} · ${st?.executionProvider ?? 'CPU'})`
                : ` · ${effectiveVariant.toUpperCase()} downloaded (loads on first use)`
              : ` · ${effectiveVariant.toUpperCase()} not downloaded (${sizeHints[effectiveVariant]})`}
          </p>
        </div>
        <div className="flex items-center gap-1.5 shrink-0">
          <select
            value={variant}
            onChange={(e) => onVariantChange(e.target.value as LocalModelVariant)}
            title="Model precision (INT8 is smaller and runs on CPU without a dedicated GPU)"
            className="bg-paper border border-line rounded px-1.5 py-1 text-[10px] text-ink"
          >
            <option value="auto">
              Auto ({(st?.recommendedVariant ?? 'int8').toUpperCase()})
            </option>
            <option value="int8">INT8 (CPU / low-resource)</option>
            <option value="fp16">FP16 (Half VRAM / GPU)</option>
            <option value="fp32">FP32 (Full / GPU)</option>
          </select>
          {!variantInstalled && (
            <button
              type="button"
              disabled={isDownloading}
              onClick={() => void install()}
              className="rounded border border-line bg-paper px-2 py-1 text-[10px] font-medium text-ink hover:border-azure cursor-pointer disabled:opacity-40"
            >
              {isDownloading ? 'Downloading…' : `Download ${effectiveVariant.toUpperCase()}`}
            </button>
          )}
        </div>
      </div>
      {isDownloading && (
        <div className="space-y-1">
          <div className="flex items-center justify-between text-[10px] text-muted">
            <span>{prog?.stage ?? 'Starting download…'}</span>
            <span className="font-mono">
              {prog?.bytesTotal
                ? `${formatMb(prog.bytesDone)} / ${formatMb(prog.bytesTotal)} · ${prog.percent}%`
                : `${prog?.percent ?? 0}%`}
            </span>
          </div>
          <div className="h-1.5 w-full rounded-full bg-paper overflow-hidden border border-line">
            <div
              className="h-full bg-azure transition-all duration-200"
              style={{ width: `${Math.max(2, prog?.percent ?? 0)}%` }}
            />
          </div>
        </div>
      )}
      {(err || st?.error) && <p className="text-[10px] text-red-500">{err ?? st?.error}</p>}
    </div>
  );
}
