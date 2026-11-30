//! Library: documents filed under library/, the project wikis' index gaps, and housekeeping (move/rename/trash,
//! never delete). The files on disk stay the source of truth; every change ends with a rescan + a "library" event.
use super::{e500, emit, AppState, Error, Result};
use crate::domain::paths::{inside, is_git_worktree, is_ignored_dir, safe_name};
use crate::infra::db;
use serde_json::{json, Value};
use std::path::Path;

/// Remove folders left empty under the library (never the library itself).
fn prune_empty(lib: &Path, mut dir: Option<&Path>) {
    while let Some(d) = dir.filter(|d| d.starts_with(lib) && *d != lib) {
        if std::fs::remove_dir(d).is_err() {
            break; // not empty (or gone): stop climbing
        }
        dir = d.parent();
    }
}

/// Library projects (top-level folders) and the files their README.md index doesn't mention yet
/// (the project-wiki skill). A file counts as indexed when the README contains its path within the project or its
/// name. README.md / log.md themselves and hidden files don't need a line.
/// ponytail: substring match, a file named "a.pdf" is "indexed" if any line mentions it; good enough for a nudge.
pub fn index_gaps(lib: &Path) -> Vec<(String, Vec<String>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let p = e.path();
            if ft.is_dir() {
                if is_ignored_dir(&name) || is_git_worktree(&p) {
                    continue;
                }
                walk(root, &p, out);
            } else if ft.is_file() {
                out.push(p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let Ok(entries) = std::fs::read_dir(lib) else { return Vec::new() };
    let mut gaps = Vec::new();
    for e in entries.flatten().filter(|e| {
        let name = e.file_name().to_string_lossy().to_string();
        e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())
            && !name.starts_with('.')
            && !is_ignored_dir(&name)
            && !is_git_worktree(&e.path())
    }) {
        let root = e.path();
        let readme = std::fs::read_to_string(root.join("README.md")).unwrap_or_default();
        let mut files = Vec::new();
        walk(&root, &root, &mut files);
        let mut missing: Vec<String> = files
            .into_iter()
            .filter(|f| !matches!(f.as_str(), "README.md" | "log.md"))
            .filter(|f| !readme.contains(f.as_str()) && !readme.contains(f.rsplit('/').next().unwrap_or(f)))
            .collect();
        if !missing.is_empty() {
            missing.sort();
            gaps.push((e.file_name().to_string_lossy().to_string(), missing));
        }
    }
    gaps.sort();
    gaps
}

/// {gaps: {project: [files not in its README index]}} for the Library's "not indexed" badges.
pub fn gaps(s: &AppState) -> Value {
    let map: serde_json::Map<String, Value> = index_gaps(&s.ws.join("library")).into_iter().map(|(p, f)| (p, json!(f))).collect();
    json!({ "gaps": map })
}

/// Rebuilds the documents index from disk and tells the UI.
pub fn reindex(s: &AppState) -> Result<()> {
    db::rescan_library(&mut s.db.lock(), &s.ws).map_err(e500)?;
    emit(s, json!({ "type": "library" }));
    Ok(())
}

/// Moves/renames a document; both paths relative to library/ (e.g. "guides/rust/guide.pdf"); the extension stays.
/// A PDF carries its summary .md and its extracted text along.
pub fn move_doc(s: &AppState, from_rel: &str, to_rel: &str) -> Result<Value> {
    let lib = s.ws.join("library");
    let (from, to) = (inside(&lib, from_rel).map_err(Error::Bad)?, inside(&lib, to_rel).map_err(Error::Bad)?);
    if !from.is_file() {
        return Err(Error::NotFound(format!("library/{from_rel} not found")));
    }
    let ext = |p: &Path| p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext(&from) != ext(&to) {
        let want = ext(&from);
        let msg = if want.is_empty() { "The new name must not add an extension".to_string() } else { format!("The new name must end in .{want}") };
        return Err(Error::Bad(msg));
    }
    if to.exists() {
        return Err(Error::Conflict(format!("library/{} already exists", to_rel.trim())));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(e500)?;
    }
    std::fs::rename(&from, &to).map_err(e500)?;
    // ponytail: only an exact file tag follows; folder tags stay put (folders aren't moved from the UI)
    let _ = db::move_project_item(&s.db.lock(), "library", from_rel.trim(), to_rel.trim());

    // a PDF's summary goes with it; "notes.txt" must not drag an unrelated "notes.md" along
    let md = from.with_extension("md");
    if from.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) && md.exists() {
        let _ = std::fs::rename(&md, to.with_extension("md"));
    }
    // and so does its extracted text (<dir>/.text/<stem>.txt)
    let (old_txt, new_txt) = (db::text_of(&from), db::text_of(&to));
    if old_txt.exists() && !new_txt.exists() && new_txt.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) {
        let _ = std::fs::rename(&old_txt, &new_txt);
        prune_empty(&lib, old_txt.parent());
    }
    prune_empty(&lib, from.parent());
    reindex(s)?;
    Ok(json!({ "path": to.strip_prefix(&lib).unwrap_or(&to).to_string_lossy().replace('\\', "/") }))
}

