//! Plugins: folders Relie loads as it finds them, no manifest. A plugin is any folder with
//!   skills/<name>/SKILL.md   instructions agents read ("**Description:**" line = what the Skills hub shows)
//!   tools/<file>.ps1 | .py    the only scripts agents may run (the first comment line describes the tool)
//! Built-in plugins live in relie/plugins (public); your own in workspace/plugins (private).
//! A "**Mention:** @name" line in any of a plugin's skills gates its tools: they're allowed only in sessions whose
//! prompt mentioned @name (e.g. @drive).
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub file: PathBuf,
    /// Optional context/project keywords (`**Contexts:**` or frontmatter `contexts:` / `projects:`)
    /// that restrict when this skill is listed in an agent's briefing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contexts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub description: String,
    /// What the agent runs (and what the allow rule matches), arguments follow.
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigField {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(rename = "type", default = "default_text")]
    pub field_type: String,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help_url: Option<String>,
}

fn default_text() -> String {
    "text".into()
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfigSchema {
    pub secret: String,
    #[serde(default)]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub fields: Vec<ConfigField>,
    #[serde(default)]
    pub configured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_info: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plugin {
    pub name: String,
    pub dir: PathBuf,
    /// From workspace/plugins: personal, never in the public repo.
    pub private: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_builtin")]
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ref_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub mention: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<PluginConfigSchema>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_path: Option<String>,
    #[serde(default)]
    pub map_stale: bool,
    pub skills: Vec<Skill>,
    pub tools: Vec<Tool>,
}

fn default_true() -> bool {
    true
}

fn default_builtin() -> String {
    "builtin".into()
}

impl Default for Plugin {
    fn default() -> Self {
        Self {
            name: String::new(),
            dir: PathBuf::new(),
            private: false,
            enabled: true,
            source: "builtin".into(),
            ref_url: None,
            installed_at: None,
            description: None,
            version: None,
            mention: None,
            config: None,
            map_path: None,
            map_stale: false,
            skills: Vec::new(),
            tools: Vec::new(),
        }
    }
}

impl Plugin {
    /// Workspace-relative path where this plugin's code map lives.
    pub fn map_rel_path(&self) -> String {
        format!("maps/plugins/{}/CODEMAP.md", self.name)
    }

    /// True when the plugin's code map exists under `ws` and at least one file in `self.dir` is newer than it.
    pub fn is_map_stale(&self, ws: &Path) -> bool {
        self.is_map_file_stale(&ws.join(self.map_rel_path()))
    }

    /// True when `map_file` exists and at least one file in `self.dir` is newer than it.
    pub fn is_map_file_stale(&self, map_file: &Path) -> bool {
        let Ok(map_mtime) = std::fs::metadata(map_file).and_then(|m| m.modified()) else {
            return false;
        };
        newest_mtime(&self.dir).is_some_and(|src_mtime| src_mtime > map_mtime)
    }
}

fn newest_mtime(dir: &Path) -> Option<std::time::SystemTime> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut latest: Option<std::time::SystemTime> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(name.as_ref(), ".git" | "node_modules" | "target" | "__pycache__" | ".venv") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let mtime = if meta.is_dir() { newest_mtime(&path) } else { meta.modified().ok() };
        if let Some(t) = mtime {
            latest = Some(latest.map_or(t, |cur| cur.max(t)));
        }
    }
    latest
}

