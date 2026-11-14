//! Which files a session changed in a git repo: `git status` before and after its turn, so parallel sessions on one
//! repo can be told which files another one has uncommitted edits in.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The git repo a folder belongs to: the folder itself or the nearest parent holding `.git` (a dir, or a file for
/// worktrees). A session's folder may be a repo's subfolder, so claims are keyed by the root, where `git status`
/// paths are relative to. None outside a repo.
pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// Each folder's repo root, once (folders outside a repo are dropped).
pub fn repo_roots(dirs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in dirs {
        if let Some(r) = repo_root(Path::new(d)).map(|r| r.display().to_string()) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

/// Uncommitted paths (modified, staged, untracked, deleted; repo-relative, forward slashes). None outside a git repo.
pub fn dirty(repo: &Path) -> Option<Vec<String>> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(repo).args(["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::os::NO_WINDOW);
    }
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    Some(parse_porcelain(&String::from_utf8_lossy(&out.stdout)))
}

/// `git status --porcelain=v1 -z`: "XY path\0", and renames/copies carry the old path as the next field.
pub fn parse_porcelain(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fields = raw.split('\0');
    while let Some(f) = fields.next() {
        if f.len() < 4 {
            continue;
        }
        let (xy, path) = (&f[..2], &f[3..]);
        if xy.contains('R') || xy.contains('C') {
            fields.next();
        }
        out.push(path.to_string());
    }
    out
}

/// The paths this turn touched: dirty now and either new since `before`, or modified on disk after `started`.
/// (A file another session left dirty and this one didn't touch keeps an old mtime, so it isn't claimed.)
pub fn touched(repo: &Path, before: &HashSet<String>, now: &[String], started: SystemTime) -> Vec<String> {
    let mut out: Vec<String> = now
        .iter()
        .filter(|p| {
            !before.contains(*p)
                || std::fs::metadata(repo.join(p)).and_then(|m| m.modified()).is_ok_and(|m| m >= started)
        })
        .cloned()
        .collect();
    out.truncate(200);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_root_walks_up_to_the_git_folder() {
        let dir = std::env::temp_dir().join(format!("relie-root-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("ui/lib")).unwrap();
        assert_eq!(repo_root(&dir.join("ui/lib")), Some(dir.clone()));
        let dirs = [dir.join("ui").display().to_string(), dir.display().to_string()];
        assert_eq!(repo_roots(&dirs), vec![dir.display().to_string()], "a repo and its subfolder are one repo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn porcelain_paths_and_renames() {
        let raw = " M server/src/a.rs\0R  new.rs\0old.rs\0?? ui/x.tsx\0 D gone.md\0";
        assert_eq!(parse_porcelain(raw), vec!["server/src/a.rs", "new.rs", "ui/x.tsx", "gone.md"]);
        assert!(parse_porcelain("").is_empty());
    }

    #[test]
    fn touched_skips_files_dirty_before_and_untouched() {
        let dir = std::env::temp_dir().join(format!("relie-git-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.rs"), "x").unwrap();
        let started = SystemTime::now() + std::time::Duration::from_secs(5);
        let before: HashSet<String> = ["old.rs".to_string()].into();
        let now = vec!["old.rs".to_string(), "new.rs".to_string()];
        assert_eq!(touched(&dir, &before, &now, started), vec!["new.rs"]);
        assert_eq!(touched(&dir, &before, &now, SystemTime::UNIX_EPOCH).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
