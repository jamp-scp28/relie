//! Links: outside folders (repos...) agents can be given by mentioning @name, and browsing them from the UI.
use super::{bad, e500, emit, AppState, Error, Result};
use crate::domain::paths::inside_link;
use crate::infra::{codemap, db};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn list(s: &AppState) -> Result<Value> {
    let mut links = db::list_links(&s.db.lock().unwrap()).map_err(e500)?;
    // For the Map button: has a code map (workspace/maps/<name>/), has an ARCHITECTURE.md (in the repo).
    for l in links.iter_mut() {
        let (name, path) = (l["name"].as_str().unwrap_or_default().to_string(), l["path"].as_str().unwrap_or_default().to_string());
        l["mapped"] = json!(codemap::map_path(&s.ws, &name).is_some());
        l["architecture"] = json!(!path.is_empty() && Path::new(&path).join("ARCHITECTURE.md").is_file());
    }
    Ok(json!({ "links": links }))
}

/// Links an existing folder as @name.
pub fn add(s: &AppState, name: &str, path: &str) -> Result<Value> {
    let name = name.trim().to_ascii_lowercase();
    let valid = (1..=40).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if !valid {
        return Err(bad("Name: 1-40 letters, digits or dashes (used as @name in prompts)"));
    }
    let path = PathBuf::from(path.trim().trim_matches('"'));
    if !path.is_absolute() || !path.is_dir() {
        return Err(bad(r"Path must be an existing folder, written in full (e.g. C:\Users\you\repo)"));
    }
    let path = std::path::absolute(&path).map_err(e500)?.display().to_string();
    if !db::add_link(&s.db.lock().unwrap(), &name, &path, &chrono::Utc::now().to_rfc3339()).map_err(e500)? {
        return Err(Error::Conflict(format!("@{name} already exists")));
    }
    emit(s, json!({ "type": "links" }));
    Ok(json!({ "name": name, "path": path }))
}

/// Links every subfolder of `parent` as its own @link, named after the folder (e.g. a folder full of repos).
/// Subfolders already linked (same path, under any name) are skipped; a name another folder already has gets -2, -3….
/// Existing links are never changed, so running it again later only adds the new subfolders.
pub fn add_each(s: &AppState, parent: &str) -> Result<Value> {
    let parent = PathBuf::from(parent.trim().trim_matches('"'));
    if !parent.is_absolute() || !parent.is_dir() {
        return Err(bad(r"Path must be an existing folder, written in full (e.g. C:\Users\you\source\repos)"));
    }
    let parent = std::path::absolute(&parent).map_err(e500)?;
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&parent)
        .map_err(e500)?
        .flatten()
        // real folders only: no files, no symlinks/junctions (they can point anywhere), no hidden ones like .git
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    let c = s.db.lock().unwrap();
    let existing: Vec<(String, String)> = db::list_links(&c)
        .map_err(e500)?
        .iter()
        .map(|l| (l["name"].as_str().unwrap_or_default().to_string(), l["path"].as_str().unwrap_or_default().to_string()))
        .collect();
    let (added, skipped) = plan_links(&existing, &dirs);
    let now = chrono::Utc::now().to_rfc3339();
    for (name, path) in &added {
        db::add_link(&c, name, path, &now).map_err(e500)?;
    }
    drop(c);
    if !added.is_empty() {
        emit(s, json!({ "type": "links" }));
    }
    let added: Vec<Value> = added.into_iter().map(|(name, path)| json!({ "name": name, "path": path })).collect();
    Ok(json!({ "added": added, "skipped": skipped }))
}

/// Same folder? Windows paths: case and slash direction don't matter, nor a trailing slash.
fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    norm(a) == norm(b)
}

/// A folder name as a link name: lowercase ASCII letters, digits and dashes, at most `max` chars.
fn link_name(folder: &str, max: usize) -> String {
    let mut out = String::new();
    for c in folder.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.chars().take(max).collect::<String>().trim_end_matches('-').to_string()
}

