'use client';

import React, { useState } from 'react';
import {
  Network,
  Plus,
  Trash2,
  CornerDownLeft,
  Server,
  Terminal,
  Globe,
  AlertCircle,
  Loader2,
  X,
  Info,
} from 'lucide-react';
import { useApi, input, postJson } from '../shared';
import { addToOmnibar } from '../../bars/Omnibar';

export type McpServer = {
  name: string;
  alias: string;
  serverType: string;
  command?: string | null;
  args?: string[];
  env?: Record<string, string>;
  url?: string | null;
  headers?: Record<string, string>;
  source: 'relie' | 'claude' | 'claude.ai' | 'agy' | string;
  readOnly: boolean;
  description?: string | null;
};

export default function McpsPanel({
  version,
}: {
  version: unknown;
  onAsk?: (prompt: string) => Promise<unknown>;
}) {
  const { servers = [] } = useApi<{ servers: McpServer[] }>('/api/mcps', version, { servers: [] });
  const [q, setQ] = useState('');
  const [showAdd, setShowAdd] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  // Form state
  const [name, setName] = useState('');
  const [serverType, setServerType] = useState<'stdio' | 'http' | 'sse'>('stdio');
  const [command, setCommand] = useState('');
  const [args, setArgs] = useState('');
  const [envLines, setEnvLines] = useState('');
  const [url, setUrl] = useState('');
  const [headerLines, setHeaderLines] = useState('');
  const [description, setDescription] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const say = (ok: boolean, text: string) => {
    setMsg({ ok, text });
    setTimeout(() => setMsg(null), 4000);
  };

  const cleanName = name.trim().toLowerCase();
  const cleanUrl = url.trim().toLowerCase().replace(/\/+$/, '');
  const cleanCmd = command.trim().toLowerCase();

  // Client-side instant duplicate preview
  const duplicateConflict = (() => {
    if (!cleanName && !cleanUrl && !cleanCmd) return null;

    if (cleanName) {
      const matchName = servers.find((s) => s.name.toLowerCase() === cleanName || s.alias.toLowerCase() === cleanName);
      if (matchName) {
        return `An MCP server named '${matchName.name}' already exists in ${matchName.source}.`;
      }
    }

    if (serverType !== 'stdio' && cleanUrl) {
      const matchUrl = servers.find((s) => s.url && s.url.trim().toLowerCase().replace(/\/+$/, '') === cleanUrl);
      if (matchUrl) {
        return `Endpoint URL matches existing server '@${matchUrl.name}' in ${matchUrl.source}.`;
      }
    }

    if (serverType === 'stdio' && cleanCmd) {
      const parsedArgs = args.split(' ').map((a) => a.trim()).filter(Boolean);
      const fullCmd = `${cleanCmd} ${parsedArgs.join(' ')}`.trim();
      const matchCmd = servers.find((s) => {
        if (!s.command) return false;
        const existingFull = `${s.command.toLowerCase()} ${(s.args || []).join(' ').toLowerCase()}`.trim();
        return existingFull === fullCmd;
      });
      if (matchCmd) {
        return `Command line matches existing server '@${matchCmd.name}' in ${matchCmd.source}.`;
      }
    }

    return null;
  })();

  const handleAddServer = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setSaving(true);
    setError(null);

    // Parse env
    const envObj: Record<string, string> = {};
    for (const line of envLines.split('\n')) {
      const [k, ...v] = line.split('=');
      if (k && k.trim()) {
        envObj[k.trim()] = v.join('=').trim();
      }
    }

    // Parse headers
    const headerObj: Record<string, string> = {};
    for (const line of headerLines.split('\n')) {
      const [k, ...v] = line.split(':');
      if (k && k.trim()) {
        headerObj[k.trim()] = v.join(':').trim();
      }
    }

    const payload = {
      name: name.trim(),
      serverType,
      command: serverType === 'stdio' ? command.trim() || undefined : undefined,
      args: serverType === 'stdio' ? args.split(' ').map((a) => a.trim()).filter(Boolean) : [],
      env: envObj,
      url: serverType !== 'stdio' ? url.trim() || undefined : undefined,
      headers: headerObj,
      description: description.trim() || undefined,
    };

    try {
      await postJson('/api/mcps', payload);
      say(true, `Added MCP server '@${payload.name}'.`);
      setShowAdd(false);
      setName('');
      setCommand('');
      setArgs('');
      setEnvLines('');
      setUrl('');
      setHeaderLines('');
      setDescription('');
    } catch (err: unknown) {
      setError((err as Error).message);
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async (server: McpServer) => {
    if (!confirm(`Are you sure you want to remove the MCP server '${server.name}'?`)) return;
    try {
      const res = await fetch(`/api/mcps/${encodeURIComponent(server.name)}`, { method: 'DELETE' });
      if (!res.ok) throw new Error(await res.text());
      say(true, `Removed MCP server '${server.name}'.`);
    } catch (err: unknown) {
      say(false, (err as Error).message);
    }
  };

  const filtered = servers.filter((s) => {
    const text = `${s.name} ${s.alias} ${s.source} ${s.serverType} ${s.command ?? ''} ${s.url ?? ''}`.toLowerCase();
    return text.includes(q.toLowerCase());
  });

  return (
    <div className="space-y-4">
      {/* Toast Feedback */}
      {msg && (
        <div
          className={`p-2.5 rounded-xl border text-xs font-medium animate-fadeIn ${
            msg.ok ? 'bg-emerald-50 border-emerald-200 text-emerald-800' : 'bg-red-50 border-red-200 text-red-800'
          }`}
        >
          {msg.text}
        </div>
      )}

      {/* Header and Add Button */}
      <div className="flex items-center justify-between gap-2 border-b border-line pb-3">
        <div className="flex items-center gap-2">
          <Network className="w-5 h-5 text-azure" />
          <div>
            <h3 className="text-sm font-bold text-ink">MCP Servers</h3>
            <p className="text-[11px] text-muted">
              {servers.length} servers · unified across Claude, AGY & Relie
            </p>
          </div>
        </div>

        <button
          onClick={() => {
            setShowAdd(true);
            setError(null);
          }}
          className="flex items-center gap-1.5 px-3 py-1.5 rounded-xl bg-sun hover:bg-sun/85 text-ink text-xs font-semibold transition shrink-0"
        >
          <Plus className="w-3.5 h-3.5" />
          Add MCP
        </button>
      </div>

      {/* Search Input */}
      <input
        value={q}
        onChange={(e) => setQ(e.target.value)}
        placeholder={`Filter ${servers.length} MCP servers…`}
        className={input}
      />

      {/* Servers List */}
      <div className="space-y-2">
        {filtered.map((s) => (
          <div
            key={s.name}
            className="p-3 rounded-xl border border-line bg-card space-y-2 transition hover:border-azure/40"
          >
            <div className="flex items-start justify-between gap-2">
              <div className="flex-1 min-w-0">
                <div className="flex items-center gap-2 flex-wrap">
                  <span className="font-mono text-sm font-bold text-ink">{s.name}</span>
                  <span className="text-[10px] font-mono text-azure bg-azure-soft border border-azure-line px-1.5 py-0.5 rounded-md">
                    @{s.alias}
                  </span>

                  {/* Source Badge */}
                  <span
                    className={`text-[10px] px-1.5 py-0.5 rounded-md font-mono ${
                      s.source === 'relie'
                        ? 'bg-amber-100 text-amber-900 border border-amber-300'
                        : s.source === 'claude'
                          ? 'bg-purple-100 text-purple-900 border border-purple-200'
                          : s.source === 'claude.ai'
                            ? 'bg-indigo-100 text-indigo-900 border border-indigo-200'
                            : 'bg-sky-100 text-sky-900 border border-sky-200'
                    }`}
                  >
                    {s.source}
                  </span>

                  {/* Transport Badge */}
                  <span className="text-[10px] px-1.5 py-0.5 rounded-md font-mono bg-paper text-muted border border-line flex items-center gap-1">
                    {s.serverType === 'stdio' ? <Terminal className="w-2.5 h-2.5" /> : <Globe className="w-2.5 h-2.5" />}
                    {s.serverType}
                  </span>
                </div>

                {s.description && (
                  <p className="text-xs text-muted mt-1 leading-relaxed">{s.description}</p>
                )}
              </div>

              <div className="flex items-center gap-1 shrink-0">
                <button
                  onClick={() => addToOmnibar(`@${s.alias}`)}
                  title={`Insert @${s.alias} into prompt`}
                  className="p-1.5 rounded-lg border border-line text-muted hover:text-ink hover:bg-paper transition"
                >
                  <CornerDownLeft className="w-3.5 h-3.5" />
                </button>

                {!s.readOnly ? (
                  <button
                    onClick={() => handleDelete(s)}
                    title="Delete Relie MCP server"
                    className="p-1.5 rounded-lg border border-line text-red-600 hover:bg-red-50 hover:border-red-200 transition"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                ) : (
                  <span
                    title={`Managed by ${s.source} config (read-only in Relie)`}
                    className="p-1 text-faint"
                  >
                    <Info className="w-3.5 h-3.5" />
                  </span>
                )}
              </div>
            </div>

            {/* Command or URL display */}
            {s.serverType === 'stdio' && s.command && (
              <code className="block p-1.5 bg-paper rounded-lg border border-line/60 text-[11px] font-mono text-ink overflow-x-auto select-all">
                {s.command} {(s.args || []).join(' ')}
              </code>
            )}

            {s.serverType !== 'stdio' && s.url && (
              <code className="block p-1.5 bg-paper rounded-lg border border-line/60 text-[11px] font-mono text-ink overflow-x-auto select-all">
                {s.url}
              </code>
            )}
          </div>
        ))}

        {filtered.length === 0 && (
          <p className="text-xs text-faint py-4 text-center">No MCP servers match &quot;{q}&quot;.</p>
        )}
      </div>

      {/* ADD MCP SERVER MODAL */}
      {showAdd && (
        <div className="fixed inset-0 z-[70] flex items-center justify-center bg-ink/30 backdrop-blur-sm p-4 animate-fadeIn">
          <div className="w-full max-w-lg max-h-[85vh] overflow-y-auto rounded-2xl border border-line bg-sheet p-5 space-y-4 shadow-2xl">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2">
                <Server className="w-5 h-5 text-azure" />
                <h3 className="text-base font-bold text-ink">Add MCP Server</h3>
              </div>
              <button
                onClick={() => setShowAdd(false)}
                className="p-1 rounded-lg text-muted hover:text-ink hover:bg-paper"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <p className="text-xs text-muted leading-relaxed">
              Register an MCP server into Relie (<code className="font-mono">workspace/secrets/mcp.json</code>).
              It will be automatically shared across both <b>Claude ACP</b> and <b>AGY ACP</b> turns via{' '}
              <code className="font-mono">@mention</code>.
            </p>

            {/* Duplicate Conflict Warning Banner */}
            {duplicateConflict && (
              <div className="flex items-start gap-2.5 p-3 rounded-xl bg-amber-50 border border-amber-300 text-amber-900 text-xs animate-fadeIn">
                <AlertCircle className="w-4 h-4 text-amber-600 shrink-0 mt-0.5" />
                <div>
                  <p className="font-bold">Duplicate Detected</p>
                  <p className="text-[11px] mt-0.5">{duplicateConflict}</p>
                </div>
              </div>
            )}

            {error && (
              <div className="flex items-start gap-2 p-3 rounded-xl bg-red-50 border border-red-200 text-red-800 text-xs">
                <AlertCircle className="w-4 h-4 text-red-600 shrink-0 mt-0.5" />
                <span>{error}</span>
              </div>
            )}

            <form onSubmit={handleAddServer} className="space-y-3.5">
              <div>
                <label className="block text-[11px] font-semibold text-ink mb-1">
                  Server Name <span className="text-red-500">*</span>
                </label>
                <input
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="e.g. github, filesystem, brave-search"
                  required
                  className={input}
                />
              </div>

              {/* Transport Selection */}
              <div>
                <label className="block text-[11px] font-semibold text-ink mb-1">Transport</label>
                <div className="grid grid-cols-3 gap-2">
                  {(['stdio', 'http', 'sse'] as const).map((t) => (
                    <button
                      key={t}
                      type="button"
                      onClick={() => setServerType(t)}
                      className={`py-1.5 rounded-xl text-xs font-semibold border transition ${
                        serverType === t
                          ? 'bg-card border-azure text-azure'
                          : 'bg-paper/50 border-line text-muted hover:text-ink'
                      }`}
                    >
                      {t.toUpperCase()}
                    </button>
                  ))}
                </div>
              </div>

              {/* Stdio Inputs */}
              {serverType === 'stdio' && (
                <>
                  <div>
                    <label className="block text-[11px] font-semibold text-ink mb-1">
                      Command / Executable <span className="text-red-500">*</span>
                    </label>
                    <input
                      value={command}
                      onChange={(e) => setCommand(e.target.value)}
                      placeholder="e.g. npx, python, node, docker"
                      required
                      className={input}
                    />
                  </div>

                  <div>
                    <label className="block text-[11px] font-semibold text-ink mb-1">
                      Arguments <span className="text-faint font-normal">(space-separated)</span>
                    </label>
                    <input
                      value={args}
                      onChange={(e) => setArgs(e.target.value)}
                      placeholder="e.g. -y @modelcontextprotocol/server-github"
                      className={input}
                    />
                  </div>

                  <div>
                    <label className="block text-[11px] font-semibold text-ink mb-1">
                      Environment Variables <span className="text-faint font-normal">(KEY=VALUE, one per line)</span>
                    </label>
                    <textarea
                      rows={3}
                      value={envLines}
                      onChange={(e) => setEnvLines(e.target.value)}
                      placeholder="GITHUB_PERSONAL_ACCESS_TOKEN=ghp_..."
                      className={input}
                    />
                  </div>
                </>
              )}

              {/* HTTP / SSE Inputs */}
              {serverType !== 'stdio' && (
                <>
                  <div>
                    <label className="block text-[11px] font-semibold text-ink mb-1">
                      Endpoint URL <span className="text-red-500">*</span>
                    </label>
                    <input
                      value={url}
                      onChange={(e) => setUrl(e.target.value)}
                      placeholder="https://mcp.company.com/v1"
                      required
                      className={input}
                    />
                  </div>

                  <div>
                    <label className="block text-[11px] font-semibold text-ink mb-1">
                      HTTP Headers <span className="text-faint font-normal">(Header: Value, one per line)</span>
                    </label>
                    <textarea
                      rows={3}
                      value={headerLines}
                      onChange={(e) => setHeaderLines(e.target.value)}
                      placeholder="Authorization: Bearer my-api-key"
                      className={input}
                    />
                  </div>
                </>
              )}

              <div>
                <label className="block text-[11px] font-semibold text-ink mb-1">
                  Description <span className="text-faint font-normal">(optional)</span>
                </label>
                <input
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  placeholder="Short note about what tools this server provides"
                  className={input}
                />
              </div>

              <div className="flex items-center justify-end gap-2 pt-2 border-t border-line">
                <button
                  type="button"
                  onClick={() => setShowAdd(false)}
                  className="px-3 py-1.5 text-xs text-muted hover:text-ink"
                >
                  Cancel
                </button>
                <button
                  type="submit"
                  disabled={saving || !name.trim() || !!duplicateConflict}
                  className="flex items-center gap-1.5 px-4 py-1.5 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-bold transition shadow-sm"
                >
                  {saving && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
                  {saving ? 'Registering…' : 'Save MCP Server'}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}
    </div>
  );
}
