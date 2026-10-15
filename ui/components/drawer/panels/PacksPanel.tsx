'use client';

import React, { useState } from 'react';
import {
  Package,
  Sparkles,
  CornerDownLeft,
  ChevronRight,
  ChevronDown,
  ShieldAlert,
  Trash2,
  Plus,
  GitBranch,
  Folder,
  Loader2,
  X,
  CheckCircle2,
  Settings,
  Key,
  ExternalLink,
  AlertCircle,
} from 'lucide-react';
import { useApi, input, postJson } from '../shared';
import { addToOmnibar } from '../../bars/Omnibar';

export type Skill = {
  name: string;
  description: string;
  file: string;
};

export type Tool = {
  name: string;
  description: string;
  command: string;
};

export type ConfigField = {
  name: string;
  label: string;
  placeholder?: string;
  type?: string;
  fieldType?: string;
  required?: boolean;
  help?: string;
  helpUrl?: string;
};

export type PackConfigSchema = {
  secret: string;
  title: string;
  description?: string;
  fields: ConfigField[];
  configured?: boolean;
  statusInfo?: string;
};

export type Pack = {
  name: string;
  dir: string;
  private: boolean;
  enabled: boolean;
  source: string;
  refUrl?: string;
  installedAt?: string;
  description?: string;
  version?: string;
  mention?: string;
  config?: PackConfigSchema;
  skills: Skill[];
  tools: Tool[];
};

