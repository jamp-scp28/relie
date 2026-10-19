//! Notes: the floating notepad.
use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// Newest edit first.
pub fn list_notes(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT id, text, updated_at FROM notes ORDER BY updated_at DESC, id DESC")?;
    let rows = st.query_map([], |r| Ok(json!({ "id": r.get::<_, i64>(0)?, "text": r.get::<_, String>(1)?, "updatedAt": r.get::<_, String>(2)? })))?;
    rows.collect()
}

pub fn add_note(c: &Connection, text: &str, now: &str) -> rusqlite::Result<i64> {
    c.execute("INSERT INTO notes (text, created_at, updated_at) VALUES (?1, ?2, ?2)", params![text, now])?;
    Ok(c.last_insert_rowid())
}

/// False when there's no such note.
pub fn update_note(c: &Connection, id: i64, text: &str, now: &str) -> rusqlite::Result<bool> {
    Ok(c.execute("UPDATE notes SET text = ?2, updated_at = ?3 WHERE id = ?1", params![id, text, now])? == 1)
}

pub fn delete_note(c: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM notes WHERE id = ?1", [id])? == 1)
}
