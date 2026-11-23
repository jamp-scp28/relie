//! FTS5 trigram search over past session turns (`turns_fts`) for Hermes-style session recall.
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecallHit {
    pub turn_id: i64,
    pub session_id: String,
    pub session_title: String,
    pub project: Option<String>,
    pub role: String,
    pub snippet: String,
    pub created_at: String,
}

/// Ensures the `turns_fts` trigram virtual table exists.
pub fn ensure_recall_schema(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS turns_fts USING fts5(
            turn_id UNINDEXED,
            session_id UNINDEXED,
            role UNINDEXED,
            text,
            tokenize = 'trigram'
        );",
    )
}

/// Indexes (or re-indexes) a single turn into `turns_fts`.
pub fn index_turn(
    c: &Connection,
    turn_id: i64,
    session_id: &str,
    role: &str,
    text: &str,
) -> rusqlite::Result<()> {
    ensure_recall_schema(c)?;
    c.execute("DELETE FROM turns_fts WHERE rowid = ?1", params![turn_id])?;
    if text.trim().is_empty() {
        return Ok(());
    }
    c.execute(
        "INSERT INTO turns_fts (rowid, turn_id, session_id, role, text) VALUES (?1, ?1, ?2, ?3, ?4)",
        params![turn_id, session_id, role, text],
    )?;
    Ok(())
}

/// Rebuilds the entire `turns_fts` index from existing rows in `turns`.
pub fn rebuild_recall_index(c: &Connection) -> rusqlite::Result<usize> {
    ensure_recall_schema(c)?;
    c.execute("DELETE FROM turns_fts", [])?;
    c.execute(
        "INSERT INTO turns_fts (rowid, turn_id, session_id, role, text)
         SELECT id, id, session_id, role, text FROM turns WHERE trim(text) != ''",
        [],
    )
}

/// Quotes each whitespace-separated token for safe FTS5 MATCH queries.
fn build_fts_query(raw: &str) -> Option<(String, bool)> {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .map(|t| t.replace('"', ""))
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    // Trigram FTS5 requires at least 3 characters per token to match via the index.
    let has_trigram_token = tokens.iter().any(|t| t.chars().count() >= 3);
    let quoted = tokens
        .into_iter()
        .filter(|t| t.chars().count() >= 3)
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" ");
    Some((quoted, has_trigram_token))
}

/// Searches past session turns using FTS5 trigram matching (with substring fallback for <3-char queries).
pub fn search_recall(
    c: &Connection,
    query: &str,
    project: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Vec<RecallHit>> {
    ensure_recall_schema(c)?;

    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(vec![]);
    }

    // Lazily populate turns_fts if turns exist but index is empty.
    let needs_rebuild: bool = c.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM turns_fts LIMIT 1)
         AND EXISTS (SELECT 1 FROM turns WHERE trim(text) != '' LIMIT 1)",
        [],
        |r| r.get(0),
    )?;
    if needs_rebuild {
        rebuild_recall_index(c)?;
    }

    let cap = (limit.clamp(1, 100)) as i64;
    let project_filter = project.map(str::trim).filter(|p| !p.is_empty());

    let Some((fts_query, use_fts)) = build_fts_query(trimmed) else {
        return Ok(vec![]);
    };

    if use_fts {
        let mut st = c.prepare(
            "SELECT tf.turn_id,
                    tf.session_id,
                    COALESCE(s.title, ''),
                    s.project,
                    tf.role,
                    snippet(turns_fts, 3, '[', ']', '…', 16),
                    COALESCE(t.created_at, '')
             FROM turns_fts tf
             LEFT JOIN sessions s ON s.id = tf.session_id
             LEFT JOIN turns t ON t.id = tf.turn_id
             WHERE turns_fts MATCH ?1
               AND (?2 IS NULL OR LOWER(COALESCE(s.project, '')) = LOWER(?2))
             ORDER BY rank ASC, tf.turn_id DESC
             LIMIT ?3",
        )?;
        let rows = st.query_map(params![fts_query, project_filter, cap], map_recall_hit)?;
        rows.collect()
    } else {
        // Fallback for 1-2 character queries where trigram tokens cannot be formed.
        let mut st = c.prepare(
            "SELECT t.id,
                    t.session_id,
                    COALESCE(s.title, ''),
                    s.project,
                    t.role,
                    substr(t.text, 1, 200),
                    t.created_at
             FROM turns t
             LEFT JOIN sessions s ON s.id = t.session_id
             WHERE instr(LOWER(t.text), LOWER(?1)) > 0
               AND (?2 IS NULL OR LOWER(COALESCE(s.project, '')) = LOWER(?2))
             ORDER BY t.id DESC
             LIMIT ?3",
        )?;
        let rows = st.query_map(params![trimmed, project_filter, cap], map_recall_hit)?;
        rows.collect()
    }
}

