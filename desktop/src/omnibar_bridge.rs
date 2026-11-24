//! Bridges the native GPUI Omnibar with the local Relie server and the island's dictation recorder.
//!
//! - **Data in** (`OmnibarCommand`, bridge -> Omnibar): `/api/projects`, `/api/links`, `/api/services`,
//!   `/api/library`, `/api/shortcuts`, `/api/skills`, `/api/models`, `/api/settings`, `/api/goals`,
//!   `/api/sessions` and lazy `/api/links/{name}/files`, parsed into small typed rows.
//! - **Actions out** (`OmnibarEvent`, Omnibar -> bridge): `POST /api/sessions` (new agent),
//!   `POST /api/sessions/{id}/messages` (follow-up), `POST /api/tasks` (`/remind`), `PATCH /api/settings`
//!   (engine / model pickers) and `Ctrl+D` dictation through [`DictationRecorder`].
//! - **Open / prefill**: [`open_channel`] returns a cloneable [`OmnibarOpener`] (global hotkey, tray,
//!   island) whose requests the bridge forwards as [`OmnibarCommand::Open`] after refreshing stale data.
//!
//! These enums are the bridge-side protocol. The GPUI `omnibar_model` keeps its own state types; the
//! loop wiring maps between them, so this file stays free of GPUI and builds/tests on its own.

use crate::island_audio::{DictationRecorder, TtsPlayer};
use async_channel::{Receiver, Sender};
use island_gpui::{IslandCommand, VoicePhase};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN_HEADER: &str = "x-relie-token";
/// Autocomplete sources (links, services, library, shortcuts, skills, models) older than this are
/// re-read when the Omnibar opens; projects, goals and sessions are re-read on every open.
const SOURCES_TTL: Duration = Duration::from_secs(60);
/// Pasted/typed prompts above this many characters get a size indicator in the Omnibar.
pub const LONG_PROMPT_CHARS: usize = 6000;

// ---------------------------------------------------------------------------------------------
// Protocol
// ---------------------------------------------------------------------------------------------

/// Something the Omnibar asks the bridge to do.
#[derive(Debug, Clone, PartialEq)]
pub enum OmnibarEvent {
    /// The window became visible: refresh projects/goals/sessions (and sources when stale).
    Opened,
    /// The window was hidden or dismissed (cancels a live dictation).
    Closed,
    /// Force a full re-read (e.g. the project picker opened).
    Refresh,
    /// `@link/` was typed: load that linked folder's files once.
    NeedLinkFiles { link: String },
    /// Enter on a plain prompt: start a new agent session.
    Submit { prompt: String, engine: Option<String>, project: Option<String> },
    /// `/remind …` already parsed by the model: straight to the Priorities board, no agent.
    Remind { title: String, due: String, due_time: Option<String> },
    /// A follow-up for a live session picked from the quick-search rows.
    FollowUp { session_id: String, prompt: String, queue: bool },
    /// Engine picker (`claude` / `agy`).
    SetEngine(String),
    /// Model picker for one engine.
    SetModel { engine: String, model: String },
    /// Pasted image bytes to upload to `/api/attachments`.
    UploadImage { mime: String, bytes: Vec<u8> },
    /// `Ctrl+D` tap / mic button.
    DictationToggle,
    /// Hold-to-speak press.
    DictationStart,
    /// Hold-to-speak release: transcribes if a recording is live.
    DictationStop,
    /// Escape while listening.
    DictationCancel,
}

/// Dictation state as the Omnibar's mic button shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationPhase {
    Idle,
    Listening,
    Transcribing,
}

