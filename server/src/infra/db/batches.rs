//! Parallel batches and wave-ordered worktree tasks.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct BatchRow {
    pub id: i64,
    pub goal_id: Option<i64>,
    pub source_session_id: String,
    pub title: String,
    pub project: Option<String>,
    pub repo_root: String,
    pub base_branch: String,
    pub integration_branch: String,
    pub integration_worktree: String,
    pub status: String,
    pub max_concurrency: usize,
    pub expected_result: Option<String>,
    pub preflight_json: Option<String>,
    pub risk_tier: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BatchTaskRow {
    pub id: i64,
    pub batch_id: i64,
    pub ord: i64,
    pub wave: i64,
    pub title: String,
    pub prompt: String,
    pub extra_context: String,
    pub engine: Option<String>,
    pub model: Option<String>,
    pub status: String,
    pub session_id: Option<String>,
    pub worktree_path: String,
    pub branch_name: String,
    pub error: Option<String>,
    pub owned_files: Vec<String>,
    pub expected_outcome: String,
}

pub fn create_batch(
    c: &Connection,
    goal_id: Option<i64>,
    source_session_id: &str,
    title: &str,
    project: Option<&str>,
    repo_root: &str,
    base_branch: &str,
    integration_branch: &str,
    max_concurrency: usize,
    now: &str,
) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO batches (goal_id, source_session_id, title, project, repo_root, base_branch, integration_branch, status, max_concurrency, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8, ?9, ?9)",
        params![
            goal_id,
            source_session_id,
            title,
            project,
            repo_root,
            base_branch,
            integration_branch,
            max_concurrency as i64,
            now
        ],
    )?;
    Ok(c.last_insert_rowid())
}

pub fn set_batch_integration_branches(
    c: &Connection,
    batch_id: i64,
    integration_branch: &str,
    integration_worktree: &str,
    now: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE batches SET integration_branch = ?2, integration_worktree = ?3, updated_at = ?4 WHERE id = ?1",
        params![batch_id, integration_branch, integration_worktree, now],
    )?;
    Ok(())
}

pub fn set_batch_integration_worktree(c: &Connection, batch_id: i64, integration_worktree: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE batches SET integration_worktree = ?2, updated_at = ?3 WHERE id = ?1",
        params![batch_id, integration_worktree, now],
    )?;
    Ok(())
}

pub fn add_batch_task(
    c: &Connection,
    batch_id: i64,
    ord: i64,
    wave: i64,
    title: &str,
    prompt: &str,
    extra_context: &str,
    engine: Option<&str>,
    model: Option<&str>,
    status: &str,
    now: &str,
) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO batch_tasks (batch_id, ord, wave, title, prompt, extra_context, engine, model, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![batch_id, ord, wave, title, prompt, extra_context, engine, model, status, now],
    )?;
    Ok(c.last_insert_rowid())
}

pub fn set_batch_expected_result(
    c: &Connection,
    batch_id: i64,
    expected_result: Option<&str>,
    now: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE batches SET expected_result = ?2, updated_at = ?3 WHERE id = ?1",
        params![batch_id, expected_result, now],
    )?;
    Ok(())
}

pub fn set_task_contract(
    c: &Connection,
    task_id: i64,
    owned_files: &[String],
    expected_outcome: &str,
    now: &str,
) -> rusqlite::Result<()> {
    let owned_json = serde_json::to_string(owned_files).unwrap_or_else(|_| "[]".into());
    c.execute(
        "UPDATE batch_tasks SET owned_files = ?2, expected_outcome = ?3, updated_at = ?4 WHERE id = ?1",
        params![task_id, owned_json, expected_outcome, now],
    )?;
    Ok(())
}

const TASK_COLS: &str = "id, batch_id, ord, wave, title, prompt, extra_context, engine, model, status, session_id, worktree_path, branch_name, error, owned_files, expected_outcome";