export default function PacksPanel({
  version,
  onAsk,
}: {
  version: unknown;
  onAsk: (prompt: string) => Promise<unknown>;
}) {
  const { packs = [] } = useApi<{ packs: Pack[] }>('/api/packs', version, { packs: [] });
  const [activeTab, setActiveTab] = useState<'packs' | 'skills'>('packs');
  const [q, setQ] = useState('');
  const [expandedPack, setExpandedPack] = useState<string | null>(null);
  const [activeSkillRun, setActiveSkillRun] = useState<string | null>(null);
  const [skillTask, setSkillTask] = useState('');
  const [newSkillIdea, setNewSkillIdea] = useState('');

  // Install Modal State
  const [showInstall, setShowInstall] = useState(false);
  const [installSource, setInstallSource] = useState<'git' | 'folder'>('git');
  const [installTarget, setInstallTarget] = useState('');
  const [customName, setCustomName] = useState('');
  const [inspecting, setInspecting] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [inspectedPack, setInspectedPack] = useState<Pack | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);

  // Config Modal State
  const [configuringPack, setConfiguringPack] = useState<Pack | null>(null);
  const [configForm, setConfigForm] = useState<Record<string, string>>({});
  const [savingConfig, setSavingConfig] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const [configError, setConfigError] = useState<string | null>(null);
  const [configSuccess, setConfigSuccess] = useState<string | null>(null);

  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const say = (ok: boolean, text: string) => {

    setMsg({ ok, text });
    setTimeout(() => setMsg(null), 4000);
  };

  const togglePack = async (pack: Pack) => {
    try {
      const res = await fetch(`/api/packs/${encodeURIComponent(pack.name)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ enabled: !pack.enabled }),
      });
      if (!res.ok) throw new Error(await res.text());
      say(true, `Pack '${pack.name}' ${pack.enabled ? 'disabled' : 'enabled'}.`);
    } catch (e: unknown) {
      say(false, (e as Error).message);
    }
  };

  const deletePack = async (pack: Pack) => {
    if (!confirm(`Are you sure you want to uninstall and delete the pack '${pack.name}'?`)) return;
    try {
      const res = await fetch(`/api/packs/${encodeURIComponent(pack.name)}`, { method: 'DELETE' });
      if (!res.ok) throw new Error(await res.text());
      say(true, `Uninstalled pack '${pack.name}'.`);
    } catch (e: unknown) {
      say(false, (e as Error).message);
    }
  };

  const handleInspect = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!installTarget.trim()) return;
    setInspecting(true);
    setInstallError(null);
    setInspectedPack(null);
    try {
      const res = await postJson('/api/packs/inspect', {
        source: installSource,
        target: installTarget.trim(),
      });
      setInspectedPack(res.pack);
    } catch (e: unknown) {
      setInstallError((e as Error).message);
    } finally {
      setInspecting(false);
    }
  };

  const handleConfirmInstall = async () => {
    if (!installTarget.trim()) return;
    setInstalling(true);
    setInstallError(null);
    try {
      const res = await postJson('/api/packs/install', {
        source: installSource,
        target: installTarget.trim(),
        name: customName.trim() || undefined,
      });
      say(true, `Successfully installed pack '${res.pack.name}'!`);
      setShowInstall(false);
      setInstallTarget('');
      setCustomName('');
      setInspectedPack(null);
    } catch (e: unknown) {
      setInstallError((e as Error).message);
    } finally {
      setInstalling(false);
    }
  };


  const handleRunSkill = async (packName: string, skill: Skill, task?: string) => {
    const mention = packs.find((p) => p.name === packName)?.mention;
    const prompt =
      (task?.trim() ? `Follow skills/${skill.name} to: ${task.trim()}` : `Follow the instructions in skills/${skill.name} to help me.`) +
      (mention ? ` @${mention}` : '');
    setActiveSkillRun(null);
    setSkillTask('');
    await onAsk(prompt);
  };

  const openConfig = (pack: Pack) => {
    setConfiguringPack(pack);
    setConfigForm({});
    setConfigError(null);
    setConfigSuccess(null);
  };

  const handleSaveConfig = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!configuringPack) return;
    setSavingConfig(true);
    setConfigError(null);
    setConfigSuccess(null);
    try {
      const data = await postJson(`/api/packs/${encodeURIComponent(configuringPack.name)}/config`, configForm);
      setConfigSuccess(
        data.user
          ? `Connected successfully as ${data.user} (${data.domain || configuringPack.name})`
          : 'Configuration saved successfully!'
      );
      say(true, `Configured ${configuringPack.name}.`);
      setTimeout(() => {
        setConfiguringPack(null);
      }, 1500);
    } catch (err: unknown) {
      setConfigError((err as Error).message || 'Validation failed');
    } finally {
      setSavingConfig(false);
    }
  };

  const handleDisconnect = async () => {
    if (!configuringPack) return;
    if (!confirm(`Are you sure you want to remove stored credentials for '${configuringPack.name}'?`)) return;
    setDisconnecting(true);
    setConfigError(null);
    try {
      const res = await fetch(`/api/packs/${encodeURIComponent(configuringPack.name)}/config`, {
        method: 'DELETE',
      });
      if (!res.ok) throw new Error(await res.text());
      say(true, `Disconnected and removed credentials for ${configuringPack.name}.`);
      setConfiguringPack(null);
    } catch (err: unknown) {
      setConfigError((err as Error).message);
    } finally {
      setDisconnecting(false);
    }
  };



  // Filter packs
  const filteredPacks = packs.filter((p) => {
    const text = `${p.name} ${p.mention ?? ''} ${p.description ?? ''} ${p.skills.map((s) => s.name).join(' ')}`.toLowerCase();
    return text.includes(q.toLowerCase());
  });

  // Extract all skills for the skills tab
  const allSkills = packs
    .filter((p) => p.enabled)
    .flatMap((p) => p.skills.map((s) => ({ ...s, pack: p.name, private: p.private })))
    .filter((s) => `${s.name} ${s.description} ${s.pack}`.toLowerCase().includes(q.toLowerCase()));

  const activeCount = packs.filter((p) => p.enabled).length;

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

      {/* Hub Header & Mode Tabs */}
      <div className="flex items-center justify-between gap-2 border-b border-line pb-3">
        <div className="flex gap-1.5 p-1 bg-paper/70 rounded-xl border border-line">
          <button
            onClick={() => setActiveTab('packs')}
            className={`px-3 py-1 rounded-lg text-xs font-semibold transition ${
              activeTab === 'packs' ? 'bg-card text-ink shadow-sm' : 'text-muted hover:text-ink'
            }`}
          >
            Packs ({packs.length})
          </button>
          <button
            onClick={() => setActiveTab('skills')}
            className={`px-3 py-1 rounded-lg text-xs font-semibold transition ${
              activeTab === 'skills' ? 'bg-card text-ink shadow-sm' : 'text-muted hover:text-ink'
            }`}
          >
            All Skills ({allSkills.length})
          </button>
        </div>

        <button
          onClick={() => {
            setShowInstall(true);
            setInstallError(null);
            setInspectedPack(null);
          }}
          className="flex items-center gap-1.5 px-3 py-1.5 rounded-xl bg-sun hover:bg-sun/85 text-ink text-xs font-semibold transition shrink-0"
        >
          <Plus className="w-3.5 h-3.5" />
          Install pack
        </button>
      </div>

      {/* Search Input */}
      <input
        value={q}
        onChange={(e) => setQ(e.target.value)}
        placeholder={activeTab === 'packs' ? `Filter ${packs.length} packs…` : `Filter ${allSkills.length} skills…`}
        className={input}
      />

      {/* TAB 1: PACKS VIEW */}
      {activeTab === 'packs' && (
        <div className="space-y-2.5">
          <div className="flex items-center justify-between text-[11px] text-muted px-1">
            <span>
              {activeCount} of {packs.length} packs active
            </span>
            <span className="text-faint">Loaded from packs/ and workspace/packs/</span>
          </div>

          <ul className="space-y-2">
            {filteredPacks.map((p) => {
              const isExpanded = expandedPack === p.name;
              return (
                <li
                  key={p.name}
                  className={`rounded-xl border transition ${
                    p.enabled ? 'bg-card border-line' : 'bg-paper/50 border-line/50 opacity-75'
                  }`}
                >
                  {/* Pack Item Header */}
                  <div className="p-3 flex items-start justify-between gap-3">
                    <button
                      onClick={() => setExpandedPack(isExpanded ? null : p.name)}
                      className="flex-1 text-left min-w-0"
                    >
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="font-mono text-sm font-bold text-ink">{p.name}</span>
                        {p.version && <span className="text-[10px] text-muted font-mono">v{p.version}</span>}

                        <span
                          className={`text-[10px] px-1.5 py-0.5 rounded-md font-mono ${
                            p.private
                              ? 'bg-amber-100 text-amber-900 border border-amber-200'
                              : 'bg-paper text-muted border border-line'
                          }`}
                        >
                          {p.source || (p.private ? 'private' : 'built-in')}
                        </span>

                        {p.mention && (
                          <span className="text-[10px] px-1.5 py-0.5 rounded-md font-mono bg-azure-soft text-azure border border-azure-line">
                            @{p.mention}
                          </span>
                        )}

                        {p.config && (
                          p.config.configured ? (
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                openConfig(p);
                              }}
                              title={`Configured (${p.config.statusInfo || 'Connected'}). Click to modify credentials.`}
                              className="inline-flex items-center gap-1 text-[10px] px-1.5 py-0.5 rounded-md font-mono bg-emerald-50 text-emerald-800 border border-emerald-300 hover:bg-emerald-100 transition"
                            >
                              <CheckCircle2 className="w-3 h-3 text-emerald-600" />
                              <span>{p.config.statusInfo || 'Connected'}</span>
                            </button>
                          ) : (
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                openConfig(p);
                              }}
                              title="Credentials missing. Click to configure."
                              className="inline-flex items-center gap-1 text-[10px] px-1.5 py-0.5 rounded-md font-mono bg-amber-50 text-amber-900 border border-amber-300 hover:bg-amber-100 transition font-semibold"
                            >
                              <Key className="w-3 h-3 text-amber-600" />
                              <span>Setup needed</span>
                            </button>
                          )
                        )}
                      </div>

                      <p className="text-xs text-muted mt-1 leading-relaxed line-clamp-2">
                        {p.description ||
                          (p.skills.length > 0 ? `${p.skills.length} skills, ${p.tools.length} tools` : 'No description')}
                      </p>
                    </button>

                    <div className="flex items-center gap-2 shrink-0">
                      {/* Enable/Disable Toggle */}
                      <button
                        onClick={() => togglePack(p)}
                        title={p.enabled ? 'Click to disable' : 'Click to enable'}
                        className={`text-xs px-2.5 py-1 rounded-full font-semibold border transition ${
                          p.enabled
                            ? 'bg-emerald-50 border-emerald-300 text-emerald-800 hover:bg-emerald-100'
                            : 'bg-paper border-line text-muted hover:text-ink'
                        }`}
                      >
                        {p.enabled ? 'Active' : 'Disabled'}
                      </button>

                      <button
                        onClick={() => setExpandedPack(isExpanded ? null : p.name)}
                        className="p-1 rounded text-muted hover:text-ink"
                      >
                        {isExpanded ? <ChevronDown className="w-4 h-4" /> : <ChevronRight className="w-4 h-4" />}
                      </button>
                    </div>
                  </div>

                  {/* Expanded Pack Details */}
                  {isExpanded && (
                    <div className="px-3 pb-3 pt-1 border-t border-line/60 space-y-3 text-xs">
                      {/* Configuration Banner / Action */}
                      {p.config && (
                        <div className="p-2.5 rounded-xl bg-paper/80 border border-line flex items-center justify-between gap-3">
                          <div className="flex items-center gap-2.5 min-w-0">
                            <Key className="w-4 h-4 text-azure shrink-0" />
                            <div className="min-w-0">
                              <p className="font-semibold text-ink text-xs truncate">
                                {p.config.title || 'Configuration & Credentials'}
                              </p>
                              <p className="text-[11px] text-muted truncate">
                                {p.config.configured
                                  ? `Configured (${p.config.statusInfo || 'Connected'})`
                                  : 'Missing credentials. Set up to enable this pack.'}
                              </p>
                            </div>
                          </div>
                          <button
                            type="button"
                            onClick={() => openConfig(p)}
                            className="flex items-center gap-1.5 px-3 py-1 rounded-lg bg-card border border-line text-xs font-semibold text-ink hover:bg-paper transition shrink-0"
                          >
                            <Settings className="w-3.5 h-3.5 text-muted" />
                            {p.config.configured ? 'Configure' : 'Setup'}
                          </button>
                        </div>
                      )}

                      {/* Skills provided */}
                      {p.skills.length > 0 && (

                        <div>
                          <p className="font-semibold text-ink text-[11px] uppercase tracking-wider mb-1.5">
                            Skills ({p.skills.length})
                          </p>
                          <ul className="space-y-1.5">
                            {p.skills.map((s) => (
                              <li key={s.name} className="p-2 rounded-lg bg-paper/60 border border-line/70 space-y-1">
                                <div className="flex items-center justify-between gap-2">
                                  <span className="font-mono font-semibold text-ink">{s.name}</span>
                                  <div className="flex items-center gap-1">
                                    <button
                                      onClick={() => addToOmnibar(`skills/${s.name}`)}
                                      title="Add to task bar"
                                      className="p-1 rounded text-muted hover:text-ink"
                                    >
                                      <CornerDownLeft className="w-3.5 h-3.5" />
                                    </button>
                                    <button
                                      onClick={() =>
                                        setActiveSkillRun(activeSkillRun === s.name ? null : s.name)
                                      }
                                      title="Run skill"
                                      className="p-1 rounded text-azure hover:bg-azure-soft"
                                    >
                                      <Sparkles className="w-3.5 h-3.5" />
                                    </button>
                                  </div>
                                </div>
                                <p className="text-[11px] text-muted">{s.description}</p>

                                {activeSkillRun === s.name && (
                                  <form
                                    onSubmit={(e) => {
                                      e.preventDefault();
                                      handleRunSkill(p.name, s, skillTask);
                                    }}
                                    className="pt-1.5 flex gap-1.5"
                                  >
                                    <input
                                      autoFocus
                                      value={skillTask}
                                      onChange={(e) => setSkillTask(e.target.value)}
                                      placeholder="Specific instructions for this skill…"
                                      className="flex-1 bg-card border border-line rounded px-2 py-1 text-xs text-ink focus:outline-none focus:border-azure"
                                    />
                                    <button className="px-2.5 py-1 rounded bg-azure text-white text-xs font-semibold">
                                      Run
                                    </button>
                                  </form>
                                )}
                              </li>
                            ))}
                          </ul>
                        </div>
                      )}

                      {/* Tools provided */}
                      {p.tools.length > 0 && (
                        <div>
                          <p className="font-semibold text-ink text-[11px] uppercase tracking-wider mb-1.5">
                            Allowed Tools ({p.tools.length})
                          </p>
                          <ul className="space-y-1.5">
                            {p.tools.map((t) => (
                              <li key={t.name} className="p-2 rounded-lg bg-paper/60 border border-line/70 space-y-1">
                                <div className="flex items-center justify-between gap-2">
                                  <span className="font-mono text-ink font-medium">{t.name}</span>
                                  {p.mention && (
                                    <span className="text-[10px] text-muted">gated by @{p.mention}</span>
                                  )}
                                </div>
                                {t.description && <p className="text-[11px] text-muted">{t.description}</p>}
                                <code className="block p-1 bg-card rounded border border-line/50 text-[10px] font-mono text-ink overflow-x-auto select-all">
                                  {t.command}
                                </code>
                              </li>
                            ))}
                          </ul>
                        </div>
                      )}

                      {/* Pack Actions */}
                      <div className="flex items-center justify-between pt-1 text-[11px] text-muted">
                        <span className="truncate max-w-[300px]">Path: {p.dir}</span>
                        {p.private && (
                          <button
                            onClick={() => deletePack(p)}
                            className="flex items-center gap-1 text-red-600 hover:text-red-700 hover:underline"
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                            Uninstall
                          </button>
                        )}
                      </div>
                    </div>
                  )}
                </li>
              );
            })}
            {filteredPacks.length === 0 && <p className="text-xs text-faint">No packs match &quot;{q}&quot;.</p>}
          </ul>
        </div>
      )}

      {/* TAB 2: ALL SKILLS VIEW */}
      {activeTab === 'skills' && (
        <div className="space-y-4">
          {/* New Skill Generator */}
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (!newSkillIdea.trim()) return;
              onAsk(
                `Create a new skill in workspace/packs/my-skills/skills/<kebab-case-name>/SKILL.md (your private pack) for: ${newSkillIdea.trim()}. ` +
                  'Follow the format of existing SKILL.md files (title, **Description:** line, numbered instructions). ' +
                  'If it needs a script, put it in workspace/packs/my-skills/tools/ with a first comment line saying what it does.'
              );
              setNewSkillIdea('');
            }}
            className="flex gap-2"
          >
            <input
              value={newSkillIdea}
              onChange={(e) => setNewSkillIdea(e.target.value)}
              placeholder="New skill: describe what it should do…"
              className={input}
            />
            <button
              disabled={!newSkillIdea.trim()}
              className="px-3 py-2 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-bold shrink-0"
            >
              Create
            </button>
          </form>

          {/* List of active skills */}
          <ul className="space-y-2">
            {allSkills.map((s) => (
              <li key={`${s.pack}-${s.name}`} className="p-3 bg-card border border-line rounded-xl space-y-2">
                <div className="flex items-start justify-between gap-3">
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center gap-2 flex-wrap">
                      <p className="font-mono text-sm font-semibold text-ink">{s.name}</p>
                      <span
                        className={`text-[10px] px-1.5 py-0.5 rounded-md font-mono ${
                          s.private
                            ? 'bg-amber-100 text-amber-800 border border-amber-200'
                            : 'bg-paper text-muted border border-line'
                        }`}
                      >
                        {s.pack}
                      </span>
                    </div>
                    <p className="text-xs text-muted mt-0.5 leading-relaxed">{s.description}</p>
                  </div>
                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      onClick={() => addToOmnibar(`skills/${s.name}`)}
                      title="Insert skill name into task bar"
                      className="p-1.5 rounded-lg border border-line text-muted hover:text-ink hover:bg-paper transition"
                    >
                      <CornerDownLeft className="w-3.5 h-3.5" />
                    </button>
                    <button
                      onClick={() =>
                        setActiveSkillRun(activeSkillRun === `${s.pack}-${s.name}` ? null : `${s.pack}-${s.name}`)
                      }
                      title="Run skill with an agent"
                      className="p-1.5 rounded-lg border border-line text-azure hover:bg-azure-soft transition"
                    >
                      <Sparkles className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </div>

                {activeSkillRun === `${s.pack}-${s.name}` && (
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      handleRunSkill(s.pack, s, skillTask);
                    }}
                    className="pt-2 border-t border-line/60 flex gap-2"
                  >
                    <input
                      autoFocus
                      value={skillTask}
                      onChange={(e) => setSkillTask(e.target.value)}
                      placeholder="Task details (optional: press Run to start)…"
                      className="flex-1 bg-paper border border-line rounded-lg px-2.5 py-1 text-xs text-ink placeholder-faint focus:outline-none focus:border-azure"
                    />
                    <button
                      type="submit"
                      className="px-3 py-1 rounded-lg bg-azure hover:bg-azure/85 text-white text-xs font-semibold shrink-0"
                    >
                      Run
                    </button>
                  </form>
                )}
              </li>
            ))}
            {allSkills.length === 0 && <p className="text-xs text-faint">No skills match &quot;{q}&quot;.</p>}
          </ul>
        </div>
      )}

      {/* INSTALL MODAL WITH TRUST & PERMISSION DIALOG */}
      {showInstall && (
        <div className="fixed inset-0 z-[70] flex items-center justify-center bg-ink/30 backdrop-blur-sm p-4 animate-fadeIn">
          <div className="w-full max-w-lg max-h-[85vh] overflow-y-auto rounded-2xl border border-line bg-[#efe4d0] p-5 space-y-4 shadow-2xl">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2">
                <Package className="w-5 h-5 text-azure" />
                <h3 className="text-base font-bold text-ink">Install Pack</h3>
              </div>
              <button
                onClick={() => setShowInstall(false)}
                className="p-1 rounded-lg text-muted hover:text-ink hover:bg-paper"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            {/* Source Selection Tabs */}
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => {
                  setInstallSource('git');
                  setInspectedPack(null);
                  setInstallError(null);
                }}
                className={`flex-1 flex items-center justify-center gap-1.5 py-1.5 rounded-xl text-xs font-semibold border transition ${
                  installSource === 'git'
                    ? 'bg-card border-azure text-azure'
                    : 'bg-paper/50 border-line text-muted hover:text-ink'
                }`}
              >
                <GitBranch className="w-3.5 h-3.5" />
                Git Repository
              </button>
              <button
                type="button"
                onClick={() => {
                  setInstallSource('folder');
                  setInspectedPack(null);
                  setInstallError(null);
                }}
                className={`flex-1 flex items-center justify-center gap-1.5 py-1.5 rounded-xl text-xs font-semibold border transition ${
                  installSource === 'folder'
                    ? 'bg-card border-azure text-azure'
                    : 'bg-paper/50 border-line text-muted hover:text-ink'
                }`}
              >
                <Folder className="w-3.5 h-3.5" />
                Local Folder
              </button>
            </div>

            {/* Target Input Form */}
            <form onSubmit={handleInspect} className="space-y-3">
              <div>
                <label className="block text-[11px] font-semibold text-ink mb-1">
                  {installSource === 'git' ? 'Git Repository URL' : 'Folder Path'}
                </label>
                <input
                  value={installTarget}
                  onChange={(e) => {
                    setInstallTarget(e.target.value);
                    setInspectedPack(null);
                  }}
                  placeholder={
                    installSource === 'git'
                      ? 'https://github.com/org/relie-pack-example.git'
                      : 'C:\\Users\\you\\source\\my-pack'
                  }
                  className={input}
                />
              </div>

              <div>
                <label className="block text-[11px] font-semibold text-ink mb-1">
                  Custom Pack Name <span className="text-faint font-normal">(optional)</span>
                </label>
                <input
                  value={customName}
                  onChange={(e) => setCustomName(e.target.value)}
                  placeholder="Leave blank to use repository or folder name"
                  className={input}
                />
              </div>

              {!inspectedPack && (
                <button
                  type="submit"
                  disabled={inspecting || !installTarget.trim()}
                  className="w-full flex items-center justify-center gap-2 py-2 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-bold transition"
                >
                  {inspecting && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
                  {inspecting ? 'Inspecting Pack…' : 'Inspect & Review Permissions'}
                </button>
              )}
            </form>

            {/* Error Message */}
            {installError && (
              <p className="text-xs text-red-700 bg-red-50 border border-red-200 p-2.5 rounded-xl">
                {installError}
              </p>
            )}

            {/* TRUST & CAPABILITIES REVIEW */}
            {inspectedPack && (
              <div className="space-y-3 pt-2 border-t border-line animate-fadeIn">
                <div className="flex items-start gap-2.5 p-3 rounded-xl bg-amber-50 border border-amber-200 text-amber-900 text-xs">
                  <ShieldAlert className="w-5 h-5 text-amber-600 shrink-0 mt-0.5" />
                  <div>
                    <p className="font-bold">Review Capabilities & Permissions</p>
                    <p className="text-[11px] mt-0.5 leading-relaxed text-amber-800">
                      Packs run scripts on your PC with your user permissions. Only install packs from sources you trust.
                    </p>
                  </div>
                </div>

                <div className="p-3 rounded-xl bg-card border border-line space-y-2 text-xs">
                  <div className="flex items-center justify-between">
                    <span className="font-mono font-bold text-ink">{inspectedPack.name}</span>
                    {inspectedPack.mention ? (
                      <span className="text-[10px] font-mono text-azure bg-azure-soft border border-azure-line px-1.5 py-0.5 rounded">
                        Requires @{inspectedPack.mention}
                      </span>
                    ) : (
                      <span className="text-[10px] text-muted">No mention gate required</span>
                    )}
                  </div>

                  {inspectedPack.description && <p className="text-muted">{inspectedPack.description}</p>}

                  {/* Skills count */}
                  <p className="text-[11px] text-muted">
                    <b>{inspectedPack.skills.length}</b> skills:{' '}
                    {inspectedPack.skills.map((s) => s.name).join(', ') || 'None'}
                  </p>

                  {/* Tools inspection */}
                  <div>
                    <p className="font-semibold text-ink text-[11px] mb-1">
                      Tools that will be permitted ({inspectedPack.tools.length}):
                    </p>
                    {inspectedPack.tools.length > 0 ? (
                      <ul className="space-y-1">
                        {inspectedPack.tools.map((t) => (
                          <li key={t.name} className="p-1.5 bg-paper rounded border border-line/60 space-y-0.5">
                            <p className="font-mono text-[11px] font-medium text-ink">{t.name}</p>
                            <code className="block text-[10px] font-mono text-muted select-all">
                              {t.command}
                            </code>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <p className="text-[11px] text-faint">No scripts in this pack (instructions only).</p>
                    )}
                  </div>
                </div>

                <div className="flex items-center justify-end gap-2 pt-1">
                  <button
                    type="button"
                    onClick={() => setInspectedPack(null)}
                    className="px-3 py-1.5 text-xs text-muted hover:text-ink"
                  >
                    Back
                  </button>
                  <button
                    type="button"
                    onClick={handleConfirmInstall}
                    disabled={installing}
                    className="flex items-center gap-1.5 px-4 py-1.5 rounded-xl bg-emerald-600 hover:bg-emerald-700 disabled:opacity-40 text-white text-xs font-bold transition shadow-sm"
                  >
                    {installing && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
                    {installing ? 'Installing…' : 'Trust & Install Pack'}
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      )}

      {/* PACK CONFIGURATION MODAL */}
      {configuringPack && configuringPack.config && (
        <div className="fixed inset-0 z-[70] flex items-center justify-center bg-ink/30 backdrop-blur-sm p-4 animate-fadeIn">
          <div className="w-full max-w-md max-h-[85vh] overflow-y-auto rounded-2xl border border-line bg-[#efe4d0] p-5 space-y-4 shadow-2xl">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2">
                <Key className="w-5 h-5 text-azure" />
                <h3 className="text-base font-bold text-ink">
                  {configuringPack.config.title || `Configure ${configuringPack.name}`}
                </h3>
              </div>
              <button
                onClick={() => setConfiguringPack(null)}
                className="p-1 rounded-lg text-muted hover:text-ink hover:bg-paper"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            {configuringPack.config.description && (
              <p className="text-xs text-muted leading-relaxed">
                {configuringPack.config.description}
              </p>
            )}

            {configuringPack.config.configured && (
              <div className="flex items-center justify-between p-2.5 rounded-xl bg-emerald-50 border border-emerald-200 text-emerald-800 text-xs">
                <div className="flex items-center gap-2">
                  <CheckCircle2 className="w-4 h-4 text-emerald-600 shrink-0" />
                  <span>
                    Currently configured {configuringPack.config.statusInfo ? `(${configuringPack.config.statusInfo})` : ''}
                  </span>
                </div>
                <button
                  type="button"
                  onClick={handleDisconnect}
                  disabled={disconnecting}
                  className="text-[11px] text-red-600 hover:text-red-700 underline font-semibold"
                >
                  {disconnecting ? 'Disconnecting…' : 'Disconnect'}
                </button>
              </div>
            )}

            {configError && (
              <div className="flex items-start gap-2 p-2.5 rounded-xl bg-red-50 border border-red-200 text-red-800 text-xs">
                <AlertCircle className="w-4 h-4 text-red-600 shrink-0 mt-0.5" />
                <span>{configError}</span>
              </div>
            )}

            {configSuccess && (
              <div className="flex items-start gap-2 p-2.5 rounded-xl bg-emerald-50 border border-emerald-200 text-emerald-800 text-xs">
                <CheckCircle2 className="w-4 h-4 text-emerald-600 shrink-0 mt-0.5" />
                <span>{configSuccess}</span>
              </div>
            )}

            <form onSubmit={handleSaveConfig} className="space-y-3.5">
              {configuringPack.config.fields.map((f) => (
                <div key={f.name}>
                  <div className="flex items-center justify-between mb-1">
                    <label className="text-[11px] font-semibold text-ink">
                      {f.label} {f.required && <span className="text-red-500">*</span>}
                    </label>
                    {f.helpUrl && (
                      <a
                        href={f.helpUrl}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="inline-flex items-center gap-1 text-[10px] text-azure hover:underline"
                      >
                        Get help <ExternalLink className="w-2.5 h-2.5" />
                      </a>
                    )}
                  </div>
                  <input
                    type={f.type || f.fieldType || 'text'}
                    value={configForm[f.name] ?? ''}
                    onChange={(e) => setConfigForm({ ...configForm, [f.name]: e.target.value })}
                    placeholder={f.placeholder || ''}
                    required={f.required}
                    className={input}
                  />
                  {f.help && <p className="text-[10px] text-muted mt-1">{f.help}</p>}
                </div>
              ))}

              <div className="flex items-center justify-end gap-2 pt-2 border-t border-line">
                <button
                  type="button"
                  onClick={() => setConfiguringPack(null)}
                  className="px-3 py-1.5 text-xs text-muted hover:text-ink"
                >
                  Cancel
                </button>
                <button
                  type="submit"
                  disabled={savingConfig}
                  className="flex items-center gap-1.5 px-4 py-1.5 rounded-xl bg-azure hover:bg-azure/85 disabled:opacity-40 text-white text-xs font-bold transition shadow-sm"
                >
                  {savingConfig && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
                  {savingConfig ? 'Verifying & Saving…' : 'Test & Save'}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}
    </div>
  );
}

