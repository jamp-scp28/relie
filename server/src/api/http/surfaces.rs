//! A2UI surfaces (app::surfaces): agents push server→client messages, the UI lists/rebuilds surfaces and sends the
//! user's actions back.
use super::Answer;
use crate::app::{surfaces, AppState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct ListQ {
    session: Option<String>,
}

/// GET /api/surfaces[?session=] — live surfaces, each with the messages that rebuild it.
pub async fn list(Query(q): Query<ListQ>) -> Answer {
    Ok(Json(surfaces::list(q.session.as_deref())))
}

/// GET /api/surfaces/{id}
pub async fn get(Path(id): Path<String>) -> Answer {
    surfaces::get(&id).map(Json)
}

#[derive(Deserialize)]
pub struct PushReq {
    /// Owner of surfaces this call creates (a session id, "talk").
    session: Option<String>,
    /// One message, or use `messages` for several.
    message: Option<Value>,
    #[serde(default)]
    messages: Vec<Value>,
}

/// POST /api/surfaces — {session?, message} or {session?, messages: [...]}: A2UI v0.9 server→client messages.
pub async fn push(State(s): State<AppState>, Json(r): Json<PushReq>) -> Answer {
    let mut msgs = r.messages;
    if let Some(m) = r.message {
        msgs.insert(0, m);
    }
    surfaces::apply(&s, r.session.as_deref(), &msgs).map(Json)
}

/// DELETE /api/surfaces/{id} — the user dismissed it.
pub async fn delete(State(s): State<AppState>, Path(id): Path<String>) -> Answer {
    surfaces::delete(&s, &id).map(Json)
}

/// POST /api/surfaces/{id}/action — an A2UI `action` message from the UI.
pub async fn action(State(s): State<AppState>, Path(id): Path<String>, Json(msg): Json<Value>) -> Answer {
    surfaces::action(&s, &id, &msg).map(Json)
}

#[derive(Deserialize)]
pub struct TakeQ {
    session: Option<String>,
    surface: Option<String>,
}

/// POST /api/surfaces/actions/take[?session=&surface=] — the owner collects (and clears) queued user actions.
pub async fn take_actions(Query(q): Query<TakeQ>) -> Answer {
    Ok(Json(json!({ "actions": surfaces::take_actions(q.session.as_deref(), q.surface.as_deref()) })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn routes_dont_conflict() {
        // axum panics on overlapping routes when the router is built.
        let _ = super::super::api();
    }
}
