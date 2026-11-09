'use client';

import React, { useEffect, useRef } from 'react';
import { Brain, X } from 'lucide-react';
import type { Session, SessionActions } from '../canvas/CanvasDashboard';
import { HUBS } from '../canvas/nodes/CoreNode';

import SessionPanel from './panels/SessionPanel';
import ProjectsPanel from './panels/ProjectsPanel';
import JobsPanel from './panels/JobsPanel';
import PluginsPanel from './panels/PluginsPanel';
import McpsPanel from './panels/McpsPanel';
import LibraryPanel from './panels/LibraryPanel';

import HistoryPanel from './panels/HistoryPanel';
import LinksPanel from './panels/LinksPanel';
import LaunchpadPanel from './panels/LaunchpadPanel';
import LearnPanel from './panels/LearnPanel';
import SettingsPanel from './panels/SettingsPanel';
import type { Approval } from './AgentQuestion';

interface DetailDrawerProps {
  selectedNode: { id: string; type?: string; data?: { label?: string; rev?: unknown } } | null;
  sessionId: string | null;
  liveSession?: Session;
  logs: string[];
  approvals: Approval[];
  actions: SessionActions;
  onOpenSession: (id: string) => void;
  onSelectHub?: (id: string) => void;
  onClose: () => void;
}

export default function DetailDrawer({
  selectedNode,
  sessionId,
  liveSession,
  logs,
  approvals,
  actions,
  onOpenSession,
  onSelectHub,
  onClose,
}: DetailDrawerProps) {
  const ref = useRef<HTMLDivElement>(null);
  const open = !!(selectedNode || sessionId);
  // A click outside closes it. Things floating over it (dialogs, the file viewer) or that switch it (the brain menu)
  // don't count. Capture phase, so a component that stops the event (canvas, a menu) can't keep it open.
  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      const t = e.target as Element | null;
      if (!t || ref.current?.contains(t) || t.closest?.('[role="dialog"],[data-keeps-drawer]')) return;
      onClose();
    };
    document.addEventListener('pointerdown', onDown, true);
    return () => document.removeEventListener('pointerdown', onDown, true);
  }, [open, onClose]);

  if (!open) return null;
  const id = selectedNode?.id;
  const data = selectedNode?.data ?? {};
  // Asking about a file hires an agent and jumps to it, so you watch it work.
  const ask = (prompt: string) => actions.create(prompt).then(onOpenSession);

  return (
    <div ref={ref} className="fixed inset-y-0 right-0 w-full sm:w-[500px] bg-sheet border-l border-line shadow-[0_10px_30px_-15px_color-mix(in_srgb,var(--color-shadow)_35%,transparent)] backdrop-blur-2xl z-50 flex flex-col animate-slideLeft">
      <div className="px-5 pt-4 pb-3 border-b border-line space-y-2.5 bg-card/45">
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-2.5 min-w-0">
            <div className="w-7 h-7 rounded-full bg-gradient-to-tr from-sun to-amber-300 text-ink flex items-center justify-center shrink-0">
              <Brain className="w-3.5 h-3.5" />
            </div>
            <h2 className="text-base font-bold text-ink truncate">
              {sessionId ? liveSession?.title ?? 'Agent' : data.label ?? 'Relie Core'}
            </h2>
          </div>
          <button onClick={onClose} className="text-muted hover:text-ink p-1.5 rounded-xl hover:bg-paper transition shrink-0">
            <X className="w-5 h-5" />
          </button>
        </div>

        {/* Quick Hub Switcher Pills when viewing Brain / Hubs */}
        {!sessionId && onSelectHub && (
          <div className="flex items-center gap-1 overflow-x-auto pb-0.5">
            {[{ id: 'core-brain', label: 'Brain' }, ...HUBS].map((h) => (
              <button
                key={h.id}
                type="button"
                onClick={() => onSelectHub(h.id)}
                className={`px-2.5 py-1 rounded-full text-[11px] font-medium shrink-0 transition cursor-pointer ${
                  id === h.id ? 'bg-ink text-card' : 'bg-paper/70 text-muted hover:text-ink border border-line/70'
                }`}
              >
                {h.label}
              </button>
            ))}
          </div>
        )}
      </div>

      {sessionId ? (
        <SessionPanel key={sessionId} id={sessionId} live={liveSession} logs={logs} approvals={approvals} actions={actions} />
      ) : (
        <div className="flex-1 overflow-y-auto p-5">
          {id === 'projects' && <ProjectsPanel version={data.rev} onCloseDrawer={onClose} />}
          {id === 'jobs' && <JobsPanel version={data.rev} onAsk={ask} />}
          {id === 'plugins' && <PluginsPanel version={data.rev} onAsk={ask} />}
          {id === 'mcps' && <McpsPanel version={data.rev} onAsk={ask} />}
          {id === 'library' && <LibraryPanel version={data.rev} onTidy={actions.create} onAsk={ask} />}
          {id === 'links' && <LinksPanel version={data.rev} onAsk={ask} />}
          {id === 'launchpad' && <LaunchpadPanel version={data.rev} onPrompt={actions.create} />}
          {id === 'history' && <HistoryPanel version={data.rev} onOpen={onOpenSession} />}
          {id === 'learn' && <LearnPanel version={data.rev} onAsk={ask} />}
          {id === 'settings' && <SettingsPanel version={data.rev} />}
          {id === 'core-brain' && (
            <div className="space-y-4">
              <div className="rounded-2xl bg-card border border-line p-4 space-y-2.5">
                <p className="text-xs text-ink leading-relaxed">
                  Every prompt hires an agent (<code className="font-mono text-apricot">claude -p</code> or{' '}
                  <code className="font-mono text-azure">agy</code>) that works inside <code className="font-mono">workspace/</code>{' '}
                  at its own project desk. Several can run at once; click a project desk to read its Living Context (
                  <code className="font-mono">next/&lt;Project&gt;.md</code>), answer its A/B/C decision gates, or give it more orders.
                </p>
                <p className="text-xs text-muted leading-relaxed">
                  Sessions, the Library FTS5 index, and spaced-repetition flashcards live in{' '}
                  <code className="font-mono">workspace/relie.db</code>, served by the Rust server (
                  <code className="font-mono">relie/server</code>).
                </p>
              </div>
              {onSelectHub && (
                <div className="grid grid-cols-2 gap-2.5">
                  {HUBS.map(({ id: hubId, label, icon: Icon }) => (
                    <button
                      key={hubId}
                      type="button"
                      onClick={() => onSelectHub(hubId)}
                      className="relie-project-card border border-line hover:border-azure-line rounded-xl p-3 text-left flex items-center gap-2.5 cursor-pointer"
                    >
                      <Icon className="w-4 h-4 text-azure shrink-0" />
                      <span className="text-xs font-semibold text-ink truncate">{label}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
