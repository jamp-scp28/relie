//! Persistent cross-session memories (Hermes-style).
//! Stored in SQLite (`memories` table), scoped either globally (`project = NULL`) or per-project.
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: i64,
    pub key: String,
    pub content: String,
    pub kind: String,
    pub project: Option<String>,
    pub source_session: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn row_to_memory(r: &Row<'_>) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: r.get(0)?,
        key: r.get(1)?,
        content: r.get(2)?,
        kind: r.get(3)?,
        project: r.get(4)?,
        source_session: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

/// Ensures the `memories` table and its indexes exist. Safe to call repeatedly.
pub fn ensure_memories_table(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS memories (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           key TEXT NOT NULL,
           content TEXT NOT NULL,
           kind TEXT NOT NULL DEFAULT 'memory',
           project TEXT,
           source_session TEXT,
           created_at TEXT NOT NULL,
           updated_at TEXT NOT NULL
         );
         CREATE UNIQUE INDEX IF NOT EXISTS memories_scope_key
           ON memories(COALESCE(project, ''), key COLLATE NOCASE);
         CREATE INDEX IF NOT EXISTS memories_project_updated
           ON memories(project, updated_at DESC);",
    )
}

/// Inserts or updates a memory keyed by `(project, key)` (case-insensitive).
/// Empty `kind` defaults to `"memory"`; empty `project` or `source_session` is stored as `NULL`.
pub fn upsert_memory(
    c: &Connection,
    key: &str,
    content: &str,
    kind: &str,
    project: Option<&str>,
    source_session: Option<&str>,
    now: &str,
) -> rusqlite::Result<Memory> {
    let key = key.trim();
    let content = content.trim();
    if key.is_empty() {
        return Err(rusqlite::Error::InvalidParameterName(
            "memory key cannot be empty".into(),
        ));
    }
    if content.is_empty() {
        return Err(rusqlite::Error::InvalidParameterName(
            "memory content cannot be empty".into(),
        ));
    }
    let kind = match kind.trim() {
        "" => "memory",
        k => k,
    };
    let project = project.map(str::trim).filter(|s| !s.is_empty());
    let source_session = source_session.map(str::trim).filter(|s| !s.is_empty());

    c.query_row(
        "INSERT INTO memories (key, content, kind, project, source_session, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
         ON CONFLICT(COALESCE(project, ''), key COLLATE NOCASE) DO UPDATE SET
           key = excluded.key,
           content = excluded.content,
           kind = excluded.kind,
           source_session = COALESCE(excluded.source_session, memories.source_session),
           updated_at = excluded.updated_at
         RETURNING id, key, content, kind, project, source_session, created_at, updated_at",
        params![key, content, kind, project, source_session, now],
        row_to_memory,
    )
}

/// Fetches a single memory by ID.
pub fn get_memory(c: &Connection, id: i64) -> rusqlite::Result<Option<Memory>> {
    c.query_row(
        "SELECT id, key, content, kind, project, source_session, created_at, updated_at
         FROM memories WHERE id = ?1",
        [id],
        row_to_memory,
    )
    .optional()
}

/// Character budget for the memories block injected into agent briefings.
pub const MEMORY_PROMPT_CAP: usize = 2400;

/// Partially updates a memory by ID. `None` fields keep their current value; `project: Some(None)`
/// (or `Some(Some(""))`) moves the memory to global scope. Returns `Ok(None)` when no such memory.
/// Fails with a constraint violation when the new `(project, key)` collides with another memory.
pub fn update_memory_by_id(
    c: &Connection,
    id: i64,
    key: Option<&str>,
    content: Option<&str>,
    kind: Option<&str>,
    project: Option<Option<&str>>,
    now: &str,
) -> rusqlite::Result<Option<Memory>> {
    let Some(cur) = get_memory(c, id)? else {
        return Ok(None);
    };
    let key = key.map(str::trim).unwrap_or(&cur.key).to_string();
    let content = content.map(str::trim).unwrap_or(&cur.content).to_string();
    if key.is_empty() {
        return Err(rusqlite::Error::InvalidParameterName(
            "memory key cannot be empty".into(),
        ));
    }
    if content.is_empty() {
        return Err(rusqlite::Error::InvalidParameterName(
            "memory content cannot be empty".into(),
        ));
    }
    let kind = match kind.map(str::trim) {
        Some("") => "memory".to_string(),
        Some(k) => k.to_string(),
        None => cur.kind.clone(),
    };
    let project = match project {
        Some(p) => p.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
        None => cur.project.clone(),
    };
    c.query_row(
        "UPDATE memories SET key = ?2, content = ?3, kind = ?4, project = ?5, updated_at = ?6
         WHERE id = ?1
         RETURNING id, key, content, kind, project, source_session, created_at, updated_at",
        params![id, key, content, kind, project, now],
        row_to_memory,
    )
    .optional()
}

