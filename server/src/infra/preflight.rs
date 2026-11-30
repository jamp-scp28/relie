//! Batch/PR preflight checks: git diff summary, optional verification command, and optional FlowMap delta.
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// Default timeout for `verify_cmd` (2 minutes).
pub const DEFAULT_VERIFY_TIMEOUT: Duration = Duration::from_secs(120);
/// Default timeout for `flowmap delta` (60 seconds).
pub const DEFAULT_FLOWMAP_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum number of trailing lines kept from `verify_cmd` output.
pub const DEFAULT_TAIL_LINES: usize = 80;
/// Maximum character budget for `verify_cmd` output tail.
pub const MAX_TAIL_CHARS: usize = 8192;

/// Per-file diff statistics from `git diff --numstat`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileNumstat {
    pub path: String,
    pub insertions: Option<u64>,
    pub deletions: Option<u64>,
    pub is_binary: bool,
}

/// Outcome of running the optional verification command.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyResult {
    pub command: String,
    pub passed: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub output_tail: String,
}

/// A single hazard parsed from FlowMap's `PR_DELTA.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowmapHazard {
    pub severity: String,
    pub flow_id: String,
    pub description: String,
    pub recommendation: String,
}

/// Outcome of running `flowmap delta --against <base> --pr`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowmapResult {
    pub available: bool,
    pub succeeded: bool,
    pub pr_delta_path: Option<String>,
    pub pr_delta_md: Option<String>,
    pub hazards: Vec<FlowmapHazard>,
    pub error: Option<String>,
}

/// Raw preflight data collected before a review/merge gate.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawPreflight {
    pub changed_files: Vec<String>,
    pub numstat: Vec<FileNumstat>,
    pub insertions: u64,
    pub deletions: u64,
    pub git_error: Option<String>,
    pub verify: Option<VerifyResult>,
    pub flowmap: Option<FlowmapResult>,
}

/// Collects git diff (`--name-only` and `--numstat`), runs optional `verify_cmd` with timeout + tail,
/// and runs optional `flowmap delta --against <base_branch> --pr` (gracefully degrading if unavailable).
pub async fn run_preflight(
    repo_root: &Path,
    worktree: &Path,
    base_branch: &str,
    integration_branch: &str,
    verify_cmd: Option<&str>,
    run_flowmap: bool,
) -> RawPreflight {
    let git_dir = if !repo_root.as_os_str().is_empty() && repo_root.exists() {
        repo_root
    } else {
        worktree
    };
    let effective_dir = if !worktree.as_os_str().is_empty() && worktree.exists() {
        worktree
    } else {
        git_dir
    };

    let (changed_files, numstat, insertions, deletions, git_error) =
        collect_git_diff(git_dir, base_branch, integration_branch).await;

    let verify = match verify_cmd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(cmd) => Some(
            run_verify_cmd(
                effective_dir,
                cmd,
                DEFAULT_VERIFY_TIMEOUT,
                DEFAULT_TAIL_LINES,
                MAX_TAIL_CHARS,
            )
            .await,
        ),
        None => None,
    };

    let flowmap = if run_flowmap {
        Some(run_flowmap_delta(effective_dir, base_branch, DEFAULT_FLOWMAP_TIMEOUT).await)
    } else {
        None
    };

    RawPreflight {
        changed_files,
        numstat,
        insertions,
        deletions,
        git_error,
        verify,
        flowmap,
    }
}

async fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(crate::infra::os::NO_WINDOW);

    let out = cmd
        .output()
        .await
        .map_err(|e| format!("failed to run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

async fn collect_git_diff(
    dir: &Path,
    base_branch: &str,
    integration_branch: &str,
) -> (Vec<String>, Vec<FileNumstat>, u64, u64, Option<String>) {
    if base_branch.trim().is_empty() || integration_branch.trim().is_empty() {
        return (
            Vec::new(),
            Vec::new(),
            0,
            0,
            Some("base_branch and integration_branch must be non-empty".to_string()),
        );
    }
    let range = format!("{base_branch}..{integration_branch}");

    let changed_files = match run_git(dir, &["diff", "--name-only", &range]).await {
        Ok(out) => out
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        Err(err) => return (Vec::new(), Vec::new(), 0, 0, Some(err)),
    };

    match run_git(dir, &["diff", "--numstat", &range]).await {
        Ok(out) => {
            let numstat = parse_numstat(&out);
            let insertions = numstat.iter().filter_map(|f| f.insertions).sum();
            let deletions = numstat.iter().filter_map(|f| f.deletions).sum();
            (changed_files, numstat, insertions, deletions, None)
        }
        Err(err) => (changed_files, Vec::new(), 0, 0, Some(err)),
    }
}

/// Parses `git diff --numstat` output into structured per-file statistics.
pub fn parse_numstat(raw: &str) -> Vec<FileNumstat> {
    let mut stats = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(3, '\t');
        let (Some(add_s), Some(del_s), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let is_binary = add_s == "-" || del_s == "-";
        let insertions = if is_binary {
            None
        } else {
            add_s.parse::<u64>().ok()
        };
        let deletions = if is_binary {
            None
        } else {
            del_s.parse::<u64>().ok()
        };
        stats.push(FileNumstat {
            path: path.to_string(),
            insertions,
            deletions,
            is_binary,
        });
    }
    stats
}

async fn run_verify_cmd(
    dir: &Path,
    command: &str,
    timeout: Duration,
    tail_lines: usize,
    max_chars: usize,
) -> VerifyResult {
    let mut cmd = shell_command(command);
    cmd.current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(crate::infra::os::NO_WINDOW);

    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return VerifyResult {
                command: command.to_string(),
                passed: false,
                exit_code: None,
                timed_out: false,
                output_tail: format!("failed to spawn command: {e}"),
            };
        }
    };

    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
                (true, true) => String::new(),
                (false, true) => stdout.into_owned(),
                (true, false) => stderr.into_owned(),
                (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
            };
            VerifyResult {
                command: command.to_string(),
                passed: out.status.success(),
                exit_code: out.status.code(),
                timed_out: false,
                output_tail: tail_output(&combined, tail_lines, max_chars),
            }
        }
        Ok(Err(e)) => VerifyResult {
            command: command.to_string(),
            passed: false,
            exit_code: None,
            timed_out: false,
            output_tail: format!("failed waiting for command: {e}"),
        },
        Err(_) => VerifyResult {
            command: command.to_string(),
            passed: false,
            exit_code: None,
            timed_out: true,
            output_tail: format!("Command timed out after {}s", timeout.as_secs()),
        },
    }
}

fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", command]);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", command]);
        cmd
    }
}

/// Keeps the last `max_lines` lines of `text`, capped at `max_chars` characters from the end.
pub fn tail_output(text: &str, max_lines: usize, max_chars: usize) -> String {
    if text.is_empty() || max_lines == 0 || max_chars == 0 {
        return String::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    let mut joined = lines[start..].join("\n");
    let char_count = joined.chars().count();
    if char_count > max_chars {
        let skip = char_count - max_chars;
        joined = joined.chars().skip(skip).collect();
    }
    joined
}

async fn run_flowmap_delta(dir: &Path, base_branch: &str, timeout: Duration) -> FlowmapResult {
    if base_branch.trim().is_empty() {
        return FlowmapResult {
            available: true,
            succeeded: false,
            error: Some("base_branch is empty".to_string()),
            ..Default::default()
        };
    }

    let mut cmd = Command::new("flowmap");
    cmd.args(["delta", "--against", base_branch, "--pr"])
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(crate::infra::os::NO_WINDOW);

    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return FlowmapResult {
                available: false,
                succeeded: false,
                error: Some("flowmap binary not found in PATH".to_string()),
                ..Default::default()
            };
        }
        Err(e) => {
            return FlowmapResult {
                available: false,
                succeeded: false,
                error: Some(format!("failed to spawn flowmap: {e}")),
                ..Default::default()
            };
        }
    };

    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            return FlowmapResult {
                available: true,
                succeeded: false,
                error: Some(format!("failed waiting for flowmap: {e}")),
                ..Default::default()
            };
        }
        Err(_) => {
            return FlowmapResult {
                available: true,
                succeeded: false,
                error: Some(format!("flowmap delta timed out after {}s", timeout.as_secs())),
                ..Default::default()
            };
        }
    };

    let pr_delta_file = dir.join("flows").join("PR_DELTA.md");
    let (pr_delta_path, pr_delta_md, hazards) = if pr_delta_file.exists() {
        match std::fs::read_to_string(&pr_delta_file) {
            Ok(md) => {
                let hazards = parse_pr_delta_hazards(&md);
                (
                    Some(pr_delta_file.display().to_string()),
                    Some(md),
                    hazards,
                )
            }
            Err(_) => (Some(pr_delta_file.display().to_string()), None, Vec::new()),
        }
    } else {
        (None, None, Vec::new())
    };

    let error = if output.status.success() {
        None
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Some(if stderr.is_empty() { stdout } else { stderr })
    };

    FlowmapResult {
        available: true,
        succeeded: output.status.success(),
        pr_delta_path,
        pr_delta_md,
        hazards,
        error,
    }
}

