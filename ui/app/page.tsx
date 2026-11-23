'use client';

import React from 'react';
import CanvasDashboard from '@/components/canvas/CanvasDashboard';
import MotionGovernor from '@/components/MotionGovernor';

export default function Home() {
  return (
    <main className="w-screen h-screen overflow-hidden bg-paper">
      <CanvasDashboard />
      <MotionGovernor />
    </main>
  );
}