/// Deletes a memory by ID. Returns `true` if a row was removed.
pub fn delete_memory(c: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM memories WHERE id = ?1", [id])? == 1)
}

/// Deletes a memory by `(project, key)` (case-insensitive). Returns `true` if a row was removed.
pub fn delete_memory_by_key(
    c: &Connection,
    key: &str,
    project: Option<&str>,
) -> rusqlite::Result<bool> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(false);
    }
    let scope = project.map(str::trim).unwrap_or("");
    Ok(c.execute(
        "DELETE FROM memories WHERE COALESCE(project, '') = ?1 COLLATE NOCASE AND key = ?2 COLLATE NOCASE",
        params![scope, key],
    )? > 0)
}

/// Lists memories. When `project` is `Some(p)`, returns memories for that project plus global
/// memories (`project IS NULL`), with project-scoped memories first. When `project` is `None`,
/// returns all memories ordered by most recently updated.
pub fn list_memories(c: &Connection, project: Option<&str>) -> rusqlite::Result<Vec<Memory>> {
    let project = project.map(str::trim).filter(|s| !s.is_empty());
    match project {
        Some(p) => {
            let mut st = c.prepare(
                "SELECT id, key, content, kind, project, source_session, created_at, updated_at
                 FROM memories
                 WHERE project = ?1 COLLATE NOCASE OR project IS NULL
                 ORDER BY (project IS NULL) ASC, updated_at DESC, id DESC",
            )?;
            let rows = st.query_map([p], row_to_memory)?;
            rows.collect()
        }
        None => {
            let mut st = c.prepare(
                "SELECT id, key, content, kind, project, source_session, created_at, updated_at
                 FROM memories
                 ORDER BY updated_at DESC, id DESC",
            )?;
            let rows = st.query_map([], row_to_memory)?;
            rows.collect()
        }
    }
}

