//! Proposals: next steps an agent offered at the end of a turn (`<next-steps>`), waiting for the user's go.
use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// A session's proposals after a new turn: the fresh ones replace whatever it proposed before.
pub fn replace_proposals(c: &Connection, session: &str, steps: &[String], now: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM proposals WHERE session_id = ?1", [session])?;
    for step in steps {
        c.execute("INSERT INTO proposals (session_id, text, created_at) VALUES (?1, ?2, ?3)", params![session, step, now])?;
    }
    Ok(())
}

/// Every open proposal, newest session first, with its session's title and project.
pub fn list_proposals(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(
        "SELECT p.id, p.session_id, p.text, p.created_at, s.title, s.project FROM proposals p
         JOIN sessions s ON s.id = p.session_id WHERE s.status != 'closed' ORDER BY p.created_at DESC, p.id",
    )?;
    let rows = st.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "session": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?,
            "createdAt": r.get::<_, String>(3)?, "title": r.get::<_, String>(4)?, "project": r.get::<_, Option<String>>(5)?,
        }))
    })?;
    rows.collect()
}

/// Removes one proposal; (session, text) when it existed.
pub fn take_proposal(c: &Connection, id: i64) -> rusqlite::Result<Option<(String, String)>> {
    let found = c
        .query_row("SELECT session_id, text FROM proposals WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map(Some)
        .or_else(|e| if e == rusqlite::Error::QueryReturnedNoRows { Ok(None) } else { Err(e) })?;
    c.execute("DELETE FROM proposals WHERE id = ?1", [id])?;
    Ok(found)
}

/// Remembers a dismissed next step for its project.
pub fn add_declined(c: &Connection, project: &str, text: &str, now: &str) -> rusqlite::Result<()> {
    c.execute("INSERT INTO declined (project, text, created_at) VALUES (?1, ?2, ?3)", params![project, text, now])?;
    Ok(())
}

/// A project's steps the user declined since `since` (RFC 3339), newest first, at most 10.
pub fn declined_since(c: &Connection, project: &str, since: &str) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT text FROM declined WHERE project = ?1 COLLATE NOCASE AND created_at >= ?2 ORDER BY id DESC LIMIT 10",
    )?;
    let rows = st.query_map(params![project, since], |r| r.get(0))?;
    rows.collect()
}