/// (links to add as (name, path), skipped folders with why) for these subfolders, given the links that exist.
fn plan_links(existing: &[(String, String)], dirs: &[PathBuf]) -> (Vec<(String, String)>, Vec<Value>) {
    let mut taken: std::collections::HashSet<String> = existing.iter().map(|(n, _)| n.clone()).collect();
    let mut known: Vec<(String, String)> = existing.to_vec();
    let (mut added, mut skipped) = (Vec::new(), Vec::new());
    for dir in dirs {
        let path = dir.display().to_string();
        if let Some((name, _)) = known.iter().find(|(_, p)| same_path(p, &path)) {
            skipped.push(json!({ "path": path, "reason": format!("already linked as @{name}") }));
            continue;
        }
        let folder = dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let base = link_name(&folder, 40);
        if base.is_empty() {
            skipped.push(json!({ "path": path, "reason": "no letters or digits to name it by" }));
            continue;
        }
        let mut name = base.clone();
        let mut n = 2;
        while taken.contains(&name) {
            let suffix = format!("-{n}");
            name = format!("{}{suffix}", link_name(&base, 40 - suffix.len()));
            n += 1;
        }
        taken.insert(name.clone());
        known.push((name.clone(), path.clone()));
        added.push((name, path));
    }
    (added, skipped)
}

/// False when there was no such link.
pub fn delete(s: &AppState, name: &str) -> bool {
    let c = s.db.lock().unwrap();
    let deleted = db::delete_link(&c, name).unwrap_or(false);
    let _ = db::tag_project_item(&c, "link", name, None);
    drop(c);
    if deleted {
        // Its code map (workspace/maps/<name>/) goes with it; a new link under the same name starts clean.
        let _ = std::fs::remove_dir_all(codemap::map_dir(&s.ws, name));
        emit(s, json!({ "type": "links" }));
    }
    deleted
}

// ---------- code map (CODEMAP.md in workspace/maps/<link>/) ----------
/// Builds the code map of @name now (the "Map" button, `codemap.ps1 build`). Building it once opts the repo in:
/// from then on it's refreshed before every agent that gets the repo. `force` parses every file again.
pub async fn build_map(s: &AppState, name: &str, force: bool, tokens: Option<usize>) -> Result<Value> {
    let repo = root(s, name)?;
    if !repo.is_dir() {
        return Err(Error::NotFound("Linked directory does not exist on disk".into()));
    }
    let out = codemap::map_dir(&s.ws, name);
    // No budget given: keep the one it was last built with.
    let (title, tokens) = (name.to_string(), tokens.unwrap_or_else(|| codemap::last_tokens(&out)));
    let built = tokio::task::spawn_blocking(move || codemap::build(&repo, &title, &out, tokens, force))
        .await
        .map_err(e500)?
        .map_err(Error::Internal)?;
    emit(s, json!({ "type": "links" }));
    Ok(json!({ "link": name, "map": format!("maps/{name}/{}", codemap::MAP_FILE), "built": built }))
}

/// GET /links/{name}/map: the map's text, or 404 if the repo was never mapped.
pub fn read_map(s: &AppState, name: &str) -> Result<Value> {
    root(s, name)?;
    let path = codemap::map_path(&s.ws, name).ok_or_else(|| Error::NotFound(format!("@{name} has no map yet: build it first")))?;
    let text = std::fs::read_to_string(&path).map_err(e500)?;
    Ok(json!({ "link": name, "map": format!("maps/{name}/{}", codemap::MAP_FILE), "text": text }))
}

/// Before a turn: refreshes the map of every linked folder that has one (only files that changed are parsed again;
/// nothing changed costs a stat per file). Returns, per link, the line the prompt shows next to its path:
/// " · map: maps/<name>/CODEMAP.md · architecture: ARCHITECTURE.md" (each part only if it exists). A failed refresh
/// keeps the last map rather than holding up the agent.
pub async fn refresh_maps(s: &AppState, linked: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::with_capacity(linked.len());
    for (name, path) in linked {
        let mut extra = String::new();
        if codemap::map_path(&s.ws, name).is_some() {
            let (repo, title, dir) = (PathBuf::from(path), name.clone(), codemap::map_dir(&s.ws, name));
            let tokens = codemap::last_tokens(&dir);
            let job = tokio::task::spawn_blocking(move || codemap::build(&repo, &title, &dir, tokens, false));
            match tokio::time::timeout(std::time::Duration::from_secs(20), job).await {
                Ok(Ok(Err(e))) => eprintln!("codemap @{name}: {e}"),
                Err(_) => eprintln!("codemap @{name}: still building after 20s; using the last map"),
                _ => {}
            }
            extra += &format!(" · map: maps/{name}/{}", codemap::MAP_FILE);
        }
        if Path::new(path).join("ARCHITECTURE.md").is_file() {
            extra += " · architecture: ARCHITECTURE.md";
        }
        out.push(extra);
    }
    out
}

