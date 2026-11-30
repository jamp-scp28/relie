//! Finds plugins on disk: every folder in relie/plugins (built-in) and workspace/plugins (private).
use crate::domain::plugins::{command_for, field, frontmatter, mention, tool_description, Plugin, Skill, Tool};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMeta {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_local")]
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ref_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_local() -> String {
    "local".into()
}

/// Plugins were called packs before v0.3: moves a workspace's packs/, packs.json and secrets/packs/ to their new
/// names, once. Only when the new name doesn't exist yet, so nothing is ever overwritten.
pub fn migrate_from_packs(ws: &Path) {
    for (old, new) in [("packs", "plugins"), ("packs.json", "plugins.json"), ("secrets/packs", "secrets/plugins")] {
        let (from, to) = (ws.join(old), ws.join(new));
        if from.exists() && !to.exists() {
            match std::fs::rename(&from, &to) {
                Ok(()) => println!("[relie] moved {} to {}", from.display(), to.display()),
                Err(e) => eprintln!("[relie] couldn't move {} to {}: {e}", from.display(), to.display()),
            }
        }
    }
}

/// Path to workspace/plugins.json
pub fn registry_path(ws: &Path) -> PathBuf {
    ws.join("plugins.json")
}

pub fn load_registry(ws: &Path) -> HashMap<String, PluginMeta> {
    std::fs::read_to_string(registry_path(ws))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_registry(ws: &Path, reg: &HashMap<String, PluginMeta>) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(reg)?;
    std::fs::write(registry_path(ws), json)
}

/// RELIE_PLUGINS, else relie/plugins next to server/.
pub fn builtin_dir() -> PathBuf {
    std::env::var("RELIE_PLUGINS").map(Into::into).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins"))
}

pub fn sorted(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| r.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

pub fn read_plugin(dir: &Path, private: bool) -> Plugin {
    let mut skills = Vec::new();
    let mut gate = None;
    for s in sorted(&dir.join("skills")).into_iter().filter(|p| p.join("SKILL.md").is_file()) {
        let file = std::path::absolute(s.join("SKILL.md")).unwrap_or(s.join("SKILL.md"));
        let md = std::fs::read_to_string(&file).unwrap_or_default();
        gate = gate.or_else(|| mention(&md));
        let name = s.file_name().unwrap().to_string_lossy().to_string();
        let description = field(&md, "Description").or_else(|| frontmatter(&md, "description")).unwrap_or_else(|| "Operational skill".into());
        let contexts = crate::domain::plugins::contexts(&md);
        skills.push(Skill { name, description, file, contexts });
    }
    let tools = sorted(&dir.join("tools"))
        .into_iter()
        .filter_map(|f| {
            let f = std::path::absolute(&f).unwrap_or(f);
            Some(Tool {
                command: command_for(&f)?,
                name: f.file_name()?.to_string_lossy().to_string(),
                description: tool_description(&std::fs::read_to_string(&f).unwrap_or_default()),
            })
        })
        .collect();
    let dir = std::path::absolute(dir).unwrap_or(dir.to_path_buf());
    // pack.md: what plugins were called before v0.3; third-party repos may still ship it.
    let plugin_md = std::fs::read_to_string(dir.join("plugin.md")).or_else(|_| std::fs::read_to_string(dir.join("pack.md"))).ok();
    let description = plugin_md.as_deref().and_then(|m| field(m, "Description"));
    let version = plugin_md.as_deref().and_then(|m| field(m, "Version"));
    let config: Option<crate::domain::plugins::PluginConfigSchema> = std::fs::read_to_string(dir.join("config.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    Plugin {
        name: dir.file_name().unwrap_or_default().to_string_lossy().to_string(),
        dir,
        private,
        enabled: true,
        source: if private { "local".into() } else { "builtin".into() },
        ref_url: None,
        installed_at: None,
        description,
        version,
        mention: gate,
        config,
        map_path: None,
        map_stale: false,
        skills,
        tools,
    }
}

/// Your Claude Code skills, read in place from where Claude installed them (never copied): ~/.claude/skills and
/// user-scope plugins from installed_plugins.json. One read-only plugin, so agy can follow them too.
/// ponytail: only <dir>/skills/<name>/SKILL.md layouts; plugins that nest skills elsewhere are skipped.
pub fn claude_skills(home: &Path) -> Plugin {
    let claude = home.join(".claude");
    let mut dirs = vec![claude.clone()];
    dirs.extend(sorted(&claude.join("skills"))); // folder plugins like ~/.claude/skills/<pack>/skills/*
    let installed: serde_json::Value = std::fs::read_to_string(claude.join("plugins/installed_plugins.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let settings: serde_json::Value = std::fs::read_to_string(claude.join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let enabled_plugins = settings.get("enabledPlugins").and_then(|v| v.as_object());
    for (name, entries) in installed["plugins"].as_object().into_iter().flat_map(|o| o.iter()) {
        if let Some(enabled) = enabled_plugins {
            if enabled.get(name).and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
        }
        // project-scope plugins belong to their project, not to Relie sessions
        let user = entries.as_array().into_iter().flatten().filter(|e| e["scope"] == "user");
        dirs.extend(user.filter_map(|e| e["installPath"].as_str()).map(PathBuf::from));
    }
    let mut skills: Vec<Skill> = dirs.iter().flat_map(|d| read_plugin(d, true).skills).collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills.dedup_by(|a, b| a.name == b.name);
    Plugin { name: "claude".into(), dir: claude, private: true, source: "claude".into(), skills, ..Plugin::default() }
}

/// Scans all plugins (both built-in and workspace), including disabled ones, applying metadata from plugins.json.
pub fn scan_all(ws: &Path) -> Vec<Plugin> {
    let reg = load_registry(ws);
    let finish = |mut p: Plugin| {
        if let Some(m) = reg.get(&p.name) {
            p.enabled = m.enabled;
            p.source = m.source.clone();
            p.ref_url = m.ref_url.clone();
            p.installed_at = m.installed_at.clone();
        }
        if let Some(cfg) = p.config.as_mut() {
            let saved = secret_path(ws, &cfg.secret).ok().and_then(|f| std::fs::read_to_string(f).ok());
            cfg.configured = saved.is_some();
            // ponytail: Jira's account line is hardcoded; a "status" field in config.json if a second plugin wants one.
            if cfg.secret == "jira-api.json" {
                if let Some(v) = saved.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
                    cfg.status_info = Some(format!("{} @ {}", v["email"].as_str().unwrap_or_default(), v["domain"].as_str().unwrap_or_default()));
                }
            }
        }
        if p.name == "google-drive" {
            let st = crate::infra::google_drive::status(ws);
            let configured = st["configured"].as_bool().unwrap_or(false);
            let signed_in = st["signedIn"].as_bool().unwrap_or(false);
            p.config = Some(crate::domain::plugins::PluginConfigSchema {
                secret: "google-oauth.json".into(),
                title: "Google Drive OAuth".into(),
                description: Some("Google Cloud Desktop app client credentials and OAuth sign-in.".into()),
                fields: vec![],
                configured,
                status_info: Some(if signed_in {
                    "Signed in".into()
                } else if configured {
                    "Sign in needed".into()
                } else {
                    "Setup needed".into()
                }),
            });
        }
        let ws_map = ws.join("maps").join("plugins").join(format!("{}.md", p.name));
        let workflow_map = p.dir.join("WORKFLOW.md");
        let map_file = if ws_map.is_file() {
            Some(ws_map)
        } else if workflow_map.is_file() {
            Some(workflow_map)
        } else {
            None
        };
        if let Some(file) = map_file {
            let abs = std::path::absolute(&file).unwrap_or_else(|_| file.clone());
            p.map_path = Some(crate::domain::plugins::slash(&abs));
            p.map_stale = p.is_map_file_stale(&file);
        }
        p
    };
    let mut out: Vec<Plugin> = sorted(&builtin_dir()).iter().filter(|d| d.is_dir()).map(|d| finish(read_plugin(d, false))).collect();
    out.extend(sorted(&ws.join("plugins")).iter().filter(|d| d.is_dir()).map(|d| finish(read_plugin(d, true))));
    out
}

/// workspace/secrets/plugins/<secret>: plugins keep their credentials apart from Relie's own (api.json, telegram...).
/// `secret` comes from a plugin's config.json, so it must be a plain file name.
pub fn secret_path(ws: &Path, secret: &str) -> Result<PathBuf, String> {
    let mut parts = Path::new(secret).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(ws.join("secrets").join("plugins").join(secret)),
        _ => Err(format!("Invalid secret file name '{secret}' in config.json")),
    }
}

/// Active plugins only (enabled != false). Read fresh each time: dropping a folder in needs no restart.
pub fn scan(ws: &Path) -> Vec<Plugin> {
    scan_all(ws).into_iter().filter(|p| p.enabled).collect()
}

/// Toggles a plugin's enabled status in workspace/plugins.json.
pub fn set_enabled(ws: &Path, name: &str, enabled: bool) -> Result<Plugin, String> {
    let mut reg = load_registry(ws);
    let plugin = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Plugin '{name}' not found"))?;
    reg.entry(name.to_string())
        .and_modify(|m| m.enabled = enabled)
        .or_insert_with(|| PluginMeta {
            enabled,
            source: plugin.source.clone(),
            ref_url: plugin.ref_url.clone(),
            installed_at: plugin.installed_at.clone(),
        });
    save_registry(ws, &reg).map_err(|e| e.to_string())?;
    let mut updated = plugin;
    updated.enabled = enabled;
    Ok(updated)
}

/// Plugin name for an install: the custom one, else the repo/folder name, as a slug that's free in both plugin dirs.
fn install_name(ws: &Path, custom: Option<&str>, from: &str) -> Result<(String, PathBuf), String> {
    let raw = custom.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| repo_name(from));
    let name = crate::domain::paths::slug(raw);
    if name.is_empty() {
        return Err("Invalid plugin name".into());
    }
    let target = ws.join("plugins").join(&name);
    if target.exists() || builtin_dir().join(&name).exists() {
        return Err(format!("A plugin named '{name}' already exists"));
    }
    std::fs::create_dir_all(ws.join("plugins")).map_err(|e| e.to_string())?;
    Ok((name, target))
}

/// "https://x/org/relie-plugin-jira.git" or "C:\plugins\jira\" → the last path part.
fn repo_name(from: &str) -> &str {
    from.trim_end_matches(['/', '\\']).trim_end_matches(".git").rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or("plugin")
}

/// `git clone --depth 1 <url> <dest>`; only remote git transports are allowed, `protocol.ext.allow=never` blocks
/// arbitrary command execution, and "--" stops a URL like "--upload-pack=..." from being parsed as an option.
async fn clone(url: &str, dest: &Path) -> Result<(), String> {
    let trimmed = url.trim();
    let ok_scheme = trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("ssh://")
        || trimmed.starts_with("git@");
    if !ok_scheme {
        return Err("Plugin git URL must use https://, http://, ssh://, or git@".into());
    }
    let out = tokio::process::Command::new("git")
        .args(["-c", "protocol.ext.allow=never", "clone", "--depth", "1", "--", trimmed])
        .creation_flags(crate::infra::os::NO_WINDOW)
        .arg(dest)
        .output()
        .await
        .map_err(|e| format!("Failed to run git: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(dest);
        return Err(format!("git clone failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

fn record_install(ws: &Path, name: &str, source: &str, from: String) {
    let mut reg = load_registry(ws);
    reg.insert(name.into(), PluginMeta { enabled: true, source: source.into(), ref_url: Some(from), installed_at: Some(chrono::Utc::now().to_rfc3339()) });
    let _ = save_registry(ws, &reg);
}

/// Clones a git repository into workspace/plugins/<name> and records it in plugins.json.
pub async fn install_git(ws: &Path, url: &str, custom_name: Option<&str>) -> Result<Plugin, String> {
    let (name, target) = install_name(ws, custom_name, url)?;
    clone(url, &target).await?;
    record_install(ws, &name, "git", url.to_string());
    Ok(read_plugin(&target, true))
}

/// Copies a local folder into workspace/plugins/<name> and records it in plugins.json.
pub fn install_folder(ws: &Path, folder: &Path, custom_name: Option<&str>) -> Result<Plugin, String> {
    if !folder.is_dir() {
        return Err("Source folder does not exist".into());
    }
    let (name, target) = install_name(ws, custom_name, &folder.to_string_lossy())?;
    crate::infra::settings::copy_tree(folder, &target).map_err(|e| e.to_string())?;
    record_install(ws, &name, "local", folder.display().to_string());
    Ok(read_plugin(&target, true))
}

/// Deletes a private plugin from workspace/plugins/<name> and removes it from plugins.json.
/// Only a name the scan found as private: never a built-in, never a path like "../secrets".
pub fn delete_plugin(ws: &Path, name: &str) -> Result<(), String> {
    let plugin = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Plugin '{name}' not found"))?;
    if !plugin.private {
        return Err("Cannot delete built-in plugins; you can disable them instead.".into());
    }
    std::fs::remove_dir_all(ws.join("plugins").join(&plugin.name)).map_err(|e| e.to_string())?;
    let mut reg = load_registry(ws);
    reg.remove(name);
    let _ = save_registry(ws, &reg);
    Ok(())
}

/// Inspects a plugin from a local folder or a git URL to preview skills, tools, and mentions.
pub async fn inspect(source: &str, target: &str) -> Result<Plugin, String> {
    match source {
        "folder" => {
            let p = Path::new(target);
            if !p.is_dir() {
                return Err("Folder does not exist".into());
            }
            Ok(read_plugin(p, true))
        }
        "git" => {
            let tmp = std::env::temp_dir().join(format!("relie-plugin-inspect-{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()));
            let dest = tmp.join(repo_name(target)); // so the preview shows the plugin's real name
            let cloned = clone(target, &dest).await;
            let plugin = cloned.map(|_| read_plugin(&dest, true));
            let _ = std::fs::remove_dir_all(&tmp);
            plugin
        }
        _ => Err("Invalid source type: must be 'git' or 'folder'".into()),
    }
}

/// Saves a plugin's settings into workspace/secrets/plugins/<secret>: only the fields its config.json declares,
/// required ones filled. Jira's credentials are checked against /rest/api/2/myself first.
pub async fn save_plugin_config(ws: &Path, name: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let plugin = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Plugin '{name}' not found"))?;
    let cfg = plugin.config.ok_or_else(|| format!("Plugin '{name}' does not require configuration"))?;
    let file = secret_path(ws, &cfg.secret)?;
    let mut data = serde_json::Map::new();
    for f in &cfg.fields {
        let v = body[&f.name].as_str().unwrap_or_default().trim();
        if f.required && v.is_empty() {
            return Err(format!("{} is required", f.label));
        }
        data.insert(f.name.clone(), v.into());
    }

    let mut answer = serde_json::json!({ "ok": true });
    // ponytail: the one plugin with a live check; a "check" command in config.json when a second plugin needs one.
    if name == "jira-api" {
        let domain = data["domain"].as_str().unwrap_or_default().trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/').to_string();
        let (email, token) = (data["email"].as_str().unwrap_or_default(), data["token"].as_str().unwrap_or_default());
        let res = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?
            .get(format!("https://{domain}/rest/api/2/myself"))
            .basic_auth(email, Some(token))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("Jira unreachable: {e}"))?;
        if !res.status().is_success() {
            return Err(format!("Jira rejected the credentials (HTTP {})", res.status()));
        }
        let me: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
        answer = serde_json::json!({ "ok": true, "user": me["displayName"].as_str().unwrap_or("User"), "email": email, "domain": domain });
        data.insert("domain".into(), domain.into());
    }

    std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(file, serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(answer)
}

/// Deletes the saved configuration/secret file for a plugin.
pub fn delete_plugin_config(ws: &Path, name: &str) -> Result<(), String> {
    let plugin = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Plugin '{name}' not found"))?;
    let cfg = plugin.config.ok_or_else(|| format!("Plugin '{name}' does not require configuration"))?;
    let file = secret_path(ws, &cfg.secret)?;
    if file.exists() {
        std::fs::remove_file(file).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Runs a plugin tool's command (from a scanned `Tool`, never from caller text) with these arguments, from the
/// workspace root like agents do, without a console window. Killed after `timeout`. Output is capped.
pub async fn run_tool(command: &str, args: &[String], cwd: &Path, timeout: std::time::Duration) -> Result<serde_json::Value, String> {
    run_tool_with_env(command, args, cwd, &[], timeout).await
}

/// Like [`run_tool`], but also injects extra environment variables (e.g. `RELIE_PORT`, `RELIE_TOKEN`, `RELIE_PROJECT`).
pub async fn run_tool_with_env(
    command: &str,
    args: &[String],
    cwd: &Path,
    env: &[(&str, &str)],
    timeout: std::time::Duration,
) -> Result<serde_json::Value, String> {
    let mut words = command.split_whitespace();
    let bin = words.next().ok_or("empty tool command")?;
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(words)
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .creation_flags(crate::infra::os::NO_WINDOW)
        .kill_on_drop(true);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let run = cmd.output();
    let out = tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| format!("tool timed out after {} s", timeout.as_secs()))?
        .map_err(|e| format!("can't start {bin}: {e}"))?;
    let cap = |b: &[u8], n: usize| {
        let s = String::from_utf8_lossy(b).trim().to_string();
        match s.char_indices().nth(n) {
            Some((i, _)) => format!("{}…(truncated)", &s[..i]),
            None => s,
        }
    };
    Ok(serde_json::json!({
        "ok": out.status.success(),
        "exitCode": out.status.code(),
        "stdout": cap(&out.stdout, 8000),
        "stderr": cap(&out.stderr, 4000),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_claude_skills_in_place() {
        let home = std::env::temp_dir().join(format!("relie-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let c = home.join(".claude");
        let plug = home.join("cache/fd/1.0");
        for d in [c.join("skills/mine"), c.join("skills/pack/skills/plan"), plug.join("skills/frontend"), home.join("proj/skills/sec")] {
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("SKILL.md"), "---
name: x
description: Does x.
---
").unwrap();
        }
        std::fs::write(c.join("skills/mine/SKILL.md"), "---
description: >
  Folded
  text.
version: 1
---
").unwrap();
        let json = serde_json::json!({ "plugins": {
            "fd@m": [{ "scope": "user", "installPath": plug }],
            "sec@m": [{ "scope": "project", "installPath": home.join("proj") }],
        }});
        std::fs::create_dir_all(c.join("plugins")).unwrap();
        std::fs::write(c.join("plugins/installed_plugins.json"), json.to_string()).unwrap();
        let p = claude_skills(&home);
        let names: Vec<&str> = p.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["frontend", "mine", "plan"]);
        assert_eq!(p.skills[0].description, "Does x.");
        assert_eq!(p.skills[1].description, "Folded text.");
        assert!(p.tools.is_empty() && p.private);

        // Disabling fd@m in settings.json should skip its skills
        let settings = serde_json::json!({
            "enabledPlugins": {
                "fd@m": false
            }
        });
        std::fs::write(c.join("settings.json"), settings.to_string()).unwrap();
        let p_disabled = claude_skills(&home);
        let disabled_names: Vec<&str> = p_disabled.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(disabled_names, ["mine", "plan"]);

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn finds_skills_tools_and_gates() {
        let root = std::env::temp_dir().join(format!("relie-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("plugins/campus");
        std::fs::create_dir_all(p.join("skills/pull")).unwrap();
        std::fs::create_dir_all(p.join("tools")).unwrap();
        std::fs::write(p.join("skills/pull/SKILL.md"), "# Pull\n**Mention:** @campus\n**Description:** Pulls tasks.\n").unwrap();
        std::fs::write(p.join("tools/pull.ps1"), "# Pulls a task.\nparam()\n").unwrap();
        std::fs::write(p.join("tools/README.md"), "not a tool").unwrap();
        let plugins: Vec<Plugin> = scan(&root).into_iter().filter(|p| p.private).collect();
        assert_eq!(plugins.len(), 1);
        let c = &plugins[0];
        assert_eq!((c.name.as_str(), c.mention.as_deref(), c.skills[0].description.as_str()), ("campus", Some("campus"), "Pulls tasks."));
        assert_eq!(c.tools.len(), 1);
        assert_eq!(c.tools[0].description, "Pulls a task.");
        assert!(c.tools[0].command.starts_with("powershell -NoProfile -File ") && c.tools[0].command.ends_with("/plugins/campus/tools/pull.ps1"));
        assert!(scan(&root).iter().any(|p| !p.private && p.name == "documents")); // the repo's own plugins

        // Toggle disable test
        assert!(c.enabled);
        set_enabled(&root, "campus", false).unwrap();
        let active: Vec<Plugin> = scan(&root).into_iter().filter(|p| p.private).collect();
        assert_eq!(active.len(), 0);
        let all: Vec<Plugin> = scan_all(&root).into_iter().filter(|p| p.private).collect();
        assert_eq!(all.len(), 1);
        assert!(!all[0].enabled);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn parses_plugin_config_and_status() {
        let root = std::env::temp_dir().join(format!("relie-plugins-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("plugins/testsvc");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("plugin.md"), "# Test Service\n").unwrap();
        std::fs::write(
            p.join("config.json"),
            r#"{
                "secret": "testsvc.json",
                "instructions": "Enter token",
                "fields": [
                    {"name": "token", "label": "API Token", "type": "password", "required": true}
                ]
            }"#,
        ).unwrap();

        let all = scan_all(&root);
        let test_plugin = all.into_iter().find(|pk| pk.name == "testsvc").expect("plugin found");
        let cfg = test_plugin.config.expect("config found");
        assert_eq!(cfg.secret, "testsvc.json");
        assert!(!cfg.configured);

        // Now save a secret file
        let secrets = root.join("secrets/plugins");
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::write(secrets.join("testsvc.json"), r#"{"token":"xyz"}"#).unwrap();

        let all2 = scan_all(&root);
        let test_plugin2 = all2.into_iter().find(|pk| pk.name == "testsvc").unwrap();
        let cfg2 = test_plugin2.config.unwrap();
        assert!(cfg2.configured);

        delete_plugin_config(&root, "testsvc").unwrap();
        assert!(!secrets.join("testsvc.json").exists());

        // a plugin's secret can't point outside secrets/plugins, and delete only takes a found private plugin
        assert!(secret_path(&root, "../api.json").is_err() && secret_path(&root, "C:/x.json").is_err());
        assert!(delete_plugin(&root, "../secrets").is_err() && root.join("secrets").exists());
        assert!(delete_plugin(&root, "documents").is_err()); // built-in
        assert_eq!(repo_name("https://github.com/org/relie-plugin-jira.git/"), "relie-plugin-jira");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn populates_map_path_and_staleness_with_workflow_fallback() {
        use std::time::{Duration, SystemTime};

        let root = std::env::temp_dir().join(format!("relie-plugins-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("plugins/mapped");
        std::fs::create_dir_all(p.join("tools")).unwrap();
        let tool = p.join("tools/run.py");
        std::fs::write(&tool, "# run\n").unwrap();

        let find_mapped = || scan_all(&root).into_iter().find(|pk| pk.name == "mapped").unwrap();

        // 1. Neither workspace map nor WORKFLOW.md exists.
        let none = find_mapped();
        assert_eq!(none.map_path, None);
        assert!(!none.map_stale);

        let now = SystemTime::now();
        let older = now - Duration::from_secs(60);
        let newer = now + Duration::from_secs(60);

        // 2. WORKFLOW.md fallback when workspace/maps/plugins/<name>.md is absent.
        let workflow = p.join("WORKFLOW.md");
        std::fs::write(&workflow, "# workflow\n").unwrap();
        std::fs::File::options().write(true).open(&tool).unwrap().set_modified(older).unwrap();
        std::fs::File::options().write(true).open(&workflow).unwrap().set_modified(now).unwrap();

        let wf_fresh = find_mapped();
        assert!(wf_fresh.map_path.as_deref().is_some_and(|s| s.ends_with("/plugins/mapped/WORKFLOW.md")));
        assert!(!wf_fresh.map_stale);

        std::fs::File::options().write(true).open(&tool).unwrap().set_modified(newer).unwrap();
        let wf_stale = find_mapped();
        assert!(wf_stale.map_stale);

        // 3. workspace/maps/plugins/<name>.md takes precedence over WORKFLOW.md.
        let ws_map = root.join("maps/plugins/mapped.md");
        std::fs::create_dir_all(ws_map.parent().unwrap()).unwrap();
        std::fs::write(&ws_map, "# map\n").unwrap();
        std::fs::File::options().write(true).open(&tool).unwrap().set_modified(older).unwrap();
        std::fs::File::options().write(true).open(&ws_map).unwrap().set_modified(now).unwrap();

        let ws_fresh = find_mapped();
        assert!(ws_fresh.map_path.as_deref().is_some_and(|s| s.ends_with("/maps/plugins/mapped.md")));
        assert!(!ws_fresh.map_stale);

        std::fs::File::options().write(true).open(&tool).unwrap().set_modified(newer).unwrap();
        let ws_stale = find_mapped();
        assert!(ws_stale.map_path.as_deref().is_some_and(|s| s.ends_with("/maps/plugins/mapped.md")));
        assert!(ws_stale.map_stale);

        let _ = std::fs::remove_dir_all(&root);
    }
}