/// What the bridge pushes into the Omnibar.
#[derive(Debug, Clone, PartialEq)]
pub enum OmnibarCommand {
    /// Show the window, optionally appending text to the input (a `p:` tag replaces an existing one;
    /// that rule lives in the model).
    Open { prefill: Option<String> },
    /// Append text to the input without changing visibility.
    Prefill(String),
    SetSources(OmnibarSources),
    SetProjects(Vec<String>),
    SetLinkFiles { link: String, files: Vec<String> },
    SetModels(ModelCatalog),
    SetEngineState(EngineState),
    SetGoals(Vec<GoalRow>),
    SetSessions(Vec<SessionRow>),
    /// A new agent session started (the Omnibar clears and hides).
    Submitted { session_id: String, project: Option<String> },
    /// A follow-up was delivered to a session.
    FollowUpSent { session_id: String },
    /// Uploaded pasted image reference (`[image: downloads/attachments/...]`) to insert.
    InsertPiece(String),
    /// Transient status line ("Reminder set: …").
    Note(String),
    /// Request failure shown under the input.
    Error(String),
    Dictation(DictationPhase),
    /// Microphone level 0..1 while listening.
    DictationLevel(f32),
    /// Transcribed text to append to the input.
    DictationText(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub hint: String,
    pub insert: String,
}

/// `@`, `library` and `/` autocomplete sources, same as the web Omnibar's `Sources`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OmnibarSources {
    pub links: Vec<String>,
    pub services: Vec<String>,
    pub files: Vec<String>,
    /// `/remind` plus launchpad prompt shortcuts.
    pub commands: Vec<Suggestion>,
    pub skills: Vec<Suggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelCatalog {
    pub claude: Vec<ModelOption>,
    pub agy: Vec<ModelOption>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineState {
    pub engine: String,
    pub claude_model: String,
    pub agy_model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalRow {
    pub id: i64,
    pub title: String,
    pub status: String,
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    pub engine: String,
    pub status: String,
    pub project: Option<String>,
    pub goal_id: Option<i64>,
    pub last: Option<String>,
    pub updated_at: String,
}

// ---------------------------------------------------------------------------------------------
// Open / prefill channel
// ---------------------------------------------------------------------------------------------

/// A request to show the Omnibar, from the hotkey, the tray or another surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenRequest {
    Open { prefill: Option<String> },
    Prefill(String),
}

/// Cloneable handle any thread can use to open or prefill the Omnibar. Never blocks.
#[derive(Clone)]
pub struct OmnibarOpener {
    tx: Sender<OpenRequest>,
}

impl OmnibarOpener {
    pub fn open(&self) -> bool {
        self.tx.try_send(OpenRequest::Open { prefill: None }).is_ok()
    }

    pub fn open_with(&self, text: impl Into<String>) -> bool {
        let text = text.into();
        let prefill = (!text.trim().is_empty()).then_some(text);
        self.tx.try_send(OpenRequest::Open { prefill }).is_ok()
    }

    pub fn prefill(&self, text: impl Into<String>) -> bool {
        self.tx.try_send(OpenRequest::Prefill(text.into())).is_ok()
    }
}

/// The opener and the receiver [`start_bridge`] consumes. Bounded so a stuck UI can't grow it.
pub fn open_channel() -> (OmnibarOpener, Receiver<OpenRequest>) {
    let (tx, rx) = async_channel::bounded(32);
    (OmnibarOpener { tx }, rx)
}

// ---------------------------------------------------------------------------------------------
// Parsing (pure, unit-tested)
// ---------------------------------------------------------------------------------------------

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn names(v: &Value, list: &str, key: &str) -> Vec<String> {
    v.get(list)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| str_field(x, key)).collect())
        .unwrap_or_default()
}

