'use client';

import React from 'react';
import { Handle, Position } from '@xyflow/react';
import { Plus, Link2, FileText } from 'lucide-react';
import type { ProjectItem } from '../../drawer/ProjectTag';
import { addToOmnibar } from '../../bars/Omnibar';
import HoldButton from '../HoldButton';
import { Scene, deskStatus, BULB, type Session } from './DeskNode';
import { plain } from '@/lib/markdown';

export type ProjectNodeData = {
  name: string;
  /** Newest first: the first one is the character's. */
  sessions: Session[];
  items: ProjectItem[];
  logs: Record<string, string[]>;
  selectedId: string | null;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  onNewTask: () => void;
};

const SIDES = [Position.Top, Position.Right, Position.Bottom, Position.Left];
const handle = '!bg-sun !w-2 !h-2 !border-0 !opacity-0';

// One project: a single character showing its latest session. Hover lists every session; click one to open it.
export default function ProjectNode({ id, data }: { id: string; data: ProjectNodeData }) {
  const { name, sessions, items, logs, selectedId, onSelect, onClose, onNewTask } = data;
  const last = sessions[0];
  const status = last && deskStatus(last, logs[last.id]?.at(-1));
  const working = sessions.filter((s) => s.status === 'running').length;
  const active = sessions.some((s) => s.id === selectedId);

  return (
    <div className="group relative nodrag pointer-events-auto">
      {SIDES.map((p) => (
        <Handle key={p} type="target" position={p} id={p} className={handle} />
      ))}

      <div
        onClick={() => last && onSelect(last.id)}
        className={`w-[210px] rounded-2xl bg-card border transition shadow-[0_6px_18px_-10px_rgba(58,50,39,0.4)] ${
          last ? 'cursor-pointer' : 'cursor-default'
        } ${active ? 'border-azure ring-2 ring-azure-soft' : status?.state === 'working' ? 'border-apricot-line' : status?.state === 'error' ? 'border-red-200' : 'border-line group-hover:border-azure-line'}`}
      >
        <div className="px-3 pt-2.5 flex items-center gap-2">
          <span className="text-sm font-bold text-ink truncate flex-1">{name}</span>
          <span className="text-[10px] font-mono px-1.5 rounded-full bg-paper border border-line text-muted shrink-0">
            {sessions.length} {sessions.length === 1 ? 'session' : 'sessions'}
          </span>
        </div>

        <div className={`flex justify-center pt-1 ${last ? '' : 'opacity-40 grayscale'}`}>
          <Scene id={last?.id ?? id} engine={last?.engine ?? 'claude'} state={status?.state ?? 'done'} />
        </div>

        <div className="mx-2.5 mb-2.5 px-2 py-1 rounded-lg bg-paper/60 border border-line/70 flex items-center gap-1.5 min-w-0">
          {status ? (
            <>
              <status.Icon className="w-3 h-3 shrink-0" style={{ color: BULB[status.state] }} />
              <span className="text-[10px] text-muted truncate">{plain(status.text)}</span>
            </>
          ) : (
            <span className="text-[10px] text-faint truncate">No sessions yet</span>
          )}
          {working > 1 && <span className="ml-auto text-[9px] font-mono text-apricot shrink-0">{working} working</span>}
        </div>
      </div>

      {/* hover: every session, short. pt-2 bridges the gap so the hover survives the move; rows 0fr → 1fr animate the height */}
      <div className="nowheel nopan absolute left-1/2 -translate-x-1/2 top-full pt-2 w-[290px] z-50 grid grid-rows-[0fr] group-hover:grid-rows-[1fr] transition-[grid-template-rows] duration-300 ease-out pointer-events-none group-hover:pointer-events-auto">
        <div className="min-h-0 overflow-hidden opacity-0 group-hover:opacity-100 transition-opacity duration-300">
          <div className="rounded-2xl bg-card/95 backdrop-blur border border-line shadow-[0_16px_36px_-16px_rgba(58,50,39,0.55)] p-1.5">
            <ul className="max-h-[260px] overflow-y-auto space-y-0.5">
              {sessions.map((s) => {
                const st = deskStatus(s, logs[s.id]?.at(-1));
                return (
                  <li key={s.id} className="group/row relative">
                    <button
                      onClick={() => onSelect(s.id)}
                      className={`w-full cursor-pointer text-left flex gap-2 rounded-xl px-2.5 py-1.5 transition ${s.id === selectedId ? 'bg-azure-soft' : 'hover:bg-paper/70'}`}
                    >
                      <span className={`mt-1 w-2 h-2 rounded-full shrink-0 ${st.state === 'working' ? 'animate-pulse' : ''}`} style={{ background: BULB[st.state] }} />
                      <span className="min-w-0 flex-1 pr-5">
                        <span className="block text-xs font-semibold text-ink truncate">{s.title}</span>
                        <span className="block text-[11px] text-muted truncate" title={plain(st.text, 300)}>{plain(st.text)}</span>
                      </span>
                    </button>
                    {/* hold 1.5 s: stops it if working and moves it to History */}
                    <span className="absolute top-1.5 right-1 opacity-0 group-hover/row:opacity-100 transition">
                      <HoldButton label="Close this session" ms={1500} onConfirm={() => onClose(s.id)} />
                    </span>
                  </li>
                );
              })}
            </ul>

            {items.length > 0 && (
              <div className="px-1.5 pt-1.5 mt-1 border-t border-line/60 flex flex-wrap gap-1">
                {items.map((i) => {
                  const ref = i.kind === 'link' ? `@${i.ref}` : /\s/.test(i.ref) ? `"library/${i.ref}"` : `library/${i.ref}`;
                  const Icon = i.kind === 'link' ? Link2 : FileText;
                  return (
                    <button
                      key={i.kind + i.ref}
                      onClick={() => addToOmnibar(ref)}
                      title={`Add ${ref} to the task bar`}
                      className="cursor-pointer flex items-center gap-1 text-[10px] font-mono px-1.5 py-0.5 rounded bg-paper border border-line hover:text-azure max-w-[12rem]"
                    >
                      <Icon className="w-2.5 h-2.5 text-azure shrink-0" />
                      <span className="truncate">{i.kind === 'link' ? `@${i.ref}` : i.ref}</span>
                    </button>
                  );
                })}
              </div>
            )}

            <button
              onClick={onNewTask}
              className="mt-1 w-full cursor-pointer flex items-center justify-center gap-1 py-1.5 rounded-xl text-[11px] font-semibold text-apricot hover:bg-apricot-soft transition"
            >
              <Plus className="w-3 h-3" /> New task in {name}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
