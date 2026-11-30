//! Bridges a native GPUI Console surface with the local Relie server (`127.0.0.1` + `x-relie-token`).
//!
//! Mirrors [`crate::ops_bridge`] and stays completely free of GPUI so it builds and unit-tests on
//! its own (`cargo test -p relie-desktop --lib console_bridge`).
//!
//! - **Core state & actions**: `/api/sessions/*`, `/api/approvals/*`, `/api/goals/*`,
//!   `/api/proposals/*`, `/api/gates/*`, `/api/batches*`, `/api/parked/*`, `/api/autopilot/tick`,
//!   `/api/limits*`, `/api/skills`, `/api/services`, `/api/open`, `/api/file`, `/api/attachments`.
//! - **All 13 hub APIs** (`HubId::ALL`): `projects`, `jobs`, `launchpad` (`/api/shortcuts*`),
//!   `plugins`, `mcps`, `library` (`/api/library*`, `/api/search`, `/api/stats`), `links`,
//!   `history` (`/api/sessions?status=closed`), `learn` (`/api/learn*`, `/api/study*`), `routines`,
//!   `memories`, and `settings` (`/api/settings*`, `/api/models*`, `/api/drive/*`, `/api/voice/*`).
//! - **Live updates**: `/api/events` SSE stream with `Last-Event-ID` replay, forwarding parsed
//!   [`ConsoleSseEvent`] notifications and refreshing affected slices automatically.

use crate::island_audio::{DictationRecorder, TtsPlayer};
use crate::omnibar_bridge::DictationPhase;
use async_channel::{Receiver, Sender};
use island_gpui::{IslandCommand, VoicePhase};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TOKEN_HEADER: &str = "x-relie-token";
/// Fallback polling interval while the Console surface is active (SSE drives real-time updates).
const POLL_INTERVAL: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------------------------
// Hub identifiers
// ---------------------------------------------------------------------------------------------

/// The 12 system hubs formerly hosted in the web DetailDrawer (`ui/components/canvas/nodes/CoreNode.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HubId {
    Projects,
    Jobs,
    Launchpad,
    Plugins,
    Mcps,
    Library,
    Links,
    History,
    Learn,
    Routines,
    Memories,
    Notes,
    Settings,
}

impl HubId {
    pub const ALL: [HubId; 13] = [
        HubId::Projects,
        HubId::Jobs,
        HubId::Launchpad,
        HubId::Plugins,
        HubId::Mcps,
        HubId::Library,
        HubId::Links,
        HubId::History,
        HubId::Learn,
        HubId::Routines,
        HubId::Memories,
        HubId::Notes,
        HubId::Settings,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            HubId::Projects => "projects",
            HubId::Jobs => "jobs",
            HubId::Launchpad => "launchpad",
            HubId::Plugins => "plugins",
            HubId::Mcps => "mcps",
            HubId::Library => "library",
            HubId::Links => "links",
            HubId::History => "history",
            HubId::Learn => "learn",
            HubId::Routines => "routines",
            HubId::Memories => "memories",
            HubId::Notes => "notes",
            HubId::Settings => "settings",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "projects" => Some(HubId::Projects),
            "jobs" => Some(HubId::Jobs),
            "launchpad" => Some(HubId::Launchpad),
            "plugins" => Some(HubId::Plugins),
            "mcps" => Some(HubId::Mcps),
            "library" => Some(HubId::Library),
            "links" => Some(HubId::Links),
            "history" => Some(HubId::History),
            "learn" => Some(HubId::Learn),
            "routines" => Some(HubId::Routines),
            "memories" => Some(HubId::Memories),
            "notes" => Some(HubId::Notes),
            "settings" | "setup" => Some(HubId::Settings),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Protocol: Events (Console -> bridge) & Commands (bridge -> Console)
// ---------------------------------------------------------------------------------------------

/// Something the Console UI asks the bridge to fetch or mutate.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleBridgeEvent {
    // Lifecycle & focus
    Opened,
    Closed,
    Refresh,
    SelectSession(Option<String>),
    SelectGoal(Option<i64>),
    LoadHub(HubId),
    RefreshHubCounts,

    // Sessions (/api/sessions/*)
    ListSessions { closed: bool, query: Option<String> },
    LoadSession { session_id: String },
    CreateSession { prompt: String, engine: Option<String>, project: Option<String> },
    SendMessage { session_id: String, prompt: String, redirect: Option<bool>, queue: Option<bool> },
    StopSession { session_id: String },
    CloseSession { session_id: String },
    LoadSessionQueue { session_id: String },
    RemoveSessionQueueItem { session_id: String, index: usize },
    LoadSessionPermissions { session_id: String },
    UpdateSessionPermissions {
        session_id: String,
        dirs: Option<Vec<String>>,
        mcp: Option<Vec<String>>,
        /// `None` = leave unchanged, `Some(None)` = reset to default, `Some(Some(mode))` = pin mode.
        permission_mode: Option<Option<String>>,
        resume_prompt: Option<String>,
    },
    SetSessionGoal { session_id: String, goal_id: Option<i64> },
    OpenTarget { target: String },

    // Approvals (/api/approvals/*)
    AnswerApproval {
        id: String,
        allow: bool,
        answers: Option<Value>,
        message: Option<String>,
    },

    // Goals (/api/goals/*, /api/parked/*, /api/autopilot/tick)
    CreateGoal {
        title: String,
        project: Option<String>,
        done_when: String,
        non_goals: String,
        session: Option<String>,
        kind: Option<String>,
    },
    UpdateGoal { id: i64, patch: Value },
    StartForGoal { id: i64, prompt: String, engine: Option<String>, model: Option<String> },
    LoadGoalEvents { id: i64 },
    ReopenGoal { id: i64, reason: String },
    MoveIntoGoal { goal_id: i64, kind: String, item_id: i64 },
    DismissParked { id: i64 },
    AutopilotTick,

    // Proposals (/api/proposals/*)
    ApproveProposal { id: i64, details: Option<String>, engine: Option<String>, fresh: bool },
    PromoteProposal { id: i64, done_when: String, non_goals: String },
    DismissProposal { id: i64 },

    // Gates (/api/gates/*)
    LoadGateDiff { proposal_id: i64 },
    CommitGate { proposal_id: i64, message: Option<String> },

    // Batches (/api/batches*)
    LoadBatches { goal_id: Option<i64> },
    LoadBatch { id: i64 },
    CreateBatch { payload: Value },
    MergeBatch { id: i64 },
    CancelBatch { id: i64 },
    ResolveBatch { id: i64 },
    ReviewBatch { id: i64, profile: Option<String> },
    FixBatchFindings { id: i64, finding_ids: Vec<String> },

    // Hub 1: Projects (/api/projects*)
    UpdateProject {
        name: String,
        category: Option<String>,
        archived: Option<bool>,
        tools: Option<Vec<String>>,
    },
    RenameProject { name: String, new_name: String, merge: bool },
    DeleteProject { name: String },
    UpdateProjectContext {
        name: String,
        toggle_index: Option<usize>,
        add_step: Option<String>,
        raw: Option<String>,
    },
    TagProject { kind: String, item_ref: String, project: String },

    // Hub 2: Jobs (/api/jobs*)
    CreateJob { payload: Value },
    UpdateJob { key: String, patch: Value },
    DeleteJob { key: String },
    RunJobNow { key: String },

    // Hub 3: Launchpad (/api/shortcuts*)
    AddShortcut { label: String, kind: String, value: String },
    DeleteShortcut { id: i64 },
    // Notes (/api/notes*)
    AddNote { text: String },
    UpdateNote { id: i64, text: String },
    DeleteNote { id: i64 },
    OpenShortcut { id: i64, values: HashMap<String, String> },

    // Hub 4: Plugins (/api/plugins*)
    InspectPlugin { source: String, target: String },
    InstallPlugin { source: String, target: String, name: Option<String> },
    TogglePlugin { name: String, enabled: bool },
    DeletePlugin { name: String },
    LoadPluginConfig { name: String },
    SavePluginConfig { name: String, config: Value },
    DeletePluginConfig { name: String },

    // Hub 5: MCPs (/api/mcps*)
    AddMcp { payload: Value },
    DeleteMcp { name: String },

    // Hub 6: Library (/api/library*, /api/search, /api/stats)
    SearchLibrary { query: String },
    MoveLibraryDoc { from: String, to: String },
    TrashLibraryDoc { path: String },
    CreateLibraryFolder { path: String },
    RevealLibraryPath { path: String },
    UploadLibraryFile { dir: String, name: String, bytes: Vec<u8> },

    // Hub 7: Links (/api/links*)
    AddLink { name: String, path: String },
    AddEachLink { path: String },
    DeleteLink { name: String },
    LoadLinkFiles { name: String },
    LoadLinkMap { name: String },
    BuildLinkMap { name: String, force: bool, tokens: Option<usize> },
    MoveLinkFile { name: String, from: String, to: String },
    TrashLinkFile { name: String, path: String },

    // Hub 8: History (/api/sessions?status=closed&q=...)
    SearchHistory { query: Option<String> },

    // Hub 9: Learn (/api/learn*, /api/study*)
    CreateLearnSubject { name: String },
    UploadLearnSource { subject: String, name: String, bytes: Vec<u8> },
    AddLearnNote { subject: String, title: String, text: String },
    RevealLearnSubject { subject: String },
    StudyAction { action: String, payload: Value },

    // Hub 10: Routines (/api/routines*)
    RunRoutine { name: String },
    DeleteRoutine { name: String },

    // Hub 11: Memories (/api/memories*)
    LoadMemories { query: Option<String>, project: Option<String> },
    CreateMemory {
        key: String,
        content: String,
        kind: String,
        project: Option<String>,
        source_session: Option<String>,
    },
    UpdateMemory {
        id: i64,
        key: Option<String>,
        content: Option<String>,
        kind: Option<String>,
        project: Option<Option<String>>,
    },
    DeleteMemory { id: i64 },

    // Hub 12: Settings & Models (/api/settings*, /api/models*, /api/drive/*, /api/voice/*)
    UpdateSettings { patch: Value },
    ChooseWorkspace { path: String },
    RunSettingsChecks,
    TestClaudeCheck,
    LoadTelegramStatus,
    SetTelegramToken { token: String },
    ForgetTelegram,
    LoadDriveStatus,
    SaveDriveClient { json_bytes: Vec<u8> },
    DriveLogin,
    DriveSignOut,
    LoadVoiceKeys,
    SaveVoiceKey { provider: String, api_key: String },
    DeleteVoiceKey { provider: String },
    LoadLocalVoiceModels,
    InstallLocalVoiceModel { model: String, variant: Option<String> },
    LoadModels,
    RefreshModels,

    // Dictation & pasted image / large-text attachments
    UploadAttachment {
        target_kind: String,
        target_id: String,
        mime: String,
        bytes: Vec<u8>,
    },
    UploadTextAttachment {
        target_kind: String,
        target_id: String,
        text: String,
    },
    DictationToggle,
    DictationStop,
    DictationCancel,
}

/// What the bridge pushes into the Console UI.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleBridgeCommand {
    // Core state snapshots
    SetSessions(Vec<ConsoleSessionRow>),
    SetHistorySessions(Vec<ConsoleSessionRow>),
    SetSessionDetail(ConsoleSessionDetail),
    SetSessionQueue { session_id: String, queue: Vec<String> },
    SetSessionPermissions(ConsoleSessionPermissions),
    SetApprovals(Vec<ConsoleApproval>),
    SetGoals(Vec<ConsoleGoalRow>),
    SetParked(Vec<ConsoleParkedRow>),
    SetGoalEvents { goal_id: i64, events: Vec<ConsoleGoalEvent> },
    SetProposals(Vec<ConsoleProposalRow>),
    SetGateDiff(ConsoleGateDiff),
    SetBatches(Vec<ConsoleBatchRow>),
    SetBatchDetail(ConsoleBatchRow),
    SetSettings(ConsoleSettingsSnapshot),
    SetModels(ConsoleModelCatalog),

    // Hub snapshots & targeted responses
    SetHubCounts(HashMap<HubId, usize>),
    SetHubData { hub: HubId, data: Value },
    SetLibrarySearch { query: String, results: Value },
    SetLinkFiles { name: String, files: Value },
    SetLinkMap { name: String, map: Value },
    SetPluginInspect(Value),
    SetPluginConfig { name: String, config: Value },
    SetSettingsChecks(Value),
    SetTelegramStatus(Value),
    SetDriveStatus(Value),
    SetVoiceKeys(Value),
    SetLocalModelStatus { model: String, status: Value },
    SetStudyState(Value),

    // Live SSE & action feedback
    SseEvent(ConsoleSseEvent),
    SessionCreated { session_id: String, project: Option<String> },
    MessageSent { session_id: String },
    BatchCreated { batch: ConsoleBatchRow },
    GateCommitted { proposal_id: i64, result: Value },
    Note(String),
    Error(String),
    AttachmentUploaded {
        target_kind: String,
        target_id: String,
        path: String,
    },
    TextAttachmentUploaded {
        target_kind: String,
        target_id: String,
        path: String,
        chars: usize,
        lines: usize,
    },
    Dictation(DictationPhase),
    DictationText(String),
}

