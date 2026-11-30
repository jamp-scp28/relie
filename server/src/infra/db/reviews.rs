//! Batch preflight metadata and independent pre-merge review runs (`batch_reviews`).
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// Persisted row from `batch_reviews`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BatchReviewRow {
    pub id: i64,
    pub batch_id: i64,
    pub round: i64,
    pub profile: String,
    pub session_id: Option<String>,
    pub status: String,
    pub verdict: Option<String>,
    pub summary: String,
    pub result_json: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

const REVIEW_COLS: &str = "id, batch_id, round, profile, session_id, status, verdict, summary, result_json, created_at, updated_at";

fn map_review_row(r: &rusqlite::Row) -> rusqlite::Result<BatchReviewRow> {
    Ok(BatchReviewRow {
        id: r.get(0)?,
        batch_id: r.get(1)?,
        round: r.get(2)?,
        profile: r.get(3)?,
        session_id: r.get(4)?,
        status: r.get(5)?,
        verdict: r.get(6)?,
        summary: r.get(7)?,
        result_json: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

/// Inserts a new review run for a batch and returns its `id`.
pub fn create_review(
    c: &Connection,
    batch_id: i64,
    round: i64,
    profile: &str,
    session_id: Option<&str>,
    status: &str,
    now: &str,
) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO batch_reviews (batch_id, round, profile, session_id, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![batch_id, round, profile, session_id, status, now],
    )?;
    Ok(c.last_insert_rowid())
}

/// Updates a review's status, verdict, summary, and serialized `ReviewResult` payload.
pub fn update_review_result(
    c: &Connection,
    review_id: i64,
    status: &str,
    verdict: Option<&str>,
    summary: &str,
    result_json: Option<&str>,
    now: &str,
) -> rusqlite::Result<bool> {
    let changed = c.execute(
        "UPDATE batch_reviews
         SET status = ?2, verdict = ?3, summary = ?4, result_json = ?5, updated_at = ?6
         WHERE id = ?1",
        params![review_id, status, verdict, summary, result_json, now],
    )?;
    Ok(changed > 0)
}

/// Lists all review runs for `batch_id` ordered by round and creation order.
pub fn list_batch_reviews(c: &Connection, batch_id: i64) -> rusqlite::Result<Vec<BatchReviewRow>> {
    let sql = format!("SELECT {REVIEW_COLS} FROM batch_reviews WHERE batch_id = ?1 ORDER BY round ASC, id ASC");
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map([batch_id], map_review_row)?;
    rows.collect()
}

/// Looks up the latest review run associated with a reviewer `session_id`.
pub fn find_review_by_session(c: &Connection, session_id: &str) -> rusqlite::Result<Option<BatchReviewRow>> {
    let sql = format!("SELECT {REVIEW_COLS} FROM batch_reviews WHERE session_id = ?1 ORDER BY id DESC LIMIT 1");
    c.query_row(&sql, [session_id], map_review_row).optional()
}

/// Stores the deterministic preflight JSON packet and computed risk tier on a batch.
pub fn set_batch_preflight(
    c: &Connection,
    batch_id: i64,
    preflight_json: &str,
    risk_tier: &str,
    now: &str,
) -> rusqlite::Result<bool> {
    let changed = c.execute(
        "UPDATE batches SET preflight_json = ?2, risk_tier = ?3, updated_at = ?4 WHERE id = ?1",
        params![batch_id, preflight_json, risk_tier, now],
    )?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::db;

    fn temp_ws(tag: &str) -> std::path::PathBuf {
        let ws = std::env::temp_dir().join(format!("relie-reviews-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        ws
    }

    fn has_column(c: &Connection, table: &str, col: &str) -> bool {
        c.prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))
            .unwrap()
            .exists([col])
            .unwrap()
    }

    #[test]
    fn migrations_are_idempotent_and_create_review_schema() {
        let ws = temp_ws("migrations");
        let c = db::open(&ws).unwrap();

        for col in ["expected_result", "preflight_json", "risk_tier"] {
            assert!(has_column(&c, "batches", col), "missing batches.{col}");
        }
        for col in ["owned_files", "expected_outcome"] {
            assert!(has_column(&c, "batch_tasks", col), "missing batch_tasks.{col}");
        }
        assert!(has_column(&c, "batch_reviews", "verdict"));

        let bid = db::create_batch(&c, None, "s-src", "Batch 1", Some("Relie"), "C:/repo", "main", "relie/b1", 2, "t0").unwrap();
        let tid = db::add_batch_task(&c, bid, 0, 1, "Task 1", "Do it", "", None, None, "queued", "t0").unwrap();
        let (owned, outcome): (String, String) = c
            .query_row("SELECT owned_files, expected_outcome FROM batch_tasks WHERE id = ?1", [tid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(owned, "[]");
        assert_eq!(outcome, "");

        let rid = create_review(&c, bid, 1, "two-stage", Some("rev-s1"), "running", "t1").unwrap();
        drop(c);

        // Re-opening runs all migrations again idempotently and marks interrupted running reviews failed.
        let c = db::open(&ws).unwrap();
        let reviews = list_batch_reviews(&c, bid).unwrap();
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].id, rid);
        assert_eq!(reviews[0].status, "failed");

        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn review_crud_and_preflight_roundtrip() {
        let ws = temp_ws("crud");
        let c = db::open(&ws).unwrap();

        let bid = db::create_batch(&c, None, "s-src", "Reviewable", Some("Relie"), "C:/repo", "main", "relie/b2", 3, "t0").unwrap();

        assert!(!set_batch_preflight(&c, 99999, "{}", "low", "t1").unwrap());
        assert!(set_batch_preflight(&c, bid, r#"{"riskTier":"medium"}"#, "medium", "t1").unwrap());
        let (pj, rt): (Option<String>, Option<String>) = c
            .query_row("SELECT preflight_json, risk_tier FROM batches WHERE id = ?1", [bid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(pj.as_deref(), Some(r#"{"riskTier":"medium"}"#));
        assert_eq!(rt.as_deref(), Some("medium"));

        let r1 = create_review(&c, bid, 1, "two-stage", Some("rev-1"), "running", "t2").unwrap();
        let r2 = create_review(&c, bid, 2, "adversarial", Some("rev-2"), "queued", "t3").unwrap();

        assert!(update_review_result(
            &c,
            r1,
            "completed",
            Some("CHANGES_REQUESTED"),
            "Found 1 blocker",
            Some(r#"{"verdict":"CHANGES_REQUESTED","findings":[{"id":"F1"}]}"#),
            "t4",
        )
        .unwrap());
        assert!(!update_review_result(&c, 99999, "completed", None, "", None, "t4").unwrap());

        let listed = list_batch_reviews(&c, bid).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, r1);
        assert_eq!(listed[0].round, 1);
        assert_eq!(listed[0].status, "completed");
        assert_eq!(listed[0].verdict.as_deref(), Some("CHANGES_REQUESTED"));
        assert_eq!(listed[0].summary, "Found 1 blocker");
        assert_eq!(
            listed[0].result_json.as_deref(),
            Some(r#"{"verdict":"CHANGES_REQUESTED","findings":[{"id":"F1"}]}"#)
        );
        assert_eq!(listed[1].id, r2);
        assert_eq!(listed[1].round, 2);
        assert_eq!(listed[1].profile, "adversarial");
        assert_eq!(listed[1].verdict, None);

        let by_sess = find_review_by_session(&c, "rev-1").unwrap().unwrap();
        assert_eq!(by_sess.id, r1);
        assert!(find_review_by_session(&c, "missing-session").unwrap().is_none());

        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
