//! Priorities: tasks, imported deadlines, reminders.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

// ---------- priorities ----------
/// All tasks; the board does its own ordering (overdue first, then priority, then date).
/// When `include_archived` is false, tasks belonging to archived projects are excluded.
pub fn list_tasks(c: &Connection, include_archived: bool) -> rusqlite::Result<Vec<Value>> {
    let where_clause = if include_archived { "" } else { "WHERE archived = 0" };
    let sql = format!(
        "SELECT id, title, due, priority, done_at, session_id, created_at, due_time, project, archived, goal_id
         FROM tasks {where_clause} ORDER BY id"
    );
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map([], task_json)?;
    rows.collect()
}

pub fn task_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?, "due": r.get::<_, Option<String>>(2)?,
        "priority": r.get::<_, i64>(3)?, "doneAt": r.get::<_, Option<String>>(4)?,
        "sessionId": r.get::<_, Option<String>>(5)?, "createdAt": r.get::<_, String>(6)?,
        "dueTime": r.get::<_, Option<String>>(7)?,
        "project": r.get::<_, Option<String>>(8)?,
        "archived": r.get::<_, i64>(9)? != 0,
        "goal": r.get::<_, Option<i64>>(10)?,
    }))
}

pub fn add_task(
    c: &Connection,
    title: &str,
    due: Option<&str>,
    due_time: Option<&str>,
    priority: i64,
    project: Option<&str>,
    now: &str,
) -> rusqlite::Result<i64> {
    let is_arch: bool = project
        .and_then(|p| c.query_row("SELECT archived != 0 FROM projects WHERE name = ?1 COLLATE NOCASE", [p], |r| r.get(0)).ok())
        .unwrap_or(false);
    c.execute(
        "INSERT INTO tasks (title, due, due_time, priority, project, archived, created_at, goal_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![title, due, due_time, priority, project, if is_arch { 1 } else { 0 }, now, super::loose_group(c, project, now)?],
    )?;
    Ok(c.last_insert_rowid())
}

/// Imported deadline (e.g. a course activity), keyed by its source URL. A re-import only moves the date/time, so your
/// edits to title, priority and done stay. Returns "added", "updated" or "same".
pub fn upsert_source_task(
    c: &Connection,
    source: &str,
    title: &str,
    due: &str,
    due_time: Option<&str>,
    project: Option<&str>,
    now: &str,
) -> rusqlite::Result<&'static str> {
    let row: Option<(i64, Option<String>, Option<String>)> = c
        .query_row("SELECT id, due, due_time FROM tasks WHERE source = ?1", [source], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    Ok(match row {
        None => {
            let is_arch: bool = project
                .and_then(|p| c.query_row("SELECT archived != 0 FROM projects WHERE name = ?1 COLLATE NOCASE", [p], |r| r.get(0)).ok())
                .unwrap_or(false);
            c.execute(
                "INSERT INTO tasks (title, due, due_time, priority, project, archived, created_at, source, goal_id)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8)",
                params![title, due, due_time, project, if is_arch { 1 } else { 0 }, now, source, super::loose_group(c, project, now)?],
            )?;
            "added"
        }
        Some((_, d, t)) if d.as_deref() == Some(due) && t.as_deref() == due_time => "same",
        Some((id, ..)) => {
            c.execute("UPDATE tasks SET due = ?2, due_time = ?3, reminded_at = NULL WHERE id = ?1", params![id, due, due_time])?;
            if let Some(p) = project {
                c.execute("UPDATE tasks SET project = ?2 WHERE id = ?1 AND (project IS NULL OR project = '')", params![id, p])?;
            }
            "updated"
        }
    })
}

/// Pending tasks whose date+time has arrived and haven't been reminded yet; marks them reminded.
/// `now_local` is "YYYY-MM-DD HH:MM" in local time (that's how dates/times are entered).
pub fn take_due_reminders(c: &Connection, now_local: &str) -> rusqlite::Result<Vec<Value>> {
    let due: Vec<Value> = {
        let mut st = c.prepare(
            "SELECT id, title, due, priority, done_at, session_id, created_at, due_time, project, archived, goal_id FROM tasks
             WHERE done_at IS NULL AND reminded_at IS NULL AND archived = 0 AND due IS NOT NULL AND due_time IS NOT NULL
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

/// Partial update from a validated JSON patch: title, due / dueTime (null clears), priority, done (bool), sessionId, project, archived.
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
        if let Some(sid) = patch["sessionId"].as_str() {
            let sess_proj: Option<String> = c.query_row("SELECT project FROM sessions WHERE id = ?1", [sid], |r| r.get(0)).optional().unwrap_or(None);
            if let Some(sp) = sess_proj {
                c.execute("UPDATE tasks SET project = ?2 WHERE id = ?1 AND (project IS NULL OR project = '')", params![id, sp])?;
            }
        }
    }
    if patch.get("project").is_some() {
        set("project", &patch["project"].as_str())?;
    }
    if let Some(archived) = patch["archived"].as_bool() {
        set("archived", &if archived { 1 } else { 0 })?;
    }
    c.query_row("SELECT COUNT(*) FROM tasks WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).map(|n| n == 1)
}

/// Sets all tasks associated with a project to archived (or reopens them if archived is false).
pub fn set_project_tasks_archived(c: &Connection, project: &str, archived: bool) -> rusqlite::Result<usize> {
    let p_tag = format!("%p:{}%", project);
    let bracket_tag = format!("[{}]%", project);
    let flag = if archived { 1 } else { 0 };
    c.execute(
        "UPDATE tasks SET archived = ?2
         WHERE (project = ?1 COLLATE NOCASE
            OR session_id IN (SELECT id FROM sessions WHERE project = ?1 COLLATE NOCASE)
            OR title LIKE ?3 COLLATE NOCASE
            OR title LIKE ?4 COLLATE NOCASE)",
        params![project, flag, p_tag, bracket_tag],
    )
}

pub fn delete_task(c: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM tasks WHERE id = ?1", [id])? == 1)
}
