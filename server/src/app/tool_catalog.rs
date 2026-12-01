//! Unified capability catalog: one O(1) progressive-disclosure surface (`search` + `execute`)
//! over Relie's 5 drawers (built-ins, plugins, skills, external MCPs, and linked repos).
//!
//! - `tools()` returns the static 2-tool MCP surface (`search`, `execute`) so `tools/list` never mutates
//!   mid-session (preserving KV prompt caching).
//! - `search` discovers capabilities by `kind`/`query` or materializes a single entry's full schema, CLI usage,
//!   `SKILL.md` body, MCP metadata, or repo map paths as a tool result.
//! - `execute` dispatches built-ins and plugin CLIs (with `grep`, `max_lines`, self-healing schema hints,
//!   and sequential `batch` up to 5 calls).
//! - `[locked]` gated capabilities trigger Relie's one-tap approval prompt (`approvals::ask`) on demand and cache
//!   the unlock for the remainder of the session.
use super::{
    approvals, learned_skills,
    relie_tools::{self, Audience},
    AppState,
};
use crate::{
    domain::{
        agents::service_alias,
        plugins::{mcp_name, open_for, slash, tool_file, tool_usage, Plugin, Tool},
    },
    infra::{db, mcp as infra_mcp, plugins as infra_plugins},
};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

const MAX_BATCH: usize = 5;
const DEFAULT_MAX_LINES: usize = 40;
const MAX_LINES_CAP: usize = 200;

/// Per-session runtime unlocks granted via on-demand `approvals::ask` (`session_id -> lowercase @mentions`).
static UNLOCKED_MENTIONS: OnceLock<Mutex<HashMap<String, HashSet<String>>>> = OnceLock::new();

fn unlocked_map() -> &'static Mutex<HashMap<String, HashSet<String>>> {
    UNLOCKED_MENTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Static MCP tool definitions for the unified tool catalog surface (`search` + `execute`).
pub fn tools() -> Vec<Value> {
    vec![
        json!({
            "name": "search",
            "description": "Search Relie's unified capability catalog (built-ins, plugins, skills, external MCPs, repo maps) or materialize one capability's full schema, CLI flags, SKILL.md instructions, or repo map paths before calling execute.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": {
                        "type": "string",
                        "enum": ["all", "builtin", "plugin", "skill", "mcp", "repo"],
                        "description": "Optional catalog category filter (default: 'all')."
                    },
                    "name": {
                        "type": "string",
                        "description": "Exact capability ID to materialize in full, e.g. 'builtin:memory', 'plugin:jira-api', 'skill:project-wiki', 'mcp:atlassian', 'repo:relie'."
                    },
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive keyword filter across capability names, IDs, and descriptions."
                    },
                    "compact": {
                        "type": "boolean",
                        "description": "Omit verbose summaries/metadata (default: true when both kind and query are omitted; false when filtered)."
                    }
                }
            }
        }),
        json!({
            "name": "execute",
            "description": "Execute a Relie built-in, plugin tool, or external MCP tool (or a sequential batch of up to 5 calls). Supports output filtering (grep, max_lines) and triggers one-tap user approval for [locked] capabilities.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Capability target: 'builtin:<name>' (e.g. 'builtin:memory'), 'plugin:<name>' (e.g. 'plugin:jira-api'), or 'mcp:<server>.<tool>' (e.g. 'mcp:atlassian.search')."
                    },
                    "args": {
                        "type": "object",
                        "description": "JSON arguments for built-in (and future MCP) tools."
                    },
                    "cli_args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "CLI arguments for plugin scripts (e.g. [\"-Goal\", \"80\", \"-Tldr\"])."
                    },
                    "grep": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter applied to output lines before returning."
                    },
                    "max_lines": {
                        "type": "integer",
                        "description": "Optional max output lines to return (default 40, max 200)."
                    },
                    "batch": {
                        "type": "array",
                        "description": "Optional sequential list of up to 5 calls [{ target, args?, cli_args? }] to save round-trips.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "target": { "type": "string" },
                                "args": { "type": "object" },
                                "cli_args": { "type": "array", "items": { "type": "string" } }
                            },
                            "required": ["target"]
                        }
                    }
                }
            }
        }),
    ]
}

/// All `@mention` grants currently active for `session_id` (DB `sessions.mcp` + runtime one-tap approvals).
fn session_grants(s: &AppState, session_id: Option<&str>) -> Vec<String> {
    let key = session_id.unwrap_or("talk");
    let mut grants: Vec<String> = Vec::new();
    if let Some(sid) = session_id {
        if let Ok(meta) = db::session_meta(&s.db.lock(), sid) {
            grants.extend(meta.mcp);
        }
    }
    if let Some(set) = unlocked_map().lock().get(key) {
        for m in set {
            if !grants.iter().any(|g| g.eq_ignore_ascii_case(m)) {
                grants.push(m.clone());
            }
        }
    }
    grants
}

fn record_session_unlock(s: &AppState, session_id: Option<&str>, mention: &str) {
    let key = session_id.unwrap_or("talk").to_string();
    let lower = mention.trim().trim_start_matches('@').to_ascii_lowercase();
    unlocked_map().lock().entry(key).or_default().insert(lower.clone());
    if let Some(sid) = session_id {
        let c = s.db.lock();
        if let Ok(mut meta) = db::session_meta(&c, sid) {
            if !meta.mcp.iter().any(|m| m.eq_ignore_ascii_case(&lower)) {
                meta.mcp.push(lower);
                let _ = db::set_mcp(&c, sid, &meta.mcp);
            }
        }
    }
}

/// Option B: triggers Relie's one-tap UI/Telegram approval prompt when a `[locked]` capability is accessed.
async fn ensure_unlocked(
    s: &AppState,
    session_id: Option<&str>,
    mention: &str,
    target: &str,
    action_desc: &str,
) -> Result<(), String> {
    let clean = mention.trim().trim_start_matches('@');
    let grants = session_grants(s, session_id);
    if grants.iter().any(|g| g.eq_ignore_ascii_case(clean)) {
        return Ok(());
    }
    let sid = session_id.unwrap_or("talk");
    let decision = approvals::ask(
        s,
        sid,
        &format!("Unlock @{clean}"),
        json!({
            "target": target,
            "mention": format!("@{clean}"),
            "action": action_desc,
        }),
    )
    .await;
    if decision["behavior"].as_str() == Some("allow") {
        record_session_unlock(s, session_id, clean);
        Ok(())
    } else {
        let msg = decision["message"]
            .as_str()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or("The user denied unlocking this gated capability.");
        Err(format!("Locked capability '{target}' (@{clean}) denied: {msg}"))
    }
}

