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

pub fn get_batch_row(c: &Connection, batch_id: i64) -> rusqlite::Result<Option<BatchRow>> {
    c.query_row(
        "SELECT id, goal_id, source_session_id, title, project, repo_root, base_branch, integration_branch, integration_worktree, status, max_concurrency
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
            })
        },
    )
    .optional()
}

pub fn list_batch_tasks(c: &Connection, batch_id: i64) -> rusqlite::Result<Vec<BatchTaskRow>> {
    let mut st = c.prepare(
        "SELECT id, batch_id, ord, wave, title, prompt, extra_context, engine, model, status, session_id, worktree_path, branch_name, error
         FROM batch_tasks WHERE batch_id = ?1 ORDER BY wave ASC, ord ASC, id ASC",
    )?;
    let rows = st.query_map([batch_id], |r| {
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
        })
    })?;
    rows.collect()
}

pub fn find_task_by_session(c: &Connection, session_id: &str) -> rusqlite::Result<Option<BatchTaskRow>> {
    c.query_row(
        "SELECT id, batch_id, ord, wave, title, prompt, extra_context, engine, model, status, session_id, worktree_path, branch_name, error
         FROM batch_tasks WHERE session_id = ?1 LIMIT 1",
        [session_id],
        |r| {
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
            })
        },
    )
    .optional()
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
    })
}

pub fn batch_to_json(c: &Connection, b: &BatchRow) -> rusqlite::Result<Value> {
    let tasks = list_batch_tasks(c, b.id)?;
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