/// Forward slashes: the same string works in prompts, allow rules and both shells.
pub fn slash(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

/// The command for a tool file; None for files that aren't tools.
/// The path is double-quoted only when it has whitespace (e.g. the per-machine install in `C:/Program Files`), so
/// commands and allow rules for space-free paths stay unchanged. Parse them back with [`split_command`].
pub fn command_for(file: &Path) -> Option<String> {
    let p = slash(file);
    let p = if p.chars().any(char::is_whitespace) { format!("\"{p}\"") } else { p };
    match file.extension()?.to_str()? {
        "ps1" => Some(format!("powershell -NoProfile -File {p}")),
        "py" => Some(format!("python {p}")),
        _ => None,
    }
}

/// Splits a tool command into program and arguments: whitespace-separated, with "double-quoted" words kept whole.
pub fn split_command(command: &str) -> Vec<String> {
    let (mut words, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in command.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any {
                    words.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        words.push(cur);
    }
    words
}

/// The value of a "**Key:**" line in a SKILL.md.
pub fn field(md: &str, key: &str) -> Option<String> {
    let tag = format!("**{key}:**");
    md.lines().find_map(|l| l.split_once(tag.as_str()).map(|(_, v)| v.trim().to_string())).filter(|v| !v.is_empty())
}

/// A `key: value` line in a SKILL.md's YAML frontmatter (Claude Code's format).
pub fn frontmatter(md: &str, key: &str) -> Option<String> {
    let body = md.strip_prefix("---")?.split("
---").next()?;
    let tag = format!("{key}:");
    let mut lines = body.lines().skip_while(|l| !l.starts_with(tag.as_str()));
    let v = lines.next()?[tag.len()..].trim();
    // `key: >` / `key: |`: the value is the indented lines that follow
    let v = if v.starts_with(['>', '|']) {
        lines.take_while(|l| l.starts_with([' ', '\t'])).map(str::trim).collect::<Vec<_>>().join(" ")
    } else {
        v.trim_matches('"').to_string()
    };
    Some(v).filter(|v| !v.is_empty())
}

/// "@Drive" / "drive" → "drive".
pub fn mention(md: &str) -> Option<String> {
    field(md, "Mention").map(|m| m.trim_start_matches('@').to_ascii_lowercase())
}

/// Optional context keywords from `**Contexts:**` / `**Projects:**` or YAML frontmatter `contexts:` / `projects:`.
pub fn contexts(md: &str) -> Vec<String> {
    let raw = field(md, "Contexts")
        .or_else(|| field(md, "Projects"))
        .or_else(|| frontmatter(md, "contexts"))
        .or_else(|| frontmatter(md, "projects"));
    let Some(raw) = raw else { return Vec::new() };
    raw.trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\'').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A tool's description: its first comment line (# ... in PowerShell, the docstring's first line in Python).
pub fn tool_description(text: &str) -> String {
    text.lines()
        .map(|l| l.trim().trim_start_matches('#').trim().trim_start_matches("\"\"\"").trim())
        .find(|l| !l.is_empty() && !l.starts_with("import") && !l.starts_with("param"))
        .unwrap_or("")
        .to_string()
}

/// A tool's usage: its leading comment block (`#` lines in PowerShell, the module docstring in Python), which is
/// where Relie tools document their commands and arguments. Capped so a long header can't flood a tool list.
pub fn tool_usage(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let usage = if let Some(rest) = text.strip_prefix("\"\"\"") {
        rest.split("\"\"\"").next().unwrap_or("").trim().to_string()
    } else {
        let lines: Vec<&str> = text
            .lines()
            .take_while(|l| l.trim_start().starts_with('#'))
            .map(|l| l.trim_start().trim_start_matches('#').trim_end())
            .map(|l| l.strip_prefix(' ').unwrap_or(l))
            .collect();
        lines.join("\n").trim().to_string()
    };
    match usage.char_indices().nth(2000) {
        Some((i, _)) => format!("{}…", &usage[..i]),
        None => usage,
    }
}

/// The script a tool's command runs (its last word: plugin paths have no spaces, see `command_for`).
pub fn tool_file(command: &str) -> Option<&str> {
    let c = command.trim_end();
    match c.strip_suffix('"') {
        Some(rest) => rest.rfind('"').map(|i| &rest[i + 1..]),
        None => c.split_whitespace().last(),
    }
}

/// The name a plugin tool has on the Relie MCP: `plugin_<file stem>` (music.ps1 → plugin_music), limited to the
/// characters MCP tool names allow.
pub fn mcp_name(tool: &Tool) -> String {
    let stem = Path::new(&tool.name).file_stem().and_then(|s| s.to_str()).unwrap_or(&tool.name);
    let clean: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    format!("plugin_{clean}")
}

/// Whether a session that was granted `services` (@mentions) may use this plugin's tools.
/// Built-in tools are approved and globally open for all sessions; private plugins in workspace/plugins
/// can still be gated by a mention if they specify one.
pub fn open_for(plugin: &Plugin, services: &[String]) -> bool {
    if !plugin.private {
        return true;
    }
    match &plugin.mention {
        None => true,
        Some(m) => services.iter().any(|s| crate::domain::agents::service_alias(s).split('-').any(|p| p == m) || crate::domain::agents::service_alias(s) == *m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_skills_and_tools() {
        let md = "# Skill: Drive\n**Mention:** @Drive\n**Description:** Uploads files.\n";
        assert_eq!((mention(md).as_deref(), field(md, "Description").as_deref()), (Some("drive"), Some("Uploads files.")));
        assert_eq!(tool_description("# Safe git for agents.\n# Usage: ..."), "Safe git for agents.");
        assert_eq!(tool_description("\"\"\"Removes PDF passwords.\n\nUsage\"\"\"\nimport os"), "Removes PDF passwords.");
        assert_eq!(command_for(Path::new(r"C:\r\plugins\git\tools\git.ps1")).unwrap(), "powershell -NoProfile -File C:/r/plugins/git/tools/git.ps1");
        assert!(command_for(Path::new("notes.md")).is_none());
        // per-machine install: a path with a space is quoted, and splits/resolves back whole
        let pf = command_for(Path::new(r"C:\Program Files\Relie\plugins\music\tools\music.ps1")).unwrap();
        assert_eq!(pf, "powershell -NoProfile -File \"C:/Program Files/Relie/plugins/music/tools/music.ps1\"");
        assert_eq!(split_command(&pf), ["powershell", "-NoProfile", "-File", "C:/Program Files/Relie/plugins/music/tools/music.ps1"]);
        assert_eq!(tool_file(&pf), Some("C:/Program Files/Relie/plugins/music/tools/music.ps1"));
        assert_eq!(split_command("python  C:/p/x.py "), ["python", "C:/p/x.py"]);

        assert_eq!(tool_usage("# Control music.\n# Usage: music.ps1 <play|pause>\nparam()"), "Control music.\nUsage: music.ps1 <play|pause>");
        assert_eq!(tool_usage("\"\"\"Extracts text.\n\nUsage: x\n\"\"\"\nimport os"), "Extracts text.\n\nUsage: x");
        let t = Tool { name: "pdf.extract.py".into(), description: String::new(), command: "python C:/p/pdf.extract.py".into() };
        assert_eq!((mcp_name(&t).as_str(), tool_file(&t.command)), ("plugin_pdf_extract", Some("C:/p/pdf.extract.py")));

        let mut p = Plugin { name: "campus".into(), dir: "x".into(), private: true, mention: Some("campus".into()), skills: vec![], tools: vec![], ..Default::default() };
        assert!(!open_for(&p, &[]) && open_for(&p, &["campus".into()]));
        p.mention = Some("drive".into());
        assert!(open_for(&p, &["claude_ai_Google_Drive".into()]) && !open_for(&p, &["jira".into()]));

        assert_eq!(contexts("# Skill\n**Contexts:** Alpha, Beta\n"), vec!["alpha", "beta"]);
        assert_eq!(contexts("---\nname: s\ncontexts: [\"finance\", stocks]\n---\n"), vec!["finance", "stocks"]);
        assert!(contexts("# Skill\n**Description:** General\n").is_empty());
    }

    #[test]
    fn plugin_map_rel_path_and_staleness() {
        use std::time::{Duration, SystemTime};

        let root = std::env::temp_dir().join(format!("relie-plugin-map-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ws = root.join("ws");
        let plugin_dir = root.join("plugins").join("demo");
        std::fs::create_dir_all(plugin_dir.join("tools")).unwrap();

        let src_file = plugin_dir.join("tools").join("run.py");
        std::fs::write(&src_file, "# demo\n").unwrap();

        let p = Plugin { name: "demo".into(), dir: plugin_dir.clone(), ..Default::default() };
        assert_eq!(p.map_path, None);
        assert!(!p.map_stale);
        assert_eq!(p.map_rel_path(), "maps/plugins/demo/CODEMAP.md");
        // No map file yet -> not stale.
        assert!(!p.is_map_stale(&ws));

        let map_file = ws.join(p.map_rel_path());
        std::fs::create_dir_all(map_file.parent().unwrap()).unwrap();
        std::fs::write(&map_file, "# map\n").unwrap();

        let now = SystemTime::now();
        let older = now - Duration::from_secs(60);
        let newer = now + Duration::from_secs(60);

        // Source is older than map -> fresh.
        std::fs::File::options().write(true).open(&src_file).unwrap().set_modified(older).unwrap();
        std::fs::File::options().write(true).open(&map_file).unwrap().set_modified(now).unwrap();
        assert!(!p.is_map_stale(&ws));

        // Source is newer than map -> stale.
        std::fs::File::options().write(true).open(&src_file).unwrap().set_modified(newer).unwrap();
        assert!(p.is_map_stale(&ws));

        let _ = std::fs::remove_dir_all(&root);
    }
}
