//! Settings and setup: what the user tunes, where the workspace lives, and whether the programs Relie uses are there.
use super::{e500, emit, AppState, Error, Result};
use crate::infra::{checks, cli, pandoc, settings as store};
use serde_json::{json, Value};
use std::path::Path;

/// Settings + whether setup ran (settings.json exists) + the workspace in use and the one chosen for next start.
pub fn get(s: &AppState) -> Value {
    let (_, saved) = store::load(&s.ws);
    json!({
        "settings": *s.settings.read().unwrap(),
        "firstRun": !saved,
        "workspace": s.ws.display().to_string(),
        "nextWorkspace": store::chosen_workspace().map(|p| p.display().to_string()),
    })
}

/// Applies a partial update ({workMin: 25, ...}) and saves it. `{}` just saves: that's how setup finishes.
pub fn update(s: &AppState, patch: &Value) -> Result<Value> {
    let next = s.settings.read().unwrap().merged(patch).map_err(Error::Bad)?;
    store::save(&s.ws, &next).map_err(e500)?;
    *s.settings.write().unwrap() = next;
    emit(s, json!({ "type": "settings" }));
    Ok(get(s))
}

/// Uses another folder as the workspace from the next start. A missing or empty folder gets a fresh workspace from
/// the template; an existing workspace is used as it is. The current one stays where it is, untouched.
pub fn choose_workspace(s: &AppState, path: &str) -> Result<Value> {
    let p = Path::new(path.trim().trim_matches('"'));
    if !p.is_absolute() {
        return Err(Error::Bad(r"Write the folder in full, e.g. C:\Users\you\Documents\Relie".into()));
    }
    let empty = std::fs::read_dir(p).map(|mut d| d.next().is_none()).unwrap_or(true);
    if empty {
        store::copy_tree(&store::template_dir(), p).map_err(e500)?;
    } else if !p.join("relie.db").exists() && !p.join("settings.json").exists() && !p.join("library").exists() {
        return Err(Error::Bad("That folder has other files in it: pick an empty folder or an existing Relie workspace".into()));
    }
    store::choose_workspace(p).map_err(e500)?;
    let _ = s; // the switch happens on restart; this server keeps serving the current workspace
    Ok(json!({ "nextWorkspace": p.display().to_string(), "restart": true }))
}

struct Check {
    name: &'static str,
    /// Without it Relie can't run agents.
    required: bool,
    what: &'static str,
    install: &'static str,
}

const CHECKS: &[Check] = &[
    Check { name: "claude", required: true, what: "Runs the agents (with @agentclientprotocol/claude-agent-acp)", install: "npm install -g @anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp, then run `claude` once to log in" },
    Check { name: "git", required: false, what: "The git plugin (linked repos) and installing plugins", install: "winget install Git.Git" },
    Check { name: "python", required: false, what: "PDF text and unlocking (documents plugin)", install: "winget install Python.Python.3.12, then: pip install pymupdf requests" },
    Check { name: "pandoc", required: false, what: "Converting documents and previewing Word files", install: "winget install JohnMacFarlane.Pandoc" },
    Check { name: "typst", required: false, what: "Typst documents (reports) to PDF/Word", install: "winget install Typst.Typst" },
    Check { name: "ffmpeg", required: false, what: "Audio/video media conversion", install: "winget install Gyan.FFmpeg" },
];

/// Which programs are installed (and their versions). Python also needs the pymupdf module.
pub async fn checks() -> Value {
    let mut out = Vec::new();
    for c in CHECKS {
        let found = match c.name {
            "claude" => checks::version(&cli::claude_bin(), &["--version"]).await,
            "pandoc" => checks::version(&pandoc::pandoc_bin(), &["--version"]).await,
            "python" => match checks::version("python", &["--version"]).await {
                Some(v) if checks::version("python", &["-c", "import pymupdf"]).await.is_some() => Some(v),
                Some(v) => Some(format!("{v} (pymupdf missing: pip install pymupdf requests)")),
                None => None,
            },
            "ffmpeg" => checks::version("ffmpeg", &["-version"]).await,
            other => checks::version(other, &["--version"]).await,
        };
        out.push(json!({ "name": c.name, "required": c.required, "what": c.what, "install": c.install, "found": found }));
    }
    json!({ "checks": out })
}

/// One tiny prompt through the claude CLI: proves it's installed and logged in.
pub async fn test_claude() -> Result<Value> {
    checks::claude_answers(&cli::claude_bin()).await.map_err(|e| Error::Upstream(format!("claude didn't answer: {e}")))?;
    Ok(json!({ "ok": true }))
}
