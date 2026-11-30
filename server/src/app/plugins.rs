//! Plugins as agents and the Plugins hub see them: which tools a session may run, what its briefing lists,
//! and installing / enabling / disabling plugins.
use super::{emit, AppState, Error, Result};
use crate::domain::plugins::{open_for, slash, Plugin};
use serde_json::{json, Value};
use std::path::Path;

/// Plugin tool commands a session with these @mention grants may run.
pub fn allowed_tools(plugins: &[Plugin], services: &[String]) -> Vec<String> {
    plugins.iter().filter(|p| open_for(p, services)).flat_map(|p| p.tools.iter().map(|t| t.command.clone())).collect()
}

/// Plugin tools on the Relie MCP: exposed through a fixed O(1) meta-tool pair (`plugin_discover` + `plugin_run`)
/// so adding plugins never bloats the Talking Agent's prompt. Direct `plugin_<stem>` calls remain supported in
/// `run_mcp_tool` for saved voice routines.
fn mcp_plugin_tools(ws: &Path) -> Vec<(String, String, crate::domain::plugins::Tool, String)> {
    crate::infra::plugins::scan(ws)
        .into_iter()
        .filter(|p| open_for(p, &[]))
        .flat_map(|p| {
            p.tools.into_iter().map(move |t| {
                let mcp = crate::domain::plugins::mcp_name(&t);
                let short = mcp.strip_prefix("plugin_").unwrap_or(&mcp).to_string();
                (mcp, short, t, p.name.clone())
            })
        })
        .collect()
}

fn find_mcp_tool(ws: &Path, query: &str) -> Option<(String, String, crate::domain::plugins::Tool, String)> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    let q_short = q.strip_prefix("plugin_").unwrap_or(&q);
    mcp_plugin_tools(ws).into_iter().find(|(mcp, short, t, _)| {
        mcp.eq_ignore_ascii_case(&q)
            || short.eq_ignore_ascii_case(q_short)
            || t.name.eq_ignore_ascii_case(&q)
    })
}

/// tools/list entries for `mcp_plugin_tools` (O(1) `plugin_discover` + `plugin_run`).
pub fn mcp_tools(ws: &Path) -> Vec<Value> {
    let tools = mcp_plugin_tools(ws);
    if tools.is_empty() {
        return Vec::new();
    }
    let available: String = tools.iter().map(|(_, short, _, _)| short.as_str()).collect::<Vec<_>>().join(", ");
    vec![
        json!({
            "name": "plugin_discover",
            "description": "List available Relie plugins or inspect one plugin's full usage and flags. Call this before plugin_run when you need exact subcommands or arguments.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Plugin tool name (e.g. 'music', 'jira-api') to get its full usage header. Omit to list all plugins."
                    },
                    "query": {
                        "type": "string",
                        "description": "Optional keyword filter when listing plugins."
                    }
                }
            }
        }),
        json!({
            "name": "plugin_run",
            "description": format!(
                "Run a Relie plugin tool from the workspace root. Available: {available}. \
Use plugin_discover first for exact flags/subcommands, or pass grep/max_lines to filter large outputs."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Plugin tool name (e.g. 'music', 'jira-api', 'brief')."
                    },
                    "args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Command-line arguments after the script name, one per item (e.g. [\"status\"] or [\"issue\", \"-Key\", \"ABC-1\"])."
                    },
                    "grep": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter applied to stdout/stderr lines before returning."
                    },
                    "max_lines": {
                        "type": "integer",
                        "description": "Optional max stdout lines to return (default 40, max 200)."
                    }
                },
                "required": ["name"]
            }
        }),
    ]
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

fn project_tool_output(res: std::result::Result<Value, String>, grep: Option<&str>, max_lines: usize) -> std::result::Result<Value, String> {
    res.map(|v| {
        let exit_code = v["exitCode"].as_i64().unwrap_or(0);
        let stdout = filter_lines(v["stdout"].as_str().unwrap_or(""), grep, max_lines);
        let stderr = filter_lines(v["stderr"].as_str().unwrap_or(""), grep, max_lines);
        if exit_code == 0 && stderr.is_empty() {
            json!({ "exitCode": exit_code, "stdout": stdout })
        } else {
            json!({ "exitCode": exit_code, "stdout": stdout, "stderr": stderr })
        }
    })
}

