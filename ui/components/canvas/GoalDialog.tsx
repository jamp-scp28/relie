'use client';

import React, { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Target, X, CheckCircle2, Trash2, Pencil } from 'lucide-react';
import { pasteImages, withPiece } from '../drawer/shared';

// The Decisions panel's goal dialogs, in place of the browser's prompt()/confirm():
// - create: make a proposed step a goal (asks "done when" and what's out of scope)
// - edit:   change a goal's title, done-when and non-goals
// - close:  finish a goal (done) or drop it; either way its pending steps go away
export type GoalDialogState =
  | { mode: 'create'; proposalId: number; title: string; project?: string | null }
  | { mode: 'edit'; goalId: number; title: string; doneWhen: string; nonGoals: string; project?: string | null }
  | { mode: 'close'; goalId: number; title: string; doneWhen?: string; openSteps: number; project?: string | null };

export type GoalDialogResult =
  | { mode: 'create'; doneWhen: string; nonGoals: string }
  | { mode: 'edit'; title: string; doneWhen: string; nonGoals: string }
  | { mode: 'close'; status: 'done' | 'dropped' };

const field =
  'w-full text-sm rounded-xl border border-line bg-paper/70 px-3 py-2 text-ink placeholder:text-faint focus:outline-none focus:border-azure focus:ring-2 focus:ring-azure/25 transition resize-none';

