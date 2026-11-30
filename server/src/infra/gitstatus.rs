//! Which files a session changed in a git repo: `git status` before and after its turn, so parallel sessions on one
//! repo can be told which files another one has uncommitted edits in.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(windows)]
const NULL_HOOKS: &str = "core.hooksPath=NUL";
#[cfg(not(windows))]
const NULL_HOOKS: &str = "core.hooksPath=/dev/null";

/// `git` hardened against a hostile repo or machine config: no system gitconfig, no credential/terminal prompts, no
/// hooks, fsmonitor, pager, `ext::` transport or symlink checkout. With `repo`, runs as `git -C repo …`. No console
/// window on Windows. Append the subcommand and its args.
///
/// External diff drivers aren't blocked here: `-c diff.external=` makes git try to spawn an empty command and fail
/// every patch diff. Callers that produce patches pass `--no-ext-diff --no-textconv`, which also covers per-driver
/// `diff.<name>.command` set through `.gitattributes`.
pub fn safe_git(repo: Option<&Path>) -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_TERMINAL_PROMPT", "0");
    if let Some(repo) = repo {
        cmd.arg("-C").arg(repo);
    }
    for kv in [
        NULL_HOOKS,
        "core.fsmonitor=false",
        "core.pager=cat",
        "protocol.ext.allow=never",
        "core.symlinks=false",
    ] {
        cmd.arg("-c").arg(kv);
    }
    // Git for Windows keeps `core.autocrlf` in the system config that GIT_CONFIG_NOSYSTEM skips; without it a commit
    // of a CRLF checkout would store CRLF. Forward just that one value.
    if let Some(v) = system_autocrlf() {
        cmd.arg("-c").arg(format!("core.autocrlf={v}"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::infra::os::NO_WINDOW);
    }
    cmd
}

/// The system gitconfig's `core.autocrlf` (true/false/input), read once.
fn system_autocrlf() -> Option<&'static str> {
    static V: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let mut cmd = std::process::Command::new("git");
        cmd.env("GIT_TERMINAL_PROMPT", "0").args(["config", "--system", "--get", "core.autocrlf"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(crate::infra::os::NO_WINDOW);
        }
        let out = cmd.output().ok().filter(|o| o.status.success())?;
        match String::from_utf8_lossy(&out.stdout).trim().to_ascii_lowercase().as_str() {
            "true" => Some("true"),
            "false" => Some("false"),
            "input" => Some("input"),
            _ => None,
        }
    })
}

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
    let mut cmd = safe_git(Some(repo));
    cmd.args(["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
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

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = safe_git(Some(repo));
    cmd.args(args);
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The commit HEAD points at (None outside a repo or before the first commit).
pub fn head(repo: &Path) -> Option<String> {
    git(repo, &["rev-parse", "HEAD"]).filter(|s| !s.is_empty())
}

/// The commit the branch's upstream points at (None without an upstream).
pub fn upstream(repo: &Path) -> Option<String> {
    git(repo, &["rev-parse", "@{u}"]).filter(|s| !s.is_empty())
}

/// Commits in `from..to`.
pub fn count_between(repo: &Path, from: &str, to: &str) -> i64 {
    git(repo, &["rev-list", "--count", &format!("{from}..{to}")]).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// (commits ahead of the upstream, upstream name); None when the branch has no upstream.
pub fn ahead(repo: &Path) -> Option<(i64, String)> {
    let up = git(repo, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])?;
    let n = git(repo, &["rev-list", "--count", "@{u}..HEAD"])?.parse().ok()?;
    Some((n, up))
}

/// Files the upstream changed since `base` (a tag or commit), or since `since` (RFC 3339) when there's no base.
pub fn pushed_files(repo: &Path, base: Option<&str>, since: &str) -> Vec<String> {
    let out = match base {
        Some(b) => git(repo, &["diff", "--name-only", &format!("{b}..@{{u}}")]),
        None => git(repo, &["log", "@{u}", &format!("--since={since}"), "--name-only", "--format="]),
    };
    let mut files: Vec<String> = out.unwrap_or_default().lines().map(|l| l.trim().replace('\\', "/")).filter(|l| !l.is_empty()).collect();
    files.sort();
    files.dedup();
    files
}

/// The newest tag matching `pattern` (e.g. `v*`) reachable from HEAD.
pub fn last_tag(repo: &Path, pattern: &str) -> Option<String> {
    git(repo, &["describe", "--tags", "--abbrev=0", &format!("--match={pattern}")]).filter(|s| !s.is_empty())
}

/// A path glob: `**` spans folders, `*` stays within one, `?` is one character. Paths use forward slashes.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p.first() {
            None => s.is_empty(),
            Some(b'*') if p.get(1) == Some(&b'*') => {
                let rest = if p.get(2) == Some(&b'/') { &p[3..] } else { &p[2..] };
                (0..=s.len()).any(|i| (i == 0 || s[i - 1] == b'/' || p.get(2) != Some(&b'/')) && go(rest, &s[i..]))
            }
            Some(b'*') => (0..=s.len()).take_while(|&i| i == 0 || s[i - 1] != b'/').any(|i| go(&p[1..], &s[i..])),
            Some(b'?') => !s.is_empty() && s[0] != b'/' && go(&p[1..], &s[1..]),
            Some(c) => s.first() == Some(c) && go(&p[1..], &s[1..]),
        }
    }
    go(pattern.as_bytes(), path.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_git_hardens_config_and_env() {
        let cmd = safe_git(Some(Path::new("some/repo")));
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(&args[..2], ["-C", "some/repo"]);
        for kv in [
            NULL_HOOKS,
            "core.fsmonitor=false",
            "core.pager=cat",
            "protocol.ext.allow=never",
            "core.symlinks=false",
        ] {
            let i = args.iter().position(|a| a == kv).unwrap_or_else(|| panic!("missing {kv}: {args:?}"));
            assert_eq!(args[i - 1], "-c");
        }
        let env: Vec<(String, String)> = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned())))
            .collect();
        assert!(env.contains(&("GIT_CONFIG_NOSYSTEM".into(), "1".into())));
        assert!(env.contains(&("GIT_TERMINAL_PROMPT".into(), "0".into())));
        assert!(!safe_git(None).get_args().any(|a| a == "-C"));
    }

    #[test]
    fn safe_git_runs_and_skips_repo_hooks() {
        let dir = std::env::temp_dir().join(format!("relie-safegit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| safe_git(Some(&dir)).args(args).output().unwrap();
        assert!(run(&["init", "-q"]).status.success());
        // A planted pre-commit hook that would fail the commit if it ran.
        let hooks = dir.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        assert!(run(&["add", "a.txt"]).status.success());
        let out = run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(head(&dir).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn globs_match_api_paths() {
        assert!(glob_match("server/src/app/**", "server/src/app/goals.rs"));
        assert!(glob_match("server/src/app/**", "server/src/app/x/y.rs"));
        assert!(glob_match("server/src/main.rs", "server/src/main.rs"));
        assert!(!glob_match("server/src/app/**", "server/src/domain/agents.rs"));
        assert!(glob_match("**/*.rs", "a/b/c.rs") && glob_match("**/*.rs", "c.rs"));
        assert!(glob_match("ui/*.ts", "ui/a.ts") && !glob_match("ui/*.ts", "ui/x/a.ts"));
    }
}
