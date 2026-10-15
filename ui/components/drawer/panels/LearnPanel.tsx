'use client';

import React, { useRef, useState } from 'react';
import { Upload, ClipboardPaste, FolderOpen, Plus } from 'lucide-react';
import { studyAct } from '../../study/StudyCard';
import { useApi, input, postJson, uploadAll } from '../shared';

type Subject = { name: string; cards: number; new: number; due: number; learned: number; newToday: number; newPerDay: number; pending: string[]; ready: number };

const tool = 'flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] text-muted hover:text-ink hover:bg-paper';

// Learn: one row per library/Learn/<Subject>. Sources without cards are pending: Ingest hires an agent (the study-cards skill).
export default function LearnPanel({ version, onAsk }: { version: unknown; onAsk: (prompt: string) => Promise<unknown> }) {
  const { subjects, problems } = useApi<{ subjects: Subject[]; problems: string[] }>('/api/learn', version, { subjects: [], problems: [] });
  const [want, setWant] = useState('');
  const [subject, setSubject] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fail = (e: Error) => setError(e.message);

  return (
    <div className="space-y-4">
      <p className="text-xs text-muted leading-relaxed">
        Add material to a subject (drop files on it, Add files, or Paste notes), then Ingest: an agent turns each source into cards. Pauses
        and <code>/study</code> show a few cards at a time; what you know well comes back less often.
      </p>
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (!want.trim()) return;
          onAsk(`Make study material following the study-cards skill: ${want.trim()}`).catch(fail);
          setWant('');
        }}
      >
        <input value={want} onChange={(e) => setWant(e.target.value)} placeholder="Teach me… (e.g. Italian A1 greetings, git rebase)" className={input} />
        <button className="shrink-0 text-xs font-semibold rounded-xl px-3 bg-sun hover:bg-sun/85 text-ink">Create</button>
      </form>
      {subject === null ? (
        <button onClick={() => setSubject('')} className="flex items-center gap-1 text-[11px] text-azure hover:underline">
          <Plus className="w-3.5 h-3.5" /> New subject (for your own material)
        </button>
      ) : (
        <form
          className="flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            postJson('/api/learn/subjects', { name: subject })
              .then(() => setSubject(null))
              .catch(fail);
          }}
        >
          <input autoFocus value={subject} onChange={(e) => setSubject(e.target.value)} placeholder="Subject name, e.g. Spanish B1" className={input} />
          <button className="shrink-0 text-xs font-semibold rounded-xl px-3 bg-sun hover:bg-sun/85 text-ink">Add</button>
          <button type="button" onClick={() => setSubject(null)} className="shrink-0 text-xs text-muted px-2">
            Cancel
          </button>
        </form>
      )}
      {error && <p className="text-[11px] text-red-700">{error}</p>}
      {problems.map((p) => (
        <p key={p} className="text-[11px] text-red-700">⚠ {p}</p>
      ))}
      <ul className="space-y-2">
        {subjects.map((s) => (
          <SubjectCard key={s.name} s={s} onAsk={onAsk} onError={setError} />
        ))}
        {!subjects.length && <p className="text-xs text-faint">No subjects yet.</p>}
      </ul>
    </div>
  );
}

function SubjectCard({ s, onAsk, onError }: { s: Subject; onAsk: (prompt: string) => Promise<unknown>; onError: (e: string | null) => void }) {
  const [busy, setBusy] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [note, setNote] = useState<{ title: string; text: string } | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  const base = `/api/learn/${encodeURIComponent(s.name)}`;
  const fail = (e: Error) => {
    setBusy(null);
    onError(e.message);
  };
  // each file becomes the next unit; the server's "library" event refreshes the counts
  const upload = (files: FileList) => {
    onError(null);
    uploadAll(`${base}/upload`, files, setBusy).catch(fail);
  };

  return (
    <li
      className={`rounded-xl border bg-card px-3 py-2.5 space-y-1.5 ${dragging ? 'border-azure border-dashed' : 'border-line'}`}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes('Files')) {
          e.preventDefault();
          setDragging(true);
        }
      }}
      onDragLeave={(e) => e.currentTarget === e.target && setDragging(false)}
      onDrop={(e) => {
        setDragging(false);
        if (!e.dataTransfer.files.length) return;
        e.preventDefault();
        upload(e.dataTransfer.files);
      }}
    >
      <div className="flex items-center gap-2">
        <span className="text-sm font-semibold text-ink">{s.name}</span>
        <span className="text-[11px] text-muted">
          {s.cards} cards · {s.learned} learned · {s.due} due · {s.new} unseen ({s.newToday}/{s.newPerDay} new today)
        </span>
        <button
          disabled={!s.ready}
          onClick={() => studyAct('start', { subject: s.name }).catch(fail)}
          title={s.ready ? `${s.ready} cards ready` : 'Nothing due; new cards for today are done'}
          className="ml-auto shrink-0 text-[11px] font-semibold rounded-full px-2.5 py-0.5 bg-sun hover:bg-sun/85 disabled:opacity-40 text-ink"
        >
          Study {s.ready || ''}
        </button>
      </div>
      <div className="flex flex-wrap items-center gap-1">
        <button onClick={() => picker.current?.click()} className={tool} title="Each file becomes the subject's next unit">
          <Upload className="w-3 h-3" /> Add files
        </button>
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            if (e.target.files?.length) upload(e.target.files);
            e.target.value = '';
          }}
        />
        <button onClick={() => setNote(note ? null : { title: '', text: '' })} className={tool}>
          <ClipboardPaste className="w-3 h-3" /> Paste notes
        </button>
        <button onClick={() => postJson(`${base}/reveal`, {}).catch(fail)} className={tool} title={`Open library/Learn/${s.name} in Explorer`}>
          <FolderOpen className="w-3 h-3" /> Open
        </button>
        {s.pending.length > 0 && (
          <>
            <span className="ml-auto text-[10px] font-semibold px-1 rounded bg-apricot-soft text-apricot border border-apricot-line" title={s.pending.join('\n')}>
              {s.pending.length} not ingested
            </span>
            <button
              onClick={() => onAsk(`Ingest library/Learn/${s.name} following the study-cards skill: make cards for ${s.pending.join(', ')}.`).catch(fail)}
              className="text-[11px] font-semibold text-apricot hover:underline"
            >
              Ingest
            </button>
          </>
        )}
      </div>
      {note && (
        <form
          className="space-y-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            postJson(`${base}/note`, note)
              .then(() => setNote(null))
              .catch(fail);
          }}
        >
          <input autoFocus value={note.title} onChange={(e) => setNote({ ...note, title: e.target.value })} placeholder="Title, e.g. Past tense" className={input} />
          <textarea
            value={note.text}
            onChange={(e) => setNote({ ...note, text: e.target.value })}
            placeholder="Paste or write the material…"
            rows={5}
            className={`${input} resize-y`}
          />
          <div className="flex gap-2">
            <button className="text-xs font-semibold rounded-xl px-3 py-1 bg-sun hover:bg-sun/85 text-ink">Add as a unit</button>
            <button type="button" onClick={() => setNote(null)} className="text-xs text-muted px-2">
              Cancel
            </button>
          </div>
        </form>
      )}
      {busy && <p className="text-[11px] text-azure">{busy}</p>}
    </li>
  );
}
