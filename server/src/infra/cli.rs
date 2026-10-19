//! The agent CLIs (claude, agy): where they live, how they're started, which MCP servers claude knows.
use crate::domain::agents::{claude_tools, parse_mcp_list};
use std::{path::Path, process::Stdio};
use tokio::process::{Child, Command};

/// What a claude session may use beyond the basics: MCP servers, pack tool commands, folders it may read.
/// `ask`: an --mcp-config JSON for Relie's permission-prompt server; anything that would prompt goes to the user.
#[derive(Default)]
pub struct Grants {
    pub mcp: Vec<String>,
    pub tools: Vec<String>,
    pub read: Vec<String>,
    pub ask: Option<String>,
}

/// Relie's permission-prompt tool: MCP server "relie", tool "approve" (api/http/approvals.rs).
pub const ASK_TOOL: &str = "mcp__relie__approve";

/// The claude binary: CLAUDE_PATH, else the native installer's (~/.local/bin), else npm's (behind the claude.cmd
/// shim), else whatever `claude.exe` is on PATH.
pub fn claude_bin() -> String {
    if let Ok(p) = std::env::var("CLAUDE_PATH") {
        return p;
    }
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let candidates = [
        Path::new(&env("USERPROFILE")).join(".local").join("bin").join("claude.exe"),
        Path::new(&env("APPDATA")).join("npm").join("node_modules").join("@anthropic-ai").join("claude-code").join("bin").join("claude.exe"),
    ];
    candidates.into_iter().find(|c| c.is_file()).map_or_else(|| "claude".into(), |c| c.display().to_string())
}

/// The agy binary: AGY_PATH, else the native installer's (%LOCALAPPDATA%\agy\bin\agy.exe or ~/.local/bin/agy.exe),
/// else `agy.exe` on PATH (explicit `.exe` avoids any `.cmd` shim).
pub fn agy_bin() -> String {
    if let Ok(p) = std::env::var("AGY_PATH") {
        return p;
    }
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let candidates = [
        Path::new(&env("LOCALAPPDATA")).join("agy").join("bin").join("agy.exe"),
        Path::new(&env("USERPROFILE")).join(".local").join("bin").join("agy.exe"),
    ];
    candidates.into_iter().find(|c| c.is_file()).map_or_else(|| "agy.exe".into(), |c| c.display().to_string())
}

/// Claude in Chrome's MCP server name; granted by @chrome.
pub const CHROME: &str = "claude-in-chrome";

/// Ask claude which MCP servers are configured (runs once at startup; takes a few seconds for health checks).
pub async fn discover_mcp() -> Vec<String> {
    let out = Command::new(claude_bin()).args(["mcp", "list"]).creation_flags(crate::infra::os::NO_WINDOW).stdin(Stdio::null()).output().await;
    match out {
        // Claude in Chrome is built into claude (--chrome), so `mcp list` never shows it.
        Ok(o) => parse_mcp_list(&String::from_utf8_lossy(&o.stdout)).into_iter().chain([CHROME.into()]).collect(),
        Err(e) => {
            eprintln!("[relie] couldn't list MCP servers: {e}");
            Vec::new()
        }
    }
}

/// (binary, args). `resume` continues an earlier CLI conversation; `dirs` are linked folders the agent may use;
/// `grants`: what a claude agent may use (agy runs unrestricted); `permission_mode`: "acceptEdits" (default), "auto" or "bypassPermissions";
/// `model`: optional `--model` passed to the CLI.
pub fn engine_cmd(
    engine: &str,
    prompt: &str,
    resume: Option<&str>,
    dirs: &[String],
    grants: &Grants,
    permission_mode: Option<&str>,
    model: Option<&str>,
) -> Option<(String, Vec<String>)> {
    let mut args: Vec<String> = vec!["-p".into(), prompt.into(), "--output-format".into(), "stream-json".into()];
    if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("default")) {
        args.extend(["--model".into(), m.into()]);
    }
    // Both CLIs take --add-dir. It must come before claude's variadic --allowedTools.
    for d in dirs {
        args.extend(["--add-dir".into(), d.clone()]);
    }
    let bin = match engine {
        "agy" => {
            args.push("--dangerously-skip-permissions".into());
            if let Some(id) = resume {
                args.extend(["--conversation".into(), id.into()]);
            }
            agy_bin()
        }
        "claude" => {
            // auto: Claude's classifier approves or refuses each action itself (works where an org policy blocks bypass).
            let perm = match permission_mode {
                Some(m @ ("auto" | "bypassPermissions")) => m,
                _ => "acceptEdits",
            };
            args.extend(["--verbose".into(), "--permission-mode".into(), perm.into()]);
            if perm == "bypassPermissions" {
                args.push("--dangerously-skip-permissions".into());
            }
            // Whatever would still prompt (an org policy can force that) is asked in Relie, not silently refused.
            if let Some(cfg) = &grants.ask {
                args.extend(["--mcp-config".into(), cfg.clone(), "--permission-prompt-tool".into(), ASK_TOOL.into()]);
            }
            if let Some(id) = resume {
                args.extend(["--resume".into(), id.into()]);
            }
            if grants.mcp.iter().any(|m| m == CHROME) {
                args.push("--chrome".into());
            }
            args.push("--allowedTools".into());
            args.extend(claude_tools(&grants.mcp, &grants.tools, &grants.read));
            claude_bin()
        }
        _ => return None,
    };
    Some((bin, args))
}

