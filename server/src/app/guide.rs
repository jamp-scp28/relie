//! Guided walkthrough overlay state and NŪS-style 3-stage fading guidance (full -> ring -> solo).
use super::{emit, screen::Rect, AppState};
use crate::infra::db;
use serde::Serialize;
use serde_json::json;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveGuide {
    pub step_key: String,
    pub caption: String,
    pub detail: String,
    pub rect: Rect,
    pub step: usize,
    pub total: usize,
    /// 0 = full lasso + bubble + Keep/Skip, 1 = subtle ring hint, 2 = solo (suppressed unless forced)
    pub level: i64,
    pub force: bool,
}

static ACTIVE: OnceLock<Mutex<Option<ActiveGuide>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<ActiveGuide>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

pub fn current() -> Option<ActiveGuide> {
    slot().lock().unwrap().clone()
}

pub fn show(
    s: &AppState,
    step_key: &str,
    caption: &str,
    detail: &str,
    rect: Rect,
    step: usize,
    total: usize,
    force: bool,
) -> ActiveGuide {
    let level = {
        let c = s.db.lock().unwrap();
        db::get_guide_level(&c, step_key).unwrap_or(0)
    };
    let guide = ActiveGuide {
        step_key: step_key.to_string(),
        caption: caption.to_string(),
        detail: detail.to_string(),
        rect,
        step: step.max(1),
        total: total.max(1),
        level,
        force,
    };
    *slot().lock().unwrap() = Some(guide.clone());
    emit(s, json!({ "type": "guide", "guide": guide }));
    guide
}

pub fn clear(s: &AppState) {
    *slot().lock().unwrap() = None;
    emit(s, json!({ "type": "guide", "guide": Value::Null }));
}

use serde_json::Value;

pub fn feedback(s: &AppState, keep: bool) -> Option<i64> {
    let active = slot().lock().unwrap().take()?;
    let now = chrono::Utc::now().to_rfc3339();
    let next_level = {
        let c = s.db.lock().unwrap();
        db::record_guide_feedback(&c, &active.step_key, keep, &now).unwrap_or(0)
    };
    emit(
        s,
        json!({
            "type": "guide",
            "guide": Value::Null,
            "lastStepKey": active.step_key,
            "nextLevel": next_level,
            "kept": keep,
        }),
    );
    Some(next_level)
}
