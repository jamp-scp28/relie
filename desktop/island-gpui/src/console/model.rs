//! Pure-Rust state machine and protocol for the native GPUI Brain Console.
//!
//! This module contains zero GPUI imports so every transition, keyboard shortcut, filter,
//! and serde wire mapping is unit-tested with `cargo test -p island-gpui console`.
//!
//! Like [`crate::ops_model`] and [`crate::omnibar_model`], the Console never performs HTTP
//! directly: the desktop bridge pushes [`ConsoleCommand`]s in, and the UI emits
//! [`ConsoleEvent`]s out through a cloneable [`ConsoleSink`].

use async_channel::{Receiver, Sender};
use crate::text_input::TextBuffer;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Maximum streamed log lines kept per session (matches `StandaloneDrawerShell.tsx` / ring bound).
pub const MAX_SESSION_LOGS: usize = 200;

/// Flattens a title for one-line headers: the first non-blank line, whitespace collapsed.
///
/// Session titles are often a goal line plus the agent's first reply ("goal: X⏎Yes — ..."),
/// which made single-row headers wrap into two lines and overflow.
pub fn one_line_title(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ───────────────────────────── sink ─────────────────────────────

/// Cloneable event sink handed to Console subviews so panels can emit [`ConsoleEvent`]s
/// without coupling to `ConsoleView` internals.
#[derive(Debug, Clone)]
pub struct ConsoleSink {
    tx: Sender<ConsoleEvent>,
}

impl ConsoleSink {
    /// Wraps an existing `async_channel::Sender<ConsoleEvent>`.
    pub fn new(tx: Sender<ConsoleEvent>) -> Self {
        Self { tx }
    }

    /// Creates an unbounded `(ConsoleSink, Receiver<ConsoleEvent>)` pair (handy for bridges and tests).
    pub fn channel() -> (Self, Receiver<ConsoleEvent>) {
        let (tx, rx) = async_channel::unbounded();
        (Self { tx }, rx)
    }

    /// Non-blocking emit; returns `false` if the receiver has been dropped.
    pub fn emit(&self, event: ConsoleEvent) -> bool {
        self.tx.try_send(event).is_ok()
    }

    /// Alias for [`Self::emit`].
    pub fn send(&self, event: ConsoleEvent) -> bool {
        self.emit(event)
    }

    /// Returns `true` when the receiving side is closed.
    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    /// Accesses the underlying sender.
    pub fn sender(&self) -> &Sender<ConsoleEvent> {
        &self.tx
    }
}

// ───────────────────────────── tabs & targets ─────────────────────────────

/// Logical grouping of Brain Console sidebar tabs matching the module split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubGroup {
    Work,
    System,
    Settings,
}

/// Every hub tab in the Brain Console sidebar (`MODAL_OPTIONS` in `DetailDrawer.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConsoleTab {
    #[default]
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
    CoreBrain,
}

impl ConsoleTab {
    /// All tabs in exact sidebar display order (mirrors `HUBS` + `core-brain` in `DetailDrawer.tsx`).
    pub const ALL: &'static [ConsoleTab] = &[
        ConsoleTab::Projects,
        ConsoleTab::Jobs,
        ConsoleTab::Launchpad,
        ConsoleTab::Plugins,
        ConsoleTab::Mcps,
        ConsoleTab::Library,
        ConsoleTab::Links,
        ConsoleTab::History,
        ConsoleTab::Learn,
        ConsoleTab::Routines,
        ConsoleTab::Memories,
        ConsoleTab::Notes,
        ConsoleTab::Settings,
        ConsoleTab::CoreBrain,
    ];

    /// Stable wire/URL identifier (matches `?tab=<id>` and `HUBS[].id`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::Jobs => "jobs",
            Self::Launchpad => "launchpad",
            Self::Plugins => "plugins",
            Self::Mcps => "mcps",
            Self::Library => "library",
            Self::Links => "links",
            Self::History => "history",
            Self::Learn => "learn",
            Self::Routines => "routines",
            Self::Memories => "memories",
            Self::Notes => "notes",
            Self::Settings => "settings",
            Self::CoreBrain => "core-brain",
        }
    }

    /// Display label shown in the sidebar and header.
    pub fn label(self) -> &'static str {
        match self {
            Self::Projects => "Projects",
            Self::Jobs => "Jobs",
            Self::Launchpad => "Launchpad",
            Self::Plugins => "Plugins",
            Self::Mcps => "MCPs",
            Self::Library => "Library",
            Self::Links => "Links",
            Self::History => "History",
            Self::Learn => "Learn",
            Self::Routines => "Routines",
            Self::Memories => "Memories",
            Self::Notes => "Notes",
            Self::Settings => "Settings",
            Self::CoreBrain => "Core Info",
        }
    }

    /// Which sub-module renders this tab.
    pub fn group(self) -> HubGroup {
        match self {
            Self::Plugins | Self::Mcps | Self::CoreBrain => HubGroup::System,
            Self::Settings => HubGroup::Settings,
            Self::Projects
            | Self::Jobs
            | Self::Launchpad
            | Self::Library
            | Self::Links
            | Self::History
            | Self::Learn
            | Self::Routines
            | Self::Memories
            | Self::Notes => HubGroup::Work,
        }
    }

    /// Parses a hub ID (`"projects"`, `"core-brain"`, `"core_brain"`, `"mcp"`, etc.).
    pub fn parse(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "projects" => Some(Self::Projects),
            "jobs" => Some(Self::Jobs),
            "launchpad" | "shortcuts" => Some(Self::Launchpad),
            "plugins" | "skills" => Some(Self::Plugins),
            "mcps" | "mcp" => Some(Self::Mcps),
            "library" => Some(Self::Library),
            "links" => Some(Self::Links),
            "history" => Some(Self::History),
            "learn" | "study" => Some(Self::Learn),
            "routines" => Some(Self::Routines),
            "memories" | "memory" => Some(Self::Memories),
            "notes" | "note" | "notepad" => Some(Self::Notes),
            "settings" => Some(Self::Settings),
            "core-brain" | "core_brain" | "core" => Some(Self::CoreBrain),
            _ => None,
        }
    }

    /// Index in [`Self::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&t| t == self).unwrap_or(0)
    }

    /// Digit shortcut hint (`'1'..='9'`, `'0'` for the 10th tab, `None` beyond).
    pub fn shortcut_key(self) -> Option<char> {
        let idx = self.index();
        if idx < 9 {
            char::from_digit((idx + 1) as u32, 10)
        } else if idx == 9 {
            Some('0')
        } else {
            None
        }
    }

    /// Resolves a number-row shortcut (`'1'..='9'` → 0..8, `'0'` → 9).
    pub fn from_shortcut(ch: char) -> Option<Self> {
        let idx = match ch {
            '1'..='9' => (ch as usize) - ('1' as usize),
            '0' => 9,
            _ => return None,
        };
        Self::ALL.get(idx).copied()
    }

    /// Next tab in sidebar order (wraps around).
    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// Previous tab in sidebar order (wraps around).
    pub fn prev(self) -> Self {
        let n = Self::ALL.len();
        Self::ALL[(self.index() + n - 1) % n]
    }
}

/// Top-level route displayed inside the Brain Console window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ConsoleTarget {
    /// A sidebar hub tab (`Projects`, `Jobs`, `Settings`, etc.).
    Hub(ConsoleTab),
    /// A live or archived agent session transcript and composer (`sess-...`).
    Session(String),
    /// A goal detail view (proposals, gates, linked sessions, batch orchestration).
    Goal(i64),
    /// First-run or manual Setup Wizard (`?tab=setup`).
    Setup,
}

impl Default for ConsoleTarget {
    fn default() -> Self {
        Self::Hub(ConsoleTab::default())
    }
}

impl ConsoleTarget {
    /// Returns the active [`ConsoleTab`] when targeting a hub.
    pub fn tab(&self) -> Option<ConsoleTab> {
        match self {
            Self::Hub(t) => Some(*t),
            _ => None,
        }
    }

    /// Returns the session ID when targeting a session.
    pub fn session_id(&self) -> Option<&str> {
        match self {
            Self::Session(id) => Some(id.as_str()),
            _ => None,
        }
    }

    /// Returns the goal ID when targeting a goal.
    pub fn goal_id(&self) -> Option<i64> {
        match self {
            Self::Goal(id) => Some(*id),
            _ => None,
        }
    }
}

/// Window-level side effect returned by [`ConsoleModel::apply`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleEffect {
    None,
    Show,
    Hide,
    Quit,
}

// ───────────────────────────── shared domain types ─────────────────────────────

/// Agent CLI engine (`claude` or `agy`), serde-compatible with `/api/*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConsoleEngine {
    #[default]
    Claude,
    Agy,
}

impl ConsoleEngine {
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("agy") {
            Self::Agy
        } else {
            Self::Claude
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Agy => "agy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Agy => "Antigravity (agy)",
        }
    }
}

/// Session/global tool permission mode (`Mode` in `SessionPanel.tsx` / `settings/types.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    #[default]
    AcceptEdits,
    Auto,
    BypassPermissions,
}

impl PermissionMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::AcceptEdits => "Accept edits",
            Self::Auto => "Auto",
            Self::BypassPermissions => "Bypass permissions",
        }
    }
}

/// One model option returned by `GET /api/models`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
}

/// Severity for the Console's transient toast bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToastKind {
    #[default]
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleToast {
    pub kind: ToastKind,
    pub text: String,
}

// ───────────────────────────── session state ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnRole {
    User,
    #[default]
    Agent,
    Error,
}

/// One conversation turn in a session transcript (`GET /api/sessions/{id}`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionTurn {
    pub id: i64,
    pub role: TurnRole,
    pub text: String,
    pub created_at: String,
}

