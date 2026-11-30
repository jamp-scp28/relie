//! Files a request points at (the library, a linked folder or the workspace), and converting them.
use super::{bad, e500, links, AppState, Error, Result};
use crate::domain::paths::{inside_link, private_to_relie};
use crate::infra::{db, pandoc};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// A file to upload or convert: inside a linked folder (`link`) or the workspace, never Relie's secrets or browser profile.
pub fn local_file(s: &AppState, link: Option<&str>, path: &str) -> Result<PathBuf> {
    let full = match link.map(|l| l.trim().trim_start_matches('@').to_ascii_lowercase()).filter(|l| !l.is_empty()) {
        Some(name) => {
            let found = db::links_named(&s.db.lock(), std::slice::from_ref(&name)).map_err(e500)?;
            let (_, base) = found.into_iter().next().ok_or_else(|| bad(format!("No linked folder named @{name}")))?;
            inside_link(Path::new(&base), path).map_err(Error::Bad)?
        }
        None if private_to_relie(path) => return Err(bad("That folder is private to Relie")),
        None => inside_link(&s.ws, path).map_err(Error::Bad)?,
    };
    if !full.is_file() {
        return Err(bad(format!("Not a file: {}", full.display())));
    }
    Ok(full)
}

/// Resolves a file path or link reference (workspace-relative, absolute, source/..., linked folder, etc.)
/// into an existing canonical filesystem path.
/// Only the workspace and linked folders are search roots; never the workspace's parent or the user's home.
pub fn resolve_path(s: &AppState, raw: &str, links: &[PathBuf]) -> Option<PathBuf> {
    resolve_in(&s.ws, raw, links)
}

fn resolve_in(ws: &Path, raw: &str, links: &[PathBuf]) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    // Strip file:// schemes
    let clean = if let Some(stripped) = raw.strip_prefix("file:///") {
        stripped
    } else if let Some(stripped) = raw.strip_prefix("file://") {
        stripped
    } else if let Some(stripped) = raw.strip_prefix("file:/") {
        stripped
    } else {
        raw
    };
    // Strip URL fragments (#L10-L20) or query params
    let clean = clean.split(['#', '?']).next().unwrap_or(clean).trim();
    let clean = clean.replace("%20", " ");
    if clean.is_empty() {
        return None;
    }

    // Windows URL path "/C:/..." -> "C:/..."
    let clean_str = if clean.starts_with('/') && clean.len() >= 3 && clean.chars().nth(2) == Some(':') {
        &clean[1..]
    } else {
        &clean
    };
    let p = Path::new(clean_str);

    // 1. Direct absolute path on disk
    if p.is_absolute() && p.exists() {
        return std::fs::canonicalize(p).ok();
    }

    // 2. Relative to workspace
    let ws_path = ws.join(p);
    if ws_path.exists() {
        return std::fs::canonicalize(&ws_path).ok();
    }

    // 3. Relative to any linked folder
    for link in links {
        let lp = link.join(p);
        if lp.exists() {
            return std::fs::canonicalize(&lp).ok();
        }
    }

    None
}

/// A file an agent pointed at in a reply, for the viewer: workspace-relative ("output/report.md"),
/// linked-folder-relative, or absolute (still confined to the workspace and linked folders by `allowed`).
pub fn viewable_path(s: &AppState, raw: &str) -> Result<PathBuf> {
    let links: Vec<PathBuf> = db::list_links(&s.db.lock())
        .map_err(e500)?
        .iter()
        .filter_map(|l| l["path"].as_str().map(PathBuf::from))
        .collect();
    let real = resolve_path(s, raw, &links)
        .ok_or_else(|| Error::NotFound(format!("Not found: {raw}")))?;
    if !real.is_file() || !allowed(&real, &s.ws, &links) {
        return Err(bad("This file cannot be previewed"));
    }
    Ok(real)
}

/// `real` (a resolved canonical path) is allowed to be previewed in Relie's viewer only when it sits
/// inside the workspace (minus Relie's private folders, its database and settings) or a linked folder,
/// and is not a credential/key/database file (`is_sensitive_path`). Everything else on disk is refused.
pub fn allowed(real: &Path, ws: &Path, links: &[PathBuf]) -> bool {
    if is_sensitive_path(real) {
        return false;
    }
    let under = |root: &Path| std::fs::canonicalize(root).ok().and_then(|r| real.strip_prefix(r).ok().map(Path::to_path_buf));
    if let Some(rel) = under(ws) {
        let rel_str = rel.to_string_lossy();
        return !(private_to_relie(&rel_str) || rel_str.starts_with("relie.db") || rel_str == "settings.json");
    }
    links.iter().any(|l| under(l).is_some())
}

