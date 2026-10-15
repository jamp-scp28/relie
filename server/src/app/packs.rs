//! Packs as agents and the Packs hub see them: which tools a session may run, what its briefing lists,
//! and installing / enabling / disabling packs.
use super::{emit, AppState, Error, Result};
use crate::domain::packs::{open_for, slash, Pack};
use serde_json::{json, Value};
use std::path::Path;

/// Pack tool commands a session with these @mention grants may run.
pub fn allowed_tools(packs: &[Pack], services: &[String]) -> Vec<String> {
    packs.iter().filter(|p| open_for(p, services)).flat_map(|p| p.tools.iter().map(|t| t.command.clone())).collect()
}

/// Built-in packs live outside the workspace: agents may read them (skills), not edit them.
pub fn read_dirs(packs: &[Pack]) -> Vec<String> {
    let mut dirs: Vec<String> = packs.iter().filter(|p| !p.private).filter_map(|p| p.dir.parent().map(slash)).collect();
    dirs.dedup();
    dirs
}

/// The skills + tools part of an agent's first-turn briefing. Gated tools the session wasn't given are listed
/// with the mention they need, so the agent can tell the user what to say.
pub fn briefing(packs: &[Pack], services: &[String]) -> String {
    let mut skills = String::new();
    let mut tools = String::new();
    for p in packs {
        for s in &p.skills {
            skills += &format!("- {} ({}): {}\n", s.name, slash(&s.file), s.description);
        }
        for t in &p.tools {
            match (&p.mention, open_for(p, services)) {
                (Some(m), false) => tools += &format!("- {}: only when the user mentions @{m}. {}\n", t.name, t.description),
                _ => tools += &format!("- {}: `{}` {}\n", t.name, t.command, t.description),
            }
        }
    }
    format!(
        "Skills (read the matching SKILL.md before acting; it may call a tool by its file name):\n{skills}\
         Tools: the only scripts you may run, with exactly these commands plus arguments:\n{tools}"
    )
}

/// @mentions that open a pack's tools (e.g. "drive"), for the services list. Active packs only.
pub fn mentions(s: &AppState) -> Vec<String> {
    let mut m: Vec<String> = crate::infra::packs::scan(&s.ws).into_iter().filter_map(|p| p.mention).collect();
    m.dedup();
    m
}

/// GET /skills: every pack's skills for the Skills/Packs hub. Active packs only.
pub fn skills(s: &AppState) -> Value {
    let out: Vec<Value> = crate::infra::packs::scan(&s.ws)
        .iter()
        .flat_map(|p| {
            p.skills.iter().map(move |sk| {
                json!({ "id": format!("skill-{}", sk.name), "name": sk.name, "description": sk.description, "pack": p.name, "private": p.private })
            })
        })
        .collect();
    json!({ "skills": out })
}

/// GET /packs: all packs (enabled and disabled) with their skills, tools, and metadata.
pub fn list(s: &AppState) -> Value {
    let packs = crate::infra::packs::scan_all(&s.ws);
    json!({ "packs": packs })
}

/// Enables or disables a pack.
pub fn set_enabled(s: &AppState, name: &str, enabled: bool) -> Result<Value> {
    let pack = crate::infra::packs::set_enabled(&s.ws, name, enabled).map_err(Error::Bad)?;
    emit(s, json!({ "type": "packs" }));
    Ok(json!({ "pack": pack }))
}

/// Inspects a pack from git or a folder to preview its skills and tools before installing.
pub async fn inspect(_s: &AppState, source: &str, target: &str) -> Result<Value> {
    let pack = crate::infra::packs::inspect(source, target).await.map_err(Error::Bad)?;
    Ok(json!({ "pack": pack }))
}

/// Installs a pack from a git repo URL or a local folder.
pub async fn install(s: &AppState, source: &str, target: &str, name: Option<&str>) -> Result<Value> {
    let pack = match source {
        "git" => crate::infra::packs::install_git(&s.ws, target, name).await.map_err(Error::Bad)?,
        "folder" => crate::infra::packs::install_folder(&s.ws, Path::new(target), name).map_err(Error::Bad)?,
        _ => return Err(Error::Bad("Invalid source: must be 'git' or 'folder'".into())),
    };
    emit(s, json!({ "type": "packs" }));
    Ok(json!({ "pack": pack }))
}

/// Deletes a private pack from the workspace.
pub fn delete(s: &AppState, name: &str) -> Result<Value> {
    crate::infra::packs::delete_pack(&s.ws, name).map_err(Error::Bad)?;
    emit(s, json!({ "type": "packs" }));
    Ok(json!({ "deleted": name }))
}

/// Returns the configuration schema and connection status for a pack.
pub fn get_config(s: &AppState, name: &str) -> Result<Value> {
    let pack = crate::infra::packs::scan_all(&s.ws).into_iter().find(|p| p.name == name).ok_or_else(|| Error::NotFound(format!("Pack '{name}' not found")))?;
    let cfg = pack.config.ok_or_else(|| Error::Bad(format!("Pack '{name}' does not require configuration")))?;
    Ok(serde_json::to_value(&cfg).unwrap_or_default())
}

/// Saves credentials / configuration for a pack (validating credentials live if supported).
pub async fn save_config(s: &AppState, name: &str, body: &Value) -> Result<Value> {
    let res = crate::infra::packs::save_pack_config(&s.ws, name, body).await.map_err(Error::Bad)?;
    emit(s, json!({ "type": "packs" }));
    Ok(res)
}

/// Disconnects / removes credentials for a pack.
pub fn delete_config(s: &AppState, name: &str) -> Result<Value> {
    crate::infra::packs::delete_pack_config(&s.ws, name).map_err(Error::Bad)?;
    emit(s, json!({ "type": "packs" }));
    Ok(json!({ "disconnected": name }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::packs::Tool;

    #[test]
    fn gated_tools_need_their_mention() {
        let tool = |n: &str| Tool { name: n.into(), description: "does it".into(), command: format!("powershell -NoProfile -File C:/p/{n}") };
        let open = Pack { name: "git".into(), dir: "C:/r/packs/git".into(), private: false, mention: None, skills: vec![], tools: vec![tool("git.ps1")], ..Default::default() };
        let gated = Pack { name: "campus".into(), dir: "C:/ws/packs/campus".into(), private: true, mention: Some("campus".into()), skills: vec![], tools: vec![tool("campus.ps1")], ..Default::default() };
        let packs = [open, gated];
        assert_eq!(allowed_tools(&packs, &[]).len(), 1);
        assert_eq!(allowed_tools(&packs, &["campus".into()]).len(), 2);
        let b = briefing(&packs, &[]);
        assert!(b.contains("`powershell -NoProfile -File C:/p/git.ps1`") && b.contains("campus.ps1: only when the user mentions @campus"));
        assert_eq!(read_dirs(&packs), vec!["C:/r/packs"]);
    }
}
