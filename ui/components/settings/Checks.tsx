'use client';

import React, { useCallback, useEffect, useState } from 'react';
import { CheckCircle2, XCircle, Loader2, RefreshCw } from 'lucide-react';

type Check = { name: string; required: boolean; what: string; install: string; found: string | null };

/** Programs Relie uses: found (with version) or how to install them. claude also gets a live "Test" (one tiny prompt). */
export default function Checks({ onClaudeOk }: { onClaudeOk?: (ok: boolean) => void }) {
  const [checks, setChecks] = useState<Check[] | null>(null);
  const [test, setTest] = useState<{ state: 'idle' | 'running' | 'ok' | 'failed'; msg?: string }>({ state: 'idle' });

  const load = useCallback(() => {
    fetch('/api/settings/checks')
      .then((r) => r.json())
      .then((v) => setChecks(v.checks))
      .catch(() => setChecks([]));
  }, []);
  useEffect(load, [load]);

  const testClaude = async () => {
    setTest({ state: 'running' });
    const res = await fetch('/api/settings/checks/claude', { method: 'POST' });
    const ok = res.ok;
    setTest(ok ? { state: 'ok' } : { state: 'failed', msg: await res.text() });
    onClaudeOk?.(ok);
  };

  if (!checks) {
    return (
      <p className="flex items-center gap-1.5 text-xs text-muted">
        <Loader2 className="w-3.5 h-3.5 animate-spin" /> Looking for programs…
      </p>
    );
  }
  return (
    <div className="space-y-2.5">
      <ul className="space-y-2">
        {checks.map((c) => {
          const missingRequired = !c.found && c.required;
          const claudeBtnCls =
            test.state === 'ok'
              ? 'border-ok-line bg-ok-soft text-emerald-700'
              : test.state === 'failed'
                ? 'border-red-200 bg-red-50 text-red-700 hover:brightness-110'
                : 'border-azure-line bg-azure-soft text-azure hover:brightness-110';
          return (
            <li
              key={c.name}
              className={`flex items-start gap-2.5 rounded-xl border px-3 py-2.5 ${
                missingRequired ? 'border-red-200 bg-red-50' : 'border-line bg-card'
              }`}
            >
              {c.found ? (
                <CheckCircle2 className="w-4 h-4 text-emerald-600 shrink-0 mt-0.5" />
              ) : (
                <XCircle className={`w-4 h-4 shrink-0 mt-0.5 ${c.required ? 'text-red-600' : 'text-faint'}`} />
              )}
              <div className="min-w-0 flex-1 space-y-0.5">
                <p className="text-xs text-ink">
                  <b>{c.name}</b>{' '}
                  {c.required ? (
                    <span className={c.found ? 'text-faint' : 'text-red-700 font-medium'}>(required)</span>
                  ) : (
                    <span className="text-faint">(optional)</span>
                  )}{' '}
                  · {c.what}
                </p>
                {c.found ? (
                  <p className="text-[11px] text-muted truncate">{c.found}</p>
                ) : (
                  <p className="text-[11px] text-muted">
                    Install:{' '}
                    <code className="select-all rounded border border-line bg-paper px-1.5 py-0.5 font-mono text-[10.5px] text-ink">
                      {c.install}
                    </code>
                  </p>
                )}
              </div>
              {c.name === 'claude' && c.found && (
                <button
                  type="button"
                  onClick={testClaude}
                  disabled={test.state === 'running'}
                  title="Sends one tiny prompt to check claude is logged in"
                  className={`self-start shrink-0 text-[11px] font-semibold rounded-full border px-2.5 py-0.5 disabled:opacity-50 cursor-pointer disabled:cursor-default transition ${claudeBtnCls}`}
                >
                  {test.state === 'running' ? 'Testing…' : test.state === 'ok' ? 'Works ✓' : 'Test'}
                </button>
              )}
            </li>
          );
        })}
      </ul>
      {test.state === 'failed' && (
        <p className="rounded-lg border border-red-200 bg-red-50 px-2.5 py-1.5 text-[11px] text-red-700">
          {test.msg} (run <code className="font-mono">claude</code> in a terminal once to log in)
        </p>
      )}
      <button
        type="button"
        onClick={() => {
          setChecks(null);
          load();
        }}
        className="flex items-center gap-1 text-[11px] text-azure hover:underline cursor-pointer"
      >
        <RefreshCw className="w-3 h-3" /> Check again
      </button>
    </div>
  );
}
