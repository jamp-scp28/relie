//! Packs as agents and the Skills hub see them: which tools a session may run, what its briefing lists.
use super::AppState;
use crate::domain::packs::{open_for, slash, Pack};
use serde_json::{json, Value};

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

/// @mentions that open a pack's tools (e.g. "drive"), for the services list.
pub fn mentions(s: &AppState) -> Vec<String> {
    let mut m: Vec<String> = crate::infra::packs::scan(&s.ws).into_iter().filter_map(|p| p.mention).collect();
    m.dedup();
    m
}

/// GET /skills: every pack's skills for the Skills hub.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::packs::Tool;

    #[test]
    fn gated_tools_need_their_mention() {
        let tool = |n: &str| Tool { name: n.into(), description: "does it".into(), command: format!("powershell -NoProfile -File C:/p/{n}") };
        let open = Pack { name: "git".into(), dir: "C:/r/packs/git".into(), private: false, mention: None, skills: vec![], tools: vec![tool("git.ps1")] };
        let gated = Pack { name: "campus".into(), dir: "C:/ws/packs/campus".into(), private: true, mention: Some("campus".into()), skills: vec![], tools: vec![tool("campus.ps1")] };
        let packs = [open, gated];
        assert_eq!(allowed_tools(&packs, &[]).len(), 1);
        assert_eq!(allowed_tools(&packs, &["campus".into()]).len(), 2);
        let b = briefing(&packs, &[]);
        assert!(b.contains("`powershell -NoProfile -File C:/p/git.ps1`") && b.contains("campus.ps1: only when the user mentions @campus"));
        assert_eq!(read_dirs(&packs), vec!["C:/r/packs"]);
    }
}
