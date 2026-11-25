//! Bridges a native GPUI Ops surface with the local Relie server.
//!
//! - **Polling & initial sync** (`OpsCommand`, bridge -> Ops): polls `/api/goals`, `/api/sessions`,
//!   `/api/projects`, and `/api/approvals` on open, refresh, and a fallback interval, parsing them
//!   into small typed rows.
//! - **Live updates** (`/api/events` SSE): streams server-sent events into [`OpsCommand::SseEvent`]
//!   and refreshes the corresponding resource slices when goals, sessions, projects, or approvals
//!   change.
//! - **Actions out** (`OpsEvent`, Ops -> bridge): `Opened`, `Closed`, `Refresh`,
//!   `AnswerApproval` (`POST /api/approvals/{id}`), `CreateSession` (`POST /api/sessions`),
//!   `SendMessage` (`POST /api/sessions/{id}/messages`), and `SetSessionGoal`
//!   (`POST /api/sessions/{id}/goal`).
//!
//! These enums are the bridge-side protocol; this file stays free of GPUI and builds/tests on its
//! own (`cargo test -p relie-desktop --lib`).

use async_channel::{Receiver, Sender};
use island_gpui::ops_model::{
    CosmicApproval, CosmicBody, CosmicMoon, CosmicProposal, CosmicRing,
};
use island_gpui::PendingApproval;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const TOKEN_HEADER: &str = "x-relie-token";
/// Fallback polling interval while the Ops surface is active (SSE drives real-time updates).
const POLL_INTERVAL: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------------------------
// Protocol
// ---------------------------------------------------------------------------------------------

/// Something the Ops view asks the bridge to do.
#[derive(Debug, Clone, PartialEq)]
pub enum OpsEvent {
    /// The Ops view became visible: resume polling and refresh all state.
    Opened,
    /// The Ops view was hidden or dismissed: pause background polling.
    Closed,
    /// Force an immediate re-read of goals, sessions, projects, and approvals.
    Refresh,
    /// Answer a pending permission prompt or `AskUserQuestion`.
    AnswerApproval {
        id: String,
        allow: bool,
        answers: Option<Value>,
        message: Option<String>,
    },
    /// Start a new agent session (`POST /api/sessions`).
    CreateSession {
        prompt: String,
        engine: Option<String>,
        project: Option<String>,
    },
    /// Send a follow-up message to an existing session (`POST /api/sessions/{id}/messages`).
    SendMessage {
        session_id: String,
        prompt: String,
        queue: bool,
    },
    /// Link or unlink a session to/from a goal (`POST /api/sessions/{id}/goal`).
    SetSessionGoal {
        session_id: String,
        goal_id: Option<i64>,
    },
    /// Approve a pending proposal / Decision (`POST /api/proposals/{id}/approve`).
    ApproveProposal { id: i64 },
    /// Mark a goal done (`PATCH /api/goals/{id}` with `status: "done"`).
    CloseGoal { id: i64 },
    /// Close an agent session (`POST /api/sessions/{id}/close`).
    CloseSession { session_id: String },
    /// Rename a goal, session, or proposal short title (`PUT /api/titles/{kind}/{id}`).
    RenameTitle {
        kind: String,
        id: String,
        title: String,
    },
}

