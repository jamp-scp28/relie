//! Launchpad shortcuts.
use rusqlite::{params, Connection};
use serde_json::{json, Value};

// ---------- launchpad ----------
pub fn list_shortcuts(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT id, label, kind, value FROM shortcuts ORDER BY id")?;
    let rows = st.query_map([], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "label": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?, "value": r.get::<_, String>(3)? }))
    })?;
    rows.collect()
}

pub fn get_shortcut(c: &Connection, id: i64) -> rusqlite::Result<Option<(String, String)>> {
    let mut st = c.prepare("SELECT kind, value FROM shortcuts WHERE id = ?1")?;
    let mut rows = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.next().transpose()
}

pub fn add_shortcut(c: &Connection, label: &str, kind: &str, value: &str, now: &str) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO shortcuts (label, kind, value, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![label, kind, value, now],
    )?;
    Ok(c.last_insert_rowid())
}

pub fn delete_shortcut(c: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM shortcuts WHERE id = ?1", [id])? == 1)
}