/// Starts an agent CLI in the workspace. RELIE_LINKS hands the git/pdf tools exactly the folders it was given;
/// RELIE_PORT + RELIE_TOKEN let pack tools call Relie's API.
/// AGY_CLI_DISABLE_AUTO_UPDATE=1 stops agy from spawning `agy.exe --bg-updater` with DETACHED_PROCESS (0x8), which
/// detaches from our hidden CREATE_NO_WINDOW console and flashes a visible console window when it runs `agy --version`.
pub fn spawn(bin: &str, args: Vec<String>, links_env: &str, ws: &Path, port: u16, token: &str) -> Result<Child, String> {
    Command::new(bin)
        .args(args)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        .env("RELIE_LINKS", links_env)
        .env("RELIE_PORT", port.to_string())
        .env("RELIE_TOKEN", token)
        .current_dir(ws)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Failed to start {bin}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_flags_per_engine() {
        let none = Grants::default();
        let (_, a) = engine_cmd("agy", "hi", Some("c1"), &[], &none, None, Some("gemini-4-argon-high")).unwrap();
        assert!(a.windows(2).any(|w| w == ["--conversation", "c1"]));
        assert!(a.windows(2).any(|w| w == ["--model", "gemini-4-argon-high"]));
        let grants = Grants {
            mcp: vec!["jira".into()],
            tools: vec!["python C:/r/packs/documents/tools/pdf_unlock.py".into()],
            read: vec!["C:/r/packs".into()],
            ask: Some("{}".into()),
        };
        let (_, c) = engine_cmd("claude", "hi", Some("s1"), &["C:/repo".into()], &grants, None, Some("opus")).unwrap();
        assert!(c.contains(&"mcp__jira".to_string()));
        assert!(c.contains(&"PowerShell(python -I C:/r/packs/documents/tools/pdf_unlock.py:*)".to_string()));
        assert!(c.contains(&"Read(//c/r/packs/**)".to_string()));
        assert!(c.windows(2).any(|w| w == ["--model", "opus"]));
        // linked dir lands before the variadic --allowedTools list, which stays last
        let add = c.iter().position(|x| x == "--add-dir").unwrap();
        let tools = c.iter().position(|x| x == "--allowedTools").unwrap();
        assert!(add < tools && c[add + 1] == "C:/repo");
        assert!(c.windows(2).any(|w| w == ["--resume", "s1"]));
        assert!(c.windows(2).any(|w| w == ["--permission-mode", "acceptEdits"]));
        assert!(c.windows(4).any(|w| w == ["--mcp-config", "{}", "--permission-prompt-tool", ASK_TOOL]));
        assert!(c.iter().position(|x| x == "--mcp-config").unwrap() < tools);
        let (_, auto) = engine_cmd("claude", "hi", None, &[], &none, Some("auto"), None).unwrap();
        assert!(auto.windows(2).any(|w| w == ["--permission-mode", "auto"]) && !auto.contains(&"--mcp-config".to_string()));
        let (_, odd) = engine_cmd("claude", "hi", None, &[], &none, Some("plan"), None).unwrap();
        assert!(odd.windows(2).any(|w| w == ["--permission-mode", "acceptEdits"]));

        // bypassPermissions passes --dangerously-skip-permissions
        let (_, bypass) = engine_cmd("claude", "hi", None, &[], &none, Some("bypassPermissions"), None).unwrap();
        assert!(bypass.contains(&"--dangerously-skip-permissions".to_string()));
        assert!(!bypass.contains(&"--model".to_string()));

        assert!(engine_cmd("nope", "hi", None, &[], &none, None, None).is_none());
    }
}