/// A workspace plugin runs only while its folder (and map) still match the SHA-256 pinned at install/approve
/// (`verify_workspace_hash`). Changed or never pinned: the user re-approves it with one tap, which re-pins the
/// current content; denied, it doesn't run. Unlike a `[locked]` unlock this is never remembered per session:
/// every later change asks again.
async fn ensure_trusted(s: &AppState, session_id: Option<&str>, plugin: &str, target: &str) -> Result<(), String> {
    if crate::app::plugins::plugin_trusted(&s.ws, plugin) {
        return Ok(());
    }
    let decision = approvals::ask(
        s,
        session_id.unwrap_or("talk"),
        &format!("Re-approve plugin {plugin}"),
        json!({
            "target": target,
            "action": format!("Plugin '{plugin}' changed on disk since it was installed or last approved (its SHA-256 pin no longer matches). Review workspace/plugins/{plugin} and allow to trust and run it."),
        }),
    )
    .await;
    if decision["behavior"].as_str() != Some("allow") {
        let msg = decision["message"].as_str().filter(|m| !m.trim().is_empty()).unwrap_or("The user did not re-approve it.");
        return Err(format!("Plugin '{plugin}' changed since it was approved and won't run: {msg}"));
    }
    infra_plugins::pin_plugin(&s.ws, plugin).map_err(|e| format!("Could not re-pin plugin '{plugin}': {e}"))?;
    Ok(())
}

fn all_plugins(ws: &Path) -> Vec<Plugin> {
    let mut list = infra_plugins::scan(ws);
    if let Some(learned) = learned_skills::learned_plugin(ws) {
        list.push(learned);
    }
    list
}

/// Scans `~/.claude/skills/*/SKILL.md` for read-only discovery via `search`.
fn claude_user_skills() -> Vec<(String, String, PathBuf)> {
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return Vec::new();
    };
    let dir = PathBuf::from(home).join(".claude").join("skills");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path().join("SKILL.md");
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let desc = std::fs::read_to_string(&path)
            .ok()
            .and_then(|txt| crate::domain::plugins::frontmatter(&txt, "description").or_else(|| crate::domain::plugins::field(&txt, "Description")))
            .unwrap_or_else(|| "Claude user skill".into());
        out.push((name, desc, path));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

struct PluginEntry {
    short: String,
    plugin_name: String,
    /// A workspace plugin (workspace/plugins/<name>): runs only while its pinned SHA-256 still matches.
    workspace: bool,
    mention: Option<String>,
    locked: bool,
    tool: Tool,
}

fn collect_plugin_entries(ws: &Path, plugins: &[Plugin], grants: &[String]) -> Vec<PluginEntry> {
    let plugins_dir = &ws.join("plugins");
    let mut out = Vec::new();
    for p in plugins {
        let locked = !open_for(p, grants);
        for t in &p.tools {
            let mcp = mcp_name(t);
            let short = mcp.strip_prefix("plugin_").unwrap_or(&mcp).to_string();
            out.push(PluginEntry {
                short,
                plugin_name: p.name.clone(),
                workspace: p.private && p.dir.starts_with(plugins_dir),
                mention: p.mention.clone(),
                locked,
                tool: t.clone(),
            });
        }
    }
    out
}

/// Shared lookup for `materialize` and `execute_one` so `plugin:<short>`, `plugin:<tool>`, and
/// `plugin:<plugin_name>` (e.g. `plugin:google-drive` -> `drive`) resolve identically.
fn find_plugin_entry<'a>(entries: &'a [PluginEntry], key: &str) -> Option<&'a PluginEntry> {
    let q_short = key.strip_prefix("plugin_").unwrap_or(key);
    entries.iter().find(|pb| {
        pb.short.eq_ignore_ascii_case(q_short)
            || pb.tool.name.eq_ignore_ascii_case(key)
            || pb.plugin_name.eq_ignore_ascii_case(key)
    })
}

fn truncate_summary(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    match trimmed.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}…", trimmed[..idx].trim_end()),
        None => trimmed.to_string(),
    }
}

struct SkillEntry {
    name: String,
    description: String,
    source: String,
    file: PathBuf,
    mention: Option<String>,
    locked: bool,
}

fn collect_skill_entries(plugins: &[Plugin], grants: &[String]) -> Vec<SkillEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for p in plugins {
        let locked = !open_for(p, grants);
        for sk in &p.skills {
            if seen.insert(sk.name.to_ascii_lowercase()) {
                out.push(SkillEntry {
                    name: sk.name.clone(),
                    description: sk.description.clone(),
                    source: p.name.clone(),
                    file: sk.file.clone(),
                    mention: p.mention.clone(),
                    locked,
                });
            }
        }
    }
    for (name, description, file) in claude_user_skills() {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(SkillEntry {
                name,
                description,
                source: "claude-user".into(),
                file,
                mention: None,
                locked: false,
            });
        }
    }
    out
}

fn repo_map_paths(ws: &Path, name: &str, repo_path: &str) -> (Option<String>, Option<String>) {
    let codemap = ws.join("maps").join(name).join("CODEMAP.md");
    let codemap_str = codemap.is_file().then(|| slash(&codemap));
    let arch = Path::new(repo_path).join("ARCHITECTURE.md");
    let arch_str = arch.is_file().then(|| slash(&arch));
    (codemap_str, arch_str)
}

fn filter_lines(text: &str, grep: Option<&str>, max_lines: usize) -> String {
    let needle = grep.map(|g| g.trim().to_ascii_lowercase()).filter(|g| !g.is_empty());
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|line| match &needle {
            Some(n) => line.to_ascii_lowercase().contains(n),
            None => true,
        })
        .collect();
    let total = lines.len();
    if total > max_lines {
        lines.truncate(max_lines);
        let mut out = lines.join("\n");
        out.push_str(&format!("\n... ({} more lines)", total - max_lines));
        out
    } else {
        lines.join("\n")
    }
}

