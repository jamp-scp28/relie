// Task bar autocomplete for the word being typed: p:Project, @mention / @link/file / library file, /command.
export type Suggestion = { label: string; hint: string; insert: string };
export type Sources = {
  projects: string[];
  links: string[];
  services: string[];
  files: string[]; // library paths
  linkFiles: Record<string, string[]>; // loaded on demand, per link
  commands: Suggestion[]; // only offered as the first word
  skills?: Suggestion[]; // /name anywhere in the message: the skill is used for this message
};

const MAX = 8;
const quote = (s: string) => (/\s/.test(s) ? `"${s}"` : s);

/** `start`: where the word being typed begins (it gets replaced). `need`: a link whose files aren't loaded yet. */
export function suggest(query: string, src: Sources): { start: number; items: Suggestion[]; need?: string } {
  const start = query.search(/\S*$/);
  const word = query.slice(start);
  const has = (s: string, needle: string) => s.toLowerCase().includes(needle.toLowerCase());
  const p = word.match(/^(?:p|project):(.*)$/i);
  if (p) return { start, items: src.projects.filter((x) => has(x, p[1])).slice(0, MAX).map((x) => ({ label: x, hint: 'project', insert: `p:${x}` })) };
  if (word.startsWith('/') && !word.slice(1).includes('/')) {
    const first = !query.slice(0, start).trim();
    const pool = [...(first ? src.commands : []), ...(src.skills ?? [])];
    return { start, items: pool.filter((c) => has(c.label, word.slice(1))).slice(0, MAX) };
  }
  if (!word.startsWith('@')) return { start, items: [] };
  const q = word.slice(1);
  const slash = q.indexOf('/');
  if (slash > 0) {
    // @link/path → a file inside that linked folder (the @link part still grants the folder)
    const link = q.slice(0, slash).toLowerCase();
    if (!src.links.includes(link)) return { start, items: [] };
    const files = src.linkFiles[link];
    if (!files) return { start, items: [], need: link };
    const rest = q.slice(slash + 1);
    const items = files.filter((f) => has(f, rest)).slice(0, MAX);
    return { start, items: items.map((f) => ({ label: f, hint: `@${link}`, insert: /\s/.test(f) ? `@${link} "${f}"` : `@${link}/${f}` })) };
  }
  const items = [
    ...src.links.filter((l) => has(l, q)).map((l) => ({ label: `@${l}`, hint: 'linked folder', insert: `@${l}` })),
    ...src.services.filter((s) => has(s, q)).map((s) => ({ label: `@${s}`, hint: 'service', insert: `@${s}` })),
    ...(q ? src.files.filter((f) => has(f, q)).map((f) => ({ label: f, hint: 'library', insert: quote(`library/${f}`) })) : []),
  ];
  // A bare @ lists every link and service (no files): capping it hid most MCPs behind the links.
  return { start, items: q ? items.slice(0, MAX) : items };
}

/** GET /api/skills → /name suggestions ("only you" marks skills the agent can't load by itself). */
export const skillSuggestions = (skills?: { name: string; plugin: string; userOnly?: boolean }[]): Suggestion[] =>
  (skills ?? []).map((x) => ({ label: `/${x.name}`, hint: `skill · ${x.plugin}${x.userOnly ? ' · only you' : ''}`, insert: `/${x.name}` }));

/** The query with the word being typed replaced by the pick. */
export const applySuggestion = (query: string, start: number, s: Suggestion) => `${query.slice(0, start)}${s.insert} `;
