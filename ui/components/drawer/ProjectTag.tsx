'use client';

import React, { useState } from 'react';
import { Folder, Tag } from 'lucide-react';
import { postJson, useApi } from './shared';

export type ProjectItem = { kind: 'link' | 'library' | 'project'; ref: string; project: string };
export type ProjectMeta = { name: string; category: string; archived: boolean; tools?: string[] };
export type Service = { server: string; alias: string };
export type NextStep = { index: number; text: string; done: boolean };
export type ProjectContext = { lastDone: string; next: NextStep[]; notes: string; raw: string };

// The @name for a service: "claude_ai_Google_Drive" -> "google-drive" (server: agents::service_alias).
export const serviceAlias = (s: string) => s.replace(/^claude_ai_/, '').replace(/_/g, '-').toLowerCase();

export const PROJECT_CATEGORIES = [
  'Software Development',
  'Personal',
  'Business',
  'University & Study',
  'Research',
  'Finance & Admin',
  'Operations',
] as const;

// The projects, their metadata (category, archived), and what's filed under them (GET /projects).
export function useProjects(version: unknown) {
  const data = useApi<{
    projects: string[];
    archived?: string[];
    meta?: ProjectMeta[];
    items: ProjectItem[];
    services?: Service[];
    contexts?: Record<string, ProjectContext>;
  }>('/api/projects', version, { projects: [], archived: [], meta: [], items: [], services: [], contexts: {} });

  const tags = {
    link: {} as Record<string, string>,
    library: {} as Record<string, string>,
    project: {} as Record<string, string>,
  };
  for (const i of data.items) {
    if (tags[i.kind]) tags[i.kind][i.ref] = i.project;
  }

  const metaByName: Record<string, ProjectMeta> = {};
  for (const m of data.meta ?? []) {
    metaByName[m.name.toLowerCase()] = m;
  }

  return {
    projects: data.projects,
    archived: data.archived ?? [],
    meta: data.meta ?? [],
    metaByName,
    items: data.items,
    services: data.services ?? [],
    contexts: data.contexts ?? {},
    tags,
  };
}

export const tagItem = (kind: ProjectItem['kind'], ref: string, project: string) =>
  postJson('/api/projects/tag', { kind, ref, project });

export const updateProject = (name: string, patch: { category?: string; archived?: boolean; tools?: string[] }) =>
  postJson('/api/projects', { name, ...patch });

// `merge`: when newName is an existing project, fold this one into it (sessions, goals, items...).
export const renameProject = (name: string, newName: string, merge = false) =>
  postJson(`/api/projects/${encodeURIComponent(name)}/rename`, { newName, merge });

export const deleteProject = async (name: string) => {
  const res = await fetch(`/api/projects/${encodeURIComponent(name)}`, { method: 'DELETE' });
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  return res.json();
};

export const updateProjectContext = (
  name: string,
  patch: { toggleIndex?: number; addStep?: string; raw?: string }
) => postJson(`/api/projects/${encodeURIComponent(name)}/context`, patch);

// A chip that sets or changes a project's category (with preset suggestions + custom input).
export function CategoryBadge({
  category,
  onSet,
  compact = false,
}: {
  category?: string;
  onSet: (category: string) => void;
  compact?: boolean;
}) {
  const [editing, setEditing] = useState(false);
  const stop = (e: React.SyntheticEvent) => {
    e.preventDefault();
    e.stopPropagation();
  };

  if (editing) {
    return (
      <span onClick={stop} className="shrink-0">
        <input
          autoFocus
          list="relie-project-categories"
          defaultValue={category ?? ''}
          placeholder="Category"
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === 'Enter') {
              e.preventDefault();
              onSet(e.currentTarget.value.trim());
              setEditing(false);
            } else if (e.key === 'Escape') {
              setEditing(false);
            }
          }}
          onBlur={(e) => {
            if (e.currentTarget.value.trim() !== (category ?? '')) {
              onSet(e.currentTarget.value.trim());
            }
            setEditing(false);
          }}
          className={`${
            compact ? 'w-24 text-[9px] px-1 py-0.5' : 'w-36 text-[10px] px-1.5 py-0.5'
          } font-mono rounded border border-azure bg-card text-ink focus:outline-none`}
        />
        <datalist id="relie-project-categories">
          {PROJECT_CATEGORIES.map((c) => (
            <option key={c} value={c} />
          ))}
        </datalist>
      </span>
    );
  }

  return (
    <button
      type="button"
      onClick={(e) => {
        stop(e);
        setEditing(true);
      }}
      title={category ? `Category: ${category} (click to change; clear to remove)` : 'Set project category (e.g. Software Development, Personal, Business)'}
      className={`shrink-0 inline-flex items-center gap-1 font-mono rounded-full border transition cursor-pointer whitespace-nowrap ${
        compact ? 'text-[9px] px-1.5 py-0.5 leading-none' : 'text-[10px] px-2 py-0.5'
      } ${
        category
          ? 'bg-apricot-soft/80 text-apricot border-apricot-line hover:bg-apricot-soft'
          : 'text-muted border-line hover:text-azure hover:border-azure-line bg-paper/60'
      }`}
    >
      <Tag className={`${compact ? 'w-2 h-2' : 'w-2.5 h-2.5'} shrink-0`} />
      <span className={`truncate ${compact ? 'max-w-[70px] sm:max-w-[85px]' : 'max-w-[120px]'}`}>
        {category || (compact ? '+ tag' : '+ category')}
      </span>
    </button>
  );
}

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
