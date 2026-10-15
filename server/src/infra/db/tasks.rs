//! Priorities: tasks, imported deadlines, reminders.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

// ---------- priorities ----------
/// All tasks; the board does its own ordering (overdue first, then priority, then date).
pub fn list_tasks(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT id, title, due, priority, done_at, session_id, created_at, due_time FROM tasks ORDER BY id")?;
    let rows = st.query_map([], task_json)?;
    rows.collect()
}

pub fn task_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?, "due": r.get::<_, Option<String>>(2)?,
        "priority": r.get::<_, i64>(3)?, "doneAt": r.get::<_, Option<String>>(4)?,
        "sessionId": r.get::<_, Option<String>>(5)?, "createdAt": r.get::<_, String>(6)?,
        "dueTime": r.get::<_, Option<String>>(7)?,
    }))
}

pub fn add_task(c: &Connection, title: &str, due: Option<&str>, due_time: Option<&str>, priority: i64, now: &str) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO tasks (title, due, due_time, priority, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![title, due, due_time, priority, now],
    )?;
    Ok(c.last_insert_rowid())
}

/// Imported deadline (e.g. a course activity), keyed by its source URL. A re-import only moves the date/time, so your
/// edits to title, priority and done stay. Returns "added", "updated" or "same".
pub fn upsert_source_task(c: &Connection, source: &str, title: &str, due: &str, due_time: Option<&str>, now: &str) -> rusqlite::Result<&'static str> {
    let row: Option<(i64, Option<String>, Option<String>)> = c
        .query_row("SELECT id, due, due_time FROM tasks WHERE source = ?1", [source], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    Ok(match row {
        None => {
            c.execute(
                "INSERT INTO tasks (title, due, due_time, priority, created_at, source) VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                params![title, due, due_time, now, source],
            )?;
            "added"
        }
        Some((_, d, t)) if d.as_deref() == Some(due) && t.as_deref() == due_time => "same",
        Some((id, ..)) => {
            c.execute("UPDATE tasks SET due = ?2, due_time = ?3, reminded_at = NULL WHERE id = ?1", params![id, due, due_time])?;
            "updated"
        }
    })
}

/// Pending tasks whose date+time has arrived and haven't been reminded yet; marks them reminded.
/// `now_local` is "YYYY-MM-DD HH:MM" in local time (that's how dates/times are entered).
pub fn take_due_reminders(c: &Connection, now_local: &str) -> rusqlite::Result<Vec<Value>> {
    let due: Vec<Value> = {
        let mut st = c.prepare(
            "SELECT id, title, due, priority, done_at, session_id, created_at, due_time FROM tasks
             WHERE done_at IS NULL AND reminded_at IS NULL AND due IS NOT NULL AND due_time IS NOT NULL
               AND due || ' ' || due_time <= ?1",
        )?;
        let rows = st.query_map([now_local], task_json)?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for t in &due {
        c.execute("UPDATE tasks SET reminded_at = ?2 WHERE id = ?1", params![t["id"].as_i64(), now_local])?;
    }
    Ok(due)
}

/// Partial update from a validated JSON patch: title, due / dueTime (null clears), priority, done (bool), sessionId.
/// Moving the date or time re-arms the reminder. Returns false when the task doesn't exist.
pub fn update_task(c: &Connection, id: i64, patch: &Value, now: &str) -> rusqlite::Result<bool> {
    let set = |col: &str, v: &dyn rusqlite::ToSql| c.execute(&format!("UPDATE tasks SET {col} = ?2 WHERE id = ?1"), params![id, v]);
    if let Some(t) = patch["title"].as_str() {
        set("title", &t)?;
    }
    if patch.get("due").is_some() {
        set("due", &patch["due"].as_str())?;
    }
    if patch.get("dueTime").is_some() {
        set("due_time", &patch["dueTime"].as_str())?;
    }
    if patch.get("due").is_some() || patch.get("dueTime").is_some() {
        set("reminded_at", &None::<String>)?;
    }
    if let Some(p) = patch["priority"].as_i64() {
        set("priority", &p)?;
    }
    if let Some(done) = patch["done"].as_bool() {
        set("done_at", &done.then_some(now))?;
    }
    if patch.get("sessionId").is_some() {
        set("session_id", &patch["sessionId"].as_str())?;
    }
    c.query_row("SELECT COUNT(*) FROM tasks WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).map(|n| n == 1)
}

pub fn delete_task(c: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM tasks WHERE id = ?1", [id])? == 1)
}
