//! Links: outside folders (repos...) agents can be given by mentioning @name, and browsing them from the UI.
use super::{bad, e500, emit, AppState, Error, Result};
use crate::domain::paths::inside_link;
use crate::infra::db;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn list(s: &AppState) -> Result<Value> {
    let c = s.db.lock().unwrap();
    Ok(json!({ "links": db::list_links(&c).map_err(e500)? }))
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

/// False when there was no such link.
pub fn delete(s: &AppState, name: &str) -> bool {
    let c = s.db.lock().unwrap();
    let deleted = db::delete_link(&c, name).unwrap_or(false);
    let _ = db::tag_project_item(&c, "link", name, None);
    drop(c);
    if deleted {
        emit(s, json!({ "type": "links" }));
    }
    deleted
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
