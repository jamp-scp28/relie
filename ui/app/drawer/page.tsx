'use client';

import React, { Suspense } from 'react';
import StandaloneDrawerShell from '@/components/drawer/StandaloneDrawerShell';
import MotionGovernor from '@/components/MotionGovernor';

export default function DrawerPage() {
  return (
    <main className="w-screen h-screen overflow-hidden bg-paper">
      <Suspense fallback={null}>
        <StandaloneDrawerShell />
      </Suspense>
      <MotionGovernor />
    </main>
  );
}