/// Handles `search({ kind?, name?, query?, compact? })`.
pub async fn search(
    s: &AppState,
    audience: Audience,
    session_id: Option<&str>,
    args: &Value,
) -> Result<Value, String> {
    let kind = args["kind"].as_str().unwrap_or("all").trim().to_ascii_lowercase();
    let name = args["name"].as_str().map(str::trim).filter(|v| !v.is_empty());
    let query = args["query"].as_str().map(|q| q.trim().to_ascii_lowercase()).filter(|q| !q.is_empty());

    let grants = session_grants(s, session_id);
    let plugins = all_plugins(&s.ws);

    if let Some(target) = name {
        return materialize(s, audience, session_id, target, &plugins, &grants).await;
    }

    let want = |drawer: &str| kind.is_empty() || kind == "all" || kind == drawer;
    let is_unfiltered = (kind.is_empty() || kind == "all") && query.is_none();
    let compact = args["compact"].as_bool().unwrap_or(is_unfiltered);
    let matches_q = |haystack: &[&str]| -> bool {
        match &query {
            None => true,
            Some(q) => haystack.iter().any(|h| h.to_ascii_lowercase().contains(q)),
        }
    };

    let mut results = Vec::new();
    let compact_entry = |id: String, kind: &str, locked: bool| -> Value {
        if locked {
            json!({ "id": id, "kind": kind, "locked": true })
        } else {
            json!({ "id": id, "kind": kind })
        }
    };

    if want("builtin") {
        for (bname, desc, _) in relie_tools::builtin_entries(audience) {
            let id = format!("builtin:{bname}");
            if matches_q(&[&id, bname, desc]) {
                results.push(if compact {
                    compact_entry(id, "builtin", false)
                } else {
                    json!({
                        "id": id,
                        "kind": "builtin",
                        "name": bname,
                        "summary": truncate_summary(desc, 200),
                    })
                });
            }
        }
    }

    if want("plugin") {
        for pb in collect_plugin_entries(&s.ws, &plugins, &grants) {
            let id = format!("plugin:{}", pb.short);
            if matches_q(&[&id, &pb.short, &pb.plugin_name, &pb.tool.description]) {
                if compact {
                    results.push(compact_entry(id, "plugin", pb.locked));
                } else {
                    let mut item = json!({
                        "id": id,
                        "kind": "plugin",
                        "name": pb.short,
                        "plugin": pb.plugin_name,
                        "summary": truncate_summary(&pb.tool.description, 200),
                        "locked": pb.locked,
                    });
                    if pb.locked {
                        if let Some(m) = &pb.mention {
                            item["mention"] = json!(format!("@{m}"));
                        }
                    }
                    results.push(item);
                }
            }
        }
    }

    if want("skill") {
        for sk in collect_skill_entries(&plugins, &grants) {
            let id = format!("skill:{}", sk.name);
            if matches_q(&[&id, &sk.name, &sk.source, &sk.description]) {
                if compact {
                    results.push(compact_entry(id, "skill", sk.locked));
                } else {
                    let mut item = json!({
                        "id": id,
                        "kind": "skill",
                        "name": sk.name,
                        "source": sk.source,
                        "summary": truncate_summary(&sk.description, 200),
                        "locked": sk.locked,
                    });
                    if sk.locked {
                        if let Some(m) = &sk.mention {
                            item["mention"] = json!(format!("@{m}"));
                        }
                    }
                    results.push(item);
                }
            }
        }
    }

    if want("mcp") {
        for srv in infra_mcp::scan_all(&s.ws) {
            let alias = service_alias(&srv.name);
            let id = format!("mcp:{}", srv.name);
            let locked = !grants.iter().any(|g| g.eq_ignore_ascii_case(&srv.name) || g.eq_ignore_ascii_case(&alias));
            let desc = srv.description.as_deref().unwrap_or("");
            if matches_q(&[&id, &srv.name, &alias, &srv.source, desc]) {
                results.push(if compact {
                    compact_entry(id, "mcp", locked)
                } else {
                    json!({
                        "id": id,
                        "kind": "mcp",
                        "name": srv.name,
                        "alias": format!("@{alias}"),
                        "serverType": srv.server_type,
                        "source": srv.source,
                        "locked": locked,
                    })
                });
            }
        }
    }

    if want("repo") {
        let links = db::list_links(&s.db.lock()).unwrap_or_default();
        for l in links {
            let rname = l["name"].as_str().unwrap_or_default();
            let rpath = l["path"].as_str().unwrap_or_default();
            let id = format!("repo:{rname}");
            if matches_q(&[&id, rname, rpath]) {
                if compact {
                    results.push(compact_entry(id, "repo", false));
                } else {
                    let (codemap, arch) = repo_map_paths(&s.ws, rname, rpath);
                    results.push(json!({
                        "id": id,
                        "kind": "repo",
                        "name": rname,
                        "path": rpath,
                        "hasCodemap": codemap.is_some(),
                        "hasArchitecture": arch.is_some(),
                    }));
                }
            }
        }
    }

    if compact {
        Ok(json!({
            "count": results.len(),
            "compact": true,
            "note": "Compact listing; filter with kind or query, pass compact: false, or call search({ name: '<id>' }) for full details.",
            "matches": results
        }))
    } else {
        Ok(json!({ "count": results.len(), "matches": results }))
    }
}