fn map_task_row(r: &rusqlite::Row) -> rusqlite::Result<BatchTaskRow> {
    let owned_raw: String = r.get(14)?;
    let owned_files = serde_json::from_str::<Vec<String>>(&owned_raw).unwrap_or_default();
    Ok(BatchTaskRow {
        id: r.get(0)?,
        batch_id: r.get(1)?,
        ord: r.get(2)?,
        wave: r.get(3)?,
        title: r.get(4)?,
        prompt: r.get(5)?,
        extra_context: r.get(6)?,
        engine: r.get(7)?,
        model: r.get(8)?,
        status: r.get(9)?,
        session_id: r.get(10)?,
        worktree_path: r.get(11)?,
        branch_name: r.get(12)?,
        error: r.get(13)?,
        owned_files,
        expected_outcome: r.get(15)?,
    })
}

pub fn get_batch_row(c: &Connection, batch_id: i64) -> rusqlite::Result<Option<BatchRow>> {
    c.query_row(
        "SELECT id, goal_id, source_session_id, title, project, repo_root, base_branch, integration_branch, integration_worktree, status, max_concurrency, expected_result, preflight_json, risk_tier
         FROM batches WHERE id = ?1",
        [batch_id],
        |r| {
            Ok(BatchRow {
                id: r.get(0)?,
                goal_id: r.get(1)?,
                source_session_id: r.get(2)?,
                title: r.get(3)?,
                project: r.get(4)?,
                repo_root: r.get(5)?,
                base_branch: r.get(6)?,
                integration_branch: r.get(7)?,
                integration_worktree: r.get(8)?,
                status: r.get(9)?,
                max_concurrency: (r.get::<_, i64>(10)?).max(1) as usize,
                expected_result: r.get(11)?,
                preflight_json: r.get(12)?,
                risk_tier: r.get(13)?,
            })
        },
    )
    .optional()
}

pub fn list_batch_tasks(c: &Connection, batch_id: i64) -> rusqlite::Result<Vec<BatchTaskRow>> {
    let sql = format!("SELECT {TASK_COLS} FROM batch_tasks WHERE batch_id = ?1 ORDER BY wave ASC, ord ASC, id ASC");
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map([batch_id], map_task_row)?;
    rows.collect()
}

pub fn find_task_by_session(c: &Connection, session_id: &str) -> rusqlite::Result<Option<BatchTaskRow>> {
    let sql = format!("SELECT {TASK_COLS} FROM batch_tasks WHERE session_id = ?1 LIMIT 1");
    c.query_row(&sql, [session_id], map_task_row).optional()
}

pub fn is_batch_worker(c: &Connection, session_id: &str) -> bool {
    c.query_row("SELECT 1 FROM batch_tasks WHERE session_id = ?1 LIMIT 1", [session_id], |_| Ok(true))
        .unwrap_or(false)
}

/// If `session_id` is a batch worker in a repo that has `server/Cargo.toml`, returns `<repo_root>/server/target`.
pub fn batch_cargo_target_dir(c: &Connection, session_id: &str) -> Option<String> {
    let repo_root: String = c
        .query_row(
            "SELECT b.repo_root FROM batch_tasks t JOIN batches b ON b.id = t.batch_id WHERE t.session_id = ?1 LIMIT 1",
            [session_id],
            |r| r.get(0),
        )
        .ok()?;
    if repo_root.is_empty() {
        return None;
    }
    let server_cargo = std::path::Path::new(&repo_root).join("server").join("Cargo.toml");
    if server_cargo.exists() {
        Some(std::path::Path::new(&repo_root).join("server").join("target").display().to_string())
    } else {
        let root_cargo = std::path::Path::new(&repo_root).join("Cargo.toml");
        if root_cargo.exists() {
            Some(std::path::Path::new(&repo_root).join("target").display().to_string())
        } else {
            None
        }
    }
}

pub fn update_task_running(
    c: &Connection,
    task_id: i64,
    session_id: &str,
    worktree_path: &str,
    branch_name: &str,
    now: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE batch_tasks SET status = 'running', session_id = ?2, worktree_path = ?3, branch_name = ?4, updated_at = ?5 WHERE id = ?1",
        params![task_id, session_id, worktree_path, branch_name, now],
    )?;
    Ok(())
}

pub fn update_task_status(c: &Connection, task_id: i64, status: &str, error: Option<&str>, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE batch_tasks SET status = ?2, error = ?3, updated_at = ?4 WHERE id = ?1",
        params![task_id, status, error, now],
    )?;
    Ok(())
}

