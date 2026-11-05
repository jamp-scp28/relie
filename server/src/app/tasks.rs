//! Priorities: tasks with a due date/time and priority, imported deadlines (keyed by source), and the reminder clock.
use super::{e500, emit, AppState, Error, Result};
use crate::domain::tasks::validate_task;
use crate::infra::db;
use serde_json::{json, Value};
use std::time::Duration;

pub fn list(s: &AppState, include_archived: bool) -> Result<Value> {
    let c = s.db.lock().unwrap();
    Ok(json!({ "tasks": db::list_tasks(&c, include_archived).map_err(e500)? }))
}

/// {title, due?, dueTime?, priority?, project?}. With `source` (e.g. a course activity URL) it's an imported deadline: a
/// re-import only moves the date, so your edits stay. Answers {id} or {state: added|updated|same}.
pub fn add(s: &AppState, v: &Value) -> Result<Value> {
    if v.get("title").is_none() {
        return Err(Error::Bad("Title is required".into()));
    }
    validate_task(v).map_err(Error::Bad)?;
    let now = chrono::Utc::now().to_rfc3339();
    let title = v["title"].as_str().unwrap_or_default().trim();
    let explicit_proj = v["project"].as_str().map(str::trim).filter(|p| !p.is_empty());
    let extracted_proj = if let Some(rest) = title.strip_prefix("p:") {
        rest.split_whitespace().next()
    } else if title.starts_with('[') {
        title.split(']').next().map(|s| s.trim_start_matches('['))
    } else {
        None
    };
    let project = explicit_proj.or(extracted_proj);

    let out = match v["source"].as_str().filter(|x| !x.is_empty()) {
        Some(source) => {
            let due = v["due"].as_str().ok_or_else(|| Error::Bad("An imported deadline needs due".into()))?;
            let state = db::upsert_source_task(&s.db.lock().unwrap(), source, title, due, v["dueTime"].as_str(), project, &now).map_err(e500)?;
            json!({ "state": state })
        }
        None => {
            let c = s.db.lock().unwrap();
            let id = db::add_task(&c, title, v["due"].as_str(), v["dueTime"].as_str(), v["priority"].as_i64().unwrap_or(2), project, &now).map_err(e500)?;
            json!({ "id": id })
        }
    };
    emit(s, json!({ "type": "tasks" }));
    Ok(out)
}

pub fn update(s: &AppState, id: i64, v: &Value) -> Result<Value> {
    validate_task(v).map_err(Error::Bad)?;
    let found = db::update_task(&s.db.lock().unwrap(), id, v, &chrono::Utc::now().to_rfc3339()).map_err(e500)?;
    if !found {
        return Err(Error::NotFound("No such task".into()));
    }
    emit(s, json!({ "type": "tasks" }));
    Ok(json!({ "ok": true }))
}

/// False when there was no such task.
pub fn delete(s: &AppState, id: i64) -> bool {
    let deleted = db::delete_task(&s.db.lock().unwrap(), id).unwrap_or(false);
    if deleted {
        emit(s, json!({ "type": "tasks" }));
    }
    deleted
}

/// Every 30 s: Priorities items whose date + time arrived become a "reminder" event (the UI notifies).
pub fn start_reminder_clock(s: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        loop {
            tick.tick().await;
            let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
            let due = db::take_due_reminders(&s.db.lock().unwrap(), &now).unwrap_or_default();
            for task in due {
                println!("[relie] reminder: {}", task["title"].as_str().unwrap_or(""));
                emit(&s, json!({ "type": "reminder", "task": task }));
            }
        }
    });
}
