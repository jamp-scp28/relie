'use client';

import React from 'react';

// [base x, base y, angle°, scale, gradient]: each leaf grows from the end of its stem.
const LEAVES: [number, number, number, number, string][] = [
  [80, 62, -88, 1.15, 'a'],
  [58, 78, -128, 1.05, 'b'],
  [104, 74, -52, 1.05, 'a'],
  [40, 104, -155, 0.95, 'c'],
  [122, 100, -22, 0.95, 'b'],
  [66, 100, -112, 0.85, 'c'],
  [94, 98, -70, 0.85, 'b'],
  [30, 136, 172, 0.8, 'a'],
  [132, 132, 8, 0.8, 'c'],
  [80, 112, -92, 0.7, 'a'],
];

// Where water drops start falling from (x, delay s); they only fall while the plant is hovered (globals.css).
const DROPS: [number, number][] = [[52, 0], [84, 0.45], [110, 0.9], [68, 1.3], [98, 1.7]];

// Styles live here, not in globals.css, so the plant is self-contained. Under "reduce motion" it stops swaying,
// but watering still works: it only runs while you hover.
const CSS = `
.plant-sway { animation: plant-sway 7s ease-in-out infinite; }
.plant-leaf { animation: plant-flutter 5s ease-in-out infinite; }
.plant-drop { opacity: 0; }
.plant:hover .plant-drop { animation: plant-drip 1.6s ease-in infinite; }
@keyframes plant-sway { 0%, 100% { transform: rotate(-1.4deg); } 50% { transform: rotate(1.4deg); } }
@keyframes plant-flutter { 0%, 100% { transform: rotate(-2.5deg); } 50% { transform: rotate(2.5deg); } }
@keyframes plant-drip {
  0% { transform: translateY(0); opacity: 0; }
  15% { opacity: 0.95; }
  80% { opacity: 0.85; }
  100% { transform: translateY(150px); opacity: 0; }
}
@media (prefers-reduced-motion: reduce) { .plant-sway, .plant-leaf { animation: none; } }
`;

// Decoration: a small potted plant in the corner of the desk, swaying slowly; hover it to water it.
export default function Plant() {
  return (
    <svg viewBox="-24 -24 208 238" className="plant w-[110px] h-auto pointer-events-auto" aria-hidden>
      <style>{CSS}</style>
      <defs>
        <linearGradient id="leaf-a" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0" stopColor="#4f7d52" />
          <stop offset="1" stopColor="#8cb582" />
        </linearGradient>
        <linearGradient id="leaf-b" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0" stopColor="#5d8a5c" />
          <stop offset="1" stopColor="#a3c494" />
        </linearGradient>
        <linearGradient id="leaf-c" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0" stopColor="#456f49" />
          <stop offset="1" stopColor="#7aa673" />
        </linearGradient>
      </defs>

      {/* the whole plant sways from the soil; each leaf also flutters on its own */}
      <g className="plant-sway" style={{ transformBox: 'view-box', transformOrigin: '80px 172px' }}>
        {LEAVES.map(([x, y], i) => (
          <path key={`s${i}`} d={`M80 172 Q${80 + (x - 80) * 0.25} ${(172 + y) / 2} ${x} ${y}`} stroke="#5f7f4f" strokeWidth="1.6" fill="none" strokeLinecap="round" />
        ))}
        {LEAVES.map(([x, y, a, k, g], i) => (
          <g key={i} transform={`translate(${x} ${y}) rotate(${a}) scale(${k})`}>
            <g className="plant-leaf" style={{ transformBox: 'fill-box', transformOrigin: '0% 50%', animationDelay: `${-i * 0.7}s` }}>
              <path d="M0 0 C 10 -13, 38 -15, 54 0 C 38 13, 10 12, 0 0 Z" fill={`url(#leaf-${g})`} />
              <path d="M2 0 Q 26 -1.5 50 0" stroke="#e9f2df" strokeWidth="0.9" fill="none" opacity="0.7" strokeLinecap="round" />
              {[14, 24, 34].map((v) => (
                <path key={v} d={`M${v} 0 q 4 -4 9 -6 M${v} 0 q 4 4 9 5.5`} stroke="#e9f2df" strokeWidth="0.5" fill="none" opacity="0.45" />
              ))}
            </g>
          </g>
        ))}
      </g>

      {/* small ceramic pot with an apricot band */}
      <ellipse cx="80" cy="211" rx="26" ry="3" fill="#3a3227" opacity="0.12" />
      <path d="M58 176 L62.5 205 Q63.3 209 67.5 209 L92.5 209 Q96.7 209 97.5 205 L102 176 Z" fill="#f4ead8" stroke="#d6c6a8" strokeWidth="0.8" />
      <rect x="55" y="169" width="50" height="8" rx="3" fill="#f7efe1" stroke="#d6c6a8" strokeWidth="0.8" />
      <path d="M59.6 186 L100.4 186 L99.6 192 L60.4 192 Z" fill="#e8b98a" opacity="0.8" />
      <path d="M66 180 Q65.5 195 68.5 205" stroke="#ffffff" strokeWidth="2" opacity="0.45" fill="none" strokeLinecap="round" />

      {/* water drops */}
      {DROPS.map(([x, d]) => (
        <path
          key={x}
          className="plant-drop"
          opacity={0}
          d={`M${x} -21 C ${x + 3.8} -15, ${x + 4.6} -10.5, ${x} -8.5 C ${x - 4.6} -10.5, ${x - 3.8} -15, ${x} -21 Z`}
          fill="#8ccbe8"
          stroke="#5aa9d0"
          strokeWidth="0.5"
          style={{ animationDelay: `${d}s` }}
        />
      ))}
    </svg>
  );
}