/// Files that hold credentials, keys or whole databases, never served wherever they live: anything under
/// `.ssh`/`.aws`/`.gnupg`/`.kube`/`secrets`/`browser`, `.env*`, SSH private keys, `credentials.json`,
/// `*.pem`/`*.key`/`*.p12`/`*.pfx`/`*.dpapi`, `plugins.json`, `.git/config`, `.npmrc`, `.netrc`/`_netrc`,
/// `.pypirc`, `*.db`, `*.sqlite*` and `*.kdbx`.
pub fn is_sensitive_path(path: &Path) -> bool {
    for comp in path.components() {
        if let std::path::Component::Normal(seg) = comp {
            let s = seg.to_string_lossy().to_ascii_lowercase();
            if matches!(s.as_str(), ".ssh" | ".aws" | ".gnupg" | ".kube" | "secrets" | "browser") {
                return true;
            }
        }
    }
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) else { return false };
    if name == ".env"
        || name.starts_with(".env.")
        || matches!(
            name.as_str(),
            "id_rsa" | "id_ed25519" | "id_ecdsa" | "id_dsa" | "credentials.json" | "plugins.json" | ".npmrc" | ".netrc" | "_netrc" | ".pypirc"
        )
        || [".pem", ".key", ".p12", ".pfx", ".dpapi"].iter().any(|e| name.ends_with(e))
    {
        return true;
    }
    if name == "config"
        && path.parent().and_then(Path::file_name).is_some_and(|p| p.eq_ignore_ascii_case(".git"))
    {
        return true;
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() || ext == "db" => {
            ext == "db" || ext.starts_with("db-") || ext.starts_with("sqlite") || ext == "kdbx"
        }
        _ => false,
    }
}

/// Days a session's scratch folder (scratch/<session-id>/) outlives its last write.
pub const SCRATCH_DAYS: u64 = 7;

