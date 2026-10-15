'use client';

import React from 'react';
import { Handle, Position } from '@xyflow/react';
import { Building2 } from 'lucide-react';

// The floor the desks sit on. Sized by the canvas from the number of open sessions.
export default function OfficeNode({ data }: { data: { working: number; total: number } }) {
  return (
    <div className="office-floor w-full h-full rounded-2xl border-2 border-dashed border-apricot-line">
      <Handle type="target" position={Position.Right} id="right" className="!bg-sun !w-2 !h-2 !border-0" />
      <div className="flex items-center gap-2 px-4 pt-3 text-xs text-ink">
        <Building2 className="w-3.5 h-3.5 text-apricot" />
        <span className="font-semibold">Office</span>
        <span className="font-mono text-muted">
          <span className={data.working ? 'text-apricot font-semibold' : ''}>{data.working} working</span> · {data.total} open
        </span>
      </div>
      {data.total === 0 && (
        <p className="px-4 pt-8 text-[11px] text-faint">Empty office. Send a prompt to hire an agent: they&apos;ll show up at a desk and get to work.</p>
      )}
    </div>
  );
}