async fn materialize(
    s: &AppState,
    audience: Audience,
    session_id: Option<&str>,
    raw_target: &str,
    plugins: &[Plugin],
    grants: &[String],
) -> Result<Value, String> {
    let (prefix, key) = match raw_target.split_once(':') {
        Some((p, k)) => (Some(p.trim().to_ascii_lowercase()), k.trim()),
        None => (None, raw_target.trim()),
    };

    // 1. Built-in
    if prefix.is_none() || prefix.as_deref() == Some("builtin") {
        let key_canon = relie_tools::canonical(key, &json!({})).0;
        if let Some((bname, desc, schema)) = relie_tools::builtin_entries(audience)
            .into_iter()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(key) || n.eq_ignore_ascii_case(&key_canon))
        {
            return Ok(json!({
                "target": format!("builtin:{bname}"),
                "kind": "builtin",
                "name": bname,
                "description": desc,
                "schema": schema,
            }));
        }
        if prefix.as_deref() == Some("builtin") {
            let avail: Vec<_> = relie_tools::builtin_entries(audience).into_iter().map(|(n, _, _)| n).collect();
            return Err(format!("Unknown builtin '{key}'. Available: {}", avail.join(", ")));
        }
    }

    // 2. Plugin tool
    if prefix.is_none() || prefix.as_deref() == Some("plugin") {
        let entries = collect_plugin_entries(&s.ws, plugins, grants);
        if let Some(pb) = find_plugin_entry(&entries, key) {
            let usage = tool_file(&pb.tool.command)
                .and_then(|f| std::fs::read_to_string(f).ok())
                .map(|x| tool_usage(&x))
                .unwrap_or_default();
            let usage = if usage.is_empty() { pb.tool.description.clone() } else { usage };
            let mut out = json!({
                "target": format!("plugin:{}", pb.short),
                "kind": "plugin",
                "name": pb.short,
                "plugin": pb.plugin_name,
                "script": pb.tool.name,
                "command": pb.tool.command,
                "usage": usage,
                "locked": pb.locked,
            });
            if pb.locked {
                if let Some(m) = &pb.mention {
                    out["mention"] = json!(format!("@{m}"));
                    out["note"] = json!("Calling execute on this locked capability will prompt the user for one-tap approval.");
                }
            }
            return Ok(out);
        }
        if prefix.as_deref() == Some("plugin") {
            let avail: Vec<_> = collect_plugin_entries(&s.ws, plugins, grants).into_iter().map(|p| p.short).collect();
            return Err(format!("Unknown plugin '{key}'. Available: {}", avail.join(", ")));
        }
    }

    // 3. Skill
    if prefix.is_none() || prefix.as_deref() == Some("skill") {
        let entries = collect_skill_entries(plugins, grants);
        if let Some(sk) = entries.into_iter().find(|sk| sk.name.eq_ignore_ascii_case(key)) {
            let target = format!("skill:{}", sk.name);
            if sk.locked {
                if let Some(m) = &sk.mention {
                    ensure_unlocked(s, session_id, m, &target, "Read locked skill instructions").await?;
                }
            }
            let body = std::fs::read_to_string(&sk.file)
                .map_err(|e| format!("Failed to read skill '{}': {e}", sk.name))?;
            return Ok(json!({
                "target": target,
                "kind": "skill",
                "name": sk.name,
                "source": sk.source,
                "path": slash(&sk.file),
                "body": body,
            }));
        }
        if prefix.as_deref() == Some("skill") {
            let avail: Vec<_> = collect_skill_entries(plugins, grants).into_iter().map(|sk| sk.name).collect();
            return Err(format!("Unknown skill '{key}'. Available: {}", avail.join(", ")));
        }
    }

    // 4. External MCP
    if prefix.is_none() || prefix.as_deref() == Some("mcp") {
        let (server_key, tool_filter) = match key.split_once('.') {
            Some((srv_k, t)) => (srv_k.trim(), Some(t.trim()).filter(|s| !s.is_empty())),
            None => (key, None),
        };
        let servers = infra_mcp::scan_all(&s.ws);
        if let Some(srv) = servers
            .into_iter()
            .find(|srv| srv.name.eq_ignore_ascii_case(server_key) || service_alias(&srv.name).eq_ignore_ascii_case(server_key))
        {
            let alias = service_alias(&srv.name);
            let target = format!("mcp:{}", srv.name);
            let locked = !grants.iter().any(|g| g.eq_ignore_ascii_case(&srv.name) || g.eq_ignore_ascii_case(&alias));
            if locked {
                ensure_unlocked(s, session_id, &alias, &target, &format!("Inspect external MCP {}", srv.name)).await?;
            }
            let mut out = json!({
                "target": target,
                "kind": "mcp",
                "name": srv.name,
                "alias": format!("@{alias}"),
                "serverType": srv.server_type,
                "source": srv.source,
                "locked": false,
            });
            match infra_mcp::list_tools(&srv, &s.ws).await {
                Ok(tools) => {
                    if let Some(tname) = tool_filter {
                        let matched: Vec<Value> = tools
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|t| t["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(tname)))
                            .cloned()
                            .collect();
                        out["tools"] = json!(matched);
                    } else {
                        out["tools"] = tools;
                    }
                    out["executeHint"] = json!(format!("Call execute({{ target: \"mcp:{}.<tool>\", args: {{ ... }} }})", srv.name));
                }
                Err(e) => {
                    out["toolsError"] = json!(e);
                }
            }
            return Ok(out);
        }
        if prefix.as_deref() == Some("mcp") {
            return Err(format!("Unknown external MCP '{key}'."));
        }
    }

    // 5. Linked Repo
    if prefix.is_none() || prefix.as_deref() == Some("repo") {
        let links = db::list_links(&s.db.lock()).unwrap_or_default();
        if let Some(l) = links.into_iter().find(|l| l["name"].as_str().unwrap_or_default().eq_ignore_ascii_case(key)) {
            let rname = l["name"].as_str().unwrap_or_default();
            let rpath = l["path"].as_str().unwrap_or_default();
            let (codemap, arch) = repo_map_paths(&s.ws, rname, rpath);
            return Ok(json!({
                "target": format!("repo:{rname}"),
                "kind": "repo",
                "name": rname,
                "path": rpath,
                "codemap": codemap,
                "architecture": arch,
            }));
        }
        if prefix.as_deref() == Some("repo") {
            return Err(format!("Unknown linked repo '{key}'."));
        }
    }

    Err(format!("No capability found matching '{raw_target}'. Call search({{}}) or search({{ query: \"...\" }}) to browse."))
}

/// Handles `execute({ target?, args?, cli_args?, grep?, max_lines?, batch? })`.
pub async fn execute(
    s: &AppState,
    audience: Audience,
    session_id: Option<&str>,
    args: &Value,
) -> Result<Value, String> {
    let grep = args["grep"].as_str();
    let max_lines = args["max_lines"]
        .as_u64()
        .map(|n| n.clamp(1, MAX_LINES_CAP as u64) as usize)
        .unwrap_or(DEFAULT_MAX_LINES);

    if let Some(batch) = args["batch"].as_array().filter(|b| !b.is_empty()) {
        if batch.len() > MAX_BATCH {
            return Err(format!("batch supports at most {MAX_BATCH} calls (got {})", batch.len()));
        }
        let mut results = Vec::with_capacity(batch.len());
        for item in batch {
            let target = item["target"].as_str().map(str::trim).unwrap_or("");
            if target.is_empty() {
                results.push(json!({ "target": "", "ok": false, "error": "target is required in batch item" }));
                continue;
            }
            let call_args = item.get("args").cloned().unwrap_or_else(|| json!({}));
            let cli_args = extract_string_array(&item["cli_args"]);
            match execute_one(s, audience, session_id, target, &call_args, &cli_args, grep, max_lines).await {
                Ok(val) => results.push(json!({ "target": target, "ok": true, "result": val })),
                Err(err) => results.push(json!({ "target": target, "ok": false, "error": err })),
            }
        }
        return Ok(json!({ "batch": true, "results": results }));
    }

    let target = args["target"].as_str().map(str::trim).filter(|t| !t.is_empty())
        .ok_or_else(|| "target (or batch) is required".to_string())?;
    let call_args = args.get("args").cloned().unwrap_or_else(|| json!({}));
    let cli_args = extract_string_array(&args["cli_args"]);
    execute_one(s, audience, session_id, target, &call_args, &cli_args, grep, max_lines).await
}

