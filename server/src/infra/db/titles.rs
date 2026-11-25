//! Short, readable UI titles cached per `(kind, ref_id)`.
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TitleRow {
    pub kind: String,
    pub ref_id: String,
    pub short: String,
    pub src_hash: String,
    pub src_words: String,
    pub manual: bool,
    pub source: String,
    pub updated_at: String,
}

fn row_to_title(r: &Row<'_>) -> rusqlite::Result<TitleRow> {
    Ok(TitleRow {
        kind: r.get(0)?,
        ref_id: r.get(1)?,
        short: r.get(2)?,
        src_hash: r.get(3)?,
        src_words: r.get(4)?,
        manual: r.get::<_, i64>(5)? != 0,
        source: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

/// Ensures the `titles` table exists. Safe to call repeatedly.
pub fn ensure_titles_table(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS titles (
           kind TEXT NOT NULL,
           ref_id TEXT NOT NULL,
           short TEXT NOT NULL,
           src_hash TEXT NOT NULL,
           src_words TEXT NOT NULL DEFAULT '',
           manual INTEGER NOT NULL DEFAULT 0,
           source TEXT NOT NULL DEFAULT 'heuristic',
           updated_at TEXT NOT NULL,
           PRIMARY KEY (kind, ref_id)
         );",
    )
}

pub fn get_title(c: &Connection, kind: &str, ref_id: &str) -> rusqlite::Result<Option<TitleRow>> {
    c.query_row(
        "SELECT kind, ref_id, short, src_hash, src_words, manual, source, updated_at
         FROM titles WHERE kind = ?1 AND ref_id = ?2",
        params![kind, ref_id],
        row_to_title,
    )
    .optional()
}

pub fn list_titles(c: &Connection, kind: Option<&str>) -> rusqlite::Result<Vec<TitleRow>> {
    if let Some(k) = kind {
        let mut st = c.prepare(
            "SELECT kind, ref_id, short, src_hash, src_words, manual, source, updated_at
             FROM titles WHERE kind = ?1 ORDER BY updated_at DESC, ref_id ASC",
        )?;
        let rows = st.query_map([k], row_to_title)?;
        rows.collect()
    } else {
        let mut st = c.prepare(
            "SELECT kind, ref_id, short, src_hash, src_words, manual, source, updated_at
             FROM titles ORDER BY kind ASC, updated_at DESC, ref_id ASC",
        )?;
        let rows = st.query_map([], row_to_title)?;
        rows.collect()
    }
}

pub fn get_titles_for(c: &Connection, keys: &[(&str, &str)]) -> rusqlite::Result<HashMap<(String, String), TitleRow>> {
    let mut out = HashMap::with_capacity(keys.len());
    let mut st = c.prepare(
        "SELECT kind, ref_id, short, src_hash, src_words, manual, source, updated_at
         FROM titles WHERE kind = ?1 AND ref_id = ?2",
    )?;
    for &(kind, ref_id) in keys {
        if let Some(row) = st.query_row(params![kind, ref_id], row_to_title).optional()? {
            out.insert((row.kind.clone(), row.ref_id.clone()), row);
        }
    }
    Ok(out)
}

/// Inserts or updates a title row unconditionally (for manual edits or explicit writes).
pub fn upsert_title(
    c: &Connection,
    kind: &str,
    ref_id: &str,
    short: &str,
    src_hash: &str,
    src_words: &str,
    manual: bool,
    source: &str,
    now: &str,
) -> rusqlite::Result<TitleRow> {
    c.query_row(
        "INSERT INTO titles (kind, ref_id, short, src_hash, src_words, manual, source, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(kind, ref_id) DO UPDATE SET
           short = excluded.short,
           src_hash = excluded.src_hash,
           src_words = excluded.src_words,
           manual = excluded.manual,
           source = excluded.source,
           updated_at = excluded.updated_at
         RETURNING kind, ref_id, short, src_hash, src_words, manual, source, updated_at",
        params![kind, ref_id, short, src_hash, src_words, i64::from(manual), source, now],
        row_to_title,
    )
}

/// Inserts or updates an auto-generated title, never overwriting a `manual = 1` row.
/// Returns `true` if a row was inserted or updated, `false` if skipped because `manual = 1`.
pub fn upsert_auto_title(
    c: &Connection,
    kind: &str,
    ref_id: &str,
    short: &str,
    src_hash: &str,
    src_words: &str,
    source: &str,
    now: &str,
) -> rusqlite::Result<bool> {
    let changed = c.execute(
        "INSERT INTO titles (kind, ref_id, short, src_hash, src_words, manual, source, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)
         ON CONFLICT(kind, ref_id) DO UPDATE SET
           short = excluded.short,
           src_hash = excluded.src_hash,
           src_words = excluded.src_words,
           source = excluded.source,
           updated_at = excluded.updated_at
         WHERE titles.manual = 0",
        params![kind, ref_id, short, src_hash, src_words, source, now],
    )?;
    Ok(changed > 0)
}

pub fn set_manual_title(
    c: &Connection,
    kind: &str,
    ref_id: &str,
    short: &str,
    src_hash: &str,
    src_words: &str,
    now: &str,
) -> rusqlite::Result<TitleRow> {
    upsert_title(c, kind, ref_id, short, src_hash, src_words, true, "manual", now)
}

pub fn delete_title(c: &Connection, kind: &str, ref_id: &str) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM titles WHERE kind = ?1 AND ref_id = ?2", params![kind, ref_id])? == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_db() -> (std::path::PathBuf, Connection) {
        let dir = std::env::temp_dir().join(format!(
            "relie-titles-db-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let c = crate::infra::db::open(&dir).unwrap();
        (dir, c)
    }

    #[test]
    fn crud_and_manual_protection_work_on_temp_db() {
        let (dir, c) = temp_db();

        assert!(get_title(&c, "goal", "70").unwrap().is_none());
        assert!(upsert_auto_title(&c, "goal", "70", "Triage-first Ops UI", "h1", "triage first ops", "anthropic", "t1").unwrap());

        let row = get_title(&c, "goal", "70").unwrap().unwrap();
        assert_eq!(row.short, "Triage-first Ops UI");
        assert!(!row.manual);
        assert_eq!(row.source, "anthropic");

        // Auto update succeeds while manual == false.
        assert!(upsert_auto_title(&c, "goal", "70", "Ops Queue Triage", "h2", "ops queue triage", "groq", "t2").unwrap());
        assert_eq!(get_title(&c, "goal", "70").unwrap().unwrap().short, "Ops Queue Triage");

        // Manual edit locks the row against auto-regeneration.
        let m = set_manual_title(&c, "goal", "70", "My Custom Title", "h2", "ops queue triage", "t3").unwrap();
        assert!(m.manual);
        assert_eq!(m.source, "manual");

        let wrote = upsert_auto_title(&c, "goal", "70", "Should Not Overwrite", "h3", "completely new", "gemini", "t4").unwrap();
        assert!(!wrote);
        let after = get_title(&c, "goal", "70").unwrap().unwrap();
        assert_eq!(after.short, "My Custom Title");
        assert!(after.manual);

        // Listing and batch lookup.
        upsert_auto_title(&c, "task", "1", "Fix login bug", "ht", "fix login bug", "heuristic", "t5").unwrap();
        assert_eq!(list_titles(&c, None).unwrap().len(), 2);
        assert_eq!(list_titles(&c, Some("task")).unwrap().len(), 1);
        let map = get_titles_for(&c, &[("goal", "70"), ("task", "1"), ("task", "999")]).unwrap();
        assert_eq!(map.len(), 2);

        assert!(delete_title(&c, "task", "1").unwrap());
        assert!(!delete_title(&c, "task", "1").unwrap());

        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
