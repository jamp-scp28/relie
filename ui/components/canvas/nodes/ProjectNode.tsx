'use client';

import React, { useState } from 'react';
import { Handle, Position } from '@xyflow/react';
import { Archive, ArchiveRestore, ChevronDown, ChevronUp, FileText, Link2, Plus, Search } from 'lucide-react';
import { CategoryBadge, type ProjectItem } from '../../drawer/ProjectTag';
import { addToOmnibar } from '../../bars/Omnibar';
import HoldButton from '../HoldButton';
import { Scene, deskStatus, BULB, type Session } from './DeskNode';
import { plain } from '@/lib/markdown';

export type ProjectNodeData = {
  name: string;
  category?: string;
  archived?: boolean;
  /** Newest first: the first one is the character's. */
  sessions: Session[];
  items: ProjectItem[];
  logs: Record<string, string[]>;
  selectedId: string | null;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  onNewTask: () => void;
  onSetCategory?: (category: string) => void;
  onToggleArchive?: () => void;
};

const SIDES = [Position.Top, Position.Right, Position.Bottom, Position.Left];
const handle = '!bg-sun !w-2 !h-2 !border-0 !opacity-0';

const SESSION_PREVIEW_LIMIT = 4;
const ITEM_PREVIEW_LIMIT = 4;