/// What the bridge pushes into the Ops view.
#[derive(Debug, Clone, PartialEq)]
pub enum OpsCommand {
    SetGoals(Vec<OpsGoalRow>),
    SetSessions(Vec<OpsSessionRow>),
    SetProjects(OpsProjects),
    SetApprovals(Vec<PendingApproval>),
    SetProposals(Vec<OpsProposalRow>),
    /// A live SSE notification from `/api/events`.
    SseEvent(OpsSseEvent),
    /// A new agent session started.
    SessionCreated { session_id: String, project: Option<String> },
    /// A follow-up message was delivered to a session.
    MessageSent { session_id: String },
    /// Transient status line.
    Note(String),
    /// Request failure.
    Error(String),
    /// Mark a finished session as seen so its green "done" indicator clears on the radar.
    MarkSeen { session_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsGoalRow {
    pub id: i64,
    pub title: String,
    pub short_title: Option<String>,
    pub status: String,
    pub kind: String,
    pub project: Option<String>,
    pub autopilot: bool,
    pub sessions: i64,
    pub live_sessions: i64,
    pub open_proposals: i64,
    pub gates: i64,
    pub tasks: i64,
    pub parked: i64,
    pub last_event_at: Option<String>,
    pub created_at: String,
    pub closed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsSessionRow {
    pub id: String,
    pub title: String,
    pub short_title: Option<String>,
    pub engine: String,
    pub status: String,
    pub project: Option<String>,
    pub goal_id: Option<i64>,
    pub last: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One pending proposal (next step, `[Done]`, `[Review]`, or gate) from `GET /api/proposals`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsProposalRow {
    pub id: i64,
    pub session: String,
    pub text: String,
    /// step | done | review | gate
    pub kind: String,
    pub title: String,
    pub short_title: Option<String>,
    pub project: Option<String>,
    pub engine: Option<String>,
    pub goal_id: Option<i64>,
    pub goal_title: Option<String>,
    pub group_id: Option<i64>,
    pub group_title: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpsProjects {
    pub projects: Vec<String>,
    pub archived: Vec<String>,
    pub activity: HashMap<String, String>,
}

/// Relevant `/api/events` SSE event kinds forwarded to the Ops view.
#[derive(Debug, Clone, PartialEq)]
pub enum OpsSseEvent {
    GoalsChanged,
    SessionsChanged,
    SessionUpdated { session: OpsSessionRow },
    ProjectsChanged,
    ApprovalsChanged,
    ProposalsChanged,
    BatchesChanged,
    TasksChanged,
    TitlesChanged,
    ClockChanged(Value),
    SessionLog { session_id: String, text: String },
}

// ---------------------------------------------------------------------------------------------
// Parsing & helpers (pure, unit-tested)
// ---------------------------------------------------------------------------------------------

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn non_empty_str(v: &Value, key: &str) -> Option<String> {
    str_field(v, key).filter(|s| !s.is_empty())
}

fn i64_field(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(0)
}

pub fn parse_goals(v: &Value) -> Vec<OpsGoalRow> {
    v.get("goals")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|g| {
                    Some(OpsGoalRow {
                        id: g.get("id")?.as_i64()?,
                        title: str_field(g, "title")?,
                        short_title: non_empty_str(g, "shortTitle"),
                        status: str_field(g, "status").unwrap_or_default(),
                        kind: str_field(g, "kind").unwrap_or_else(|| "goal".into()),
                        project: non_empty_str(g, "project"),
                        autopilot: g.get("autopilot").and_then(Value::as_bool).unwrap_or(false),
                        sessions: i64_field(g, "sessions"),
                        live_sessions: i64_field(g, "liveSessions"),
                        open_proposals: i64_field(g, "openProposals"),
                        gates: i64_field(g, "gates"),
                        tasks: i64_field(g, "tasks"),
                        parked: i64_field(g, "parked"),
                        last_event_at: non_empty_str(g, "lastEventAt"),
                        created_at: str_field(g, "createdAt").unwrap_or_default(),
                        closed_at: non_empty_str(g, "closedAt"),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_session(s: &Value) -> Option<OpsSessionRow> {
    Some(OpsSessionRow {
        id: str_field(s, "id")?,
        title: str_field(s, "title").unwrap_or_default(),
        short_title: non_empty_str(s, "shortTitle"),
        engine: str_field(s, "engine").unwrap_or_else(|| "claude".into()),
        status: str_field(s, "status").unwrap_or_default(),
        project: non_empty_str(s, "project"),
        goal_id: s.get("goalId").and_then(Value::as_i64),
        last: str_field(s, "last"),
        created_at: str_field(s, "createdAt").unwrap_or_default(),
        updated_at: str_field(s, "updatedAt").unwrap_or_default(),
    })
}

/// Open sessions, most recently updated first (ISO timestamps sort lexically).
pub fn parse_sessions(v: &Value) -> Vec<OpsSessionRow> {
    let mut rows: Vec<OpsSessionRow> = v
        .get("sessions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(parse_session)
                .filter(|s| s.status != "closed")
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    rows
}

fn string_list(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub fn parse_projects(v: &Value) -> OpsProjects {
    let activity = v
        .get("activity")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, val)| val.as_str().map(|ts| (k.clone(), ts.to_string())))
                .collect()
        })
        .unwrap_or_default();
    OpsProjects {
        projects: string_list(v, "projects"),
        archived: string_list(v, "archived"),
        activity,
    }
}

/// Reads `GET /api/approvals`, which is a bare array (or `{ approvals: [...] }`).
pub fn parse_approvals(v: &Value) -> Vec<PendingApproval> {
    let arr = v.get("approvals").unwrap_or(v);
    arr.as_array()
        .map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect())
        .unwrap_or_default()
}

/// Reads `GET /api/proposals` (`{ proposals: [...] }` or a bare array); rows without an id are skipped.
pub fn parse_proposals(v: &Value) -> Vec<OpsProposalRow> {
    let arr = v.get("proposals").unwrap_or(v);
    arr.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some(OpsProposalRow {
                        id: p.get("id")?.as_i64()?,
                        session: str_field(p, "session").unwrap_or_default(),
                        text: str_field(p, "text").unwrap_or_default(),
                        kind: non_empty_str(p, "kind").unwrap_or_else(|| "step".into()),
                        title: str_field(p, "title").unwrap_or_default(),
                        short_title: non_empty_str(p, "shortTitle"),
                        project: non_empty_str(p, "project"),
                        engine: non_empty_str(p, "engine"),
                        goal_id: p.get("goal").and_then(Value::as_i64),
                        goal_title: non_empty_str(p, "goalTitle"),
                        group_id: p.get("group").and_then(Value::as_i64),
                        group_title: non_empty_str(p, "groupTitle"),
                        created_at: str_field(p, "createdAt").unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Maps one `/api/events` SSE JSON payload into an [`OpsSseEvent`]; ignored events return `None`.
pub fn parse_sse_event(msg: &Value) -> Option<OpsSseEvent> {
    match msg.get("type")?.as_str()? {
        "goals" => Some(OpsSseEvent::GoalsChanged),
        "sessions" => Some(OpsSseEvent::SessionsChanged),
        "session" => match msg.get("session").and_then(parse_session) {
            Some(session) => Some(OpsSseEvent::SessionUpdated { session }),
            None => Some(OpsSseEvent::SessionsChanged),
        },
        "projects" => Some(OpsSseEvent::ProjectsChanged),
        "approvals" | "approval" => Some(OpsSseEvent::ApprovalsChanged),
        "proposals" => Some(OpsSseEvent::ProposalsChanged),
        "batches" => Some(OpsSseEvent::BatchesChanged),
        "tasks" => Some(OpsSseEvent::TasksChanged),
        "titles" => Some(OpsSseEvent::TitlesChanged),
        "clock" => Some(OpsSseEvent::ClockChanged(msg.clone())),
        "log" => Some(OpsSseEvent::SessionLog {
            session_id: str_field(msg, "session")?,
            text: str_field(msg, "text").unwrap_or_default(),
        }),
        _ => None,
    }
}

/// Percent-encodes one URL path segment (session ids, approval ids).
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn short_err(e: &reqwest::Error) -> String {
    let s = e.to_string();
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

fn split_sse_block(buf: &str) -> Option<(String, String)> {
    let normalized;
    let s = if buf.contains("\r\n") {
        normalized = buf.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        buf
    };
    let idx = s.find("\n\n")?;
    Some((s[..idx].to_string(), s[idx + 2..].to_string()))
}

fn parse_sse_data(block: &str) -> Option<String> {
    let mut data_lines = Vec::new();
    for line in block.lines() {
        if let Some(d) = line.strip_prefix("data:") {
            data_lines.push(d.trim_start().to_string());
        }
    }
    if data_lines.is_empty() {
        None
    } else {
        Some(data_lines.join("\n"))
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP client
// ---------------------------------------------------------------------------------------------

/// The Ops view's endpoints on the local Relie server (`x-relie-token` auth).
#[derive(Clone)]
pub struct OpsClient {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl OpsClient {
    pub fn new(port: u16, token: impl Into<String>) -> Self {
        Self::with_base(format!("http://127.0.0.1:{port}"), token)
    }

    pub fn with_base(base: impl Into<String>, token: impl Into<String>) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default();
        Self { http, base: base.into().trim_end_matches('/').to_string(), token: token.into() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api{path}", self.base)
    }

    async fn get(&self, path: &str) -> reqwest::Result<Value> {
        self.http
            .get(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }

    async fn post(&self, path: &str, body: Value) -> reqwest::Result<Value> {
        let resp = self
            .http
            .post(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await.unwrap_or(Value::Null))
    }

    async fn patch(&self, path: &str, body: Value) -> reqwest::Result<Value> {
        let resp = self
            .http
            .patch(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await.unwrap_or(Value::Null))
    }

    async fn put(&self, path: &str, body: Value) -> reqwest::Result<Value> {
        let resp = self
            .http
            .put(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.json().await.unwrap_or(Value::Null))
    }

    pub async fn goals(&self) -> reqwest::Result<Vec<OpsGoalRow>> {
        Ok(parse_goals(&self.get("/goals").await?))
    }

    pub async fn sessions(&self) -> reqwest::Result<Vec<OpsSessionRow>> {
        Ok(parse_sessions(&self.get("/sessions").await?))
    }

    pub async fn projects(&self) -> reqwest::Result<OpsProjects> {
        Ok(parse_projects(&self.get("/projects").await?))
    }

    pub async fn approvals(&self) -> reqwest::Result<Vec<PendingApproval>> {
        Ok(parse_approvals(&self.get("/approvals").await?))
    }

    pub async fn proposals(&self) -> reqwest::Result<Vec<OpsProposalRow>> {
        Ok(parse_proposals(&self.get("/proposals").await?))
    }

    /// `POST /api/proposals/{id}/approve` with an empty body (server defaults: same engine, no extra details).
    pub async fn approve_proposal(&self, id: i64) -> reqwest::Result<()> {
        self.post(&format!("/proposals/{id}/approve"), json!({})).await.map(|_| ())
    }

    /// `PATCH /api/goals/{id}` with `status: "done"`.
    pub async fn close_goal(&self, id: i64) -> reqwest::Result<()> {
        self.patch(&format!("/goals/{id}"), json!({ "status": "done" })).await.map(|_| ())
    }

    /// `POST /api/sessions/{id}/close`.
    pub async fn close_session(&self, session_id: &str) -> reqwest::Result<()> {
        let path = format!("/sessions/{}/close", encode_segment(session_id));
        self.post(&path, json!({})).await.map(|_| ())
    }

    pub async fn answer_approval(
        &self,
        id: &str,
        allow: bool,
        answers: Option<&Value>,
        message: Option<&str>,
    ) -> reqwest::Result<()> {
        let path = format!("/approvals/{}", encode_segment(id));
        self.post(&path, json!({ "allow": allow, "answers": answers, "message": message }))
            .await
            .map(|_| ())
    }

    /// `POST /api/sessions`; returns the new session's id and project.
    pub async fn create_session(
        &self,
        prompt: &str,
        engine: Option<&str>,
        project: Option<&str>,
    ) -> reqwest::Result<(String, Option<String>)> {
        let v = self
            .post("/sessions", json!({ "prompt": prompt, "engine": engine, "project": project }))
            .await?;
        let s = v.get("session").cloned().unwrap_or(Value::Null);
        Ok((str_field(&s, "id").unwrap_or_default(), non_empty_str(&s, "project")))
    }

    pub async fn send_message(&self, session_id: &str, prompt: &str, queue: bool) -> reqwest::Result<()> {
        let path = format!("/sessions/{}/messages", encode_segment(session_id));
        self.post(&path, json!({ "prompt": prompt, "queue": queue }))
            .await
            .map(|_| ())
    }

    pub async fn set_session_goal(&self, session_id: &str, goal_id: Option<i64>) -> reqwest::Result<()> {
        let path = format!("/sessions/{}/goal", encode_segment(session_id));
        self.post(&path, json!({ "goalId": goal_id })).await.map(|_| ())
    }

    /// `POST /api/titles/refresh` (202 Accepted, background).
    pub async fn refresh_titles(&self) -> reqwest::Result<()> {
        self.post("/titles/refresh", json!({})).await.map(|_| ())
    }

    /// `PUT /api/titles/{kind}/{id}` (`manual = 1`, or empty `title` clears).
    pub async fn rename_title(&self, kind: &str, id: &str, title: &str) -> reqwest::Result<()> {
        let ref_id = if kind == "goal" {
            id.strip_prefix("goal-").unwrap_or(id)
        } else {
            id
        };
        let path = format!("/titles/{}/{}", encode_segment(kind), encode_segment(ref_id));
        self.put(&path, json!({ "title": title })).await.map(|_| ())
    }
}

// ---------------------------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------------------------

/// Polls `/api/goals`, `/api/sessions`, `/api/projects`, `/api/approvals`, and `/api/proposals` in parallel,
/// and triggers a single background title refresh per pass.
async fn refresh_all(client: &OpsClient, out: &Sender<OpsCommand>) {
    let (goals, sessions, projects, approvals, proposals, _) = tokio::join!(
        client.goals(),
        client.sessions(),
        client.projects(),
        client.approvals(),
        client.proposals(),
        client.refresh_titles(),
    );
    if let Ok(g) = goals {
        let _ = out.try_send(OpsCommand::SetGoals(g));
    }
    if let Ok(s) = sessions {
        let _ = out.try_send(OpsCommand::SetSessions(s));
    }
    if let Ok(p) = projects {
        let _ = out.try_send(OpsCommand::SetProjects(p));
    }
    if let Ok(a) = approvals {
        let _ = out.try_send(OpsCommand::SetApprovals(a));
    }
    if let Ok(p) = proposals {
        let _ = out.try_send(OpsCommand::SetProposals(p));
    }
}

/// Re-reads goals, sessions, and proposals after an action that can change all three.
async fn refresh_goals_sessions_proposals(client: &OpsClient, out: &Sender<OpsCommand>) {
    let (goals, sessions, proposals) = tokio::join!(client.goals(), client.sessions(), client.proposals());
    if let Ok(g) = goals {
        let _ = out.try_send(OpsCommand::SetGoals(g));
    }
    if let Ok(s) = sessions {
        let _ = out.try_send(OpsCommand::SetSessions(s));
    }
    if let Ok(p) = proposals {
        let _ = out.try_send(OpsCommand::SetProposals(p));
    }
}

async fn handle_sse_block(block: &str, client: &OpsClient, out: &Sender<OpsCommand>) {
    let Some(data) = parse_sse_data(block) else { return };
    let Ok(val) = serde_json::from_str::<Value>(&data) else { return };
    handle_sse_value(&val, client, out).await;
}

async fn handle_sse_value(val: &Value, client: &OpsClient, out: &Sender<OpsCommand>) {
    let Some(ev) = parse_sse_event(val) else { return };
    let _ = out.try_send(OpsCommand::SseEvent(ev.clone()));
    match ev {
        OpsSseEvent::GoalsChanged => {
            if let Ok(g) = client.goals().await {
                let _ = out.try_send(OpsCommand::SetGoals(g));
            }
        }
        OpsSseEvent::SessionsChanged | OpsSseEvent::SessionUpdated { .. } => {
            if let Ok(s) = client.sessions().await {
                let _ = out.try_send(OpsCommand::SetSessions(s));
            }
        }
        OpsSseEvent::ProjectsChanged => {
            if let Ok(p) = client.projects().await {
                let _ = out.try_send(OpsCommand::SetProjects(p));
            }
        }
        OpsSseEvent::ApprovalsChanged => {
            if val.get("approvals").is_some_and(Value::is_array) {
                let _ = out.try_send(OpsCommand::SetApprovals(parse_approvals(val)));
            } else if let Ok(a) = client.approvals().await {
                let _ = out.try_send(OpsCommand::SetApprovals(a));
            }
        }
        OpsSseEvent::ProposalsChanged => {
            if let Ok(p) = client.proposals().await {
                let _ = out.try_send(OpsCommand::SetProposals(p));
            }
        }
        OpsSseEvent::TitlesChanged => {
            refresh_goals_sessions_proposals(client, out).await;
        }
        OpsSseEvent::BatchesChanged
        | OpsSseEvent::TasksChanged
        | OpsSseEvent::ClockChanged(_)
        | OpsSseEvent::SessionLog { .. } => {}
    }
}

async fn run_sse_loop(port: u16, token: String, client: OpsClient, out: Sender<OpsCommand>) {
    let http = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/events");

    loop {
        if out.is_closed() {
            break;
        }
        match http.get(&url).header(TOKEN_HEADER, &token).send().await {
            Ok(mut resp) if resp.status().is_success() => {
                let mut buf = String::new();
                while let Ok(Some(chunk)) = resp.chunk().await {
                    if out.is_closed() {
                        return;
                    }
                    buf.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some((block, rest)) = split_sse_block(&buf) {
                        handle_sse_block(&block, &client, &out).await;
                        buf = rest;
                    }
                }
            }
            _ => {}
        }
        if out.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Handles one Ops event. Requests run on their own tasks so a slow call never stalls the loop.
fn handle_event(ev: OpsEvent, client: &OpsClient, out: &Sender<OpsCommand>, active: &Arc<AtomicBool>) {
    let c = client.clone();
    let tx = out.clone();
    match ev {
        OpsEvent::Opened => {
            active.store(true, Ordering::Release);
            tauri::async_runtime::spawn(async move { refresh_all(&c, &tx).await });
        }
        OpsEvent::Closed => {
            active.store(false, Ordering::Release);
        }
        OpsEvent::Refresh => {
            tauri::async_runtime::spawn(async move { refresh_all(&c, &tx).await });
        }
        OpsEvent::AnswerApproval { id, allow, answers, message } => {
            tauri::async_runtime::spawn(async move {
                match c.answer_approval(&id, allow, answers.as_ref(), message.as_deref()).await {
                    Ok(()) => {
                        if let Ok(a) = c.approvals().await {
                            let _ = tx.try_send(OpsCommand::SetApprovals(a));
                        }
                    }
                    Err(e) => {
                        let _ = tx.try_send(OpsCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OpsEvent::CreateSession { prompt, engine, project } => {
            let prompt = prompt.trim().to_string();
            if prompt.is_empty() {
                return;
            }
            tauri::async_runtime::spawn(async move {
                match c.create_session(&prompt, engine.as_deref(), project.as_deref()).await {
                    Ok((session_id, project)) => {
                        let _ = tx.try_send(OpsCommand::SessionCreated { session_id, project });
                        if let Ok(s) = c.sessions().await {
                            let _ = tx.try_send(OpsCommand::SetSessions(s));
                        }
                    }
                    Err(e) => {
                        let _ = tx.try_send(OpsCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OpsEvent::SendMessage { session_id, prompt, queue } => {
            tauri::async_runtime::spawn(async move {
                let msg = match c.send_message(&session_id, &prompt, queue).await {
                    Ok(()) => OpsCommand::MessageSent { session_id },
                    Err(e) => OpsCommand::Error(short_err(&e)),
                };
                let _ = tx.try_send(msg);
            });
        }
        OpsEvent::SetSessionGoal { session_id, goal_id } => {
            tauri::async_runtime::spawn(async move {
                match c.set_session_goal(&session_id, goal_id).await {
                    Ok(()) => {
                        let (goals, sessions) = tokio::join!(c.goals(), c.sessions());
                        if let Ok(g) = goals {
                            let _ = tx.try_send(OpsCommand::SetGoals(g));
                        }
                        if let Ok(s) = sessions {
                            let _ = tx.try_send(OpsCommand::SetSessions(s));
                        }
                    }
                    Err(e) => {
                        let _ = tx.try_send(OpsCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OpsEvent::ApproveProposal { id } => {
            tauri::async_runtime::spawn(async move {
                match c.approve_proposal(id).await {
                    Ok(()) => refresh_goals_sessions_proposals(&c, &tx).await,
                    Err(e) => {
                        let _ = tx.try_send(OpsCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OpsEvent::CloseGoal { id } => {
            tauri::async_runtime::spawn(async move {
                match c.close_goal(id).await {
                    Ok(()) => refresh_goals_sessions_proposals(&c, &tx).await,
                    Err(e) => {
                        let _ = tx.try_send(OpsCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OpsEvent::CloseSession { session_id } => {
            tauri::async_runtime::spawn(async move {
                match c.close_session(&session_id).await {
                    Ok(()) => refresh_goals_sessions_proposals(&c, &tx).await,
                    Err(e) => {
                        let _ = tx.try_send(OpsCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OpsEvent::RenameTitle { kind, id, title } => {
            tauri::async_runtime::spawn(async move {
                match c.rename_title(&kind, &id, &title).await {
                    Ok(()) => refresh_goals_sessions_proposals(&c, &tx).await,
                    Err(e) => {
                        let _ = tx.try_send(OpsCommand::Error(short_err(&e)));
                    }
                }
            });
        }
    }
}

/// Spawns the Ops bridge tasks on Tauri's async runtime.
///
/// - `cmd_tx`: commands into the GPUI Ops view.
/// - `events`: events out of the GPUI Ops view; the event loop ends when this channel closes.
pub fn start_bridge(port: u16, token: String, cmd_tx: Sender<OpsCommand>, events: Receiver<OpsEvent>) {
    let client = OpsClient::new(port, token.clone());
    let active = Arc::new(AtomicBool::new(true));

    // 1. Initial state + periodic fallback poll while active.
    let poll_client = client.clone();
    let poll_tx = cmd_tx.clone();
    let poll_active = active.clone();
    tauri::async_runtime::spawn(async move {
        refresh_all(&poll_client, &poll_tx).await;
        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            if poll_tx.is_closed() {
                break;
            }
            if poll_active.load(Ordering::Acquire) {
                refresh_all(&poll_client, &poll_tx).await;
            }
        }
    });

    // 2. /api/events SSE stream -> OpsCommand.
    let sse_client = client.clone();
    let sse_tx = cmd_tx.clone();
    tauri::async_runtime::spawn(async move {
        run_sse_loop(port, token, sse_client, sse_tx).await;
    });

    // 3. OpsEvent -> HTTP API.
    tauri::async_runtime::spawn(async move {
        while let Ok(ev) = events.recv().await {
            handle_event(ev, &client, &cmd_tx, &active);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Bridge -> OpsView radar snapshot builder
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpsData {
    pub bodies: Vec<CosmicBody>,
    pub sectors: Vec<String>,
    pub unsorted_count: u32,
    pub any_running: bool,
}

#[derive(Debug, Clone, Default)]
pub struct OpsRadarState {
    pub goals: Vec<OpsGoalRow>,
    pub sessions: Vec<OpsSessionRow>,
    pub projects: OpsProjects,
    pub approvals: Vec<PendingApproval>,
    pub proposals: Vec<OpsProposalRow>,
    pub seen_initial_sessions: bool,
    pub prev_running: HashSet<String>,
    pub unseen: HashMap<String, u64>,
    pub approval_first_seen: HashMap<String, u64>,
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl OpsRadarState {
    pub fn apply(&mut self, cmd: OpsCommand) -> bool {
        match cmd {
            OpsCommand::SetGoals(g) => {
                self.goals = g;
                true
            }
            OpsCommand::SetSessions(s) => {
                let now = now_epoch_ms();
                let current_ids: HashSet<&str> = s.iter().map(|r| r.id.as_str()).collect();
                self.unseen.retain(|id, _| current_ids.contains(id.as_str()));
                if self.seen_initial_sessions {
                    for row in &s {
                        if row.status == "running" || row.status == "closed" {
                            self.unseen.remove(&row.id);
                        } else if row.status != "error" && self.prev_running.contains(&row.id) {
                            self.unseen.entry(row.id.clone()).or_insert(now);
                        }
                    }
                }
                self.seen_initial_sessions = true;
                self.prev_running = s
                    .iter()
                    .filter(|r| r.status == "running")
                    .map(|r| r.id.clone())
                    .collect();
                self.sessions = s;
                true
            }
            OpsCommand::SetProjects(p) => {
                self.projects = p;
                true
            }
            OpsCommand::SetApprovals(a) => {
                let now = now_epoch_ms();
                let current_ids: HashSet<&str> = a.iter().map(|ap| ap.id.as_str()).collect();
                self.approval_first_seen
                    .retain(|id, _| current_ids.contains(id.as_str()));
                for ap in &a {
                    self.approval_first_seen.entry(ap.id.clone()).or_insert(now);
                }
                self.approvals = a;
                true
            }
            OpsCommand::SetProposals(p) => {
                self.proposals = p;
                true
            }
            OpsCommand::MarkSeen { session_id } => self.unseen.remove(&session_id).is_some(),
            OpsCommand::SseEvent(_)
            | OpsCommand::SessionCreated { .. }
            | OpsCommand::MessageSent { .. }
            | OpsCommand::Note(_)
            | OpsCommand::Error(_) => false,
        }
    }

    pub fn build_ops_data(&self) -> OpsData {
        let archived: HashSet<String> = self
            .projects
            .archived
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let is_archived = |project: Option<&str>| -> bool {
            project
                .map(|p| archived.contains(&p.trim().to_ascii_lowercase()))
                .unwrap_or(false)
        };

        let approval_sessions: HashSet<&str> = self
            .approvals
            .iter()
            .filter_map(|a| a.session_id.as_deref())
            .filter(|s| !s.is_empty())
            .collect();

        let sectors: Vec<String> = self
            .projects
            .projects
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let mut bodies = Vec::new();
        let mut unsorted_count = 0u32;

        for g in &self.goals {
            if g.kind == "group" || g.status == "done" || g.status == "dropped" {
                continue;
            }
            if is_archived(g.project.as_deref()) {
                continue;
            }

            let mut own: Vec<&OpsSessionRow> = self
                .sessions
                .iter()
                .filter(|s| s.goal_id == Some(g.id) && s.status != "closed")
                .collect();
            own.sort_by(|a, b| {
                let score = |s: &OpsSessionRow| match s.status.as_str() {
                    "running" => 3u8,
                    "error" => 1,
                    _ => 0,
                };
                score(b)
                    .cmp(&score(a))
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });

            let moons: Vec<CosmicMoon> = own
                .iter()
                .take(6)
                .map(|s| build_moon(s, &self.unseen, &self.approvals, &self.approval_first_seen))
                .collect();

            let unseen = own
                .iter()
                .filter(|s| s.status != "running" && s.status != "error" && self.unseen.contains_key(&s.id))
                .count() as u32;
            let done_at = own
                .iter()
                .filter(|s| s.status != "running" && s.status != "error")
                .filter_map(|s| self.unseen.get(&s.id).copied())
                .max();

            let own_ids: HashSet<&str> = own.iter().map(|s| s.id.as_str()).collect();
            let has_approval = own.iter().any(|s| approval_sessions.contains(s.id.as_str()));
            let approval_requests: Vec<CosmicApproval> = self
                .approvals
                .iter()
                .filter(|a| a.session_id.as_deref().is_some_and(|id| own_ids.contains(id)))
                .map(build_approval)
                .collect();
            let approvals = approval_requests.len() as u32;
            let proposals: Vec<CosmicProposal> = self
                .proposals
                .iter()
                .filter(|p| p.goal_id == Some(g.id))
                .map(build_proposal)
                .collect();
            let summary = own
                .iter()
                .find_map(|s| s.last.as_deref().and_then(non_empty));
            let running = g.status == "working"
                || g.live_sessions > 0
                || moons.iter().any(|m| m.running);
            let needs_you = has_approval
                || matches!(g.status.as_str(), "waiting" | "blocked" | "reopened")
                || g.gates > 0
                || g.open_proposals > 0;

            let ring = if needs_you {
                CosmicRing::Now
            } else if running {
                CosmicRing::Run
            } else {
                CosmicRing::Idle
            };

            let project = g
                .project
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let sector = project.clone().unwrap_or_else(|| "Other".to_string());
            let title = g
                .short_title
                .as_deref()
                .and_then(non_empty)
                .unwrap_or_else(|| g.title.clone());
            let full_title = non_empty(&g.title);
            let label = project.unwrap_or_else(|| title.clone());
            let waiting_since = approval_requests
                .iter()
                .filter_map(|a| self.approval_first_seen.get(&a.id).copied())
                .min();

            bodies.push(CosmicBody {
                id: format!("goal-{}", g.id),
                label,
                title,
                full_title,
                ring,
                sector,
                angle: 0.0,
                radius: 0.0,
                color: ring_hex(ring).to_string(),
                running,
                unseen,
                locked: false,
                queue_rank: None,
                moons,
                done_at,
                wave: false,
                kind: if g.kind.is_empty() {
                    "goal".to_string()
                } else {
                    g.kind.clone()
                },
                status: g.status.clone(),
                summary,
                goal_id: Some(g.id),
                autopilot: g.autopilot,
                gates: count_u32(g.gates),
                open_proposals: count_u32(g.open_proposals),
                tasks: count_u32(g.tasks),
                parked: count_u32(g.parked),
                approvals,
                last_event_at: g.last_event_at.clone(),
                proposals,
                approval_requests,
                waiting_since,
            });
        }

        for s in &self.sessions {
            if s.goal_id.is_some() || s.status == "closed" {
                continue;
            }
            if is_archived(s.project.as_deref()) {
                continue;
            }

            let has_approval = approval_sessions.contains(s.id.as_str());
            let approval_requests: Vec<CosmicApproval> = self
                .approvals
                .iter()
                .filter(|a| a.session_id.as_deref() == Some(s.id.as_str()))
                .map(build_approval)
                .collect();
            let approvals = approval_requests.len() as u32;
            let proposals: Vec<CosmicProposal> = self
                .proposals
                .iter()
                .filter(|p| p.goal_id.is_none() && p.session == s.id)
                .map(build_proposal)
                .collect();
            let running = s.status == "running";
            let project = s
                .project
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_string);

            if !has_approval && !running && project.is_none() {
                unsorted_count = unsorted_count.saturating_add(1);
                continue;
            }

            let ring = if has_approval {
                CosmicRing::Now
            } else if running {
                CosmicRing::Run
            } else {
                CosmicRing::Idle
            };
            let sector = project.clone().unwrap_or_else(|| "Other".to_string());
            let title = s
                .short_title
                .as_deref()
                .and_then(non_empty)
                .unwrap_or_else(|| s.title.clone());
            let full_title = non_empty(&s.title);
            let label = project.unwrap_or_else(|| title.clone());
            let waiting_since = approval_requests
                .iter()
                .filter_map(|a| self.approval_first_seen.get(&a.id).copied())
                .min();

            let unseen_done = !running && s.status != "error" && self.unseen.contains_key(&s.id);
            let done_at = if unseen_done { self.unseen.get(&s.id).copied() } else { None };
            bodies.push(CosmicBody {
                id: s.id.clone(),
                label,
                title,
                full_title,
                ring,
                sector,
                angle: 0.0,
                radius: 0.0,
                color: ring_hex(ring).to_string(),
                running,
                unseen: u32::from(unseen_done),
                locked: false,
                queue_rank: None,
                moons: vec![build_moon(s, &self.unseen, &self.approvals, &self.approval_first_seen)],
                done_at,
                wave: false,
                kind: "session".to_string(),
                status: s.status.clone(),
                summary: s.last.as_deref().and_then(non_empty),
                goal_id: None,
                autopilot: false,
                gates: 0,
                open_proposals: 0,
                tasks: 0,
                parked: 0,
                approvals,
                last_event_at: non_empty(&s.updated_at),
                proposals,
                approval_requests,
                waiting_since,
            });
        }

        let any_running = bodies.iter().any(|b| b.running)
            || self.sessions.iter().any(|s| s.status == "running");

        OpsData {
            bodies,
            sectors,
            unsorted_count,
            any_running,
        }
    }
}

fn count_u32(v: i64) -> u32 {
    u32::try_from(v.max(0)).unwrap_or(u32::MAX)
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn build_proposal(p: &OpsProposalRow) -> CosmicProposal {
    let raw = if p.text.trim().is_empty() {
        p.title.clone()
    } else {
        p.text.clone()
    };
    let fallback = if p.title.trim().is_empty() {
        p.text.clone()
    } else {
        p.title.clone()
    };
    let title = p
        .short_title
        .as_deref()
        .and_then(non_empty)
        .unwrap_or(fallback);
    CosmicProposal {
        id: p.id,
        title,
        full_title: non_empty(&raw),
        kind: p.kind.clone(),
        waiting_since: parse_iso_ms(&p.created_at),
    }
}

fn build_approval(a: &PendingApproval) -> CosmicApproval {
    CosmicApproval {
        id: a.id.clone(),
        session: a.session_id.clone().unwrap_or_default(),
        tool: a.tool.clone().unwrap_or_default(),
        summary: a.label().to_string(),
    }
}

fn build_moon(
    s: &OpsSessionRow,
    unseen_map: &HashMap<String, u64>,
    approvals: &[PendingApproval],
    approval_first_seen: &HashMap<String, u64>,
) -> CosmicMoon {
    let running = s.status == "running";
    let error = s.status == "error";
    let title = s
        .short_title
        .as_deref()
        .and_then(non_empty)
        .unwrap_or_else(|| s.title.clone());
    let waiting_since = approvals
        .iter()
        .filter(|a| a.session_id.as_deref() == Some(s.id.as_str()))
        .filter_map(|a| approval_first_seen.get(&a.id).copied())
        .min();
    CosmicMoon {
        id: s.id.clone(),
        title,
        full_title: non_empty(&s.title),
        running,
        error,
        unseen: !running && !error && unseen_map.contains_key(&s.id),
        wave: false,
        engine: s.engine.clone(),
        status: s.status.clone(),
        last: s.last.as_deref().and_then(non_empty),
        updated_at: non_empty(&s.updated_at),
        waiting_since,
    }
}

/// Parses an RFC-3339 / ISO-8601 timestamp (e.g. `2026-11-24T20:12:00Z` or `+00:00`) into epoch ms.
fn parse_iso_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.len() < 19 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let min: i64 = s[14..16].parse().ok()?;
    let sec: i64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }

    let mut rest = &s[19..];
    let mut frac_ms: i64 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits: String = after_dot.chars().take_while(|c| c.is_ascii_digit()).collect();
        let consumed = digits.len();
        if !digits.is_empty() {
            let padded = format!("{digits:0<3}");
            frac_ms = padded[..3].parse().ok()?;
        }
        rest = &after_dot[consumed..];
    }

    let tz_offset_secs: i64 = if rest.is_empty() || rest == "Z" || rest == "z" {
        0
    } else if (rest.starts_with('+') || rest.starts_with('-')) && rest.len() >= 6 && rest.as_bytes()[3] == b':' {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let th: i64 = rest[1..3].parse().ok()?;
        let tm: i64 = rest[4..6].parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };

    // Howard Hinnant's days_from_civil (epoch 1970-01-01).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;

    let secs = days * 86400 + hour * 3600 + min * 60 + sec - tz_offset_secs;
    let ms = secs.saturating_mul(1000).saturating_add(frac_ms);
    u64::try_from(ms).ok()
}

fn ring_hex(ring: CosmicRing) -> &'static str {
    match ring {
        CosmicRing::Now => "#FB923C",
        CosmicRing::Run => "#38BDF8",
        CosmicRing::Idle => "#94A3B8",
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn parses_goals_with_counts_and_projects() {
        let g = parse_goals(&json!({ "goals": [
            {
                "id": 55,
                "title": "gpui migrations",
                "status": "working",
                "kind": "goal",
                "project": "Engineering",
                "autopilot": true,
                "sessions": 3,
                "liveSessions": 2,
                "openProposals": 1,
                "gates": 1,
                "tasks": 4,
                "parked": 2,
                "lastEventAt": "2026-11-24T12:00:00Z",
                "createdAt": "2026-11-24T10:00:00Z",
                "closedAt": null
            },
            {
                "id": 5,
                "title": "Loose",
                "status": "open",
                "kind": "group",
                "project": "",
                "autopilot": false
            }
        ] }));
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].id, 55);
        assert_eq!(g[0].project.as_deref(), Some("Engineering"));
        assert!(g[0].autopilot);
        assert_eq!(g[0].live_sessions, 2);
        assert_eq!(g[0].gates, 1);
        assert_eq!(g[1].kind, "group");
        assert_eq!(g[1].project, None);
    }

    #[test]
    fn parses_sessions_newest_first_without_closed() {
        let s = parse_sessions(&json!({ "sessions": [
            { "id": "a", "title": "A", "engine": "claude", "status": "idle", "createdAt": "2026-11-24T09:00:00Z", "updatedAt": "2026-11-24T10:00:00Z", "goalId": 55 },
            { "id": "b", "title": "B", "engine": "agy", "status": "running", "createdAt": "2026-11-24T11:00:00Z", "updatedAt": "2026-11-24T12:00:00Z", "last": "hi" },
            { "id": "c", "title": "C", "status": "closed", "updatedAt": "2026-11-24T13:00:00Z" }
        ] }));
        assert_eq!(s.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["b", "a"]);
        assert_eq!(s[1].goal_id, Some(55));
        assert_eq!(s[0].last.as_deref(), Some("hi"));
    }

    #[test]
    fn parses_projects_and_approvals() {
        let p = parse_projects(&json!({
            "projects": ["Engineering", "UNAD"],
            "archived": ["Old"],
            "activity": { "Engineering": "2026-11-24T12:00:00Z", "bad": 123 }
        }));
        assert_eq!(p.projects, vec!["Engineering", "UNAD"]);
        assert_eq!(p.archived, vec!["Old"]);
        assert_eq!(p.activity.get("Engineering").map(String::as_str), Some("2026-11-24T12:00:00Z"));
        assert!(!p.activity.contains_key("bad"));

        let a = parse_approvals(&json!([
            { "id": "ap-1", "session": "s1", "tool": "Write", "input": { "file_path": "a.rs" } }
        ]));
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, "ap-1");
        assert_eq!(a[0].tool.as_deref(), Some("Write"));
    }

    #[test]
    fn parses_sse_events_and_blocks() {
        assert_eq!(parse_sse_event(&json!({ "type": "goals" })), Some(OpsSseEvent::GoalsChanged));
        assert_eq!(parse_sse_event(&json!({ "type": "projects" })), Some(OpsSseEvent::ProjectsChanged));
        assert_eq!(parse_sse_event(&json!({ "type": "approvals" })), Some(OpsSseEvent::ApprovalsChanged));
        assert_eq!(parse_sse_event(&json!({ "type": "unknown" })), None);
        assert_eq!(
            parse_sse_event(&json!({ "type": "log", "session": "s1", "text": "done" })),
            Some(OpsSseEvent::SessionLog { session_id: "s1".into(), text: "done".into() })
        );

        let (block, rest) = split_sse_block("data: {\"type\":\"goals\"}\r\n\r\nnext").unwrap();
        assert_eq!(rest, "next");
        assert_eq!(parse_sse_data(&block).as_deref(), Some("{\"type\":\"goals\"}"));
    }

    /// One-shot fake server: answers each request by path and records `METHOD path token body` lines.
    fn fake_server(n: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for stream in listener.incoming().take(n) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                let (mut len, mut token) = (0usize, String::new());
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    let lower = h.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    if let Some(v) = lower.strip_prefix("x-relie-token:") {
                        token = v.trim().to_string();
                    }
                }
                let mut body = vec![0u8; len];
                reader.read_exact(&mut body).unwrap();
                seen.push(format!("{method} {path} {token} {}", String::from_utf8_lossy(&body)));
                let reply = match path.as_str() {
                    "/api/goals" => json!({ "goals": [{ "id": 55, "title": "gpui", "status": "working" }] }),
                    "/api/sessions" if method == "GET" => {
                        json!({ "sessions": [{ "id": "s1", "title": "T", "status": "running", "updatedAt": "2026-11-24T12:00:00Z" }] })
                    }
                    "/api/projects" => json!({ "projects": ["Engineering"] }),
                    "/api/approvals" => json!([{ "id": "ap-1", "session": "s1", "tool": "Bash", "input": {} }]),
                    "/api/proposals" => json!({ "proposals": [{ "id": 9, "session": "s1", "text": "next", "kind": "step" }] }),
                    "/api/sessions" if method == "POST" => json!({ "session": { "id": "s2", "project": "Engineering" } }),
                    _ => json!({ "ok": true }),
                }
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
            seen
        });
        (base, handle)
    }

    #[test]
    fn client_hits_the_right_endpoints() {
        let (base, server) = fake_server(8);
        let c = OpsClient::with_base(base, "t0k");
        tauri::async_runtime::block_on(async {
            assert_eq!(c.goals().await.unwrap()[0].id, 55);
            assert_eq!(c.sessions().await.unwrap()[0].id, "s1");
            assert_eq!(c.projects().await.unwrap().projects, vec!["Engineering"]);
            assert_eq!(c.approvals().await.unwrap()[0].id, "ap-1");
            c.answer_approval("ap-1", true, None, None).await.unwrap();
            let (id, project) = c.create_session("fix it", Some("claude"), Some("Engineering")).await.unwrap();
            assert_eq!((id.as_str(), project.as_deref()), ("s2", Some("Engineering")));
            c.send_message("s2", "and test it", true).await.unwrap();
            c.set_session_goal("s2", Some(55)).await.unwrap();
        });
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /api/goals t0k"));
        assert!(seen[1].starts_with("GET /api/sessions t0k"));
        assert!(seen[2].starts_with("GET /api/projects t0k"));
        assert!(seen[3].starts_with("GET /api/approvals t0k"));
        assert!(seen[4].starts_with("POST /api/approvals/ap-1 t0k"));
        assert!(seen[4].contains("\"allow\":true"));
        assert!(seen[5].starts_with("POST /api/sessions t0k"));
        assert!(seen[6].starts_with("POST /api/sessions/s2/messages t0k"));
        assert!(seen[7].starts_with("POST /api/sessions/s2/goal t0k"));
        assert!(seen[7].contains("\"goalId\":55"));
    }

    #[test]
    fn parses_proposals_and_skips_rows_without_id() {
        let p = parse_proposals(&json!({ "proposals": [
            { "id": 7, "session": "s1", "text": "[Immediate] wire it", "kind": "step", "title": "T",
              "project": "Engineering", "engine": "claude", "goal": 66, "goalTitle": "ui", "group": null,
              "groupTitle": null, "createdAt": "2026-11-24T12:00:00Z", "depth": 1 },
            { "id": 8, "session": "s2", "text": "done", "project": "" },
            { "session": "s3", "text": "no id" }
        ] }));
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].id, 7);
        assert_eq!(p[0].goal_id, Some(66));
        assert_eq!(p[0].goal_title.as_deref(), Some("ui"));
        assert_eq!(p[0].group_id, None);
        assert_eq!(p[0].project.as_deref(), Some("Engineering"));
        assert_eq!(p[1].kind, "step");
        assert_eq!(p[1].project, None);
        assert_eq!(parse_proposals(&json!([{ "id": 1 }])).len(), 1);
        assert_eq!(parse_sse_event(&json!({ "type": "proposals" })), Some(OpsSseEvent::ProposalsChanged));

        let mut state = OpsRadarState::default();
        assert!(state.apply(OpsCommand::SetProposals(p)));
        assert_eq!(state.proposals.len(), 2);
    }

    #[test]
    fn client_hits_proposal_and_close_endpoints() {
        let (base, server) = fake_server(4);
        let c = OpsClient::with_base(base, "t0k");
        tauri::async_runtime::block_on(async {
            assert_eq!(c.proposals().await.unwrap()[0].id, 9);
            c.approve_proposal(9).await.unwrap();
            c.close_goal(66).await.unwrap();
            c.close_session("s 1").await.unwrap();
        });
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /api/proposals t0k"));
        assert!(seen[1].starts_with("POST /api/proposals/9/approve t0k"));
        assert!(seen[2].starts_with("PATCH /api/goals/66 t0k"));
        assert!(seen[2].contains("\"status\":\"done\""));
        assert!(seen[3].starts_with("POST /api/sessions/s%201/close t0k"));
    }

    #[test]
    fn radar_state_maps_goals_sessions_and_unsorted() {
        let mut state = OpsRadarState::default();
        assert!(state.apply(OpsCommand::SetProjects(OpsProjects {
            projects: vec!["Engineering".into()],
            archived: vec!["Old".into()],
            activity: HashMap::new(),
        })));
        assert!(state.apply(OpsCommand::SetGoals(vec![
            OpsGoalRow {
                id: 55,
                title: "gpui".into(),
                short_title: None,
                status: "working".into(),
                kind: "goal".into(),
                project: Some("Engineering".into()),
                autopilot: false,
                sessions: 1,
                live_sessions: 1,
                open_proposals: 0,
                gates: 0,
                tasks: 0,
                parked: 0,
                last_event_at: None,
                created_at: String::new(),
                closed_at: None,
            },
            OpsGoalRow {
                id: 5,
                title: "Loose".into(),
                short_title: None,
                status: "open".into(),
                kind: "group".into(),
                project: None,
                autopilot: false,
                sessions: 0,
                live_sessions: 0,
                open_proposals: 0,
                gates: 0,
                tasks: 0,
                parked: 0,
                last_event_at: None,
                created_at: String::new(),
                closed_at: None,
            },
        ])));
        assert!(state.apply(OpsCommand::SetSessions(vec![
            OpsSessionRow {
                id: "s1".into(),
                title: "Run".into(),
                short_title: None,
                engine: "claude".into(),
                status: "running".into(),
                project: Some("Engineering".into()),
                goal_id: Some(55),
                last: None,
                created_at: String::new(),
                updated_at: "2026-11-24T12:00:00Z".into(),
            },
            OpsSessionRow {
                id: "s-unsorted".into(),
                title: "Idle".into(),
                short_title: None,
                engine: "claude".into(),
                status: "idle".into(),
                project: None,
                goal_id: None,
                last: None,
                created_at: String::new(),
                updated_at: "2026-11-24T11:00:00Z".into(),
            },
        ])));

        let data = state.build_ops_data();
        assert_eq!(data.sectors, vec!["Engineering"]);
        assert_eq!(data.bodies.len(), 1);
        assert_eq!(data.bodies[0].id, "goal-55");
        assert_eq!(data.bodies[0].ring, CosmicRing::Run);
        assert_eq!(data.bodies[0].moons.len(), 1);
        assert_eq!(data.unsorted_count, 1);
        assert!(data.any_running);
    }

    #[test]
    fn running_to_idle_marks_unseen_until_mark_seen() {
        let mut state = OpsRadarState::default();
        let running = OpsSessionRow {
            id: "s-1".into(),
            title: "Build".into(),
            short_title: None,
            engine: "claude".into(),
            status: "running".into(),
            project: Some("Relie".into()),
            goal_id: None,
            last: None,
            created_at: "".into(),
            updated_at: "".into(),
        };
        assert!(state.apply(OpsCommand::SetSessions(vec![running.clone()])));
        assert_eq!(state.build_ops_data().bodies[0].unseen, 0);

        let mut finished = running;
        finished.status = "idle".into();
        assert!(state.apply(OpsCommand::SetSessions(vec![finished])));
        let data = state.build_ops_data();
        assert_eq!(data.bodies[0].unseen, 1);
        assert!(data.bodies[0].done_at.is_some());
        assert!(data.bodies[0].moons[0].unseen);

        assert!(state.apply(OpsCommand::MarkSeen { session_id: "s-1".into() }));
        let data = state.build_ops_data();
        assert_eq!(data.bodies[0].unseen, 0);
        assert!(data.bodies[0].done_at.is_none());
        assert!(!data.bodies[0].moons[0].unseen);
    }

    #[test]
    fn build_ops_data_populates_body_and_moon_metadata() {
        let mut state = OpsRadarState::default();
        assert!(state.apply(OpsCommand::SetProjects(OpsProjects {
            projects: vec!["Engineering".into()],
            archived: vec![],
            activity: HashMap::new(),
        })));
        assert!(state.apply(OpsCommand::SetGoals(vec![OpsGoalRow {
            id: 64,
            title: "Inspector".into(),
            short_title: None,
            status: "waiting".into(),
            kind: "goal".into(),
            project: Some("Engineering".into()),
            autopilot: true,
            sessions: 2,
            live_sessions: 1,
            open_proposals: 2,
            gates: 1,
            tasks: 4,
            parked: 3,
            last_event_at: Some("2026-11-24T20:10:00Z".into()),
            created_at: "2026-11-24T19:00:00Z".into(),
            closed_at: None,
        }])));
        assert!(state.apply(OpsCommand::SetSessions(vec![
            OpsSessionRow {
                id: "sess-goal".into(),
                title: "Wire bridge".into(),
                short_title: None,
                engine: "gemini".into(),
                status: "running".into(),
                project: Some("Engineering".into()),
                goal_id: Some(64),
                last: Some("Populating metadata".into()),
                created_at: "2026-11-24T19:30:00Z".into(),
                updated_at: "2026-11-24T20:11:00Z".into(),
            },
            OpsSessionRow {
                id: "sess-solo".into(),
                title: "Quick fix".into(),
                short_title: None,
                engine: "codex".into(),
                status: "idle".into(),
                project: Some("Engineering".into()),
                goal_id: None,
                last: Some("Finished check".into()),
                created_at: "2026-11-24T18:00:00Z".into(),
                updated_at: "2026-11-24T18:30:00Z".into(),
            },
        ])));
        assert!(state.apply(OpsCommand::SetApprovals(vec![PendingApproval {
            id: "ap-1".into(),
            session_id: Some("sess-goal".into()),
            tool: Some("Bash".into()),
            summary: Some("Run cargo test".into()),
            prompt: None,
        }])));
        assert!(state.apply(OpsCommand::SetProposals(vec![
            OpsProposalRow {
                id: 11,
                session: "sess-goal".into(),
                text: "Verify build".into(),
                kind: "verify".into(),
                title: "Verify build".into(),
                short_title: None,
                project: Some("Engineering".into()),
                engine: Some("gemini".into()),
                goal_id: Some(64),
                goal_title: Some("Inspector".into()),
                group_id: None,
                group_title: None,
                created_at: "2026-11-24T20:12:00Z".into(),
            },
            OpsProposalRow {
                id: 12,
                session: "sess-other".into(),
                text: "Other goal step".into(),
                kind: "next".into(),
                title: "Other goal step".into(),
                short_title: None,
                project: Some("Engineering".into()),
                engine: None,
                goal_id: Some(99),
                goal_title: None,
                group_id: None,
                group_title: None,
                created_at: "2026-11-24T20:12:00Z".into(),
            },
        ])));

        let data = state.build_ops_data();
        assert_eq!(data.bodies.len(), 2);

        let goal = &data.bodies[0];
        assert_eq!(goal.id, "goal-64");
        assert_eq!(goal.kind, "goal");
        assert_eq!(goal.status, "waiting");
        assert_eq!(goal.summary.as_deref(), Some("Populating metadata"));
        assert_eq!(goal.goal_id, Some(64));
        assert!(goal.autopilot);
        assert_eq!(goal.gates, 1);
        assert_eq!(goal.open_proposals, 2);
        assert_eq!(goal.tasks, 4);
        assert_eq!(goal.parked, 3);
        assert_eq!(goal.approvals, 1);
        assert_eq!(goal.proposals.len(), 1);
        assert_eq!(goal.proposals[0].id, 11);
        assert_eq!(goal.proposals[0].title, "Verify build");
        assert_eq!(goal.proposals[0].kind, "verify");
        assert_eq!(goal.approval_requests.len(), 1);
        assert_eq!(goal.approval_requests[0].id, "ap-1");
        assert_eq!(goal.approval_requests[0].session, "sess-goal");
        assert_eq!(goal.approval_requests[0].tool, "Bash");
        assert_eq!(goal.approval_requests[0].summary, "Run cargo test");
        assert_eq!(goal.last_event_at.as_deref(), Some("2026-11-24T20:10:00Z"));
        assert_eq!(goal.moons[0].engine, "gemini");
        assert_eq!(goal.moons[0].status, "running");
        assert_eq!(goal.moons[0].last.as_deref(), Some("Populating metadata"));
        assert_eq!(goal.moons[0].updated_at.as_deref(), Some("2026-11-24T20:11:00Z"));

        let solo = &data.bodies[1];
        assert_eq!(solo.id, "sess-solo");
        assert_eq!(solo.kind, "session");
        assert_eq!(solo.status, "idle");
        assert_eq!(solo.summary.as_deref(), Some("Finished check"));
        assert_eq!(solo.goal_id, None);
        assert!(!solo.autopilot);
        assert_eq!(solo.gates, 0);
        assert_eq!(solo.open_proposals, 0);
        assert_eq!(solo.tasks, 0);
        assert_eq!(solo.parked, 0);
        assert_eq!(solo.approvals, 0);
        assert_eq!(solo.last_event_at.as_deref(), Some("2026-11-24T18:30:00Z"));
        assert_eq!(solo.moons[0].engine, "codex");
        assert_eq!(solo.moons[0].status, "idle");
        assert_eq!(solo.moons[0].last.as_deref(), Some("Finished check"));
        assert_eq!(solo.moons[0].updated_at.as_deref(), Some("2026-11-24T18:30:00Z"));
    }

    #[test]
    fn maps_short_title_raw_full_title_proposal_created_at_and_approval_first_seen() {
        let mut state = OpsRadarState::default();
        let goals = parse_goals(&json!({ "goals": [{
            "id": 70,
            "title": "Very long raw goal prompt that should go into full_title",
            "shortTitle": "Triage-first Ops UI",
            "status": "working",
            "kind": "goal",
            "project": "Engineering"
        }] }));
        let sessions = parse_sessions(&json!({ "sessions": [{
            "id": "s-short",
            "title": "Long raw session prompt",
            "shortTitle": "Wire API titles",
            "engine": "claude",
            "status": "running",
            "project": "Engineering",
            "goalId": 70,
            "updatedAt": "2026-11-25T10:00:00Z"
        }] }));
        let proposals = parse_proposals(&json!({ "proposals": [{
            "id": 9,
            "session": "s-short",
            "text": "Long raw proposal text for the user",
            "shortTitle": "Short proposal",
            "title": "Long raw session prompt",
            "kind": "step",
            "goal": 70,
            "createdAt": "2026-11-25T10:00:00Z"
        }] }));
        assert!(state.apply(OpsCommand::SetGoals(goals)));
        assert!(state.apply(OpsCommand::SetSessions(sessions)));
        assert!(state.apply(OpsCommand::SetProposals(proposals)));
        assert!(state.apply(OpsCommand::SetApprovals(vec![PendingApproval {
            id: "ap-9".into(),
            session_id: Some("s-short".into()),
            tool: Some("Bash".into()),
            summary: Some("Run tests".into()),
            prompt: None,
        }])));
        let first_seen = *state.approval_first_seen.get("ap-9").expect("approval stamped");

        let data = state.build_ops_data();
        let body = &data.bodies[0];
        assert_eq!(body.title, "Triage-first Ops UI");
        assert_eq!(body.full_title.as_deref(), Some("Very long raw goal prompt that should go into full_title"));
        assert_eq!(body.waiting_since, Some(first_seen));
        assert_eq!(body.moons[0].title, "Wire API titles");
        assert_eq!(body.moons[0].full_title.as_deref(), Some("Long raw session prompt"));
        assert_eq!(body.moons[0].waiting_since, Some(first_seen));
        assert_eq!(body.proposals[0].title, "Short proposal");
        assert_eq!(body.proposals[0].full_title.as_deref(), Some("Long raw proposal text for the user"));
        assert_eq!(body.proposals[0].waiting_since, parse_iso_ms("2026-11-25T10:00:00Z"));
        assert!(body.proposals[0].waiting_since.is_some());
        assert_eq!(parse_sse_event(&json!({ "type": "titles" })), Some(OpsSseEvent::TitlesChanged));
    }

    #[tokio::test]
    async fn refresh_all_triggers_titles_refresh_once_and_rename_title_puts() {
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let seen_srv = seen.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() || req_line.is_empty() {
                    break;
                }
                let parts: Vec<&str> = req_line.split_whitespace().collect();
                let (method, path) = (parts.first().copied().unwrap_or(""), parts.get(1).copied().unwrap_or(""));
                let mut content_len = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                seen_srv.lock().unwrap().push((format!("{method} {path}"), String::from_utf8_lossy(&body).into_owned()));

                let (status, resp_body) = match (method, path) {
                    ("GET", "/api/goals") => ("200 OK", r#"{"goals":[]}"#),
                    ("GET", "/api/sessions") => ("200 OK", r#"{"sessions":[]}"#),
                    ("GET", "/api/projects") => ("200 OK", r#"{"projects":[],"archived":[],"activity":{}}"#),
                    ("GET", "/api/approvals") => ("200 OK", r#"[]"#),
                    ("GET", "/api/proposals") => ("200 OK", r#"{"proposals":[]}"#),
                    ("POST", "/api/titles/refresh") => ("202 Accepted", r#"{"ok":true}"#),
                    ("PUT", "/api/titles/goal/70") => ("200 OK", r#"{"ok":true}"#),
                    _ => ("404 Not Found", "{}"),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });

        let client = OpsClient::with_base(format!("http://{addr}"), "tok");
        let (tx, _rx) = async_channel::unbounded();
        refresh_all(&client, &tx).await;
        client.rename_title("goal", "goal-70", "Short Name").await.unwrap();

        let recorded = seen.lock().unwrap();
        let refresh_count = recorded.iter().filter(|(req, _)| req == "POST /api/titles/refresh").count();
        assert_eq!(refresh_count, 1);
        assert!(recorded.iter().any(|(req, body)| req == "PUT /api/titles/goal/70" && body.contains("Short Name")));
    }
}
