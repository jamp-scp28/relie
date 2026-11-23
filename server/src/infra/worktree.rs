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

/// Sibling `.relie-worktrees` directory outside the main repo tree so watchers/Next.js don't scan nested repos.
pub fn worktree_base(repo: &Path) -> PathBuf {
    let parent = repo.parent().unwrap_or(repo);
    parent.join(".relie-worktrees")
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
        return Ok(());
    }
    if let Some(p) = worktree.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("mkdir worktree parent: {e}"))?;
    }
    let wt_str = worktree.display().to_string();
    git_ok(repo, &["worktree", "add", &wt_str, branch])?;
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
/// On conflict, aborts the merge and returns `Err`.
pub fn merge_into_integration(integration_worktree: &Path, worker_branch: &str, message: &str) -> Result<(), String> {
    match git_ok(integration_worktree, &["merge", "--no-ff", "-m", message, worker_branch]) {
        Ok(_) => Ok(()),
        Err(e) => {
            let _ = git_ok(integration_worktree, &["merge", "--abort"]);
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

/// Merges `integration_branch` into `base_branch` in `repo` and deletes `integration_branch`.
pub fn merge_integration_into_base(repo: &Path, integration_branch: &str, base_branch: &str) -> Result<String, String> {
    let cur = current_branch(repo).unwrap_or_default();
    if cur != base_branch {
        git_ok(repo, &["checkout", base_branch])?;
    }
    let out = git_ok(
        repo,
        &[
            "merge",
            "--no-ff",
            "-m",
            &format!("Merge {integration_branch} into {base_branch}"),
            integration_branch,
        ],
    )?;
    delete_branch(repo, integration_branch);
    Ok(out)
}