// One project: a single character showing its latest session. Hover lists every session; click one to open it.
export default function ProjectNode({ id, data }: { id: string; data: ProjectNodeData }) {
  const {
    name,
    category,
    archived,
    sessions,
    items,
    logs,
    selectedId,
    onSelect,
    onClose,
    onNewTask,
    onSetCategory,
    onToggleArchive,
  } = data;

  const [sessionQuery, setSessionQuery] = useState('');
  const [expandSessions, setExpandSessions] = useState(false);
  const [expandItems, setExpandItems] = useState(false);

  const last = sessions[0];
  const status = last && deskStatus(last, logs[last.id]?.at(-1));
  const working = sessions.filter((s) => s.status === 'running').length;
  const active = sessions.some((s) => s.id === selectedId);
  const isGeneral = name.toLowerCase() === 'general';

  const filteredSessions = sessionQuery.trim()
    ? sessions.filter((s) => s.title.toLowerCase().includes(sessionQuery.trim().toLowerCase()))
    : sessions;
  const visibleSessions =
    expandSessions || sessionQuery.trim() ? filteredSessions : filteredSessions.slice(0, SESSION_PREVIEW_LIMIT);
  const visibleItems = expandItems ? items : items.slice(0, ITEM_PREVIEW_LIMIT);

  return (
    <div className="group relative nodrag pointer-events-auto">
      {SIDES.map((p) => (
        <Handle key={p} type="target" position={p} id={p} className={handle} />
      ))}

      <div
        onClick={() => last && onSelect(last.id)}
        className={`w-[220px] rounded-2xl bg-card border transition shadow-[0_6px_18px_-10px_color-mix(in_srgb,var(--color-shadow)_40%,transparent)] ${
          last ? 'cursor-pointer' : 'cursor-default'
        } ${archived ? 'opacity-70 border-dashed' : ''} ${
          active
            ? 'border-azure ring-2 ring-azure-soft'
            : status?.state === 'working'
              ? 'border-apricot-line'
              : status?.state === 'error'
                ? 'border-red-200'
                : 'border-line group-hover:border-azure-line'
        }`}
      >
        <div className="px-3 pt-2.5 flex items-center gap-1.5">
          <span className="text-sm font-bold text-ink truncate flex-1">{name}</span>
          <span className="text-[10px] font-mono px-1.5 rounded-full bg-paper border border-line text-muted shrink-0">
            {sessions.length}
          </span>
          {!isGeneral && onToggleArchive && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                onToggleArchive();
              }}
              title={archived ? `Unarchive ${name} (show in active UI)` : `Archive ${name} (hide from active UI)`}
              className={`cursor-pointer p-1 rounded-lg border transition shrink-0 ${
                archived
                  ? 'bg-azure-soft text-azure border-azure-line hover:bg-azure hover:text-white'
                  : 'bg-paper/80 text-muted border-line hover:text-apricot hover:border-apricot-line'
              }`}
            >
              {archived ? <ArchiveRestore className="w-3 h-3" /> : <Archive className="w-3 h-3" />}
            </button>
          )}
        </div>

        {/* Category badge directly on the card face so users can see & change it without hovering */}
        {!isGeneral && onSetCategory && (
          <div className="px-3 pt-1 flex items-center justify-between gap-1" onClick={(e) => e.stopPropagation()}>
            <CategoryBadge category={category} onSet={onSetCategory} compact />
            {archived && (
              <span className="text-[9px] font-mono px-1.5 rounded-full bg-paper border border-line text-muted shrink-0">
                archived
              </span>
            )}
          </div>
        )}

        <div className={`flex justify-center pt-1 ${last ? '' : 'opacity-40 grayscale'}`}>
          <Scene id={last?.id ?? id} engine={last?.engine ?? 'claude'} state={status?.state ?? 'done'} initial={id} />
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

      {/* hover: every session, category & archive controls, and expandable items */}
      <div className="nowheel nopan absolute left-1/2 -translate-x-1/2 top-full pt-2 w-[300px] z-50 grid grid-rows-[0fr] group-hover:grid-rows-[1fr] transition-[grid-template-rows] duration-300 ease-out pointer-events-none group-hover:pointer-events-auto">
        <div className="min-h-0 overflow-hidden opacity-0 group-hover:opacity-100 transition-opacity duration-300">
          <div className="rounded-2xl bg-card/95 backdrop-blur border border-line shadow-[0_16px_36px_-16px_color-mix(in_srgb,var(--color-shadow)_55%,transparent)] p-2">
            {/* Project metadata bar: Category picker + Archive/Unarchive */}
            {!isGeneral && (onSetCategory || onToggleArchive) && (
              <div className="flex items-center justify-between gap-1.5 pb-1.5 mb-1.5 border-b border-line/60 px-1">
                {onSetCategory ? (
                  <CategoryBadge category={category} onSet={onSetCategory} compact />
                ) : (
                  <span />
                )}
                {onToggleArchive && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      onToggleArchive();
                    }}
                    title={archived ? `Restore ${name} to active projects` : `Archive ${name} (hide from active UI)`}
                    className={`cursor-pointer inline-flex items-center gap-1 text-[10px] font-mono px-2 py-0.5 rounded-lg border transition ${
                      archived
                        ? 'bg-azure-soft text-azure border-azure-line hover:bg-azure hover:text-white'
                        : 'bg-paper/70 text-muted border-line hover:text-ink hover:border-apricot-line'
                    }`}
                  >
                    {archived ? (
                      <>
                        <ArchiveRestore className="w-3 h-3" /> Unarchive
                      </>
                    ) : (
                      <>
                        <Archive className="w-3 h-3" /> Archive
                      </>
                    )}
                  </button>
                )}
              </div>
            )}

            {/* Session search when there are many sessions */}
            {sessions.length > SESSION_PREVIEW_LIMIT && (
              <div className="relative mb-1.5 px-0.5">
                <Search className="w-3 h-3 text-muted absolute left-2.5 top-1/2 -translate-y-1/2" />
                <input
                  value={sessionQuery}
                  onChange={(e) => setSessionQuery(e.target.value)}
                  placeholder="Search sessions…"
                  className="w-full pl-6 pr-2 py-1 text-[11px] bg-paper/70 border border-line rounded-lg text-ink focus:outline-none focus:border-azure"
                />
              </div>
            )}

            <ul className="max-h-[240px] overflow-y-auto space-y-0.5">
              {visibleSessions.map((s) => {
                const st = deskStatus(s, logs[s.id]?.at(-1));
                return (
                  <li key={s.id} className="group/row relative">
                    <button
                      onClick={() => onSelect(s.id)}
                      className={`w-full cursor-pointer text-left flex gap-2 rounded-xl px-2.5 py-1.5 transition ${
                        s.id === selectedId ? 'bg-azure-soft' : 'hover:bg-paper/70'
                      }`}
                    >
                      <span
                        className={`mt-1 w-2 h-2 rounded-full shrink-0 ${st.state === 'working' ? 'animate-pulse' : ''}`}
                        style={{ background: BULB[st.state] }}
                      />
                      <span className="min-w-0 flex-1 pr-5">
                        <span className="block text-xs font-semibold text-ink truncate">{s.title}</span>
                        <span className="block text-[11px] text-muted truncate" title={plain(st.text, 300)}>
                          {plain(st.text)}
                        </span>
                      </span>
                    </button>
                    {/* hold 1.5 s: stops it if working and moves it to History */}
                    <span className="absolute top-1.5 right-1 opacity-0 group-hover/row:opacity-100 transition">
                      <HoldButton label="Close this session" ms={1500} onConfirm={() => onClose(s.id)} />
                    </span>
                  </li>
                );
              })}
              {sessions.length > 0 && filteredSessions.length === 0 && (
                <li className="text-[11px] text-faint px-2 py-1">No matching sessions.</li>
              )}
            </ul>

            {filteredSessions.length > SESSION_PREVIEW_LIMIT && !sessionQuery.trim() && (
              <button
                type="button"
                onClick={() => setExpandSessions((v) => !v)}
                className="w-full mt-1 py-1 flex items-center justify-center gap-1 text-[10px] font-mono text-azure hover:underline cursor-pointer"
              >
                {expandSessions ? (
                  <>
                    <ChevronUp className="w-3 h-3" /> Show fewer sessions
                  </>
                ) : (
                  <>
                    <ChevronDown className="w-3 h-3" /> Show all {filteredSessions.length} sessions (+
                    {filteredSessions.length - SESSION_PREVIEW_LIMIT} more)
                  </>
                )}
              </button>
            )}

            {items.length > 0 && (
              <div className="px-1.5 pt-1.5 mt-1 border-t border-line/60">
                <div className="flex flex-wrap gap-1">
                  {visibleItems.map((i) => {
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
                  {items.length > ITEM_PREVIEW_LIMIT && (
                    <button
                      type="button"
                      onClick={() => setExpandItems((v) => !v)}
                      className="cursor-pointer text-[10px] font-mono px-1.5 py-0.5 rounded bg-azure-soft/60 text-azure border border-azure-line hover:bg-azure-soft"
                    >
                      {expandItems ? 'Show less' : `+${items.length - ITEM_PREVIEW_LIMIT} more`}
                    </button>
                  )}
                </div>
              </div>
            )}

            <button
              onClick={onNewTask}
              className="mt-1.5 w-full cursor-pointer flex items-center justify-center gap-1 py-1.5 rounded-xl text-[11px] font-semibold text-apricot hover:bg-apricot-soft transition"
            >
              <Plus className="w-3 h-3" /> New task in {name}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