/// Summary row for a live or closed agent session (`/api/sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub engine: String,
    pub status: String,
    pub project: Option<String>,
    pub goal_id: Option<i64>,
    pub model: Option<String>,
    pub last: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl SessionSummary {
    pub fn is_running(&self) -> bool {
        self.status.eq_ignore_ascii_case("running")
    }

    pub fn is_closed(&self) -> bool {
        self.status.eq_ignore_ascii_case("closed")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AvailableLink {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AvailableService {
    pub server: String,
    pub alias: String,
}

/// Session permission overrides (`GET /api/sessions/{id}/permissions`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionPermissions {
    pub session_id: String,
    pub engine: String,
    pub dirs: Vec<String>,
    pub mcp: Vec<String>,
    pub permission_mode: Option<PermissionMode>,
    pub default_permission_mode: PermissionMode,
    pub available_links: Vec<AvailableLink>,
    pub available_services: Vec<AvailableService>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApprovalQuestionOption {
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApprovalQuestion {
    pub header: Option<String>,
    pub question: String,
    pub multi_select: bool,
    pub options: Vec<ApprovalQuestionOption>,
}

/// Pending approval or `AskUserQuestion` prompt tied to a session (`/api/approvals`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionApproval {
    pub id: String,
    #[serde(default, alias = "session")]
    pub session_id: Option<String>,
    pub tool: Option<String>,
    pub summary: Option<String>,
    pub prompt: Option<String>,
    pub questions: Vec<ApprovalQuestion>,
}

impl SessionApproval {
    pub fn label(&self) -> &str {
        [&self.summary, &self.prompt, &self.tool]
            .into_iter()
            .flatten()
            .map(|s| s.trim())
            .find(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }

    pub fn is_question(&self) -> bool {
        !self.questions.is_empty()
    }
}

/// Full state for an open Session view (`console/session.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionDetailState {
    pub session_id: String,
    pub session: Option<SessionSummary>,
    pub turns: Vec<SessionTurn>,
    pub logs: Vec<String>,
    pub activity_bullets: Vec<String>,
    pub files_changed: Vec<String>,
    pub active_step: Option<String>,
    pub logs_expanded: bool,
    pub show_all_turns: bool,
    pub queue: Vec<String>,
    pub approvals: Vec<SessionApproval>,
    pub permissions: Option<SessionPermissions>,
    pub composer: TextBuffer,
    pub pending_prompt: Option<String>,
    pub permissions_open: bool,
    pub loading: bool,
    pub error: Option<String>,
}

impl SessionDetailState {
    pub fn for_session(session_id: String, summary: Option<SessionSummary>) -> Self {
        Self {
            session_id,
            session: summary,
            loading: true,
            ..Default::default()
        }
    }

    pub fn is_running(&self) -> bool {
        self.session.as_ref().is_some_and(SessionSummary::is_running)
    }

    pub fn goal_id(&self) -> Option<i64> {
        self.session.as_ref().and_then(|s| s.goal_id)
    }

    /// Appends a streamed log line, keeping the buffer bounded at [`MAX_SESSION_LOGS`].
    pub fn push_log(&mut self, line: String) {
        if self.logs.len() >= MAX_SESSION_LOGS {
            let overflow = self.logs.len() + 1 - MAX_SESSION_LOGS;
            self.logs.drain(0..overflow);
        }
        self.logs.push(line);
    }
}

// ───────────────────────────── goal & batch state ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GoalStatus {
    #[default]
    Open,
    Working,
    Waiting,
    Blocked,
    Reopened,
    Done,
    Dropped,
}

impl GoalStatus {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "working" => Self::Working,
            "waiting" => Self::Waiting,
            "blocked" => Self::Blocked,
            "reopened" => Self::Reopened,
            "done" => Self::Done,
            "dropped" => Self::Dropped,
            _ => Self::Open,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Blocked => "blocked",
            Self::Reopened => "reopened",
            Self::Done => "done",
            Self::Dropped => "dropped",
        }
    }

    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Dropped)
    }

    pub fn needs_attention(self) -> bool {
        matches!(self, Self::Waiting | Self::Blocked | Self::Reopened)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GoalKind {
    #[default]
    Goal,
    Group,
}

/// Goal or group summary (`/api/goals`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoalSummary {
    pub id: i64,
    pub project: Option<String>,
    pub title: String,
    pub status: GoalStatus,
    pub kind: GoalKind,
    pub done_when: String,
    pub non_goals: String,
    pub sessions: i64,
    pub live_sessions: i64,
    pub depth: i64,
    pub max_depth: i64,
    pub max_open: i64,
    pub open_proposals: i64,
    pub autopilot: bool,
    pub reopen_count: i64,
    pub tasks: i64,
    pub parked: i64,
    pub gates: i64,
    pub created_at: String,
    pub closed_at: Option<String>,
    pub last_event_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalKind {
    #[default]
    Step,
    Done,
    Review,
    Gate,
}

/// Proposed next step, completion notice, review gate, or commit/push gate (`Proposal` in `PriorityNode.tsx`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoalProposal {
    pub id: i64,
    pub session: String,
    pub text: String,
    pub title: String,
    pub project: Option<String>,
    pub engine: Option<ConsoleEngine>,
    #[serde(alias = "goal")]
    pub goal_id: Option<i64>,
    pub goal_title: Option<String>,
    pub kind: ProposalKind,
    pub depth: i64,
    #[serde(alias = "group")]
    pub group_id: Option<i64>,
    pub group_title: Option<String>,
}

/// One audit event in a goal's timeline.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoalEventRow {
    pub id: i64,
    pub at: String,
    pub kind: String,
    pub session: Option<String>,
    pub data: String,
}

/// An off-goal idea parked by an agent (`<parked>`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ParkedIdea {
    pub id: i64,
    pub project: Option<String>,
    #[serde(alias = "goal")]
    pub goal_id: Option<i64>,
    pub session: String,
    pub text: String,
}

/// One worker task inside a parallel batch (`BatchTask` in `BatchPanel.tsx`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchTaskRow {
    pub id: i64,
    pub batch_id: i64,
    pub ord: i64,
    pub wave: u32,
    pub title: String,
    pub prompt: String,
    pub extra_context: String,
    pub engine: Option<String>,
    pub model: Option<String>,
    pub status: String,
    pub session_id: Option<String>,
    pub worktree_path: String,
    pub branch_name: String,
    pub error: Option<String>,
}

/// Deterministic risk tier for a batch preflight / decision packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    #[default]
    #[serde(alias = "LOW", alias = "Low")]
    Low,
    #[serde(alias = "MEDIUM", alias = "Medium")]
    Medium,
    #[serde(alias = "CRITICAL", alias = "Critical")]
    Critical,
}

impl RiskTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::Critical => "CRITICAL",
        }
    }
}

/// Comparison between planned `owned_files` and actual changed files on the integration branch.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScopeDrift {
    pub in_scope_files: Vec<String>,
    pub unexpected_files: Vec<String>,
    pub untouched_files: Vec<String>,
}

impl ScopeDrift {
    pub fn has_drift(&self) -> bool {
        !self.unexpected_files.is_empty() || !self.untouched_files.is_empty()
    }
}

/// Structural and behavioral impact summary computed across changed files/symbols.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImpactDelta {
    #[serde(alias = "changed_symbols")]
    pub changed_symbols: Vec<String>,
    #[serde(alias = "impacted_callers")]
    pub impacted_callers: Vec<String>,
    #[serde(alias = "impacted_files")]
    pub impacted_files: Vec<String>,
    #[serde(alias = "breaking_changes")]
    pub breaking_changes: Vec<String>,
    pub hazards: Vec<String>,
}

/// Severity of a deterministic security or secret-scan finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecuritySeverity {
    #[serde(alias = "CRITICAL", alias = "Critical")]
    Critical,
    #[serde(alias = "HIGH", alias = "High")]
    High,
    #[default]
    #[serde(alias = "MEDIUM", alias = "Medium")]
    Medium,
    #[serde(alias = "LOW", alias = "Low")]
    Low,
}

/// Deterministic security or secret-scan finding attached to a preflight packet.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SecurityFinding {
    pub id: String,
    pub severity: SecuritySeverity,
    pub rule: String,
    pub file: String,
    pub line: Option<usize>,
    pub summary: String,
}

/// Zero-LLM deterministic preflight summary attached to an integration branch before merge.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PreflightPacket {
    pub base_branch: String,
    pub integration_branch: String,
    pub changed_files: Vec<String>,
    pub insertions: usize,
    pub deletions: usize,
    pub scope_drift: ScopeDrift,
    pub critical_paths_hit: Vec<String>,
    pub verify_cmd: Option<String>,
    pub verify_passed: Option<bool>,
    pub verify_summary: Option<String>,
    #[serde(alias = "impact_delta")]
    pub impact_delta: Option<ImpactDelta>,
    #[serde(alias = "security_findings")]
    pub security_findings: Vec<SecurityFinding>,
    pub risk_tier: RiskTier,
    pub risk_reasons: Vec<String>,
}

/// One planned outcome compared against the actual diff.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OutcomeCheck {
    #[serde(alias = "outcome")]
    pub expected: String,
    pub status: String,
    #[serde(alias = "notes", alias = "actual")]
    pub evidence: String,
}

/// Actionable finding reported by an independent reviewer agent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewFinding {
    pub id: String,
    pub severity: String,
    pub category: String,
    pub location: String,
    pub summary: String,
    #[serde(alias = "suggested_fix")]
    pub suggested_fix: String,
}

/// Parsed contents of a `<review-result>` JSON block.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewResult {
    pub verdict: String,
    pub summary: String,
    #[serde(alias = "outcome_checks")]
    pub outcomes: Vec<OutcomeCheck>,
    pub findings: Vec<ReviewFinding>,
}

/// Persisted or in-flight pre-merge review run (`batch_reviews`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchReviewRow {
    pub id: i64,
    pub batch_id: i64,
    pub round: i64,
    pub profile: String,
    pub session_id: Option<String>,
    pub status: String,
    pub verdict: Option<String>,
    pub summary: String,
    pub result_json: Option<String>,
    pub result: Option<ReviewResult>,
    pub created_at: String,
    pub updated_at: String,
}

impl BatchReviewRow {
    /// Returns the parsed `ReviewResult` if populated by the bridge mapper.
    pub fn parsed_result(&self) -> Option<&ReviewResult> {
        self.result.as_ref()
    }
}

/// Active or completed parallel batch run (`Batch` in `BatchPanel.tsx`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchRow {
    pub id: i64,
    pub goal_id: Option<i64>,
    pub source_session_id: String,
    pub title: String,
    pub project: Option<String>,
    pub repo_root: String,
    pub base_branch: String,
    pub integration_branch: String,
    pub status: String,
    pub max_concurrency: u32,
    pub tasks: Vec<BatchTaskRow>,
    pub risk_tier: Option<RiskTier>,
    pub preflight: Option<PreflightPacket>,
    pub reviews: Vec<BatchReviewRow>,
}

impl BatchRow {
    /// True while a batch worker or fix wave is queued, running, or merging.
    pub fn is_active(&self) -> bool {
        self.status.trim().eq_ignore_ascii_case("running")
            || self.tasks.iter().any(|t| {
                matches!(
                    t.status.trim().to_ascii_lowercase().as_str(),
                    "queued" | "running" | "merging"
                )
            })
    }

    /// True while an independent review round is running for this batch.
    pub fn is_review_running(&self) -> bool {
        self.status.trim().eq_ignore_ascii_case("reviewing")
            || self
                .reviews
                .iter()
                .any(|r| r.status.trim().eq_ignore_ascii_case("running"))
    }

    /// True when the batch is in a terminal state (merged or cancelled).
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status.trim().to_ascii_lowercase().as_str(),
            "merged" | "cancelled"
        )
    }

    /// True when review finding selection and review/fix triggers should be locked.
    pub fn is_review_actions_locked(&self) -> bool {
        self.is_active() || self.is_review_running() || self.is_terminal()
    }
}

/// Editable task entry inside the native Batch Review draft.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DraftBatchTask {
    pub proposal_id: i64,
    pub title: String,
    pub prompt: String,
    pub extra_context: String,
    pub wave: u32,
    pub engine: ConsoleEngine,
    /// Model id for this worker; empty = the engine's default from Settings.
    pub model: String,
    pub skip: bool,
}

/// Draft configuration before `POST /api/batches` (`BatchReviewModal`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchDraft {
    pub title: String,
    pub goal_id: Option<i64>,
    pub source_session_id: Option<String>,
    pub repo_root: String,
    pub max_concurrency: u32,
    pub tasks: Vec<DraftBatchTask>,
}

impl BatchDraft {
    /// Counts non-skipped tasks ready to run.
    pub fn active_count(&self) -> usize {
        self.tasks.iter().filter(|t| !t.skip).count()
    }
}

