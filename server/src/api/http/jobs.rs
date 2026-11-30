//! Background jobs API: list, create, edit, run now, delete.
use super::{guard::CallerRole, Answer};
use crate::app::{jobs, AppState};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use serde_json::Value;

/// Whether the caller is an agent, from the role guard.rs attached. Missing (a handler reached without the guard)
/// counts as an agent: fail closed. The token decides, not the body: an agent can't send createdBy "user".
fn from_agent(role: Option<Extension<CallerRole>>) -> bool {
    role.map_or(true, |Extension(r)| r == CallerRole::Agent)
}

pub async fn list(State(s): State<AppState>) -> Answer {
    jobs::list(&s).map(Json)
}

pub async fn create(State(s): State<AppState>, role: Option<Extension<CallerRole>>, Json(r): Json<jobs::JobReq>) -> Answer {
    jobs::create(&s, r, from_agent(role)).map(Json)
}

pub async fn update(State(s): State<AppState>, role: Option<Extension<CallerRole>>, Path(key): Path<String>, Json(patch): Json<Value>) -> Answer {
    jobs::update(&s, &key, patch, from_agent(role)).map(Json)
}

pub async fn delete_job(State(s): State<AppState>, Path(key): Path<String>) -> Answer {
    jobs::delete(&s, &key).map(Json)
}

pub async fn run_now(State(s): State<AppState>, Path(key): Path<String>) -> Answer {
    jobs::run_now(&s, &key).map(Json)
}
