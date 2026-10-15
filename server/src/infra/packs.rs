//! Finds packs on disk: every folder in relie/packs (built-in) and workspace/packs (private).
use crate::domain::packs::{command_for, field, mention, tool_description, Pack, Skill, Tool};
use std::path::{Path, PathBuf};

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
        skills.push(Skill { name, description: field(&md, "Description").unwrap_or_else(|| "Operational skill".into()), file });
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
    Pack { name: dir.file_name().unwrap_or_default().to_string_lossy().to_string(), dir, private, mention: gate, skills, tools }
}

/// Built-in packs first, then the workspace's. Read fresh each time: dropping a folder in needs no restart.
pub fn scan(ws: &Path) -> Vec<Pack> {
    let mut out: Vec<Pack> = sorted(&builtin_dir()).iter().filter(|d| d.is_dir()).map(|d| read_pack(d, false)).collect();
    out.extend(sorted(&ws.join("packs")).iter().filter(|d| d.is_dir()).map(|d| read_pack(d, true)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
        std::fs::remove_dir_all(&root).unwrap();
    }
}
