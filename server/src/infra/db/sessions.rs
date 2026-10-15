//! Agent sessions and their turns.
use rusqlite::{params, Connection};
use serde_json::{json, Value};

pub fn create_session(c: &Connection, id: &str, title: &str, engine: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO sessions (id, title, engine, status, created_at, updated_at) VALUES (?1, ?2, ?3, 'idle', ?4, ?4)",
        params![id, title, engine, now],
    )?;
    Ok(())
}

pub fn add_turn(c: &Connection, session: &str, role: &str, text: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO turns (session_id, role, text, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![session, role, text, now],
    )?;
    c.execute("UPDATE sessions SET updated_at = ?2 WHERE id = ?1", params![session, now])?;
    Ok(())
}

/// A finishing turn (idle/error) never overrides 'closed'; running (reopen) and closed always apply.
pub fn set_status(c: &Connection, session: &str, status: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE sessions SET status = ?2, updated_at = ?3
         WHERE id = ?1 AND (status != 'closed' OR ?2 IN ('running', 'closed'))",
        params![session, status, now],
    )?;
    Ok(())
}

pub fn set_cli_id(c: &Connection, session: &str, cli_id: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET cli_id = ?2 WHERE id = ?1", params![session, cli_id])?;
    Ok(())
}

pub struct SessionMeta {
    pub engine: String,
    pub cli_id: Option<String>,
    /// Linked folders this agent may use.
    pub dirs: Vec<String>,
    /// MCP servers this agent may use.
    pub mcp: Vec<String>,
}

/// What's needed to run the next turn of a session.
pub fn session_meta(c: &Connection, session: &str) -> rusqlite::Result<SessionMeta> {
    c.query_row("SELECT engine, cli_id, dirs, mcp FROM sessions WHERE id = ?1", [session], |r| {
        let (dirs, mcp): (String, String) = (r.get(2)?, r.get(3)?);
        Ok(SessionMeta {
            engine: r.get(0)?,
            cli_id: r.get(1)?,
            dirs: serde_json::from_str(&dirs).unwrap_or_default(),
            mcp: serde_json::from_str(&mcp).unwrap_or_default(),
        })
    })
}

pub fn set_mcp(c: &Connection, session: &str, mcp: &[String]) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET mcp = ?2 WHERE id = ?1", params![session, json!(mcp).to_string()])?;
    Ok(())
}

pub fn set_dirs(c: &Connection, session: &str, dirs: &[String]) -> rusqlite::Result<()> {
    c.execute("UPDATE sessions SET dirs = ?2 WHERE id = ?1", params![session, json!(dirs).to_string()])?;
    Ok(())
}

pub const SESSION_COLS: &str = "id, title, engine, status, created_at, updated_at,
  (SELECT text FROM turns t WHERE t.session_id = s.id AND t.role != 'user' ORDER BY t.id DESC LIMIT 1)";

pub fn session_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "engine": r.get::<_, String>(2)?,
        "status": r.get::<_, String>(3)?, "createdAt": r.get::<_, String>(4)?, "updatedAt": r.get::<_, String>(5)?,
        "last": r.get::<_, Option<String>>(6)?,
    }))
}

pub fn get_session(c: &Connection, id: &str) -> rusqlite::Result<Option<Value>> {
    let mut st = c.prepare(&format!("SELECT {SESSION_COLS} FROM sessions s WHERE id = ?1"))?;
    let mut rows = st.query_map([id], session_json)?;
    rows.next().transpose()
}

/// open = everything not closed (the Office); closed = History. Newest first.
/// ponytail: LIKE scan over titles; add FTS on turns if history gets huge.
pub fn list_sessions(c: &Connection, open: bool, q: Option<&str>, limit: i64) -> rusqlite::Result<Vec<Value>> {
    let op = if open { "!=" } else { "=" };
    let mut st = c.prepare(&format!(
        "SELECT {SESSION_COLS} FROM sessions s WHERE status {op} 'closed' AND title LIKE ?1
         ORDER BY created_at DESC LIMIT ?2"
    ))?;
    let rows = st.query_map(params![format!("%{}%", q.unwrap_or("")), limit], session_json)?;
    rows.collect()
}

pub fn get_turns(c: &Connection, session: &str) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT id, role, text, created_at FROM turns WHERE session_id = ?1 ORDER BY id")?;
    let rows = st.query_map([session], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "role": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?, "createdAt": r.get::<_, String>(3)? }))
    })?;
    rows.collect()
}

/// (open sessions, closed sessions, documents)
pub fn counts(c: &Connection) -> rusqlite::Result<(i64, i64, i64)> {
    let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0));
    Ok((
        one("SELECT COUNT(*) FROM sessions WHERE status != 'closed'")?,
        one("SELECT COUNT(*) FROM sessions WHERE status = 'closed'")?,
        one("SELECT COUNT(*) FROM documents")?,
    ))
}
