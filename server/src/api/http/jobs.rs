//! Background jobs API: list, create, edit, run now, delete.
use super::Answer;
use crate::app::{jobs, AppState};
use axum::{
    extract::{Path, State},
    Json,
};
use serde_json::Value;

pub async fn list(State(s): State<AppState>) -> Answer {
    jobs::list(&s).map(Json)
}

pub async fn create(State(s): State<AppState>, Json(r): Json<jobs::JobReq>) -> Answer {
    let from_agent = r.created_by.as_deref() == Some("agent");
    jobs::create(&s, r, from_agent).map(Json)
}

pub async fn update(State(s): State<AppState>, Path(key): Path<String>, Json(patch): Json<Value>) -> Answer {
    jobs::update(&s, &key, patch, false).map(Json)
}

pub async fn delete_job(State(s): State<AppState>, Path(key): Path<String>) -> Answer {
    jobs::delete(&s, &key).map(Json)
}

pub async fn run_now(State(s): State<AppState>, Path(key): Path<String>) -> Answer {
    jobs::run_now(&s, &key).map(Json)
}