/// The linked folder's path on disk.
pub fn root(s: &AppState, name: &str) -> Result<PathBuf> {
    let c = s.db.lock().unwrap();
    db::get_link(&c, name).map_err(e500)?.map(PathBuf::from).ok_or_else(|| Error::NotFound("No such link".into()))
}

fn walk_link_dir(root: &Path, dir: &Path, files: &mut Vec<Value>, max_files: usize) {
    if files.len() >= max_files {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries_vec = entries.flatten().collect::<Vec<_>>();
    entries_vec.sort_by_key(|e| e.path());
    for entry in entries_vec {
        if files.len() >= max_files {
            break;
        }
        // never follow symlinks/junctions: they can point outside the linked folder (or loop)
        if entry.file_type().map_or(true, |t| t.is_symlink()) {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && name != ".env" && name != ".env.example" && name != ".gitignore" {
            continue;
        }
        if matches!(name.as_str(), "node_modules" | "target" | "dist" | "__pycache__" | "venv" | ".venv" | ".turbo" | "build" | ".next") {
            continue;
        }
        if path.is_dir() {
            walk_link_dir(root, &path, files, max_files);
        } else if path.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let parent_rel = path.parent().and_then(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            files.push(json!({ "path": rel, "name": name, "category": parent_rel, "size": size }));
        }
    }
}

/// The linked folder's files (first 500, sorted), for browsing in the UI.
pub fn files(s: &AppState, name: &str) -> Result<Value> {
    let root = root(s, name)?;
    if !root.is_dir() {
        return Err(Error::NotFound("Linked directory does not exist on disk".into()));
    }
    let mut files = Vec::new();
    // ponytail: first 500 files, sorted; page it if big repos need browsing
    walk_link_dir(&root, &root, &mut files, 500);
    let truncated = files.len() >= 500;
    Ok(json!({ "name": name, "root": root.display().to_string(), "files": files, "truncated": truncated }))
}

pub fn move_file(s: &AppState, name: &str, from_rel: &str, to_rel: &str) -> Result<Value> {
    let root = root(s, name)?;
    let from = inside_link(&root, from_rel).map_err(Error::Bad)?;
    let to = inside_link(&root, to_rel).map_err(Error::Bad)?;
    if !from.is_file() {
        return Err(Error::NotFound(format!("{from_rel} not found")));
    }
    if to.exists() {
        return Err(Error::Conflict(format!("{to_rel} already exists")));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(e500)?;
    }
    std::fs::rename(&from, &to).map_err(e500)?;
    emit(s, json!({ "type": "links" }));
    Ok(json!({ "path": to.strip_prefix(&root).unwrap_or(&to).to_string_lossy().replace('\\', "/") }))
}

/// Moves a linked folder's file to workspace/trash (never deleted).
pub fn trash_file(s: &AppState, name: &str, rel: &str) -> Result<Value> {
    let root = root(s, name)?;
    let from = inside_link(&root, rel).map_err(Error::Bad)?;
    if !from.is_file() {
        return Err(Error::NotFound(format!("{rel} not found")));
    }
    let trash = s.ws.join("trash");
    std::fs::create_dir_all(&trash).map_err(e500)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let fname = from.file_name().unwrap_or_default().to_string_lossy().to_string();
    let to = trash.join(format!("{stamp}-{name}-{fname}"));
    std::fs::rename(&from, &to).map_err(e500)?;
    emit(s, json!({ "type": "links" }));
    Ok(json!({ "trashed": format!("trash/{stamp}-{name}-{fname}") }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_each_subfolder_once() {
        let existing = vec![("api".to_string(), r"C:\repos\API".to_string()), ("web".to_string(), r"D:\elsewhere\web".to_string())];
        let dirs: Vec<PathBuf> =
            [r"C:\repos\api", r"C:\repos\web", r"C:\repos\My App (v2)", r"C:\repos\my-app-v2", r"C:\repos\Ñandú"].iter().map(PathBuf::from).collect();
        let (added, skipped) = plan_links(&existing, &dirs);
        let added: Vec<(&str, &str)> = added.iter().map(|(n, p)| (n.as_str(), p.as_str())).collect();
        assert_eq!(
            added,
            [
                ("web-2", r"C:\repos\web"), // the name belongs to another folder
                ("my-app-v2", r"C:\repos\My App (v2)"),
                ("my-app-v2-2", r"C:\repos\my-app-v2"), // clashes with the one just added
                ("and", r"C:\repos\Ñandú"),
            ]
        );
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0]["reason"], "already linked as @api", "same path, different case");
        assert_eq!(link_name(&"x".repeat(50), 40).len(), 40);
    }
}
