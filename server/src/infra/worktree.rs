//! Git worktree lifecycle helpers for parallel batch workers.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(repo: &Path, args: &[&str]) -> std::io::Result<Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::os::NO_WINDOW);
    }
    cmd.output()
}

fn git_ok(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = git(repo, args).map_err(|e| format!("git failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

/// Returns the current branch name (or HEAD commit SHA if detached).
pub fn current_branch(repo: &Path) -> Option<String> {
    let br = git_ok(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).ok()?;
    if br == "HEAD" || br.is_empty() {
        git_ok(repo, &["rev-parse", "HEAD"]).ok()
    } else {
        Some(br)
    }
}

/// Sibling `.relie-worktrees` directory outside both the main repo tree and the Relie workspace so
/// workspace indexers and watchers/Next.js never scan nested repos or worktrees.
pub fn worktree_base(repo: &Path, ws: Option<&Path>) -> PathBuf {
    let parent = repo.parent().unwrap_or(repo);
    let candidate = parent.join(".relie-worktrees");
    if let Some(ws_root) = ws {
        if crate::domain::paths::is_inside_dir(&candidate, ws_root) {
            if let Some(ws_parent) = ws_root.parent() {
                let outside = ws_parent.join(".relie-worktrees");
                if !crate::domain::paths::is_inside_dir(&outside, ws_root) {
                    return outside;
                }
            }
            return std::env::temp_dir().join("relie-worktrees");
        }
    }
    candidate
}

/// Refuses creating a git worktree inside the Relie workspace folder.
pub fn ensure_outside_workspace(worktree: &Path, ws: &Path) -> Result<(), String> {
    if crate::domain::paths::is_inside_dir(worktree, ws) {
        return Err(format!(
            "Refusing to create git worktree inside the Relie workspace ({}). Worktrees must live outside the workspace.",
            worktree.display()
        ));
    }
    Ok(())
}

/// Creates `branch` from `base` if it doesn't already exist.
pub fn ensure_branch(repo: &Path, branch: &str, base: &str) -> Result<(), String> {
    if git_ok(repo, &["rev-parse", "--verify", branch]).is_ok() {
        return Ok(());
    }
    git_ok(repo, &["branch", branch, base])?;
    Ok(())
}

/// Creates a new worktree at `worktree` on a new branch `branch` off `from_branch`.
/// On Windows, creates a directory junction for `ui/node_modules` and `node_modules` if present in `repo`.
pub fn create_worker_worktree(repo: &Path, worktree: &Path, branch: &str, from_branch: &str) -> Result<(), String> {
    if let Some(p) = worktree.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("mkdir worktree parent: {e}"))?;
    }
    if worktree.exists() {
        remove_worktree(repo, worktree);
    }
    let wt_str = worktree.display().to_string();
    // Delete stale branch if a previous failed run left one without a worktree
    let _ = git_ok(repo, &["branch", "-D", branch]);
    git_ok(repo, &["worktree", "add", "-b", branch, &wt_str, from_branch])?;

    #[cfg(windows)]
    {
        for rel in ["ui\\node_modules", "node_modules"] {
            let src = repo.join(rel);
            let dst = worktree.join(rel);
            if src.exists() && !dst.exists() {
                if let Some(dst_parent) = dst.parent() {
                    if dst_parent.exists() {
                        let mut cmd = Command::new("cmd");
                        cmd.args(["/c", "mklink", "/J"])
                            .arg(&dst)
                            .arg(&src);
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(crate::infra::os::NO_WINDOW);
                        if let Ok(o) = cmd.output() {
                            if !o.status.success() {
                                eprintln!(
                                    "[relie] mklink /J {} failed: {}",
                                    dst.display(),
                                    String::from_utf8_lossy(&o.stderr)
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Attaches a worktree to an existing `branch` (used for the integration branch).
pub fn attach_worktree(repo: &Path, worktree: &Path, branch: &str) -> Result<(), String> {
    if worktree.exists() {
        if worktree.join(".git").exists() {
            return Ok(());
        }
        let _ = std::fs::remove_dir_all(worktree);
    }
    if let Some(p) = worktree.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("mkdir worktree parent: {e}"))?;
    }
    let wt_str = worktree.display().to_string();
    git_ok(repo, &["worktree", "add", &wt_str, branch])?;
    Ok(())
}

/// Ensures an integration worktree has no leftover merge state, local modifications, or untracked files.
pub fn reset_integration_worktree(integration_worktree: &Path) -> Result<(), String> {
    if !integration_worktree.join(".git").exists() {
        return Ok(());
    }
    let _ = git_ok(integration_worktree, &["merge", "--abort"]);
    git_ok(integration_worktree, &["reset", "--hard", "HEAD"])?;
    git_ok(integration_worktree, &["clean", "-fd"])?;
    Ok(())
}

/// Safely removes junctions inside `worktree` and then removes the git worktree.
pub fn remove_worktree(repo: &Path, worktree: &Path) {
    // Remove junctions first so `git worktree remove` or `remove_dir_all` never traverses into main repo node_modules.
    for rel in ["ui/node_modules", "node_modules"] {
        let p = worktree.join(rel);
        if p.exists() {
            // On Windows, `remove_dir` deletes the junction reparse point itself, not the target.
            let _ = std::fs::remove_dir(&p);
        }
    }
    let wt_str = worktree.display().to_string();
    if git_ok(repo, &["worktree", "remove", "--force", &wt_str]).is_err() {
        if worktree.exists() {
            let _ = std::fs::remove_dir_all(worktree);
        }
    }
    let _ = git_ok(repo, &["worktree", "prune"]);
}

/// Stages and commits any uncommitted changes in `worktree`. Returns `true` if a commit was created.
pub fn commit_all_if_dirty(worktree: &Path, message: &str) -> Result<bool, String> {
    let status = git_ok(worktree, &["status", "--porcelain"])?;
    if status.is_empty() {
        return Ok(false);
    }
    git_ok(worktree, &["add", "-A"])?;
    // Re-check staged diff in case only ignored/empty changes existed
    let staged = git_ok(worktree, &["status", "--porcelain"])?;
    if staged.is_empty() {
        return Ok(false);
    }
    git_ok(worktree, &["commit", "-m", message])?;
    Ok(true)
}

/// Merges `worker_branch` into the branch checked out at `integration_worktree`.
/// Resets any stray state beforehand and aborts/cleans on conflict.
pub fn merge_into_integration(integration_worktree: &Path, worker_branch: &str, message: &str) -> Result<(), String> {
    reset_integration_worktree(integration_worktree)?;
    match git_ok(integration_worktree, &["merge", "--no-ff", "-m", message, worker_branch]) {
        Ok(_) => Ok(()),
        Err(e) => {
            let _ = git_ok(integration_worktree, &["merge", "--abort"]);
            let _ = git_ok(integration_worktree, &["reset", "--hard", "HEAD"]);
            let _ = git_ok(integration_worktree, &["clean", "-fd"]);
            Err(e)
        }
    }
}

pub fn delete_branch(repo: &Path, branch: &str) {
    let _ = git_ok(repo, &["branch", "-D", branch]);
}

/// Returns how many commits `branch` has ahead of `base_branch` (0 on error or no commits).
pub fn commits_ahead(repo: &Path, base_branch: &str, branch: &str) -> usize {
    if base_branch.is_empty() || branch.is_empty() {
        return 0;
    }
    let range = format!("{base_branch}..{branch}");
    git_ok(repo, &["rev-list", "--count", &range])
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

/// Collects changed/untracked file paths and `git diff --stat HEAD` for a dirty worktree.
pub fn dirty_summary(worktree: &Path) -> (Vec<String>, Option<String>) {
    let files = git(worktree, &["status", "--porcelain"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|line| {
                    let path = line.get(3..)?.trim();
                    let path = path.split(" -> ").last().unwrap_or(path).trim_matches('"');
                    if path.is_empty() { None } else { Some(path.to_string()) }
                })
                .collect()
        })
        .unwrap_or_default();
    let stat = git_ok(worktree, &["diff", "--stat", "HEAD"])
        .ok()
        .filter(|s| !s.trim().is_empty());
    (files, stat)
}

/// Collects changed file paths and `git diff --stat` between `base` and `head`.
pub fn branch_diff_summary(repo: &Path, base: &str, head: &str) -> (Vec<String>, Option<String>) {
    if base.is_empty() || head.is_empty() {
        return (Vec::new(), None);
    }
    let range = format!("{base}..{head}");
    let files = git_ok(repo, &["diff", "--name-only", &range])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let stat = git_ok(repo, &["diff", "--stat", &range])
        .ok()
        .filter(|s| !s.trim().is_empty());
    (files, stat)
}

/// Merges `integration_branch` into `base_branch` in `repo` and deletes `integration_branch`.
pub fn merge_integration_into_base(repo: &Path, integration_branch: &str, base_branch: &str) -> Result<String, String> {
    let cur = current_branch(repo).unwrap_or_default();
    if cur != base_branch {
        git_ok(repo, &["checkout", base_branch])?;
    }
    let (files, diff_stat) = branch_diff_summary(repo, base_branch, integration_branch);
    let msg = crate::domain::commit_msg::for_batch_merge(
        integration_branch,
        base_branch,
        &files,
        diff_stat.as_deref(),
    );
    let out = git_ok(
        repo,
        &["merge", "--no-ff", "-m", &msg, integration_branch],
    )?;
    delete_branch(repo, integration_branch);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_into_integration_cleans_stray_local_changes() {
        let tmp = std::env::temp_dir().join(format!("relie-wt-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        git_ok(&repo, &["init", "-b", "main"]).unwrap();
        git_ok(&repo, &["config", "user.email", "test@example.com"]).unwrap();
        git_ok(&repo, &["config", "user.name", "Test"]).unwrap();
        std::fs::write(repo.join("README.md"), "init\n").unwrap();
        git_ok(&repo, &["add", "-A"]).unwrap();
        git_ok(&repo, &["commit", "-m", "init"]).unwrap();

        ensure_branch(&repo, "relie/int", "main").unwrap();
        let int_wt = tmp.join("int-wt");
        // Simulate a stale empty dir before attach_worktree
        std::fs::create_dir_all(&int_wt).unwrap();
        attach_worktree(&repo, &int_wt, "relie/int").unwrap();

        let worker_wt = tmp.join("worker-wt");
        create_worker_worktree(&repo, &worker_wt, "relie/worker", "relie/int").unwrap();
        std::fs::write(worker_wt.join("README.md"), "updated by worker\n").unwrap();
        assert!(commit_all_if_dirty(&worker_wt, "worker change").unwrap());
        remove_worktree(&repo, &worker_wt);

        // Simulate stray local changes in integration worktree that would otherwise block merge
        std::fs::write(int_wt.join("README.md"), "stray dirty edit\n").unwrap();
        std::fs::write(int_wt.join("stray.txt"), "untracked\n").unwrap();

        merge_into_integration(&int_wt, "relie/worker", "Merge worker").unwrap();
        assert_eq!(std::fs::read_to_string(int_wt.join("README.md")).unwrap().trim(), "updated by worker");
        assert!(!int_wt.join("stray.txt").exists());

        remove_worktree(&repo, &int_wt);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn worktree_base_stays_outside_workspace() {
        let tmp = std::env::temp_dir().join(format!("relie-wt-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ws = tmp.join("relie-workspace");
        let repo_inside_ws = ws.join("library").join("my-repo");
        let repo_outside_ws = tmp.join("repos").join("my-repo");
        std::fs::create_dir_all(&repo_inside_ws).unwrap();
        std::fs::create_dir_all(&repo_outside_ws).unwrap();

        let base_for_inside = worktree_base(&repo_inside_ws, Some(&ws));
        assert!(!crate::domain::paths::is_inside_dir(&base_for_inside, &ws), "must escape workspace: {}", base_for_inside.display());
        assert!(ensure_outside_workspace(&base_for_inside, &ws).is_ok());

        let base_for_outside = worktree_base(&repo_outside_ws, Some(&ws));
        assert_eq!(base_for_outside, tmp.join("repos").join(".relie-worktrees"));
        assert!(ensure_outside_workspace(&base_for_outside, &ws).is_ok());

        assert!(ensure_outside_workspace(&ws.join("scratch/sess-1/wt"), &ws).is_err());
        assert!(ensure_outside_workspace(&ws.join(".relie-worktrees/wt"), &ws).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn merge_integration_into_base_uses_conventional_commit_and_diff_stat() {
        let tmp = std::env::temp_dir().join(format!("relie-wt-merge-msg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("repo");
        std::fs::create_dir_all(repo.join("server/src")).unwrap();

        git_ok(&repo, &["init", "-b", "main"]).unwrap();
        git_ok(&repo, &["config", "user.email", "test@example.com"]).unwrap();
        git_ok(&repo, &["config", "user.name", "Test"]).unwrap();
        std::fs::write(repo.join("server/src/lib.rs"), "pub fn a() {}\n").unwrap();
        git_ok(&repo, &["add", "-A"]).unwrap();
        git_ok(&repo, &["commit", "-m", "init"]).unwrap();

        ensure_branch(&repo, "relie/goal-69-b19", "main").unwrap();
        git_ok(&repo, &["checkout", "relie/goal-69-b19"]).unwrap();
        std::fs::write(repo.join("server/src/lib.rs"), "pub fn a() {}\npub fn b() {}\n").unwrap();
        let (dirty_files, dirty_stat) = dirty_summary(&repo);
        assert_eq!(dirty_files, vec!["server/src/lib.rs".to_string()]);
        assert!(dirty_stat.as_deref().unwrap_or("").contains("server/src/lib.rs"));
        git_ok(&repo, &["add", "-A"]).unwrap();
        git_ok(&repo, &["commit", "-m", "feat(lib): add b"]).unwrap();
        git_ok(&repo, &["checkout", "main"]).unwrap();

        merge_integration_into_base(&repo, "relie/goal-69-b19", "main").unwrap();
        let log = git_ok(&repo, &["log", "-1", "--pretty=%B"]).unwrap();
        let first_line = log.lines().next().unwrap_or("");
        assert!(first_line.starts_with("chore(server): "), "got: {first_line}");
        assert!(first_line.chars().count() <= 72, "len={}", first_line.chars().count());
        assert!(log.contains("server/src/lib.rs"), "log missing diff-stat: {log}");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
