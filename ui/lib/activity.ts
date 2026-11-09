// Speech-bubble wording for a desk: what the agent is doing, from its latest progress line.

export type ActivityKind = 'think' | 'read' | 'write' | 'search' | 'web' | 'shell' | 'service' | 'git' | 'music';

/** What the agent is doing, from its latest progress line ("→ Read {...}", "→ run_command {...}", plain text). */
export function activity(log?: string): { kind: ActivityKind; text: string } {
  if (!log) return { kind: 'think', text: 'Thinking…' };
  const m = log.match(/^→\s*(\S+)\s*([\s\S]*)$/);
  if (!m) return { kind: 'think', text: log };
  const [, tool, rest] = m;
  const t = tool.toLowerCase();
  const arg = rest.match(/"(?:file_path|AbsolutePath|Path|TargetFile|path|pattern|Pattern|url|query|Query|SearchPath|command|CommandLine)"\s*:\s*"([^"]+)/)?.[1] ?? '';
  // Windows paths arrive with one or two backslashes (JSON-escaped); either way, the last two parts read best.
  const tail = arg.replace(/\\+/g, '/').split('/').filter(Boolean).slice(-2).join('/');
  if (arg.includes('git.ps1')) return { kind: 'git', text: `git ${arg.split('git.ps1')[1]?.trim() ?? ''}` };
  if (arg.includes('music.ps1')) return { kind: 'music', text: `music ${arg.split('music.ps1')[1]?.trim() ?? ''}` };
  if (arg.includes('pdf_extractor')) return { kind: 'read', text: 'Extracting PDF text' };
  if (t.startsWith('mcp__')) return { kind: 'service', text: t.split('__').slice(1).join(' · ').replace('claude_ai_', '') };
  if (/^(read|view_file|view)/.test(t)) return { kind: 'read', text: `Reading ${tail}` };
  if (/^(write|edit|multiedit|write_to_file|replace|notebookedit)/.test(t)) return { kind: 'write', text: `Writing ${tail}` };
  if (/^(glob|grep|search|find|list_dir)/.test(t)) return { kind: 'search', text: `Searching ${tail}` };
  if (/^(webfetch|websearch|browser|read_url|search_web)/.test(t)) return { kind: 'web', text: `Browsing ${tail}` };
  if (/^(bash|powershell|run_command)/.test(t)) return { kind: 'shell', text: arg ? `$ ${arg}` : 'Running a command' };
  return { kind: 'think', text: `${tool} ${tail}`.trim() };
}
