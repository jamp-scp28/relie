'use client';

import { useEffect } from 'react';

// Pauses the dashboard's infinite CSS animations (star twinkle, orbits, radar rings, running pulses, typing
// agents...) when nobody can see them. Each running animation makes Chromium composite a new frame at the
// display's refresh rate, and Relie launches WebView2 with occlusion tracking off (see BROWSER_ARGS in
// desktop/src/main.rs: it avoids a black flash of the 3D stage), so a Relie window sitting behind other apps kept
// animating and held the integrated GPU busy all day. Two cases, set as attributes on <html> for globals.css:
//   data-motion="paused"  the window has been in the background for BLUR_PAUSE_MS: every animation pauses.
//   data-modal="open"     a full-screen blurred modal (Brain Console, goal dialog, settings...) is open: everything
//                         under it pauses. Under a backdrop-filter every frame of motion beneath re-blurs the
//                         whole screen, and that content is hidden behind the blur anyway. The modal itself keeps
//                         its spinners (it carries data-motion-keep), and its backdrop blur becomes a solid dark
//                         scrim: a blur re-computes the full screen on every frame of any motion, even a spinner
//                         inside the modal (A/B on a laptop iGPU: ~60% busy with the blur, 1.8% without).
// OpsStage (3D) and OpsRadar2D run their own frame governors; this covers the CSS animations around them.

const BLUR_PAUSE_MS = 15_000;
const MODAL_POLL_MS = 1_000;
// Full-screen scrims with a backdrop blur: every Relie modal uses `fixed inset-0 ... backdrop-blur-*`.
const MODAL_SELECTOR = '.fixed.inset-0[class*="backdrop-blur"]';

export default function MotionGovernor() {
  useEffect(() => {
    const root = document.documentElement;
    let blurTimer = 0;
    let kept: Element | null = null;

    const setPaused = (paused: boolean) => {
      if (paused) root.dataset.motion = 'paused';
      else delete root.dataset.motion;
    };
    const onBlur = () => {
      window.clearTimeout(blurTimer);
      blurTimer = window.setTimeout(() => setPaused(true), BLUR_PAUSE_MS);
    };
    const onFocus = () => {
      window.clearTimeout(blurTimer);
      setPaused(false);
    };

    const checkModal = () => {
      const modal = document.querySelector(MODAL_SELECTOR);
      if (modal === kept) return;
      kept?.removeAttribute('data-motion-keep');
      kept = modal;
      if (modal) {
        modal.setAttribute('data-motion-keep', '');
        root.dataset.modal = 'open';
      } else {
        delete root.dataset.modal;
      }
    };

    if (!document.hasFocus()) onBlur();
    checkModal();
    const poll = window.setInterval(checkModal, MODAL_POLL_MS);
    window.addEventListener('blur', onBlur);
    window.addEventListener('focus', onFocus);
    // Clicks open and close modals: react right away instead of on the next poll.
    const onClick = () => window.setTimeout(checkModal, 0);
    window.addEventListener('click', onClick, true);
    window.addEventListener('keydown', onClick, true);
    return () => {
      window.clearTimeout(blurTimer);
      window.clearInterval(poll);
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('click', onClick, true);
      window.removeEventListener('keydown', onClick, true);
      kept?.removeAttribute('data-motion-keep');
      delete root.dataset.motion;
      delete root.dataset.modal;
    };
  }, []);

  return null;
}
