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
            let found = db::links_named(&s.db.lock().unwrap(), std::slice::from_ref(&name)).map_err(e500)?;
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

/// A file an agent pointed at in a reply, for the viewer: workspace-relative ("output/report.md") or absolute.
/// Only inside the workspace (never Relie's secrets/ or browser/) or a linked folder, judged on the resolved path so
/// a junction or symlink can't lead out.
pub fn viewable_path(s: &AppState, raw: &str) -> Result<PathBuf> {
    let raw = raw.trim();
    let p = Path::new(raw);
    let full = if p.is_absolute() { p.to_path_buf() } else { s.ws.join(p) };
    let real = std::fs::canonicalize(&full).map_err(|_| Error::NotFound(format!("Not found: {raw}")))?;
    let links: Vec<PathBuf> = db::list_links(&s.db.lock().unwrap())
        .map_err(e500)?
        .iter()
        .filter_map(|l| l["path"].as_str().map(PathBuf::from))
        .collect();
    if !real.is_file() || !allowed(&real, &s.ws, &links) {
        return Err(bad("Only files in the workspace or a linked folder can be previewed"));
    }
    Ok(real)
}

/// `real` (a resolved path) is in the workspace but not Relie's private folders, or in a linked folder.
fn allowed(real: &Path, ws: &Path, links: &[PathBuf]) -> bool {
    let under = |root: &Path| std::fs::canonicalize(root).ok().and_then(|r| real.strip_prefix(r).ok().map(Path::to_path_buf));
    if let Some(rel) = under(ws) {
        return !private_to_relie(&rel.to_string_lossy());
    }
    links.iter().any(|l| under(l).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_stay_in_the_workspace_and_links() {
        let root = std::env::temp_dir().join(format!("relie-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["ws/output", "ws/secrets", "repo", "other"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["ws/output/a.md", "ws/secrets/api.json", "repo/b.json", "other/c.txt"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        let (ws, links) = (root.join("ws"), vec![root.join("repo")]);
        let ok = |f: &str| allowed(&std::fs::canonicalize(root.join(f)).unwrap(), &ws, &links);
        assert!(ok("ws/output/a.md") && ok("repo/b.json"));
        assert!(!ok("ws/secrets/api.json"), "Relie's secrets stay private");
        assert!(!ok("other/c.txt"), "nothing outside the workspace and links");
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

/// Converts a document next to its source: Tarea3.typ → Tarea3.docx (to: docx, odt, md or html).
pub async fn convert(s: &AppState, link: Option<&str>, path: &str, to: Option<&str>, overwrite: bool) -> Result<Value> {
    let src = local_file(s, link, path)?;
    pandoc::convert(&src, to.unwrap_or("docx"), overwrite).await
}
