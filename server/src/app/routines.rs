//! Voice routines: record recent voice/tool actions as deterministic macros and replay them with $0 LLM cost.
use super::{
    relie_tools::{self, Audience},
    AppState,
};
use crate::infra::db::{self, RoutineStep, VoiceRoutine};
use chrono::{DateTime, Duration, Utc};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::{collections::VecDeque, sync::OnceLock};

#[derive(Clone)]
struct RecordedStep {
    at: DateTime<Utc>,
    step: RoutineStep,
}

static RECENT_STEPS: OnceLock<Mutex<VecDeque<RecordedStep>>> = OnceLock::new();

fn recent() -> &'static Mutex<VecDeque<RecordedStep>> {
    RECENT_STEPS.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Read-only or overlay calls that make no sense to replay: whole tools, or `(tool, action)` pairs.
const SKIP_TOOLS: &[&str] = &["voice_routine", "screen_context", "guide"];
const SKIP_ACTIONS: &[(&str, &str)] = &[("session", "list"), ("memory", "list")];

/// Records an executed tool call (in its `relie_tools::canonical` form) so "save that as a routine: <name>" can capture it.
pub fn record_step(tool: &str, args: &Value) {
    let action = args["action"].as_str().unwrap_or_default();
    if SKIP_TOOLS.contains(&tool) || SKIP_ACTIONS.contains(&(tool, action)) {
        return;
    }
    let now = Utc::now();
    let mut g = recent().lock();
    g.push_back(RecordedStep {
        at: now,
        step: RoutineStep {
            tool: tool.to_string(),
            args: args.clone(),
        },
    });
    while g.len() > 20 {
        g.pop_front();
    }
}

pub fn recent_steps_snapshot() -> Vec<RoutineStep> {
    let cutoff = Utc::now() - Duration::minutes(10);
    let g = recent().lock();
    g.iter()
        .filter(|r| r.at >= cutoff)
        .map(|r| r.step.clone())
        .collect()
}

pub fn save_recent(s: &AppState, name: &str) -> Result<VoiceRoutine, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Routine name is required".into());
    }
    let steps = recent_steps_snapshot();
    if steps.is_empty() {
        return Err("No recent actions to save into a routine yet".into());
    }
    let now = Utc::now().to_rfc3339();
    let c = s.db.lock();
    db::save_routine(&c, name, &steps, &now).map_err(|e| e.to_string())?;
    db::get_routine(&c, name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Failed to read saved routine".into())
}

pub fn save_explicit(s: &AppState, name: &str, steps: &[RoutineStep]) -> Result<VoiceRoutine, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Routine name is required".into());
    }
    if steps.is_empty() {
        return Err("At least one step is required".into());
    }
    let now = Utc::now().to_rfc3339();
    let c = s.db.lock();
    db::save_routine(&c, name, steps, &now).map_err(|e| e.to_string())?;
    db::get_routine(&c, name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Failed to read saved routine".into())
}

pub fn list(s: &AppState) -> Result<Vec<VoiceRoutine>, String> {
    let c = s.db.lock();
    db::list_routines(&c).map_err(|e| e.to_string())
}

pub fn delete(s: &AppState, name: &str) -> Result<bool, String> {
    let c = s.db.lock();
    db::delete_routine(&c, name).map_err(|e| e.to_string())
}

pub async fn run(s: &AppState, name: &str) -> Result<Value, String> {
    let routine = {
        let c = s.db.lock();
        if let Some(r) = db::get_routine(&c, name).map_err(|e| e.to_string())? {
            Some(r)
        } else {
            let needle = name.trim().to_ascii_lowercase();
            db::list_routines(&c)
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|r| r.name.to_ascii_lowercase().contains(&needle) || needle.contains(&r.name.to_ascii_lowercase()))
        }
    }
    .ok_or_else(|| format!("Routine '{name}' not found"))?;

    let mut results = Vec::new();
    for step in &routine.steps {
        let res = relie_tools::call_raw(s, Audience::Talk, &step.tool, &step.args).await;
        match res {
            Ok(v) => results.push(json!({ "tool": step.tool, "ok": true, "result": v })),
            Err(e) => results.push(json!({ "tool": step.tool, "ok": false, "error": e })),
        }
    }
    let now = Utc::now().to_rfc3339();
    {
        let c = s.db.lock();
        let _ = db::mark_routine_run(&c, &routine.name, &now);
    }
    let ok_count = results.iter().filter(|r| r["ok"].as_bool().unwrap_or(false)).count();
    Ok(json!({
        "ok": true,
        "routine": routine.name,
        "stepsRun": results.len(),
        "stepsSucceeded": ok_count,
        "results": results,
    }))
}