fn extract_cli_args(args: &Value) -> Vec<String> {
    match args["args"].as_array() {
        Some(a) => a.iter().map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect(),
        None => Vec::new(),
    }
}

/// Runs `plugin_discover`, `plugin_run`, or a direct `plugin_<name>` MCP tool (kept for routine replay).
/// Returns `None` when `name` is not a plugin tool.
pub async fn run_mcp_tool(ws: &Path, name: &str, args: &Value) -> Option<std::result::Result<Value, String>> {
    use crate::domain::plugins::{tool_file, tool_usage};
    if name == "plugin_discover" {
        let target = args["name"].as_str().map(str::trim).filter(|s| !s.is_empty());
        if let Some(target) = target {
            let Some((_, short, t, plugin)) = find_mcp_tool(ws, target) else {
                let avail: String = mcp_plugin_tools(ws).into_iter().map(|(_, s, _, _)| s).collect::<Vec<_>>().join(", ");
                return Some(Err(format!("Unknown plugin '{target}'. Available: {avail}")));
            };
            let usage = tool_file(&t.command).and_then(|f| std::fs::read_to_string(f).ok()).map(|x| tool_usage(&x)).unwrap_or_default();
            let usage = if usage.is_empty() { t.description.clone() } else { usage };
            return Some(Ok(json!({ "name": short, "plugin": plugin, "script": t.name, "usage": usage })));
        }
        let query = args["query"].as_str().map(|q| q.trim().to_ascii_lowercase()).filter(|q| !q.is_empty());
        let list: Vec<Value> = mcp_plugin_tools(ws)
            .into_iter()
            .filter(|(_, short, t, plugin)| match &query {
                Some(q) => {
                    short.to_ascii_lowercase().contains(q)
                        || plugin.to_ascii_lowercase().contains(q)
                        || t.description.to_ascii_lowercase().contains(q)
                }
                None => true,
            })
            .map(|(_, short, t, plugin)| json!({ "name": short, "plugin": plugin, "summary": t.description }))
            .collect();
        return Some(Ok(json!({ "plugins": list })));
    }
    if name == "plugin_run" {
        let target = args["name"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let Some(target) = target else {
            return Some(Err("name is required".into()));
        };
        let Some((_, _, tool, _)) = find_mcp_tool(ws, target) else {
            let avail: String = mcp_plugin_tools(ws).into_iter().map(|(_, s, _, _)| s).collect::<Vec<_>>().join(", ");
            return Some(Err(format!("Unknown plugin '{target}'. Available: {avail}")));
        };
        let cli_args = extract_cli_args(args);
        let grep = args["grep"].as_str();
        let max_lines = args["max_lines"].as_u64().map(|n| n.clamp(1, 200) as usize).unwrap_or(40);
        let res = crate::infra::plugins::run_tool(&tool.command, &cli_args, ws, std::time::Duration::from_secs(120)).await;
        return Some(project_tool_output(res, grep, max_lines));
    }
    let (_, _, tool, _) = mcp_plugin_tools(ws).into_iter().find(|(n, _, _, _)| n == name)?;
    let cli_args = extract_cli_args(args);
    Some(crate::infra::plugins::run_tool(&tool.command, &cli_args, ws, std::time::Duration::from_secs(120)).await)
}

/// Built-in plugins live outside the workspace: agents may read them (skills), not edit them.
pub fn read_dirs(plugins: &[Plugin]) -> Vec<String> {
    let mut dirs: Vec<String> = plugins.iter().filter(|p| !p.private).filter_map(|p| p.dir.parent().map(slash)).collect();
    dirs.dedup();
    dirs
}

/// The skills + tools part of an agent's first-turn briefing. Unmentioned `@mention` plugins are collapsed
/// to a single `Gated` line, and mapped plugins get a 1-line `CODEMAP.md` pointer.
pub fn briefing(plugins: &[Plugin], services: &[String], project: Option<&str>) -> String {
    let mut skills = String::new();
    let mut tools = String::new();
    let mut gated: Vec<String> = Vec::new();
    let mut maps = String::new();
    for p in plugins {
        let is_open = open_for(p, services);
        if !is_open {
            if let Some(m) = &p.mention {
                let tag = format!("@{m}");
                if !gated.iter().any(|g| g == &tag) {
                    gated.push(tag);
                }
            }
            continue;
        }
        // Only list skills if the plugin is open for this session
        for s in &p.skills {
            if !s.contexts.is_empty() {
                let matches_ctx = project.is_some_and(|proj| {
                    let p = proj.to_ascii_lowercase();
                    s.contexts.iter().any(|c| p.contains(c))
                }) || services.iter().any(|svc| {
                    let sv = svc.to_ascii_lowercase();
                    s.contexts.iter().any(|c| sv.contains(c))
                });
                if !matches_ctx {
                    continue;
                }
            }
            skills += &format!("- {} ({}): {}\n", s.name, slash(&s.file), s.description);
        }
        for t in &p.tools {
            tools += &format!("- {}: `{}` {}\n", t.name, t.command, t.description);
        }
        if let Some(map_path) = &p.map_path {
            let stale = if p.map_stale { " (stale)" } else { "" };
            maps += &format!("- {}: {map_path}{stale}\n", p.name);
        }
    }
    if !gated.is_empty() {
        tools += &format!("Gated (require @mention in prompt to unlock): {}\n", gated.join(", "));
    }
    let mut out = format!(
        "Skills (read the matching SKILL.md before acting; it may call a tool by its file name):\n{skills}\
         Helper scripts (optional plugin tools; you may also run git, gh, and other CLI tools directly):\n{tools}"
    );
    if !maps.is_empty() {
        out.push_str(&format!("Plugin maps (read CODEMAP.md before exploring plugin source):\n{maps}"));
    }
    out
}

/// @mentions that open a plugin's tools (e.g. "drive"), for the services list. Active plugins only.
pub fn mentions(s: &AppState) -> Vec<String> {
    let mut m: Vec<String> = crate::infra::plugins::scan(&s.ws).into_iter().filter_map(|p| p.mention).collect();
    m.dedup();
    m
}

/// Every skill a message can ask for with /name: active Relie plugins' first, then Claude's own (personal skills and
/// installed plugins, including ones only the user may call). (skill, plugin name), first name wins.
pub fn invocable_skills(ws: &Path) -> Vec<(crate::domain::plugins::Skill, String)> {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let mut plugins = crate::infra::plugins::scan(ws);
    if let Some(learned) = super::learned_skills::learned_plugin(ws) {
        plugins.push(learned);
    }
    plugins.push(crate::infra::plugins::claude_skills(Path::new(&home)));
    let mut out: Vec<(crate::domain::plugins::Skill, String)> = Vec::new();
    for p in plugins {
        for sk in p.skills {
            if !out.iter().any(|(o, _)| o.name.eq_ignore_ascii_case(&sk.name)) {
                out.push((sk, p.name.clone()));
            }
        }
    }
    out
}

/// GET /skills: what /name can call (chat autocomplete, Plugins hub). `userOnly`: disable-model-invocation, so the
/// agent can't load it by itself; /name in a message still does.
pub fn skills(s: &AppState) -> Value {
    let out: Vec<Value> = invocable_skills(&s.ws)
        .into_iter()
        .map(|(sk, plugin)| {
            let md = std::fs::read_to_string(&sk.file).unwrap_or_default();
            let user_only = crate::domain::plugins::frontmatter(&md, "disable-model-invocation").is_some_and(|v| v == "true");
            json!({ "id": format!("skill-{}", sk.name), "name": sk.name, "description": sk.description, "plugin": plugin,
                    "private": plugin != "claude" && sk.file.starts_with(&s.ws), "userOnly": user_only })
        })
        .collect();
    json!({ "skills": out })
}

/// The skills a message asks for with /name, as text to add to the agent's turn (this message only).
/// Unknown /name tokens (e.g. pasted text, paths, or flags with a leading slash) are skipped.
pub fn skill_note(ws: &Path, msg: &str) -> Result<String> {
    use crate::domain::agents::{skill_body, skill_refs};
    let refs = skill_refs(msg);
    if refs.is_empty() {
        return Ok(String::new());
    }
    let all = invocable_skills(ws);
    let mut sections = String::new();
    for r in refs {
        // "plugin:skill" (Claude Code's form) → the skill's own name
        let name = r.rsplit(':').next().unwrap_or(&r);
        let Some((sk, _)) = all.iter().find(|(sk, _)| sk.name.eq_ignore_ascii_case(name)) else {
            continue;
        };
        let md = std::fs::read_to_string(&sk.file).map_err(|e| Error::Bad(format!("Can't read skill /{name}: {e}")))?;
        let dir = sk.file.parent().map(|d| d.display().to_string()).unwrap_or_default();
        // ponytail: $ARGUMENTS = the whole message; `!command` preprocessing and allowed-tools aren't applied
        let body = skill_body(&md).replace("$ARGUMENTS", msg.trim());
        sections += &format!("\n\n### Skill /{} (folder: {dir})\n{}", sk.name, body.trim());
    }
    if sections.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "\n\nSkills the user invoked for this message with /name: follow each one for this request, even ones marked \
         user-invoked only (the user is the one calling them). Paths in a skill are relative to its folder.{sections}"
    ))
}

