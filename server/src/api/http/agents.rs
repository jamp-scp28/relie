//! Agents: sessions (the Office and History), the Skills hub, the services an @mention can grant.
use super::{done, Answer};
use crate::app::{plugins, sessions, AppState};
use crate::domain::agents::service_alias;
use axum::{
    body::Bytes,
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
    pub project: Option<String>,
}

pub async fn create(State(s): State<AppState>, Json(r): Json<NewSession>) -> Answer {
    sessions::create(&s, r.prompt, r.engine, r.project).await.map(Json)
}

pub async fn projects(State(s): State<AppState>) -> Answer {
    sessions::projects(&s).map(Json)
}

#[derive(Deserialize)]
pub struct ProjectUpdateReq {
    name: String,
    category: Option<String>,
    archived: Option<bool>,
    tools: Option<Vec<String>>,
}

pub async fn update_project(State(s): State<AppState>, Json(r): Json<ProjectUpdateReq>) -> Answer {
    sessions::update_project(&s, &r.name, r.category.as_deref(), r.archived, r.tools).map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameProjectReq {
    pub new_name: String,
    #[serde(default)]
    pub merge: bool,
}

pub async fn rename_project(State(s): State<AppState>, Path(name): Path<String>, Json(r): Json<RenameProjectReq>) -> Answer {
    sessions::rename_project(&s, &name, &r.new_name, r.merge).map(Json)
}

pub async fn delete_project(State(s): State<AppState>, Path(name): Path<String>) -> Answer {
    sessions::delete_project(&s, &name).map(Json)
}

#[derive(Deserialize)]
pub struct TagReq {
    kind: String,
    #[serde(rename = "ref")]
    rf: String,
    project: String,
}

pub async fn tag_project(State(s): State<AppState>, Json(r): Json<TagReq>) -> Answer {
    sessions::tag(&s, &r.kind, &r.rf, &r.project).map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectContextReq {
    pub toggle_index: Option<usize>,
    pub add_step: Option<String>,
    pub raw: Option<String>,
}

pub async fn update_project_context(State(s): State<AppState>, Path(name): Path<String>, Json(r): Json<ProjectContextReq>) -> Answer {
    sessions::update_project_context(&s, &name, r.toggle_index, r.add_step.as_deref(), r.raw.as_deref()).map(Json)
}

#[derive(Deserialize)]
pub struct Order {
    pub prompt: String,
    pub redirect: Option<bool>,
    pub queue: Option<bool>,
}

/// More orders for an existing session (also reopens a closed one, redirects a running one, or queues).
pub async fn send(State(s): State<AppState>, Path(id): Path<String>, Json(r): Json<Order>) -> Answer {
    sessions::send(&s, &id, r.prompt, r.redirect, r.queue).await.map(Json)
}

pub async fn get_queue(State(s): State<AppState>, Path(id): Path<String>) -> Answer {
    Ok(Json(json!({ "session": id, "queue": sessions::get_queue(&s, &id) })))
}

pub async fn remove_queue_item(State(s): State<AppState>, Path((id, idx)): Path<(String, usize)>) -> Answer {
    Ok(Json(json!({ "session": id, "queue": sessions::remove_from_queue(&s, &id, idx) })))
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

/// Every plugin's skills.
pub async fn skills(State(s): State<AppState>) -> Answer {
    Ok(Json(plugins::skills(&s)))
}

/// MCP servers and plugin mentions an agent can be given with @alias.
pub async fn services(State(s): State<AppState>) -> Answer {
    let list: Vec<_> = sessions::available_services(&s).iter().map(|m| json!({ "server": m, "alias": service_alias(m) })).collect();
    Ok(Json(json!({ "services": list })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePermissionsReq {
    pub dirs: Option<Vec<String>>,
    pub mcp: Option<Vec<String>>,
    /// Missing = keep; null = back to the Settings default; a value = pin it for this session.
    #[serde(default, deserialize_with = "present")]
    pub permission_mode: Option<Option<String>>,
    pub resume_prompt: Option<String>,
}

/// Plain Option<Option<T>> reads `null` as missing; this keeps "field sent as null" as Some(None).
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// Inspect the permissions granted to this session and available links/services.
pub async fn get_permissions(State(s): State<AppState>, Path(id): Path<String>) -> Answer {
    sessions::get_permissions(&s, &id).map(Json)
}

/// Grant or revoke permissions, change mode, and optionally unblock/resume the session.
pub async fn update_permissions(State(s): State<AppState>, Path(id): Path<String>, Json(r): Json<UpdatePermissionsReq>) -> Answer {
    sessions::update_permissions(&s, &id, r.dirs, r.mcp, r.permission_mode, r.resume_prompt).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_mode_null_differs_from_missing() {
        let r: UpdatePermissionsReq = serde_json::from_value(json!({})).unwrap();
        assert_eq!(r.permission_mode, None);
        let r: UpdatePermissionsReq = serde_json::from_value(json!({ "permissionMode": null })).unwrap();
        assert_eq!(r.permission_mode, Some(None));
        let r: UpdatePermissionsReq = serde_json::from_value(json!({ "permissionMode": "acceptEdits" })).unwrap();
        assert_eq!(r.permission_mode, Some(Some("acceptEdits".into())));
    }

    #[test]
    fn approve_proposal_req_parses_details_and_engine() {
        let r: ApproveProposalReq = serde_json::from_value(json!({})).unwrap();
        assert_eq!(r.details, None);
        assert_eq!(r.engine, None);
        let r: ApproveProposalReq = serde_json::from_value(json!({ "details": "custom notes", "engine": "agy" })).unwrap();
        assert_eq!(r.details.as_deref(), Some("custom notes"));
        assert_eq!(r.engine.as_deref(), Some("agy"));
    }
}

/// GET /proposals: next steps agents proposed (the Decisions tab).
pub async fn proposals(State(s): State<AppState>) -> Answer {
    sessions::proposals(&s).map(Json)
}

#[derive(Deserialize, Default)]
pub struct ApproveProposalReq {
    pub details: Option<String>,
    pub engine: Option<String>,
    /// Start a new session even when the goal has a live one on the same repo.
    #[serde(default)]
    pub fresh: bool,
}

/// POST /proposals/{id}/approve: a new session takes the step over (optionally with custom user instructions and an engine override).
pub async fn approve_proposal(State(s): State<AppState>, Path(id): Path<i64>, body: Bytes) -> Answer {
    let req = if !body.is_empty() {
        serde_json::from_slice::<ApproveProposalReq>(&body).unwrap_or_default()
    } else {
        ApproveProposalReq::default()
    };
    sessions::approve_proposal(&s, id, req.details.as_deref(), req.engine, req.fresh).await.map(Json)
}

#[derive(Deserialize, Default)]
pub struct StartForGoalReq {
    #[serde(default)]
    pub prompt: String,
    pub engine: Option<String>,
    /// Model for the new chat (empty / missing = keep the last chat's or the engine's default).
    pub model: Option<String>,
}

/// POST /goals/{id}/start: a new chat working toward this open goal.
pub async fn start_for_goal(State(s): State<AppState>, Path(id): Path<i64>, body: Bytes) -> Answer {
    let req = if body.is_empty() { StartForGoalReq::default() } else { serde_json::from_slice(&body).unwrap_or_default() };
    sessions::start_for_goal(&s, id, &req.prompt, req.engine, req.model).await.map(Json)
}

/// DELETE /proposals/{id}
pub async fn dismiss_proposal(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    sessions::dismiss_proposal(&s, id).map(Json)
}

// ---------- goals ----------

/// GET /goals: goals with progress, and parked ideas.
pub async fn goals(State(s): State<AppState>) -> Answer {
    crate::app::goals::list(&s).map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewGoal {
    pub title: String,
    pub project: Option<String>,
    #[serde(default)]
    pub done_when: String,
    #[serde(default)]
    pub non_goals: String,
    /// A session that works toward it from now on.
    pub session: Option<String>,
    /// goal (default) | group
    pub kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionGoalReq {
    pub goal_id: Option<i64>,
}

/// POST /sessions/{id}/goal: link this session to an existing open goal (or unlink with goalId: null).
pub async fn set_session_goal(State(s): State<AppState>, Path(id): Path<String>, Json(r): Json<SetSessionGoalReq>) -> Answer {
    crate::app::goals::link_session(&s, &id, r.goal_id).map(Json)
}

/// POST /goals: a goal, or with `kind: "group"` a bucket for loose things.
pub async fn create_goal(State(s): State<AppState>, Json(r): Json<NewGoal>) -> Answer {
    if r.kind.as_deref() == Some("group") {
        return crate::app::goals::create_group(&s, r.project.as_deref(), &r.title).map(Json);
    }
    crate::app::goals::create(&s, r.project.as_deref(), &r.title, &r.done_when, &r.non_goals, r.session.as_deref()).map(Json)
}

/// GET /goals/{id}/events: the goal's log.
pub async fn goal_events(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    crate::app::goals::events(&s, id).map(Json)
}

#[derive(Deserialize, Default)]
pub struct ReopenReq {
    #[serde(default)]
    pub reason: String,
}

/// POST /goals/{id}/reopen {reason}: a bug after done brings the goal back.
pub async fn reopen_goal(State(s): State<AppState>, Path(id): Path<i64>, body: Bytes) -> Answer {
    let r: ReopenReq = serde_json::from_slice(&body).unwrap_or_default();
    crate::app::goals::reopen(&s, id, &r.reason).map(Json)
}

#[derive(Deserialize)]
pub struct MoveReq {
    /// task | proposal | parked
    pub kind: String,
    pub id: i64,
}

/// POST /goals/{id}/items {kind, id}: moves a task, step or parked idea into this goal or group.
pub async fn move_into_goal(State(s): State<AppState>, Path(id): Path<i64>, Json(r): Json<MoveReq>) -> Answer {
    crate::app::goals::move_into(&s, id, &r.kind, r.id).map(Json)
}

/// GET /brief?project=&goal=&only=&since=&all=&tldr=: Relie's state as `key: value` text lines (for agents).
pub async fn brief(State(s): State<AppState>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::response::Response {
    use axum::response::IntoResponse;
    match crate::app::brief::get(&s, &crate::app::brief::opts_from(&q)) {
        Ok(text) => ([(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response(),
        Err(e) => e.into_response(),
    }
}

/// GET /limits: every engine usage pool (claude, agy) with its status, remaining share and reset time.
pub async fn limits(State(s): State<AppState>) -> Answer {
    crate::app::limits::status(&s).map(Json)
}

/// POST /limits/refresh: re-reads agy usage now, then answers like GET /limits.
pub async fn refresh_limits(State(s): State<AppState>) -> Answer {
    crate::app::limits::refresh(&s).await.map(Json)
}

/// PATCH /goals/{id}: {title?, doneWhen?, nonGoals?, maxOpen?, autopilot?, status? (done | dropped | blocked | open), reason?}
pub async fn update_goal(State(s): State<AppState>, Path(id): Path<i64>, Json(r): Json<serde_json::Value>) -> Answer {
    crate::app::goals::update(&s, id, &r).map(Json)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PromoteReq {
    #[serde(default)]
    pub done_when: String,
    #[serde(default)]
    pub non_goals: String,
}

/// POST /proposals/{id}/goal: make this Decision a goal (it stays as the goal's first step).
pub async fn promote_proposal(State(s): State<AppState>, Path(id): Path<i64>, body: Bytes) -> Answer {
    let r: PromoteReq = serde_json::from_slice(&body).unwrap_or_default();
    crate::app::goals::promote_proposal(&s, id, &r.done_when, &r.non_goals).map(Json)
}

/// DELETE /parked/{id}
pub async fn dismiss_parked(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    crate::app::goals::dismiss_parked(&s, id).map(Json)
}

/// POST /autopilot/tick: run one pass of the goal autopilot now.
pub async fn autopilot_tick(State(s): State<AppState>) -> Answer {
    crate::app::autopilot::tick(&s).await.map(Json)
}

fn gate_err(e: String) -> super::Error {
    if e.starts_with("no proposal ") { super::Error::NotFound(e) } else { super::Error::Bad(e) }
}

/// GET /gates/{id}/diff: unified diff and file list for a commit gate proposal.
pub async fn gate_diff(State(s): State<AppState>, Path(id): Path<i64>) -> Answer {
    crate::app::gates::diff_for_proposal(&s, id).await.map(Json).map_err(gate_err)
}

#[derive(Deserialize, Default)]
pub struct GateCommitReq {
    pub message: Option<String>,
}

/// POST /gates/{id}/commit {message?}: commit the commit gate's files and re-run the gate pass.
pub async fn gate_commit(State(s): State<AppState>, Path(id): Path<i64>, body: Bytes) -> Answer {
    let req: GateCommitReq = if body.is_empty() { Default::default() } else { serde_json::from_slice(&body).unwrap_or_default() };
    crate::app::gates::commit_gate_proposal(&s, id, req.message).await.map(Json).map_err(gate_err)
}
