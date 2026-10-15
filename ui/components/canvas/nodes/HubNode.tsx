'use client';

import React from 'react';
import { Handle, Position } from '@xyflow/react';
import { Wrench, FolderTree, History, Link2, Rocket, GraduationCap, Settings } from 'lucide-react';

const ICONS = { launchpad: Rocket, skills: Wrench, library: FolderTree, links: Link2, history: History, learn: GraduationCap, settings: Settings };

// One small node per area (Skills / Library / Links / History); clicking opens its list in the drawer.
export default function HubNode({ id, data, selected }: { id: string; data: any; selected?: boolean }) {
  const Icon = ICONS[id as keyof typeof ICONS] ?? Wrench;
  return (
    <div
      className={`flex items-center gap-2 px-3.5 py-2 rounded-xl bg-card border text-xs cursor-pointer transition min-w-[130px] shadow-[0_4px_14px_-8px_rgba(58,50,39,0.3)] ${
        selected ? 'border-azure' : 'border-azure-line hover:border-azure'
      }`}
    >
      <Handle type="target" position={Position.Left} id="left" className="!bg-azure !w-2 !h-2 !border-0" />
      <Icon className="w-3.5 h-3.5 text-azure" />
      <span className="font-semibold text-ink">{data.label}</span>
      {data.count !== undefined && <span className="ml-auto font-mono text-[11px] px-1.5 rounded-md bg-apricot-soft text-apricot">{data.count}</span>}
    </div>
  );
}