fn map_recall_hit(r: &rusqlite::Row) -> rusqlite::Result<RecallHit> {
    Ok(RecallHit {
        turn_id: r.get(0)?,
        session_id: r.get(1)?,
        session_title: r.get(2)?,
        project: r.get(3)?,
        role: r.get(4)?,
        snippet: r.get(5)?,
        created_at: r.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                engine TEXT NOT NULL,
                status TEXT NOT NULL,
                cli_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                project TEXT
            );
            CREATE TABLE turns (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL REFERENCES sessions(id),
                role TEXT NOT NULL,
                text TEXT NOT NULL,
                created_at TEXT NOT NULL
            );",
        )
        .unwrap();
        ensure_recall_schema(&c).unwrap();
        c
    }

    fn insert_session(c: &Connection, id: &str, title: &str, project: Option<&str>) {
        c.execute(
            "INSERT INTO sessions (id, title, engine, status, created_at, updated_at, project)
             VALUES (?1, ?2, 'claude', 'idle', '2026-11-23T00:00:00Z', '2026-11-23T00:00:00Z', ?3)",
            params![id, title, project],
        )
        .unwrap();
    }

    fn insert_turn(c: &Connection, session_id: &str, role: &str, text: &str, created_at: &str) -> i64 {
        c.execute(
            "INSERT INTO turns (session_id, role, text, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![session_id, role, text, created_at],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    #[test]
    fn index_and_search_recall_trigram() {
        let c = setup_db();
        insert_session(&c, "s1", "Fix authentication", Some("Relie"));
        insert_session(&c, "s2", "Plan vacation", Some("Personal"));

        let t1 = insert_turn(&c, "s1", "user", "We need to migrate the OAuth2 PKCE flow.", "2026-11-23T10:00:00Z");
        let t2 = insert_turn(&c, "s1", "agent", "Updated the token refresh handler in auth.rs.", "2026-11-23T10:01:00Z");
        let t3 = insert_turn(&c, "s2", "user", "Book flights to Tulum in December.", "2026-11-23T10:02:00Z");

        index_turn(&c, t1, "s1", "user", "We need to migrate the OAuth2 PKCE flow.").unwrap();
        index_turn(&c, t2, "s1", "agent", "Updated the token refresh handler in auth.rs.").unwrap();
        index_turn(&c, t3, "s2", "user", "Book flights to Tulum in December.").unwrap();

        // Trigram partial match ("PKCE" or "OAuth2")
        let hits = search_recall(&c, "OAuth2", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].turn_id, t1);
        assert_eq!(hits[0].session_id, "s1");
        assert_eq!(hits[0].session_title, "Fix authentication");
        assert_eq!(hits[0].project.as_deref(), Some("Relie"));
        assert!(hits[0].snippet.contains("[OAuth2]"));

        // Project filter (case-insensitive)
        let hits_relie = search_recall(&c, "handler", Some("relie"), 10).unwrap();
        assert_eq!(hits_relie.len(), 1);
        assert_eq!(hits_relie[0].turn_id, t2);

        let hits_personal = search_recall(&c, "handler", Some("Personal"), 10).unwrap();
        assert!(hits_personal.is_empty());

        // Re-indexing same turn_id replaces old text
        index_turn(&c, t1, "s1", "user", "Switched to session cookies instead.").unwrap();
        assert!(search_recall(&c, "OAuth2", None, 10).unwrap().is_empty());
        assert_eq!(search_recall(&c, "cookies", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn rebuild_and_short_query_and_empty_handling() {
        let c = setup_db();
        insert_session(&c, "s1", "UI tweaks", Some("Relie"));
        let _t1 = insert_turn(&c, "s1", "user", "Adjust UI spacing on drawer", "2026-11-23T11:00:00Z");
        let _t2 = insert_turn(&c, "s1", "agent", "   ", "2026-11-23T11:01:00Z");

        let count = rebuild_recall_index(&c).unwrap();
        assert_eq!(count, 1);

        // Short <3-char query uses substring fallback
        let short_hits = search_recall(&c, "UI", None, 10).unwrap();
        assert_eq!(short_hits.len(), 1);

        // Empty query returns empty
        assert!(search_recall(&c, "   ", None, 10).unwrap().is_empty());

        // Special quotes in query do not break FTS syntax
        let quoted_hits = search_recall(&c, "\"drawer\"", None, 10).unwrap();
        assert_eq!(quoted_hits.len(), 1);
    }
}