export default function GoalDialog({
  state,
  busy,
  error,
  onSubmit,
  onCancel,
}: {
  state: GoalDialogState;
  busy?: boolean;
  error?: string | null;
  onSubmit: (r: GoalDialogResult) => void;
  onCancel: () => void;
}) {
  const [title, setTitle] = useState(state.mode === 'edit' ? state.title : '');
  const [doneWhen, setDoneWhen] = useState(state.mode === 'edit' ? state.doneWhen : '');
  const [nonGoals, setNonGoals] = useState(state.mode === 'edit' ? state.nonGoals : '');
  const [pasteError, setPasteError] = useState<string | null>(null);
  const first = useRef<HTMLTextAreaElement | HTMLInputElement | null>(null);
  useEffect(() => {
    const t = setTimeout(() => first.current?.focus(), 30);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        onCancel();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => {
      clearTimeout(t);
      window.removeEventListener('keydown', onKey, true);
    };
  }, [onCancel]);

  const submit = () => {
    if (busy) return;
    if (state.mode === 'create') onSubmit({ mode: 'create', doneWhen: doneWhen.trim(), nonGoals: nonGoals.trim() });
    else if (state.mode === 'edit') {
      if (!title.trim()) return;
      onSubmit({ mode: 'edit', title: title.trim(), doneWhen: doneWhen.trim(), nonGoals: nonGoals.trim() });
    }
  };
  // Enter submits from a one-line field, Ctrl+Enter from a textarea.
  const keys = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey || e.currentTarget.tagName === 'INPUT')) {
      e.preventDefault();
      submit();
    }
  };

  const heading = state.mode === 'create' ? 'Make it a goal' : state.mode === 'edit' ? 'Edit goal' : 'Close goal';
  const Icon = state.mode === 'edit' ? Pencil : Target;

  if (typeof document === 'undefined') return null;
  return createPortal(
    <div
      className="cockpit-theme fixed inset-0 z-[90] flex items-center justify-center p-4 bg-black/35 backdrop-blur-md animate-backdropIn"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="goal-dialog-title"
        className="cockpit-glass w-full max-w-md rounded-3xl border border-white/14 overflow-hidden animate-dialogIn text-ink"
      >
        {/* Header */}
        <div className="flex items-start gap-3 px-5 pt-5 pb-3">
          <div className="w-9 h-9 rounded-2xl bg-apricot-soft border border-apricot-line text-apricot flex items-center justify-center shrink-0">
            <Icon className="w-4.5 h-4.5" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2">
              <h3 id="goal-dialog-title" className="text-[15px] font-bold text-ink">
                {heading}
              </h3>
              {state.project && (
                <span className="text-[10px] font-mono px-1.5 py-0.5 rounded-md bg-paper border border-line text-muted truncate">
                  {state.project}
                </span>
              )}
            </div>
            {state.mode !== 'edit' && <p className="mt-0.5 text-[13px] leading-snug text-ink/85 break-words line-clamp-3">{state.title}</p>}
          </div>
          <button
            type="button"
            onClick={onCancel}
            aria-label="Close"
            className="p-1.5 -mr-1.5 -mt-1 rounded-xl text-muted hover:text-ink hover:bg-paper transition cursor-pointer shrink-0"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Body */}
        <div className="px-5 pb-4 space-y-3.5">
          {state.mode === 'close' ? (
            <>
              {state.doneWhen && (
                <div className="rounded-2xl bg-paper/70 border border-line px-3 py-2">
                  <div className="text-[10px] font-mono uppercase tracking-wider text-muted">Done when</div>
                  <p className="text-xs text-ink mt-0.5 break-words">{state.doneWhen}</p>
                </div>
              )}
              <p className="text-xs text-muted leading-relaxed">
                {state.openSteps > 0
                  ? `Its ${state.openSteps} pending step${state.openSteps === 1 ? ' is' : 's are'} cleared and nothing new is proposed under it.`
                  : 'Nothing new is proposed under it.'}{' '}
                Agents already running keep going.
              </p>
            </>
          ) : (
            <>
              {state.mode === 'edit' && (
                <label className="block space-y-1">
                  <span className="text-[11px] font-semibold text-ink">Goal</span>
                  <input
                    ref={(el) => {
                      first.current = el;
                    }}
                    value={title}
                    onChange={(e) => setTitle(e.target.value)}
                    onKeyDown={keys}
                    className={field}
                  />
                </label>
              )}
              <label className="block space-y-1">
                <span className="text-[11px] font-semibold text-ink">Done when</span>
                <textarea
                  ref={(el) => {
                    if (state.mode === 'create') first.current = el;
                  }}
                  value={doneWhen}
                  onChange={(e) => setDoneWhen(e.target.value)}
                  onPaste={(e) => pasteImages(e, (ref) => setDoneWhen((cur) => withPiece(cur, ref)), setPasteError)}
                  onKeyDown={keys}
                  rows={2}
                  placeholder="e.g. tests pass and it's pushed to main"
                  className={field}
                />
                <span className="block text-[10.5px] text-faint">Agents stop proposing steps and offer to mark it done once this is true.</span>
              </label>
              <label className="block space-y-1">
                <span className="text-[11px] font-semibold text-ink">
                  Out of scope <span className="font-normal text-faint">(optional)</span>
                </span>
                <textarea
                  value={nonGoals}
                  onChange={(e) => setNonGoals(e.target.value)}
                  onPaste={(e) => pasteImages(e, (ref) => setNonGoals((cur) => withPiece(cur, ref)), setPasteError)}
                  onKeyDown={keys}
                  rows={2}
                  placeholder="e.g. no refactors, don't touch the server"
                  className={field}
                />
              </label>
              {state.mode === 'create' && (
                <div className="flex flex-wrap gap-1.5 text-[10px] font-mono text-muted">
                  <span className="px-2 py-0.5 rounded-full bg-paper border border-line">steps must serve it</span>
                  <span className="px-2 py-0.5 rounded-full bg-paper border border-line">≤ 3 open at once</span>
                  <span className="px-2 py-0.5 rounded-full bg-paper border border-line">review after 4 in a row</span>
                </div>
              )}
            </>
          )}
          {(pasteError || error) && <p className="px-2.5 py-1.5 rounded-xl bg-red-50 border border-red-200 text-[11px] text-red-700">{pasteError || error}</p>}
        </div>

        {/* Footer */}
        <div className="flex items-center gap-2 px-5 py-3.5 bg-paper/55 border-t border-line">
          {state.mode !== 'close' && <span className="text-[10.5px] font-mono text-faint hidden sm:inline">Ctrl+Enter to save</span>}
          <div className="flex items-center gap-2 ml-auto">
            <button
              type="button"
              onClick={onCancel}
              className="px-3.5 py-1.5 rounded-xl text-xs font-semibold text-muted hover:text-ink hover:bg-card border border-transparent hover:border-line transition cursor-pointer"
            >
              Cancel
            </button>
            {state.mode === 'close' ? (
              <>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => onSubmit({ mode: 'close', status: 'dropped' })}
                  className="inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-xl text-xs font-semibold text-red-700 bg-red-50 border border-red-200 hover:bg-red-100 disabled:opacity-50 transition cursor-pointer"
                >
                  <Trash2 className="w-3.5 h-3.5" /> Drop
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => onSubmit({ mode: 'close', status: 'done' })}
                  className="inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-xl text-xs font-semibold text-white bg-emerald-700 hover:bg-emerald-800 disabled:opacity-50 shadow-2xs transition cursor-pointer"
                >
                  <CheckCircle2 className="w-3.5 h-3.5" /> Mark done
                </button>
              </>
            ) : (
              <button
                type="button"
                disabled={busy || (state.mode === 'edit' && !title.trim())}
                onClick={submit}
                className="inline-flex items-center gap-1.5 px-4 py-1.5 rounded-xl text-xs font-semibold text-white bg-azure hover:bg-azure/85 disabled:opacity-50 shadow-2xs transition cursor-pointer"
              >
                <Target className="w-3.5 h-3.5" /> {busy ? 'Saving…' : state.mode === 'create' ? 'Set goal' : 'Save'}
              </button>
            )}
          </div>
        </div>
      </div>
    </div>,
    document.body
  );
}