/// Deletes every scratch/<session-id>/ whose newest file is older than `max_age` (run at startup). Scratch is the
/// agents' throwaway space, so nothing there needs filing; what's worth keeping goes to library/.
pub fn sweep_scratch(ws: &Path, max_age: std::time::Duration) -> usize {
    use crate::domain::paths::{is_git_worktree, is_ignored_dir};
    fn newest(dir: &Path) -> Option<std::time::SystemTime> {
        let mut best = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            // Never traverse symlinks/junctions or heavy dependency/build/worktree directories on startup.
            if ft.is_symlink() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let p = e.path();
            if ft.is_dir() {
                if is_ignored_dir(&name) || is_git_worktree(&p) {
                    continue;
                }
                best = best.max(newest(&p));
            } else {
                best = best.max(e.metadata().and_then(|m| m.modified()).ok());
            }
        }
        best
    }
    let Ok(entries) = std::fs::read_dir(ws.join("scratch")) else { return 0 };
    let cutoff = std::time::SystemTime::now() - max_age;
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) && newest(&e.path()).is_some_and(|t| t < cutoff))
        .filter(|e| std::fs::remove_dir_all(e.path()).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_scratch_drops_only_stale_session_folders() {
        let ws = std::env::temp_dir().join(format!("relie-scratch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("scratch/old/sub")).unwrap();
        std::fs::create_dir_all(ws.join("scratch/new")).unwrap();
        std::fs::write(ws.join("scratch/old/sub/a.log"), "x").unwrap();
        std::fs::write(ws.join("scratch/new/b.log"), "x").unwrap();
        assert_eq!(sweep_scratch(&ws, std::time::Duration::from_secs(3600)), 0, "fresh folders stay");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(ws.join("scratch/new/b.log"), "y").unwrap();
        assert_eq!(sweep_scratch(&ws, std::time::Duration::from_millis(700)), 1);
        assert!(!ws.join("scratch/old").exists() && ws.join("scratch/new").exists());
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn previews_stay_in_the_workspace_and_links() {
        let root = std::env::temp_dir().join(format!("relie-view-{}", std::process::id()));
        let outside = std::env::temp_dir().join(format!("relie-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
        for d in ["ws/output", "ws/secrets", "repo/.git", "repo/.ssh", "other"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::create_dir_all(&outside).unwrap();
        let files = [
            "ws/output/a.md", "ws/secrets/api.json", "ws/settings.json", "ws/relie.db", "ws/plugins.json",
            "repo/b.json", "repo/.git/config", "repo/.npmrc", "repo/.netrc", "repo/.pypirc", "repo/app.db",
            "repo/data.sqlite", "repo/data.sqlite3", "repo/vault.kdbx", "repo/.env", "repo/.ssh/id_rsa",
            "other/c.txt", "ws.txt",
        ];
        for f in files {
            std::fs::write(root.join(f), "x").unwrap();
        }
        std::fs::write(outside.join("d.txt"), "x").unwrap();
        let (ws, links) = (root.join("ws"), vec![root.join("repo")]);
        let ok = |f: &str| allowed(&std::fs::canonicalize(root.join(f)).unwrap(), &ws, &links);
        assert!(ok("ws/output/a.md") && ok("repo/b.json"));
        assert!(!ok("ws/secrets/api.json"), "Relie's secrets stay private");
        assert!(!ok("ws/settings.json") && !ok("ws/relie.db"));
        assert!(!ok("other/c.txt"), "files outside the workspace and links are refused");
        assert!(!ok("ws.txt"), "the workspace's parent is not a preview root");
        assert!(!allowed(&std::fs::canonicalize(outside.join("d.txt")).unwrap(), &ws, &links));
        for f in ["ws/plugins.json", "repo/.git/config", "repo/.npmrc", "repo/.netrc", "repo/.pypirc",
                  "repo/app.db", "repo/data.sqlite", "repo/data.sqlite3", "repo/vault.kdbx", "repo/.env",
                  "repo/.ssh/id_rsa"] {
            assert!(!ok(f), "{f} must never be previewed");
        }
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn sensitive_paths_are_recognised() {
        for p in ["plugins.json", "a/PLUGINS.JSON", "r/.git/config", "r/.GIT/Config", "h/.npmrc", "h/.netrc",
                  "h/_netrc", "h/.pypirc", "x.db", "relie.db-wal", "x.sqlite", "x.sqlite3", "x.sqlite-journal",
                  "k/Vault.KDBX", ".env", ".env.local", "h/.ssh/known_hosts", "id_ed25519", "c.pem", "s.pfx"] {
            assert!(is_sensitive_path(Path::new(p)), "{p}");
        }
        for p in ["notes.md", "r/config", "r/.github/config", "db.md", "plugins.json.md", "x.dbx", "src/db/mod.rs"] {
            assert!(!is_sensitive_path(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn resolve_path_ignores_workspace_parent_and_home() {
        let root = std::env::temp_dir().join(format!("relie-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ws/output")).unwrap();
        std::fs::write(root.join("ws/output/a.md"), "x").unwrap();
        std::fs::create_dir_all(root.join("repo")).unwrap();
        std::fs::write(root.join("sibling.txt"), "x").unwrap();
        std::fs::write(root.join("repo/r.md"), "x").unwrap();
        let ws = root.join("ws");
        let canon = |f: &str| std::fs::canonicalize(root.join(f)).ok();
        assert_eq!(resolve_in(&ws, "output/a.md", &[]), canon("ws/output/a.md"));
        assert_eq!(resolve_in(&ws, "r.md", &[root.join("repo")]), canon("repo/r.md"));
        assert_eq!(resolve_in(&ws, "sibling.txt", &[]), None, "workspace parent is not a search root");
        let dir = root.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(resolve_in(&ws, &format!("{dir}/sibling.txt"), &[]), None, "nor its parent");
        // An absolute path still resolves, but `allowed` refuses it outside the workspace and links.
        let abs = resolve_in(&ws, &root.join("sibling.txt").to_string_lossy(), &[]).unwrap();
        assert!(!allowed(&abs, &ws, &[]));
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// library/<rel>, checked.
pub fn library_path(s: &AppState, rel: &str) -> Result<PathBuf> {
    inside_link(&s.ws.join("library"), rel).map_err(Error::Bad)
}

/// <linked folder>/<rel>, checked.
pub fn link_path(s: &AppState, name: &str, rel: &str) -> Result<PathBuf> {
    inside_link(&links::root(s, name)?, rel).map_err(Error::Bad)
}

/// Converts a document next to its source: Report.typ → Report.docx (to: docx, odt, md or html).
pub async fn convert(s: &AppState, link: Option<&str>, path: &str, to: Option<&str>, overwrite: bool) -> Result<Value> {
    let src = local_file(s, link, path)?;
    pandoc::convert(&src, to.unwrap_or("docx"), overwrite).await
}
