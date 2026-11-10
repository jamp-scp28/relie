import React, { useId } from 'react';

interface RelieBrainLogoProps extends React.SVGProps<SVGSVGElement> {
  className?: string;
  size?: number;
  /** Relie red gradient (default) or currentColor for monochrome contexts. */
  gradient?: boolean;
}

/** Relie mark: a brain whose right hemisphere is an R. Mirrors ui/public/logo.svg and desktop/icons/logo.svg. */
export default function RelieBrainLogo({ className = 'w-5 h-5', size, gradient = true, ...props }: RelieBrainLogoProps) {
  // unique per instance so multiple logos don't share defs; strip useId's ':'/'«»' which break url(#id)
  const id = `relie-g-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`;

  return (
    <svg viewBox="0 0 100 100" width={size} height={size} className={className} xmlns="http://www.w3.org/2000/svg" {...props}>
      {gradient && (
        <defs>
          <linearGradient id={id} gradientUnits="userSpaceOnUse" x1="10" y1="10" x2="90" y2="90">
            <stop offset="0" stopColor="#FF5A5F" />
            <stop offset="1" stopColor="#C8102E" />
          </linearGradient>
        </defs>
      )}
      <g stroke={gradient ? `url(#${id})` : 'currentColor'} strokeWidth="6.5" strokeLinecap="round" strokeLinejoin="round" fill="none">
        <path d="M50 15 C42 9 29 12 28 23 C17 24 12 37 18 45 C10 54 15 70 27 71 C29 83 43 88 50 81 C57 88 71 83 73 71 C85 70 90 54 82 45 C88 37 83 24 72 23 C71 12 58 9 50 15 Z" />
        <path d="M50 15 V62" />
        <path d="M18 45 C26 45 31 41 32 35" />
        <path d="M27 71 C29 64 35 60 41 61" />
        <path d="M28 23 C29 28 33 31 38 31" />
        <path d="M50 29 H61 A9.5 9.5 0 0 1 61 48 H50" />
        <path d="M58 48 L73 71" />
      </g>
    </svg>
  );
}