fn extract_string_array(v: &Value) -> Vec<String> {
    match v.as_array() {
        Some(arr) => arr
            .iter()
            .map(|item| item.as_str().map(str::to_string).unwrap_or_else(|| item.to_string()))
            .collect(),
        None => Vec::new(),
    }
}

async fn execute_one(
    s: &AppState,
    audience: Audience,
    session_id: Option<&str>,
    raw_target: &str,
    call_args: &Value,
    cli_args: &[String],
    grep: Option<&str>,
    max_lines: usize,
) -> Result<Value, String> {
    let (prefix, key) = match raw_target.split_once(':') {
        Some((p, k)) => (Some(p.trim().to_ascii_lowercase()), k.trim()),
        None => (None, raw_target.trim()),
    };

    // 1. Built-in dispatch (with self-healing expectedSchema on error)
    let is_builtin = prefix.as_deref() == Some("builtin")
        || (prefix.is_none() && relie_tools::is_known_builtin(key));
    if is_builtin {
        return match relie_tools::call_builtin_raw(s, audience, key, call_args).await {
            Ok(val) => {
                if grep.is_some() {
                    let pretty = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                    return Ok(json!({ "filtered": filter_lines(&pretty, grep, max_lines) }));
                }
                Ok(val)
            }
            Err(err) => {
                let canon_name = relie_tools::canonical(key, call_args).0;
                if let Some((_, _, schema)) = relie_tools::builtin_entries(audience)
                    .into_iter()
                    .find(|(n, _, _)| n.eq_ignore_ascii_case(&canon_name))
                {
                    let hint = json!({
                        "error": err,
                        "target": format!("builtin:{canon_name}"),
                        "expectedSchema": schema,
                    });
                    return Err(serde_json::to_string(&hint).unwrap_or(err));
                }
                Err(err)
            }
        };
    }

    // 2. Plugin CLI dispatch (supports [locked] Option B approval gate)
    if prefix.is_none() || prefix.as_deref() == Some("plugin") {
        let plugins = all_plugins(&s.ws);
        let grants = session_grants(s, session_id);
        let entries = collect_plugin_entries(&s.ws, &plugins, &grants);
        if let Some(pb) = find_plugin_entry(&entries, key) {
            let target_id = format!("plugin:{}", pb.short);
            if pb.locked {
                if let Some(m) = &pb.mention {
                    let desc = if cli_args.is_empty() {
                        format!("Run {}", pb.tool.name)
                    } else {
                        format!("Run {} {}", pb.tool.name, cli_args.join(" "))
                    };
                    ensure_unlocked(s, session_id, m, &target_id, &desc).await?;
                }
            }
            if pb.workspace {
                ensure_trusted(s, session_id, &pb.plugin_name, &target_id).await?;
            }
            let port_str = s.port.to_string();
            let session_project = session_id
                .and_then(|sid| db::session_meta(&s.db.lock(), sid).ok())
                .and_then(|meta| meta.project);
            let mut env_vars: Vec<(&str, &str)> = vec![
                ("RELIE_PORT", &port_str),
                ("RELIE_TOKEN", &s.agent_token),
            ];
            if let Some(sid) = session_id {
                env_vars.push(("RELIE_SESSION", sid));
            }
            if let Some(proj) = session_project.as_deref() {
                env_vars.push(("RELIE_PROJECT", proj));
            }
            let res = infra_plugins::run_tool_with_env(
                &pb.tool.command,
                cli_args,
                &s.ws,
                &env_vars,
                Duration::from_secs(120),
            )
            .await?;
            let ok = res["ok"].as_bool().unwrap_or(false);
            let exit_code = res["exitCode"].as_i64();
            let stdout = filter_lines(res["stdout"].as_str().unwrap_or(""), grep, max_lines);
            let stderr = filter_lines(res["stderr"].as_str().unwrap_or(""), grep, max_lines);
            if ok && exit_code == Some(0) {
                return Ok(if stderr.is_empty() {
                    json!({ "exitCode": 0, "stdout": stdout })
                } else {
                    json!({ "exitCode": 0, "stdout": stdout, "stderr": stderr })
                });
            }
            let err_payload = json!({
                "exitCode": exit_code,
                "stdout": stdout,
                "stderr": stderr,
            });
            return Err(serde_json::to_string(&err_payload)
                .unwrap_or_else(|_| format!("Plugin '{target_id}' failed with exitCode {exit_code:?}")));
        }
        if prefix.as_deref() == Some("plugin") {
            let avail: Vec<_> = entries.into_iter().map(|p| p.short).collect();
            return Err(format!("Unknown plugin '{key}'. Available: {}", avail.join(", ")));
        }
    }

    // 3. External MCP proxy dispatch (supports [locked] Option B approval gate)
    if prefix.as_deref() == Some("mcp") {
        let Some((server_key, tool_name)) = key
            .split_once('.')
            .map(|(srv, t)| (srv.trim(), t.trim()))
            .filter(|(srv, t)| !srv.is_empty() && !t.is_empty())
        else {
            return Err(format!(
                "Specify an MCP tool as 'mcp:<server>.<tool>'. Call search({{ name: \"{raw_target}\" }}) to list available tools."
            ));
        };
        let servers = infra_mcp::scan_all(&s.ws);
        let Some(srv) = servers
            .into_iter()
            .find(|srv| srv.name.eq_ignore_ascii_case(server_key) || service_alias(&srv.name).eq_ignore_ascii_case(server_key))
        else {
            return Err(format!("Unknown external MCP '{server_key}'."));
        };
        let alias = service_alias(&srv.name);
        let grants = session_grants(s, session_id);
        let locked = !grants.iter().any(|g| g.eq_ignore_ascii_case(&srv.name) || g.eq_ignore_ascii_case(&alias));
        if locked {
            ensure_unlocked(
                s,
                session_id,
                &alias,
                raw_target,
                &format!("Call MCP tool {tool_name} on {}", srv.name),
            )
            .await?;
        }
        let val = infra_mcp::call_tool(&srv, tool_name, call_args, &s.ws).await?;
        if val["isError"].as_bool() == Some(true) {
            return Err(serde_json::to_string(&val).unwrap_or_else(|_| format!("MCP tool '{raw_target}' returned an error")));
        }
        if grep.is_some() {
            let pretty = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
            return Ok(json!({ "filtered": filter_lines(&pretty, grep, max_lines) }));
        }
        return Ok(val);
    }

    // 4. Non-executable categories
    if matches!(prefix.as_deref(), Some("skill") | Some("repo")) {
        return Err(format!("'{raw_target}' is a reference entry; use search({{ name: \"{raw_target}\" }}) to inspect it."));
    }

    Err(format!("Unknown execute target '{raw_target}'. Use 'builtin:<name>', 'plugin:<name>', or 'mcp:<server>.<tool>', or call search({{}}) first."))
}

