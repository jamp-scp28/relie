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

/// Plugin tools on the Relie MCP: every tool of an active plugin that needs no @mention, as an MCP tool named
/// `plugin_<stem>` whose description is the script's own usage header. Callers (the Talking Agent, ACP agents)
/// discover them through tools/list, so a new plugin needs no MCP or prompt change.
fn mcp_plugin_tools(ws: &Path) -> Vec<(String, crate::domain::plugins::Tool, String)> {
    crate::infra::plugins::scan(ws)
        .into_iter()
        .filter(|p| open_for(p, &[]))
        .flat_map(|p| p.tools.into_iter().map(move |t| (crate::domain::plugins::mcp_name(&t), t, p.name.clone())))
        .collect()
}

/// tools/list entries for `mcp_plugin_tools`.
pub fn mcp_tools(ws: &Path) -> Vec<Value> {
    use crate::domain::plugins::{tool_file, tool_usage};
    mcp_plugin_tools(ws)
        .into_iter()
        .map(|(name, t, plugin)| {
            let usage = tool_file(&t.command).and_then(|f| std::fs::read_to_string(f).ok()).map(|x| tool_usage(&x)).unwrap_or_default();
            let usage = if usage.is_empty() { t.description.clone() } else { usage };
            json!({
                "name": name,
                "description": format!("Relie plugin tool `{}` (plugin: {plugin}). Runs from the workspace root and returns its exit code, stdout and stderr.\n{usage}", t.name),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "args": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Command-line arguments after the script name, one per item, exactly as its usage shows (e.g. [\"status\"] or [\"issue\", \"-Key\", \"ABC-1\"])."
                        }
                    }
                }
            })
        })
        .collect()
}

/// Runs a `plugin_*` MCP tool. None when no open plugin tool has that name.
pub async fn run_mcp_tool(ws: &Path, name: &str, args: &Value) -> Option<std::result::Result<Value, String>> {
    let (_, tool, _) = mcp_plugin_tools(ws).into_iter().find(|(n, _, _)| n == name)?;
    let args: Vec<String> = match args["args"].as_array() {
        Some(a) => a.iter().map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect(),
        None => Vec::new(),
    };
    Some(crate::infra::plugins::run_tool(&tool.command, &args, ws, std::time::Duration::from_secs(120)).await)
}

/// Built-in plugins live outside the workspace: agents may read them (skills), not edit them.
pub fn read_dirs(plugins: &[Plugin]) -> Vec<String> {
    let mut dirs: Vec<String> = plugins.iter().filter(|p| !p.private).filter_map(|p| p.dir.parent().map(slash)).collect();
    dirs.dedup();
    dirs
}