/// Formats memories into a compact prompt block capped at `max_chars`.
/// Returns an empty string when `memories` is empty or `max_chars` is too small for the header.
pub fn format_memories_block(memories: &[Memory], max_chars: usize) -> String {
    if memories.is_empty() || max_chars == 0 {
        return String::new();
    }
    let header = "Persistent memories (use the memory tool, save / delete, to keep current):";
    if header.len() > max_chars {
        return String::new();
    }
    let mut out = String::from(header);
    for m in memories {
        let scope = match m.project.as_deref() {
            Some(p) => format!("|{}", p),
            None => String::new(),
        };
        let clean_content = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = format!("\n- [{}{}] {}: {}", m.kind, scope, m.key, clean_content);
        if out.len() + line.len() > max_chars {
            break;
        }
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        ensure_memories_table(&c).unwrap();
        c
    }

    #[test]
    fn upsert_and_update_same_scope_key() {
        let c = test_db();
        let m1 = upsert_memory(
            &c,
            "editor",
            "VS Code",
            "user",
            None,
            Some("sess-1"),
            "2026-11-23T10:00:00Z",
        )
        .unwrap();
        assert_eq!(m1.key, "editor");
        assert_eq!(m1.content, "VS Code");
        assert_eq!(m1.kind, "user");
        assert_eq!(m1.project, None);
        assert_eq!(m1.source_session.as_deref(), Some("sess-1"));

        // Case-insensitive key update in the same global scope preserves id and created_at.
        let m2 = upsert_memory(
            &c,
            "EDITOR",
            "Neovim",
            "",
            None,
            None,
            "2026-11-23T11:00:00Z",
        )
        .unwrap();
        assert_eq!(m2.id, m1.id);
        assert_eq!(m2.content, "Neovim");
        assert_eq!(m2.kind, "memory");
        assert_eq!(m2.created_at, "2026-11-23T10:00:00Z");
        assert_eq!(m2.updated_at, "2026-11-23T11:00:00Z");
        assert_eq!(m2.source_session.as_deref(), Some("sess-1"));
    }

    #[test]
    fn project_scope_isolation_and_listing() {
        let c = test_db();
        upsert_memory(&c, "lang", "Rust", "fact", Some("relie"), None, "2026-11-23T10:00:00Z").unwrap();
        upsert_memory(&c, "lang", "TypeScript", "fact", Some("other"), None, "2026-11-23T10:05:00Z").unwrap();
        upsert_memory(&c, "tz", "America/Bogota", "user", None, None, "2026-11-23T10:10:00Z").unwrap();

        let relie_list = list_memories(&c, Some("relie")).unwrap();
        assert_eq!(relie_list.len(), 2);
        // Project-scoped memory comes before global memory.
        assert_eq!(relie_list[0].key, "lang");
        assert_eq!(relie_list[0].content, "Rust");
        assert_eq!(relie_list[1].key, "tz");

        let all = list_memories(&c, None).unwrap();
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn get_and_delete_by_id_or_key() {
        let c = test_db();
        let m = upsert_memory(&c, "k1", "v1", "memory", Some("relie"), None, "2026-11-23T10:00:00Z").unwrap();
        assert_eq!(get_memory(&c, m.id).unwrap(), Some(m.clone()));

        assert!(!delete_memory_by_key(&c, "k1", None).unwrap());
        assert!(delete_memory_by_key(&c, "k1", Some("RELIE")).unwrap());
        assert_eq!(get_memory(&c, m.id).unwrap(), None);

        let m2 = upsert_memory(&c, "k2", "v2", "memory", None, None, "2026-11-23T10:00:00Z").unwrap();
        assert!(delete_memory(&c, m2.id).unwrap());
        assert!(!delete_memory(&c, m2.id).unwrap());
    }

    #[test]
    fn update_memory_by_id_patches_fields() {
        let c = test_db();
        let m = upsert_memory(&c, "lang", "Rust", "fact", Some("relie"), Some("s1"), "2026-11-23T10:00:00Z").unwrap();
        let other = upsert_memory(&c, "tz", "UTC", "user", None, None, "2026-11-23T10:00:00Z").unwrap();

        // Content only: everything else is kept.
        let u = update_memory_by_id(&c, m.id, None, Some(" Rust 2024 "), None, None, "2026-11-23T11:00:00Z")
            .unwrap()
            .unwrap();
        assert_eq!(u.content, "Rust 2024");
        assert_eq!(u.key, "lang");
        assert_eq!(u.kind, "fact");
        assert_eq!(u.project.as_deref(), Some("relie"));
        assert_eq!(u.source_session.as_deref(), Some("s1"));
        assert_eq!(u.created_at, "2026-11-23T10:00:00Z");
        assert_eq!(u.updated_at, "2026-11-23T11:00:00Z");

        // Move to global scope and rename; empty kind falls back to "memory".
        let g = update_memory_by_id(&c, m.id, Some("language"), None, Some(""), Some(None), "2026-11-23T12:00:00Z")
            .unwrap()
            .unwrap();
        assert_eq!(g.project, None);
        assert_eq!(g.key, "language");
        assert_eq!(g.kind, "memory");

        // Colliding with another memory's (scope, key) fails; missing ids return None.
        assert!(update_memory_by_id(&c, m.id, Some("TZ"), None, None, None, "2026-11-23T13:00:00Z").is_err());
        assert_eq!(get_memory(&c, other.id).unwrap().unwrap().content, "UTC");
        assert!(update_memory_by_id(&c, 9999, None, Some("x"), None, None, "now").unwrap().is_none());
        assert!(update_memory_by_id(&c, m.id, None, Some("  "), None, None, "now").is_err());
    }

    #[test]
    fn reject_empty_key_or_content() {
        let c = test_db();
        assert!(upsert_memory(&c, "  ", "val", "memory", None, None, "2026-11-23T10:00:00Z").is_err());
        assert!(upsert_memory(&c, "key", "   ", "memory", None, None, "2026-11-23T10:00:00Z").is_err());
    }

    #[test]
    fn format_block_respects_budget() {
        let c = test_db();
        assert_eq!(format_memories_block(&[], 500), "");

        let m1 = upsert_memory(&c, "tz", "America/Bogota", "user", None, None, "2026-11-23T10:00:00Z").unwrap();
        let m2 = upsert_memory(&c, "db", "SQLite\nWAL mode", "fact", Some("relie"), None, "2026-11-23T10:01:00Z").unwrap();

        let full = format_memories_block(&[m1.clone(), m2.clone()], 1000);
        assert!(full.contains("- [user] tz: America/Bogota"));
        assert!(full.contains("- [fact|relie] db: SQLite WAL mode"));

        // Budget large enough for header + m1, but not m2.
        let header_plus_m1 = format_memories_block(&[m1.clone()], 1000).len();
        let truncated = format_memories_block(&[m1, m2], header_plus_m1);
        assert!(truncated.contains("tz: America/Bogota"));
        assert!(!truncated.contains("db: SQLite"));
    }
}
