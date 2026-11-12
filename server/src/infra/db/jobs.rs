//! Background jobs (app::jobs): scheduled plugin-tool runs or agent prompts, filed under a project.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub const JOB_COLS: &str = "id, name, project, kind, tool, args, prompt, every_min, out_dir, enabled, approved, created_by, \
    last_run_at, next_run_at, last_status, last_output, last_session, created_at";

/// One job row as the API returns it.
pub fn job_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let args: Value = serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_else(|_| json!([]));
    Ok(json!({
        "id": r.get::<_, i64>(0)?,
        "name": r.get::<_, String>(1)?,
        "project": r.get::<_, Option<String>>(2)?,
        "kind": r.get::<_, String>(3)?,
        "tool": r.get::<_, Option<String>>(4)?,
        "args": args,
        "prompt": r.get::<_, Option<String>>(6)?,
        "everyMin": r.get::<_, i64>(7)?,
        "outDir": r.get::<_, Option<String>>(8)?,
        "enabled": r.get::<_, bool>(9)?,
        "approved": r.get::<_, bool>(10)?,
        "createdBy": r.get::<_, String>(11)?,
        "lastRunAt": r.get::<_, Option<String>>(12)?,
        "nextRunAt": r.get::<_, Option<i64>>(13)?,
        "lastStatus": r.get::<_, Option<String>>(14)?,
        "lastOutput": r.get::<_, Option<String>>(15)?,
        "lastSession": r.get::<_, Option<String>>(16)?,
        "createdAt": r.get::<_, String>(17)?,
    }))
}

pub struct NewJob<'a> {
    pub name: &'a str,
    pub project: Option<&'a str>,
    pub kind: &'a str,
    pub tool: Option<&'a str>,
    pub args: &'a [String],
    pub prompt: Option<&'a str>,
    pub every_min: i64,
    pub out_dir: Option<&'a str>,
    pub approved: bool,
    pub created_by: &'a str,
}

pub fn add_job(c: &Connection, j: &NewJob, next_run_at: i64, now: &str) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO jobs (name, project, kind, tool, args, prompt, every_min, out_dir, enabled, approved, created_by, next_run_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, ?11, ?12)",
        params![
            j.name,
            j.project,
            j.kind,
            j.tool,
            serde_json::to_string(j.args).unwrap_or_else(|_| "[]".into()),
            j.prompt,
            j.every_min,
            j.out_dir,
            j.approved,
            j.created_by,
            next_run_at,
            now
        ],
    )?;
    Ok(c.last_insert_rowid())
}

pub fn list_jobs(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(&format!("SELECT {JOB_COLS} FROM jobs ORDER BY project COLLATE NOCASE, name COLLATE NOCASE"))?;
    let rows = st.query_map([], job_json)?;
    rows.collect()
}

/// A job by id, or by name (case-insensitive) when `key` isn't a number.
pub fn get_job(c: &Connection, key: &str) -> rusqlite::Result<Option<Value>> {
    let sql = if key.parse::<i64>().is_ok() {
        format!("SELECT {JOB_COLS} FROM jobs WHERE id = ?1")
    } else {
        format!("SELECT {JOB_COLS} FROM jobs WHERE name = ?1 COLLATE NOCASE")
    };
    c.query_row(&sql, [key], job_json).optional()
}

/// Ids of enabled, approved jobs whose next run is due.
pub fn due_jobs(c: &Connection, now: i64) -> rusqlite::Result<Vec<i64>> {
    let mut st = c.prepare("SELECT id FROM jobs WHERE enabled = 1 AND approved = 1 AND (next_run_at IS NULL OR next_run_at <= ?1)")?;
    let rows = st.query_map([now], |r| r.get::<_, i64>(0))?;
    rows.collect()
}

