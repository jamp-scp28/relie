//! Voice routines (saved deterministic tool macros) and walkthrough fading-guidance progress.
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineStep {
    pub tool: String,
    pub args: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceRoutine {
    pub name: String,
    pub steps: Vec<RoutineStep>,
    pub created_at: String,
    pub last_run_at: Option<String>,
    pub run_count: i64,
}

pub fn save_routine(c: &Connection, name: &str, steps: &[RoutineStep], now: &str) -> rusqlite::Result<()> {
    let steps_json = serde_json::to_string(steps).unwrap_or_else(|_| "[]".into());
    c.execute(
        "INSERT INTO voice_routines (name, steps_json, created_at, run_count)
         VALUES (?1, ?2, ?3, 0)
         ON CONFLICT(name) DO UPDATE SET steps_json = excluded.steps_json",
        params![name.trim(), steps_json, now],
    )?;
    Ok(())
}

pub fn get_routine(c: &Connection, name: &str) -> rusqlite::Result<Option<VoiceRoutine>> {
    c.query_row(
        "SELECT name, steps_json, created_at, last_run_at, run_count
         FROM voice_routines WHERE name = ?1 COLLATE NOCASE",
        [name.trim()],
        |r| {
            let json_str: String = r.get(1)?;
            let steps: Vec<RoutineStep> = serde_json::from_str(&json_str).unwrap_or_default();
            Ok(VoiceRoutine {
                name: r.get(0)?,
                steps,
                created_at: r.get(2)?,
                last_run_at: r.get(3)?,
                run_count: r.get(4)?,
            })
        },
    )
    .optional()
}

pub fn list_routines(c: &Connection) -> rusqlite::Result<Vec<VoiceRoutine>> {
    let mut stmt = c.prepare(
        "SELECT name, steps_json, created_at, last_run_at, run_count
         FROM voice_routines ORDER BY run_count DESC, name ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        let json_str: String = r.get(1)?;
        let steps: Vec<RoutineStep> = serde_json::from_str(&json_str).unwrap_or_default();
        Ok(VoiceRoutine {
            name: r.get(0)?,
            steps,
            created_at: r.get(2)?,
            last_run_at: r.get(3)?,
            run_count: r.get(4)?,
        })
    })?;
    rows.collect()
}

pub fn mark_routine_run(c: &Connection, name: &str, now: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE voice_routines SET last_run_at = ?2, run_count = run_count + 1 WHERE name = ?1 COLLATE NOCASE",
        params![name.trim(), now],
    )?;
    Ok(())
}

pub fn delete_routine(c: &Connection, name: &str) -> rusqlite::Result<bool> {
    let n = c.execute("DELETE FROM voice_routines WHERE name = ?1 COLLATE NOCASE", [name.trim()])?;
    Ok(n > 0)
}

/// Fading guidance level for a walkthrough step:
/// 0 = full lasso + bubble + Keep/Skip
/// 1 = ring hint only
/// 2 = solo (no overlay unless requested/stalled)
pub fn get_guide_level(c: &Connection, key: &str) -> rusqlite::Result<i64> {
    let lvl: Option<i64> = c
        .query_row("SELECT level FROM guide_progress WHERE step_key = ?1", [key], |r| r.get(0))
        .optional()?;
    Ok(lvl.unwrap_or(0).clamp(0, 2))
}

pub fn record_guide_feedback(c: &Connection, key: &str, keep: bool, now: &str) -> rusqlite::Result<i64> {
    let current = get_guide_level(c, key)?;
    let next = if keep {
        // User asked to keep seeing guidance for this step: stay at level 0 (full)
        0
    } else {
        // User skipped or completed smoothly: fade one level (0 -> 1 -> 2)
        (current + 1).min(2)
    };
    c.execute(
        "INSERT INTO guide_progress (step_key, level, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(step_key) DO UPDATE SET level = excluded.level, updated_at = excluded.updated_at",
        params![key, next, now],
    )?;
    Ok(next)
}
