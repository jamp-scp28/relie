//! Use cases: what Relie does. Calls domain rules and infra adapters; knows nothing about HTTP or Telegram.
pub mod approvals;
pub mod autopilot;
pub mod batches;
pub mod clock;
pub mod connections;
pub mod files;
pub mod brief;
pub mod calc;
pub mod dedup;
pub mod gates;
pub mod goals;
pub mod guide;
pub mod jobs;
pub mod launchpad;
pub mod learned_skills;
pub mod library;
pub mod limits;
pub mod links;
pub mod mcp;
pub mod models;
pub mod narration;
pub mod tool_catalog;
pub mod notes;
pub mod plugins;
pub mod reflex;
pub mod relie_tools;
pub mod review;
pub mod routines;
pub mod screen;
pub mod settings;
pub mod sessions;
pub mod study;
pub mod surfaces;
pub mod talking;
pub mod talking_memory;
pub mod tasks;
pub mod titles;
pub mod voice;

use parking_lot::Mutex;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, RwLock},
};
use tokio::sync::{broadcast, oneshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    UserStop,
    Redirect,
}

#[derive(Clone)]
pub struct AppState {
    pub ws: PathBuf,
    // ponytail: one connection behind a mutex; fine for a single local user, pool it if it ever serves many.
    pub db: Arc<Mutex<rusqlite::Connection>>,
    /// Sessions with a live CLI process → stop signal (taken once a stop was sent).
    pub procs: Arc<Mutex<HashMap<String, Option<oneshot::Sender<StopReason>>>>>,
    /// Queued follow-up prompts per session (run in order when a turn finishes).
    pub queues: Arc<Mutex<HashMap<String, VecDeque<String>>>>,
    /// JSON lines fanned out to every event listener (the UI's SSE stream).
    pub events: broadcast::Sender<String>,
    /// Bounded SSE replay ring + id-tagged broadcast for `Last-Event-ID` reconnects.
    pub sse: crate::infra::sse_ring::SseBus,
    /// MCP servers (Jira, Gmail, ...) claude agents may use; discovered at startup.
    pub mcp: Arc<RwLock<Vec<String>>>,
    /// The API's port and launch token (random per start; api/http/guard.rs).
    pub port: u16,
    pub token: Arc<str>,
    /// Token handed to agents and the tools they run (RELIE_TOKEN, relie-backend MCP header). Random per start and
    /// never written to disk; guard.rs limits it to /api/mcp/* and the non-privileged routes plugins call.
    pub agent_token: Arc<str>,
    /// workspace/settings.json, kept in memory (app::settings saves changes).
    pub settings: Arc<RwLock<crate::domain::settings::Settings>>,
    /// Agents' open questions (permission prompts, AskUserQuestion), waiting for the user (app::approvals).
    pub approvals: Arc<Mutex<HashMap<String, approvals::Pending>>>,
    /// Ephemeral live ACP activity & 3-bullet smart summaries per session.
    pub activity: Arc<Mutex<HashMap<String, crate::domain::activity::TurnActivity>>>,
}

/// Broadcasts an event to the UI. No listeners is fine.
pub fn emit(s: &AppState, v: Value) {
    let line = v.to_string();
    s.sse.publish(line.clone());
    let _ = s.events.send(line);
}

/// Records a formatted log line into `s.activity` and emits `{"type":"log",...}` + `session_activity` if changed.
pub fn emit_session_log(s: &AppState, session_id: &str, text: impl Into<String>) {
    let text = text.into();
    if text.trim().is_empty() {
        return;
    }
    let changed = {
        let mut map = s.activity.lock();
        let act = map.entry(session_id.to_string()).or_default();
        act.push_log(text.clone());
        act.take_if_changed()
    };
    emit(s, serde_json::json!({ "type": "log", "session": session_id, "text": text }));
    if let Some(snap) = changed {
        emit(s, serde_json::json!({ "type": "session_activity", "session": session_id, "activity": snap }));
    }
}

/// Emits `session_activity` if the session's 3-bullet summary, changed files, or active step changed.
pub fn emit_activity_if_changed(s: &AppState, session_id: &str, snap: Option<crate::domain::activity::SessionActivitySnapshot>) {
    if let Some(snap) = snap {
        emit(s, serde_json::json!({ "type": "session_activity", "session": session_id, "activity": snap }));
    }
}

/// Why a use case failed. The HTTP layer maps each kind to a status code; Telegram just shows the message.
#[derive(Debug)]
pub enum Error {
    Bad(String),
    NotFound(String),
    Conflict(String),
    Unauthorized(String),
    Timeout(String),
    Unprocessable(String),
    /// Something this PC talks to (Google, Telegram, a CLI) failed.
    Upstream(String),
    Internal(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use Error::*;
        let (Bad(m) | NotFound(m) | Conflict(m) | Unauthorized(m) | Timeout(m) | Unprocessable(m) | Upstream(m) | Internal(m)) = self;
        f.write_str(m)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn e500(e: impl std::fmt::Display) -> Error {
    Error::Internal(e.to_string())
}

pub fn e502(e: impl std::fmt::Display) -> Error {
    Error::Upstream(e.to_string())
}

pub fn bad(msg: impl Into<String>) -> Error {
    Error::Bad(msg.into())
}
