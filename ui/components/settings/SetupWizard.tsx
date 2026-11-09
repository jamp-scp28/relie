'use client';

import React, { useState } from 'react';
import { Brain } from 'lucide-react';
import Checks from './Checks';
import Integrations from './Integrations';

const STEPS = ['Welcome', 'Programs', 'Integrations'] as const;

/** First run (no settings.json yet): where things live, the programs Relie needs, optional connections. */
export default function SetupWizard({ workspace, onDone }: { workspace: string; onDone: () => void }) {
  const [step, setStep] = useState(0);
  const [claudeOk, setClaudeOk] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const finish = async () => {
    // saving the settings (defaults) is what marks setup as done
    const res = await fetch('/api/settings', { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: '{}' });
    if (res.ok) onDone();
    else setError(await res.text());
  };

  return (
    <div role="dialog" aria-modal="true" className="fixed inset-0 z-[60] flex items-center justify-center bg-ink/30 backdrop-blur-sm p-4">
      <div className="w-full max-w-lg max-h-[90vh] overflow-y-auto rounded-2xl border border-line bg-sheet p-5 space-y-4 shadow-[0_20px_60px_-20px_color-mix(in_srgb,var(--color-shadow)_60%,transparent)]">
        <div className="flex items-center gap-3">
          <div className="p-2.5 bg-gradient-to-tr from-sun to-amber-300 text-ink rounded-xl">
            <Brain className="w-5 h-5" />
          </div>
          <div>
            <h2 className="text-lg font-bold text-ink">Set up Relie</h2>
            <p className="text-[11px] text-muted">
              Step {step + 1} of {STEPS.length}: {STEPS[step]}
            </p>
          </div>
        </div>

        {step === 0 && (
          <div className="space-y-2 text-xs text-ink leading-relaxed">
            <p>Relie hands your tasks to AI agents that work on this PC, keeps your documents and study material, and runs a work clock with active pauses.</p>
            <p>
              Everything stays in your workspace: <code>{workspace}</code>. It&apos;s yours: Relie never uploads it anywhere unless you ask an agent to
              (and only with a service you connect). You can pick another folder later in Settings.
            </p>
          </div>
        )}
        {step === 1 && (
          <div className="space-y-2">
            <p className="text-xs text-ink">
              Relie needs the <b>claude</b> CLI (your own Claude account) to run agents. The rest is optional: install it now or whenever a plugin needs it.
            </p>
            <Checks onClaudeOk={setClaudeOk} />
          </div>
        )}
        {step === 2 && (
          <div className="space-y-2">
            <p className="text-xs text-ink">Connect your phone via Telegram to interact with agents on the go (optional, can be done later in Settings).</p>
            <Integrations />
          </div>
        )}

        {error && <p className="text-[11px] text-red-700">{error}</p>}
        <div className="flex items-center gap-2 pt-1">
          {step > 0 && (
            <button onClick={() => setStep(step - 1)} className="text-xs text-muted px-2">
              Back
            </button>
          )}
          {step === 1 && !claudeOk && <span className="text-[11px] text-muted">Press Test on claude to continue (or skip if you&apos;ll set it up later).</span>}
          <div className="ml-auto flex gap-2">
            {step === 1 && !claudeOk && (
              <button onClick={() => setStep(2)} className="text-xs text-muted px-2">
                Skip
              </button>
            )}
            {step < STEPS.length - 1 ? (
              <button onClick={() => setStep(step + 1)} disabled={step === 1 && !claudeOk} className="text-xs font-semibold rounded-xl px-4 py-1.5 bg-sun hover:bg-sun/85 disabled:opacity-40 text-ink">
                Next
              </button>
            ) : (
              <button onClick={finish} className="text-xs font-semibold rounded-xl px-4 py-1.5 bg-sun hover:bg-sun/85 text-ink">
                Start using Relie
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
