//! The agent CLIs (claude, agy): where they live, how their ACP servers are started, and which MCP servers claude knows.
use crate::domain::agents::parse_mcp_health;
use std::{path::Path, process::Stdio};
use tokio::process::Command;

/// Env for the CLI runs Relie makes in the background (quota poll every 10 min, MCP health, dedup, install checks):
/// no self-update. Left on, agy's update check rewrites its install folder and now and then starts a helper with
/// its own console, which Windows 11 hands to Windows Terminal: a terminal window flashing up out of nowhere.
/// agy only honours the exact value "true" ("1" and "TRUE" are ignored: it logs "Spawned background update process").
pub const NO_SELF_UPDATE: [(&str, &str); 2] = [("AGY_CLI_DISABLE_AUTO_UPDATE", "true"), ("DISABLE_AUTOUPDATER", "1")];

/// What a claude session may use beyond the basics: MCP servers, plugin tool commands, folders it may read.
#[derive(Default)]
pub struct Grants {
    pub mcp: Vec<String>,
    pub tools: Vec<String>,
    pub read: Vec<String>,
}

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

/// The Claude ACP adapter (`@agentclientprotocol/claude-agent-acp`): returns `(binary, initial_args)`.
/// On Windows, when installed via npm (`%APPDATA%\npm\node_modules\@agentclientprotocol\claude-agent-acp\dist\index.js`),
/// spawning `node <index.js>` directly avoids `cmd.exe` shim orphan processes under `CREATE_NO_WINDOW` + `kill_on_drop`.
pub fn claude_acp_cmd() -> (String, Vec<String>) {
    if let Ok(p) = std::env::var("CLAUDE_ACP_PATH") {
        return (p, Vec::new());
    }
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let npm_entry = Path::new(&env("APPDATA"))
        .join("npm")
        .join("node_modules")
        .join("@agentclientprotocol")
        .join("claude-agent-acp")
        .join("dist")
        .join("index.js");
    if npm_entry.is_file() {
        return ("node".into(), vec![npm_entry.display().to_string()]);
    }
    let bin_candidates = [
        Path::new(&env("USERPROFILE")).join(".local").join("bin").join("claude-agent-acp.exe"),
        Path::new(&env("APPDATA")).join("npm").join("claude-agent-acp.cmd"),
    ];
    for c in bin_candidates {
        if c.is_file() {
            return (c.display().to_string(), Vec::new());
        }
    }
    ("claude-agent-acp".into(), Vec::new())
}

/// Returns `(binary, args)` to launch an ACP server process for `engine` ("claude" or "agy").
pub fn acp_command(engine: &str, dirs: &[String], permission_mode: Option<&str>) -> Option<(String, Vec<String>)> {
    match engine {
        "agy" => {
            let mut args = vec!["acp".to_string()];
            // agy has no --allowedTools list or auto-classifier mode, so only an explicit bypass skips its prompts;
            // every other mode routes permission requests through ACP to Relie's approval cards.
            if permission_mode == Some("bypassPermissions") {
                args.push("--dangerously-skip-permissions".into());
            }
            for d in dirs {
                args.extend(["--add-dir".into(), d.clone()]);
            }
            Some((agy_bin(), args))
        }
        "claude" => Some(claude_acp_cmd()),
        _ => None,
    }
}

/// Claude in Chrome's MCP server name; granted by @chrome.
pub const CHROME: &str = "claude-in-chrome";

/// Ask claude which MCP servers are configured and whether each is connected (`None`) or not (`Some(status)`, e.g.
/// "Needs authentication"). Takes a few seconds for health checks.
pub async fn discover_mcp() -> Vec<(String, Option<String>)> {
    let out = Command::new(claude_bin()).args(["mcp", "list"]).envs(NO_SELF_UPDATE).creation_flags(crate::infra::os::NO_WINDOW).stdin(Stdio::null()).output().await;
    match out {
        // Claude in Chrome is built into claude (--chrome), so `mcp list` never shows it.
        Ok(o) => parse_mcp_health(&String::from_utf8_lossy(&o.stdout)).into_iter().chain([(CHROME.into(), None)]).collect(),
        Err(e) => {
            eprintln!("[relie] couldn't list MCP servers: {e}");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_command_per_engine() {
        let (agy_exe, agy_args) = acp_command("agy", &["C:/repo".into()], Some("bypassPermissions")).unwrap();
        assert!(!agy_exe.is_empty());
        assert_eq!(agy_args[0], "acp");
        assert!(agy_args.contains(&"--dangerously-skip-permissions".to_string()));
        assert!(agy_args.windows(2).any(|w| w == ["--add-dir", "C:/repo"]));

        for mode in [Some("acceptEdits"), Some("auto"), Some("plan"), None] {
            let (_, agy_args) = acp_command("agy", &[], mode).unwrap();
            assert!(!agy_args.contains(&"--dangerously-skip-permissions".to_string()), "{mode:?}");
        }

        let (_, agy_manual) = acp_command("agy", &[], Some("default")).unwrap();
        assert_eq!(agy_manual, vec!["acp".to_string()]);

        let (claude_exe, _) = acp_command("claude", &["C:/repo".into()], Some("acceptEdits")).unwrap();
        assert!(!claude_exe.is_empty());

        assert!(acp_command("nope", &[], None).is_none());
    }
}
