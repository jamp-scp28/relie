//! Agents: sessions (the Office and History), the Skills hub, the services an @mention can grant.
use super::{done, Answer};
use crate::app::{packs, sessions, AppState};
use crate::domain::agents::service_alias;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
pub struct ListQ {
    status: Option<String>,
    q: Option<String>,
}

pub async fn list(State(s): State<AppState>, Query(q): Query<ListQ>) -> Answer {
    sessions::list(&s, q.status.as_deref() == Some("closed"), q.q.as_deref()).map(Json)
}

pub async fn get(State(s): State<AppState>, Path(id): Path<String>) -> Answer {
    sessions::get(&s, &id).map(Json)
}

#[derive(Deserialize)]
pub struct NewSession {
    pub prompt: String,
    pub engine: Option<String>,
}

pub async fn create(State(s): State<AppState>, Json(r): Json<NewSession>) -> Answer {
    sessions::create(&s, r.prompt, r.engine).await.map(Json)
}

#[derive(Deserialize)]
pub struct Order {
    pub prompt: String,
}

/// More orders for an existing session (also reopens a closed one).
pub async fn send(State(s): State<AppState>, Path(id): Path<String>, Json(r): Json<Order>) -> Answer {
    sessions::send(&s, &id, r.prompt).await.map(Json)
}

/// Cancel the current turn; the session stays open for more orders.
pub async fn stop(State(s): State<AppState>, Path(id): Path<String>) -> StatusCode {
    sessions::stop(&s, &id);
    done(true)
}

/// Terminate: cancel any running turn and archive the session (moves to History).
pub async fn close(State(s): State<AppState>, Path(id): Path<String>) -> StatusCode {
    sessions::close(&s, &id);
    done(true)
}

/// Every pack's skills.
pub async fn skills(State(s): State<AppState>) -> Answer {
    Ok(Json(packs::skills(&s)))
}

/// MCP servers and pack mentions an agent can be given with @alias.
pub async fn services(State(s): State<AppState>) -> Answer {
    let list: Vec<_> = sessions::available_services(&s).iter().map(|m| json!({ "server": m, "alias": service_alias(m) })).collect();
    Ok(Json(json!({ "services": list })))
}