/// Patches the fields present in `patch` (enabled, approved, everyMin, args, prompt, outDir, project, tool).
pub fn update_job(c: &Connection, id: i64, patch: &Value) -> rusqlite::Result<bool> {
    let mut n = 0;
    if let Some(v) = patch.get("enabled").and_then(Value::as_bool) {
        n += c.execute("UPDATE jobs SET enabled = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = patch.get("approved").and_then(Value::as_bool) {
        n += c.execute("UPDATE jobs SET approved = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = patch.get("everyMin").and_then(Value::as_i64) {
        n += c.execute("UPDATE jobs SET every_min = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = patch.get("args").filter(|v| v.is_array()) {
        n += c.execute("UPDATE jobs SET args = ?2 WHERE id = ?1", params![id, v.to_string()])?;
    }
    for (key, col) in [("prompt", "prompt"), ("outDir", "out_dir"), ("project", "project"), ("tool", "tool")] {
        if let Some(v) = patch.get(key) {
            n += c.execute(&format!("UPDATE jobs SET {col} = ?2 WHERE id = ?1"), params![id, v.as_str()])?;
        }
    }
    if patch.get("nextRunAt").is_some() {
        n += c.execute("UPDATE jobs SET next_run_at = ?2 WHERE id = ?1", params![id, patch["nextRunAt"].as_i64()])?;
    }
    Ok(n > 0 || c.query_row("SELECT 1 FROM jobs WHERE id = ?1", [id], |_| Ok(())).optional()?.is_some())
}

/// Marks a run started: pushes next_run_at forward so the scheduler doesn't start it twice.
pub fn mark_job_started(c: &Connection, id: i64, next_run_at: i64, now: &str) -> rusqlite::Result<()> {
    c.execute("UPDATE jobs SET next_run_at = ?2, last_run_at = ?3, last_status = 'running' WHERE id = ?1", params![id, next_run_at, now])?;
    Ok(())
}

pub fn finish_job(c: &Connection, id: i64, status: &str, output: &str, session: Option<&str>) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE jobs SET last_status = ?2, last_output = ?3, last_session = COALESCE(?4, last_session) WHERE id = ?1",
        params![id, status, output, session],
    )?;
    Ok(())
}

pub fn delete_job(c: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM jobs WHERE id = ?1", [id])? == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::db::open;

    #[test]
    fn job_lifecycle() {
        let ws = std::env::temp_dir().join(format!("relie-job-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();

        let c = open(&ws).unwrap();
        let new_j = NewJob {
            name: "jira-agil",
            project: Some("AGIL"),
            kind: "tool",
            tool: Some("jira-api.ps1"),
            args: &["pull".into(), "-Project".into(), "AGIL".into()],
            prompt: None,
            every_min: 5,
            out_dir: Some("AGIL/jira-agil"),
            approved: true,
            created_by: "user",
        };
        let id = add_job(&c, &new_j, 1000, "2026-11-05T12:00:00Z").unwrap();
        assert!(id > 0);

        let list = list_jobs(&c).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["name"], "jira-agil");
        assert_eq!(list[0]["project"], "AGIL");
        assert_eq!(list[0]["everyMin"], 5);

        let j = get_job(&c, "jira-agil").unwrap().unwrap();
        assert_eq!(j["id"], id);

        let due = due_jobs(&c, 1050).unwrap();
        assert_eq!(due, vec![id]);

        mark_job_started(&c, id, 1300, "2026-11-05T12:05:00Z").unwrap();
        let j_running = get_job(&c, &id.to_string()).unwrap().unwrap();
        assert_eq!(j_running["lastStatus"], "running");

        finish_job(&c, id, "ok", "Synced 12 tickets", None).unwrap();
        let j_done = get_job(&c, "jira-agil").unwrap().unwrap();
        assert_eq!(j_done["lastStatus"], "ok");
        assert_eq!(j_done["lastOutput"], "Synced 12 tickets");

        update_job(&c, id, &serde_json::json!({ "enabled": false })).unwrap();
        let due_disabled = due_jobs(&c, 2000).unwrap();
        assert!(due_disabled.is_empty());

        assert!(delete_job(&c, id).unwrap());
        assert!(get_job(&c, "jira-agil").unwrap().is_none());
    }
}