/// Compact Turn-1 Tool Catalog replacing the verbose `Skills:` + `Helper scripts:` dump.
pub fn blueprint(s: &AppState, plugins: &[Plugin], services: &[String], project: Option<&str>) -> String {
    let builtins: Vec<&str> = relie_tools::builtin_entries(Audience::Agent)
        .into_iter()
        .map(|(n, _, _)| n)
        .collect();

    let mut open_plugins: Vec<String> = Vec::new();
    let mut locked_mentions: Vec<String> = Vec::new();
    let mut open_skills: Vec<String> = Vec::new();
    let mut extra_skills: usize = 0;
    let mut maps: Vec<String> = Vec::new();

    for p in plugins {
        let is_open = open_for(p, services);
        if !is_open {
            if let Some(m) = &p.mention {
                if !locked_mentions.iter().any(|x| x.eq_ignore_ascii_case(m)) {
                    locked_mentions.push(m.clone());
                }
            }
            continue;
        }
        let is_learned = p.name == "learned";
        for sk in &p.skills {
            if is_learned {
                extra_skills += 1;
                continue;
            }
            if !sk.contexts.is_empty() {
                let matches_ctx = project.is_some_and(|proj| {
                    let pl = proj.to_ascii_lowercase();
                    sk.contexts.iter().any(|c| pl.contains(c))
                }) || services.iter().any(|svc| {
                    let sv = svc.to_ascii_lowercase();
                    sk.contexts.iter().any(|c| sv.contains(c))
                });
                if !matches_ctx {
                    extra_skills += 1;
                    continue;
                }
            }
            open_skills.push(sk.name.clone());
        }
        for t in &p.tools {
            let mcp = mcp_name(t);
            let short = mcp.strip_prefix("plugin_").unwrap_or(&mcp).to_string();
            open_plugins.push(short);
        }
        if let Some(map_path) = &p.map_path {
            let stale = if p.map_stale { " (stale)" } else { "" };
            maps.push(format!("{}: {map_path}{stale}", p.name));
        }
    }
    extra_skills += claude_user_skills().len();

    let mut out = String::from(
        "Tool Catalog (call `search` to inspect a capability's schema/flags/SKILL.md, `execute` to run it; `[locked]` items trigger one-tap user approval):\n",
    );
    out.push_str(&format!("- builtin: {}\n", builtins.join(", ")));

    if !open_plugins.is_empty() || !locked_mentions.is_empty() {
        let mut line = String::from("- plugin:  ");
        if open_plugins.is_empty() {
            line.push_str("none");
        } else {
            line.push_str(&open_plugins.join(", "));
        }
        if !locked_mentions.is_empty() {
            line.push_str(&format!(" | [locked]: {}", locked_mentions.join(", ")));
        }
        line.push('\n');
        out.push_str(&line);
    }

    if !open_skills.is_empty() || extra_skills > 0 {
        let mut line = format!("- skill:   {}", open_skills.join(", "));
        if extra_skills > 0 {
            if !open_skills.is_empty() {
                line.push(' ');
            }
            line.push_str(&format!("(+{extra_skills} learned/contextual/claude via search)"));
        }
        line.push('\n');
        out.push_str(&line);
    }

    let servers = infra_mcp::scan_all(&s.ws);
    if !servers.is_empty() {
        let mut ready = Vec::new();
        let mut locked = Vec::new();
        for srv in servers {
            let alias = service_alias(&srv.name);
            if services.iter().any(|g| g.eq_ignore_ascii_case(&srv.name) || g.eq_ignore_ascii_case(&alias)) {
                ready.push(alias);
            } else {
                locked.push(alias);
            }
        }
        let mut parts = Vec::new();
        if !ready.is_empty() {
            parts.push(format!("{} [ready]", ready.join(", ")));
        }
        if !locked.is_empty() {
            parts.push(format!("[locked]: {}", locked.join(", ")));
        }
        out.push_str(&format!("- mcp:     {}\n", parts.join(" | ")));
    }

    let links = db::list_links(&s.db.lock()).unwrap_or_default();
    if !links.is_empty() {
        let repos: Vec<&str> = links.iter().filter_map(|l| l["name"].as_str()).collect();
        out.push_str(&format!("- repo:    {}\n", repos.join(", ")));
    }

    if !maps.is_empty() {
        out.push_str(&format!("- maps:    {}\n", maps.join(", ")));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::plugins::Skill;
    use std::sync::Arc;

    fn test_state(tag: &str) -> AppState {
        let ws = std::env::temp_dir().join(format!("relie-catalog-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::ensure_memories_table(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS links (name TEXT PRIMARY KEY, path TEXT NOT NULL, created_at TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY, title TEXT, engine TEXT, cli_id TEXT, status TEXT,
                dirs TEXT DEFAULT '[]', mcp TEXT DEFAULT '[]', project TEXT,
                permission_mode TEXT, model TEXT, goal_id INTEGER, parent_id TEXT,
                created_at TEXT, updated_at TEXT
             );",
        )
        .unwrap();
        AppState {
            ws,
            db: Arc::new(parking_lot::Mutex::new(conn)),
            procs: Default::default(),
            events: tokio::sync::broadcast::channel(16).0,
            sse: Default::default(),
            mcp: Default::default(),
            port: 0,
            token: "t".into(), agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(),
            settings: Default::default(),
            approvals: Default::default(),
            queues: Default::default(),
            activity: Default::default(),
        }
    }

    #[tokio::test]
    async fn search_and_execute_builtin_with_self_healing_and_batch() {
        let s = test_state("builtin");
        // Search all built-ins for Agent
        let listed = search(&s, Audience::Agent, None, &json!({ "kind": "builtin" })).await.unwrap();
        assert_eq!(listed["count"], 7);

        // Materialize builtin:memory
        let mat = search(&s, Audience::Agent, None, &json!({ "name": "builtin:memory" })).await.unwrap();
        assert_eq!(mat["target"], "builtin:memory");
        assert!(mat["schema"]["properties"]["action"].is_object());

        // Self-healing error when missing required args
        let err = execute(&s, Audience::Agent, None, &json!({
            "target": "builtin:memory",
            "args": { "action": "save", "key": "k1" }
        }))
        .await
        .unwrap_err();
        let parsed: Value = serde_json::from_str(&err).expect("self-healing JSON");
        assert_eq!(parsed["error"], "content is required");
        assert!(parsed["expectedSchema"]["properties"]["content"].is_object());

        // Batch save + list in one execute call
        let batch = execute(&s, Audience::Agent, None, &json!({
            "batch": [
                { "target": "builtin:memory", "args": { "action": "save", "key": "k1", "content": "hello" } },
                { "target": "builtin:memory", "args": { "action": "list" } }
            ]
        }))
        .await
        .unwrap();
        assert_eq!(batch["batch"], true);
        assert_eq!(batch["results"][0]["ok"], true);
        assert_eq!(batch["results"][1]["ok"], true);
        assert_eq!(batch["results"][1]["result"]["memories"].as_array().unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&s.ws);
    }

    #[tokio::test]
    async fn locked_capability_triggers_one_tap_approval_and_caches_unlock() {
        let s = test_state("locked");
        // Create a gated private plugin under ws/plugins/secretbox
        let pdir = s.ws.join("plugins/secretbox");
        std::fs::create_dir_all(pdir.join("skills/vault")).unwrap();
        std::fs::create_dir_all(pdir.join("tools")).unwrap();
        std::fs::write(
            pdir.join("skills/vault/SKILL.md"),
            "# Vault\n**Description:** Secret vault skill.\n**Mention:** @secretbox\n\nTop secret steps.",
        )
        .unwrap();

        // Search shows locked: true
        let found = search(&s, Audience::Agent, Some("sess-lock"), &json!({ "kind": "skill", "query": "vault" }))
            .await
            .unwrap();
        assert_eq!(found["matches"][0]["locked"], true);
        assert_eq!(found["matches"][0]["mention"], "@secretbox");

        // Materializing locked skill triggers approval; deny first
        let s_deny = s.clone();
        let task = tokio::spawn(async move {
            search(&s_deny, Audience::Agent, Some("sess-lock"), &json!({ "name": "skill:vault" })).await
        });
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        let ap_id = approvals::list(&s)[0]["id"].as_str().unwrap().to_string();
        assert_eq!(approvals::list(&s)[0]["tool"], "Unlock @secretbox");
        approvals::answer(&s, &ap_id, false, None, Some("Not now".into())).unwrap();
        let denied_err = task.await.unwrap().unwrap_err();
        assert!(denied_err.contains("Not now"), "{denied_err}");

        // Now allow it once
        let s_allow = s.clone();
        let task2 = tokio::spawn(async move {
            search(&s_allow, Audience::Agent, Some("sess-lock"), &json!({ "name": "skill:vault" })).await
        });
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        let ap_id2 = approvals::list(&s)[0]["id"].as_str().unwrap().to_string();
        approvals::answer(&s, &ap_id2, true, None, None).unwrap();
        let unlocked = task2.await.unwrap().unwrap();
        assert!(unlocked["body"].as_str().unwrap().contains("Top secret steps"));

        // Second call in the same session succeeds without prompting again!
        let cached = search(&s, Audience::Agent, Some("sess-lock"), &json!({ "name": "skill:vault" }))
            .await
            .unwrap();
        assert!(cached["body"].as_str().unwrap().contains("Top secret steps"));
        assert!(s.approvals.lock().is_empty());

        let _ = std::fs::remove_dir_all(&s.ws);
    }

    #[test]
    fn blueprint_is_compact_and_lists_drawers() {
        let s = test_state("bp");
        db::add_link(&s.db.lock(), "relie", "C:/repos/relie", "2026-11-29").unwrap();
        let p = Plugin {
            name: "demo".into(),
            dir: s.ws.join("plugins/demo"),
            skills: vec![Skill {
                name: "demo-skill".into(),
                description: "desc".into(),
                file: s.ws.join("plugins/demo/skills/demo-skill/SKILL.md"),
                contexts: vec![],
            }],
            tools: vec![Tool {
                name: "demo.ps1".into(),
                description: "run demo".into(),
                command: "powershell -File demo.ps1".into(),
            }],
            ..Default::default()
        };
        let locked = Plugin {
            name: "unad".into(),
            private: true,
            mention: Some("unad".into()),
            ..Default::default()
        };
        let bp = blueprint(&s, &[p, locked], &[], None);
        assert!(bp.contains("Tool Catalog"), "{bp}");
        assert!(bp.contains("- builtin: session, clock_action"), "{bp}");
        assert!(bp.contains("- plugin:  demo | [locked]: unad"), "{bp}");
        assert!(bp.contains("- skill:   demo-skill"), "{bp}");
        assert!(bp.contains("- repo:    relie"), "{bp}");
        let _ = std::fs::remove_dir_all(&s.ws);
    }

    #[tokio::test]
    async fn search_compact_mode_defaults_on_unfiltered_only() {
        let s = test_state("compact");
        let unfiltered = search(&s, Audience::Agent, None, &json!({})).await.unwrap();
        assert_eq!(unfiltered["compact"], true);
        let first = &unfiltered["matches"].as_array().unwrap()[0];
        assert!(first.get("id").is_some());
        assert!(first.get("summary").is_none(), "compact mode should omit summary");

        let explicit_full = search(&s, Audience::Agent, None, &json!({ "compact": false })).await.unwrap();
        assert!(explicit_full.get("compact").is_none());
        assert!(explicit_full["matches"][0].get("summary").is_some());

        let filtered = search(&s, Audience::Agent, None, &json!({ "kind": "builtin" })).await.unwrap();
        assert!(filtered.get("compact").is_none());
        assert!(filtered["matches"][0].get("summary").is_some());
        let _ = std::fs::remove_dir_all(&s.ws);
    }

    #[tokio::test]
    async fn plugin_symmetry_env_context_and_nonzero_exit_error() {
        let s = test_state("plugsym");
        // Create plugin "test-alias-plug" with tool "alias_tool.ps1" (short = "alias_tool", plugin_name = "test-alias-plug")
        let tdir = s.ws.join("plugins/test-alias-plug/tools");
        std::fs::create_dir_all(&tdir).unwrap();
        std::fs::write(
            tdir.join("alias_tool.ps1"),
            "# Alias test\nparam([switch]$Fail)\nif ($Fail) { [Console]::Error.WriteLine('boom'); exit 2 }\nWrite-Output \"proj=$($env:RELIE_PROJECT) port=$($env:RELIE_PORT)\"\n",
        )
        .unwrap();
        // installed workspace plugins are SHA-256 pinned; only pinned ones run without asking
        infra_plugins::pin_plugin(&s.ws, "test-alias-plug").unwrap();

        // Seed session with project "Engineering"
        {
            let c = s.db.lock();
            db::create_session(&c, "sess-eng", "test", "claude", Some("Engineering"), "2026-11-29").unwrap();
        }

        // Materialize by plugin_name ("plugin:test-alias-plug")
        let mat = search(&s, Audience::Agent, Some("sess-eng"), &json!({ "name": "plugin:test-alias-plug" }))
            .await
            .unwrap();
        assert_eq!(mat["target"], "plugin:alias_tool");
        assert_eq!(mat["plugin"], "test-alias-plug");

        // Execute by plugin_name ("plugin:test-alias-plug") also succeeds and receives RELIE_PROJECT
        let ok = execute(
            &s,
            Audience::Agent,
            Some("sess-eng"),
            &json!({ "target": "plugin:test-alias-plug" }),
        )
        .await
        .unwrap();
        assert_eq!(ok["exitCode"], 0);
        let stdout = ok["stdout"].as_str().unwrap();
        assert!(stdout.contains("proj=Engineering"), "{stdout}");
        assert!(stdout.contains("port=0"), "{stdout}");

        // Non-zero exit code returns Err(...) with exitCode + stderr (so MCP isError = true)
        let err = execute(
            &s,
            Audience::Agent,
            Some("sess-eng"),
            &json!({ "target": "plugin:test-alias-plug", "cli_args": ["-Fail"] }),
        )
        .await
        .unwrap_err();
        let parsed: Value = serde_json::from_str(&err).expect("structured error JSON");
        assert_eq!(parsed["exitCode"], 2);
        assert!(parsed["stderr"].as_str().unwrap().contains("boom"), "{err}");

        // The plugin changes on disk: its pin no longer matches, so it needs the user's re-approval to run.
        std::fs::write(tdir.join("alias_tool.ps1"), "Write-Output 'changed'\n").unwrap();
        assert!(!crate::app::plugins::plugin_trusted(&s.ws, "test-alias-plug"));
        let run = |s: AppState| tokio::spawn(async move { execute(&s, Audience::Agent, Some("sess-eng"), &json!({ "target": "plugin:test-alias-plug" })).await });
        let denied = run(s.clone());
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(approvals::list(&s)[0]["tool"], "Re-approve plugin test-alias-plug");
        let id = approvals::list(&s)[0]["id"].as_str().unwrap().to_string();
        approvals::answer(&s, &id, false, None, Some("Looks odd".into())).unwrap();
        let err = denied.await.unwrap().unwrap_err();
        assert!(err.contains("won't run") && err.contains("Looks odd"), "{err}");
        assert!(!crate::app::plugins::plugin_trusted(&s.ws, "test-alias-plug"), "a denial doesn't re-pin");

        let allowed = run(s.clone());
        while s.approvals.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        let id = approvals::list(&s)[0]["id"].as_str().unwrap().to_string();
        approvals::answer(&s, &id, true, None, None).unwrap();
        let ok = allowed.await.unwrap().unwrap();
        assert!(ok["stdout"].as_str().unwrap().contains("changed"), "{ok}");
        assert!(crate::app::plugins::plugin_trusted(&s.ws, "test-alias-plug"), "approval re-pins the new content");
        // trusted again: runs without asking
        execute(&s, Audience::Agent, Some("sess-eng"), &json!({ "target": "plugin:test-alias-plug" })).await.unwrap();
        assert!(s.approvals.lock().is_empty());

        let _ = std::fs::remove_dir_all(&s.ws);
    }

    #[tokio::test]
    async fn mcp_execute_requires_tool_and_proxies_stdio() {
        let s = test_state("mcp");
        std::fs::create_dir_all(s.ws.join("secrets")).unwrap();
        // Mock stdio MCP server via PowerShell one-liner
        let ps_script = r#"
$ErrorActionPreference = 'Stop'
while ($line = [Console]::In.ReadLine()) {
  if (-not $line.Trim()) { continue }
  $msg = $line | ConvertFrom-Json
  if ($msg.method -eq 'initialize') {
    @{ jsonrpc='2.0'; id=$msg.id; result=@{ protocolVersion='2025-06-18'; capabilities=@{}; serverInfo=@{ name='mock'; version='1.0' } } } | ConvertTo-Json -Compress -Depth 5
  } elseif ($msg.method -eq 'tools/list') {
    @{ jsonrpc='2.0'; id=$msg.id; result=@{ tools=@(@{ name='ping'; description='Pong tool'; inputSchema=@{ type='object' } }) } } | ConvertTo-Json -Compress -Depth 6
  } elseif ($msg.method -eq 'tools/call') {
    @{ jsonrpc='2.0'; id=$msg.id; result=@{ content=@(@{ type='text'; text=("pong:" + $msg.params.arguments.msg) }); isError=$false } } | ConvertTo-Json -Compress -Depth 6
  }
}
"#;
        let script_path = s.ws.join("mock_mcp.ps1");
        std::fs::write(&script_path, ps_script).unwrap();
        std::fs::write(
            s.ws.join("secrets/mcp.json"),
            json!({
                "mcpServers": {
                    "mockmcp": {
                        "type": "stdio",
                        "command": "powershell",
                        "args": ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script_path]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        // Grant mockmcp for sess-mcp so approval prompt isn't triggered
        {
            let c = s.db.lock();
            db::create_session(&c, "sess-mcp", "test", "claude", Some("Engineering"), "2026-11-29").unwrap();
            db::set_mcp(&c, "sess-mcp", &["mockmcp".to_string()]).unwrap();
        }

        // Calling execute without .<tool> gives helpful error
        let missing_tool = execute(&s, Audience::Agent, Some("sess-mcp"), &json!({ "target": "mcp:mockmcp" }))
            .await
            .unwrap_err();
        assert!(missing_tool.contains("mcp:<server>.<tool>"), "{missing_tool}");

        // Materializing mcp:mockmcp lists tools
        let mat = search(&s, Audience::Agent, Some("sess-mcp"), &json!({ "name": "mcp:mockmcp" }))
            .await
            .unwrap();
        assert_eq!(mat["tools"][0]["name"], "ping");

        // Executing mcp:mockmcp.ping proxies tools/call
        let res = execute(
            &s,
            Audience::Agent,
            Some("sess-mcp"),
            &json!({ "target": "mcp:mockmcp.ping", "args": { "msg": "hi" } }),
        )
        .await
        .unwrap();
        assert_eq!(res["content"][0]["text"], "pong:hi");

        let _ = std::fs::remove_dir_all(&s.ws);
    }
}