// ---------------------------------------------------------------------------------------------
// Domain snapshots (GPUI-free)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleSessionRow {
    pub id: String,
    pub title: String,
    pub engine: String,
    pub status: String,
    pub project: Option<String>,
    pub goal_id: Option<i64>,
    pub last: Option<String>,
    pub model: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleSessionTurn {
    pub id: i64,
    pub role: String,
    pub text: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConsoleSessionActivity {
    pub bullets: Vec<String>,
    pub files_changed: Vec<String>,
    pub active_step: Option<String>,
    pub logs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleSessionDetail {
    pub session_id: String,
    pub session: Option<ConsoleSessionRow>,
    pub turns: Vec<ConsoleSessionTurn>,
    pub activity: Option<ConsoleSessionActivity>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleSessionPermissions {
    pub session_id: String,
    pub engine: String,
    pub dirs: Vec<String>,
    pub mcp: Vec<String>,
    pub permission_mode: Option<String>,
    pub default_permission_mode: String,
    pub available_links: Vec<Value>,
    pub available_services: Vec<Value>,
}

/// One pending permission prompt or `AskUserQuestion` from `/api/approvals`.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleApproval {
    pub id: String,
    pub session_id: Option<String>,
    pub tool: Option<String>,
    pub summary: Option<String>,
    pub prompt: Option<String>,
    pub input: Value,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleGoalRow {
    pub id: i64,
    pub title: String,
    pub status: String,
    pub kind: String,
    pub project: Option<String>,
    pub done_when: String,
    pub non_goals: String,
    pub autopilot: bool,
    pub max_open: i64,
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
pub struct ConsoleParkedRow {
    pub id: i64,
    pub goal_id: Option<i64>,
    pub project: Option<String>,
    pub title: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleGoalEvent {
    pub id: i64,
    pub goal_id: i64,
    pub kind: String,
    pub detail: String,
    pub session_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleProposalRow {
    pub id: i64,
    pub session_id: Option<String>,
    pub goal_id: Option<i64>,
    pub project: Option<String>,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub created_at: String,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleGateDiff {
    pub proposal_id: i64,
    pub repo: Option<String>,
    pub files: Vec<String>,
    pub diff: String,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleBatchRow {
    pub id: i64,
    pub goal_id: Option<i64>,
    pub title: String,
    pub status: String,
    pub base_branch: Option<String>,
    pub merge_branch: Option<String>,
    pub repo_root: Option<String>,
    pub tasks: Vec<Value>,
    pub risk_tier: Option<String>,
    pub preflight: Option<Value>,
    pub reviews: Vec<Value>,
    pub created_at: String,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleModelOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConsoleModelCatalog {
    pub claude: Vec<ConsoleModelOption>,
    pub agy: Vec<ConsoleModelOption>,
    pub agy_refreshed_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleSettingsSnapshot {
    pub settings: Value,
    pub first_run: bool,
    pub workspace: String,
    pub next_workspace: Option<String>,
    pub engine: String,
    pub claude_model: String,
    pub agy_model: String,
}

/// Parsed `/api/events` SSE notifications relevant to the Console.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleSseEvent {
    Gap,
    GoalsChanged,
    SessionsChanged,
    SessionUpdated { session: ConsoleSessionRow },
    SessionLog { session_id: String, text: String },
    SessionActivity { session_id: String, activity: ConsoleSessionActivity, reset: bool },
    SessionQueueUpdated { session_id: String, queue: Vec<String> },
    ApprovalsChanged,
    ProposalsChanged,
    BatchesChanged,
    ProjectsChanged,
    JobsChanged,
    PluginsChanged,
    McpsChanged,
    LibraryChanged,
    LinksChanged,
    ShortcutsChanged,
    MemoriesChanged,
    SettingsChanged,
    ModelsChanged,
    TasksChanged,
    NotesChanged,
    LimitsChanged,
    ClockChanged(Value),
    StudyChanged(Value),
    A2ui { session_id: Option<String>, message: Value },
    FocusSession { session_id: String },
    FocusProject { project: String },
}

// ---------------------------------------------------------------------------------------------
// Parsing & URL helpers (pure, unit-tested)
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

fn string_list(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Percent-encodes one URL path segment or query value.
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

pub fn parse_session(s: &Value) -> Option<ConsoleSessionRow> {
    Some(ConsoleSessionRow {
        id: str_field(s, "id")?,
        title: str_field(s, "title").unwrap_or_default(),
        engine: str_field(s, "engine").unwrap_or_else(|| "claude".into()),
        status: str_field(s, "status").unwrap_or_default(),
        project: non_empty_str(s, "project"),
        goal_id: s.get("goalId").and_then(Value::as_i64),
        last: str_field(s, "last"),
        model: non_empty_str(s, "model"),
        created_at: str_field(s, "createdAt").unwrap_or_default(),
        updated_at: str_field(s, "updatedAt").unwrap_or_default(),
    })
}

/// Parses `GET /api/sessions`; when `include_closed` is false, closed sessions are filtered out.
/// Results are sorted newest `updated_at` first.
pub fn parse_sessions(v: &Value, include_closed: bool) -> Vec<ConsoleSessionRow> {
    let mut rows: Vec<ConsoleSessionRow> = v
        .get("sessions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(parse_session)
                .filter(|s| include_closed || s.status != "closed")
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    rows
}

pub fn parse_session_activity(v: &Value) -> Option<ConsoleSessionActivity> {
    if v.is_null() || !v.is_object() {
        return None;
    }
    Some(ConsoleSessionActivity {
        bullets: string_list(v, "bullets"),
        files_changed: string_list(v, "filesChanged"),
        active_step: non_empty_str(v, "activeStep"),
        logs: string_list(v, "logs"),
    })
}

pub fn parse_session_detail(session_id: &str, v: &Value) -> ConsoleSessionDetail {
    let session = v.get("session").and_then(parse_session);
    let turns = v
        .get("turns")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(|(idx, t)| {
                    Some(ConsoleSessionTurn {
                        id: t.get("id").and_then(Value::as_i64).unwrap_or(idx as i64),
                        role: str_field(t, "role")?,
                        text: str_field(t, "text").unwrap_or_default(),
                        created_at: str_field(t, "createdAt").unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let activity = v.get("activity").and_then(parse_session_activity);
    ConsoleSessionDetail { session_id: session_id.to_string(), session, turns, activity }
}

pub fn parse_session_permissions(session_id: &str, v: &Value) -> ConsoleSessionPermissions {
    ConsoleSessionPermissions {
        session_id: non_empty_str(v, "sessionId").unwrap_or_else(|| session_id.to_string()),
        engine: str_field(v, "engine").unwrap_or_else(|| "claude".into()),
        dirs: string_list(v, "dirs"),
        mcp: string_list(v, "mcp"),
        permission_mode: non_empty_str(v, "permissionMode"),
        default_permission_mode: str_field(v, "defaultPermissionMode").unwrap_or_else(|| "acceptEdits".into()),
        available_links: v.get("availableLinks").and_then(Value::as_array).cloned().unwrap_or_default(),
        available_services: v.get("availableServices").and_then(Value::as_array).cloned().unwrap_or_default(),
    }
}

pub fn parse_approval(v: &Value) -> Option<ConsoleApproval> {
    Some(ConsoleApproval {
        id: str_field(v, "id")?,
        session_id: non_empty_str(v, "sessionId").or_else(|| non_empty_str(v, "session")),
        tool: non_empty_str(v, "tool"),
        summary: non_empty_str(v, "summary"),
        prompt: non_empty_str(v, "prompt"),
        input: v.get("input").cloned().unwrap_or(Value::Null),
        created_at: non_empty_str(v, "createdAt"),
    })
}

/// Reads `GET /api/approvals`, which is a bare JSON array (or `{ approvals: [...] }`).
pub fn parse_approvals(v: &Value) -> Vec<ConsoleApproval> {
    let arr = v.get("approvals").unwrap_or(v);
    arr.as_array()
        .map(|a| a.iter().filter_map(parse_approval).collect())
        .unwrap_or_default()
}

pub fn parse_goals(v: &Value) -> Vec<ConsoleGoalRow> {
    v.get("goals")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|g| {
                    Some(ConsoleGoalRow {
                        id: g.get("id")?.as_i64()?,
                        title: str_field(g, "title")?,
                        status: str_field(g, "status").unwrap_or_default(),
                        kind: str_field(g, "kind").unwrap_or_else(|| "goal".into()),
                        project: non_empty_str(g, "project"),
                        done_when: str_field(g, "doneWhen").unwrap_or_default(),
                        non_goals: str_field(g, "nonGoals").unwrap_or_default(),
                        autopilot: g.get("autopilot").and_then(Value::as_bool).unwrap_or(false),
                        max_open: i64_field(g, "maxOpen"),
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

pub fn parse_parked(v: &Value) -> Vec<ConsoleParkedRow> {
    v.get("parked")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some(ConsoleParkedRow {
                        id: p.get("id")?.as_i64()?,
                        goal_id: p.get("goalId").or_else(|| p.get("goal")).and_then(Value::as_i64),
                        project: non_empty_str(p, "project"),
                        title: str_field(p, "title").or_else(|| str_field(p, "text"))?,
                        created_at: str_field(p, "createdAt").unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_goal_events(goal_id: i64, v: &Value) -> Vec<ConsoleGoalEvent> {
    v.get("events")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(|(idx, e)| {
                    Some(ConsoleGoalEvent {
                        id: e.get("id").and_then(Value::as_i64).unwrap_or(idx as i64),
                        goal_id: e.get("goalId").and_then(Value::as_i64).unwrap_or(goal_id),
                        kind: str_field(e, "kind").or_else(|| str_field(e, "event"))?,
                        detail: str_field(e, "detail")
                            .or_else(|| str_field(e, "note"))
                            .or_else(|| str_field(e, "data"))
                            .unwrap_or_default(),
                        session_id: non_empty_str(e, "sessionId").or_else(|| non_empty_str(e, "session")),
                        created_at: str_field(e, "createdAt")
                            .or_else(|| str_field(e, "at"))
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_proposals(v: &Value) -> Vec<ConsoleProposalRow> {
    v.get("proposals")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some(ConsoleProposalRow {
                        id: p.get("id")?.as_i64()?,
                        session_id: non_empty_str(p, "sessionId").or_else(|| non_empty_str(p, "session")),
                        goal_id: p
                            .get("goalId")
                            .and_then(Value::as_i64)
                            .or_else(|| p.get("goal").and_then(Value::as_i64))
                            .or_else(|| p.get("group").and_then(Value::as_i64)),
                        project: non_empty_str(p, "project"),
                        kind: str_field(p, "kind").unwrap_or_else(|| "step".into()),
                        title: str_field(p, "title").or_else(|| str_field(p, "text")).unwrap_or_default(),
                        body: str_field(p, "body").or_else(|| str_field(p, "prompt")).unwrap_or_default(),
                        status: str_field(p, "status").unwrap_or_else(|| "open".into()),
                        created_at: str_field(p, "createdAt").unwrap_or_default(),
                        raw: p.clone(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_gate_diff(proposal_id: i64, v: &Value) -> ConsoleGateDiff {
    ConsoleGateDiff {
        proposal_id,
        repo: non_empty_str(v, "repo").or_else(|| non_empty_str(v, "repoRoot")),
        files: string_list(v, "files"),
        diff: str_field(v, "diff").unwrap_or_default(),
        raw: v.clone(),
    }
}

pub fn parse_batch(v: &Value) -> Option<ConsoleBatchRow> {
    let b = v.get("batch").unwrap_or(v);
    Some(ConsoleBatchRow {
        id: b.get("id")?.as_i64()?,
        goal_id: b.get("goalId").and_then(Value::as_i64),
        title: str_field(b, "title").unwrap_or_default(),
        status: str_field(b, "status").unwrap_or_default(),
        base_branch: non_empty_str(b, "baseBranch"),
        merge_branch: non_empty_str(b, "mergeBranch"),
        repo_root: non_empty_str(b, "repoRoot"),
        tasks: b.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default(),
        risk_tier: non_empty_str(b, "riskTier"),
        preflight: b
            .get("preflight")
            .filter(|x| !x.is_null())
            .cloned()
            .or_else(|| {
                b.get("preflightJson")
                    .and_then(Value::as_str)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
            }),
        reviews: b.get("reviews").and_then(Value::as_array).cloned().unwrap_or_default(),
        created_at: str_field(b, "createdAt").unwrap_or_default(),
        raw: b.clone(),
    })
}

pub fn parse_batches(v: &Value) -> Vec<ConsoleBatchRow> {
    v.get("batches")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(parse_batch).collect())
        .unwrap_or_default()
}

pub fn parse_models(v: &Value) -> ConsoleModelCatalog {
    let parse_list = |key: &str| -> Vec<ConsoleModelOption> {
        v.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|m| {
                        let id = str_field(m, "id")?;
                        let label = str_field(m, "label").unwrap_or_else(|| id.clone());
                        Some(ConsoleModelOption { id, label })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    ConsoleModelCatalog {
        claude: parse_list("claude"),
        agy: parse_list("agy"),
        agy_refreshed_at: i64_field(v, "agyRefreshedAt"),
    }
}

pub fn parse_settings(v: &Value) -> ConsoleSettingsSnapshot {
    let settings = v.get("settings").cloned().unwrap_or_else(|| json!({}));
    ConsoleSettingsSnapshot {
        engine: str_field(&settings, "engine").unwrap_or_else(|| "claude".into()),
        claude_model: str_field(&settings, "claudeModel").unwrap_or_default(),
        agy_model: str_field(&settings, "agyModel").unwrap_or_default(),
        settings,
        first_run: v.get("firstRun").and_then(Value::as_bool).unwrap_or(false),
        workspace: str_field(v, "workspace").unwrap_or_default(),
        next_workspace: non_empty_str(v, "nextWorkspace"),
    }
}

/// Computes badge counts for the hubs from their JSON payloads (matching `StandaloneDrawerShell`).
pub fn parse_hub_counts(
    projects: &Value,
    jobs: &Value,
    shortcuts: &Value,
    plugins: &Value,
    mcps: &Value,
    stats: &Value,
    links: &Value,
    learn: &Value,
    routines: &Value,
    memories: &Value,
) -> HashMap<HubId, usize> {
    let arr_len = |v: &Value, key: &str| -> usize {
        v.get(key).and_then(Value::as_array).map(Vec::len).unwrap_or(0)
    };
    let mem_len = memories
        .as_array()
        .map(Vec::len)
        .unwrap_or_else(|| arr_len(memories, "memories"));
    let mut map = HashMap::new();
    map.insert(HubId::Projects, arr_len(projects, "projects"));
    map.insert(HubId::Jobs, arr_len(jobs, "jobs"));
    map.insert(HubId::Launchpad, arr_len(shortcuts, "shortcuts"));
    map.insert(HubId::Plugins, arr_len(plugins, "plugins"));
    map.insert(HubId::Mcps, arr_len(mcps, "servers"));
    map.insert(HubId::Library, stats.get("documents").and_then(Value::as_u64).unwrap_or(0) as usize);
    map.insert(HubId::Links, arr_len(links, "links"));
    map.insert(HubId::History, stats.get("closed").and_then(Value::as_u64).unwrap_or(0) as usize);
    map.insert(HubId::Learn, arr_len(learn, "subjects"));
    map.insert(HubId::Routines, arr_len(routines, "routines"));
    map.insert(HubId::Memories, mem_len);
    map
}

/// Maps one `/api/events` SSE JSON payload into a [`ConsoleSseEvent`]; unrecognized events return `None`.
pub fn parse_sse_event(msg: &Value) -> Option<ConsoleSseEvent> {
    match msg.get("type")?.as_str()? {
        "gap" => Some(ConsoleSseEvent::Gap),
        "goals" | "autopilot" => Some(ConsoleSseEvent::GoalsChanged),
        "sessions" => Some(ConsoleSseEvent::SessionsChanged),
        "session" => match msg.get("session").and_then(parse_session) {
            Some(session) => Some(ConsoleSseEvent::SessionUpdated { session }),
            None => Some(ConsoleSseEvent::SessionsChanged),
        },
        "log" => Some(ConsoleSseEvent::SessionLog {
            session_id: str_field(msg, "session")?,
            text: str_field(msg, "text").unwrap_or_default(),
        }),
        "session_activity" => Some(ConsoleSseEvent::SessionActivity {
            session_id: str_field(msg, "session")?,
            activity: msg.get("activity").and_then(parse_session_activity).unwrap_or_default(),
            reset: msg.get("reset").and_then(Value::as_bool).unwrap_or(false),
        }),
        "queue" => Some(ConsoleSseEvent::SessionQueueUpdated {
            session_id: str_field(msg, "session")?,
            queue: string_list(msg, "queue"),
        }),
        "approvals" | "approval" => Some(ConsoleSseEvent::ApprovalsChanged),
        "proposals" => Some(ConsoleSseEvent::ProposalsChanged),
        "batches" => Some(ConsoleSseEvent::BatchesChanged),
        "projects" => Some(ConsoleSseEvent::ProjectsChanged),
        "jobs" => Some(ConsoleSseEvent::JobsChanged),
        "plugins" => Some(ConsoleSseEvent::PluginsChanged),
        "mcps" => Some(ConsoleSseEvent::McpsChanged),
        "library" => Some(ConsoleSseEvent::LibraryChanged),
        "links" => Some(ConsoleSseEvent::LinksChanged),
        "shortcuts" => Some(ConsoleSseEvent::ShortcutsChanged),
        "memories_changed" => Some(ConsoleSseEvent::MemoriesChanged),
        "settings" => Some(ConsoleSseEvent::SettingsChanged),
        "models" => Some(ConsoleSseEvent::ModelsChanged),
        "tasks" => Some(ConsoleSseEvent::TasksChanged),
        "notes" => Some(ConsoleSseEvent::NotesChanged),
        "limits" => Some(ConsoleSseEvent::LimitsChanged),
        "clock" => Some(ConsoleSseEvent::ClockChanged(msg.clone())),
        "study" => Some(ConsoleSseEvent::StudyChanged(msg.clone())),
        "a2ui" => Some(ConsoleSseEvent::A2ui {
            session_id: non_empty_str(msg, "session"),
            message: msg.get("message").cloned().unwrap_or(Value::Null),
        }),
        "focus_session" => Some(ConsoleSseEvent::FocusSession { session_id: str_field(msg, "session")? }),
        "focus_project" => Some(ConsoleSseEvent::FocusProject { project: str_field(msg, "project")? }),
        _ => None,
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

/// Extracts optional `id:` and joined `data:` payload from one SSE frame.
fn parse_sse_block(block: &str) -> (Option<String>, Option<String>) {
    let mut id = None;
    let mut data_lines = Vec::new();
    for line in block.lines() {
        if let Some(v) = line.strip_prefix("id:") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                id = Some(trimmed.to_string());
            }
        } else if let Some(d) = line.strip_prefix("data:") {
            data_lines.push(d.trim_start().to_string());
        }
    }
    let data = if data_lines.is_empty() { None } else { Some(data_lines.join("\n")) };
    (id, data)
}

fn short_err(e: &str) -> String {
    if e.chars().count() > 200 {
        format!("{}…", e.chars().take(200).collect::<String>())
    } else {
        e.to_string()
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP client
// ---------------------------------------------------------------------------------------------

pub type ClientResult<T> = std::result::Result<T, String>;

/// HTTP client for all Console endpoints on the local Relie server (`x-relie-token` auth).
#[derive(Clone)]
pub struct ConsoleClient {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl ConsoleClient {
    pub fn new(port: u16, token: impl Into<String>) -> Self {
        Self::with_base(format!("http://127.0.0.1:{port}"), token)
    }

    pub fn with_base(base: impl Into<String>, token: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();
        Self { http, base: base.into().trim_end_matches('/').to_string(), token: token.into() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api{path}", self.base)
    }

    async fn read_json(resp: reqwest::Response) -> ClientResult<Value> {
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let msg = text.trim();
            return Err(if msg.is_empty() { format!("HTTP {status}") } else { msg.to_string() });
        }
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let text = resp.text().await.map_err(|e| e.to_string())?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    async fn get(&self, path: &str) -> ClientResult<Value> {
        let resp = self
            .http
            .get(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::read_json(resp).await
    }

    async fn get_bytes(&self, path: &str) -> ClientResult<Vec<u8>> {
        let resp = self
            .http
            .get(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            let msg = text.trim();
            return Err(if msg.is_empty() { format!("HTTP {status}") } else { msg.to_string() });
        }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| e.to_string())
    }

    async fn post(&self, path: &str, body: Value) -> ClientResult<Value> {
        let resp = self
            .http
            .post(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::read_json(resp).await
    }

    async fn post_empty(&self, path: &str) -> ClientResult<Value> {
        let resp = self
            .http
            .post(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::read_json(resp).await
    }

    async fn post_bytes(&self, path: &str, bytes: Vec<u8>) -> ClientResult<Value> {
        let resp = self
            .http
            .post(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .body(bytes)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::read_json(resp).await
    }

    async fn patch(&self, path: &str, body: Value) -> ClientResult<Value> {
        let resp = self
            .http
            .patch(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::read_json(resp).await
    }

    async fn delete(&self, path: &str) -> ClientResult<Value> {
        let resp = self
            .http
            .delete(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::read_json(resp).await
    }

    // ---- Sessions (/api/sessions/*) ----

    pub async fn list_sessions(&self, closed: bool, query: Option<&str>) -> ClientResult<Vec<ConsoleSessionRow>> {
        let mut qs = Vec::new();
        if closed {
            qs.push("status=closed".to_string());
        }
        if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
            qs.push(format!("q={}", encode_segment(q)));
        }
        let path = if qs.is_empty() { "/sessions".to_string() } else { format!("/sessions?{}", qs.join("&")) };
        Ok(parse_sessions(&self.get(&path).await?, closed))
    }

    pub async fn get_session(&self, id: &str) -> ClientResult<ConsoleSessionDetail> {
        let path = format!("/sessions/{}", encode_segment(id));
        Ok(parse_session_detail(id, &self.get(&path).await?))
    }

    pub async fn create_session(
        &self,
        prompt: &str,
        engine: Option<&str>,
        project: Option<&str>,
    ) -> ClientResult<(String, Option<String>)> {
        let v = self
            .post("/sessions", json!({ "prompt": prompt, "engine": engine, "project": project }))
            .await?;
        let s = v.get("session").cloned().unwrap_or(Value::Null);
        Ok((str_field(&s, "id").unwrap_or_default(), non_empty_str(&s, "project")))
    }

    pub async fn send_message(
        &self,
        session_id: &str,
        prompt: &str,
        redirect: Option<bool>,
        queue: Option<bool>,
    ) -> ClientResult<Value> {
        let path = format!("/sessions/{}/messages", encode_segment(session_id));
        self.post(&path, json!({ "prompt": prompt, "redirect": redirect, "queue": queue })).await
    }

    pub async fn stop_session(&self, session_id: &str) -> ClientResult<()> {
        let path = format!("/sessions/{}/stop", encode_segment(session_id));
        self.post_empty(&path).await.map(|_| ())
    }

    pub async fn close_session(&self, session_id: &str) -> ClientResult<()> {
        let path = format!("/sessions/{}/close", encode_segment(session_id));
        self.post_empty(&path).await.map(|_| ())
    }

    pub async fn get_session_queue(&self, session_id: &str) -> ClientResult<Vec<String>> {
        let path = format!("/sessions/{}/queue", encode_segment(session_id));
        Ok(string_list(&self.get(&path).await?, "queue"))
    }

    pub async fn remove_session_queue_item(&self, session_id: &str, index: usize) -> ClientResult<Vec<String>> {
        let path = format!("/sessions/{}/queue/{index}", encode_segment(session_id));
        Ok(string_list(&self.delete(&path).await?, "queue"))
    }

    pub async fn get_session_permissions(&self, session_id: &str) -> ClientResult<ConsoleSessionPermissions> {
        let path = format!("/sessions/{}/permissions", encode_segment(session_id));
        Ok(parse_session_permissions(session_id, &self.get(&path).await?))
    }

    pub async fn update_session_permissions(
        &self,
        session_id: &str,
        dirs: Option<&[String]>,
        mcp: Option<&[String]>,
        permission_mode: Option<Option<&str>>,
        resume_prompt: Option<&str>,
    ) -> ClientResult<ConsoleSessionPermissions> {
        let mut body = serde_json::Map::new();
        if let Some(d) = dirs {
            body.insert("dirs".into(), json!(d));
        }
        if let Some(m) = mcp {
            body.insert("mcp".into(), json!(m));
        }
        if let Some(pm) = permission_mode {
            body.insert("permissionMode".into(), pm.map(|s| json!(s)).unwrap_or(Value::Null));
        }
        if let Some(rp) = resume_prompt {
            body.insert("resumePrompt".into(), json!(rp));
        }
        let path = format!("/sessions/{}/permissions", encode_segment(session_id));
        let v = self.post(&path, Value::Object(body)).await?;
        Ok(parse_session_permissions(session_id, &v))
    }

    pub async fn set_session_goal(&self, session_id: &str, goal_id: Option<i64>) -> ClientResult<Value> {
        let path = format!("/sessions/{}/goal", encode_segment(session_id));
        self.post(&path, json!({ "goalId": goal_id })).await
    }

    pub async fn skills(&self) -> ClientResult<Value> {
        self.get("/skills").await
    }

    pub async fn services(&self) -> ClientResult<Value> {
        self.get("/services").await
    }

    pub async fn open_target(&self, target: &str) -> ClientResult<Value> {
        self.post("/open", json!({ "target": target })).await
    }

    pub async fn upload_attachment(&self, name: &str, bytes: Vec<u8>) -> ClientResult<Value> {
        let path = format!("/attachments?name={}", encode_segment(name));
        self.post_bytes(&path, bytes).await
    }

    pub async fn read_file(&self, file_path: &str, as_html: bool) -> ClientResult<Vec<u8>> {
        let mut path = format!("/file?path={}", encode_segment(file_path));
        if as_html {
            path.push_str("&as=html");
        }
        self.get_bytes(&path).await
    }

    // ---- Approvals (/api/approvals/*) ----

    pub async fn approvals(&self) -> ClientResult<Vec<ConsoleApproval>> {
        Ok(parse_approvals(&self.get("/approvals").await?))
    }

    pub async fn answer_approval(
        &self,
        id: &str,
        allow: bool,
        answers: Option<&Value>,
        message: Option<&str>,
    ) -> ClientResult<Value> {
        let path = format!("/approvals/{}", encode_segment(id));
        self.post(&path, json!({ "allow": allow, "answers": answers, "message": message }))
            .await
    }

    // ---- Goals (/api/goals/*, /api/parked/*, /api/autopilot/tick, /api/limits*) ----

    pub async fn goals_raw(&self) -> ClientResult<Value> {
        self.get("/goals").await
    }

    pub async fn goals(&self) -> ClientResult<(Vec<ConsoleGoalRow>, Vec<ConsoleParkedRow>)> {
        let v = self.get("/goals").await?;
        Ok((parse_goals(&v), parse_parked(&v)))
    }

    pub async fn create_goal(
        &self,
        title: &str,
        project: Option<&str>,
        done_when: &str,
        non_goals: &str,
        session: Option<&str>,
        kind: Option<&str>,
    ) -> ClientResult<Value> {
        self.post(
            "/goals",
            json!({
                "title": title,
                "project": project,
                "doneWhen": done_when,
                "nonGoals": non_goals,
                "session": session,
                "kind": kind,
            }),
        )
        .await
    }

    pub async fn update_goal(&self, id: i64, patch: Value) -> ClientResult<Value> {
        self.patch(&format!("/goals/{id}"), patch).await
    }

    pub async fn start_for_goal(
        &self,
        id: i64,
        prompt: &str,
        engine: Option<&str>,
        model: Option<&str>,
    ) -> ClientResult<Value> {
        self.post(
            &format!("/goals/{id}/start"),
            json!({ "prompt": prompt, "engine": engine, "model": model }),
        )
        .await
    }

    pub async fn goal_events(&self, id: i64) -> ClientResult<Vec<ConsoleGoalEvent>> {
        Ok(parse_goal_events(id, &self.get(&format!("/goals/{id}/events")).await?))
    }

    pub async fn reopen_goal(&self, id: i64, reason: &str) -> ClientResult<Value> {
        self.post(&format!("/goals/{id}/reopen"), json!({ "reason": reason })).await
    }

    pub async fn move_into_goal(&self, goal_id: i64, kind: &str, item_id: i64) -> ClientResult<Value> {
        self.post(&format!("/goals/{goal_id}/items"), json!({ "kind": kind, "id": item_id }))
            .await
    }

    pub async fn dismiss_parked(&self, id: i64) -> ClientResult<Value> {
        self.delete(&format!("/parked/{id}")).await
    }

    pub async fn autopilot_tick(&self) -> ClientResult<Value> {
        self.post_empty("/autopilot/tick").await
    }

    pub async fn limits(&self) -> ClientResult<Value> {
        self.get("/limits").await
    }

    pub async fn refresh_limits(&self) -> ClientResult<Value> {
        self.post_empty("/limits/refresh").await
    }

    // ---- Proposals (/api/proposals/*) ----

    pub async fn proposals(&self) -> ClientResult<Vec<ConsoleProposalRow>> {
        Ok(parse_proposals(&self.get("/proposals").await?))
    }

    pub async fn approve_proposal(
        &self,
        id: i64,
        details: Option<&str>,
        engine: Option<&str>,
        fresh: bool,
    ) -> ClientResult<Value> {
        self.post(
            &format!("/proposals/{id}/approve"),
            json!({ "details": details, "engine": engine, "fresh": fresh }),
        )
        .await
    }

    pub async fn promote_proposal(&self, id: i64, done_when: &str, non_goals: &str) -> ClientResult<Value> {
        self.post(
            &format!("/proposals/{id}/goal"),
            json!({ "doneWhen": done_when, "nonGoals": non_goals }),
        )
        .await
    }

    pub async fn dismiss_proposal(&self, id: i64) -> ClientResult<Value> {
        self.delete(&format!("/proposals/{id}")).await
    }

    // ---- Gates (/api/gates/*) ----

    pub async fn gate_diff(&self, proposal_id: i64) -> ClientResult<ConsoleGateDiff> {
        Ok(parse_gate_diff(proposal_id, &self.get(&format!("/gates/{proposal_id}/diff")).await?))
    }

    pub async fn gate_commit(&self, proposal_id: i64, message: Option<&str>) -> ClientResult<Value> {
        self.post(&format!("/gates/{proposal_id}/commit"), json!({ "message": message }))
            .await
    }

    // ---- Batches (/api/batches*) ----

    pub async fn batches(&self, goal_id: Option<i64>) -> ClientResult<Vec<ConsoleBatchRow>> {
        let path = match goal_id {
            Some(gid) => format!("/batches?goalId={gid}"),
            None => "/batches".to_string(),
        };
        Ok(parse_batches(&self.get(&path).await?))
    }

    pub async fn get_batch(&self, id: i64) -> ClientResult<ConsoleBatchRow> {
        let v = self.get(&format!("/batches/{id}")).await?;
        parse_batch(&v).ok_or_else(|| format!("malformed batch response for #{id}"))
    }

    pub async fn create_batch(&self, payload: Value) -> ClientResult<ConsoleBatchRow> {
        let v = self.post("/batches", payload).await?;
        parse_batch(&v).ok_or_else(|| "malformed create_batch response".to_string())
    }

    pub async fn merge_batch(&self, id: i64) -> ClientResult<Value> {
        self.post_empty(&format!("/batches/{id}/merge")).await
    }

    pub async fn cancel_batch(&self, id: i64) -> ClientResult<Value> {
        self.post_empty(&format!("/batches/{id}/cancel")).await
    }

    pub async fn resolve_batch(&self, id: i64) -> ClientResult<Value> {
        self.post_empty(&format!("/batches/{id}/resolve")).await
    }

    pub async fn review_batch(&self, id: i64, profile: Option<&str>) -> ClientResult<Value> {
        let body = match profile {
            Some(p) if !p.trim().is_empty() => serde_json::json!({ "profile": p.trim() }),
            _ => serde_json::json!({}),
        };
        self.post(&format!("/batches/{id}/review"), body).await
    }

    pub async fn fix_batch_findings(&self, id: i64, finding_ids: Vec<String>) -> ClientResult<Value> {
        self.post(
            &format!("/batches/{id}/fix"),
            serde_json::json!({ "findingIds": finding_ids }),
        )
        .await
    }

    // ---- Hub 1: Projects (/api/projects*) ----

    pub async fn projects(&self) -> ClientResult<Value> {
        self.get("/projects").await
    }

    pub async fn update_project(
        &self,
        name: &str,
        category: Option<&str>,
        archived: Option<bool>,
        tools: Option<&[String]>,
    ) -> ClientResult<Value> {
        self.post(
            "/projects",
            json!({ "name": name, "category": category, "archived": archived, "tools": tools }),
        )
        .await
    }

    pub async fn rename_project(&self, name: &str, new_name: &str, merge: bool) -> ClientResult<Value> {
        let path = format!("/projects/{}/rename", encode_segment(name));
        self.post(&path, json!({ "newName": new_name, "merge": merge })).await
    }

    pub async fn delete_project(&self, name: &str) -> ClientResult<Value> {
        self.delete(&format!("/projects/{}", encode_segment(name))).await
    }

    pub async fn update_project_context(
        &self,
        name: &str,
        toggle_index: Option<usize>,
        add_step: Option<&str>,
        raw: Option<&str>,
    ) -> ClientResult<Value> {
        let path = format!("/projects/{}/context", encode_segment(name));
        self.post(&path, json!({ "toggleIndex": toggle_index, "addStep": add_step, "raw": raw }))
            .await
    }

    pub async fn tag_project(&self, kind: &str, item_ref: &str, project: &str) -> ClientResult<Value> {
        self.post("/projects/tag", json!({ "kind": kind, "ref": item_ref, "project": project }))
            .await
    }

    // ---- Hub 2: Jobs (/api/jobs*) ----

    pub async fn jobs(&self) -> ClientResult<Value> {
        self.get("/jobs").await
    }

    pub async fn create_job(&self, payload: Value) -> ClientResult<Value> {
        self.post("/jobs", payload).await
    }

    pub async fn update_job(&self, key: &str, patch: Value) -> ClientResult<Value> {
        self.patch(&format!("/jobs/{}", encode_segment(key)), patch).await
    }

    pub async fn delete_job(&self, key: &str) -> ClientResult<Value> {
        self.delete(&format!("/jobs/{}", encode_segment(key))).await
    }

    pub async fn run_job_now(&self, key: &str) -> ClientResult<Value> {
        self.post_empty(&format!("/jobs/{}/run", encode_segment(key))).await
    }

    // ---- Hub 3: Launchpad (/api/shortcuts*) ----

    pub async fn shortcuts(&self) -> ClientResult<Value> {
        self.get("/shortcuts").await
    }

    pub async fn add_shortcut(&self, label: &str, kind: &str, value: &str) -> ClientResult<Value> {
        self.post("/shortcuts", json!({ "label": label, "kind": kind, "value": value }))
            .await
    }

    // ---- Notes (/api/notes*) ----
    pub async fn notes(&self) -> ClientResult<Value> {
        self.get("/notes").await
    }

    pub async fn add_note(&self, text: &str) -> ClientResult<Value> {
        self.post("/notes", json!({ "text": text })).await
    }

    pub async fn update_note(&self, id: i64, text: &str) -> ClientResult<Value> {
        self.patch(&format!("/notes/{id}"), json!({ "text": text })).await
    }

    pub async fn delete_note(&self, id: i64) -> ClientResult<()> {
        self.delete(&format!("/notes/{id}")).await.map(|_| ())
    }

    pub async fn delete_shortcut(&self, id: i64) -> ClientResult<()> {
        self.delete(&format!("/shortcuts/{id}")).await.map(|_| ())
    }

    pub async fn open_shortcut(&self, id: i64, values: &HashMap<String, String>) -> ClientResult<Value> {
        self.post(&format!("/shortcuts/{id}/open"), json!({ "values": values }))
            .await
    }

    // ---- Hub 4: Plugins (/api/plugins*) ----

    pub async fn plugins(&self) -> ClientResult<Value> {
        self.get("/plugins").await
    }

    pub async fn inspect_plugin(&self, source: &str, target: &str) -> ClientResult<Value> {
        self.post("/plugins/inspect", json!({ "source": source, "target": target }))
            .await
    }

    pub async fn install_plugin(&self, source: &str, target: &str, name: Option<&str>) -> ClientResult<Value> {
        self.post("/plugins/install", json!({ "source": source, "target": target, "name": name }))
            .await
    }

    pub async fn toggle_plugin(&self, name: &str, enabled: bool) -> ClientResult<Value> {
        self.patch(&format!("/plugins/{}", encode_segment(name)), json!({ "enabled": enabled }))
            .await
    }

    pub async fn delete_plugin(&self, name: &str) -> ClientResult<Value> {
        self.delete(&format!("/plugins/{}", encode_segment(name))).await
    }

    pub async fn get_plugin_config(&self, name: &str) -> ClientResult<Value> {
        self.get(&format!("/plugins/{}/config", encode_segment(name))).await
    }

    pub async fn save_plugin_config(&self, name: &str, config: Value) -> ClientResult<Value> {
        self.post(&format!("/plugins/{}/config", encode_segment(name)), config).await
    }

    pub async fn delete_plugin_config(&self, name: &str) -> ClientResult<Value> {
        self.delete(&format!("/plugins/{}/config", encode_segment(name))).await
    }

    // ---- Hub 5: MCPs (/api/mcps*) ----

    pub async fn mcps(&self) -> ClientResult<Value> {
        self.get("/mcps").await
    }

    pub async fn add_mcp(&self, payload: Value) -> ClientResult<Value> {
        self.post("/mcps", payload).await
    }

    pub async fn delete_mcp(&self, name: &str) -> ClientResult<Value> {
        self.delete(&format!("/mcps/{}", encode_segment(name))).await
    }

    // ---- Hub 6: Library (/api/library*, /api/search, /api/stats) ----

    pub async fn library(&self) -> ClientResult<Value> {
        self.get("/library").await
    }

    pub async fn library_gaps(&self) -> ClientResult<Value> {
        self.get("/library/gaps").await
    }

    pub async fn search_library(&self, query: &str) -> ClientResult<Value> {
        self.get(&format!("/search?q={}", encode_segment(query))).await
    }

    pub async fn stats(&self) -> ClientResult<Value> {
        self.get("/stats").await
    }

    pub async fn move_library_doc(&self, from: &str, to: &str) -> ClientResult<Value> {
        self.post("/library/move", json!({ "from": from, "to": to })).await
    }

    pub async fn trash_library_doc(&self, path: &str) -> ClientResult<Value> {
        self.post("/library/trash", json!({ "path": path })).await
    }

    pub async fn create_library_folder(&self, path: &str) -> ClientResult<Value> {
        self.post("/library/folder", json!({ "path": path })).await
    }

    pub async fn reveal_library_path(&self, path: &str) -> ClientResult<Value> {
        self.post("/library/reveal", json!({ "path": path })).await
    }

    pub async fn upload_library_file(&self, dir: &str, name: &str, bytes: Vec<u8>) -> ClientResult<Value> {
        let path = format!("/library/upload?dir={}&name={}", encode_segment(dir), encode_segment(name));
        self.post_bytes(&path, bytes).await
    }

    pub async fn read_library_file(&self, file_path: &str, as_html: bool) -> ClientResult<Vec<u8>> {
        let mut path = format!("/library/file?path={}", encode_segment(file_path));
        if as_html {
            path.push_str("&as=html");
        }
        self.get_bytes(&path).await
    }

    // ---- Hub 7: Links (/api/links*) ----

    pub async fn links(&self) -> ClientResult<Value> {
        self.get("/links").await
    }

    pub async fn add_link(&self, name: &str, path: &str) -> ClientResult<Value> {
        self.post("/links", json!({ "name": name, "path": path })).await
    }

    pub async fn add_each_link(&self, path: &str) -> ClientResult<Value> {
        self.post("/links/each", json!({ "path": path })).await
    }

    pub async fn delete_link(&self, name: &str) -> ClientResult<()> {
        self.delete(&format!("/links/{}", encode_segment(name))).await.map(|_| ())
    }

    pub async fn link_files(&self, name: &str) -> ClientResult<Value> {
        self.get(&format!("/links/{}/files", encode_segment(name))).await
    }

    pub async fn get_link_map(&self, name: &str) -> ClientResult<Value> {
        self.get(&format!("/links/{}/map", encode_segment(name))).await
    }

    pub async fn build_link_map(&self, name: &str, force: bool, tokens: Option<usize>) -> ClientResult<Value> {
        let path = format!("/links/{}/map", encode_segment(name));
        self.post(&path, json!({ "force": force, "tokens": tokens })).await
    }

    pub async fn move_link_file(&self, name: &str, from: &str, to: &str) -> ClientResult<Value> {
        let path = format!("/links/{}/move", encode_segment(name));
        self.post(&path, json!({ "from": from, "to": to })).await
    }

    pub async fn trash_link_file(&self, name: &str, file_path: &str) -> ClientResult<Value> {
        let path = format!("/links/{}/trash", encode_segment(name));
        self.post(&path, json!({ "path": file_path })).await
    }

    pub async fn read_link_file(&self, name: &str, file_path: &str, as_html: bool) -> ClientResult<Vec<u8>> {
        let mut path = format!("/links/{}/file?path={}", encode_segment(name), encode_segment(file_path));
        if as_html {
            path.push_str("&as=html");
        }
        self.get_bytes(&path).await
    }

    // ---- Hub 8: History (/api/sessions?status=closed) ----

    pub async fn history(&self, query: Option<&str>) -> ClientResult<Vec<ConsoleSessionRow>> {
        self.list_sessions(true, query).await
    }

    // ---- Hub 9: Learn (/api/learn*, /api/study*) ----

    pub async fn learn(&self) -> ClientResult<Value> {
        self.get("/learn").await
    }

    pub async fn create_learn_subject(&self, name: &str) -> ClientResult<Value> {
        self.post("/learn/subjects", json!({ "name": name })).await
    }

    pub async fn upload_learn_source(&self, subject: &str, name: &str, bytes: Vec<u8>) -> ClientResult<Value> {
        let path = format!("/learn/{}/upload?name={}", encode_segment(subject), encode_segment(name));
        self.post_bytes(&path, bytes).await
    }

    pub async fn add_learn_note(&self, subject: &str, title: &str, text: &str) -> ClientResult<Value> {
        let path = format!("/learn/{}/note", encode_segment(subject));
        self.post(&path, json!({ "title": title, "text": text })).await
    }

    pub async fn reveal_learn_subject(&self, subject: &str) -> ClientResult<Value> {
        let path = format!("/learn/{}/reveal", encode_segment(subject));
        self.post_empty(&path).await
    }

    pub async fn study(&self) -> ClientResult<Value> {
        self.get("/study").await
    }

    pub async fn study_action(&self, action: &str, payload: Value) -> ClientResult<Value> {
        let path = format!("/study/{}", encode_segment(action));
        self.post(&path, payload).await
    }

    // ---- Hub 10: Routines (/api/routines*) ----

    pub async fn routines(&self) -> ClientResult<Value> {
        self.get("/routines").await
    }

    pub async fn run_routine(&self, name: &str) -> ClientResult<Value> {
        self.post_empty(&format!("/routines/{}/run", encode_segment(name))).await
    }

    pub async fn delete_routine(&self, name: &str) -> ClientResult<Value> {
        self.delete(&format!("/routines/{}", encode_segment(name))).await
    }

    // ---- Hub 11: Memories (/api/memories*) ----

    pub async fn memories(&self, query: Option<&str>, project: Option<&str>) -> ClientResult<Value> {
        let mut qs = Vec::new();
        if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
            qs.push(format!("q={}", encode_segment(q)));
        }
        if let Some(p) = project.map(str::trim).filter(|s| !s.is_empty()) {
            qs.push(format!("project={}", encode_segment(p)));
        }
        let path = if qs.is_empty() { "/memories".to_string() } else { format!("/memories?{}", qs.join("&")) };
        self.get(&path).await
    }

    pub async fn create_memory(
        &self,
        key: &str,
        content: &str,
        kind: &str,
        project: Option<&str>,
        source_session: Option<&str>,
    ) -> ClientResult<Value> {
        self.post(
            "/memories",
            json!({
                "key": key,
                "content": content,
                "kind": kind,
                "project": project,
                "sourceSession": source_session,
            }),
        )
        .await
    }

    pub async fn update_memory(
        &self,
        id: i64,
        key: Option<&str>,
        content: Option<&str>,
        kind: Option<&str>,
        project: Option<Option<&str>>,
    ) -> ClientResult<Value> {
        let mut body = serde_json::Map::new();
        if let Some(k) = key {
            body.insert("key".into(), json!(k));
        }
        if let Some(c) = content {
            body.insert("content".into(), json!(c));
        }
        if let Some(k) = kind {
            body.insert("kind".into(), json!(k));
        }
        if let Some(p) = project {
            body.insert("project".into(), p.map(|s| json!(s)).unwrap_or(Value::Null));
        }
        self.patch(&format!("/memories/{id}"), Value::Object(body)).await
    }

    pub async fn delete_memory(&self, id: i64) -> ClientResult<()> {
        self.delete(&format!("/memories/{id}")).await.map(|_| ())
    }

    // ---- Hub 12: Settings & Models (/api/settings*, /api/models*, /api/drive/*, /api/voice/*) ----

    pub async fn settings(&self) -> ClientResult<ConsoleSettingsSnapshot> {
        Ok(parse_settings(&self.get("/settings").await?))
    }

    pub async fn update_settings(&self, patch: Value) -> ClientResult<ConsoleSettingsSnapshot> {
        Ok(parse_settings(&self.patch("/settings", patch).await?))
    }

    pub async fn choose_workspace(&self, path: &str) -> ClientResult<Value> {
        self.post("/settings/workspace", json!({ "path": path })).await
    }

    pub async fn settings_checks(&self) -> ClientResult<Value> {
        self.get("/settings/checks").await
    }

    pub async fn test_claude_check(&self) -> ClientResult<Value> {
        self.post_empty("/settings/checks/claude").await
    }

    pub async fn telegram_status(&self) -> ClientResult<Value> {
        self.get("/settings/telegram").await
    }

    pub async fn set_telegram_token(&self, token: &str) -> ClientResult<Value> {
        self.post("/settings/telegram/token", json!({ "token": token })).await
    }

    pub async fn forget_telegram(&self) -> ClientResult<Value> {
        self.delete("/settings/telegram").await
    }

    pub async fn drive_status(&self) -> ClientResult<Value> {
        self.get("/drive/status").await
    }

    pub async fn save_drive_client(&self, json_bytes: Vec<u8>) -> ClientResult<Value> {
        self.post_bytes("/settings/drive/client", json_bytes).await
    }

    pub async fn drive_login(&self) -> ClientResult<Value> {
        self.post_empty("/drive/login").await
    }

    pub async fn drive_sign_out(&self) -> ClientResult<Value> {
        self.delete("/settings/drive/token").await
    }

    pub async fn voice_keys(&self) -> ClientResult<Value> {
        self.get("/settings/voice-keys").await
    }

    pub async fn save_voice_key(&self, provider: &str, api_key: &str) -> ClientResult<Value> {
        self.post("/settings/voice-keys", json!({ "provider": provider, "apiKey": api_key }))
            .await
    }

    pub async fn delete_voice_key(&self, provider: &str) -> ClientResult<Value> {
        self.delete(&format!("/settings/voice-keys/{}", encode_segment(provider)))
            .await
    }

    pub async fn models(&self) -> ClientResult<ConsoleModelCatalog> {
        Ok(parse_models(&self.get("/models").await?))
    }

    pub async fn refresh_models(&self) -> ClientResult<ConsoleModelCatalog> {
        Ok(parse_models(&self.post_empty("/models/refresh").await?))
    }

    pub async fn voice_voices(&self, provider: Option<&str>) -> ClientResult<Value> {
        let path = match provider.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => format!("/voice/voices?provider={}", encode_segment(p)),
            None => "/voice/voices".to_string(),
        };
        self.get(&path).await
    }

    pub async fn kokoro_status(&self) -> ClientResult<Value> {
        self.get("/voice/kokoro/status").await
    }

    pub async fn kokoro_install(&self, variant: Option<&str>) -> ClientResult<Value> {
        let path = match variant.map(str::trim).filter(|s| !s.is_empty()) {
            Some(v) => format!("/voice/kokoro/install?variant={}", encode_segment(v)),
            None => "/voice/kokoro/install".to_string(),
        };
        self.post_empty(&path).await
    }

    pub async fn parakeet_status(&self) -> ClientResult<Value> {
        self.get("/voice/parakeet/status").await
    }

    pub async fn parakeet_install(&self, variant: Option<&str>) -> ClientResult<Value> {
        let path = match variant.map(str::trim).filter(|s| !s.is_empty()) {
            Some(v) => format!("/voice/parakeet/install?variant={}", encode_segment(v)),
            None => "/voice/parakeet/install".to_string(),
        };
        self.post_empty(&path).await
    }

    // ---- Hub convenience loaders ----

    /// Loads the primary payload for one of the 13 hubs.
    pub async fn load_hub(&self, hub: HubId) -> ClientResult<Value> {
        match hub {
            HubId::Projects => self.projects().await,
            HubId::Jobs => self.jobs().await,
            HubId::Launchpad => self.shortcuts().await,
            HubId::Plugins => self.plugins().await,
            HubId::Mcps => self.mcps().await,
            HubId::Library => {
                let (docs, gaps) = tokio::join!(self.library(), self.library_gaps());
                let mut root = docs?;
                if let (Ok(g), Some(obj)) = (gaps, root.as_object_mut()) {
                    if let Some(gap_val) = g.get("gaps") {
                        obj.insert("gaps".into(), gap_val.clone());
                    }
                }
                Ok(root)
            }
            HubId::Links => {
                let (links, services) = tokio::join!(self.links(), self.services());
                let mut root = links?;
                if let (Ok(sv), Some(obj)) = (services, root.as_object_mut()) {
                    if let Some(list) = sv.get("services") {
                        obj.insert("services".into(), list.clone());
                    }
                }
                Ok(root)
            }
            HubId::History => self.get("/sessions?status=closed").await,
            HubId::Learn => self.learn().await,
            HubId::Routines => self.routines().await,
            HubId::Memories => self.memories(None, None).await,
            HubId::Notes => self.notes().await,
            HubId::Settings => self.get("/settings").await,
        }
    }

    /// Fetches counts across the hubs in parallel (best-effort; unreachable slices default to 0).
    pub async fn hub_counts(&self) -> HashMap<HubId, usize> {
        let (projects, jobs, shortcuts, plugins, mcps, stats, links, learn, routines, memories) = tokio::join!(
            self.projects(),
            self.jobs(),
            self.shortcuts(),
            self.plugins(),
            self.mcps(),
            self.stats(),
            self.links(),
            self.learn(),
            self.routines(),
            self.memories(None, None),
        );
        let null = Value::Null;
        parse_hub_counts(
            projects.as_ref().unwrap_or(&null),
            jobs.as_ref().unwrap_or(&null),
            shortcuts.as_ref().unwrap_or(&null),
            plugins.as_ref().unwrap_or(&null),
            mcps.as_ref().unwrap_or(&null),
            stats.as_ref().unwrap_or(&null),
            links.as_ref().unwrap_or(&null),
            learn.as_ref().unwrap_or(&null),
            routines.as_ref().unwrap_or(&null),
            memories.as_ref().unwrap_or(&null),
        )
    }
}

// ---------------------------------------------------------------------------------------------
// Bridge runtime
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct FocusState {
    session_id: Option<String>,
    goal_id: Option<i64>,
    hub: Option<HubId>,
}

async fn refresh_core(client: &ConsoleClient, out: &Sender<ConsoleBridgeCommand>, focus: &Arc<Mutex<FocusState>>) {
    let (sel_session, sel_goal, sel_hub) = {
        let f = focus.lock().unwrap();
        (f.session_id.clone(), f.goal_id, f.hub)
    };
    let (sessions, approvals, goals, proposals, settings, models) = tokio::join!(
        client.list_sessions(false, None),
        client.approvals(),
        client.goals(),
        client.proposals(),
        client.settings(),
        client.models(),
    );
    if let Ok(s) = sessions {
        let _ = out.try_send(ConsoleBridgeCommand::SetSessions(s));
    }
    if let Ok(a) = approvals {
        let _ = out.try_send(ConsoleBridgeCommand::SetApprovals(a));
    }
    if let Ok((g, p)) = goals {
        let _ = out.try_send(ConsoleBridgeCommand::SetGoals(g));
        let _ = out.try_send(ConsoleBridgeCommand::SetParked(p));
    }
    if let Ok(pr) = proposals {
        let _ = out.try_send(ConsoleBridgeCommand::SetProposals(pr));
    }
    if let Ok(st) = settings {
        let _ = out.try_send(ConsoleBridgeCommand::SetSettings(st));
    }
    if let Ok(m) = models {
        let _ = out.try_send(ConsoleBridgeCommand::SetModels(m));
    }

    if let Some(sid) = sel_session {
        let (detail, queue, perms) = tokio::join!(
            client.get_session(&sid),
            client.get_session_queue(&sid),
            client.get_session_permissions(&sid),
        );
        if let Ok(detail) = detail {
            let _ = out.try_send(ConsoleBridgeCommand::SetSessionDetail(detail));
        }
        if let Ok(queue) = queue {
            let _ = out.try_send(ConsoleBridgeCommand::SetSessionQueue { session_id: sid.clone(), queue });
        }
        if let Ok(perms) = perms {
            let _ = out.try_send(ConsoleBridgeCommand::SetSessionPermissions(perms));
        }
    }
    if let Some(gid) = sel_goal {
        let (ev, batches) = tokio::join!(client.goal_events(gid), client.batches(Some(gid)));
        if let Ok(ev) = ev {
            let _ = out.try_send(ConsoleBridgeCommand::SetGoalEvents { goal_id: gid, events: ev });
        }
        if let Ok(b) = batches {
            let _ = out.try_send(ConsoleBridgeCommand::SetBatches(b));
        }
    }
    if let Some(hub) = sel_hub {
        let (data, counts) = tokio::join!(client.load_hub(hub), client.hub_counts());
        if let Ok(data) = data {
            let _ = out.try_send(ConsoleBridgeCommand::SetHubData { hub, data });
        }
        let _ = out.try_send(ConsoleBridgeCommand::SetHubCounts(counts));
    }
}

async fn refresh_hub_if_selected(
    hub: HubId,
    client: &ConsoleClient,
    out: &Sender<ConsoleBridgeCommand>,
    focus: &Arc<Mutex<FocusState>>,
) {
    let active_hub = focus.lock().unwrap().hub;
    if active_hub.is_none() {
        return;
    }
    if active_hub == Some(hub) {
        if let Ok(data) = client.load_hub(hub).await {
            let _ = out.try_send(ConsoleBridgeCommand::SetHubData { hub, data });
        }
    }
    let counts = client.hub_counts().await;
    let _ = out.try_send(ConsoleBridgeCommand::SetHubCounts(counts));
}

async fn handle_sse_value(
    val: &Value,
    client: &ConsoleClient,
    out: &Sender<ConsoleBridgeCommand>,
    focus: &Arc<Mutex<FocusState>>,
) {
    let Some(ev) = parse_sse_event(val) else { return };
    let _ = out.try_send(ConsoleBridgeCommand::SseEvent(ev.clone()));
    match ev {
        ConsoleSseEvent::Gap => refresh_core(client, out, focus).await,
        ConsoleSseEvent::GoalsChanged => {
            if let Ok((g, p)) = client.goals().await {
                let _ = out.try_send(ConsoleBridgeCommand::SetGoals(g));
                let _ = out.try_send(ConsoleBridgeCommand::SetParked(p));
            }
            let gid = focus.lock().unwrap().goal_id;
            if let Some(gid) = gid {
                if let Ok(events) = client.goal_events(gid).await {
                    let _ = out.try_send(ConsoleBridgeCommand::SetGoalEvents { goal_id: gid, events });
                }
            }
        }
        ConsoleSseEvent::SessionsChanged => {
            if let Ok(s) = client.list_sessions(false, None).await {
                let _ = out.try_send(ConsoleBridgeCommand::SetSessions(s));
            }
            let sel = focus.lock().unwrap().session_id.clone();
            if let Some(sid) = sel {
                if let Ok(detail) = client.get_session(&sid).await {
                    let _ = out.try_send(ConsoleBridgeCommand::SetSessionDetail(detail));
                }
            }
            refresh_hub_if_selected(HubId::History, client, out, focus).await;
        }
        ConsoleSseEvent::SessionUpdated { ref session } => {
            if let Ok(s) = client.list_sessions(false, None).await {
                let _ = out.try_send(ConsoleBridgeCommand::SetSessions(s));
            }
            let sel = focus.lock().unwrap().session_id.clone();
            if sel.as_deref() == Some(session.id.as_str()) {
                if let Ok(detail) = client.get_session(&session.id).await {
                    let _ = out.try_send(ConsoleBridgeCommand::SetSessionDetail(detail));
                }
            }
            if session.status == "closed" {
                refresh_hub_if_selected(HubId::History, client, out, focus).await;
            }
        }
        ConsoleSseEvent::SessionQueueUpdated { session_id, queue } => {
            let _ = out.try_send(ConsoleBridgeCommand::SetSessionQueue { session_id, queue });
        }
        ConsoleSseEvent::ApprovalsChanged => {
            if val.get("approvals").is_some_and(Value::is_array) {
                let _ = out.try_send(ConsoleBridgeCommand::SetApprovals(parse_approvals(val)));
            } else if let Ok(a) = client.approvals().await {
                let _ = out.try_send(ConsoleBridgeCommand::SetApprovals(a));
            }
        }
        ConsoleSseEvent::ProposalsChanged => {
            if let Ok(pr) = client.proposals().await {
                let _ = out.try_send(ConsoleBridgeCommand::SetProposals(pr));
            }
        }
        ConsoleSseEvent::BatchesChanged => {
            let gid = focus.lock().unwrap().goal_id;
            if let Ok(b) = client.batches(gid).await {
                let _ = out.try_send(ConsoleBridgeCommand::SetBatches(b));
            }
        }
        ConsoleSseEvent::ProjectsChanged => refresh_hub_if_selected(HubId::Projects, client, out, focus).await,
        ConsoleSseEvent::JobsChanged => refresh_hub_if_selected(HubId::Jobs, client, out, focus).await,
        ConsoleSseEvent::PluginsChanged => refresh_hub_if_selected(HubId::Plugins, client, out, focus).await,
        ConsoleSseEvent::McpsChanged => refresh_hub_if_selected(HubId::Mcps, client, out, focus).await,
        ConsoleSseEvent::LibraryChanged => {
            refresh_hub_if_selected(HubId::Library, client, out, focus).await;
            let learn_selected = focus.lock().unwrap().hub == Some(HubId::Learn);
            if learn_selected {
                if let Ok(data) = client.load_hub(HubId::Learn).await {
                    let _ = out.try_send(ConsoleBridgeCommand::SetHubData { hub: HubId::Learn, data });
                }
            }
        }
        ConsoleSseEvent::LinksChanged => refresh_hub_if_selected(HubId::Links, client, out, focus).await,
        ConsoleSseEvent::ShortcutsChanged => refresh_hub_if_selected(HubId::Launchpad, client, out, focus).await,
        ConsoleSseEvent::NotesChanged => refresh_hub_if_selected(HubId::Notes, client, out, focus).await,
        ConsoleSseEvent::MemoriesChanged => refresh_hub_if_selected(HubId::Memories, client, out, focus).await,
        ConsoleSseEvent::SettingsChanged => {
            if let Ok(st) = client.settings().await {
                let _ = out.try_send(ConsoleBridgeCommand::SetSettings(st));
            }
            refresh_hub_if_selected(HubId::Settings, client, out, focus).await;
            if focus.lock().unwrap().hub == Some(HubId::Settings) {
                let (parakeet, kokoro) = tokio::join!(client.parakeet_status(), client.kokoro_status());
                if let Ok(status) = parakeet {
                    let _ = out.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                        model: "parakeet".into(),
                        status,
                    });
                }
                if let Ok(status) = kokoro {
                    let _ = out.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                        model: "kokoro".into(),
                        status,
                    });
                }
            }
        }
        ConsoleSseEvent::ModelsChanged => {
            if let Ok(m) = client.models().await {
                let _ = out.try_send(ConsoleBridgeCommand::SetModels(m));
            }
        }
        ConsoleSseEvent::StudyChanged(ref v) => {
            let _ = out.try_send(ConsoleBridgeCommand::SetStudyState(v.get("study").cloned().unwrap_or_else(|| v.clone())));
        }
        ConsoleSseEvent::SessionLog { .. }
        | ConsoleSseEvent::SessionActivity { .. }
        | ConsoleSseEvent::TasksChanged
        | ConsoleSseEvent::LimitsChanged
        | ConsoleSseEvent::ClockChanged(_)
        | ConsoleSseEvent::A2ui { .. }
        | ConsoleSseEvent::FocusSession { .. }
        | ConsoleSseEvent::FocusProject { .. } => {}
    }
}

async fn run_sse_loop(
    base: String,
    token: String,
    client: ConsoleClient,
    out: Sender<ConsoleBridgeCommand>,
    focus: Arc<Mutex<FocusState>>,
) {
    let http = reqwest::Client::new();
    let url = format!("{}/api/events", base.trim_end_matches('/'));
    let mut last_event_id: Option<String> = None;

    loop {
        if out.is_closed() {
            break;
        }
        let mut req = http.get(&url).header(TOKEN_HEADER, &token);
        if let Some(ref id) = last_event_id {
            req = req.header("last-event-id", id);
        }
        match req.send().await {
            Ok(mut resp) if resp.status().is_success() => {
                let mut buf = String::new();
                while let Ok(Some(chunk)) = resp.chunk().await {
                    if out.is_closed() {
                        return;
                    }
                    buf.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some((block, rest)) = split_sse_block(&buf) {
                        let (id, data) = parse_sse_block(&block);
                        if id.is_some() {
                            last_event_id = id;
                        }
                        if let Some(raw) = data {
                            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                                handle_sse_value(&val, &client, &out, &focus).await;
                            }
                        }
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

fn send_err(tx: &Sender<ConsoleBridgeCommand>, e: String) {
    let _ = tx.try_send(ConsoleBridgeCommand::Error(short_err(&e)));
}

fn unix_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn spawn_console_attachment_upload(
    c: ConsoleClient,
    tx: Sender<ConsoleBridgeCommand>,
    name: String,
    bytes: Vec<u8>,
    make_cmd: impl FnOnce(String) -> ConsoleBridgeCommand + Send + 'static,
) {
    tauri::async_runtime::spawn(async move {
        match c.upload_attachment(&name, bytes).await {
            Ok(v) => {
                let path = v.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
                if path.is_empty() {
                    send_err(&tx, "Attachment upload returned no path".to_string());
                } else {
                    let _ = tx.try_send(make_cmd(path));
                }
            }
            Err(e) => send_err(&tx, e),
        }
    });
}

fn image_ext_for_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    }
}

fn map_console_dictation(cmd: IslandCommand) -> Vec<ConsoleBridgeCommand> {
    match cmd {
        IslandCommand::SetPhase(VoicePhase::Listening) => {
            vec![ConsoleBridgeCommand::Dictation(DictationPhase::Listening)]
        }
        IslandCommand::SetPhase(VoicePhase::Thinking) => {
            vec![ConsoleBridgeCommand::Dictation(DictationPhase::Transcribing)]
        }
        IslandCommand::SetPhase(_) => vec![ConsoleBridgeCommand::Dictation(DictationPhase::Idle)],
        IslandCommand::SetPointAskQuestion(text) => {
            let text = text.trim().to_string();
            if text.is_empty() {
                vec![]
            } else {
                vec![ConsoleBridgeCommand::DictationText(text)]
            }
        }
        _ => vec![],
    }
}

struct ConsoleDictation {
    port: u16,
    token: String,
    out: Sender<ConsoleBridgeCommand>,
    inner: Mutex<Option<Arc<(DictationRecorder, TtsPlayer)>>>,
}

impl ConsoleDictation {
    fn new(base: &str, token: String, out: Sender<ConsoleBridgeCommand>) -> Self {
        let port = base
            .rsplit(':')
            .next()
            .and_then(|p| p.trim_end_matches('/').parse::<u16>().ok())
            .unwrap_or(0);
        Self { port, token, out, inner: Mutex::new(None) }
    }

    fn get(&self) -> Option<Arc<(DictationRecorder, TtsPlayer)>> {
        if self.port == 0 {
            return None;
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Some(
            g.get_or_insert_with(|| {
                let (island_tx, island_rx) = async_channel::unbounded::<IslandCommand>();
                let out = self.out.clone();
                tauri::async_runtime::spawn(async move {
                    while let Ok(cmd) = island_rx.recv().await {
                        for c in map_console_dictation(cmd) {
                            let _ = out.try_send(c);
                        }
                    }
                });
                let tts = TtsPlayer::new(self.port, self.token.clone(), island_tx.clone());
                let rec = DictationRecorder::new(self.port, self.token.clone(), island_tx);
                Arc::new((rec, tts))
            })
            .clone(),
        )
    }

    fn is_started(&self) -> bool {
        self.inner.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    fn run(&self, f: impl FnOnce(&DictationRecorder, &TtsPlayer) + Send + 'static) {
        let Some(pair) = self.get() else { return };
        tauri::async_runtime::spawn_blocking(move || f(&pair.0, &pair.1));
    }
}

/// Handles one Console event. Requests run on their own tasks so a slow call never stalls the loop.
fn handle_event(
    ev: ConsoleBridgeEvent,
    client: &ConsoleClient,
    out: &Sender<ConsoleBridgeCommand>,
    active: &Arc<AtomicBool>,
    focus: &Arc<Mutex<FocusState>>,
    dictation: &ConsoleDictation,
) {
    let c = client.clone();
    let tx = out.clone();
    let f = focus.clone();

    match ev {
        ConsoleBridgeEvent::Opened => {
            active.store(true, Ordering::Release);
            tauri::async_runtime::spawn(async move { refresh_core(&c, &tx, &f).await });
        }
        ConsoleBridgeEvent::Closed => {
            active.store(false, Ordering::Release);
            if dictation.is_started() {
                dictation.run(|rec, _| rec.cancel());
                let _ = out.try_send(ConsoleBridgeCommand::Dictation(DictationPhase::Idle));
            }
        }
        ConsoleBridgeEvent::Refresh => {
            tauri::async_runtime::spawn(async move { refresh_core(&c, &tx, &f).await });
        }
        ConsoleBridgeEvent::SelectSession(session_id) => {
            {
                let mut g = focus.lock().unwrap();
                g.session_id = session_id.clone();
                if session_id.is_some() {
                    g.hub = None;
                }
            }
            if let Some(sid) = session_id {
                tauri::async_runtime::spawn(async move {
                    let (detail, queue, perms) = tokio::join!(
                        c.get_session(&sid),
                        c.get_session_queue(&sid),
                        c.get_session_permissions(&sid),
                    );
                    match detail {
                        Ok(d) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSessionDetail(d)); }
                        Err(e) => send_err(&tx, e),
                    }
                    if let Ok(q) = queue {
                        let _ = tx.try_send(ConsoleBridgeCommand::SetSessionQueue { session_id: sid.clone(), queue: q });
                    }
                    if let Ok(p) = perms {
                        let _ = tx.try_send(ConsoleBridgeCommand::SetSessionPermissions(p));
                    }
                });
            }
        }
        ConsoleBridgeEvent::SelectGoal(goal_id) => {
            {
                let mut g = focus.lock().unwrap();
                g.goal_id = goal_id;
                if goal_id.is_some() {
                    g.hub = None;
                }
            }
            if let Some(gid) = goal_id {
                tauri::async_runtime::spawn(async move {
                    let (events, batches) = tokio::join!(c.goal_events(gid), c.batches(Some(gid)));
                    match events {
                        Ok(ev) => { let _ = tx.try_send(ConsoleBridgeCommand::SetGoalEvents { goal_id: gid, events: ev }); }
                        Err(e) => send_err(&tx, e),
                    }
                    if let Ok(b) = batches {
                        let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b));
                    }
                });
            }
        }
        ConsoleBridgeEvent::LoadHub(hub) => {
            focus.lock().unwrap().hub = Some(hub);
            tauri::async_runtime::spawn(async move {
                let (data, counts) = tokio::join!(c.load_hub(hub), c.hub_counts());
                match data {
                    Ok(data) => { let _ = tx.try_send(ConsoleBridgeCommand::SetHubData { hub, data }); }
                    Err(e) => send_err(&tx, e),
                }
                let _ = tx.try_send(ConsoleBridgeCommand::SetHubCounts(counts));
                if hub == HubId::Settings {
                    let (parakeet, kokoro) = tokio::join!(c.parakeet_status(), c.kokoro_status());
                    if let Ok(status) = parakeet {
                        let _ = tx.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                            model: "parakeet".into(),
                            status,
                        });
                    }
                    if let Ok(status) = kokoro {
                        let _ = tx.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                            model: "kokoro".into(),
                            status,
                        });
                    }
                }
            });
        }
        ConsoleBridgeEvent::RefreshHubCounts => {
            tauri::async_runtime::spawn(async move {
                let counts = c.hub_counts().await;
                let _ = tx.try_send(ConsoleBridgeCommand::SetHubCounts(counts));
            });
        }

        // ---- Sessions ----
        ConsoleBridgeEvent::ListSessions { closed, query } => {
            tauri::async_runtime::spawn(async move {
                match c.list_sessions(closed, query.as_deref()).await {
                    Ok(list) => {
                        let cmd = if closed {
                            ConsoleBridgeCommand::SetHistorySessions(list)
                        } else {
                            ConsoleBridgeCommand::SetSessions(list)
                        };
                        let _ = tx.try_send(cmd);
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadSession { session_id } => {
            {
                let mut g = focus.lock().unwrap();
                g.session_id = Some(session_id.clone());
                g.hub = None;
            }
            tauri::async_runtime::spawn(async move {
                let (detail, queue, perms) = tokio::join!(
                    c.get_session(&session_id),
                    c.get_session_queue(&session_id),
                    c.get_session_permissions(&session_id),
                );
                match detail {
                    Ok(d) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSessionDetail(d)); }
                    Err(e) => send_err(&tx, e),
                }
                if let Ok(queue) = queue {
                    let _ = tx.try_send(ConsoleBridgeCommand::SetSessionQueue { session_id: session_id.clone(), queue });
                }
                if let Ok(p) = perms {
                    let _ = tx.try_send(ConsoleBridgeCommand::SetSessionPermissions(p));
                }
            });
        }
        ConsoleBridgeEvent::CreateSession { prompt, engine, project } => {
            let prompt = prompt.trim().to_string();
            if prompt.is_empty() {
                return;
            }
            tauri::async_runtime::spawn(async move {
                match c.create_session(&prompt, engine.as_deref(), project.as_deref()).await {
                    Ok((session_id, project)) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::SessionCreated { session_id, project });
                        if let Ok(s) = c.list_sessions(false, None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetSessions(s));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::SendMessage { session_id, prompt, redirect, queue } => {
            tauri::async_runtime::spawn(async move {
                match c.send_message(&session_id, &prompt, redirect, queue).await {
                    Ok(_) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::MessageSent { session_id: session_id.clone() });
                        // Show the new turn right away instead of waiting for the next refresh.
                        if let Ok(d) = c.get_session(&session_id).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetSessionDetail(d));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::StopSession { session_id } => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = c.stop_session(&session_id).await {
                    send_err(&tx, e);
                }
            });
        }
        ConsoleBridgeEvent::CloseSession { session_id } => {
            tauri::async_runtime::spawn(async move {
                match c.close_session(&session_id).await {
                    Ok(()) => {
                        if let Ok(s) = c.list_sessions(false, None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetSessions(s));
                        }
                        let counts = c.hub_counts().await;
                        let _ = tx.try_send(ConsoleBridgeCommand::SetHubCounts(counts));
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadSessionQueue { session_id } => {
            tauri::async_runtime::spawn(async move {
                match c.get_session_queue(&session_id).await {
                    Ok(queue) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSessionQueue { session_id, queue }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::RemoveSessionQueueItem { session_id, index } => {
            tauri::async_runtime::spawn(async move {
                match c.remove_session_queue_item(&session_id, index).await {
                    Ok(queue) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSessionQueue { session_id, queue }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadSessionPermissions { session_id } => {
            tauri::async_runtime::spawn(async move {
                match c.get_session_permissions(&session_id).await {
                    Ok(p) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSessionPermissions(p)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UpdateSessionPermissions { session_id, dirs, mcp, permission_mode, resume_prompt } => {
            tauri::async_runtime::spawn(async move {
                let pm = permission_mode.as_ref().map(|o| o.as_deref());
                match c.update_session_permissions(&session_id, dirs.as_deref(), mcp.as_deref(), pm, resume_prompt.as_deref()).await {
                    Ok(p) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSessionPermissions(p)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::SetSessionGoal { session_id, goal_id } => {
            tauri::async_runtime::spawn(async move {
                match c.set_session_goal(&session_id, goal_id).await {
                    Ok(_) => {
                        let (goals, sessions) = tokio::join!(c.goals(), c.list_sessions(false, None));
                        if let Ok((g, p)) = goals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                        if let Ok(s) = sessions {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetSessions(s));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::OpenTarget { target } => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = c.open_target(&target).await {
                    send_err(&tx, e);
                }
            });
        }

        // ---- Approvals ----
        ConsoleBridgeEvent::AnswerApproval { id, allow, answers, message } => {
            tauri::async_runtime::spawn(async move {
                match c.answer_approval(&id, allow, answers.as_ref(), message.as_deref()).await {
                    Ok(_) => {
                        if let Ok(a) = c.approvals().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetApprovals(a));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Goals ----
        ConsoleBridgeEvent::CreateGoal { title, project, done_when, non_goals, session, kind } => {
            tauri::async_runtime::spawn(async move {
                match c.create_goal(&title, project.as_deref(), &done_when, &non_goals, session.as_deref(), kind.as_deref()).await {
                    Ok(_) => {
                        if let Ok((g, p)) = c.goals().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UpdateGoal { id, patch } => {
            tauri::async_runtime::spawn(async move {
                let closes = patch.get("status").and_then(Value::as_str).is_some_and(|s| matches!(s, "done" | "dropped"));
                match c.update_goal(id, patch).await {
                    Ok(_) => {
                        if closes {
                            let (goals, proposals, sessions) = tokio::join!(c.goals(), c.proposals(), c.list_sessions(false, None));
                            if let Ok((g, p)) = goals {
                                let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                                let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                            }
                            if let Ok(pr) = proposals {
                                let _ = tx.try_send(ConsoleBridgeCommand::SetProposals(pr));
                            }
                            if let Ok(s) = sessions {
                                let _ = tx.try_send(ConsoleBridgeCommand::SetSessions(s));
                            }
                        } else if let Ok((g, p)) = c.goals().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::StartForGoal { id, prompt, engine, model } => {
            tauri::async_runtime::spawn(async move {
                match c.start_for_goal(id, &prompt, engine.as_deref(), model.as_deref()).await {
                    Ok(v) => {
                        if let Some(s) = v.get("session").and_then(parse_session) {
                            let _ = tx.try_send(ConsoleBridgeCommand::SessionCreated {
                                session_id: s.id,
                                project: s.project,
                            });
                        }
                        if let Ok(s) = c.list_sessions(false, None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetSessions(s));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadGoalEvents { id } => {
            tauri::async_runtime::spawn(async move {
                match c.goal_events(id).await {
                    Ok(events) => { let _ = tx.try_send(ConsoleBridgeCommand::SetGoalEvents { goal_id: id, events }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::ReopenGoal { id, reason } => {
            tauri::async_runtime::spawn(async move {
                match c.reopen_goal(id, &reason).await {
                    Ok(_) => {
                        if let Ok((g, p)) = c.goals().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::MoveIntoGoal { goal_id, kind, item_id } => {
            tauri::async_runtime::spawn(async move {
                match c.move_into_goal(goal_id, &kind, item_id).await {
                    Ok(_) => {
                        if let Ok((g, p)) = c.goals().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DismissParked { id } => {
            tauri::async_runtime::spawn(async move {
                match c.dismiss_parked(id).await {
                    Ok(_) => {
                        if let Ok((g, p)) = c.goals().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::AutopilotTick => {
            tauri::async_runtime::spawn(async move {
                match c.autopilot_tick().await {
                    Ok(_) => {
                        if let Ok((g, p)) = c.goals().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Proposals ----
        ConsoleBridgeEvent::ApproveProposal { id, details, engine, fresh } => {
            tauri::async_runtime::spawn(async move {
                match c.approve_proposal(id, details.as_deref(), engine.as_deref(), fresh).await {
                    Ok(v) => {
                        if let Some(s) = v.get("session").and_then(parse_session) {
                            let _ = tx.try_send(ConsoleBridgeCommand::SessionCreated {
                                session_id: s.id,
                                project: s.project,
                            });
                        }
                        let (goals, proposals) = tokio::join!(c.goals(), c.proposals());
                        if let Ok((g, p)) = goals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                        if let Ok(pr) = proposals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetProposals(pr));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::PromoteProposal { id, done_when, non_goals } => {
            tauri::async_runtime::spawn(async move {
                match c.promote_proposal(id, &done_when, &non_goals).await {
                    Ok(_) => {
                        let (goals, proposals) = tokio::join!(c.goals(), c.proposals());
                        if let Ok((g, p)) = goals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                        if let Ok(pr) = proposals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetProposals(pr));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DismissProposal { id } => {
            tauri::async_runtime::spawn(async move {
                match c.dismiss_proposal(id).await {
                    Ok(_) => {
                        let (goals, proposals) = tokio::join!(c.goals(), c.proposals());
                        if let Ok((g, p)) = goals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                        if let Ok(pr) = proposals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetProposals(pr));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Gates ----
        ConsoleBridgeEvent::LoadGateDiff { proposal_id } => {
            tauri::async_runtime::spawn(async move {
                match c.gate_diff(proposal_id).await {
                    Ok(diff) => { let _ = tx.try_send(ConsoleBridgeCommand::SetGateDiff(diff)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::CommitGate { proposal_id, message } => {
            tauri::async_runtime::spawn(async move {
                match c.gate_commit(proposal_id, message.as_deref()).await {
                    Ok(result) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::GateCommitted { proposal_id, result });
                        let (goals, proposals) = tokio::join!(c.goals(), c.proposals());
                        if let Ok((g, p)) = goals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetGoals(g));
                            let _ = tx.try_send(ConsoleBridgeCommand::SetParked(p));
                        }
                        if let Ok(pr) = proposals {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetProposals(pr));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Batches ----
        ConsoleBridgeEvent::LoadBatches { goal_id } => {
            tauri::async_runtime::spawn(async move {
                match c.batches(goal_id).await {
                    Ok(b) => { let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadBatch { id } => {
            tauri::async_runtime::spawn(async move {
                match c.get_batch(id).await {
                    Ok(b) => { let _ = tx.try_send(ConsoleBridgeCommand::SetBatchDetail(b)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::CreateBatch { payload } => {
            tauri::async_runtime::spawn(async move {
                match c.create_batch(payload).await {
                    Ok(batch) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::BatchCreated { batch });
                        if let Ok(b) = c.batches(None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::MergeBatch { id } => {
            tauri::async_runtime::spawn(async move {
                match c.merge_batch(id).await {
                    Ok(_) => {
                        if let Ok(b) = c.batches(None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::CancelBatch { id } => {
            tauri::async_runtime::spawn(async move {
                match c.cancel_batch(id).await {
                    Ok(_) => {
                        if let Ok(b) = c.batches(None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::ResolveBatch { id } => {
            tauri::async_runtime::spawn(async move {
                match c.resolve_batch(id).await {
                    Ok(_) => {
                        if let Ok(b) = c.batches(None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::ReviewBatch { id, profile } => {
            tauri::async_runtime::spawn(async move {
                match c.review_batch(id, profile.as_deref()).await {
                    Ok(_) => {
                        if let Ok(b) = c.batches(None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::FixBatchFindings { id, finding_ids } => {
            tauri::async_runtime::spawn(async move {
                match c.fix_batch_findings(id, finding_ids).await {
                    Ok(_) => {
                        if let Ok(b) = c.batches(None).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetBatches(b));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 1: Projects ----
        ConsoleBridgeEvent::UpdateProject { name, category, archived, tools } => {
            tauri::async_runtime::spawn(async move {
                match c.update_project(&name, category.as_deref(), archived, tools.as_deref()).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Projects, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::RenameProject { name, new_name, merge } => {
            tauri::async_runtime::spawn(async move {
                match c.rename_project(&name, &new_name, merge).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Projects, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteProject { name } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_project(&name).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Projects, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UpdateProjectContext { name, toggle_index, add_step, raw } => {
            tauri::async_runtime::spawn(async move {
                match c.update_project_context(&name, toggle_index, add_step.as_deref(), raw.as_deref()).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Projects, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::TagProject { kind, item_ref, project } => {
            tauri::async_runtime::spawn(async move {
                match c.tag_project(&kind, &item_ref, &project).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Projects, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 2: Jobs ----
        ConsoleBridgeEvent::CreateJob { payload } => {
            tauri::async_runtime::spawn(async move {
                match c.create_job(payload).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Jobs, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UpdateJob { key, patch } => {
            tauri::async_runtime::spawn(async move {
                match c.update_job(&key, patch).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Jobs, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteJob { key } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_job(&key).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Jobs, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::RunJobNow { key } => {
            tauri::async_runtime::spawn(async move {
                match c.run_job_now(&key).await {
                    Ok(_) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::Note(format!("Job '{key}' triggered")));
                        refresh_hub_if_selected(HubId::Jobs, &c, &tx, &f).await;
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 3: Launchpad ----
        ConsoleBridgeEvent::AddShortcut { label, kind, value } => {
            tauri::async_runtime::spawn(async move {
                match c.add_shortcut(&label, &kind, &value).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Launchpad, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteShortcut { id } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_shortcut(id).await {
                    Ok(()) => refresh_hub_if_selected(HubId::Launchpad, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        // ---- Notes ----
        ConsoleBridgeEvent::AddNote { text } => {
            tauri::async_runtime::spawn(async move {
                match c.add_note(&text).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Notes, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UpdateNote { id, text } => {
            tauri::async_runtime::spawn(async move {
                match c.update_note(id, &text).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Notes, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteNote { id } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_note(id).await {
                    Ok(()) => refresh_hub_if_selected(HubId::Notes, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::OpenShortcut { id, values } => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = c.open_shortcut(id, &values).await {
                    send_err(&tx, e);
                }
            });
        }

        // ---- Hub 4: Plugins ----
        ConsoleBridgeEvent::InspectPlugin { source, target } => {
            tauri::async_runtime::spawn(async move {
                match c.inspect_plugin(&source, &target).await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetPluginInspect(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::InstallPlugin { source, target, name } => {
            tauri::async_runtime::spawn(async move {
                match c.install_plugin(&source, &target, name.as_deref()).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Plugins, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::TogglePlugin { name, enabled } => {
            tauri::async_runtime::spawn(async move {
                match c.toggle_plugin(&name, enabled).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Plugins, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeletePlugin { name } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_plugin(&name).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Plugins, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadPluginConfig { name } => {
            tauri::async_runtime::spawn(async move {
                match c.get_plugin_config(&name).await {
                    Ok(config) => { let _ = tx.try_send(ConsoleBridgeCommand::SetPluginConfig { name, config }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::SavePluginConfig { name, config } => {
            tauri::async_runtime::spawn(async move {
                match c.save_plugin_config(&name, config).await {
                    Ok(saved) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::SetPluginConfig { name, config: saved });
                        refresh_hub_if_selected(HubId::Plugins, &c, &tx, &f).await;
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeletePluginConfig { name } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_plugin_config(&name).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Plugins, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 5: MCPs ----
        ConsoleBridgeEvent::AddMcp { payload } => {
            tauri::async_runtime::spawn(async move {
                match c.add_mcp(payload).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Mcps, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteMcp { name } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_mcp(&name).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Mcps, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 6: Library ----
        ConsoleBridgeEvent::SearchLibrary { query } => {
            tauri::async_runtime::spawn(async move {
                match c.search_library(&query).await {
                    Ok(results) => { let _ = tx.try_send(ConsoleBridgeCommand::SetLibrarySearch { query, results }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::MoveLibraryDoc { from, to } => {
            tauri::async_runtime::spawn(async move {
                match c.move_library_doc(&from, &to).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Library, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::TrashLibraryDoc { path } => {
            tauri::async_runtime::spawn(async move {
                match c.trash_library_doc(&path).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Library, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::CreateLibraryFolder { path } => {
            tauri::async_runtime::spawn(async move {
                match c.create_library_folder(&path).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Library, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::RevealLibraryPath { path } => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = c.reveal_library_path(&path).await {
                    send_err(&tx, e);
                }
            });
        }
        ConsoleBridgeEvent::UploadLibraryFile { dir, name, bytes } => {
            tauri::async_runtime::spawn(async move {
                match c.upload_library_file(&dir, &name, bytes).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Library, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 7: Links ----
        ConsoleBridgeEvent::AddLink { name, path } => {
            tauri::async_runtime::spawn(async move {
                match c.add_link(&name, &path).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Links, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::AddEachLink { path } => {
            tauri::async_runtime::spawn(async move {
                match c.add_each_link(&path).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Links, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteLink { name } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_link(&name).await {
                    Ok(()) => refresh_hub_if_selected(HubId::Links, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadLinkFiles { name } => {
            tauri::async_runtime::spawn(async move {
                match c.link_files(&name).await {
                    Ok(files) => { let _ = tx.try_send(ConsoleBridgeCommand::SetLinkFiles { name, files }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadLinkMap { name } => {
            tauri::async_runtime::spawn(async move {
                match c.get_link_map(&name).await {
                    Ok(map) => { let _ = tx.try_send(ConsoleBridgeCommand::SetLinkMap { name, map }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::BuildLinkMap { name, force, tokens } => {
            tauri::async_runtime::spawn(async move {
                match c.build_link_map(&name, force, tokens).await {
                    Ok(map) => { let _ = tx.try_send(ConsoleBridgeCommand::SetLinkMap { name, map }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::MoveLinkFile { name, from, to } => {
            tauri::async_runtime::spawn(async move {
                match c.move_link_file(&name, &from, &to).await {
                    Ok(_) => {
                        if let Ok(files) = c.link_files(&name).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetLinkFiles { name, files });
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::TrashLinkFile { name, path } => {
            tauri::async_runtime::spawn(async move {
                match c.trash_link_file(&name, &path).await {
                    Ok(_) => {
                        if let Ok(files) = c.link_files(&name).await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetLinkFiles { name, files });
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 8: History ----
        ConsoleBridgeEvent::SearchHistory { query } => {
            tauri::async_runtime::spawn(async move {
                match c.history(query.as_deref()).await {
                    Ok(list) => { let _ = tx.try_send(ConsoleBridgeCommand::SetHistorySessions(list)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 9: Learn ----
        ConsoleBridgeEvent::CreateLearnSubject { name } => {
            tauri::async_runtime::spawn(async move {
                match c.create_learn_subject(&name).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Learn, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UploadLearnSource { subject, name, bytes } => {
            tauri::async_runtime::spawn(async move {
                match c.upload_learn_source(&subject, &name, bytes).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Learn, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::AddLearnNote { subject, title, text } => {
            tauri::async_runtime::spawn(async move {
                match c.add_learn_note(&subject, &title, &text).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Learn, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::RevealLearnSubject { subject } => {
            tauri::async_runtime::spawn(async move {
                if let Err(e) = c.reveal_learn_subject(&subject).await {
                    send_err(&tx, e);
                }
            });
        }
        ConsoleBridgeEvent::StudyAction { action, payload } => {
            tauri::async_runtime::spawn(async move {
                match c.study_action(&action, payload).await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetStudyState(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 10: Routines ----
        ConsoleBridgeEvent::RunRoutine { name } => {
            tauri::async_runtime::spawn(async move {
                match c.run_routine(&name).await {
                    Ok(_) => { let _ = tx.try_send(ConsoleBridgeCommand::Note(format!("Routine '{name}' ran"))); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteRoutine { name } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_routine(&name).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Routines, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 11: Memories ----
        ConsoleBridgeEvent::LoadMemories { query, project } => {
            tauri::async_runtime::spawn(async move {
                match c.memories(query.as_deref(), project.as_deref()).await {
                    Ok(data) => { let _ = tx.try_send(ConsoleBridgeCommand::SetHubData { hub: HubId::Memories, data }); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::CreateMemory { key, content, kind, project, source_session } => {
            tauri::async_runtime::spawn(async move {
                match c.create_memory(&key, &content, &kind, project.as_deref(), source_session.as_deref()).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Memories, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UpdateMemory { id, key, content, kind, project } => {
            tauri::async_runtime::spawn(async move {
                let p = project.as_ref().map(|o| o.as_deref());
                match c.update_memory(id, key.as_deref(), content.as_deref(), kind.as_deref(), p).await {
                    Ok(_) => refresh_hub_if_selected(HubId::Memories, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteMemory { id } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_memory(id).await {
                    Ok(()) => refresh_hub_if_selected(HubId::Memories, &c, &tx, &f).await,
                    Err(e) => send_err(&tx, e),
                }
            });
        }

        // ---- Hub 12: Settings & Models ----
        ConsoleBridgeEvent::UpdateSettings { patch } => {
            tauri::async_runtime::spawn(async move {
                match c.update_settings(patch).await {
                    Ok(st) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSettings(st)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::ChooseWorkspace { path } => {
            tauri::async_runtime::spawn(async move {
                match c.choose_workspace(&path).await {
                    Ok(_) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::Note("Workspace updated (takes effect on restart)".into()));
                        if let Ok(st) = c.settings().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetSettings(st));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::RunSettingsChecks => {
            tauri::async_runtime::spawn(async move {
                match c.settings_checks().await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetSettingsChecks(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::TestClaudeCheck => {
            tauri::async_runtime::spawn(async move {
                match c.test_claude_check().await {
                    Ok(_) => { let _ = tx.try_send(ConsoleBridgeCommand::Note("Claude CLI check passed".into())); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadTelegramStatus => {
            tauri::async_runtime::spawn(async move {
                match c.telegram_status().await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetTelegramStatus(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::SetTelegramToken { token } => {
            tauri::async_runtime::spawn(async move {
                match c.set_telegram_token(&token).await {
                    Ok(_) => {
                        if let Ok(v) = c.telegram_status().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetTelegramStatus(v));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::ForgetTelegram => {
            tauri::async_runtime::spawn(async move {
                match c.forget_telegram().await {
                    Ok(_) => {
                        if let Ok(v) = c.telegram_status().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetTelegramStatus(v));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadDriveStatus => {
            tauri::async_runtime::spawn(async move {
                match c.drive_status().await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetDriveStatus(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::SaveDriveClient { json_bytes } => {
            tauri::async_runtime::spawn(async move {
                match c.save_drive_client(json_bytes).await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetDriveStatus(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DriveLogin => {
            tauri::async_runtime::spawn(async move {
                match c.drive_login().await {
                    Ok(_) => {
                        if let Ok(v) = c.drive_status().await {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetDriveStatus(v));
                        }
                    }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DriveSignOut => {
            tauri::async_runtime::spawn(async move {
                match c.drive_sign_out().await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetDriveStatus(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadVoiceKeys => {
            tauri::async_runtime::spawn(async move {
                match c.voice_keys().await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetVoiceKeys(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::SaveVoiceKey { provider, api_key } => {
            tauri::async_runtime::spawn(async move {
                match c.save_voice_key(&provider, &api_key).await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetVoiceKeys(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::DeleteVoiceKey { provider } => {
            tauri::async_runtime::spawn(async move {
                match c.delete_voice_key(&provider).await {
                    Ok(v) => { let _ = tx.try_send(ConsoleBridgeCommand::SetVoiceKeys(v)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::LoadLocalVoiceModels => {
            tauri::async_runtime::spawn(async move {
                let (parakeet, kokoro) = tokio::join!(c.parakeet_status(), c.kokoro_status());
                if let Ok(status) = parakeet {
                    let _ = tx.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                        model: "parakeet".into(),
                        status,
                    });
                }
                if let Ok(status) = kokoro {
                    let _ = tx.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                        model: "kokoro".into(),
                        status,
                    });
                }
            });
        }
        ConsoleBridgeEvent::InstallLocalVoiceModel { model, variant } => {
            tauri::async_runtime::spawn(async move {
                let is_parakeet = model == "parakeet";
                let poll_client = c.clone();
                let poll_tx = tx.clone();
                let poll_model = model.clone();
                let poller = tauri::async_runtime::spawn(async move {
                    let mut interval = tokio::time::interval(std::time::Duration::from_millis(400));
                    loop {
                        interval.tick().await;
                        let res = if is_parakeet {
                            poll_client.parakeet_status().await
                        } else {
                            poll_client.kokoro_status().await
                        };
                        if let Ok(status) = res {
                            let _ = poll_tx.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                                model: poll_model.clone(),
                                status,
                            });
                        }
                    }
                });

                let install_res = if is_parakeet {
                    c.parakeet_install(variant.as_deref()).await
                } else {
                    c.kokoro_install(variant.as_deref()).await
                };
                poller.abort();

                match install_res {
                    Ok(status) => {
                        let _ = tx.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                            model,
                            status,
                        });
                    }
                    Err(e) => {
                        send_err(&tx, e);
                        let fresh = if is_parakeet {
                            c.parakeet_status().await
                        } else {
                            c.kokoro_status().await
                        };
                        if let Ok(status) = fresh {
                            let _ = tx.try_send(ConsoleBridgeCommand::SetLocalModelStatus {
                                model,
                                status,
                            });
                        }
                    }
                }
            });
        }
        ConsoleBridgeEvent::LoadModels => {
            tauri::async_runtime::spawn(async move {
                match c.models().await {
                    Ok(m) => { let _ = tx.try_send(ConsoleBridgeCommand::SetModels(m)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::RefreshModels => {
            tauri::async_runtime::spawn(async move {
                match c.refresh_models().await {
                    Ok(m) => { let _ = tx.try_send(ConsoleBridgeCommand::SetModels(m)); }
                    Err(e) => send_err(&tx, e),
                }
            });
        }
        ConsoleBridgeEvent::UploadAttachment { target_kind, target_id, mime, bytes } => {
            let name = format!("pasted-{}.{}", unix_millis(), image_ext_for_mime(&mime));
            spawn_console_attachment_upload(c, tx, name, bytes, move |path| {
                ConsoleBridgeCommand::AttachmentUploaded { target_kind, target_id, path }
            });
        }
        ConsoleBridgeEvent::UploadTextAttachment { target_kind, target_id, text } => {
            let chars = text.chars().count();
            let lines = text.lines().count().max(1);
            let name = format!("pasted-{}.md", unix_millis());
            spawn_console_attachment_upload(c, tx, name, text.into_bytes(), move |path| {
                ConsoleBridgeCommand::TextAttachmentUploaded {
                    target_kind,
                    target_id,
                    path,
                    chars,
                    lines,
                }
            });
        }
        ConsoleBridgeEvent::DictationToggle => dictation.run(|rec, tts| rec.toggle(tts)),
        ConsoleBridgeEvent::DictationStop => dictation.run(|rec, _| rec.stop()),
        ConsoleBridgeEvent::DictationCancel => {
            if dictation.is_started() {
                dictation.run(|rec, _| rec.cancel());
            }
            let _ = out.try_send(ConsoleBridgeCommand::Dictation(DictationPhase::Idle));
        }
    }
}

/// Spawns the Console bridge tasks on Tauri's async runtime.
///
/// - `cmd_tx`: commands into the GPUI Console view.
/// - `events`: events out of the GPUI Console view; the event loop ends when this channel closes.
pub fn start_bridge(
    port: u16,
    token: String,
    cmd_tx: Sender<ConsoleBridgeCommand>,
    events: Receiver<ConsoleBridgeEvent>,
) {
    start_bridge_with_base(format!("http://127.0.0.1:{port}"), token, cmd_tx, events);
}

/// Same as [`start_bridge`], accepting an explicit base URL (useful in tests).
pub fn start_bridge_with_base(
    base: String,
    token: String,
    cmd_tx: Sender<ConsoleBridgeCommand>,
    events: Receiver<ConsoleBridgeEvent>,
) {
    let client = ConsoleClient::with_base(base.clone(), token.clone());
    let active = Arc::new(AtomicBool::new(false));
    let focus = Arc::new(Mutex::new(FocusState::default()));

    // 1. Initial state + periodic fallback poll while active.
    let poll_client = client.clone();
    let poll_tx = cmd_tx.clone();
    let poll_active = active.clone();
    let poll_focus = focus.clone();
    tauri::async_runtime::spawn(async move {
        refresh_core(&poll_client, &poll_tx, &poll_focus).await;
        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            if poll_tx.is_closed() {
                break;
            }
            if poll_active.load(Ordering::Acquire) {
                refresh_core(&poll_client, &poll_tx, &poll_focus).await;
            }
        }
    });

    // 2. /api/events SSE stream -> ConsoleBridgeCommand.
    let sse_client = client.clone();
    let sse_tx = cmd_tx.clone();
    let sse_focus = focus.clone();
    let sse_base = base.clone();
    let sse_token = token.clone();
    tauri::async_runtime::spawn(async move {
        run_sse_loop(sse_base, sse_token, sse_client, sse_tx, sse_focus).await;
    });

    // 3. ConsoleBridgeEvent -> HTTP API & dictation.
    let dictation = ConsoleDictation::new(&base, token, cmd_tx.clone());
    tauri::async_runtime::spawn(async move {
        while let Ok(ev) = events.recv().await {
            handle_event(ev, &client, &cmd_tx, &active, &focus, &dictation);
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
    fn hub_id_roundtrips_all_hubs() {
        assert_eq!(HubId::ALL.len(), 13);
        for hub in HubId::ALL {
            assert_eq!(HubId::parse(hub.as_str()), Some(hub));
        }
        assert_eq!(HubId::parse("setup"), Some(HubId::Settings));
        assert_eq!(HubId::parse("unknown"), None);
    }

    #[test]
    fn parses_sessions_detail_permissions_and_approvals() {
        let raw = json!({ "sessions": [
            { "id": "s1", "title": "Older", "engine": "claude", "status": "idle", "updatedAt": "2026-11-24T10:00:00Z", "goalId": 58 },
            { "id": "s2", "title": "Newer", "engine": "agy", "status": "running", "updatedAt": "2026-11-24T12:00:00Z", "model": "gemini-4" },
            { "id": "s3", "title": "Closed", "status": "closed", "updatedAt": "2026-11-24T13:00:00Z" }
        ] });
        let open = parse_sessions(&raw, false);
        assert_eq!(open.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["s2", "s1"]);
        assert_eq!(open[0].model.as_deref(), Some("gemini-4"));
        assert_eq!(open[1].goal_id, Some(58));
        let all = parse_sessions(&raw, true);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].id, "s3");

        let detail = parse_session_detail("s2", &json!({
            "session": { "id": "s2", "title": "Newer", "status": "running" },
            "turns": [
                { "id": 1, "role": "user", "text": "hello", "createdAt": "2026-11-24T12:00:00Z" },
                { "id": 2, "role": "agent", "text": "hi!", "createdAt": "2026-11-24T12:00:01Z" }
            ]
        }));
        assert_eq!(detail.turns.len(), 2);
        assert_eq!(detail.session.as_ref().unwrap().title, "Newer");

        let perms = parse_session_permissions("s2", &json!({
            "sessionId": "s2",
            "engine": "agy",
            "dirs": ["C:\\repo"],
            "mcp": ["relie"],
            "permissionMode": "auto",
            "defaultPermissionMode": "acceptEdits",
            "availableLinks": [{ "name": "relie", "path": "C:\\repo" }],
            "availableServices": [{ "server": "relie", "alias": "relie" }]
        }));
        assert_eq!(perms.dirs, vec!["C:\\repo"]);
        assert_eq!(perms.permission_mode.as_deref(), Some("auto"));

        let approvals = parse_approvals(&json!([
            {
                "id": "ap-1",
                "session": "s2",
                "tool": "AskUserQuestion",
                "input": { "questions": [{ "question": "Proceed?" }] }
            }
        ]));
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].session_id.as_deref(), Some("s2"));
        assert_eq!(approvals[0].input["questions"][0]["question"], "Proceed?");
    }

    #[test]
    fn parses_goals_parked_events_proposals_gates_batches_settings_models() {
        let goals_json = json!({
            "goals": [{
                "id": 58, "title": "Migrate drawer", "status": "working", "kind": "goal",
                "project": "Engineering", "doneWhen": "Zero drawer", "nonGoals": "Mobile",
                "autopilot": true, "maxOpen": 3, "sessions": 4, "liveSessions": 2,
                "openProposals": 1, "gates": 1, "tasks": 2, "parked": 1,
                "createdAt": "2026-11-24T10:00:00Z"
            }],
            "parked": [{ "id": 9, "goalId": 58, "project": "Engineering", "title": "Add telemetry" }]
        });
        let goals = parse_goals(&goals_json);
        let parked = parse_parked(&goals_json);
        assert_eq!(goals.len(), 1);
        assert_eq!(goals[0].done_when, "Zero drawer");
        assert!(goals[0].autopilot);
        assert_eq!(parked.len(), 1);
        assert_eq!(parked[0].title, "Add telemetry");

        let gev = parse_goal_events(58, &json!({
            "events": [{ "id": 1, "kind": "note", "detail": "started batch #12", "createdAt": "t" }]
        }));
        assert_eq!(gev.len(), 1);
        assert_eq!(gev[0].goal_id, 58);

        let props = parse_proposals(&json!({
            "proposals": [
                { "id": 7, "goalId": 58, "kind": "gate", "title": "Commit 2 files", "status": "open" },
                { "id": 8, "goal": 58, "kind": "step", "text": "[Next] Verify fix", "session": "s2" },
                { "id": 9, "goal": null, "group": 5, "kind": "step", "text": "[Next] Loose step", "session": "s3" }
            ]
        }));
        assert_eq!(props.len(), 3);
        assert_eq!(props[0].kind, "gate");
        assert_eq!(props[1].goal_id, Some(58));
        assert_eq!(props[2].goal_id, Some(5));

        let parked_server = parse_parked(&json!({
            "parked": [{ "id": 10, "goal": 5, "project": "Engineering", "text": "Park idea" }]
        }));
        assert_eq!(parked_server[0].goal_id, Some(5));
        assert_eq!(parked_server[0].title, "Park idea");

        let gev_server = parse_goal_events(5, &json!({
            "events": [{ "id": 2, "kind": "status", "data": "from: open to: dropped", "at": "2026-11-24T12:00:00Z" }]
        }));
        assert_eq!(gev_server[0].detail, "from: open to: dropped");
        assert_eq!(gev_server[0].created_at, "2026-11-24T12:00:00Z");

        let diff = parse_gate_diff(7, &json!({ "repo": "relie", "files": ["a.rs"], "diff": "+hi" }));
        assert_eq!(diff.proposal_id, 7);
        assert_eq!(diff.files, vec!["a.rs"]);
        assert_eq!(diff.diff, "+hi");

        let batches = parse_batches(&json!({
            "batches": [{ "id": 12, "goalId": 58, "title": "Batch 12", "status": "running", "tasks": [{ "id": 73 }] }]
        }));
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].tasks.len(), 1);

        let st = parse_settings(&json!({
            "settings": { "engine": "agy", "claudeModel": "sonnet", "agyModel": "gemini-4" },
            "firstRun": false,
            "workspace": "C:\\ws",
            "nextWorkspace": null
        }));
        assert_eq!(st.engine, "agy");
        assert_eq!(st.agy_model, "gemini-4");
        assert_eq!(st.workspace, "C:\\ws");

        let models = parse_models(&json!({
            "claude": [{ "id": "claude-sonnet", "label": "Sonnet" }],
            "agy": [{ "id": "gemini-4", "label": "Gemini 4" }],
            "agyRefreshedAt": 1700000000
        }));
        assert_eq!(models.claude[0].label, "Sonnet");
        assert_eq!(models.agy[0].id, "gemini-4");
        assert_eq!(models.agy_refreshed_at, 1700000000);
    }

    #[test]
    fn parses_hub_counts_and_sse_frames() {
        let counts = parse_hub_counts(
            &json!({ "projects": ["Eng", "UNAD"] }),
            &json!({ "jobs": [{ "name": "sync" }] }),
            &json!({ "shortcuts": [{ "id": 1 }, { "id": 2 }, { "id": 3 }] }),
            &json!({ "plugins": [{ "name": "git" }] }),
            &json!({ "servers": [{ "name": "drive" }] }),
            &json!({ "documents": 14, "closed": 42 }),
            &json!({ "links": [{ "name": "relie" }] }),
            &json!({ "subjects": [{ "name": "Rust" }] }),
            &json!({ "routines": [{ "name": "morning" }] }),
            &json!({ "memories": [{ "id": 1 }, { "id": 2 }] }),
        );
        assert_eq!(counts[&HubId::Projects], 2);
        assert_eq!(counts[&HubId::Jobs], 1);
        assert_eq!(counts[&HubId::Launchpad], 3);
        assert_eq!(counts[&HubId::Library], 14);
        assert_eq!(counts[&HubId::History], 42);
        assert_eq!(counts[&HubId::Memories], 2);

        let (block, rest) = split_sse_block("id: 42\r\ndata: {\"type\":\"memories_changed\"}\r\n\r\ntail").unwrap();
        assert_eq!(rest, "tail");
        let (id, data) = parse_sse_block(&block);
        assert_eq!(id.as_deref(), Some("42"));
        let val: Value = serde_json::from_str(&data.unwrap()).unwrap();
        assert_eq!(parse_sse_event(&val), Some(ConsoleSseEvent::MemoriesChanged));
        assert_eq!(parse_sse_event(&json!({ "type": "gap" })), Some(ConsoleSseEvent::Gap));
        assert_eq!(
            parse_sse_event(&json!({ "type": "queue", "session": "s1", "queue": ["next"] })),
            Some(ConsoleSseEvent::SessionQueueUpdated { session_id: "s1".into(), queue: vec!["next".into()] })
        );
        assert_eq!(
            parse_sse_event(&json!({ "type": "focus_session", "session": "s9" })),
            Some(ConsoleSseEvent::FocusSession { session_id: "s9".into() })
        );
        assert_eq!(parse_sse_event(&json!({ "type": "unknown_xyz" })), None);
    }

    /// Recorded HTTP request from the local fake server.
    #[derive(Debug, Clone)]
    struct RecordedReq {
        method: String,
        path: String,
        token: String,
        body: String,
    }

    fn fake_http_server(expected: usize) -> (String, std::thread::JoinHandle<Vec<RecordedReq>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for stream in listener.incoming().take(expected) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut parts = req_line.split_whitespace();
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
                if len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }
                let body_str = String::from_utf8_lossy(&body).to_string();
                seen.push(RecordedReq { method: method.clone(), path: path.clone(), token, body: body_str });

                let reply = match (method.as_str(), path.as_str()) {
                    ("GET", p) if p.starts_with("/api/sessions?") => {
                        json!({ "sessions": [{ "id": "s-old", "title": "Old", "status": "closed", "updatedAt": "2026-11-23T10:00:00Z" }] })
                    }
                    ("GET", "/api/sessions") => {
                        json!({ "sessions": [{ "id": "s1", "title": "Active", "status": "running", "updatedAt": "2026-11-24T12:00:00Z" }] })
                    }
                    ("POST", "/api/sessions") => json!({ "session": { "id": "s2", "project": "Engineering" } }),
                    ("GET", "/api/sessions/s1") => json!({ "session": { "id": "s1", "title": "Active", "status": "running" }, "turns": [{ "id": 1, "role": "user", "text": "go" }] }),
                    ("GET", "/api/sessions/s1/queue") | ("DELETE", "/api/sessions/s1/queue/0") => json!({ "queue": ["q1"] }),
                    ("GET", "/api/sessions/s1/permissions") | ("POST", "/api/sessions/s1/permissions") => {
                        json!({ "sessionId": "s1", "engine": "claude", "dirs": [], "mcp": [], "permissionMode": "auto", "defaultPermissionMode": "acceptEdits" })
                    }
                    ("GET", "/api/approvals") => json!([{ "id": "ap-1", "session": "s1", "tool": "Bash", "input": {} }]),
                    ("GET", "/api/goals") => json!({ "goals": [{ "id": 58, "title": "Drawer", "status": "working" }], "parked": [] }),
                    ("GET", "/api/goals/58/events") => json!({ "events": [{ "id": 1, "kind": "note", "detail": "ok" }] }),
                    ("GET", "/api/proposals") => json!({ "proposals": [{ "id": 7, "title": "Commit", "kind": "gate" }] }),
                    ("GET", "/api/gates/7/diff") => json!({ "repo": "relie", "files": ["a.rs"], "diff": "+a" }),
                    ("GET", p) if p.starts_with("/api/batches") && !p.starts_with("/api/batches/") => {
                        json!({ "batches": [{ "id": 12, "title": "B12", "status": "running" }] })
                    }
                    ("GET", "/api/batches/12") | ("POST", "/api/batches") => {
                        json!({ "batch": { "id": 12, "title": "B12", "status": "running" } })
                    }
                    ("GET", "/api/projects") => json!({ "projects": ["Engineering"] }),
                    ("GET", "/api/jobs") => json!({ "jobs": [{ "name": "sync" }], "tools": [] }),
                    ("GET", "/api/shortcuts") => json!({ "shortcuts": [{ "id": 1, "label": "Docs" }] }),
                    ("GET", "/api/plugins") => json!({ "plugins": [{ "name": "git" }] }),
                    ("GET", "/api/mcps") => json!({ "servers": [{ "name": "drive" }] }),
                    ("GET", "/api/library") => json!({ "documents": [{ "path": "a.md" }], "folders": [] }),
                    ("GET", "/api/library/gaps") => json!({ "gaps": {} }),
                    ("GET", "/api/stats") => json!({ "documents": 1, "closed": 2 }),
                    ("GET", "/api/links") => json!({ "links": [{ "name": "relie" }] }),
                    ("GET", "/api/services") => json!({ "services": [{ "server": "drive", "alias": "drive" }] }),
                    ("GET", "/api/learn") => json!({ "subjects": [{ "name": "Rust" }] }),
                    ("GET", "/api/routines") => json!({ "routines": [{ "name": "standup" }] }),
                    ("GET", p) if p.starts_with("/api/memories") => json!({ "memories": [{ "id": 1, "key": "editor" }] }),
                    ("GET", "/api/settings") | ("PATCH", "/api/settings") => {
                        json!({ "settings": { "engine": "claude" }, "firstRun": false, "workspace": "C:\\ws" })
                    }
                    ("GET", "/api/models") | ("POST", "/api/models/refresh") => {
                        json!({ "claude": [{ "id": "sonnet", "label": "Sonnet" }], "agy": [{ "id": "gemini", "label": "Gemini" }], "agyRefreshedAt": 10 })
                    }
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
    fn client_covers_sessions_approvals_goals_proposals_gates_and_batches() {
        let (base, server) = fake_http_server(29);
        let c = ConsoleClient::with_base(base, "secret-tok");
        tauri::async_runtime::block_on(async {
            // Sessions (11)
            assert_eq!(c.list_sessions(false, None).await.unwrap()[0].id, "s1");
            assert_eq!(c.get_session("s1").await.unwrap().turns.len(), 1);
            assert_eq!(c.create_session("hi", Some("claude"), Some("Engineering")).await.unwrap().0, "s2");
            c.send_message("s1", "more", Some(false), Some(true)).await.unwrap();
            c.stop_session("s1").await.unwrap();
            c.close_session("s1").await.unwrap();
            assert_eq!(c.get_session_queue("s1").await.unwrap(), vec!["q1"]);
            assert_eq!(c.remove_session_queue_item("s1", 0).await.unwrap(), vec!["q1"]);
            assert_eq!(c.get_session_permissions("s1").await.unwrap().permission_mode.as_deref(), Some("auto"));
            c.update_session_permissions("s1", Some(&["C:\\a".into()]), None, Some(None), None).await.unwrap();
            c.set_session_goal("s1", Some(58)).await.unwrap();

            // Approvals (2)
            assert_eq!(c.approvals().await.unwrap()[0].id, "ap-1");
            c.answer_approval("ap-1", true, None, Some("go")).await.unwrap();

            // Goals (6)
            assert_eq!(c.goals().await.unwrap().0[0].id, 58);
            c.create_goal("New", Some("Engineering"), "done", "", None, None).await.unwrap();
            c.update_goal(58, json!({ "autopilot": true })).await.unwrap();
            c.start_for_goal(58, "go", Some("agy"), None).await.unwrap();
            assert_eq!(c.goal_events(58).await.unwrap().len(), 1);
            c.reopen_goal(58, "regression").await.unwrap();

            // Proposals (4)
            assert_eq!(c.proposals().await.unwrap()[0].id, 7);
            c.approve_proposal(7, Some("details"), Some("claude"), true).await.unwrap();
            c.promote_proposal(7, "done", "").await.unwrap();
            c.dismiss_proposal(7).await.unwrap();

            // Gates (2)
            assert_eq!(c.gate_diff(7).await.unwrap().diff, "+a");
            c.gate_commit(7, Some("feat: bridge")).await.unwrap();

            // Batches (4)
            assert_eq!(c.batches(Some(58)).await.unwrap()[0].id, 12);
            assert_eq!(c.get_batch(12).await.unwrap().id, 12);
            assert_eq!(c.create_batch(json!({ "tasks": [] })).await.unwrap().id, 12);
            c.merge_batch(12).await.unwrap();
        });

        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 29);
        assert!(seen.iter().all(|r| r.token == "secret-tok"));
        assert_eq!((seen[0].method.as_str(), seen[0].path.as_str()), ("GET", "/api/sessions"));
        assert_eq!((seen[9].method.as_str(), seen[9].path.as_str()), ("POST", "/api/sessions/s1/permissions"));
        assert!(seen[9].body.contains("\"permissionMode\":null"));
        assert_eq!((seen[12].method.as_str(), seen[12].path.as_str()), ("POST", "/api/approvals/ap-1"));
        assert_eq!((seen[15].method.as_str(), seen[15].path.as_str()), ("PATCH", "/api/goals/58"));
        assert_eq!((seen[20].method.as_str(), seen[20].path.as_str()), ("POST", "/api/proposals/7/approve"));
        assert_eq!((seen[24].method.as_str(), seen[24].path.as_str()), ("POST", "/api/gates/7/commit"));
        assert_eq!((seen[25].method.as_str(), seen[25].path.as_str()), ("GET", "/api/batches?goalId=58"));
        assert_eq!((seen[28].method.as_str(), seen[28].path.as_str()), ("POST", "/api/batches/12/merge"));
    }

    #[test]
    fn client_covers_all_hubs_settings_and_models() {
        // load_hub across all 13 hubs hits 15 GETs (Library hits 2, Links hits 2), plus 17 mutations/settings/models = 32.
        let (base, server) = fake_http_server(32);
        let c = ConsoleClient::with_base(base, "hub-tok");
        tauri::async_runtime::block_on(async {
            for hub in HubId::ALL {
                let v = c.load_hub(hub).await.unwrap();
                assert!(v.is_object(), "hub {:?} should return JSON object", hub);
            }
            // Spot-check mutations & settings/models endpoints
            c.rename_project("Old", "New", false).await.unwrap();
            c.run_job_now("jira-sync").await.unwrap();
            c.add_shortcut("Repo", "url", "https://example.com").await.unwrap();
            c.toggle_plugin("git", true).await.unwrap();
            c.delete_mcp("drive").await.unwrap();
            c.search_library("gpui bridge").await.unwrap();
            c.build_link_map("relie", true, Some(4000)).await.unwrap();
            c.create_learn_subject("Rust").await.unwrap();
            c.run_routine("standup").await.unwrap();
            c.update_memory(1, None, Some("updated"), None, Some(None)).await.unwrap();
            c.add_note("Buy milk").await.unwrap();
            c.update_note(3, "Buy oat milk").await.unwrap();
            c.delete_note(3).await.unwrap();
            assert_eq!(c.update_settings(json!({ "engine": "claude" })).await.unwrap().engine, "claude");
            c.settings_checks().await.unwrap();
            assert_eq!(c.models().await.unwrap().claude[0].id, "sonnet");
            assert_eq!(c.refresh_models().await.unwrap().agy[0].id, "gemini");
        });

        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 32);
        assert!(seen.iter().all(|r| r.token == "hub-tok"));
        let paths: Vec<String> = seen.iter().map(|r| format!("{} {}", r.method, r.path)).collect();
        for expected in [
            "GET /api/projects",
            "GET /api/jobs",
            "GET /api/shortcuts",
            "GET /api/plugins",
            "GET /api/mcps",
            "GET /api/library",
            "GET /api/library/gaps",
            "GET /api/links",
            "GET /api/services",
            "GET /api/sessions?status=closed",
            "GET /api/learn",
            "GET /api/routines",
            "GET /api/memories",
            "GET /api/notes",
            "GET /api/settings",
            "POST /api/notes",
            "PATCH /api/notes/3",
            "DELETE /api/notes/3",
            "POST /api/projects/Old/rename",
            "POST /api/jobs/jira-sync/run",
            "POST /api/shortcuts",
            "PATCH /api/plugins/git",
            "DELETE /api/mcps/drive",
            "GET /api/search?q=gpui%20bridge",
            "POST /api/links/relie/map",
            "POST /api/learn/subjects",
            "POST /api/routines/standup/run",
            "PATCH /api/memories/1",
            "PATCH /api/settings",
            "GET /api/settings/checks",
            "GET /api/models",
            "POST /api/models/refresh",
        ] {
            assert!(paths.iter().any(|p| p == expected), "missing request {expected} in {paths:?}");
        }
    }

    #[test]
    fn start_bridge_streams_sse_and_handles_commands() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_srv.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() {
                        return;
                    }
                    let mut parts = line.split_whitespace();
                    let _method = parts.next().unwrap_or_default().to_string();
                    let path = parts.next().unwrap_or_default().to_string();
                    let mut len = 0usize;
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                            len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    if len > 0 {
                        let mut b = vec![0u8; len];
                        let _ = reader.read_exact(&mut b);
                    }
                    if path == "/api/events" {
                        let sse = concat!(
                            "HTTP/1.1 200 OK\r\n",
                            "Content-Type: text/event-stream\r\n",
                            "Cache-Control: no-cache\r\n",
                            "Connection: close\r\n\r\n",
                            "id: 1\ndata: {\"type\":\"log\",\"session\":\"s1\",\"text\":\"hello sse\"}\n\n",
                            "id: 2\ndata: {\"type\":\"approvals\",\"approvals\":[{\"id\":\"ap-sse\",\"session\":\"s1\",\"tool\":\"Write\",\"input\":{}}]}\n\n"
                        );
                        let _ = stream.write_all(sse.as_bytes());
                        let _ = stream.flush();
                        return;
                    }
                    let body = match path.as_str() {
                        "/api/sessions" => json!({ "sessions": [] }),
                        "/api/approvals" => json!([]),
                        "/api/goals" => json!({ "goals": [], "parked": [] }),
                        "/api/proposals" => json!({ "proposals": [] }),
                        "/api/batches" => json!({ "batches": [] }),
                        "/api/settings" => json!({ "settings": { "engine": "claude" }, "firstRun": false, "workspace": "C:\\ws" }),
                        "/api/models" => json!({ "claude": [], "agy": [] }),
                        "/api/gates/9/diff" => json!({ "repo": "relie", "files": ["x.rs"], "diff": "+x" }),
                        _ => json!({}),
                    }
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                });
            }
        });

        let (cmd_tx, cmd_rx) = async_channel::bounded(128);
        let (ev_tx, ev_rx) = async_channel::bounded(32);
        start_bridge_with_base(base, "sse-tok".into(), cmd_tx, ev_rx);

        tauri::async_runtime::block_on(async {
            ev_tx.send(ConsoleBridgeEvent::LoadGateDiff { proposal_id: 9 }).await.unwrap();

            let mut got_log = false;
            let mut got_approval = false;
            let mut got_gate_diff = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while !(got_log && got_approval && got_gate_diff) && tokio::time::Instant::now() < deadline {
                if let Ok(Ok(cmd)) = tokio::time::timeout(Duration::from_millis(500), cmd_rx.recv()).await {
                    match cmd {
                        ConsoleBridgeCommand::SseEvent(ConsoleSseEvent::SessionLog { session_id, text })
                            if session_id == "s1" && text == "hello sse" =>
                        {
                            got_log = true;
                        }
                        ConsoleBridgeCommand::SetApprovals(list)
                            if list.iter().any(|a| a.id == "ap-sse") =>
                        {
                            got_approval = true;
                        }
                        ConsoleBridgeCommand::SetGateDiff(d) if d.proposal_id == 9 && d.diff == "+x" => {
                            got_gate_diff = true;
                        }
                        _ => {}
                    }
                }
            }
            assert!(got_log, "expected SSE SessionLog");
            assert!(got_approval, "expected SSE inline SetApprovals");
            assert!(got_gate_diff, "expected SetGateDiff from LoadGateDiff event");
        });

        drop(ev_tx);
        drop(cmd_rx);
        stop.store(true, Ordering::Relaxed);
    }
}
