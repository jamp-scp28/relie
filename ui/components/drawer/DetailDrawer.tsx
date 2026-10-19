'use client';

import React from 'react';
import { X } from 'lucide-react';
import type { Session, SessionActions } from '../canvas/CanvasDashboard';

import SessionPanel from './panels/SessionPanel';
import ProjectsPanel from './panels/ProjectsPanel';
import PacksPanel from './panels/PacksPanel';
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
  onClose: () => void;
}

export default function DetailDrawer({ selectedNode, sessionId, liveSession, logs, approvals, actions, onOpenSession, onClose }: DetailDrawerProps) {
  if (!selectedNode && !sessionId) return null;
  const id = selectedNode?.id;
  const data = selectedNode?.data ?? {};
  // Asking about a file hires an agent and jumps to it, so you watch it work.
  const ask = (prompt: string) => actions.create(prompt).then(onOpenSession);

  return (
    <div className="fixed inset-y-0 right-0 w-full sm:w-[500px] bg-[#efe4d0] border-l border-line shadow-[0_10px_30px_-15px_rgba(58,50,39,0.35)] backdrop-blur-2xl z-50 flex flex-col animate-slideLeft">
      <div className="px-5 py-4 border-b border-line flex items-center justify-between gap-3">
        <h2 className="text-lg font-bold text-ink truncate">{sessionId ? liveSession?.title ?? 'Agent' : data.label ?? 'Relie Core'}</h2>
        <button onClick={onClose} className="text-muted hover:text-ink p-1.5 rounded-xl hover:bg-paper transition shrink-0">
          <X className="w-5 h-5" />
        </button>
      </div>

      {sessionId ? (
        <SessionPanel key={sessionId} id={sessionId} live={liveSession} logs={logs} approvals={approvals} actions={actions} />
      ) : (
        <div className="flex-1 overflow-y-auto p-5">
          {id === 'projects' && <ProjectsPanel version={data.rev} onCloseDrawer={onClose} />}
          {id === 'packs' && <PacksPanel version={data.rev} onAsk={ask} />}
          {id === 'library' && <LibraryPanel version={data.rev} onTidy={actions.create} onAsk={ask} />}
          {id === 'links' && <LinksPanel version={data.rev} onAsk={ask} />}
          {id === 'launchpad' && <LaunchpadPanel version={data.rev} onPrompt={actions.create} />}
          {id === 'history' && <HistoryPanel version={data.rev} onOpen={onOpenSession} />}
          {id === 'learn' && <LearnPanel version={data.rev} onAsk={ask} />}
          {id === 'settings' && <SettingsPanel version={data.rev} />}
          {id === 'core-brain' && (
            <p className="text-xs text-ink leading-relaxed">
              Every prompt hires an agent (claude -p or agy) that works inside workspace/ at its own desk in the Office.
              Several can run at once; click a desk to read its answer, give it more orders, stop it, or close it
              (closed agents move to History). Sessions, the Library index and search live in workspace/relie.db,
              served by the Rust server (relie/server).
            </p>
          )}
        </div>
      )}
    </div>
  );
}