/// The five autocomplete responses into one [`OmnibarSources`] (missing/failed parts stay empty).
pub fn parse_sources(links: &Value, services: &Value, library: &Value, shortcuts: &Value, skills: &Value) -> OmnibarSources {
    let mut commands =
        vec![Suggestion { label: "/remind".into(), hint: "reminder, no agent".into(), insert: "/remind".into() }];
    if let Some(list) = shortcuts.get("shortcuts").and_then(Value::as_array) {
        commands.extend(list.iter().filter(|x| x.get("kind").and_then(Value::as_str) == Some("prompt")).filter_map(|x| {
            Some(Suggestion {
                label: format!("/{}", str_field(x, "label")?),
                hint: "launchpad".into(),
                insert: str_field(x, "value")?,
            })
        }));
    }
    let skills = skills
        .get("skills")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let name = str_field(x, "name")?;
                    let plugin = str_field(x, "plugin").unwrap_or_default();
                    let only_you = x.get("userOnly").and_then(Value::as_bool).unwrap_or(false);
                    Some(Suggestion {
                        label: format!("/{name}"),
                        hint: format!("skill · {plugin}{}", if only_you { " · only you" } else { "" }),
                        insert: format!("/{name}"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    OmnibarSources {
        links: names(links, "links", "name"),
        services: names(services, "services", "alias"),
        files: names(library, "documents", "path"),
        commands,
        skills,
    }
}

pub fn parse_projects(v: &Value) -> Vec<String> {
    v.get("projects")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub fn parse_link_files(v: &Value) -> Vec<String> {
    names(v, "files", "path")
}

pub fn parse_models(v: &Value) -> ModelCatalog {
    let list = |key: &str| {
        v.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|m| {
                        let id = str_field(m, "id")?;
                        let label = str_field(m, "label").unwrap_or_else(|| id.clone());
                        Some(ModelOption { id, label })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    ModelCatalog { claude: list("claude"), agy: list("agy") }
}

pub fn parse_engine_state(settings: &Value) -> EngineState {
    // `/api/settings` (GET and PATCH) wraps the struct under `"settings"`.
    let inner = settings.get("settings").filter(|v| v.is_object()).unwrap_or(settings);
    EngineState {
        engine: str_field(inner, "engine").unwrap_or_else(|| "claude".into()),
        claude_model: str_field(inner, "claudeModel").unwrap_or_default(),
        agy_model: str_field(inner, "agyModel").unwrap_or_default(),
    }
}

/// Open goals only (closed/done ones aren't quick-search targets).
pub fn parse_goals(v: &Value) -> Vec<GoalRow> {
    v.get("goals")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|g| {
                    let status = str_field(g, "status").unwrap_or_default();
                    if str_field(g, "kind").as_deref() == Some("group")
                        || matches!(status.as_str(), "done" | "closed" | "dropped")
                    {
                        return None;
                    }
                    Some(GoalRow {
                        id: g.get("id")?.as_i64()?,
                        title: str_field(g, "title")?,
                        status,
                        project: str_field(g, "project").filter(|p| !p.is_empty()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Sessions, most recently updated first (ISO timestamps sort lexically).
pub fn parse_sessions(v: &Value) -> Vec<SessionRow> {
    let mut rows: Vec<SessionRow> = v
        .get("sessions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    Some(SessionRow {
                        id: str_field(s, "id")?,
                        title: str_field(s, "title").unwrap_or_default(),
                        engine: str_field(s, "engine").unwrap_or_else(|| "claude".into()),
                        status: str_field(s, "status").unwrap_or_default(),
                        project: str_field(s, "project").filter(|p| !p.is_empty()),
                        goal_id: s.get("goalId").and_then(Value::as_i64),
                        last: str_field(s, "last"),
                        updated_at: str_field(s, "updatedAt").unwrap_or_default(),
                    })
                })
                .filter(|s| s.status != "closed")
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    rows
}

/// `POST /api/tasks` body for a parsed reminder (priority 2, like the web Omnibar).
pub fn reminder_body(title: &str, due: &str, due_time: Option<&str>) -> Value {
    json!({ "title": title, "due": due, "dueTime": due_time, "priority": 2 })
}

pub fn reminder_note(title: &str, due: &str, due_time: Option<&str>) -> String {
    match due_time {
        Some(t) => format!("Reminder set: \"{title}\" · {due} {t}"),
        None => format!("Reminder set: \"{title}\" · {due}"),
    }
}

/// `PATCH /api/settings` body for a model pick (`claudeModel` / `agyModel`); `None` for an unknown engine.
pub fn model_patch(engine: &str, model: &str) -> Option<Value> {
    match engine {
        "claude" => Some(json!({ "claudeModel": model })),
        "agy" => Some(json!({ "agyModel": model })),
        _ => None,
    }
}

/// Maps what [`DictationRecorder`] tells the island into Omnibar commands.
pub fn map_dictation(cmd: IslandCommand) -> Vec<OmnibarCommand> {
    match cmd {
        IslandCommand::SetPhase(VoicePhase::Listening) => vec![OmnibarCommand::Dictation(DictationPhase::Listening)],
        IslandCommand::SetPhase(VoicePhase::Thinking) => vec![OmnibarCommand::Dictation(DictationPhase::Transcribing)],
        IslandCommand::SetPhase(_) => vec![OmnibarCommand::Dictation(DictationPhase::Idle)],
        IslandCommand::SetLevel(l) => vec![OmnibarCommand::DictationLevel(l.clamp(0.0, 1.0))],
        IslandCommand::SetPointAskQuestion(text) => {
            let text = text.trim().to_string();
            if text.is_empty() {
                vec![]
            } else {
                vec![OmnibarCommand::DictationText(text)]
            }
        }
        _ => vec![],
    }
}

/// Percent-encodes one URL path segment (link names, session ids).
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

/// Short error text for the Omnibar from a failed request.
fn short_err(e: &reqwest::Error) -> String {
    let s = e.to_string();
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP client
// ---------------------------------------------------------------------------------------------

/// The Omnibar's endpoints on the local Relie server (`x-relie-token` auth).
#[derive(Clone)]
pub struct OmnibarClient {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl OmnibarClient {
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
        self.http.get(self.url(path)).header(TOKEN_HEADER, &self.token).send().await?.error_for_status()?.json().await
    }

    /// GET that degrades to `{}` so one failing source doesn't blank the others.
    async fn get_or_empty(&self, path: &str) -> Value {
        self.get(path).await.unwrap_or_else(|_| json!({}))
    }

    async fn send(&self, req: reqwest::RequestBuilder, body: Value) -> reqwest::Result<Value> {
        let resp = req.header(TOKEN_HEADER, &self.token).json(&body).send().await?.error_for_status()?;
        Ok(resp.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Value) -> reqwest::Result<Value> {
        self.send(self.http.post(self.url(path)), body).await
    }

    async fn patch(&self, path: &str, body: Value) -> reqwest::Result<Value> {
        self.send(self.http.patch(self.url(path)), body).await
    }

    pub async fn sources(&self) -> OmnibarSources {
        let (l, sv, lib, sc, sk) = tokio::join!(
            self.get_or_empty("/links"),
            self.get_or_empty("/services"),
            self.get_or_empty("/library"),
            self.get_or_empty("/shortcuts"),
            self.get_or_empty("/skills"),
        );
        parse_sources(&l, &sv, &lib, &sc, &sk)
    }

    pub async fn projects(&self) -> reqwest::Result<Vec<String>> {
        Ok(parse_projects(&self.get("/projects").await?))
    }

    pub async fn link_files(&self, link: &str) -> reqwest::Result<Vec<String>> {
        Ok(parse_link_files(&self.get(&format!("/links/{}/files", encode_segment(link))).await?))
    }

    pub async fn models(&self) -> reqwest::Result<ModelCatalog> {
        Ok(parse_models(&self.get("/models").await?))
    }

    pub async fn engine_state(&self) -> reqwest::Result<EngineState> {
        Ok(parse_engine_state(&self.get("/settings").await?))
    }

    pub async fn goals(&self) -> reqwest::Result<Vec<GoalRow>> {
        Ok(parse_goals(&self.get("/goals").await?))
    }

    pub async fn sessions(&self) -> reqwest::Result<Vec<SessionRow>> {
        Ok(parse_sessions(&self.get("/sessions").await?))
    }

    /// `POST /api/sessions`; returns the new session's id and project.
    pub async fn create_session(
        &self,
        prompt: &str,
        engine: Option<&str>,
        project: Option<&str>,
    ) -> reqwest::Result<(String, Option<String>)> {
        let v = self.post("/sessions", json!({ "prompt": prompt, "engine": engine, "project": project })).await?;
        let s = v.get("session").cloned().unwrap_or(Value::Null);
        Ok((str_field(&s, "id").unwrap_or_default(), str_field(&s, "project").filter(|p| !p.is_empty())))
    }

    pub async fn send_message(&self, session_id: &str, prompt: &str, queue: bool) -> reqwest::Result<()> {
        let path = format!("/sessions/{}/messages", encode_segment(session_id));
        self.post(&path, json!({ "prompt": prompt, "queue": queue })).await.map(|_| ())
    }

    pub async fn add_reminder(&self, title: &str, due: &str, due_time: Option<&str>) -> reqwest::Result<()> {
        self.post("/tasks", reminder_body(title, due, due_time)).await.map(|_| ())
    }

    pub async fn patch_settings(&self, patch: Value) -> reqwest::Result<EngineState> {
        let v = self.patch("/settings", patch).await?;
        if v.get("settings").is_some() || v.get("engine").is_some() {
            Ok(parse_engine_state(&v))
        } else {
            self.engine_state().await
        }
    }

    /// Uploads raw image bytes to `POST /api/attachments?name=...` and returns the workspace path.
    pub async fn upload_attachment(&self, name: &str, bytes: Vec<u8>) -> reqwest::Result<String> {
        let path = format!("/attachments?name={}", encode_segment(name));
        let resp = self
            .http
            .post(self.url(&path))
            .header(TOKEN_HEADER, &self.token)
            .header("content-type", "application/octet-stream")
            .body(bytes)
            .send()
            .await?
            .error_for_status()?;
        let v: Value = resp.json().await?;
        Ok(str_field(&v, "path").unwrap_or_default())
    }
}

fn image_ext_for_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    }
}

// ---------------------------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------------------------

/// Dictation for the Omnibar: a [`DictationRecorder`] (and the [`TtsPlayer`] it needs) created on
/// first use, whose island-style commands are pumped into the Omnibar as [`OmnibarCommand`]s.
struct OmnibarDictation {
    port: u16,
    token: String,
    out: Sender<OmnibarCommand>,
    inner: Mutex<Option<Arc<(DictationRecorder, TtsPlayer)>>>,
}

impl OmnibarDictation {
    fn get(&self) -> Arc<(DictationRecorder, TtsPlayer)> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.get_or_insert_with(|| {
            let (island_tx, island_rx) = async_channel::unbounded::<IslandCommand>();
            let out = self.out.clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(cmd) = island_rx.recv().await {
                    for c in map_dictation(cmd) {
                        let _ = out.try_send(c);
                    }
                }
            });
            let tts = TtsPlayer::new(self.port, self.token.clone(), island_tx.clone());
            let rec = DictationRecorder::new(self.port, self.token.clone(), island_tx);
            Arc::new((rec, tts))
        })
        .clone()
    }

    fn is_started(&self) -> bool {
        self.inner.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// cpal start blocks up to ~2 s waiting for the device, so it runs off the async workers.
    fn run(&self, f: impl FnOnce(&DictationRecorder, &TtsPlayer) + Send + 'static) {
        let pair = self.get();
        tauri::async_runtime::spawn_blocking(move || f(&pair.0, &pair.1));
    }
}

#[derive(Default)]
struct Freshness {
    sources_at: Option<Instant>,
}

impl Freshness {
    fn sources_stale(&self, now: Instant) -> bool {
        self.sources_at.is_none_or(|t| now.duration_since(t) >= SOURCES_TTL)
    }
}

/// Serializes `PATCH /api/settings` calls and tracks a generation counter so an older
/// response or background refresh never overwrites a newer engine/model selection.
#[derive(Default)]
struct SettingsSync {
    lock: tokio::sync::Mutex<()>,
    seq: AtomicU64,
}

/// Re-reads what the Omnibar shows. `full` also re-reads the autocomplete sources and models.
async fn refresh(client: &OmnibarClient, out: &Sender<OmnibarCommand>, full: bool, sync: &SettingsSync) {
    let seq_before = sync.seq.load(Ordering::Acquire);
    let (projects, goals, sessions, engine) =
        tokio::join!(client.projects(), client.goals(), client.sessions(), client.engine_state());
    if let Ok(p) = projects {
        let _ = out.try_send(OmnibarCommand::SetProjects(p));
    }
    if let Ok(g) = goals {
        let _ = out.try_send(OmnibarCommand::SetGoals(g));
    }
    if let Ok(s) = sessions {
        let _ = out.try_send(OmnibarCommand::SetSessions(s));
    }
    if let Ok(e) = engine {
        if sync.seq.load(Ordering::Acquire) == seq_before {
            let _ = out.try_send(OmnibarCommand::SetEngineState(e));
        }
    }
    if full {
        let (sources, models) = tokio::join!(client.sources(), client.models());
        let _ = out.try_send(OmnibarCommand::SetSources(sources));
        if let Ok(m) = models {
            let _ = out.try_send(OmnibarCommand::SetModels(m));
        }
    }
}

/// Handles one Omnibar event. Requests run on their own tasks so a slow call never stalls the loop.
fn handle_event(
    ev: OmnibarEvent,
    client: &OmnibarClient,
    out: &Sender<OmnibarCommand>,
    dictation: &OmnibarDictation,
    fresh: &Arc<Mutex<Freshness>>,
    sync: &Arc<SettingsSync>,
) {
    let c = client.clone();
    let tx = out.clone();
    let sync = sync.clone();
    match ev {
        OmnibarEvent::Opened | OmnibarEvent::Refresh => {
            let full = matches!(ev, OmnibarEvent::Refresh) || {
                let mut f = fresh.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let stale = f.sources_stale(now);
                if stale {
                    f.sources_at = Some(now);
                }
                stale
            };
            if matches!(ev, OmnibarEvent::Refresh) {
                fresh.lock().unwrap_or_else(|e| e.into_inner()).sources_at = Some(Instant::now());
            }
            tauri::async_runtime::spawn(async move { refresh(&c, &tx, full, &sync).await });
        }
        OmnibarEvent::Closed => {
            if dictation.is_started() {
                dictation.run(|rec, _| rec.cancel());
                let _ = out.try_send(OmnibarCommand::Dictation(DictationPhase::Idle));
            }
        }
        OmnibarEvent::NeedLinkFiles { link } => {
            tauri::async_runtime::spawn(async move {
                if let Ok(files) = c.link_files(&link).await {
                    let _ = tx.try_send(OmnibarCommand::SetLinkFiles { link, files });
                }
            });
        }
        OmnibarEvent::Submit { prompt, engine, project } => {
            let prompt = prompt.trim().to_string();
            if prompt.is_empty() {
                return;
            }
            tauri::async_runtime::spawn(async move {
                // Wait for any in-flight engine/model settings patch to land before creating the session.
                drop(sync.lock.lock().await);
                match c.create_session(&prompt, engine.as_deref(), project.as_deref()).await {
                    Ok((session_id, project)) => {
                        let _ = tx.try_send(OmnibarCommand::Submitted { session_id, project });
                        if let Ok(s) = c.sessions().await {
                            let _ = tx.try_send(OmnibarCommand::SetSessions(s));
                        }
                    }
                    Err(e) => {
                        let _ = tx.try_send(OmnibarCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OmnibarEvent::Remind { title, due, due_time } => {
            tauri::async_runtime::spawn(async move {
                let msg = match c.add_reminder(&title, &due, due_time.as_deref()).await {
                    Ok(()) => OmnibarCommand::Note(reminder_note(&title, &due, due_time.as_deref())),
                    Err(e) => OmnibarCommand::Error(short_err(&e)),
                };
                let _ = tx.try_send(msg);
            });
        }
        OmnibarEvent::FollowUp { session_id, prompt, queue } => {
            tauri::async_runtime::spawn(async move {
                let msg = match c.send_message(&session_id, &prompt, queue).await {
                    Ok(()) => OmnibarCommand::FollowUpSent { session_id },
                    Err(e) => OmnibarCommand::Error(short_err(&e)),
                };
                let _ = tx.try_send(msg);
            });
        }
        OmnibarEvent::SetEngine(engine) => {
            let my_seq = sync.seq.fetch_add(1, Ordering::AcqRel) + 1;
            tauri::async_runtime::spawn(async move {
                let _guard = sync.lock.lock().await;
                match c.patch_settings(json!({ "engine": engine })).await {
                    Ok(s) => {
                        if sync.seq.load(Ordering::Acquire) == my_seq {
                            let _ = tx.try_send(OmnibarCommand::SetEngineState(s));
                        }
                    }
                    Err(e) => {
                        let _ = tx.try_send(OmnibarCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OmnibarEvent::SetModel { engine, model } => {
            let Some(patch) = model_patch(&engine, &model) else {
                let _ = out.try_send(OmnibarCommand::Error(format!("Unknown engine: {engine}")));
                return;
            };
            let my_seq = sync.seq.fetch_add(1, Ordering::AcqRel) + 1;
            tauri::async_runtime::spawn(async move {
                let _guard = sync.lock.lock().await;
                match c.patch_settings(patch).await {
                    Ok(s) => {
                        if sync.seq.load(Ordering::Acquire) == my_seq {
                            let _ = tx.try_send(OmnibarCommand::SetEngineState(s));
                        }
                    }
                    Err(e) => {
                        let _ = tx.try_send(OmnibarCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OmnibarEvent::UploadImage { mime, bytes } => {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let name = format!("pasted-{stamp}.{}", image_ext_for_mime(&mime));
            tauri::async_runtime::spawn(async move {
                match c.upload_attachment(&name, bytes).await {
                    Ok(path) if !path.is_empty() => {
                        let _ = tx.try_send(OmnibarCommand::InsertPiece(format!("[image: {path}]")));
                    }
                    Ok(_) => {
                        let _ = tx.try_send(OmnibarCommand::Error("Attachment upload returned no path".into()));
                    }
                    Err(e) => {
                        let _ = tx.try_send(OmnibarCommand::Error(short_err(&e)));
                    }
                }
            });
        }
        OmnibarEvent::DictationToggle => dictation.run(|rec, tts| rec.toggle(tts)),
        OmnibarEvent::DictationStart => dictation.run(|rec, tts| {
            rec.start(tts);
        }),
        OmnibarEvent::DictationStop => dictation.run(|rec, _| rec.stop()),
        OmnibarEvent::DictationCancel => {
            if dictation.is_started() {
                dictation.run(|rec, _| rec.cancel());
            }
            let _ = out.try_send(OmnibarCommand::Dictation(DictationPhase::Idle));
        }
    }
}

/// Maps an open/prefill request to the Omnibar command it becomes.
pub fn open_command(req: OpenRequest) -> OmnibarCommand {
    match req {
        OpenRequest::Open { prefill } => OmnibarCommand::Open { prefill },
        OpenRequest::Prefill(text) => OmnibarCommand::Prefill(text),
    }
}

/// Spawns the bridge tasks on Tauri's async runtime.
///
/// - `cmd_tx`: commands into the GPUI Omnibar.
/// - `events`: events out of the GPUI Omnibar; the bridge ends when this channel closes.
/// - `opens`: the receiver from [`open_channel`].
///
/// Nothing is fetched until the Omnibar first opens, so an unused Omnibar costs no requests.
pub fn start_bridge(
    port: u16,
    token: String,
    cmd_tx: Sender<OmnibarCommand>,
    events: Receiver<OmnibarEvent>,
    opens: Receiver<OpenRequest>,
) {
    let client = OmnibarClient::new(port, token.clone());

    // 1. Open / prefill requests -> Omnibar (the Omnibar answers `Opened`, which refreshes).
    let open_tx = cmd_tx.clone();
    tauri::async_runtime::spawn(async move {
        while let Ok(req) = opens.recv().await {
            if open_tx.send(open_command(req)).await.is_err() {
                break;
            }
        }
    });

    // 2. Omnibar events -> HTTP API / dictation.
    let dictation = OmnibarDictation { port, token, out: cmd_tx.clone(), inner: Mutex::new(None) };
    let fresh = Arc::new(Mutex::new(Freshness::default()));
    let sync = Arc::new(SettingsSync::default());
    tauri::async_runtime::spawn(async move {
        while let Ok(ev) = events.recv().await {
            handle_event(ev, &client, &cmd_tx, &dictation, &fresh, &sync);
        }
        if dictation.is_started() {
            dictation.run(|rec, _| rec.cancel());
        }
    });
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
    fn sources_match_web_omnibar() {
        let s = parse_sources(
            &json!({ "links": [{ "name": "relie" }, { "name": "flowmap" }] }),
            &json!({ "services": [{ "server": "atlassian-rovo", "alias": "jira" }] }),
            &json!({ "documents": [{ "path": "library/Relie/README.md" }] }),
            &json!({ "shortcuts": [
                { "kind": "prompt", "label": "standup", "value": "write my standup" },
                { "kind": "url", "label": "gh", "value": "https://github.com" }
            ] }),
            &json!({ "skills": [
                { "name": "brief", "plugin": "brief" },
                { "name": "music", "plugin": "music", "userOnly": true }
            ] }),
        );
        assert_eq!(s.links, vec!["relie", "flowmap"]);
        assert_eq!(s.services, vec!["jira"]);
        assert_eq!(s.files, vec!["library/Relie/README.md"]);
        assert_eq!(s.commands.len(), 2);
        assert_eq!(s.commands[0].label, "/remind");
        assert_eq!(
            s.commands[1],
            Suggestion { label: "/standup".into(), hint: "launchpad".into(), insert: "write my standup".into() }
        );
        assert_eq!(s.skills[0].hint, "skill · brief");
        assert_eq!(s.skills[1].hint, "skill · music · only you");
        assert_eq!(s.skills[1].insert, "/music");
    }

    #[test]
    fn failed_sources_stay_empty_but_keep_remind() {
        let e = json!({});
        let s = parse_sources(&e, &e, &e, &e, &e);
        assert!(s.links.is_empty() && s.services.is_empty() && s.files.is_empty() && s.skills.is_empty());
        assert_eq!(s.commands.len(), 1);
    }

    #[test]
    fn projects_models_settings() {
        assert_eq!(parse_projects(&json!({ "projects": ["Engineering", 3, "UNAD"] })), vec!["Engineering", "UNAD"]);
        let m = parse_models(&json!({
            "claude": [{ "id": "opus", "label": "Opus" }],
            "agy": [{ "id": "gemini-3.1-pro-high" }],
            "agyRefreshedAt": 0
        }));
        assert_eq!(m.claude, vec![ModelOption { id: "opus".into(), label: "Opus".into() }]);
        assert_eq!(m.agy[0].label, "gemini-3.1-pro-high");
        let e = parse_engine_state(&json!({ "engine": "agy", "claudeModel": "opus", "agyModel": "g" }));
        assert_eq!(e, EngineState { engine: "agy".into(), claude_model: "opus".into(), agy_model: "g".into() });
        let wrapped = parse_engine_state(&json!({
            "settings": { "engine": "agy", "claudeModel": "sonnet", "agyModel": "gemini-4-hydrogen-high" },
            "firstRun": false,
            "workspace": "C:\\ws"
        }));
        assert_eq!(
            wrapped,
            EngineState {
                engine: "agy".into(),
                claude_model: "sonnet".into(),
                agy_model: "gemini-4-hydrogen-high".into()
            }
        );
        assert_eq!(parse_engine_state(&json!({})).engine, "claude");
    }

    #[test]
    fn goals_skip_finished() {
        let g = parse_goals(&json!({ "goals": [
            { "id": 53, "title": "perf", "status": "working", "kind": "goal", "project": "Engineering" },
            { "id": 5, "title": "Loose", "status": "open", "kind": "group", "project": "Engineering" },
            { "id": 9, "title": "old", "status": "done", "project": "" },
            { "id": 10, "title": "no project", "status": "waiting", "project": "" }
        ], "parked": [] }));
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].project.as_deref(), Some("Engineering"));
        assert_eq!(g[1].project, None);
    }

    #[test]
    fn sessions_newest_first_without_closed() {
        let s = parse_sessions(&json!({ "sessions": [
            { "id": "a", "title": "A", "engine": "claude", "status": "idle", "updatedAt": "2026-11-24T10:00:00Z", "goalId": 53 },
            { "id": "b", "title": "B", "engine": "agy", "status": "running", "updatedAt": "2026-11-24T12:00:00Z", "last": "hi" },
            { "id": "c", "title": "C", "status": "closed", "updatedAt": "2026-11-24T13:00:00Z" }
        ] }));
        assert_eq!(s.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["b", "a"]);
        assert_eq!(s[1].goal_id, Some(53));
        assert_eq!(s[0].last.as_deref(), Some("hi"));
    }

    #[test]
    fn reminder_and_model_bodies() {
        assert_eq!(
            reminder_body("call the bank", "2026-11-25", Some("09:00")),
            json!({ "title": "call the bank", "due": "2026-11-25", "dueTime": "09:00", "priority": 2 })
        );
        assert_eq!(reminder_body("x", "d", None)["dueTime"], Value::Null);
        assert_eq!(reminder_note("x", "2026-11-25", Some("09:00")), "Reminder set: \"x\" · 2026-11-25 09:00");
        assert_eq!(model_patch("claude", "opus"), Some(json!({ "claudeModel": "opus" })));
        assert_eq!(model_patch("agy", "g"), Some(json!({ "agyModel": "g" })));
        assert_eq!(model_patch("groq", "x"), None);
    }

    #[test]
    fn dictation_maps_island_commands() {
        assert_eq!(
            map_dictation(IslandCommand::SetPhase(VoicePhase::Listening)),
            vec![OmnibarCommand::Dictation(DictationPhase::Listening)]
        );
        assert_eq!(
            map_dictation(IslandCommand::SetPhase(VoicePhase::Thinking)),
            vec![OmnibarCommand::Dictation(DictationPhase::Transcribing)]
        );
        // The recorder ends in PointAsk for the island; for the Omnibar that is just idle.
        assert_eq!(
            map_dictation(IslandCommand::SetPhase(VoicePhase::PointAsk)),
            vec![OmnibarCommand::Dictation(DictationPhase::Idle)]
        );
        assert_eq!(map_dictation(IslandCommand::SetLevel(1.7)), vec![OmnibarCommand::DictationLevel(1.0)]);
        assert_eq!(
            map_dictation(IslandCommand::SetPointAskQuestion("  hola mundo ".into())),
            vec![OmnibarCommand::DictationText("hola mundo".into())]
        );
        assert!(map_dictation(IslandCommand::SetPointAskQuestion("   ".into())).is_empty());
        assert!(map_dictation(IslandCommand::SetSpeaking(true)).is_empty());
    }

    #[test]
    fn opener_channel() {
        let (opener, rx) = open_channel();
        assert!(opener.open());
        assert!(opener.open_with("p:Engineering "));
        assert!(opener.open_with("   "));
        assert!(opener.clone().prefill("@relie"));
        assert_eq!(open_command(rx.try_recv().unwrap()), OmnibarCommand::Open { prefill: None });
        assert_eq!(
            open_command(rx.try_recv().unwrap()),
            OmnibarCommand::Open { prefill: Some("p:Engineering ".into()) }
        );
        assert_eq!(open_command(rx.try_recv().unwrap()), OmnibarCommand::Open { prefill: None });
        assert_eq!(open_command(rx.try_recv().unwrap()), OmnibarCommand::Prefill("@relie".into()));
        drop(rx);
        assert!(!opener.open());
    }

    #[test]
    fn freshness_ttl() {
        let now = Instant::now();
        let mut f = Freshness::default();
        assert!(f.sources_stale(now));
        f.sources_at = Some(now);
        assert!(!f.sources_stale(now + Duration::from_secs(5)));
        assert!(f.sources_stale(now + SOURCES_TTL));
    }

    #[test]
    fn segments_are_encoded() {
        assert_eq!(encode_segment("relie-ui"), "relie-ui");
        assert_eq!(encode_segment("my repo/x"), "my%20repo%2Fx");
    }

    /// One-shot fake server: answers each request by path and records `METHOD path body` lines.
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
                    "/api/projects" => json!({ "projects": ["Engineering"] }),
                    "/api/settings" if method == "PATCH" => json!({
                        "settings": { "engine": "agy", "claudeModel": "opus", "agyModel": "gemini-4-hydrogen-high" },
                        "firstRun": false
                    }),
                    "/api/sessions" if method == "POST" => json!({ "session": { "id": "s1", "project": "Engineering" } }),
                    "/api/links/my%20repo/files" => json!({ "files": [{ "path": "src/main.rs" }] }),
                    "/api/attachments?name=shot.png" if method == "POST" => json!({ "path": "downloads/attachments/shot.png" }),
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
        let (base, server) = fake_server(7);
        let c = OmnibarClient::with_base(base, "t0k");
        tauri::async_runtime::block_on(async {
            assert_eq!(c.projects().await.unwrap(), vec!["Engineering"]);
            assert_eq!(c.link_files("my repo").await.unwrap(), vec!["src/main.rs"]);
            let (id, project) = c.create_session("fix it", Some("claude"), Some("Engineering")).await.unwrap();
            assert_eq!((id.as_str(), project.as_deref()), ("s1", Some("Engineering")));
            c.send_message("s1", "and test it", true).await.unwrap();
            c.add_reminder("call the bank", "2026-11-25", None).await.unwrap();
            let st = c.patch_settings(json!({ "engine": "agy" })).await.unwrap();
            assert_eq!(st.engine, "agy");
            assert_eq!(st.claude_model, "opus");
            assert_eq!(st.agy_model, "gemini-4-hydrogen-high");
            let uploaded = c.upload_attachment("shot.png", vec![0x89, b'P', b'N', b'G']).await.unwrap();
            assert_eq!(uploaded, "downloads/attachments/shot.png");
        });
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /api/projects t0k"));
        assert!(seen[1].starts_with("GET /api/links/my%20repo/files t0k"));
        assert!(seen[2].starts_with("POST /api/sessions t0k"));
        assert!(seen[2].contains("\"prompt\":\"fix it\"") && seen[2].contains("\"project\":\"Engineering\""));
        assert!(seen[3].starts_with("POST /api/sessions/s1/messages t0k"));
        assert!(seen[3].contains("\"queue\":true"));
        assert!(seen[4].starts_with("POST /api/tasks t0k"));
        assert!(seen[4].contains("\"priority\":2"));
        assert!(seen[5].starts_with("PATCH /api/settings t0k"));
    }
}
