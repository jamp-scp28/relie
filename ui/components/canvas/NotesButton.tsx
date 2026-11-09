'use client';

import React, { useCallback, useEffect, useState } from 'react';
import { Check, Copy, Pencil, Plus, StickyNote, Trash2, X } from 'lucide-react';
import { postJson } from '../drawer/shared';

type Note = { id: number; text: string; updatedAt: string };

async function call(url: string, method: string, body?: object) {
  const res = await fetch(url, { method, headers: { 'Content-Type': 'application/json' }, body: body && JSON.stringify(body) });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
}

const btn = 'cursor-pointer inline-flex items-center gap-1 px-2 py-1 rounded-lg border text-[11px] font-semibold transition disabled:opacity-40';

// A floating notepad: quick notes kept at hand (GET/POST /api/notes, PATCH/DELETE /api/notes/:id).
// Sits on the right edge above the minimap; `drawerOpen` moves it left of the 500px detail drawer so neither hides it.
export default function NotesButton({ drawerOpen = false }: { drawerOpen?: boolean }) {
  const [open, setOpen] = useState(false);
  const [notes, setNotes] = useState<Note[]>([]);
  const [draft, setDraft] = useState('');
  const [filter, setFilter] = useState('');
  const [editing, setEditing] = useState<{ id: number; text: string } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<number | null>(null);
  const [copied, setCopied] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    fetch('/api/notes')
      .then((r) => r.json())
      .then((d: { notes: Note[] }) => setNotes(d.notes))
      .catch((e) => setError(e.message));
  }, []);

  useEffect(() => {
    if (open) load();
  }, [open, load]);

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
  // Ctrl/Cmd+Enter saves, the way chat boxes do
  const saveKey = (fn: () => void) => (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      fn();
    }
  };

  return (
    <div className={`absolute bottom-[178px] z-40 flex flex-col items-end gap-2 ${drawerOpen ? 'hidden sm:flex sm:right-[516px]' : 'right-4'}`}>
      {open && (
        <div className="animate-pop w-[340px] max-w-[calc(100vw-2rem)] max-h-[max(240px,calc(100vh-430px))] flex flex-col rounded-2xl border border-line bg-card shadow-[0_12px_32px_-14px_color-mix(in_srgb,var(--color-shadow)_55%,transparent)] overflow-hidden">
          <div className="flex items-center justify-between px-3 py-2 border-b border-line">
            <span className="flex items-center gap-1.5 text-sm font-bold text-ink">
              <StickyNote className="w-4 h-4 text-apricot" /> Notes
            </span>
            <button type="button" onClick={() => setOpen(false)} aria-label="Close notes" className="cursor-pointer text-muted hover:text-ink">
              <X className="w-4 h-4" />
            </button>
          </div>

          <div className="p-3 space-y-2 border-b border-line/60">
            <textarea
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={saveKey(add)}
              rows={3}
              placeholder="Write a note… (Ctrl+Enter to save)"
              className="w-full resize-y bg-paper border border-line rounded-lg px-2 py-1.5 text-xs text-ink focus:border-azure outline-none"
            />
            <div className="flex items-center gap-2">
              <button type="button" onClick={add} disabled={!draft.trim()} className={`${btn} bg-azure text-white border-azure`}>
                <Plus className="w-3 h-3" /> Add note
              </button>
              {notes.length > 3 && (
                <input
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                  placeholder="Search notes"
                  className="flex-1 min-w-0 bg-paper border border-line rounded-lg px-2 py-1 text-[11px] text-ink"
                />
              )}
            </div>
            {error && <p className="text-[10px] text-red-600">{error}</p>}
          </div>

          <ul className="flex-1 overflow-y-auto divide-y divide-line/60">
            {shown.map((n) => (
              <li key={n.id} className="p-3 space-y-1.5 hover:bg-paper/40">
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
                      className="w-full resize-y bg-paper border border-azure rounded-lg px-2 py-1.5 text-xs text-ink outline-none"
                    />
                    <div className="flex gap-1.5">
                      <button type="button" onClick={save} disabled={!editing.text.trim()} className={`${btn} bg-azure text-white border-azure`}>
                        <Check className="w-3 h-3" /> Save
                      </button>
                      <button type="button" onClick={() => setEditing(null)} className={`${btn} bg-paper text-muted border-line`}>
                        Cancel
                      </button>
                    </div>
                  </>
                ) : (
                  <>
                    <p
                      onDoubleClick={() => setEditing({ id: n.id, text: n.text })}
                      title="Double-click to edit"
                      className="text-xs text-ink whitespace-pre-wrap break-words select-text"
                    >
                      {n.text}
                    </p>
                    <div className="flex items-center gap-1">
                      <span className="text-[10px] font-mono text-faint mr-auto">{new Date(n.updatedAt).toLocaleString()}</span>
                      <button type="button" onClick={() => copy(n)} title="Copy" className="cursor-pointer p-1 text-muted hover:text-azure">
                        {copied === n.id ? <Check className="w-3 h-3 text-emerald-600" /> : <Copy className="w-3 h-3" />}
                      </button>
                      <button type="button" onClick={() => setEditing({ id: n.id, text: n.text })} title="Edit" className="cursor-pointer p-1 text-muted hover:text-azure">
                        <Pencil className="w-3 h-3" />
                      </button>
                      {confirmDelete === n.id ? (
                        <button type="button" onClick={() => remove(n.id)} onMouseLeave={() => setConfirmDelete(null)} className={`${btn} bg-red-50 text-red-700 border-red-200 !py-0.5`}>
                          Delete?
                        </button>
                      ) : (
                        <button type="button" onClick={() => setConfirmDelete(n.id)} title="Delete" className="cursor-pointer p-1 text-muted hover:text-red-600">
                          <Trash2 className="w-3 h-3" />
                        </button>
                      )}
                    </div>
                  </>
                )}
              </li>
            ))}
            {shown.length === 0 && (
              <li className="p-6 text-center text-[11px] text-muted">{q ? 'No note matches.' : 'No notes yet. Write one above.'}</li>
            )}
          </ul>
        </div>
      )}

      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        title="Notes"
        aria-label="Notes"
        className={`cursor-pointer w-11 h-11 rounded-full border flex items-center justify-center shadow-[0_8px_20px_-10px_color-mix(in_srgb,var(--color-shadow)_60%,transparent)] transition ${
          open ? 'bg-apricot text-white border-apricot' : 'bg-card text-apricot border-line hover:border-apricot-line'
        }`}
      >
        <StickyNote className="w-5 h-5" />
      </button>
    </div>
  );
}