/// Inline "New Chat" form on a goal: the message, agent and model, sent only on Start.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GoalChatDraft {
    pub text: TextBuffer,
    pub engine: ConsoleEngine,
    /// Empty = the engine's default model from Settings.
    pub model: String,
}

/// Dictation state for Console prompt inputs (`Ctrl+D` / Mic button).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConsoleDictation {
    #[default]
    Off,
    Recording,
    Transcribing,
}

/// Where a pasted image reference (`[image: downloads/attachments/...]`) should be inserted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteTarget {
    Session(String),
    GoalChat(i64),
}

/// Appends a piece (e.g. an image reference or dictation transcript) to a prompt buffer with a
/// separating space, matching the web UI's `withPiece`.
pub fn append_prompt_piece(buf: &mut TextBuffer, piece: &str) {
    let p = piece.trim();
    if p.is_empty() {
        return;
    }
    if !buf.text.is_empty() && !buf.text.ends_with(char::is_whitespace) {
        buf.text.push(' ');
    }
    buf.text.push_str(p);
    buf.text.push(' ');
    buf.cursor = buf.len();
    buf.anchor = None;
}

/// Session-view UI edits that stay inside the Console (no backend call).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionUiAction {
    ToggleLogs,
    ShowAllTurns,
}

/// Goal-view edits that stay inside the Console (no backend call): the New Chat form and the
/// batch (waves) review before launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalUiAction {
    OpenChatDraft { engine: ConsoleEngine },
    CancelChatDraft,
    SetChatEngine(ConsoleEngine),
    SetChatModel(String),
    ToggleModelDropdown(usize),
    CloseModelDropdown,
    /// Opens the batch review with this draft (built from the goal's step proposals).
    OpenBatchDraft(BatchDraft),
    CloseBatchDraft,
    SetTaskSkip { index: usize, skip: bool },
    SetTaskEngine { index: usize, engine: ConsoleEngine },
    SetTaskModel { index: usize, model: String },
    SetTaskWave { index: usize, wave: u32 },
    /// Same agent and model for every task.
    SetAllEngine(ConsoleEngine),
    SetAllModel(String),
    SetConcurrency(u32),
    ToggleReviewFinding { batch_id: i64, finding_id: String },
    SelectAllReviewFindings { batch_id: i64, finding_ids: Vec<String> },
    ClearReviewFindings { batch_id: i64 },
}

/// Full state for an open Goal view (`console/session.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GoalDetailState {
    pub goal_id: i64,
    pub goal: Option<GoalSummary>,
    pub proposals: Vec<GoalProposal>,
    pub events: Vec<GoalEventRow>,
    pub parked: Vec<ParkedIdea>,
    pub sessions: Vec<SessionSummary>,
    pub batches: Vec<BatchRow>,
    pub batch_draft: Option<BatchDraft>,
    pub new_chat: Option<GoalChatDraft>,
    pub open_model_dropdown: Option<usize>,
    /// Selected finding IDs per `batch_id` in the Decision Packet card.
    pub selected_findings: BTreeMap<i64, BTreeSet<String>>,
    pub loading: bool,
    pub error: Option<String>,
}

impl GoalDetailState {
    pub fn for_goal(goal_id: i64, summary: Option<GoalSummary>) -> Self {
        Self {
            goal_id,
            goal: summary,
            loading: true,
            ..Default::default()
        }
    }
}

