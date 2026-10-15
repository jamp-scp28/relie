'use client';

import React, { useState } from 'react';
import { Sparkles } from 'lucide-react';
import { input } from '../shared';

export default function SkillsPanel({ skills, onRun }: { skills: { id: string; name: string; description: string }[]; onRun: (prompt: string) => Promise<unknown> }) {
  const [q, setQ] = useState('');
  const [idea, setIdea] = useState('');
  const shown = skills.filter((s) => `${s.name} ${s.description}`.toLowerCase().includes(q.toLowerCase()));

  return (
    <div className="space-y-4">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!idea.trim()) return;
          onRun(
            `Create a new skill in workspace/packs/my-skills/skills/<kebab-case-name>/SKILL.md (your private pack) for: ${idea.trim()}. ` +
              'Follow the format of the existing SKILL.md files in your Skills list (title, **Description:** line, numbered instructions). ' +
              'If it needs a script, put it in workspace/packs/my-skills/tools/ with a first comment line saying what it does.'
          );
          setIdea('');
        }}
        className="flex gap-2"
      >
        <input value={idea} onChange={(e) => setIdea(e.target.value)} placeholder="New skill: describe what it should do…" className={input} />
        <button disabled={!idea.trim()} className="px-3 py-2 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-bold">
          Create
        </button>
      </form>

      <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={`Filter ${skills.length} skills…`} className={input} />

      <ul className="space-y-2">
        {shown.map((s) => (
          <li key={s.id} className="p-3 bg-card border border-line rounded-xl flex items-start gap-3">
            <div className="flex-1 min-w-0">
              <p className="font-mono text-sm text-ink">{s.name}</p>
              <p className="text-xs text-muted mt-0.5 line-clamp-2">{s.description}</p>
            </div>
            <button
              onClick={() => onRun(`Run the ${s.name} skill on every PDF in workspace/downloads/`)}
              title="Run on workspace/downloads (new agent)"
              className="shrink-0 p-2 rounded-lg border border-line text-azure hover:bg-azure-soft"
            >
              <Sparkles className="w-3.5 h-3.5" />
            </button>
          </li>
        ))}
        {shown.length === 0 && <p className="text-xs text-faint">No skills match.</p>}
      </ul>
    </div>
  );
}
