//! Path rules: what a request may touch. Relative paths only, no `..`, no junction escapes, no Relie secrets.
use std::path::{Component, Path, PathBuf};

/// `rel` joined onto `base`, refusing anything that could escape it (absolute paths, `..`, drive prefixes).
pub fn inside(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = Path::new(rel.trim());
    let ok = !rel.as_os_str().is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)));
    if !ok {
        return Err("Paths must be relative to library/, without '..'".into());
    }
    Ok(base.join(rel))
}

/// `rel` inside the linked folder `base`: relative, no `..`, and not escaping through a junction/symlink
/// (the deepest part of the path that exists must resolve inside `base`).
pub fn inside_link(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel_p = Path::new(rel.trim());
    let ok = !rel_p.as_os_str().is_empty() && rel_p.components().all(|c| matches!(c, Component::Normal(_)));
    if !ok {
        return Err("Paths must be relative without '..' or root prefixes".into());
    }
    let full = base.join(rel_p);
    let root = std::fs::canonicalize(base).map_err(|e| e.to_string())?;
    let existing = full.ancestors().find(|a| a.exists()).unwrap_or(base);
    if !std::fs::canonicalize(existing).map_err(|e| e.to_string())?.starts_with(&root) {
        return Err("That path leads outside the linked folder".into());
    }
    Ok(full)
}

/// Heavy build, dependency, cache, IDE, and VCS directories that workspace scanners, library indexers,
/// scratch sweepers, link browsers, and codemap walkers must never descend into.
pub const IGNORED_DIR_NAMES: &[&str] = &[
    // JS / TS / Web
    "node_modules",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".parcel-cache",
    ".cache",
    ".vite",
    ".webpack",
    ".angular",
    ".yarn",
    ".pnpm-store",
    "bower_components",
    "jspm_packages",
    // Rust / Cargo
    "target",
    ".cargo",
    // Python
    "__pycache__",
    "venv",
    ".venv",
    ".tox",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    "site-packages",
    // .NET / Java / Go / PHP / Ruby / Apple / C++
    "bin",
    "obj",
    ".gradle",
    ".mvn",
    "vendor",
    "Pods",
    "DerivedData",
    "cmake-build-debug",
    "cmake-build-release",
    // Generic build / output / coverage
    "dist",
    "build",
    "out",
    "coverage",
    ".nyc_output",
    // VCS / Worktrees / IDE
    ".git",
    ".hg",
    ".svn",
    ".relie-worktrees",
    ".worktrees",
    ".idea",
    ".vscode",
    ".vs",
];

/// True when `name` is a known heavy dependency, build output, cache, or VCS directory to skip while scanning.
pub fn is_ignored_dir(name: &str) -> bool {
    IGNORED_DIR_NAMES.iter().any(|ignored| name.eq_ignore_ascii_case(ignored))
}

/// True when `dir` is a git worktree (or submodule) checkout, identified by a `.git` file rather than a directory.
pub fn is_git_worktree(dir: &Path) -> bool {
    dir.join(".git").is_file()
}

/// True when `path` is equal to or nested inside `root` (handles non-existent paths and Windows case-insensitivity).
pub fn is_inside_dir(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| -> PathBuf {
        let abs = if let Ok(c) = std::fs::canonicalize(p) {
            c
        } else {
            // Walk up to the deepest existing ancestor and canonicalize it so Windows 8.3 short names
            // (e.g. `RUNNER~1` vs `runneradmin`) and junctions match the canonicalized root.
            let full = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
            let mut tail = Vec::new();
            let mut cur = full.as_path();
            let mut resolved = None;
            while let Some(parent) = cur.parent() {
                if let Some(name) = cur.file_name() {
                    tail.push(name.to_os_string());
                }
                if let Ok(canon) = std::fs::canonicalize(parent) {
                    let mut out = canon;
                    for seg in tail.into_iter().rev() {
                        out.push(seg);
                    }
                    resolved = Some(out);
                    break;
                }
                cur = parent;
            }
            resolved.unwrap_or(full)
        };
        // Strip Windows verbatim prefix `\\?\` so canonicalized and non-canonicalized paths compare equal.
        let s = abs.to_string_lossy();
        let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
        #[cfg(windows)]
        {
            PathBuf::from(clean.to_ascii_lowercase())
        }
        #[cfg(not(windows))]
        {
            PathBuf::from(clean)
        }
    };
    let p = norm(path);
    let r = norm(root);
    p == r || p.starts_with(&r)
}

