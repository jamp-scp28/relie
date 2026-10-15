//! Priorities rules: what a task may look like.
use serde_json::Value;

/// Shared checks for create + patch. Dates are plain calendar days (YYYY-MM-DD).
pub fn validate_task(v: &Value) -> Result<(), String> {
    if let Some(t) = v.get("title") {
        if t.as_str().is_none_or(|t| t.trim().is_empty()) {
            return Err("Title is required".into());
        }
    }
    if let Some(d) = v.get("due").filter(|d| !d.is_null()) {
        let ok = d.as_str().is_some_and(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok());
        if !ok {
            return Err("due must be YYYY-MM-DD or null".into());
        }
    }
    if let Some(t) = v.get("dueTime").filter(|t| !t.is_null()) {
        let ok = t.as_str().is_some_and(|t| t.len() == 5 && chrono::NaiveTime::parse_from_str(t, "%H:%M").is_ok());
        if !ok {
            return Err("dueTime must be HH:MM (24h) or null".into());
        }
    }
    if let Some(p) = v.get("priority") {
        if !p.as_i64().is_some_and(|p| (1..=3).contains(&p)) {
            return Err("priority must be 1 (high), 2 (medium) or 3 (low)".into());
        }
    }
    Ok(())
}