/// GET /plugins: all plugins (enabled and disabled) with their skills, tools, and metadata.
pub fn list(s: &AppState) -> Value {
    let plugins = crate::infra::plugins::scan_all(&s.ws);
    // workspace plugins changed on disk since install/approve (or never pinned): the hub flags them for review
    let untrusted: Vec<&str> = plugins.iter().filter(|p| p.private && !plugin_trusted(&s.ws, &p.name)).map(|p| p.name.as_str()).collect();
    json!({ "plugins": plugins, "untrusted": untrusted })
}

/// Enables or disables a plugin.
pub fn set_enabled(s: &AppState, name: &str, enabled: bool) -> Result<Value> {
    let plugin = crate::infra::plugins::set_enabled(&s.ws, name, enabled).map_err(Error::Bad)?;
    emit(s, json!({ "type": "plugins" }));
    Ok(json!({ "plugin": plugin }))
}

/// Inspects a plugin from git or a folder to preview its skills and tools before installing.
pub async fn inspect(_s: &AppState, source: &str, target: &str) -> Result<Value> {
    let plugin = crate::infra::plugins::inspect(source, target).await.map_err(Error::Bad)?;
    Ok(json!({ "plugin": plugin }))
}

/// Installs a plugin from a git repo URL or a local folder.
pub async fn install(s: &AppState, source: &str, target: &str, name: Option<&str>) -> Result<Value> {
    let plugin = match source {
        "git" => crate::infra::plugins::install_git(&s.ws, target, name).await.map_err(Error::Bad)?,
        "folder" => crate::infra::plugins::install_folder(&s.ws, Path::new(target), name).map_err(Error::Bad)?,
        _ => return Err(Error::Bad("Invalid source: must be 'git' or 'folder'".into())),
    };
    emit(s, json!({ "type": "plugins" }));
    Ok(json!({ "plugin": plugin }))
}