/// The skills + tools part of an agent's first-turn briefing. Gated tools the session wasn't given are listed
/// with the mention they need, so the agent can tell the user what to say.
pub fn briefing(plugins: &[Plugin], services: &[String], project: Option<&str>) -> String {
    let mut skills = String::new();
    let mut tools = String::new();
    for p in plugins {
        let is_open = open_for(p, services);
        // Only list skills if the plugin is open for this session
        if is_open {
            for s in &p.skills {
                // If project is specified and not UNAD, skip specialized UNAD skills unless mentioned or requested
                let is_unad_skill = s.name.starts_with("unad")
                    || matches!(s.name.as_str(), "apa" | "execute" | "humanize" | "pdf-audit" | "plan" | "slides" | "task")
                    || s.file.to_string_lossy().contains("unad");
                if is_unad_skill {
                    let is_unad_ctx = project.is_some_and(|proj| proj.to_ascii_lowercase().contains("unad"))
                        || services.iter().any(|svc| svc.to_ascii_lowercase().contains("unad"));
                    if !is_unad_ctx {
                        continue;
                    }
                }
                // If project is specified and not investment/finance, skip AAI stock screening skill
                if s.name == "aai-screening-acciones" {
                    let is_invest_ctx = project.is_some_and(|proj| {
                        let p = proj.to_ascii_lowercase();
                        p.contains("invest") || p.contains("inversion") || p.contains("stock") || p.contains("aai")
                    }) || services.iter().any(|svc| svc.to_ascii_lowercase().contains("aai"));
                    if !is_invest_ctx {
                        continue;
                    }
                }
                skills += &format!("- {} ({}): {}\n", s.name, slash(&s.file), s.description);
            }
        }
        for t in &p.tools {
            match (&p.mention, is_open) {
                (Some(m), false) => tools += &format!("- {}: only when the user mentions @{m}. {}\n", t.name, t.description),
                _ => tools += &format!("- {}: `{}` {}\n", t.name, t.command, t.description),
            }
        }
    }
    format!(
        "Skills (read the matching SKILL.md before acting; it may call a tool by its file name):\n{skills}\
         Helper scripts (optional plugin tools; you may also run git, gh, and other CLI tools directly):\n{tools}"
    )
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
/// An unknown name is refused before any agent runs, with the closest real one.
pub fn skill_note(ws: &Path, msg: &str) -> Result<String> {
    use crate::domain::agents::{closest, skill_body, skill_refs};
    let refs = skill_refs(msg);
    if refs.is_empty() {
        return Ok(String::new());
    }
    let all = invocable_skills(ws);
    let mut note = String::from(
        "\n\nSkills the user invoked for this message with /name: follow each one for this request, even ones marked \
         user-invoked only (the user is the one calling them). Paths in a skill are relative to its folder.",
    );
    for r in refs {
        // "plugin:skill" (Claude Code's form) → the skill's own name
        let name = r.rsplit(':').next().unwrap_or(&r);
        let Some((sk, _)) = all.iter().find(|(sk, _)| sk.name.eq_ignore_ascii_case(name)) else {
            let hint = closest(name, all.iter().map(|(sk, _)| sk.name.as_str()))
                .map(|c| format!(" Did you mean /{c}?"))
                .unwrap_or_default();
            return Err(Error::Bad(format!("No skill /{r}.{hint} (Write it without the leading / if it isn't a skill.)")));
        };
        let md = std::fs::read_to_string(&sk.file).map_err(|e| Error::Bad(format!("Can't read skill /{name}: {e}")))?;
        let dir = sk.file.parent().map(|d| d.display().to_string()).unwrap_or_default();
        // ponytail: $ARGUMENTS = the whole message; `!command` preprocessing and allowed-tools aren't applied
        let body = skill_body(&md).replace("$ARGUMENTS", msg.trim());
        note += &format!("

### Skill /{} (folder: {dir})
{}", sk.name, body.trim());
    }
    Ok(note)
}

/// GET /plugins: all plugins (enabled and disabled) with their skills, tools, and metadata.
pub fn list(s: &AppState) -> Value {
    let plugins = crate::infra::plugins::scan_all(&s.ws);
    json!({ "plugins": plugins })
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
        let gated = Plugin { name: "campus".into(), dir: "C:/ws/plugins/campus".into(), private: true, mention: Some("campus".into()), skills: vec![], tools: vec![tool("campus.ps1")], ..Default::default() };
        let plugins = [open, gated];
        assert_eq!(allowed_tools(&plugins, &[]).len(), 1);
        assert_eq!(allowed_tools(&plugins, &["campus".into()]).len(), 2);
        let b = briefing(&plugins, &[], None);
        assert!(b.contains("`powershell -NoProfile -File C:/p/git.ps1`") && b.contains("campus.ps1: only when the user mentions @campus"));
        assert_eq!(read_dirs(&plugins), vec!["C:/r/plugins"]);
    }

    #[tokio::test]
    async fn plugin_tools_are_listed_and_run_over_mcp() {
        // the repo's built-in plugins; an empty workspace adds no private ones
        let ws = std::env::temp_dir().join("relie-mcp-plugin-test");
        std::fs::create_dir_all(&ws).unwrap();
        let tools = mcp_tools(&ws);
        let music = tools.iter().find(|t| t["name"] == "plugin_music").expect("plugin_music listed");
        assert!(music["description"].as_str().unwrap().contains("Usage: music.ps1"));
        assert!(run_mcp_tool(&ws, "plugin_nope", &json!({})).await.is_none());
        // status only reads (Apple Music may be missing: then ok=false, but the tool still ran and answered JSON)
        let out = run_mcp_tool(&ws, "plugin_music", &json!({ "args": ["status"] })).await.unwrap().unwrap();
        assert!(out["exitCode"].is_number() && out["stdout"].as_str().unwrap().starts_with('{'), "{out}");
    }

    #[test]
    fn briefing_scopes_domain_skills_by_project() {
        let make_skill = |name: &str, file: &str| crate::domain::plugins::Skill {
            name: name.into(),
            description: "skill desc".into(),
            file: std::path::PathBuf::from(file),
        };
        let p = Plugin {
            name: "mixed".into(),
            dir: "C:/ws/plugins/mixed".into(),
            private: false,
            mention: None,
            skills: vec![
                make_skill("git-helper", "C:/ws/plugins/git/SKILL.md"),
                make_skill("unad-campus", "C:/ws/plugins/unad/SKILL.md"),
                make_skill("apa", "C:/home/.claude/skills/unad/skills/apa/SKILL.md"),
                make_skill("aai-screening-acciones", "C:/home/.claude/skills/aai/SKILL.md"),
            ],
            tools: vec![],
            ..Default::default()
        };
        let plugins = [p];

        // In Relie project: UNAD and AAI skills are omitted
        let relie_brief = briefing(&plugins, &[], Some("Relie"));
        assert!(relie_brief.contains("git-helper"));
        assert!(!relie_brief.contains("unad-campus"));
        assert!(!relie_brief.contains("apa"));
        assert!(!relie_brief.contains("aai-screening-acciones"));

        // In UNAD project: UNAD skills are included, AAI is omitted
        let unad_brief = briefing(&plugins, &[], Some("Unad"));
        assert!(unad_brief.contains("git-helper"));
        assert!(unad_brief.contains("unad-campus"));
        assert!(unad_brief.contains("apa"));
        assert!(!unad_brief.contains("aai-screening-acciones"));

        // When @unad is mentioned in services: UNAD skills are included even without project
        let unad_svc_brief = briefing(&plugins, &["unad".into()], None);
        assert!(unad_svc_brief.contains("git-helper"));
        assert!(unad_svc_brief.contains("unad-campus"));
        assert!(unad_svc_brief.contains("apa"));
        assert!(!unad_svc_brief.contains("aai-screening-acciones"));

        // When unad is not in project or services: UNAD skills are kept out of the briefing for token efficiency
        let general_brief = briefing(&plugins, &[], None);
        assert!(general_brief.contains("git-helper"));
        assert!(!general_brief.contains("unad-campus"));
        assert!(!general_brief.contains("apa"));
        assert!(!general_brief.contains("aai-screening-acciones"));
    }
}
