//! Finds packs on disk: every folder in relie/packs (built-in) and workspace/packs (private).
use crate::domain::packs::{command_for, field, frontmatter, mention, tool_description, Pack, Skill, Tool};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackMeta {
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

/// Path to workspace/packs.json
pub fn registry_path(ws: &Path) -> PathBuf {
    ws.join("packs.json")
}

pub fn load_registry(ws: &Path) -> HashMap<String, PackMeta> {
    std::fs::read_to_string(registry_path(ws))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_registry(ws: &Path, reg: &HashMap<String, PackMeta>) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(reg)?;
    std::fs::write(registry_path(ws), json)
}

/// RELIE_PACKS, else relie/packs next to server/.
pub fn builtin_dir() -> PathBuf {
    std::env::var("RELIE_PACKS").map(Into::into).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../packs"))
}

pub fn sorted(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| r.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

pub fn read_pack(dir: &Path, private: bool) -> Pack {
    let mut skills = Vec::new();
    let mut gate = None;
    for s in sorted(&dir.join("skills")).into_iter().filter(|p| p.join("SKILL.md").is_file()) {
        let file = std::path::absolute(s.join("SKILL.md")).unwrap_or(s.join("SKILL.md"));
        let md = std::fs::read_to_string(&file).unwrap_or_default();
        gate = gate.or_else(|| mention(&md));
        let name = s.file_name().unwrap().to_string_lossy().to_string();
        let description = field(&md, "Description").or_else(|| frontmatter(&md, "description")).unwrap_or_else(|| "Operational skill".into());
        skills.push(Skill { name, description, file });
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
    let pack_md = std::fs::read_to_string(dir.join("pack.md")).ok();
    let description = pack_md.as_deref().and_then(|m| field(m, "Description"));
    let version = pack_md.as_deref().and_then(|m| field(m, "Version"));
    let config: Option<crate::domain::packs::PackConfigSchema> = std::fs::read_to_string(dir.join("config.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    Pack {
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
        skills,
        tools,
    }
}

/// Your Claude Code skills, read in place from where Claude installed them (never copied): ~/.claude/skills and
/// user-scope plugins from installed_plugins.json. One read-only pack, so agy can follow them too.
/// ponytail: only <dir>/skills/<name>/SKILL.md layouts; plugins that nest skills elsewhere are skipped.
pub fn claude_skills(home: &Path) -> Pack {
    let claude = home.join(".claude");
    let mut dirs = vec![claude.clone()];
    dirs.extend(sorted(&claude.join("skills"))); // folder plugins like ~/.claude/skills/unad/skills/*
    let installed: serde_json::Value = std::fs::read_to_string(claude.join("plugins/installed_plugins.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    for entries in installed["plugins"].as_object().into_iter().flat_map(|o| o.values()) {
        // project-scope plugins belong to their project, not to Relie sessions
        let user = entries.as_array().into_iter().flatten().filter(|e| e["scope"] == "user");
        dirs.extend(user.filter_map(|e| e["installPath"].as_str()).map(PathBuf::from));
    }
    let mut skills: Vec<Skill> = dirs.iter().flat_map(|d| read_pack(d, true).skills).collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills.dedup_by(|a, b| a.name == b.name);
    Pack { name: "claude".into(), dir: claude, private: true, source: "claude".into(), skills, ..Pack::default() }
}

/// Scans all packs (both built-in and workspace), including disabled ones, applying metadata from packs.json.
pub fn scan_all(ws: &Path) -> Vec<Pack> {
    let reg = load_registry(ws);
    let finish = |mut p: Pack| {
        if let Some(m) = reg.get(&p.name) {
            p.enabled = m.enabled;
            p.source = m.source.clone();
            p.ref_url = m.ref_url.clone();
            p.installed_at = m.installed_at.clone();
        }
        if let Some(cfg) = p.config.as_mut() {
            let saved = secret_path(ws, &cfg.secret).ok().and_then(|f| std::fs::read_to_string(f).ok());
            cfg.configured = saved.is_some();
            // ponytail: Jira's account line is hardcoded; a "status" field in config.json if a second pack wants one.
            if cfg.secret == "jira.json" {
                if let Some(v) = saved.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
                    cfg.status_info = Some(format!("{} @ {}", v["email"].as_str().unwrap_or_default(), v["domain"].as_str().unwrap_or_default()));
                }
            }
        }
        p
    };
    let mut out: Vec<Pack> = sorted(&builtin_dir()).iter().filter(|d| d.is_dir()).map(|d| finish(read_pack(d, false))).collect();
    out.extend(sorted(&ws.join("packs")).iter().filter(|d| d.is_dir()).map(|d| finish(read_pack(d, true))));
    out
}

/// workspace/secrets/packs/<secret>: packs keep their credentials apart from Relie's own (api.json, telegram...).
/// `secret` comes from a pack's config.json, so it must be a plain file name.
pub fn secret_path(ws: &Path, secret: &str) -> Result<PathBuf, String> {
    let mut parts = Path::new(secret).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(ws.join("secrets").join("packs").join(secret)),
        _ => Err(format!("Invalid secret file name '{secret}' in config.json")),
    }
}

/// Active packs only (enabled != false). Read fresh each time: dropping a folder in needs no restart.
pub fn scan(ws: &Path) -> Vec<Pack> {
    scan_all(ws).into_iter().filter(|p| p.enabled).collect()
}

/// Toggles a pack's enabled status in workspace/packs.json.
pub fn set_enabled(ws: &Path, name: &str, enabled: bool) -> Result<Pack, String> {
    let mut reg = load_registry(ws);
    let pack = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Pack '{name}' not found"))?;
    reg.entry(name.to_string())
        .and_modify(|m| m.enabled = enabled)
        .or_insert_with(|| PackMeta {
            enabled,
            source: pack.source.clone(),
            ref_url: pack.ref_url.clone(),
            installed_at: pack.installed_at.clone(),
        });
    save_registry(ws, &reg).map_err(|e| e.to_string())?;
    let mut updated = pack;
    updated.enabled = enabled;
    Ok(updated)
}

/// Pack name for an install: the custom one, else the repo/folder name, as a slug that's free in both pack dirs.
fn install_name(ws: &Path, custom: Option<&str>, from: &str) -> Result<(String, PathBuf), String> {
    let raw = custom.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| repo_name(from));
    let name = crate::domain::paths::slug(raw);
    if name.is_empty() {
        return Err("Invalid pack name".into());
    }
    let target = ws.join("packs").join(&name);
    if target.exists() || builtin_dir().join(&name).exists() {
        return Err(format!("A pack named '{name}' already exists"));
    }
    std::fs::create_dir_all(ws.join("packs")).map_err(|e| e.to_string())?;
    Ok((name, target))
}

/// "https://x/org/relie-pack-jira.git" or "C:\packs\jira\" → the last path part.
fn repo_name(from: &str) -> &str {
    from.trim_end_matches(['/', '\\']).trim_end_matches(".git").rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or("pack")
}

/// `git clone --depth 1 <url> <dest>`; "--" stops a URL like "--upload-pack=..." from being read as an option.
async fn clone(url: &str, dest: &Path) -> Result<(), String> {
    let out = tokio::process::Command::new("git")
        .args(["clone", "--depth", "1", "--", url])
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
    reg.insert(name.into(), PackMeta { enabled: true, source: source.into(), ref_url: Some(from), installed_at: Some(chrono::Utc::now().to_rfc3339()) });
    let _ = save_registry(ws, &reg);
}

/// Clones a git repository into workspace/packs/<name> and records it in packs.json.
pub async fn install_git(ws: &Path, url: &str, custom_name: Option<&str>) -> Result<Pack, String> {
    let (name, target) = install_name(ws, custom_name, url)?;
    clone(url, &target).await?;
    record_install(ws, &name, "git", url.to_string());
    Ok(read_pack(&target, true))
}

/// Copies a local folder into workspace/packs/<name> and records it in packs.json.
pub fn install_folder(ws: &Path, folder: &Path, custom_name: Option<&str>) -> Result<Pack, String> {
    if !folder.is_dir() {
        return Err("Source folder does not exist".into());
    }
    let (name, target) = install_name(ws, custom_name, &folder.to_string_lossy())?;
    crate::infra::settings::copy_tree(folder, &target).map_err(|e| e.to_string())?;
    record_install(ws, &name, "local", folder.display().to_string());
    Ok(read_pack(&target, true))
}

/// Deletes a private pack from workspace/packs/<name> and removes it from packs.json.
/// Only a name the scan found as private: never a built-in, never a path like "../secrets".
pub fn delete_pack(ws: &Path, name: &str) -> Result<(), String> {
    let pack = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Pack '{name}' not found"))?;
    if !pack.private {
        return Err("Cannot delete built-in packs; you can disable them instead.".into());
    }
    std::fs::remove_dir_all(ws.join("packs").join(&pack.name)).map_err(|e| e.to_string())?;
    let mut reg = load_registry(ws);
    reg.remove(name);
    let _ = save_registry(ws, &reg);
    Ok(())
}

/// Inspects a pack from a local folder or a git URL to preview skills, tools, and mentions.
pub async fn inspect(source: &str, target: &str) -> Result<Pack, String> {
    match source {
        "folder" => {
            let p = Path::new(target);
            if !p.is_dir() {
                return Err("Folder does not exist".into());
            }
            Ok(read_pack(p, true))
        }
        "git" => {
            let tmp = std::env::temp_dir().join(format!("relie-pack-inspect-{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()));
            let dest = tmp.join(repo_name(target)); // so the preview shows the pack's real name
            let cloned = clone(target, &dest).await;
            let pack = cloned.map(|_| read_pack(&dest, true));
            let _ = std::fs::remove_dir_all(&tmp);
            pack
        }
        _ => Err("Invalid source type: must be 'git' or 'folder'".into()),
    }
}

/// Saves a pack's settings into workspace/secrets/packs/<secret>: only the fields its config.json declares,
/// required ones filled. Jira's credentials are checked against /rest/api/2/myself first.
pub async fn save_pack_config(ws: &Path, name: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let pack = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Pack '{name}' not found"))?;
    let cfg = pack.config.ok_or_else(|| format!("Pack '{name}' does not require configuration"))?;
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
    // ponytail: the one pack with a live check; a "check" command in config.json when a second pack needs one.
    if name == "jira" {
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

/// Deletes the saved configuration/secret file for a pack.
pub fn delete_pack_config(ws: &Path, name: &str) -> Result<(), String> {
    let pack = scan_all(ws).into_iter().find(|p| p.name == name).ok_or_else(|| format!("Pack '{name}' not found"))?;
    let cfg = pack.config.ok_or_else(|| format!("Pack '{name}' does not require configuration"))?;
    let file = secret_path(ws, &cfg.secret)?;
    if file.exists() {
        std::fs::remove_file(file).map_err(|e| e.to_string())?;
    }
    Ok(())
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
        for d in [c.join("skills/mine"), c.join("skills/unad/skills/plan"), plug.join("skills/frontend"), home.join("proj/skills/sec")] {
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
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn finds_skills_tools_and_gates() {
        let root = std::env::temp_dir().join(format!("relie-packs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("packs/campus");
        std::fs::create_dir_all(p.join("skills/pull")).unwrap();
        std::fs::create_dir_all(p.join("tools")).unwrap();
        std::fs::write(p.join("skills/pull/SKILL.md"), "# Pull\n**Mention:** @campus\n**Description:** Pulls tasks.\n").unwrap();
        std::fs::write(p.join("tools/pull.ps1"), "# Pulls a task.\nparam()\n").unwrap();
        std::fs::write(p.join("tools/README.md"), "not a tool").unwrap();
        let packs: Vec<Pack> = scan(&root).into_iter().filter(|p| p.private).collect();
        assert_eq!(packs.len(), 1);
        let c = &packs[0];
        assert_eq!((c.name.as_str(), c.mention.as_deref(), c.skills[0].description.as_str()), ("campus", Some("campus"), "Pulls tasks."));
        assert_eq!(c.tools.len(), 1);
        assert_eq!(c.tools[0].description, "Pulls a task.");
        assert!(c.tools[0].command.starts_with("powershell -NoProfile -File ") && c.tools[0].command.ends_with("/packs/campus/tools/pull.ps1"));
        assert!(scan(&root).iter().any(|p| !p.private && p.name == "documents")); // the repo's own packs

        // Toggle disable test
        assert!(c.enabled);
        set_enabled(&root, "campus", false).unwrap();
        let active: Vec<Pack> = scan(&root).into_iter().filter(|p| p.private).collect();
        assert_eq!(active.len(), 0);
        let all: Vec<Pack> = scan_all(&root).into_iter().filter(|p| p.private).collect();
        assert_eq!(all.len(), 1);
        assert!(!all[0].enabled);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn parses_pack_config_and_status() {
        let root = std::env::temp_dir().join(format!("relie-packs-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("packs/testsvc");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("pack.md"), "# Test Service\n").unwrap();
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
        let test_pack = all.into_iter().find(|pk| pk.name == "testsvc").expect("pack found");
        let cfg = test_pack.config.expect("config found");
        assert_eq!(cfg.secret, "testsvc.json");
        assert!(!cfg.configured);

        // Now save a secret file
        let secrets = root.join("secrets/packs");
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::write(secrets.join("testsvc.json"), r#"{"token":"xyz"}"#).unwrap();

        let all2 = scan_all(&root);
        let test_pack2 = all2.into_iter().find(|pk| pk.name == "testsvc").unwrap();
        let cfg2 = test_pack2.config.unwrap();
        assert!(cfg2.configured);

        delete_pack_config(&root, "testsvc").unwrap();
        assert!(!secrets.join("testsvc.json").exists());

        // a pack's secret can't point outside secrets/packs, and delete only takes a found private pack
        assert!(secret_path(&root, "../api.json").is_err() && secret_path(&root, "C:/x.json").is_err());
        assert!(delete_pack(&root, "../secrets").is_err() && root.join("secrets").exists());
        assert!(delete_pack(&root, "documents").is_err()); // built-in
        assert_eq!(repo_name("https://github.com/org/relie-pack-jira.git/"), "relie-pack-jira");

        let _ = std::fs::remove_dir_all(&root);
    }
}