/// Deletes a private plugin from the workspace.
pub fn delete(s: &AppState, name: &str) -> Result<Value> {
    crate::infra::plugins::delete_plugin(&s.ws, name).map_err(Error::Bad)?;
    emit(s, json!({ "type": "plugins" }));
    Ok(json!({ "deleted": name }))
}

/// SHA-256 pins for workspace plugins, maps and learned skills (workspace/secrets/trust_hashes.json).
pub use crate::infra::plugins::verify_workspace_hash;
#[allow(unused_imports)] // the app-side entry point for re-trusting a single file (a map, a learned skill)
pub use crate::infra::plugins::approve_workspace_hash;

/// True when a workspace plugin's folder (and its map, if it has one) still match the hashes pinned at install/approve.
pub fn plugin_trusted(ws: &Path, name: &str) -> bool {
    let map = crate::infra::plugins::map_file(ws, name);
    verify_workspace_hash(ws, &ws.join("plugins").join(name)) && (!map.is_file() || verify_workspace_hash(ws, &map))
}

/// Re-pins a private plugin after the user reviewed its changes (only names the scan found as private).
/// ponytail: no HTTP route yet (api/http is being edited by another session); the Plugins hub's "Trust" action calls this.
#[allow(dead_code)]
pub fn approve(s: &AppState, name: &str) -> Result<Value> {
    let plugin = crate::infra::plugins::scan_all(&s.ws).into_iter().find(|p| p.name == name && p.private).ok_or_else(|| Error::NotFound(format!("Plugin '{name}' not found")))?;
    crate::infra::plugins::pin_plugin(&s.ws, &plugin.name).map_err(Error::Bad)?;
    emit(s, json!({ "type": "plugins" }));
    Ok(json!({ "approved": plugin.name }))
}

