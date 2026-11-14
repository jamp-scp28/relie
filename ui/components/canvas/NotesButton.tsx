'use client';

import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Check, Copy, Pencil, Plus, StickyNote, Trash2, X } from 'lucide-react';
import { postJson } from '../drawer/shared';

type Note = { id: number; text: string; updatedAt: string };

async function call(url: string, method: string, body?: object) {
  const res = await fetch(url, { method, headers: { 'Content-Type': 'application/json' }, body: body && JSON.stringify(body) });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
}

export function toggleNotesModal() {
  window.dispatchEvent(new CustomEvent('relie:notes-toggle'));
}

const btn = 'cursor-pointer inline-flex items-center gap-1 px-2.5 py-1 rounded-xl border text-[11px] font-semibold transition disabled:opacity-40';

// Quick Notes Modal + Floating Trigger (Hotkey: N when not in input, or Alt+N / Ctrl+J anywhere).
export default function NotesButton({
  drawerOpen = false,
  hideFloatingButton = false,
}: {
  drawerOpen?: boolean;
  hideFloatingButton?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [notes, setNotes] = useState<Note[]>([]);
  const [draft, setDraft] = useState('');
  const [filter, setFilter] = useState('');
  const [editing, setEditing] = useState<{ id: number; text: string } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<number | null>(null);
  const [copied, setCopied] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const draftRef = useRef<HTMLTextAreaElement>(null);

  const load = useCallback(() => {
    fetch('/api/notes')
      .then((r) => r.json())
      .then((d: { notes: Note[] }) => setNotes(d.notes ?? []))
      .catch((e) => setError(e.message));
  }, []);

  useEffect(() => {
    if (open) {
      load();
      requestAnimationFrame(() => draftRef.current?.focus());
    }
  }, [open, load]);

  useEffect(() => {
    const onToggle = () => setOpen((v) => !v);
    window.addEventListener('relie:notes-toggle', onToggle);
    return () => window.removeEventListener('relie:notes-toggle', onToggle);
  }, []);

  // Global hotkey for Notes: Alt+N or Ctrl+J anywhere, or N when not in an input/textarea, Esc to close
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.altKey && (e.key === 'n' || e.key === 'N')) || ((e.ctrlKey || e.metaKey) && (e.key === 'j' || e.key === 'J'))) {
        e.preventDefault();
        setOpen((v) => !v);
        return;
      }

      if (e.key === 'Escape' && open) {
        if (editing) {
          setEditing(null);
          return;
        }
        e.preventDefault();
        setOpen(false);
        return;
      }

      const el = e.target as HTMLElement | null;
      const inInput =
        el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable);
      if (inInput) return;

      if ((e.key === 'n' || e.key === 'N') && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        setOpen((v) => !v);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, editing]);

  const run = (p: Promise<unknown>, after?: () => void) => {
    setError(null);
    p.then(() => {
      after?.();
      load();
    }).catch((e) => setError(e.message));
  };

  const add = () => draft.trim() && run(postJson('/api/notes', { text: draft }), () => setDraft(''));
  const save = () => editing && run(call(`/api/notes/${editing.id}`, 'PATCH', { text: editing.text }), () => setEditing(null));
  const remove = (id: number) => run(call(`/api/notes/${id}`, 'DELETE'), () => setConfirmDelete(null));
  const copy = (n: Note) =>
    navigator.clipboard?.writeText(n.text).then(() => {
      setCopied(n.id);
      setTimeout(() => setCopied(null), 1200);
    });

  const q = filter.trim().toLowerCase();
  const shown = q ? notes.filter((n) => n.text.toLowerCase().includes(q)) : notes;
  const saveKey = (fn: () => void) => (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      fn();
    }
  };

  return (
    <>
      {open && (
        <div
          onClick={() => setOpen(false)}
          role="dialog"
          aria-modal="true"
          className="cockpit-theme fixed inset-0 z-50 bg-black/35 backdrop-blur-md flex items-center justify-center p-4 animate-backdropIn"
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="cockpit-glass w-full max-w-lg max-h-[80vh] flex flex-col rounded-[26px] border border-white/14 overflow-hidden animate-dialogIn text-ink shadow-[0_28px_72px_-18px_rgba(0,0,0,0.72)]"
          >
            <div className="flex items-center justify-between px-4 py-3 border-b border-white/10 bg-white/[0.03]">
              <span className="flex items-center gap-2 text-sm font-light tracking-tight text-white">
                <span className="w-7 h-7 rounded-lg bg-white/[0.07] border border-white/14 text-amber-300 flex items-center justify-center">
                  <StickyNote className="w-3.5 h-3.5" />
                </span>
                <span>Tactical Notes</span>
                <span className="font-mono text-[10px] px-1.5 py-0.2 rounded bg-white/8 text-white/70">
                  {notes.length}
                </span>
              </span>
              <div className="flex items-center gap-2 font-mono text-[10px] text-white/60">
                <span className="hidden sm:inline">Hotkey: N / Alt+N</span>
                <button
                  type="button"
                  onClick={() => setOpen(false)}
                  aria-label="Close notes"
                  className="cursor-pointer inline-flex items-center gap-1 px-2 py-1 rounded-lg bg-white/[0.05] hover:bg-white/[0.12] border border-white/10 text-white/75 hover:text-white"
                >
                  <kbd className="text-[10px]">Esc</kbd>
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            </div>

            <div className="p-4 space-y-2.5 border-b border-white/10 bg-white/[0.02]">
              <textarea
                ref={draftRef}
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={saveKey(add)}
                rows={3}
                placeholder="Write a quick note… (Ctrl+Enter to save)"
                className="w-full resize-y bg-black/25 border border-white/14 rounded-xl px-3 py-2 text-xs text-white placeholder-white/45 focus:border-white/35 outline-none"
              />
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={add}
                  disabled={!draft.trim()}
                  className={`${btn} bg-[#FD6E6E]/85 hover:bg-[#FE8585] text-[#040912] border-[#FD6E6E]/60`}
                >
                  <Plus className="w-3.5 h-3.5" /> Add note
                </button>
                {notes.length > 2 && (
                  <input
                    value={filter}
                    onChange={(e) => setFilter(e.target.value)}
                    placeholder="Filter notes…"
                    className="flex-1 min-w-0 bg-black/25 border border-white/14 rounded-xl px-3 py-1 text-[11px] text-white placeholder-white/45 focus:border-white/35 outline-none"
                  />
                )}
              </div>
              {error && <p className="text-[10px] text-[#FE8585]">{error}</p>}
            </div>

            <ul className="flex-1 overflow-y-auto divide-y divide-white/8 bg-transparent">
              {shown.map((n) => (
                <li key={n.id} className="p-3.5 space-y-1.5 hover:bg-white/5 transition">
                  {editing?.id === n.id ? (
                    <>
                      <textarea
                        autoFocus
                        value={editing.text}
                        onChange={(e) => setEditing({ id: n.id, text: e.target.value })}
                        onKeyDown={(e) => {
                          if (e.key === 'Escape') setEditing(null);
                          saveKey(save)(e);
                        }}
                        rows={Math.min(10, Math.max(3, editing.text.split('\n').length))}
                        className="w-full resize-y bg-[#040912] border border-sky-400 rounded-xl px-3 py-2 text-xs text-white outline-none"
                      />
                      <div className="flex gap-1.5">
                        <button
                          type="button"
                          onClick={save}
                          disabled={!editing.text.trim()}
                          className={`${btn} bg-sky-500 text-[#040912] border-sky-400`}
                        >
                          <Check className="w-3 h-3" /> Save
                        </button>
                        <button
                          type="button"
                          onClick={() => setEditing(null)}
                          className={`${btn} bg-white/8 text-[#B6DFED] border-white/15`}
                        >
                          Cancel
                        </button>
                      </div>
                    </>
                  ) : (
                    <>
                      <p
                        onDoubleClick={() => setEditing({ id: n.id, text: n.text })}
                        title="Double-click to edit"
                        className="text-xs text-[#F1F5F9] whitespace-pre-wrap break-words select-text leading-relaxed"
                      >
                        {n.text}
                      </p>
                      <div className="flex items-center gap-1 pt-0.5">
                        <span className="text-[10px] font-mono text-[#7FA8C0] mr-auto">
                          {new Date(n.updatedAt).toLocaleString()}
                        </span>
                        <button
                          type="button"
                          onClick={() => copy(n)}
                          title="Copy"
                          className="cursor-pointer p-1 rounded-lg text-[#8ABFD3] hover:text-white hover:bg-white/10"
                        >
                          {copied === n.id ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
                        </button>
                        <button
                          type="button"
                          onClick={() => setEditing({ id: n.id, text: n.text })}
                          title="Edit"
                          className="cursor-pointer p-1 rounded-lg text-[#8ABFD3] hover:text-white hover:bg-white/10"
                        >
                          <Pencil className="w-3 h-3" />
                        </button>
                        {confirmDelete === n.id ? (
                          <button
                            type="button"
                            onClick={() => remove(n.id)}
                            onMouseLeave={() => setConfirmDelete(null)}
                            className={`${btn} bg-[#FD6E6E]/20 text-[#FE8585] border-[#FD6E6E]/45 !py-0.5`}
                          >
                            Delete?
                          </button>
                        ) : (
                          <button
                            type="button"
                            onClick={() => setConfirmDelete(n.id)}
                            title="Delete"
                            className="cursor-pointer p-1 rounded-lg text-[#8ABFD3] hover:text-[#FE8585] hover:bg-white/10"
                          >
                            <Trash2 className="w-3 h-3" />
                          </button>
                        )}
                      </div>
                    </>
                  )}
                </li>
              ))}
              {shown.length === 0 && (
                <li className="p-8 text-center text-xs text-[#8ABFD3]">
                  {q ? 'No note matches.' : 'No notes yet. Write one above and press Ctrl+Enter.'}
                </li>
              )}
            </ul>
          </div>
        </div>
      )}

      {!hideFloatingButton && (
        <div className={`fixed bottom-5 z-30 flex flex-col items-end gap-2 ${drawerOpen ? 'right-4' : 'right-4'}`}>
          <button
            type="button"
            onClick={() => setOpen((o) => !o)}
            title="Notes (Hotkey: N or Alt+N)"
            aria-label="Notes"
            className="cockpit-glass-card cursor-pointer h-10 px-3 rounded-full flex items-center gap-1.5 text-xs font-mono text-[#B6DFED] hover:text-white hover:border-sky-400/50 transition"
          >
            <StickyNote className="w-3.5 h-3.5 text-[#FE8585]" />
            <span>Notes</span>
            <kbd className="px-1.5 py-0.2 rounded bg-black/35 border border-white/15 text-[10px] text-sky-300">N</kbd>
          </button>
        </div>
      )}
    </>
  );
}