/// Parses the `Architectural & Security Hazards` markdown table from FlowMap's `PR_DELTA.md`.
pub fn parse_pr_delta_hazards(md: &str) -> Vec<FlowmapHazard> {
    let mut hazards = Vec::new();
    let mut in_hazards_section = false;
    let mut saw_separator = false;

    for raw_line in md.lines() {
        let line = raw_line.trim();
        if line.starts_with("### ") {
            if in_hazards_section {
                break;
            }
            if line.to_ascii_lowercase().contains("hazards") {
                in_hazards_section = true;
                saw_separator = false;
            }
            continue;
        }
        if !in_hazards_section {
            continue;
        }
        if line.is_empty() {
            if saw_separator && !hazards.is_empty() {
                break;
            }
            continue;
        }
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() < 4 {
            continue;
        }
        if !saw_separator {
            if cells.iter().all(|c| c.starts_with(':').then_some(true).unwrap_or(false) || c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')) {
                saw_separator = true;
            }
            continue;
        }
        hazards.push(FlowmapHazard {
            severity: clean_severity(cells[0]),
            flow_id: cells[1].trim_matches('`').trim().to_string(),
            description: cells[2].to_string(),
            recommendation: cells[3].to_string(),
        });
    }

    hazards
}

fn clean_severity(raw: &str) -> String {
    let stripped = raw.replace("**", "");
    let token = stripped
        .split_whitespace()
        .find(|w| w.chars().any(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("")
        .trim();
    token.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command as StdCommand;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git_sync(dir: &Path, args: &[&str]) {
        let mut cmd = StdCommand::new("git");
        cmd.arg("-C").arg(dir).args(args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(crate::infra::os::NO_WINDOW);
        }
        let out = cmd.output().expect("git command failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn parse_numstat_parses_normal_and_binary() {
        let raw = "12\t3\tsrc/main.rs\n-\t-\tassets/logo.png\n0\t5\tsrc/old file.rs\n";
        let stats = parse_numstat(raw);
        assert_eq!(stats.len(), 3);
        assert_eq!(
            stats[0],
            FileNumstat {
                path: "src/main.rs".to_string(),
                insertions: Some(12),
                deletions: Some(3),
                is_binary: false,
            }
        );
        assert_eq!(
            stats[1],
            FileNumstat {
                path: "assets/logo.png".to_string(),
                insertions: None,
                deletions: None,
                is_binary: true,
            }
        );
        assert_eq!(stats[2].path, "src/old file.rs");
        assert_eq!(stats[2].deletions, Some(5));
    }

    #[test]
    fn tail_output_keeps_last_lines_and_respects_char_cap() {
        let text = "line1\nline2\nline3\nline4\nline5";
        assert_eq!(tail_output(text, 2, 100), "line4\nline5");
        assert_eq!(tail_output(text, 10, 8), "e4\nline5");
        assert_eq!(tail_output("", 5, 100), "");
    }

    #[test]
    fn parse_pr_delta_hazards_extracts_rows() {
        let md = "\
# 🌊 FlowMap Behavioral Delta & Blast Radius Report

### 📊 Executive Summary

| Metric | Count |
| :--- | :--- |
| **Architectural / Security Hazards** | `2` |

### 🚨 Architectural & Security Hazards

| Severity | Flow | Issue | Recommendation |
| :--- | :--- | :--- | :--- |
| 🔴 **CRITICAL** | `post-orders` | Dropped auth guard | Restore `require_auth` |
| 🟠 **HIGH** | `delete-user` | Unconsumed event `UserDeleted` | Add consumer or remove emit |

### ➕ Newly Introduced Flows
- `+` `get-health`
";
        let hazards = parse_pr_delta_hazards(md);
        assert_eq!(hazards.len(), 2);
        assert_eq!(
            hazards[0],
            FlowmapHazard {
                severity: "CRITICAL".to_string(),
                flow_id: "post-orders".to_string(),
                description: "Dropped auth guard".to_string(),
                recommendation: "Restore `require_auth`".to_string(),
            }
        );
        assert_eq!(hazards[1].severity, "HIGH");
        assert_eq!(hazards[1].flow_id, "delete-user");
    }

    #[tokio::test]
    async fn run_preflight_collects_git_diff_and_verify() {
        let tmp = TempDir::new("relie-preflight-test");
        let repo = &tmp.0;

        git_sync(repo, &["init", "-b", "main"]);
        git_sync(repo, &["config", "user.email", "test@example.com"]);
        git_sync(repo, &["config", "user.name", "Test User"]);

        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        git_sync(repo, &["add", "."]);
        git_sync(repo, &["commit", "-m", "init"]);

        git_sync(repo, &["checkout", "-b", "feat"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(repo.join("b.txt"), "hello\nworld\n").unwrap();
        git_sync(repo, &["add", "."]);
        git_sync(repo, &["commit", "-m", "feat"]);

        let res = run_preflight(repo, repo, "main", "feat", Some("echo preflight-ok"), false).await;
        assert_eq!(res.git_error, None);
        assert_eq!(res.changed_files, vec!["a.txt", "b.txt"]);
        assert_eq!(res.insertions, 3);
        assert_eq!(res.deletions, 0);
        assert_eq!(res.numstat.len(), 2);
        let verify = res.verify.expect("verify result expected");
        assert!(verify.passed);
        assert!(!verify.timed_out);
        assert!(verify.output_tail.contains("preflight-ok"));
        assert!(res.flowmap.is_none());
    }

    #[tokio::test]
    async fn run_preflight_handles_failing_verify_and_missing_flowmap() {
        let tmp = TempDir::new("relie-preflight-fail");
        let repo = &tmp.0;

        let res = run_preflight(repo, repo, "main", "feat", Some("exit 3"), true).await;
        assert!(res.git_error.is_some());
        let verify = res.verify.expect("verify result expected");
        assert!(!verify.passed);
        assert_eq!(verify.exit_code, Some(3));
        assert!(!verify.timed_out);

        let fm = res.flowmap.expect("flowmap result expected");
        if !fm.available {
            assert!(!fm.succeeded);
            assert!(fm.error.is_some());
        }
    }

    #[tokio::test]
    async fn verify_cmd_times_out_cleanly() {
        let tmp = TempDir::new("relie-preflight-timeout");
        #[cfg(windows)]
        let sleep_cmd = "ping -n 5 127.0.0.1 >nul";
        #[cfg(not(windows))]
        let sleep_cmd = "sleep 5";

        let res = run_verify_cmd(&tmp.0, sleep_cmd, Duration::from_millis(150), 20, 1024).await;
        assert!(!res.passed);
        assert!(res.timed_out);
        assert_eq!(res.exit_code, None);
    }
}
