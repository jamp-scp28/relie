//! Launchpad: saved one-click shortcuts. A 'url' shortcut is opened by the server in your default browser/app;
//! a 'prompt' shortcut is run by the UI as a new agent. Values can contain {blanks} filled in at run time.
use super::{bad, e500, emit, AppState, Error, Result};
use crate::domain::shortcuts::{fill, openable};
use crate::infra::db;
use serde_json::{json, Value};
use std::collections::HashMap;

pub fn list(s: &AppState) -> Result<Value> {
    Ok(json!({ "shortcuts": db::list_shortcuts(&s.db.lock().unwrap()).map_err(e500)? }))
}

pub fn add(s: &AppState, label: &str, kind: &str, value: &str) -> Result<Value> {
    let (label, value) = (label.trim(), value.trim());
    if label.is_empty() || value.is_empty() {
        return Err(bad("Label and value are required"));
    }
    match kind {
        "url" if !openable(value) => return Err(bad("Links must start with https://, http://, music://, itmss:// or mailto:")),
        "url" | "prompt" => {}
        _ => return Err(bad("kind must be 'url' or 'prompt'")),
    }
    let id = db::add_shortcut(&s.db.lock().unwrap(), label, kind, value, &chrono::Utc::now().to_rfc3339()).map_err(e500)?;
    emit(s, json!({ "type": "shortcuts" }));
    Ok(json!({ "id": id }))
}

/// False when there was no such shortcut.
pub fn delete(s: &AppState, id: i64) -> bool {
    let deleted = db::delete_shortcut(&s.db.lock().unwrap(), id).unwrap_or(false);
    if deleted {
        emit(s, json!({ "type": "shortcuts" }));
    }
    deleted
}

/// Fills the blanks of a saved 'url' shortcut and opens it. Only saved shortcuts can be opened (no "open this
/// arbitrary target"), and the filled result must still be an allowed link.
pub fn open(s: &AppState, id: i64, values: &HashMap<String, String>) -> Result<Value> {
    let (kind, value) = db::get_shortcut(&s.db.lock().unwrap(), id).map_err(e500)?.ok_or_else(|| Error::NotFound("No such shortcut".into()))?;
    if kind != "url" {
        return Err(bad("Only link shortcuts open on the PC; prompt shortcuts run as agents from the UI"));
    }
    let target = fill(&value, values, true).map_err(Error::Bad)?;
    if !openable(&target) {
        return Err(bad("That doesn't resolve to an allowed link"));
    }
    // explorer.exe hands a URL to its registered app (browser, Apple Music, mail) without a shell.
    std::process::Command::new("explorer.exe").arg(&target).spawn().map_err(e500)?;
    Ok(json!({ "opened": target }))
}
