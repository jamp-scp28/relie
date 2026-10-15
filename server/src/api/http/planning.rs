//! Planning: Priorities, the Launchpad, the work clock and study cards.
use super::{done, Answer};
use crate::app::{clock, launchpad, study, tasks, AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

pub async fn tasks(State(s): State<AppState>) -> Answer {
    tasks::list(&s).map(Json)
}

pub async fn add_task(State(s): State<AppState>, Json(v): Json<Value>) -> Answer {
    tasks::add(&s, &v).map(Json)
}

pub async fn update_task(State(s): State<AppState>, Path(id): Path<i64>, Json(v): Json<Value>) -> Answer {
    tasks::update(&s, id, &v).map(Json)
}

pub async fn delete_task(State(s): State<AppState>, Path(id): Path<i64>) -> StatusCode {
    done(tasks::delete(&s, id))
}

pub async fn shortcuts(State(s): State<AppState>) -> Answer {
    launchpad::list(&s).map(Json)
}

#[derive(Deserialize)]
pub struct NewShortcut {
    label: String,
    kind: String,
    value: String,
}

pub async fn add_shortcut(State(s): State<AppState>, Json(r): Json<NewShortcut>) -> Answer {
    launchpad::add(&s, &r.label, &r.kind, &r.value).map(Json)
}

pub async fn delete_shortcut(State(s): State<AppState>, Path(id): Path<i64>) -> StatusCode {
    done(launchpad::delete(&s, id))
}

#[derive(Deserialize)]
pub struct OpenReq {
    /// {blank name: value}
    #[serde(default)]
    values: HashMap<String, String>,
}

pub async fn open_shortcut(State(s): State<AppState>, Path(id): Path<i64>, Json(r): Json<OpenReq>) -> Answer {
    launchpad::open(&s, id, &r.values).map(Json)
}

pub async fn clock(State(s): State<AppState>) -> Answer {
    Ok(Json(clock::get(&s)))
}

/// POST /clock/{in|out|pause|snooze|skip|back}, body {note?, minutes?} (used by "in").
pub async fn clock_action(State(s): State<AppState>, Path(action): Path<String>, Json(b): Json<Value>) -> Answer {
    clock::apply(&s, &action, b["note"].as_str().unwrap_or(""), b["minutes"].as_i64()).map(Json)
}

pub async fn learn(State(s): State<AppState>) -> Answer {
    study::list(&s).map(Json)
}

pub async fn study(State(s): State<AppState>) -> Answer {
    Ok(Json(study::current(&s)))
}

/// POST /study/{start|reveal|answer|grade|stop}, body {subject?, text?, grade?}.
pub async fn study_action(State(s): State<AppState>, Path(action): Path<String>, Json(b): Json<Value>) -> Answer {
    study::act(&s, &action, &b, "ui").map(Json)
}
