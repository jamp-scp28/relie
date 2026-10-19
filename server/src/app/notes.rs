//! Notes: quick things to keep at hand (the floating notepad). Plain text; the first line reads as its title.
use super::{bad, e500, emit, AppState, Error, Result};
use crate::infra::db;
use serde_json::{json, Value};

pub fn list(s: &AppState) -> Result<Value> {
    Ok(json!({ "notes": db::list_notes(&s.db.lock().unwrap()).map_err(e500)? }))
}

fn clean(text: &str) -> Result<&str> {
    let t = text.trim();
    if t.is_empty() {
        return Err(bad("A note needs some text"));
    }
    Ok(t)
}

pub fn add(s: &AppState, text: &str) -> Result<Value> {
    let id = db::add_note(&s.db.lock().unwrap(), clean(text)?, &chrono::Utc::now().to_rfc3339()).map_err(e500)?;
    emit(s, json!({ "type": "notes" }));
    Ok(json!({ "id": id }))
}

pub fn update(s: &AppState, id: i64, text: &str) -> Result<Value> {
    if !db::update_note(&s.db.lock().unwrap(), id, clean(text)?, &chrono::Utc::now().to_rfc3339()).map_err(e500)? {
        return Err(Error::NotFound("No such note".into()));
    }
    emit(s, json!({ "type": "notes" }));
    Ok(json!({ "id": id }))
}

/// False when there was no such note.
pub fn delete(s: &AppState, id: i64) -> bool {
    let deleted = db::delete_note(&s.db.lock().unwrap(), id).unwrap_or(false);
    if deleted {
        emit(s, json!({ "type": "notes" }));
    }
    deleted
}
