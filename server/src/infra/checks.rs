//! Is a program installed? Runs it with a version flag (10 s at most) and keeps the first line it prints.
use std::time::Duration;
use tokio::process::Command;

pub async fn version(bin: &str, args: &[&str]) -> Option<String> {
    let run = Command::new(bin).args(args).envs(crate::infra::cli::NO_SELF_UPDATE).creation_flags(crate::infra::os::NO_WINDOW).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(10), run).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    let text = if out.stdout.is_empty() { out.stderr } else { out.stdout };
    Some(String::from_utf8_lossy(&text).lines().next().unwrap_or("").trim().to_string())
}

/// Runs claude with a one-word prompt: proves the CLI is installed *and* logged in.
pub async fn claude_answers(bin: &str) -> Result<(), String> {
    let run = Command::new(bin).args(["-p", "Reply with the single word: ok"]).envs(crate::infra::cli::NO_SELF_UPDATE).creation_flags(crate::infra::os::NO_WINDOW).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(90), run).await.map_err(|_| "claude didn't answer within 90 s".to_string())?.map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    if out.status.success() && text.contains("ok") {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { text.trim().chars().take(300).collect() } else { err.chars().take(300).collect() })
    }
}