/// Moves a document to workspace/trash/<timestamp>-<name> (recoverable by hand).
pub fn trash_doc(s: &AppState, rel: &str) -> Result<Value> {
    let lib = s.ws.join("library");
    let from = inside(&lib, rel).map_err(Error::Bad)?;
    if !from.is_file() {
        return Err(Error::NotFound(format!("library/{rel} not found")));
    }
    let trash = s.ws.join("trash");
    std::fs::create_dir_all(&trash).map_err(e500)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let name = from.file_name().unwrap_or_default().to_string_lossy().to_string();
    let to = trash.join(format!("{stamp}-{name}"));
    std::fs::rename(&from, &to).map_err(e500)?;
    let _ = db::tag_project_item(&s.db.lock(), "library", rel.trim(), None);
    // a PDF's summary goes with it; "notes.txt" must not drag an unrelated "notes.md" along
    let md = from.with_extension("md");
    if from.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) && md.exists() {
        let _ = std::fs::rename(&md, to.with_extension("md"));
    }
    let txt = db::text_of(&from);
    if txt.exists() {
        let _ = std::fs::rename(&txt, to.with_extension("txt"));
        prune_empty(&lib, txt.parent());
    }
    prune_empty(&lib, from.parent());
    reindex(s)?;
    Ok(json!({ "trashed": format!("trash/{stamp}-{name}") }))
}

/// Every document, plus every folder (so empty ones show up in the tree too).
pub fn documents(s: &AppState) -> Result<Value> {
    fn folders(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let p = e.path();
            if name.starts_with('.') || is_ignored_dir(&name) || is_git_worktree(&p) {
                continue;
            }
            out.push(p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/"));
            folders(root, &p, out);
        }
    }
    let lib = s.ws.join("library");
    let mut dirs = Vec::new();
    folders(&lib, &lib, &mut dirs);
    dirs.sort();
    let c = s.db.lock();
    Ok(json!({ "documents": db::list_documents(&c).map_err(e500)?, "folders": dirs }))
}

/// library/<dir> ("" = the library itself), checked.
fn library_dir(s: &AppState, dir: &str) -> Result<std::path::PathBuf> {
    let lib = s.ws.join("library");
    let dir = dir.trim().trim_matches('/');
    if dir.is_empty() {
        return Ok(lib);
    }
    inside(&lib, dir).map_err(Error::Bad)
}

/// Saves an uploaded file into library/<dir> (created if missing). A taken name gets " (2)", never overwritten.
pub fn upload(s: &AppState, dir: &str, name: &str, bytes: &[u8]) -> Result<Value> {
    let folder = library_dir(s, dir)?;
    std::fs::create_dir_all(&folder).map_err(e500)?;
    let path = safe_name(&folder, name);
    std::fs::write(&path, bytes).map_err(e500)?;
    reindex(s)?;
    let lib = s.ws.join("library");
    Ok(json!({ "path": path.strip_prefix(&lib).unwrap_or(&path).to_string_lossy().replace('\\', "/") }))
}

/// An image or offloaded text pasted into a prompt: saved to downloads/attachments/ (not the library, whose
/// top-level folders are projects), answered with its workspace path for the agent to open.
pub fn attach(s: &AppState, name: &str, bytes: &[u8]) -> Result<Value> {
    save_attachment(&s.ws, name, bytes)
}

fn save_attachment(ws: &std::path::Path, name: &str, bytes: &[u8]) -> Result<Value> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "txt" | "md") {
        return Err(Error::Bad(
            "Only images (png, jpg, gif, webp) or text (txt, md) can be attached".into(),
        ));
    }
    let dir = ws.join("downloads").join("attachments");
    std::fs::create_dir_all(&dir).map_err(e500)?;
    let path = safe_name(&dir, name);
    std::fs::write(&path, bytes).map_err(e500)?;
    Ok(json!({ "path": path.strip_prefix(ws).unwrap_or(&path).to_string_lossy().replace('\\', "/") }))
}