pub fn update_batch_status(c: &Connection, batch_id: i64, status: &str, now: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE batches SET status = ?2, updated_at = ?3 WHERE id = ?1", params![batch_id, status, now])?;
    Ok(())
}

pub fn task_to_json(t: &BatchTaskRow) -> Value {
    json!({
        "id": t.id,
        "batchId": t.batch_id,
        "ord": t.ord,
        "wave": t.wave,
        "title": t.title,
        "prompt": t.prompt,
        "extraContext": t.extra_context,
        "engine": t.engine,
        "model": t.model,
        "status": t.status,
        "sessionId": t.session_id,
        "worktreePath": t.worktree_path,
        "branchName": t.branch_name,
        "error": t.error,
        "ownedFiles": t.owned_files,
        "expectedOutcome": t.expected_outcome,
    })
}

pub fn batch_to_json(c: &Connection, b: &BatchRow) -> rusqlite::Result<Value> {
    let tasks = list_batch_tasks(c, b.id)?;
    let preflight = b
        .preflight_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let reviews = super::reviews::list_batch_reviews(c, b.id).unwrap_or_default();
    Ok(json!({
        "id": b.id,
        "goalId": b.goal_id,
        "sourceSessionId": b.source_session_id,
        "title": b.title,
        "project": b.project,
        "repoRoot": b.repo_root,
        "baseBranch": b.base_branch,
        "integrationBranch": b.integration_branch,
        "status": b.status,
        "maxConcurrency": b.max_concurrency,
        "expectedResult": b.expected_result,
        "riskTier": b.risk_tier,
        "preflight": preflight,
        "reviews": reviews,
        "tasks": tasks.iter().map(task_to_json).collect::<Vec<_>>(),
    }))
}

pub fn list_batches(c: &Connection, goal_id: Option<i64>) -> rusqlite::Result<Vec<Value>> {
    let ids: Vec<i64> = if let Some(gid) = goal_id {
        let mut st = c.prepare("SELECT id FROM batches WHERE goal_id = ?1 ORDER BY id DESC LIMIT 30")?;
        let rows = st.query_map([gid], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        let mut st = c.prepare("SELECT id FROM batches ORDER BY id DESC LIMIT 30")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(b) = get_batch_row(c, id)? {
            out.push(batch_to_json(c, &b)?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::db;

    #[test]
    fn contract_fields_and_preflight_persist_and_serialize() {
        let ws = std::env::temp_dir().join(format!("relie-db-batches-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let c = db::open(&ws).unwrap();

        let bid = create_batch(&c, None, "s1", "Batch Contract", None, "C:/repo", "main", "relie/b1", 2, "t0").unwrap();
        set_batch_expected_result(&c, bid, Some("All endpoints return 200"), "t1").unwrap();
        let tid = add_batch_task(&c, bid, 0, 1, "Task A", "Do A", "", None, None, "queued", "t1").unwrap();
        set_task_contract(&c, tid, &["server/src/a.rs".into()], "a.rs updated", "t1").unwrap();
        db::set_batch_preflight(&c, bid, r#"{"riskTier":"critical"}"#, "critical", "t2").unwrap();

        let b = get_batch_row(&c, bid).unwrap().unwrap();
        assert_eq!(b.expected_result.as_deref(), Some("All endpoints return 200"));
        assert_eq!(b.risk_tier.as_deref(), Some("critical"));

        let tasks = list_batch_tasks(&c, bid).unwrap();
        assert_eq!(tasks[0].owned_files, vec!["server/src/a.rs"]);
        assert_eq!(tasks[0].expected_outcome, "a.rs updated");

        let j = batch_to_json(&c, &b).unwrap();
        assert_eq!(j["expectedResult"], "All endpoints return 200");
        assert_eq!(j["riskTier"], "critical");
        assert_eq!(j["preflight"]["riskTier"], "critical");
        assert_eq!(j["tasks"][0]["ownedFiles"][0], "server/src/a.rs");
        assert_eq!(j["tasks"][0]["expectedOutcome"], "a.rs updated");

        drop(c);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
