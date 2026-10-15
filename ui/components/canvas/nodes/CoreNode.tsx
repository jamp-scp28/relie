'use client';

import React from 'react';
import { Handle, Position } from '@xyflow/react';
import { Brain, Zap } from 'lucide-react';

const handle = '!bg-sun !w-2.5 !h-2.5 !border-2 !border-card';

export default function CoreNode({ selected }: { selected?: boolean }) {
  return (
    <div
      className={`relative px-6 py-5 rounded-3xl bg-card border-2 transition-all duration-300 shadow-[0_8px_24px_-12px_rgba(58,50,39,0.35)] min-w-[240px] cursor-pointer ${
        selected ? 'border-sun scale-105' : 'border-apricot-line hover:border-sun'
      }`}
    >
      <Handle type="source" position={Position.Top} id="top" className={handle} />
      <Handle type="source" position={Position.Right} id="right" className={handle} />
      <Handle type="source" position={Position.Bottom} id="bottom" className={handle} />
      <Handle type="source" position={Position.Left} id="left" className={handle} />

      {/* Pulsing indicator */}
      <div className="absolute -top-1.5 -right-1.5 flex h-3.5 w-3.5">
        <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-sun opacity-60"></span>
        <span className="relative inline-flex rounded-full h-3.5 w-3.5 bg-sun"></span>
      </div>

      <div className="flex items-center gap-3.5">
        <div className="p-3 bg-gradient-to-tr from-sun to-amber-300 text-ink rounded-2xl">
          <Brain className="w-6 h-6" />
        </div>
        <div>
          <div className="flex items-center gap-1.5">
            <span className="text-xs uppercase tracking-widest font-bold text-apricot">Orchestrator</span>
            <span className="text-[10px] bg-azure-soft text-azure border border-azure-line px-1.5 rounded font-mono">local</span>
          </div>
          <h2 className="text-lg font-bold text-ink tracking-tight">Relie Core</h2>
          <p className="text-[11px] text-muted flex items-center gap-1 mt-0.5">
            <Zap className="w-3 h-3 text-apricot" /> claude / agy
          </p>
        </div>
      </div>
    </div>
  );
}