/// Returns the configuration schema and connection status for a plugin.
pub fn get_config(s: &AppState, name: &str) -> Result<Value> {
    let plugin = crate::infra::plugins::scan_all(&s.ws).into_iter().find(|p| p.name == name).ok_or_else(|| Error::NotFound(format!("Plugin '{name}' not found")))?;
    let cfg = plugin.config.ok_or_else(|| Error::Bad(format!("Plugin '{name}' does not require configuration")))?;
    Ok(serde_json::to_value(&cfg).unwrap_or_default())
}

/// Saves credentials / configuration for a plugin (validating credentials live if supported).
pub async fn save_config(s: &AppState, name: &str, body: &Value) -> Result<Value> {
    let res = crate::infra::plugins::save_plugin_config(&s.ws, name, body).await.map_err(Error::Bad)?;
    emit(s, json!({ "type": "plugins" }));
    Ok(res)
}

/// Disconnects / removes credentials for a plugin.
pub fn delete_config(s: &AppState, name: &str) -> Result<Value> {
    crate::infra::plugins::delete_plugin_config(&s.ws, name).map_err(Error::Bad)?;
    emit(s, json!({ "type": "plugins" }));
    Ok(json!({ "disconnected": name }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::plugins::Tool;

    #[test]
    fn gated_tools_need_their_mention() {
        let tool = |n: &str| Tool { name: n.into(), description: "does it".into(), command: format!("powershell -NoProfile -File C:/p/{n}") };
        let open = Plugin { name: "git".into(), dir: "C:/r/plugins/git".into(), private: false, mention: None, skills: vec![], tools: vec![tool("git.ps1")], ..Default::default() };
        let campus = Plugin { name: "campus".into(), dir: "C:/ws/plugins/campus".into(), private: true, mention: Some("campus".into()), skills: vec![], tools: vec![tool("campus.ps1"), tool("campus-sync.ps1")], ..Default::default() };
        let drive = Plugin { name: "drive".into(), dir: "C:/ws/plugins/drive".into(), private: true, mention: Some("drive".into()), skills: vec![], tools: vec![tool("drive.ps1")], ..Default::default() };
        let plugins = [open, campus, drive];
        assert_eq!(allowed_tools(&plugins, &[]).len(), 1);
        assert_eq!(allowed_tools(&plugins, &["campus".into()]).len(), 3);

        let b = briefing(&plugins, &[], None);
        assert!(b.contains("`powershell -NoProfile -File C:/p/git.ps1`"), "{b}");
        assert!(!b.contains("campus.ps1") && !b.contains("drive.ps1"), "{b}");
        let gated_lines: Vec<&str> = b.lines().filter(|l| l.starts_with("Gated")).collect();
        assert_eq!(gated_lines.len(), 1, "{b}");
        assert!(gated_lines[0].contains("@campus") && gated_lines[0].contains("@drive"), "{b}");

        let b_campus = briefing(&plugins, &["campus".into()], None);
        assert!(b_campus.contains("campus.ps1") && b_campus.contains("campus-sync.ps1"), "{b_campus}");
        let gated_campus: Vec<&str> = b_campus.lines().filter(|l| l.starts_with("Gated")).collect();
        assert_eq!(gated_campus.len(), 1, "{b_campus}");
        assert!(!gated_campus[0].contains("@campus") && gated_campus[0].contains("@drive"), "{b_campus}");

        assert_eq!(read_dirs(&plugins), vec!["C:/r/plugins"]);
    }

    #[test]
    fn briefing_emits_map_pointers_for_mapped_plugins() {
        let fresh = Plugin {
            name: "demo".into(),
            dir: "C:/ws/plugins/demo".into(),
            map_path: Some("maps/plugins/demo/CODEMAP.md".into()),
            map_stale: false,
            ..Default::default()
        };
        let stale = Plugin {
            name: "old".into(),
            dir: "C:/ws/plugins/old".into(),
            map_path: Some("maps/plugins/old/CODEMAP.md".into()),
            map_stale: true,
            ..Default::default()
        };
        let unmapped = Plugin {
            name: "plain".into(),
            dir: "C:/ws/plugins/plain".into(),
            ..Default::default()
        };
        let gated_mapped = Plugin {
            name: "secret".into(),
            dir: "C:/ws/plugins/secret".into(),
            private: true,
            mention: Some("secret".into()),
            map_path: Some("maps/plugins/secret/CODEMAP.md".into()),
            ..Default::default()
        };
        let plugins = [fresh, stale, unmapped, gated_mapped];

        let b = briefing(&plugins, &[], None);
        assert!(b.contains("- demo: maps/plugins/demo/CODEMAP.md\n"), "{b}");
        assert!(b.contains("- old: maps/plugins/old/CODEMAP.md (stale)\n"), "{b}");
        assert!(!b.contains("plain:"), "{b}");
        assert!(!b.contains("maps/plugins/secret/CODEMAP.md"), "{b}");
    }

    #[tokio::test]
    async fn plugin_tools_are_listed_and_run_over_mcp() {
        // the repo's built-in plugins; an empty workspace adds no private ones
        let ws = std::env::temp_dir().join("relie-mcp-plugin-test");
        std::fs::create_dir_all(&ws).unwrap();
        let tools = mcp_tools(&ws);
        let names: Vec<_> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, vec!["plugin_discover", "plugin_run"]);
        assert!(tools[1]["description"].as_str().unwrap().contains("music"));

        let catalog = run_mcp_tool(&ws, "plugin_discover", &json!({})).await.unwrap().unwrap();
        assert!(catalog["plugins"].as_array().unwrap().iter().any(|p| p["name"] == "music"), "{catalog}");

        let music_help = run_mcp_tool(&ws, "plugin_discover", &json!({ "name": "music" })).await.unwrap().unwrap();
        assert!(music_help["usage"].as_str().unwrap().contains("Usage: music.ps1"), "{music_help}");

        assert!(run_mcp_tool(&ws, "plugin_nope", &json!({})).await.is_none());
        assert_eq!(run_mcp_tool(&ws, "plugin_run", &json!({})).await.unwrap().unwrap_err(), "name is required");

        // status only reads (Apple Music may be missing: then ok=false, but the tool still ran and answered JSON)
        let out = run_mcp_tool(&ws, "plugin_run", &json!({ "name": "music", "args": ["status"] })).await.unwrap().unwrap();
        assert!(out["exitCode"].is_number() && out["stdout"].as_str().unwrap().starts_with('{'), "{out}");

        // Legacy direct plugin_<name> call remains supported for saved voice routines
        let legacy = run_mcp_tool(&ws, "plugin_music", &json!({ "args": ["status"] })).await.unwrap().unwrap();
        assert!(legacy["exitCode"].is_number() && legacy["stdout"].as_str().unwrap().starts_with('{'), "{legacy}");

        // Server-side line projection (grep + max_lines)
        let projected = project_tool_output(
            Ok(json!({ "exitCode": 0, "stdout": "alpha\nbeta 1\nbeta 2\nbeta 3\ngamma", "stderr": "" })),
            Some("BETA"),
            2,
        )
        .unwrap();
        assert_eq!(projected["stdout"], "beta 1\nbeta 2\n... (1 more lines)");
        assert!(projected.get("stderr").is_none());
    }

    #[test]
    fn briefing_scopes_domain_skills_by_project() {
        let make_skill = |name: &str, file: &str, contexts: &[&str]| crate::domain::plugins::Skill {
            name: name.into(),
            description: "skill desc".into(),
            file: std::path::PathBuf::from(file),
            contexts: contexts.iter().map(|s| (*s).into()).collect(),
        };
        let p = Plugin {
            name: "mixed".into(),
            dir: "C:/ws/plugins/mixed".into(),
            private: false,
            mention: None,
            skills: vec![
                make_skill("git-helper", "C:/ws/plugins/git/SKILL.md", &[]),
                make_skill("campus-sync", "C:/ws/plugins/campus/SKILL.md", &["campus"]),
                make_skill("apa-format", "C:/home/.claude/skills/campus/apa/SKILL.md", &["campus"]),
                make_skill("stock-screener", "C:/home/.claude/skills/finance/SKILL.md", &["invest", "stock"]),
            ],
            tools: vec![],
            ..Default::default()
        };
        let plugins = [p];

        // In an unrelated project: context-scoped skills are omitted
        let relie_brief = briefing(&plugins, &[], Some("Relie"));
        assert!(relie_brief.contains("git-helper"));
        assert!(!relie_brief.contains("campus-sync"));
        assert!(!relie_brief.contains("apa-format"));
        assert!(!relie_brief.contains("stock-screener"));

        // In Campus project: campus skills are included, finance is omitted
        let campus_brief = briefing(&plugins, &[], Some("Campus"));
        assert!(campus_brief.contains("git-helper"));
        assert!(campus_brief.contains("campus-sync"));
        assert!(campus_brief.contains("apa-format"));
        assert!(!campus_brief.contains("stock-screener"));

        // When @campus is mentioned in services: campus skills are included even without project
        let campus_svc_brief = briefing(&plugins, &["campus".into()], None);
        assert!(campus_svc_brief.contains("git-helper"));
        assert!(campus_svc_brief.contains("campus-sync"));
        assert!(campus_svc_brief.contains("apa-format"));
        assert!(!campus_svc_brief.contains("stock-screener"));

        // In Investing project: finance skill is included
        let invest_brief = briefing(&plugins, &[], Some("Investing"));
        assert!(invest_brief.contains("git-helper"));
        assert!(invest_brief.contains("stock-screener"));
        assert!(!invest_brief.contains("campus-sync"));

        // When no project or services: context-scoped skills are kept out of the briefing
        let general_brief = briefing(&plugins, &[], None);
        assert!(general_brief.contains("git-helper"));
        assert!(!general_brief.contains("campus-sync"));
        assert!(!general_brief.contains("apa-format"));
        assert!(!general_brief.contains("stock-screener"));
    }

    #[test]
    fn skill_note_skips_unknown_slash_tokens() {
        let ws = std::env::temp_dir().join(format!("relie-skill-note-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let skill_dir = ws.join("learned-skills/my-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: my-skill\ndescription: Test skill\n---\nFollow these steps for: $ARGUMENTS",
        )
        .unwrap();

        // Unknown /tokens in pasted text should be skipped without failing.
        let only_unknown = skill_note(&ws, "pasted /usr /not-a-skill and /v1").unwrap();
        assert_eq!(only_unknown, "");

        // Known skills still get included while unknown /tokens are skipped.
        let mixed = skill_note(&ws, "check /unknown-thing then run /my-skill please").unwrap();
        assert!(mixed.contains("### Skill /my-skill"), "{mixed}");
        assert!(!mixed.contains("### Skill /unknown-thing"), "{mixed}");

        let _ = std::fs::remove_dir_all(&ws);
    }
}
