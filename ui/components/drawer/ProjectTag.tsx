'use client';

import React, { useState } from 'react';
import { Folder } from 'lucide-react';
import { postJson, useApi } from './shared';

export type ProjectItem = { kind: 'link' | 'library'; ref: string; project: string };

// The projects and what's filed under them (GET /projects), as ref → project per kind.
export function useProjects(version: unknown) {
  const data = useApi<{ projects: string[]; items: ProjectItem[] }>('/api/projects', version, { projects: [], items: [] });
  const tags = { link: {} as Record<string, string>, library: {} as Record<string, string> };
  for (const i of data.items) tags[i.kind][i.ref] = i.project;
  return { projects: data.projects, tags };
}

export const tagItem = (kind: ProjectItem['kind'], ref: string, project: string) => postJson('/api/projects/tag', { kind, ref, project });

// A chip that files a link or library item under a project: shows the project, or "+ project" on hover.
// Click to type one (suggests existing ones); an empty name takes it out. Lives inside <summary>s, so it
// keeps its clicks and keys to itself.
export function ProjectTag({
  value,
  projects,
  onSet,
  className = '',
}: {
  value?: string;
  projects: string[];
  onSet: (project: string) => void;
  className?: string;
}) {
  const [editing, setEditing] = useState(false);
  const stop = (e: React.SyntheticEvent) => {
    e.preventDefault();
    e.stopPropagation();
  };
  if (editing)
    return (
      <span onClick={stop} className="shrink-0">
        <input
          autoFocus
          list="relie-projects"
          defaultValue={value}
          placeholder="Project"
          onKeyDown={(e) => {
            e.stopPropagation(); // space/enter would toggle the <details>
            if (e.key === 'Enter') {
              e.preventDefault();
              onSet(e.currentTarget.value.trim());
              setEditing(false);
            } else if (e.key === 'Escape') setEditing(false);
          }}
          onBlur={() => setEditing(false)}
          className="w-28 text-[10px] font-mono px-1.5 py-0.5 rounded border border-azure bg-card focus:outline-none"
        />
        <datalist id="relie-projects">
          {projects.map((p) => (
            <option key={p} value={p} />
          ))}
        </datalist>
      </span>
    );
  return (
    <button
      onClick={(e) => {
        stop(e);
        setEditing(true);
      }}
      title={value ? `Filed under project ${value} (click to change; clear it to take it out)` : 'File under a project'}
      className={`shrink-0 flex items-center gap-1 text-[10px] font-mono px-1.5 py-0.5 rounded-full border ${
        value ? 'bg-azure-soft text-azure border-azure-line' : `text-muted border-line opacity-0 group-hover/f:opacity-100 group-hover:opacity-100 hover:text-azure ${className}`
      }`}
    >
      <Folder className="w-2.5 h-2.5" />
      {value ?? '+ project'}
    </button>
  );
}