/// Relie's own folders that never leave this PC.
pub fn private_to_relie(path: &str) -> bool {
    matches!(Path::new(path.trim()).components().next(),
        Some(Component::Normal(c)) if ["secrets", "browser"].iter().any(|b| c.eq_ignore_ascii_case(b)))
}

/// A name that can't leave downloads/telegram/: no folders, no reserved characters; numbered if taken.
pub fn safe_name(dir: &Path, name: &str) -> PathBuf {
    let clean: String = name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    let clean = if clean.is_empty() { "file".to_string() } else { clean };
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    let mut path = dir.join(&clean);
    for n in 2.. {
        if !path.exists() {
            break;
        }
        path = dir.join(format!("{stem} ({n}){ext}"));
    }
    path
}

/// "Past Tense (regular)!" → "past-tense-regular": a file/folder name part that needs no escaping.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(60).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug("Past Tense (regular)!"), "past-tense-regular");
        assert_eq!(slug("  Números 0–20 "), "números-0-20");
        assert_eq!(slug("!!!"), "");
    }

    #[test]
    fn link_paths_stay_inside() {
        let root = std::env::temp_dir().join(format!("relie-link-{}", std::process::id()));
        std::fs::create_dir_all(root.join("docs")).unwrap();
        assert_eq!(inside_link(&root, "docs/new/a.md").unwrap(), root.join("docs/new/a.md"));
        for bad in ["../x.md", "docs/../../x", r"C:\Windows\x", "", "/etc/x"] {
            assert!(inside_link(&root, bad).is_err(), "{bad}");
        }
        // a junction inside the repo pointing elsewhere must not be a way out
        let outside = std::env::temp_dir().join(format!("relie-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &root.join("jn").display().to_string(), &outside.display().to_string()])
            .output()
            .is_ok_and(|o| o.status.success());
        if made {
            assert!(inside_link(&root, "jn/secret.txt").is_err());
        }
        std::fs::remove_dir(root.join("jn")).ok();
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn names_stay_in_the_folder() {
        let dir = std::env::temp_dir().join(format!("relie-tg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(safe_name(&dir, "..\\..\\evil.pdf").file_name().unwrap(), "_.._evil.pdf");
        assert_eq!(safe_name(&dir, "a/b:c.pdf").file_name().unwrap(), "a_b_c.pdf");
        std::fs::write(dir.join("guia.pdf"), "x").unwrap();
        assert_eq!(safe_name(&dir, "guia.pdf").file_name().unwrap(), "guia (2).pdf");
        assert!(safe_name(&dir, "..").starts_with(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ignored_dirs_and_worktree_detection() {
        for d in ["node_modules", "NODE_MODULES", "target", "dist", "build", ".next", "__pycache__", ".venv", ".relie-worktrees"] {
            assert!(is_ignored_dir(d), "{d} should be ignored");
        }
        for d in ["docs", "wiki", "Relie", "sources", "cards"] {
            assert!(!is_ignored_dir(d), "{d} should not be ignored");
        }

        let tmp = std::env::temp_dir().join(format!("relie-wt-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let wt = tmp.join("wt");
        let normal_repo = tmp.join("repo");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(normal_repo.join(".git")).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../.git/worktrees/wt\n").unwrap();
        assert!(is_git_worktree(&wt));
        assert!(!is_git_worktree(&normal_repo));
        assert!(is_inside_dir(&wt, &tmp));
        assert!(is_inside_dir(&tmp.join("nonexistent/child"), &tmp));
        assert!(!is_inside_dir(&tmp, &wt));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