// ───────────────────────────── work hubs state ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectFilter {
    #[default]
    Active,
    Archived,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectMetaRow {
    pub name: String,
    pub category: String,
    pub archived: bool,
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectItemRow {
    pub kind: String,
    #[serde(rename = "ref")]
    pub item_ref: String,
    pub project: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectNextStep {
    pub index: usize,
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectContextRow {
    pub last_done: String,
    pub next: Vec<ProjectNextStep>,
    pub notes: String,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectsHubState {
    pub projects: Vec<String>,
    pub archived: Vec<String>,
    pub meta: Vec<ProjectMetaRow>,
    pub items: Vec<ProjectItemRow>,
    pub contexts: HashMap<String, ProjectContextRow>,
    pub filter: ProjectFilter,
    pub search: String,
    pub selected: Option<String>,
}

impl ProjectsHubState {
    pub fn is_archived(&self, name: &str) -> bool {
        self.archived.iter().any(|a| a.eq_ignore_ascii_case(name))
            || self
                .meta
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(name))
                .is_some_and(|m| m.archived)
    }

    pub fn visible_names(&self) -> Vec<String> {
        let q = self.search.trim().to_ascii_lowercase();
        let mut all: Vec<String> = Vec::new();
        for p in self.projects.iter().chain(self.archived.iter()) {
            if !all.iter().any(|x| x.eq_ignore_ascii_case(p)) {
                all.push(p.clone());
            }
        }
        all.into_iter()
            .filter(|name| {
                let arch = self.is_archived(name);
                let passes_filter = match self.filter {
                    ProjectFilter::Active => !arch,
                    ProjectFilter::Archived => arch,
                    ProjectFilter::All => true,
                };
                passes_filter && (q.is_empty() || name.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobKind {
    #[default]
    Tool,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JobRow {
    pub id: i64,
    pub name: String,
    pub project: Option<String>,
    pub kind: JobKind,
    pub tool: Option<String>,
    pub args: Vec<String>,
    pub prompt: Option<String>,
    pub every_min: u32,
    pub out_dir: Option<String>,
    pub enabled: bool,
    pub approved: bool,
    pub created_by: String,
    pub last_run_at: Option<String>,
    pub next_run_at: Option<i64>,
    pub last_status: Option<String>,
    pub last_output: Option<String>,
    pub last_session: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobsHubState {
    pub jobs: Vec<JobRow>,
    pub search: String,
    pub selected_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShortcutKind {
    #[default]
    Url,
    Prompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShortcutRow {
    pub id: i64,
    pub label: String,
    pub kind: ShortcutKind,
    pub value: String,
}

/// One quick note from `GET /api/notes` (plain text; the first line reads as its title).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NoteRow {
    pub id: i64,
    pub text: String,
    pub updated_at: String,
}

/// Notes hub (the quick notepad, newest edit first).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotesHubState {
    pub notes: Vec<NoteRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaunchpadHubState {
    pub shortcuts: Vec<ShortcutRow>,
    pub search: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryDocRow {
    pub path: String,
    pub name: String,
    pub category: String,
    pub pages: Option<u32>,
    pub size: u64,
    pub summary: Option<String>,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LibraryHubState {
    pub documents: Vec<LibraryDocRow>,
    pub folders: Vec<String>,
    pub gaps: HashMap<String, Vec<String>>,
    pub search_query: String,
    pub search_results: Vec<LibraryDocRow>,
    pub selected_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LinkRow {
    pub name: String,
    pub path: String,
    pub created_at: String,
    pub mapped: bool,
    pub architecture: bool,
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LinksHubState {
    pub links: Vec<LinkRow>,
    pub search: String,
    pub show_archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryHubState {
    pub sessions: Vec<SessionSummary>,
    pub search: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LearnSubjectRow {
    pub name: String,
    pub cards: u32,
    #[serde(rename = "new")]
    pub new_cards: u32,
    pub due: u32,
    pub learned: u32,
    pub new_today: u32,
    pub new_per_day: u32,
    pub pending: Vec<String>,
    pub ready: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LearnHubState {
    pub subjects: Vec<LearnSubjectRow>,
    pub problems: Vec<String>,
    pub selected_subject: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RoutineStepRow {
    pub tool: String,
    pub args_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RoutineRow {
    pub name: String,
    pub steps: Vec<RoutineStepRow>,
    pub created_at: String,
    pub last_run_at: Option<String>,
    pub run_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoutinesHubState {
    pub routines: Vec<RoutineRow>,
    pub running_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryRow {
    pub id: String,
    pub key: String,
    pub content: String,
    pub kind: String,
    pub project: Option<String>,
    pub source_session: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemoriesHubState {
    pub memories: Vec<MemoryRow>,
    pub search: String,
    pub project_filter: Option<String>,
}

impl MemoriesHubState {
    pub fn visible(&self) -> Vec<&MemoryRow> {
        let q = self.search.trim().to_ascii_lowercase();
        self.memories
            .iter()
            .filter(|m| {
                let proj_ok = match &self.project_filter {
                    None => true,
                    Some(p) if p.is_empty() => m.project.is_none(),
                    Some(p) => m.project.as_deref().is_some_and(|mp| mp.eq_ignore_ascii_case(p)),
                };
                proj_ok
                    && (q.is_empty()
                        || m.key.to_ascii_lowercase().contains(&q)
                        || m.content.to_ascii_lowercase().contains(&q)
                        || m.kind.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }
}

/// Aggregated state for all 9 work hubs (`console/hubs_work.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkHubsState {
    pub projects: ProjectsHubState,
    pub jobs: JobsHubState,
    pub launchpad: LaunchpadHubState,
    pub library: LibraryHubState,
    pub links: LinksHubState,
    pub history: HistoryHubState,
    pub learn: LearnHubState,
    pub routines: RoutinesHubState,
    pub memories: MemoriesHubState,
    pub notes: NotesHubState,
}

// ───────────────────────────── system hubs state ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginSkillRow {
    pub name: String,
    pub description: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginToolRow {
    pub name: String,
    pub description: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginConfigField {
    pub name: String,
    pub label: String,
    pub placeholder: Option<String>,
    pub field_type: Option<String>,
    pub required: bool,
    pub help: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginRow {
    pub name: String,
    pub dir: String,
    pub private: bool,
    pub enabled: bool,
    pub source: String,
    pub ref_url: Option<String>,
    pub installed_at: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
    pub mention: Option<String>,
    pub configured: Option<bool>,
    pub skills: Vec<PluginSkillRow>,
    pub tools: Vec<PluginToolRow>,
    pub config_fields: Vec<PluginConfigField>,
    pub map_path: Option<String>,
    pub map_stale: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginsSubTab {
    #[default]
    Plugins,
    Skills,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginsHubState {
    pub plugins: Vec<PluginRow>,
    pub sub_tab: PluginsSubTab,
    pub search: String,
    pub expanded: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct McpServerRow {
    pub name: String,
    pub alias: String,
    pub server_type: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub source: String,
    pub read_only: bool,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpsHubState {
    pub servers: Vec<McpServerRow>,
    pub search: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CoreInfoState {
    pub workspace: String,
    pub server_version: String,
    pub open_sessions: u32,
    pub closed_sessions: u32,
    pub documents: u32,
    pub active_goals: u32,
}

/// Aggregated state for all system hubs (`console/hubs_system.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemHubsState {
    pub plugins: PluginsHubState,
    pub mcps: McpsHubState,
    pub core: CoreInfoState,
}

// ───────────────────────────── settings & setup state ─────────────────────────────

/// Sub-tabs of the Settings panel (`SettingsTabId` in `ui/components/settings/types.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingsTab {
    #[default]
    General,
    Agents,
    Voice,
    Learn,
    Integrations,
    Programs,
}

impl SettingsTab {
    pub const ALL: &'static [SettingsTab] = &[
        Self::General,
        Self::Agents,
        Self::Voice,
        Self::Learn,
        Self::Integrations,
        Self::Programs,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Agents => "agents",
            Self::Voice => "voice",
            Self::Learn => "learn",
            Self::Integrations => "integrations",
            Self::Programs => "programs",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Agents => "Agents",
            Self::Voice => "Voice",
            Self::Learn => "Learn",
            Self::Integrations => "Integrations",
            Self::Programs => "Programs",
        }
    }
}

/// Editable settings payload (`Settings` in `ui/components/settings/types.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsValues {
    pub work_min: u32,
    pub pause_min: u32,
    pub snooze_min: u32,
    pub grace_min: u32,
    pub new_per_day: u32,
    pub new_per_session: u32,
    pub session_cards: u32,
    pub engine: ConsoleEngine,
    pub claude_model: String,
    pub agy_model: String,
    pub agent_timeout_min: u32,
    pub permission_mode: PermissionMode,
    pub voice_lang: String,
    pub stt_provider: String,
    pub stt_model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stt_variant: Option<String>,
    pub tts_provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tts_variant: Option<String>,
    pub tts_providers: Vec<String>,
    pub tts_voice: String,
    pub tts_rate: f32,
    pub talking_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talking_engine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talking_model: Option<String>,
}

impl Default for SettingsValues {
    fn default() -> Self {
        Self {
            work_min: 50,
            pause_min: 10,
            snooze_min: 5,
            grace_min: 2,
            new_per_day: 20,
            new_per_session: 5,
            session_cards: 10,
            engine: ConsoleEngine::Claude,
            claude_model: String::new(),
            agy_model: String::new(),
            agent_timeout_min: 30,
            permission_mode: PermissionMode::AcceptEdits,
            voice_lang: "en".to_string(),
            stt_provider: "parakeet".to_string(),
            stt_model: String::new(),
            stt_variant: None,
            tts_provider: "kokoro".to_string(),
            tts_variant: None,
            tts_providers: Vec::new(),
            tts_voice: String::new(),
            tts_rate: 1.0,
            talking_enabled: false,
            talking_engine: None,
            talking_model: None,
        }
    }
}

/// One prerequisite program check (`GET /api/settings/checks`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProgramCheckRow {
    pub name: String,
    pub required: bool,
    pub what: String,
    pub install: String,
    pub found: Option<String>,
}

/// API key configuration status for voice/LLM providers (`VoiceKeysStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceKeyStatus {
    pub provider: String,
    pub configured: bool,
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeTestState {
    Idle,
    Running,
    Ok(String),
    Failed(String),
}

impl Default for ClaudeTestState {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalVoiceModel {
    Parakeet,
    Kokoro,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalModelProgress {
    pub stage: String,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub percent: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalModelVariantStatus {
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalModelVariants {
    pub fp32: Option<LocalModelVariantStatus>,
    pub fp16: Option<LocalModelVariantStatus>,
    pub int8: Option<LocalModelVariantStatus>,
}

/// Hardware / install status for a local voice model (`/api/voice/{kokoro,parakeet}/status`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalModelStatus {
    pub installed: bool,
    pub loaded: bool,
    pub execution_provider: Option<String>,
    pub active_variant: Option<String>,
    pub loaded_variant: Option<String>,
    pub recommended_variant: Option<String>,
    pub variants: Option<LocalModelVariants>,
    pub downloading: bool,
    pub progress: Option<LocalModelProgress>,
    pub gpu_name: Option<String>,
    pub gpu_vram_mb: Option<u64>,
    pub error: Option<String>,
}

/// Full state for Settings and Setup Wizard (`console/settings.rs`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SettingsState {
    pub tab: SettingsTab,
    pub values: SettingsValues,
    pub first_run: bool,
    pub workspace: String,
    pub next_workspace: Option<String>,
    pub checks: Vec<ProgramCheckRow>,
    pub voice_keys: Vec<VoiceKeyStatus>,
    pub parakeet_status: Option<LocalModelStatus>,
    pub kokoro_status: Option<LocalModelStatus>,
    pub claude_models: Vec<ModelChoice>,
    pub agy_models: Vec<ModelChoice>,
    pub claude_test: ClaudeTestState,
    pub dirty: bool,
    pub saving: bool,
}

// ───────────────────────────── commands & events ─────────────────────────────

/// Host/bridge → Console.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleCommand {
    /// Show the console window and navigate to `target`.
    Open(ConsoleTarget),
    /// Show the console as the compact quick chat docked beside the Ops focus card (no sidebar,
    /// no modal backdrop) and navigate to `target`.
    OpenCompact(ConsoleTarget),
    /// Navigate to `target` without changing window visibility.
    Navigate(ConsoleTarget),
    Show,
    Hide,
    Toggle,
    Quit,

    /// Sidebar badge counts keyed by [`ConsoleTab`].
    SetHubCounts(HashMap<ConsoleTab, u32>),
    /// Live open sessions index (used for titles, goal links, and status badges).
    SetSessions(Vec<SessionSummary>),
    UpsertSession(SessionSummary),
    RemoveSession(String),
    /// Open goals index.
    SetGoals(Vec<GoalSummary>),
    /// Pending approvals across all sessions.
    SetApprovals(Vec<SessionApproval>),
    /// Transient banner message.
    SetToast { kind: ToastKind, text: String },
    ClearToast,

    // Session detail updates
    SetSessionDetail {
        session_id: String,
        session: Option<SessionSummary>,
        turns: Vec<SessionTurn>,
    },
    AppendSessionLog {
        session_id: String,
        text: String,
    },
    SetSessionActivity {
        session_id: String,
        bullets: Vec<String>,
        files_changed: Vec<String>,
        active_step: Option<String>,
        logs: Vec<String>,
        reset: bool,
    },
    SetSessionQueue {
        session_id: String,
        queue: Vec<String>,
    },
    SetSessionPermissions {
        session_id: String,
        permissions: SessionPermissions,
    },

    // Goal detail updates
    SetGoalDetail {
        goal_id: i64,
        goal: Option<GoalSummary>,
        proposals: Vec<GoalProposal>,
        events: Vec<GoalEventRow>,
        parked: Vec<ParkedIdea>,
        sessions: Vec<SessionSummary>,
        batches: Vec<BatchRow>,
    },
    SetGoalBatches {
        goal_id: i64,
        batches: Vec<BatchRow>,
    },

    // Work hubs updates
    SetProjects {
        projects: Vec<String>,
        archived: Vec<String>,
        meta: Vec<ProjectMetaRow>,
        items: Vec<ProjectItemRow>,
        contexts: HashMap<String, ProjectContextRow>,
    },
    SetJobs(Vec<JobRow>),
    SetLaunchpad(Vec<ShortcutRow>),
    SetNotes(Vec<NoteRow>),
    SetLibrary {
        documents: Vec<LibraryDocRow>,
        folders: Vec<String>,
        gaps: HashMap<String, Vec<String>>,
    },
    SetLibrarySearch {
        query: String,
        results: Vec<LibraryDocRow>,
    },
    SetLinks(Vec<LinkRow>),
    SetHistory(Vec<SessionSummary>),
    SetLearn {
        subjects: Vec<LearnSubjectRow>,
        problems: Vec<String>,
    },
    SetRoutines(Vec<RoutineRow>),
    SetMemories(Vec<MemoryRow>),

    // System hubs updates
    SetPlugins(Vec<PluginRow>),
    SetMcps(Vec<McpServerRow>),
    SetCoreInfo(CoreInfoState),

    // Settings & Setup updates
    SetSettings {
        values: SettingsValues,
        first_run: bool,
        workspace: String,
        next_workspace: Option<String>,
    },
    SetProgramChecks(Vec<ProgramCheckRow>),
    SetVoiceKeys(Vec<VoiceKeyStatus>),
    SetLocalModelStatus {
        model: LocalVoiceModel,
        status: LocalModelStatus,
    },
    SetModels {
        engine: ConsoleEngine,
        models: Vec<ModelChoice>,
    },
    SetClaudeTestResult {
        ok: bool,
        message: String,
    },
    SetDictation(ConsoleDictation),
    DictationResult(String),
    InsertImageRef {
        target: PasteTarget,
        reference: String,
    },
}

/// Console → Host/bridge.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleEvent {
    // Window & navigation lifecycle
    Ready { hwnd: isize },
    Failed(String),
    VisibilityChanged(bool),
    Exited,
    TargetChanged(ConsoleTarget),
    RefreshRequested(ConsoleTarget),

    // Session actions
    CreateSession {
        prompt: String,
        engine: Option<ConsoleEngine>,
        project: Option<String>,
        goal_id: Option<i64>,
    },
    /// A new chat on a goal with the agent and model picked in the goal view.
    StartGoalChat {
        goal_id: i64,
        prompt: String,
        engine: ConsoleEngine,
        /// `None` = the engine's default model.
        model: Option<String>,
    },
    /// Console-local session view edit (raw logs toggle); never reaches the backend.
    SessionUi(SessionUiAction),
    /// Console-local goal view edit (New Chat form, batch review); never reaches the backend.
    GoalUi(GoalUiAction),
    SendMessage {
        session_id: String,
        prompt: String,
        redirect: bool,
        queue: bool,
    },
    StopSession {
        session_id: String,
    },
    CloseSession {
        session_id: String,
    },
    RemoveQueueItem {
        session_id: String,
        index: usize,
    },
    AnswerApproval {
        id: String,
        allow: bool,
        answers_json: Option<String>,
        message: Option<String>,
    },
    UpdateSessionPermissions {
        session_id: String,
        dirs: Vec<String>,
        mcp: Vec<String>,
        permission_mode: Option<PermissionMode>,
    },
    SetSessionGoal {
        session_id: String,
        goal_id: Option<i64>,
    },

    // Goal & batch actions
    ApproveProposal {
        proposal_id: i64,
        engine: Option<ConsoleEngine>,
    },
    DismissProposal {
        proposal_id: i64,
    },
    PromoteProposalToGoal {
        proposal_id: i64,
        done_when: String,
        non_goals: String,
    },
    UpdateGoal {
        goal_id: i64,
        title: String,
        done_when: String,
        non_goals: String,
    },
    ToggleGoalAutopilot {
        goal_id: i64,
        autopilot: bool,
    },
    CloseGoal {
        goal_id: i64,
        status: GoalStatus,
    },
    ReopenGoal {
        goal_id: i64,
    },
    DismissParked {
        idea_id: i64,
    },
    LaunchBatch(BatchDraft),
    CancelBatch {
        batch_id: i64,
    },
    MergeBatch {
        batch_id: i64,
    },
    ResolveBatch {
        batch_id: i64,
    },
    ReviewBatch {
        batch_id: i64,
        profile: Option<String>,
    },
    FixBatchFindings {
        batch_id: i64,
        finding_ids: Vec<String>,
    },

    // Work hubs actions
    CreateProject {
        name: String,
        category: String,
    },
    ArchiveProject {
        name: String,
        archived: bool,
    },
    DeleteProject {
        name: String,
    },
    TagProjectItem {
        kind: String,
        item_ref: String,
        project: String,
    },
    RunJob {
        job_id: i64,
    },
    ToggleJob {
        job_id: i64,
        enabled: bool,
    },
    ApproveJob {
        job_id: i64,
    },
    DeleteJob {
        job_id: i64,
    },
    RunShortcut {
        shortcut_id: i64,
        values: HashMap<String, String>,
    },
    CreateShortcut {
        label: String,
        kind: ShortcutKind,
        value: String,
    },
    DeleteShortcut {
        shortcut_id: i64,
    },
    AddNote {
        text: String,
    },
    UpdateNote {
        note_id: i64,
        text: String,
    },
    DeleteNote {
        note_id: i64,
    },
    SearchLibrary {
        query: String,
    },
    RevealLibraryPath {
        path: String,
    },
    TrashLibraryDoc {
        path: String,
    },
    AddLink {
        name: String,
        path: String,
        each: bool,
    },
    RemoveLink {
        name: String,
    },
    BuildCodeMap {
        link_name: String,
    },
    SearchHistory {
        query: String,
    },
    CreateLearnSubject {
        name: String,
    },
    StartStudy {
        subject: Option<String>,
    },
    RunRoutine {
        name: String,
    },
    DeleteRoutine {
        name: String,
    },
    SaveMemory {
        key: String,
        content: String,
        kind: String,
        project: Option<String>,
    },
    DeleteMemory {
        id: String,
    },

    // System hubs actions
    TogglePlugin {
        name: String,
        enabled: bool,
    },
    RemovePlugin {
        name: String,
    },
    InstallPlugin {
        source: String,
        target: String,
        custom_name: Option<String>,
    },
    AddMcpServer {
        name: String,
        server_type: String,
        command: Option<String>,
        args: Vec<String>,
        url: Option<String>,
    },
    RemoveMcpServer {
        name: String,
    },

    // Settings & Setup actions
    SaveSettings(SettingsValues),
    SetWorkspace {
        path: String,
    },
    SaveVoiceKey {
        provider: String,
        value: String,
    },
    ClearVoiceKey {
        provider: String,
    },
    RefreshProgramChecks,
    TestClaude,
    CompleteSetup,
    RefreshLocalVoiceModels,
    InstallLocalVoiceModel {
        model: LocalVoiceModel,
        variant: Option<String>,
    },

    // Dictation & image / large-text paste
    PasteImage {
        target: PasteTarget,
        mime: &'static str,
        bytes: Vec<u8>,
    },
    PasteText {
        target: PasteTarget,
        text: String,
    },
    DictationToggle,
    DictationStop,
    DictationCancel,
}

// ───────────────────────────── ConsoleModel ─────────────────────────────

/// Complete pure-Rust state of the Brain Console window.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConsoleModel {
    pub visible: bool,
    pub target: ConsoleTarget,
    /// Previous target to return to when pressing Esc/Back inside a session or goal.
    pub return_target: Option<ConsoleTarget>,
    pub hub_counts: HashMap<ConsoleTab, u32>,
    pub sessions: HashMap<String, SessionSummary>,
    pub goals: HashMap<i64, GoalSummary>,
    pub approvals: Vec<SessionApproval>,
    pub session: Option<SessionDetailState>,
    pub goal: Option<GoalDetailState>,
    pub work: WorkHubsState,
    pub system: SystemHubsState,
    pub settings: SettingsState,
    pub toast: Option<ConsoleToast>,
    pub dictation: ConsoleDictation,
    /// Quick-chat mode: the Console renders as a small transcript + composer docked under the Ops
    /// focus card instead of the full modal. Reset by every full `Open` and by `Hide`.
    pub compact: bool,
}

impl ConsoleModel {
    /// Applies a Console-local session view edit. Returns whether anything changed.
    pub fn apply_session_ui(&mut self, action: SessionUiAction) -> bool {
        let Some(detail) = self.session.as_mut() else { return false };
        match action {
            SessionUiAction::ToggleLogs => {
                detail.logs_expanded = !detail.logs_expanded;
                true
            }
            SessionUiAction::ShowAllTurns => {
                detail.show_all_turns = true;
                true
            }
        }
    }

    /// Applies a Console-local goal view edit to the open goal. Returns whether anything changed.
    pub fn apply_goal_ui(&mut self, action: GoalUiAction) -> bool {
        use GoalUiAction as A;
        let Some(detail) = self.goal.as_mut() else { return false };
        match action {
            A::OpenChatDraft { engine } => {
                if detail.new_chat.is_none() {
                    detail.new_chat = Some(GoalChatDraft { engine, ..Default::default() });
                }
                detail.open_model_dropdown = None;
            }
            A::CancelChatDraft => {
                detail.new_chat = None;
                detail.open_model_dropdown = None;
            }
            A::SetChatEngine(engine) => {
                let Some(d) = detail.new_chat.as_mut() else { return false };
                if d.engine != engine {
                    d.engine = engine;
                    d.model.clear();
                }
                detail.open_model_dropdown = None;
            }
            A::SetChatModel(model) => {
                let Some(d) = detail.new_chat.as_mut() else { return false };
                d.model = model;
                detail.open_model_dropdown = None;
            }
            A::ToggleModelDropdown(slot) => {
                detail.open_model_dropdown =
                    if detail.open_model_dropdown == Some(slot) { None } else { Some(slot) };
            }
            A::CloseModelDropdown => {
                if detail.open_model_dropdown.take().is_none() {
                    return false;
                }
            }
            A::OpenBatchDraft(draft) => {
                detail.batch_draft = Some(draft);
                detail.open_model_dropdown = None;
            }
            A::CloseBatchDraft => {
                detail.batch_draft = None;
                detail.open_model_dropdown = None;
            }
            A::SetConcurrency(n) => {
                let Some(d) = detail.batch_draft.as_mut() else { return false };
                d.max_concurrency = n.clamp(1, 8);
            }
            A::SetAllEngine(engine) => {
                let Some(d) = detail.batch_draft.as_mut() else { return false };
                for t in &mut d.tasks {
                    if t.engine != engine {
                        t.engine = engine;
                        t.model.clear();
                    }
                }
                detail.open_model_dropdown = None;
            }
            A::SetAllModel(model) => {
                let Some(d) = detail.batch_draft.as_mut() else { return false };
                for t in &mut d.tasks {
                    t.model = model.clone();
                }
                detail.open_model_dropdown = None;
            }
            A::SetTaskSkip { index, skip } => {
                let Some(t) = detail.batch_draft.as_mut().and_then(|d| d.tasks.get_mut(index)) else { return false };
                t.skip = skip;
                detail.open_model_dropdown = None;
            }
            A::SetTaskEngine { index, engine } => {
                let Some(t) = detail.batch_draft.as_mut().and_then(|d| d.tasks.get_mut(index)) else { return false };
                if t.engine != engine {
                    t.engine = engine;
                    t.model.clear();
                }
                detail.open_model_dropdown = None;
            }
            A::SetTaskModel { index, model } => {
                let Some(t) = detail.batch_draft.as_mut().and_then(|d| d.tasks.get_mut(index)) else { return false };
                t.model = model;
                detail.open_model_dropdown = None;
            }
            A::SetTaskWave { index, wave } => {
                let Some(t) = detail.batch_draft.as_mut().and_then(|d| d.tasks.get_mut(index)) else { return false };
                t.wave = wave.clamp(1, 9);
            }
            A::ToggleReviewFinding { batch_id, finding_id } => {
                if detail
                    .batches
                    .iter()
                    .any(|b| b.id == batch_id && b.is_review_actions_locked())
                {
                    return false;
                }
                let set = detail.selected_findings.entry(batch_id).or_default();
                if !set.remove(&finding_id) {
                    set.insert(finding_id);
                }
            }
            A::SelectAllReviewFindings { batch_id, finding_ids } => {
                if detail
                    .batches
                    .iter()
                    .any(|b| b.id == batch_id && b.is_review_actions_locked())
                {
                    return false;
                }
                let set = detail.selected_findings.entry(batch_id).or_default();
                set.extend(finding_ids);
            }
            A::ClearReviewFindings { batch_id } => {
                detail.selected_findings.remove(&batch_id);
            }
        }
        true
    }

    /// Models offered for `engine` (from `/api/models`), for the goal view pickers.
    pub fn models_for(&self, engine: ConsoleEngine) -> &[ModelChoice] {
        match engine {
            ConsoleEngine::Claude => &self.settings.claude_models,
            ConsoleEngine::Agy => &self.settings.agy_models,
        }
    }

    pub fn new(visible: bool) -> Self {
        Self {
            visible,
            ..Default::default()
        }
    }

    /// Sidebar badge count for `tab`, if known.
    pub fn hub_count(&self, tab: ConsoleTab) -> Option<u32> {
        self.hub_counts.get(&tab).copied()
    }

    /// Human-readable title for the Console header bar.
    pub fn header_title(&self) -> String {
        match &self.target {
            ConsoleTarget::Hub(tab) => tab.label().to_string(),
            ConsoleTarget::Session(id) => self
                .session
                .as_ref()
                .filter(|s| s.session_id == *id)
                .and_then(|s| s.session.as_ref())
                .or_else(|| self.sessions.get(id))
                .map(|s| one_line_title(&s.title))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Agent Session".to_string()),
            ConsoleTarget::Goal(id) => self
                .goal
                .as_ref()
                .filter(|g| g.goal_id == *id)
                .and_then(|g| g.goal.as_ref())
                .or_else(|| self.goals.get(id))
                .map(|g| format!("Goal #{}: {}", g.id, one_line_title(&g.title)))
                .unwrap_or_else(|| format!("Goal #{id}")),
            ConsoleTarget::Setup => "Setup Wizard".to_string(),
        }
    }

    /// Ensures `self.session` / `self.goal` matches `target` when entering it.
    fn sync_detail_for_target(&mut self, target: &ConsoleTarget, reset_existing: bool) {
        match target {
            ConsoleTarget::Session(id) => {
                if reset_existing || self.session.as_ref().is_none_or(|s| s.session_id != *id) {
                    let summary = self.sessions.get(id).cloned();
                    let mut detail = SessionDetailState::for_session(id.clone(), summary);
                    detail.approvals = self
                        .approvals
                        .iter()
                        .filter(|a| a.session_id.as_deref() == Some(id.as_str()))
                        .cloned()
                        .collect();
                    self.session = Some(detail);
                }
            }
            ConsoleTarget::Goal(id) => {
                if reset_existing || self.goal.as_ref().is_none_or(|g| g.goal_id != *id) {
                    let summary = self.goals.get(id).cloned();
                    self.goal = Some(GoalDetailState::for_goal(*id, summary));
                }
            }
            ConsoleTarget::Hub(_) | ConsoleTarget::Setup => {}
        }
    }

    /// Navigates to `target`, updating detail state slices cleanly.
    pub fn navigate(&mut self, target: ConsoleTarget) {
        if self.target == target {
            return;
        }
        match &target {
            ConsoleTarget::Session(_) => {
                if !matches!(self.target, ConsoleTarget::Session(_) | ConsoleTarget::Setup) {
                    self.return_target = Some(self.target.clone());
                }
            }
            ConsoleTarget::Goal(_) => {
                if matches!(self.target, ConsoleTarget::Hub(_)) {
                    self.return_target = Some(self.target.clone());
                }
            }
            ConsoleTarget::Hub(_) => {
                self.return_target = None;
            }
            ConsoleTarget::Setup => {}
        }
        self.sync_detail_for_target(&target, true);
        self.target = target;
    }

    /// Opens a hub tab directly, clearing any return target.
    pub fn select_tab(&mut self, tab: ConsoleTab) {
        self.return_target = None;
        self.target = ConsoleTarget::Hub(tab);
    }

    /// Cycles the active hub tab forward (`delta > 0`) or backward (`delta < 0`).
    /// Returns the newly selected tab when currently on a hub view.
    pub fn step_tab(&mut self, delta: isize) -> Option<ConsoleTab> {
        let ConsoleTarget::Hub(current) = self.target else {
            return None;
        };
        let next = if delta >= 0 {
            current.next()
        } else {
            current.prev()
        };
        self.select_tab(next);
        Some(next)
    }

    /// Jumps to a hub tab via number keys (`1`–`9`, `0`) when on a hub view.
    pub fn select_shortcut(&mut self, ch: char) -> Option<ConsoleTab> {
        if !matches!(self.target, ConsoleTarget::Hub(_)) {
            return None;
        }
        let tab = ConsoleTab::from_shortcut(ch)?;
        self.select_tab(tab);
        Some(tab)
    }

    /// Pops `return_target` when available (returns `true`); returns `false` when the window should hide.
    pub fn go_back(&mut self) -> bool {
        if let Some(prev) = self.return_target.take() {
            self.sync_detail_for_target(&prev, false);
            self.target = prev;
            true
        } else {
            false
        }
    }

    /// Jumps from an active session to its linked goal (mirrors the `G` hotkey in `DetailDrawer.tsx`).
    pub fn jump_session_to_goal(&mut self) -> Option<i64> {
        let ConsoleTarget::Session(id) = &self.target else {
            return None;
        };
        let goal_id = self
            .session
            .as_ref()
            .filter(|s| s.session_id == *id)
            .and_then(SessionDetailState::goal_id)
            .or_else(|| self.sessions.get(id).and_then(|s| s.goal_id))?;
        self.navigate(ConsoleTarget::Goal(goal_id));
        Some(goal_id)
    }

    /// Applies one [`ConsoleCommand`] from the host/bridge and returns the required window effect.
    pub fn apply(&mut self, cmd: ConsoleCommand) -> ConsoleEffect {
        use ConsoleCommand as C;
        match cmd {
            C::Open(target) => {
                self.compact = false;
                self.navigate(target);
                self.visible = true;
                ConsoleEffect::Show
            }
            C::OpenCompact(target) => {
                self.compact = true;
                self.navigate(target);
                self.visible = true;
                ConsoleEffect::Show
            }
            C::Navigate(target) => {
                self.navigate(target);
                ConsoleEffect::None
            }
            C::Show => {
                self.visible = true;
                ConsoleEffect::Show
            }
            C::Hide => {
                self.visible = false;
                self.compact = false;
                ConsoleEffect::Hide
            }
            C::Toggle => {
                if self.visible {
                    self.visible = false;
                    ConsoleEffect::Hide
                } else {
                    self.visible = true;
                    ConsoleEffect::Show
                }
            }
            C::Quit => ConsoleEffect::Quit,

            C::SetHubCounts(mut counts) => {
                // The bridge's count sweep doesn't cover Notes; keep the count SetNotes recorded.
                if let Some(n) = self.hub_counts.get(&ConsoleTab::Notes).copied() {
                    counts.entry(ConsoleTab::Notes).or_insert(n);
                }
                self.hub_counts = counts;
                ConsoleEffect::None
            }
            C::SetSessions(list) => {
                self.sessions = list.into_iter().map(|s| (s.id.clone(), s)).collect();
                if let Some(detail) = &mut self.session {
                    if let Some(live) = self.sessions.get(&detail.session_id) {
                        detail.session = Some(live.clone());
                    }
                }
                ConsoleEffect::None
            }
            C::UpsertSession(s) => {
                let id = s.id.clone();
                if s.is_closed() {
                    self.sessions.remove(&id);
                } else {
                    self.sessions.insert(id.clone(), s.clone());
                }
                if let Some(detail) = &mut self.session {
                    if detail.session_id == id {
                        detail.session = Some(s);
                    }
                }
                ConsoleEffect::None
            }
            C::RemoveSession(id) => {
                self.sessions.remove(&id);
                ConsoleEffect::None
            }
            C::SetGoals(list) => {
                self.goals = list.into_iter().map(|g| (g.id, g)).collect();
                if let Some(detail) = &mut self.goal {
                    if let Some(live) = self.goals.get(&detail.goal_id) {
                        detail.goal = Some(live.clone());
                    }
                }
                ConsoleEffect::None
            }
            C::SetApprovals(list) => {
                self.approvals = list;
                if let Some(detail) = &mut self.session {
                    detail.approvals = self
                        .approvals
                        .iter()
                        .filter(|a| a.session_id.as_deref() == Some(detail.session_id.as_str()))
                        .cloned()
                        .collect();
                }
                ConsoleEffect::None
            }
            C::SetToast { kind, text } => {
                self.toast = Some(ConsoleToast { kind, text });
                ConsoleEffect::None
            }
            C::ClearToast => {
                self.toast = None;
                ConsoleEffect::None
            }

            C::SetSessionDetail {
                session_id,
                session,
                turns,
            } => {
                let detail = self
                    .session
                    .get_or_insert_with(|| SessionDetailState::for_session(session_id.clone(), None));
                if detail.session_id == session_id {
                    let prev_turns = detail.turns.len();
                    if let Some(s) = session {
                        detail.session = Some(s);
                    }
                    let should_clear_pending = detail.pending_prompt.as_ref().is_some_and(|pending| {
                        detail.session.as_ref().is_some_and(SessionSummary::is_running)
                            || turns.len() > prev_turns
                            || turns
                                .iter()
                                .rev()
                                .take(2)
                                .any(|t| t.role == TurnRole::User && t.text.trim() == pending.trim())
                    });
                    detail.turns = turns;
                    if should_clear_pending {
                        detail.pending_prompt = None;
                    }
                    detail.loading = false;
                    detail.error = None;
                }
                ConsoleEffect::None
            }
            C::AppendSessionLog { session_id, text } => {
                if let Some(detail) = &mut self.session {
                    if detail.session_id == session_id {
                        detail.push_log(text);
                    }
                }
                ConsoleEffect::None
            }
            C::SetSessionActivity {
                session_id,
                bullets,
                files_changed,
                active_step,
                logs,
                reset,
            } => {
                if let Some(detail) = &mut self.session {
                    if detail.session_id == session_id {
                        if reset {
                            detail.logs.clear();
                        }
                        detail.activity_bullets = bullets.into_iter().take(3).collect();
                        detail.files_changed = files_changed;
                        detail.active_step = active_step;
                        if !logs.is_empty() {
                            detail.logs.clear();
                            for line in logs {
                                detail.push_log(line);
                            }
                        }
                    }
                }
                ConsoleEffect::None
            }
            C::SetSessionQueue { session_id, queue } => {
                if let Some(detail) = &mut self.session {
                    if detail.session_id == session_id {
                        detail.queue = queue;
                    }
                }
                ConsoleEffect::None
            }
            C::SetSessionPermissions {
                session_id,
                permissions,
            } => {
                if let Some(detail) = &mut self.session {
                    if detail.session_id == session_id {
                        detail.permissions = Some(permissions);
                    }
                }
                ConsoleEffect::None
            }

            C::SetGoalDetail {
                goal_id,
                goal,
                proposals,
                events,
                parked,
                sessions,
                batches,
            } => {
                if self.target == ConsoleTarget::Goal(goal_id)
                    && self.goal.as_ref().is_none_or(|d| d.goal_id != goal_id)
                {
                    let summary = self.goals.get(&goal_id).cloned();
                    self.goal = Some(GoalDetailState::for_goal(goal_id, summary));
                }
                let detail = self
                    .goal
                    .get_or_insert_with(|| GoalDetailState::for_goal(goal_id, None));
                if detail.goal_id == goal_id {
                    if let Some(g) = goal {
                        detail.goal = Some(g);
                    }
                    detail.proposals = proposals;
                    detail.events = events;
                    detail.parked = parked;
                    detail.sessions = sessions;
                    detail.batches = batches;
                    for b in &detail.batches {
                        if b.is_review_actions_locked() {
                            detail.selected_findings.remove(&b.id);
                        }
                    }
                    detail.loading = false;
                    detail.error = None;
                }
                ConsoleEffect::None
            }
            C::SetGoalBatches { goal_id, batches } => {
                if let Some(detail) = &mut self.goal {
                    if detail.goal_id == goal_id {
                        detail.batches = batches;
                        for b in &detail.batches {
                            if b.is_review_actions_locked() {
                                detail.selected_findings.remove(&b.id);
                            }
                        }
                    }
                }
                ConsoleEffect::None
            }

            C::SetProjects {
                projects,
                archived,
                meta,
                items,
                contexts,
            } => {
                self.hub_counts.insert(ConsoleTab::Projects, projects.len() as u32);
                self.work.projects.projects = projects;
                self.work.projects.archived = archived;
                self.work.projects.meta = meta;
                self.work.projects.items = items;
                self.work.projects.contexts = contexts;
                ConsoleEffect::None
            }
            C::SetJobs(jobs) => {
                self.hub_counts.insert(ConsoleTab::Jobs, jobs.len() as u32);
                self.work.jobs.jobs = jobs;
                ConsoleEffect::None
            }
            C::SetNotes(notes) => {
                self.hub_counts.insert(ConsoleTab::Notes, notes.len() as u32);
                self.work.notes.notes = notes;
                ConsoleEffect::None
            }
            C::SetLaunchpad(shortcuts) => {
                self.hub_counts
                    .insert(ConsoleTab::Launchpad, shortcuts.len() as u32);
                self.work.launchpad.shortcuts = shortcuts;
                ConsoleEffect::None
            }
            C::SetLibrary {
                documents,
                folders,
                gaps,
            } => {
                self.hub_counts
                    .insert(ConsoleTab::Library, documents.len() as u32);
                self.work.library.documents = documents;
                self.work.library.folders = folders;
                self.work.library.gaps = gaps;
                ConsoleEffect::None
            }
            C::SetLibrarySearch { query, results } => {
                self.work.library.search_query = query;
                self.work.library.search_results = results;
                ConsoleEffect::None
            }
            C::SetLinks(links) => {
                self.hub_counts.insert(ConsoleTab::Links, links.len() as u32);
                self.work.links.links = links;
                ConsoleEffect::None
            }
            C::SetHistory(sessions) => {
                self.hub_counts
                    .insert(ConsoleTab::History, sessions.len() as u32);
                self.work.history.sessions = sessions;
                ConsoleEffect::None
            }
            C::SetLearn { subjects, problems } => {
                self.hub_counts
                    .insert(ConsoleTab::Learn, subjects.len() as u32);
                self.work.learn.subjects = subjects;
                self.work.learn.problems = problems;
                ConsoleEffect::None
            }
            C::SetRoutines(routines) => {
                self.hub_counts
                    .insert(ConsoleTab::Routines, routines.len() as u32);
                self.work.routines.routines = routines;
                ConsoleEffect::None
            }
            C::SetMemories(memories) => {
                self.hub_counts
                    .insert(ConsoleTab::Memories, memories.len() as u32);
                self.work.memories.memories = memories;
                ConsoleEffect::None
            }

            C::SetPlugins(plugins) => {
                self.hub_counts
                    .insert(ConsoleTab::Plugins, plugins.len() as u32);
                self.system.plugins.plugins = plugins;
                ConsoleEffect::None
            }
            C::SetMcps(servers) => {
                self.hub_counts
                    .insert(ConsoleTab::Mcps, servers.len() as u32);
                self.system.mcps.servers = servers;
                ConsoleEffect::None
            }
            C::SetCoreInfo(core) => {
                self.system.core = core;
                ConsoleEffect::None
            }

            C::SetSettings {
                values,
                first_run,
                workspace,
                next_workspace,
            } => {
                self.settings.values = values;
                self.settings.first_run = first_run;
                self.settings.workspace = workspace;
                self.settings.next_workspace = next_workspace;
                self.settings.dirty = false;
                self.settings.saving = false;
                ConsoleEffect::None
            }
            C::SetProgramChecks(checks) => {
                self.settings.checks = checks;
                ConsoleEffect::None
            }
            C::SetVoiceKeys(keys) => {
                self.settings.voice_keys = keys;
                ConsoleEffect::None
            }
            C::SetLocalModelStatus { model, status } => {
                match model {
                    LocalVoiceModel::Parakeet => self.settings.parakeet_status = Some(status),
                    LocalVoiceModel::Kokoro => self.settings.kokoro_status = Some(status),
                }
                ConsoleEffect::None
            }
            C::SetModels { engine, models } => {
                match engine {
                    ConsoleEngine::Claude => self.settings.claude_models = models,
                    ConsoleEngine::Agy => self.settings.agy_models = models,
                }
                ConsoleEffect::None
            }
            C::SetClaudeTestResult { ok, message } => {
                self.settings.claude_test = if ok {
                    ClaudeTestState::Ok(message)
                } else {
                    ClaudeTestState::Failed(message)
                };
                ConsoleEffect::None
            }
            C::SetDictation(d) => {
                self.dictation = d;
                ConsoleEffect::None
            }
            C::DictationResult(text) => {
                match &self.target {
                    ConsoleTarget::Goal(gid) => {
                        if let Some(d) = self
                            .goal
                            .as_mut()
                            .filter(|g| g.goal_id == *gid)
                            .and_then(|g| g.new_chat.as_mut())
                        {
                            append_prompt_piece(&mut d.text, &text);
                        }
                    }
                    ConsoleTarget::Session(sid) => {
                        if let Some(s) = self.session.as_mut().filter(|s| s.session_id == *sid) {
                            append_prompt_piece(&mut s.composer, &text);
                        }
                    }
                    _ => {
                        if let Some(d) = self.goal.as_mut().and_then(|g| g.new_chat.as_mut()) {
                            append_prompt_piece(&mut d.text, &text);
                        } else if let Some(s) = self.session.as_mut() {
                            append_prompt_piece(&mut s.composer, &text);
                        }
                    }
                }
                ConsoleEffect::None
            }
            C::InsertImageRef { target, reference } => {
                match target {
                    PasteTarget::Session(sid) => {
                        if let Some(s) = self.session.as_mut().filter(|s| s.session_id == sid) {
                            append_prompt_piece(&mut s.composer, &reference);
                        }
                    }
                    PasteTarget::GoalChat(gid) => {
                        if let Some(d) = self
                            .goal
                            .as_mut()
                            .filter(|g| g.goal_id == gid)
                            .and_then(|g| g.new_chat.as_mut())
                        {
                            append_prompt_piece(&mut d.text, &reference);
                        }
                    }
                }
                ConsoleEffect::None
            }
        }
    }
}

/// Matches the server's `INLINE_PROMPT_LIMIT` so large pastes offload client-side instead of
/// lagging the text box or hitting Axum's 2 MB JSON body limit.
pub const OFFLOAD_PASTE_CHARS: usize = 30_000;
pub const OFFLOAD_PASTE_BYTES: usize = 100_000;

/// Returns true when pasting `text` into a prompt buffer that already holds `current_chars`
/// should offload to `/api/attachments` rather than inserting inline.
pub fn should_offload_paste(current_chars: usize, text: &str) -> bool {
    let pasted_chars = text.chars().count();
    pasted_chars > OFFLOAD_PASTE_CHARS
        || text.len() > OFFLOAD_PASTE_BYTES
        || (pasted_chars > 1_000 && current_chars.saturating_add(pasted_chars) > OFFLOAD_PASTE_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_title_keeps_first_line_only() {
        assert_eq!(
            one_line_title("goal: fixes in relie\nYes — both have FP16"),
            "goal: fixes in relie"
        );
        assert_eq!(one_line_title("\n  \n  spaced   out\ttitle \n"), "spaced out title");
        assert_eq!(one_line_title("a\r\nb"), "a");
        assert_eq!(one_line_title("   "), "");
    }

    #[test]
    fn console_tab_ordering_shortcuts_and_parsing() {
        assert_eq!(ConsoleTab::ALL.len(), 14);
        assert_eq!(ConsoleTab::ALL[0], ConsoleTab::Projects);
        assert_eq!(ConsoleTab::ALL[9], ConsoleTab::Routines);
        assert_eq!(ConsoleTab::ALL[11], ConsoleTab::Notes);
        assert_eq!(ConsoleTab::ALL[13], ConsoleTab::CoreBrain);
        assert_eq!(ConsoleTab::parse("notepad"), Some(ConsoleTab::Notes));
        assert_eq!(ConsoleTab::Notes.group(), HubGroup::Work);

        assert_eq!(ConsoleTab::from_shortcut('1'), Some(ConsoleTab::Projects));
        assert_eq!(ConsoleTab::from_shortcut('9'), Some(ConsoleTab::Learn));
        assert_eq!(ConsoleTab::from_shortcut('0'), Some(ConsoleTab::Routines));
        assert_eq!(ConsoleTab::from_shortcut('x'), None);

        assert_eq!(ConsoleTab::Projects.shortcut_key(), Some('1'));
        assert_eq!(ConsoleTab::Routines.shortcut_key(), Some('0'));
        assert_eq!(ConsoleTab::Memories.shortcut_key(), None);

        assert_eq!(ConsoleTab::Projects.prev(), ConsoleTab::CoreBrain);
        assert_eq!(ConsoleTab::CoreBrain.next(), ConsoleTab::Projects);

        assert_eq!(ConsoleTab::parse("core-brain"), Some(ConsoleTab::CoreBrain));
        assert_eq!(ConsoleTab::parse("MCP"), Some(ConsoleTab::Mcps));
        assert_eq!(ConsoleTab::parse("unknown"), None);

        assert_eq!(ConsoleTab::Projects.group(), HubGroup::Work);
        assert_eq!(ConsoleTab::Plugins.group(), HubGroup::System);
        assert_eq!(ConsoleTab::Mcps.group(), HubGroup::System);
        assert_eq!(ConsoleTab::CoreBrain.group(), HubGroup::System);
        assert_eq!(ConsoleTab::Settings.group(), HubGroup::Settings);
    }

    #[test]
    fn console_sink_delivers_events_and_clones() {
        let (sink, rx) = ConsoleSink::channel();
        let cloned = sink.clone();
        assert!(!sink.is_closed());
        assert!(sink.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Hub(ConsoleTab::Jobs))));
        assert!(cloned.send(ConsoleEvent::RefreshProgramChecks));

        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::TargetChanged(ConsoleTarget::Hub(ConsoleTab::Jobs))
        );
        assert_eq!(rx.try_recv().unwrap(), ConsoleEvent::RefreshProgramChecks);

        drop(rx);
        assert!(sink.is_closed());
        assert!(!sink.emit(ConsoleEvent::Exited));
    }

    #[test]
    fn open_compact_is_quick_chat_until_full_open_or_hide() {
        let mut m = ConsoleModel::default();
        assert_eq!(m.apply(ConsoleCommand::OpenCompact(ConsoleTarget::Goal(58))), ConsoleEffect::Show);
        assert!(m.visible && m.compact);
        assert_eq!(m.target, ConsoleTarget::Goal(58));
        m.apply(ConsoleCommand::Hide);
        assert!(!m.visible && !m.compact);
        m.apply(ConsoleCommand::OpenCompact(ConsoleTarget::Session("s".into())));
        m.apply(ConsoleCommand::Open(ConsoleTarget::Session("s".into())));
        assert!(m.visible && !m.compact);
    }

    #[test]
    fn navigation_return_target_and_goal_jump() {
        let mut m = ConsoleModel::new(false);
        assert_eq!(m.target, ConsoleTarget::Hub(ConsoleTab::Projects));

        // Open a session from a hub -> remembers return_target.
        m.apply(ConsoleCommand::SetSessions(vec![SessionSummary {
            id: "sess-1".into(),
            title: "Build console".into(),
            engine: "claude".into(),
            status: "running".into(),
            goal_id: Some(58),
            ..Default::default()
        }]));
        m.apply(ConsoleCommand::SetGoals(vec![GoalSummary {
            id: 58,
            title: "Migrate drawer".into(),
            status: GoalStatus::Working,
            ..Default::default()
        }]));

        let eff = m.apply(ConsoleCommand::Open(ConsoleTarget::Session("sess-1".into())));
        assert_eq!(eff, ConsoleEffect::Show);
        assert!(m.visible);
        assert_eq!(m.header_title(), "Build console");
        assert_eq!(m.return_target, Some(ConsoleTarget::Hub(ConsoleTab::Projects)));

        // Pressing G inside a goal-linked session jumps to Goal #58.
        assert_eq!(m.jump_session_to_goal(), Some(58));
        assert_eq!(m.target, ConsoleTarget::Goal(58));
        assert_eq!(m.header_title(), "Goal #58: Migrate drawer");

        // Pressing Esc pops back to Projects hub, then next Esc reports false (close window).
        assert!(m.go_back());
        assert_eq!(m.target, ConsoleTarget::Hub(ConsoleTab::Projects));
        assert!(!m.go_back());
    }

    #[test]
    fn session_logs_queue_approvals_and_ring_bound() {
        let mut m = ConsoleModel::new(true);
        m.apply(ConsoleCommand::SetApprovals(vec![
            SessionApproval {
                id: "a1".into(),
                session_id: Some("s1".into()),
                summary: Some("Run cargo test".into()),
                ..Default::default()
            },
            SessionApproval {
                id: "a2".into(),
                session_id: Some("s2".into()),
                tool: Some("bash".into()),
                ..Default::default()
            },
        ]));
        m.apply(ConsoleCommand::Navigate(ConsoleTarget::Session("s1".into())));
        assert_eq!(m.session.as_ref().unwrap().approvals.len(), 1);
        assert_eq!(m.session.as_ref().unwrap().approvals[0].label(), "Run cargo test");

        for i in 0..(MAX_SESSION_LOGS + 25) {
            m.apply(ConsoleCommand::AppendSessionLog {
                session_id: "s1".into(),
                text: format!("line-{i}"),
            });
        }
        let detail = m.session.as_ref().unwrap();
        assert_eq!(detail.logs.len(), MAX_SESSION_LOGS);
        assert_eq!(detail.logs.first().map(String::as_str), Some("line-25"));
        assert_eq!(detail.logs.last().map(String::as_str), Some("line-224"));

        m.apply(ConsoleCommand::SetSessionQueue {
            session_id: "s1".into(),
            queue: vec!["follow-up".into()],
        });
        assert_eq!(m.session.as_ref().unwrap().queue, vec!["follow-up"]);
    }

    #[test]
    fn hubs_settings_and_filters_update_cleanly() {
        let mut m = ConsoleModel::new(true);
        m.apply(ConsoleCommand::SetProjects {
            projects: vec!["Engineering".into(), "Personal".into()],
            archived: vec!["OldProj".into()],
            meta: vec![ProjectMetaRow {
                name: "OldProj".into(),
                category: "Personal".into(),
                archived: true,
                tools: vec![],
            }],
            items: vec![],
            contexts: HashMap::new(),
        });
        assert_eq!(m.hub_count(ConsoleTab::Projects), Some(2));
        assert_eq!(m.work.projects.visible_names(), vec!["Engineering", "Personal"]);
        m.work.projects.filter = ProjectFilter::Archived;
        assert_eq!(m.work.projects.visible_names(), vec!["OldProj"]);

        m.apply(ConsoleCommand::SetMemories(vec![
            MemoryRow {
                id: "1".into(),
                key: "editor".into(),
                content: "Prefer GPUI native views".into(),
                kind: "preference".into(),
                project: Some("Engineering".into()),
                ..Default::default()
            },
            MemoryRow {
                id: "2".into(),
                key: "timezone".into(),
                content: "America/Bogota".into(),
                kind: "fact".into(),
                project: None,
                ..Default::default()
            },
        ]));
        assert_eq!(m.hub_count(ConsoleTab::Memories), Some(2));
        m.work.memories.project_filter = Some("engineering".into());
        assert_eq!(m.work.memories.visible().len(), 1);
        m.work.memories.project_filter = Some(String::new());
        assert_eq!(m.work.memories.visible()[0].key, "timezone");

        m.apply(ConsoleCommand::SetSettings {
            values: SettingsValues {
                engine: ConsoleEngine::Agy,
                work_min: 45,
                ..Default::default()
            },
            first_run: false,
            workspace: "C:/ws".into(),
            next_workspace: None,
        });
        assert_eq!(m.settings.values.engine, ConsoleEngine::Agy);
        assert_eq!(m.settings.values.work_min, 45);
        assert_eq!(m.settings.workspace, "C:/ws");
    }

    #[test]
    fn tab_stepping_and_shortcuts_only_apply_on_hub_target() {
        let mut m = ConsoleModel::new(true);
        assert_eq!(m.step_tab(1), Some(ConsoleTab::Jobs));
        assert_eq!(m.select_shortcut('5'), Some(ConsoleTab::Mcps));

        m.navigate(ConsoleTarget::Session("s1".into()));
        assert_eq!(m.step_tab(1), None);
        assert_eq!(m.select_shortcut('1'), None);
    }

    #[test]
    fn serde_round_trip_for_wire_types() {
        let raw = r#"{"id":"a1","session":"sess-9","tool":"bash","summary":"ls"}"#;
        let appr: SessionApproval = serde_json::from_str(raw).unwrap();
        assert_eq!(appr.session_id.as_deref(), Some("sess-9"));
        assert_eq!(appr.label(), "ls");

        let goal_json = r#"{"id":58,"title":"Remove drawer","status":"waiting","kind":"goal","autopilot":true}"#;
        let goal: GoalSummary = serde_json::from_str(goal_json).unwrap();
        assert_eq!(goal.status, GoalStatus::Waiting);
        assert!(goal.status.needs_attention());
        assert!(!goal.status.is_closed());
        assert!(goal.autopilot);
    }

    #[test]
    fn goal_dropdown_dictation_and_image_paste_update_active_inputs() {
        let mut m = ConsoleModel::new(true);
        m.navigate(ConsoleTarget::Goal(58));
        assert!(m.apply_goal_ui(GoalUiAction::OpenChatDraft {
            engine: ConsoleEngine::Agy,
        }));
        assert!(m.apply_goal_ui(GoalUiAction::ToggleModelDropdown(0)));
        assert_eq!(m.goal.as_ref().unwrap().open_model_dropdown, Some(0));
        assert!(m.apply_goal_ui(GoalUiAction::SetChatModel("gemini-4-hydrogen-high".into())));
        assert_eq!(m.goal.as_ref().unwrap().open_model_dropdown, None);
        assert_eq!(
            m.goal.as_ref().unwrap().new_chat.as_ref().unwrap().model,
            "gemini-4-hydrogen-high"
        );

        m.apply(ConsoleCommand::SetDictation(ConsoleDictation::Recording));
        assert_eq!(m.dictation, ConsoleDictation::Recording);
        m.apply(ConsoleCommand::DictationResult("build the ui".into()));
        m.apply(ConsoleCommand::InsertImageRef {
            target: PasteTarget::GoalChat(58),
            reference: "[image: downloads/attachments/a.png]".into(),
        });
        assert_eq!(
            m.goal.as_ref().unwrap().new_chat.as_ref().unwrap().text.as_str(),
            "build the ui [image: downloads/attachments/a.png] "
        );

        m.navigate(ConsoleTarget::Session("s1".into()));
        m.apply(ConsoleCommand::DictationResult("check logs".into()));
        m.apply(ConsoleCommand::InsertImageRef {
            target: PasteTarget::Session("s1".into()),
            reference: "[image: downloads/attachments/b.png]".into(),
        });
        assert_eq!(
            m.session.as_ref().unwrap().composer.as_str(),
            "check logs [image: downloads/attachments/b.png] "
        );
    }

    #[test]
    fn should_offload_paste_triggers_above_limits() {
        assert!(!should_offload_paste(0, "short paste"));
        assert!(!should_offload_paste(0, &"a".repeat(OFFLOAD_PASTE_CHARS)));
        assert!(should_offload_paste(0, &"a".repeat(OFFLOAD_PASTE_CHARS + 1)));
        assert!(should_offload_paste(29_500, &"a".repeat(1_001)));
        assert!(!should_offload_paste(29_500, &"a".repeat(400)));
    }

    #[test]
    fn session_activity_caps_bullets_and_toggles_raw_logs() {
        let mut m = ConsoleModel::new(true);
        m.navigate(ConsoleTarget::Session("s1".into()));
        m.apply(ConsoleCommand::SetSessionActivity {
            session_id: "s1".into(),
            bullets: vec![
                "Now: Running cargo test".into(),
                "Changes (1 file): acp.rs".into(),
                "Check (running): cargo test".into(),
                "Extra bullet should be dropped".into(),
            ],
            files_changed: vec!["acp.rs".into()],
            active_step: Some("Running cargo test".into()),
            logs: vec!["✎ Edit acp.rs".into(), "⚡ Run cargo test".into()],
            reset: false,
        });
        let detail = m.session.as_ref().unwrap();
        assert_eq!(detail.activity_bullets.len(), 3);
        assert_eq!(detail.files_changed, vec!["acp.rs"]);
        assert_eq!(detail.active_step.as_deref(), Some("Running cargo test"));
        assert_eq!(detail.logs.len(), 2);
        assert!(!detail.logs_expanded);

        assert!(m.apply_session_ui(SessionUiAction::ToggleLogs));
        assert!(m.session.as_ref().unwrap().logs_expanded);
    }

    #[test]
    fn stale_session_detail_keeps_pending_prompt_until_follow_up_turn_starts() {
        let mut m = ConsoleModel::new(true);
        m.navigate(ConsoleTarget::Session("s1".into()));
        let idle = SessionSummary {
            id: "s1".into(),
            status: "idle".into(),
            ..Default::default()
        };
        let initial_turns = vec![
            SessionTurn {
                id: 1,
                role: TurnRole::User,
                text: "first".into(),
                created_at: String::new(),
            },
            SessionTurn {
                id: 2,
                role: TurnRole::Agent,
                text: "done".into(),
                created_at: String::new(),
            },
        ];
        m.apply(ConsoleCommand::SetSessionDetail {
            session_id: "s1".into(),
            session: Some(idle.clone()),
            turns: initial_turns.clone(),
        });

        // Optimistic state set when replying to a completed session.
        m.session.as_mut().unwrap().pending_prompt = Some("follow up".into());

        // A stale detail refresh while POST /messages is still starting must not wipe pending_prompt.
        m.apply(ConsoleCommand::SetSessionDetail {
            session_id: "s1".into(),
            session: Some(idle),
            turns: initial_turns.clone(),
        });
        assert_eq!(
            m.session.as_ref().unwrap().pending_prompt.as_deref(),
            Some("follow up")
        );

        // Once the server marks the session running and records the new turn, pending_prompt clears.
        let mut next_turns = initial_turns;
        next_turns.push(SessionTurn {
            id: 3,
            role: TurnRole::User,
            text: "follow up".into(),
            created_at: String::new(),
        });
        m.apply(ConsoleCommand::SetSessionDetail {
            session_id: "s1".into(),
            session: Some(SessionSummary {
                id: "s1".into(),
                status: "running".into(),
                ..Default::default()
            }),
            turns: next_turns,
        });
        assert_eq!(m.session.as_ref().unwrap().pending_prompt, None);
        assert!(m.session.as_ref().unwrap().is_running());
    }

    #[test]
    fn settings_values_omits_unset_optional_strings() {
        let v = serde_json::to_value(SettingsValues::default()).unwrap();
        let obj = v.as_object().unwrap();
        for key in ["sttVariant", "ttsVariant", "talkingEngine", "talkingModel"] {
            assert!(!obj.contains_key(key), "unset {key} must be omitted, not serialized as null");
        }
    }

    #[test]
    fn go_back_resyncs_stale_goal_detail_and_accepts_goal_detail_updates() {
        let mut m = ConsoleModel::new(true);
        m.navigate(ConsoleTarget::Goal(61));
        m.navigate(ConsoleTarget::Session("s1".into()));
        // Navigating to a different goal leaves return_target = Goal(61) while self.goal = Goal(62).
        m.navigate(ConsoleTarget::Goal(62));
        assert_eq!(m.goal.as_ref().unwrap().goal_id, 62);

        assert!(m.go_back());
        assert_eq!(m.target, ConsoleTarget::Goal(61));
        assert_eq!(m.goal.as_ref().unwrap().goal_id, 61);

        // If goal detail still drifts, SetGoalDetail for the active target replaces it cleanly.
        m.goal = Some(GoalDetailState::for_goal(99, None));
        m.apply(ConsoleCommand::SetGoalDetail {
            goal_id: 61,
            goal: None,
            proposals: vec![],
            events: vec![],
            parked: vec![],
            sessions: vec![],
            batches: vec![],
        });
        assert_eq!(m.goal.as_ref().unwrap().goal_id, 61);
        assert!(!m.goal.as_ref().unwrap().loading);
    }

    #[test]
    fn plugin_row_deserializes_map_fields_with_camel_case_and_defaults() {
        let with_map: PluginRow = serde_json::from_str(
            r#"{"name":"codemap","mapPath":"maps/codemap.md","mapStale":true}"#,
        )
        .unwrap();
        assert_eq!(with_map.name, "codemap");
        assert_eq!(with_map.map_path.as_deref(), Some("maps/codemap.md"));
        assert!(with_map.map_stale);

        let without_map: PluginRow = serde_json::from_str(r#"{"name":"brief"}"#).unwrap();
        assert_eq!(without_map.map_path, None);
        assert!(!without_map.map_stale);
    }
}