pub fn new_folder(s: &AppState, rel: &str) -> Result<Value> {
    if rel.trim().trim_matches('/').is_empty() {
        return Err(Error::Bad("Give the folder a name".into()));
    }
    let folder = library_dir(s, rel)?;
    if folder.exists() {
        return Err(Error::Conflict(format!("library/{} already exists", rel.trim())));
    }
    std::fs::create_dir_all(&folder).map_err(e500)?;
    emit(s, json!({ "type": "library" }));
    Ok(json!({ "path": rel.trim().trim_matches('/') }))
}

/// Shows a library folder (or a file, selected) in Explorer.
pub fn reveal(s: &AppState, rel: &str) -> Result<Value> {
    let path = library_dir(s, rel)?;
    if !path.exists() {
        return Err(Error::NotFound(format!("library/{rel} not found")));
    }
    crate::infra::os::reveal(&path).map_err(e500)?;
    Ok(json!({ "ok": true }))
}

pub fn search(s: &AppState, q: &str) -> Result<Value> {
    let c = s.db.lock();
    Ok(json!({ "results": db::search(&c, q).map_err(e500)? }))
}

/// Counts for the hubs: open and closed agent sessions, documents.
pub fn stats(s: &AppState) -> Result<Value> {
    let c = s.db.lock();
    let (open, closed, documents) = db::counts(&c).map_err(e500)?;
    Ok(json!({ "open": open, "closed": closed, "documents": documents }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::paths::inside;
    use std::path::Path;

    #[test]
    fn refuses_paths_outside_library() {
        let lib = Path::new("C:/ws/library");
        assert!(inside(lib, "guides/rust/x.pdf").is_ok());

        // project index gaps: README.md/log.md/hidden exempt; indexed by sub-path or by name
        let ws = std::env::temp_dir().join(format!("relie-gaps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("Taxes/wiki")).unwrap();
        std::fs::create_dir_all(ws.join("Taxes/node_modules/pkg")).unwrap();
        std::fs::create_dir_all(ws.join("stray-wt")).unwrap();
        for f in ["README.md", "log.md", ".DS_Store", "a.pdf", "b.pdf", "wiki/totals.md", "node_modules/pkg/index.js"] {
            std::fs::write(ws.join("Taxes").join(f), "").unwrap();
        }
        std::fs::write(ws.join("stray-wt/.git"), "gitdir: ../repo/.git/worktrees/stray-wt\n").unwrap();
        std::fs::write(ws.join("stray-wt/untracked.md"), "").unwrap();
        std::fs::write(ws.join("Taxes/README.md"), "# Taxes\n## Index\n- `a.pdf` — bank cert\n").unwrap();
        assert_eq!(index_gaps(&ws), vec![("Taxes".to_string(), vec!["b.pdf".to_string(), "wiki/totals.md".to_string()])]);
        std::fs::remove_dir_all(&ws).unwrap();
        for bad in ["../relie.db", "a/../../x.pdf", "C:/Windows/x.pdf", "/etc/passwd", "", "  "] {
            assert!(inside(lib, bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn prunes_only_empty_folders_below_library() {
        let lib = std::env::temp_dir().join(format!("relie-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib);
        std::fs::create_dir_all(lib.join("a/b/c")).unwrap();
        std::fs::write(lib.join("a/keep.pdf"), b"x").unwrap();
        prune_empty(&lib, Some(&lib.join("a/b/c")));
        assert!(!lib.join("a/b").exists() && lib.join("a/keep.pdf").exists() && lib.exists());
        std::fs::remove_dir_all(&lib).unwrap();
    }

    #[test]
    fn saves_image_and_text_attachments_only() {
        let ws = std::env::temp_dir().join(format!("relie-attach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        let md = save_attachment(&ws, "pasted-1.md", b"hello world").unwrap();
        assert_eq!(md["path"], "downloads/attachments/pasted-1.md");
        assert_eq!(std::fs::read(ws.join("downloads/attachments/pasted-1.md")).unwrap(), b"hello world");

        let txt = save_attachment(&ws, "note.txt", b"abc").unwrap();
        assert_eq!(txt["path"], "downloads/attachments/note.txt");

        assert!(save_attachment(&ws, "bad.exe", b"nope").is_err());
        std::fs::remove_dir_all(&ws).unwrap();
    }
}
