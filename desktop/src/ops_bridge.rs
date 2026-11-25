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
use island_gpui::ops_model::{CosmicBody, CosmicMoon, CosmicRing};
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
}

/// What the bridge pushes into the Ops view.
#[derive(Debug, Clone, PartialEq)]
pub enum OpsCommand {
    SetGoals(Vec<OpsGoalRow>),
    SetSessions(Vec<OpsSessionRow>),
    SetProjects(OpsProjects),
    SetApprovals(Vec<PendingApproval>),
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
    pub engine: String,
    pub status: String,
    pub project: Option<String>,
    pub goal_id: Option<i64>,
    pub last: Option<String>,
    pub created_at: String,
    pub updated_at: String,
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
}

// ---------------------------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------------------------

/// Polls `/api/goals`, `/api/sessions`, `/api/projects`, and `/api/approvals` in parallel.
async fn refresh_all(client: &OpsClient, out: &Sender<OpsCommand>) {
    let (goals, sessions, projects, approvals) = tokio::join!(
        client.goals(),
        client.sessions(),
        client.projects(),
        client.approvals(),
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
        OpsSseEvent::ProposalsChanged
        | OpsSseEvent::BatchesChanged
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
    pub seen_initial_sessions: bool,
    pub prev_running: HashSet<String>,
    pub unseen: HashMap<String, u64>,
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
                self.approvals = a;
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
                .map(|s| build_moon(s, &self.unseen))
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
            let approvals = self
                .approvals
                .iter()
                .filter(|a| a.session_id.as_deref().is_some_and(|id| own_ids.contains(id)))
                .count() as u32;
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
            let label = project.unwrap_or_else(|| g.title.clone());

            bodies.push(CosmicBody {
                id: format!("goal-{}", g.id),
                label,
                title: g.title.clone(),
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
                proposals: Vec::new(),
                approval_requests: Vec::new(),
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
            let approvals = self
                .approvals
                .iter()
                .filter(|a| a.session_id.as_deref() == Some(s.id.as_str()))
                .count() as u32;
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
            let label = project.unwrap_or_else(|| s.title.clone());

            let unseen_done = !running && s.status != "error" && self.unseen.contains_key(&s.id);
            let done_at = if unseen_done { self.unseen.get(&s.id).copied() } else { None };
            bodies.push(CosmicBody {
                id: s.id.clone(),
                label,
                title: s.title.clone(),
                ring,
                sector,
                angle: 0.0,
                radius: 0.0,
                color: ring_hex(ring).to_string(),
                running,
                unseen: u32::from(unseen_done),
                locked: false,
                queue_rank: None,
                moons: vec![build_moon(s, &self.unseen)],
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
                proposals: Vec::new(),
                approval_requests: Vec::new(),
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

fn build_moon(s: &OpsSessionRow, unseen_map: &HashMap<String, u64>) -> CosmicMoon {
    let running = s.status == "running";
    let error = s.status == "error";
    CosmicMoon {
        id: s.id.clone(),
        title: s.title.clone(),
        running,
        error,
        unseen: !running && !error && unseen_map.contains_key(&s.id),
        wave: false,
        engine: s.engine.clone(),
        status: s.status.clone(),
        last: s.last.as_deref().and_then(non_empty),
        updated_at: non_empty(&s.updated_at),
    }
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
            summary: None,
            prompt: None,
        }])));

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
}
