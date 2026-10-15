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
