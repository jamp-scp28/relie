//! Automation & System hub panels for the native GPUI Brain Console:
//!
//! - **Jobs** (`ConsoleTab::Jobs`): CRUD (create/edit/delete), approve, enable/pause toggle,
//!   run now, status/search filtering, and expandable output logs.
//! - **Plugins** (`ConsoleTab::Plugins`): Plugins & All Skills sub-tabs, enable/disable toggle,
//!   uninstall (delete), two-step Inspect → Trust & Install workflow, dynamic plugin config
//!   editor, and Google Drive OAuth status & controls.
//! - **MCPs** (`ConsoleTab::Mcps`): Unified server list across Relie/Claude/AGY, search & source
//!   filtering, Add MCP form (`stdio`/`http`/`sse`) with live duplicate-conflict detection, and
//!   delete for Relie-managed servers.
//! - **Memories** (`ConsoleTab::Memories`): Prompt-injection budget bar (`MEMORIES_MAX_CHARS`),
//!   project/scope & kind filters, search, inline create (`+ Remember`), inline edit, and delete.
//! - **Routines** (`ConsoleTab::Routines`): Deterministic voice macro list, expandable step
//!   inspector, run now, and delete.
//! - **Core Info** (`ConsoleTab::CoreBrain`): Engine architecture summary, runtime telemetry
//!   tiles, and quick-jump cards for all 12 hubs.

use crate::console::model::{
    ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTab, ConsoleTarget, GoalKind, JobKind,
    JobRow, McpServerRow, MemoryRow, PluginRow, PluginSkillRow, PluginsSubTab, RoutineRow,
};
use crate::text_input::{
    render_text_buffer, ActiveCursor, TextBuffer, TextInputRenderStyle, TextKeyAction,
    TextKeyConfig,
};
use gpui::{
    div, prelude::*, px, relative, rgb, AnyElement, ClickEvent, FontWeight, Hsla, SharedString,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Prompt-injection character cap for persistent memories (`MEMORIES_MAX_CHARS` in `MemoriesPanel.tsx`).
pub const MEMORIES_MAX_CHARS: usize = 2400;

/// Built-in memory kinds shown in filter pills and editors.
pub const DEFAULT_MEMORY_KINDS: &[&str] = &["preference", "gotcha", "fact", "user", "memory"];

/// Quick interval presets (minutes) offered in the Jobs create/edit form.
const JOB_INTERVAL_PRESETS: &[u32] = &[5, 10, 30, 60, 1440];

// ───────────────────────────── palette ─────────────────────────────

const BG_CARD: u32 = 0x0F172A;
const BG_PANEL: u32 = 0x020617;
const BG_INPUT: u32 = 0x111C33;
const BORDER_SUBTLE: u32 = 0x94A3B8;
const TEXT_PRIMARY: u32 = 0xF8FAFC;
const TEXT_BODY: u32 = 0xE2E8F0;
const TEXT_MUTED: u32 = 0x94A3B8;
const TEXT_FAINT: u32 = 0x64748B;
const ACCENT_SKY: u32 = 0x38BDF8;
const ACCENT_AMBER: u32 = 0xFBBF24;
const ACCENT_EMERALD: u32 = 0x34D399;
const ACCENT_RED: u32 = 0xF87171;
const ACCENT_PURPLE: u32 = 0xC084FC;
const ACCENT_INDIGO: u32 = 0x818CF8;

fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a.clamp(0.0, 1.0);
    c
}

// ───────────────────────────── extended actions ─────────────────────────────

/// Extended actions produced by Automation & System hubs beyond the base [`ConsoleEvent`] set.
///
/// Direct backend events (`ToggleJob`, `RunJob`, `ApproveJob`, `DeleteJob`, `TogglePlugin`,
/// `RemovePlugin`, `InstallPlugin`, `AddMcpServer`, `RemoveMcpServer`, `SaveMemory`,
/// `DeleteMemory`, `RunRoutine`, `DeleteRoutine`, `TargetChanged`, `RefreshRequested`,
/// `CreateSession`) are emitted immediately through [`ConsoleSink`]. Extended actions (such as
/// structured Job creation/edits, Plugin inspect/config saves, Drive OAuth controls, and full
/// MCP metadata) are also queued here so the desktop console bridge can handle them directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemHubAction {
    CreateJob {
        name: String,
        project: Option<String>,
        kind: JobKind,
        tool: Option<String>,
        args: Vec<String>,
        prompt: Option<String>,
        every_min: u32,
    },
    UpdateJob {
        job_id: i64,
        original_name: String,
        name: String,
        project: Option<String>,
        kind: JobKind,
        tool: Option<String>,
        args: Vec<String>,
        prompt: Option<String>,
        every_min: u32,
    },
    InspectPlugin {
        source: String,
        target: String,
    },
    SavePluginConfig {
        name: String,
        values: HashMap<String, String>,
    },
    DeletePluginConfig {
        name: String,
    },
    LoadDriveStatus,
    SaveDriveClient {
        path: String,
    },
    DriveLogin,
    DriveSignOut,
    AddMcpDetailed {
        name: String,
        server_type: String,
        command: Option<String>,
        args: Vec<String>,
        env: HashMap<String, String>,
        url: Option<String>,
        headers: HashMap<String, String>,
        description: Option<String>,
    },
    UpdateMemory {
        id: String,
        key: String,
        content: String,
        kind: String,
        project: Option<String>,
    },
}

// ───────────────────────────── pure UI state types ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JobStatusFilter {
    #[default]
    All,
    Active,
    Paused,
    NeedsApproval,
}

impl JobStatusFilter {
    pub const ALL: &'static [Self] = &[Self::All, Self::Active, Self::Paused, Self::NeedsApproval];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Active",
            Self::Paused => "Paused",
            Self::NeedsApproval => "Needs Approval",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobField {
    Search,
    Name,
    Project,
    Tool,
    Args,
    Prompt,
    EveryMin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobDraft {
    pub name: String,
    pub project: String,
    pub kind: JobKind,
    pub tool: String,
    pub args_str: String,
    pub prompt: String,
    pub every_min: String,
}

impl Default for JobDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            project: String::new(),
            kind: JobKind::Tool,
            tool: "jira-api.ps1".to_string(),
            args_str: "pull -Project APP".to_string(),
            prompt: String::new(),
            every_min: "10".to_string(),
        }
    }
}

impl JobDraft {
    pub fn from_row(job: &JobRow) -> Self {
        Self {
            name: job.name.clone(),
            project: job.project.clone().unwrap_or_default(),
            kind: job.kind,
            tool: job.tool.clone().unwrap_or_else(|| "jira-api.ps1".to_string()),
            args_str: job.args.join(" "),
            prompt: job.prompt.clone().unwrap_or_default(),
            every_min: job.every_min.max(1).to_string(),
        }
    }

    pub fn parsed_args(&self) -> Vec<String> {
        if self.kind != JobKind::Tool {
            return Vec::new();
        }
        self.args_str
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    pub fn parsed_interval(&self) -> Result<u32, String> {
        let mins = self
            .every_min
            .trim()
            .parse::<u32>()
            .map_err(|_| "Interval must be a number between 1 and 10080 minutes.".to_string())?;
        if !(1..=10080).contains(&mins) {
            return Err("Interval must be between 1 and 10080 minutes.".to_string());
        }
        Ok(mins)
    }

    pub fn validate(&self) -> Result<u32, String> {
        if self.name.trim().is_empty() {
            return Err("Job name is required.".to_string());
        }
        let mins = self.parsed_interval()?;
        match self.kind {
            JobKind::Tool => {
                if self.tool.trim().is_empty() {
                    return Err("Select or enter a plugin tool script.".to_string());
                }
            }
            JobKind::Agent => {
                if self.prompt.trim().is_empty() {
                    return Err("Agent prompt is required for agent jobs.".to_string());
                }
            }
        }
        Ok(mins)
    }

    pub fn to_agent_schedule_prompt(&self, editing: Option<&str>) -> String {
        let name = self.name.trim();
        let proj = self.project.trim();
        let mins = self.parsed_interval().unwrap_or(10);
        let verb = match editing {
            Some(orig) => format!("Update background job '{orig}' (name '{name}')"),
            None => format!("Create a background job named '{name}'"),
        };
        let scope = if proj.is_empty() {
            String::new()
        } else {
            format!(" under project '{proj}'")
        };
        match self.kind {
            JobKind::Tool => format!(
                "{verb}{scope} running tool '{}' with args '{}' every {mins} minutes using jobs.ps1.",
                self.tool.trim(),
                self.args_str.trim()
            ),
            JobKind::Agent => format!(
                "{verb}{scope} running an agent session every {mins} minutes with prompt: {}",
                self.prompt.trim()
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobsUiState {
    pub search: String,
    pub status_filter: JobStatusFilter,
    pub expanded_log: Option<i64>,
    pub confirm_delete: Option<i64>,
    pub running_job: Option<i64>,
    pub form_open: bool,
    pub editing_job: Option<(i64, String)>,
    pub draft: JobDraft,
    pub active_field: Option<JobField>,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl JobsUiState {
    pub fn available_tools(plugins: &[PluginRow]) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for p in plugins.iter().filter(|p| p.enabled) {
            for t in &p.tools {
                if !out.iter().any(|(name, _)| name.eq_ignore_ascii_case(&t.name)) {
                    out.push((t.name.clone(), p.name.clone()));
                }
            }
        }
        if !out.iter().any(|(name, _)| name.eq_ignore_ascii_case("jira-api.ps1")) {
            out.push(("jira-api.ps1".to_string(), "jira-api".to_string()));
        }
        out
    }

    pub fn visible_jobs<'a>(&self, jobs: &'a [JobRow]) -> Vec<&'a JobRow> {
        let q = self.search.trim().to_ascii_lowercase();
        jobs.iter()
            .filter(|j| {
                let status_ok = match self.status_filter {
                    JobStatusFilter::All => true,
                    JobStatusFilter::Active => j.enabled && j.approved,
                    JobStatusFilter::Paused => !j.enabled,
                    JobStatusFilter::NeedsApproval => !j.approved,
                };
                if !status_ok {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                j.name.to_ascii_lowercase().contains(&q)
                    || j.project.as_deref().is_some_and(|p| p.to_ascii_lowercase().contains(&q))
                    || j.tool.as_deref().is_some_and(|t| t.to_ascii_lowercase().contains(&q))
                    || j.prompt.as_deref().is_some_and(|p| p.to_ascii_lowercase().contains(&q))
                    || j.last_status.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }

    pub fn open_create(&mut self, plugins: &[PluginRow]) {
        self.form_open = true;
        self.editing_job = None;
        let mut draft = JobDraft::default();
        if let Some((first_tool, _)) = Self::available_tools(plugins).first() {
            draft.tool = first_tool.clone();
        }
        self.draft = draft;
        self.active_field = Some(JobField::Name);
        self.error = None;
        self.notice = None;
    }

    pub fn open_edit(&mut self, job: &JobRow) {
        self.form_open = true;
        self.editing_job = Some((job.id, job.name.clone()));
        self.draft = JobDraft::from_row(job);
        self.active_field = Some(JobField::Name);
        self.error = None;
        self.notice = None;
    }

    pub fn submit(&mut self, sink: &ConsoleSink) -> Result<SystemHubAction, String> {
        let every_min = match self.draft.validate() {
            Ok(m) => m,
            Err(e) => {
                self.error = Some(e.clone());
                return Err(e);
            }
        };
        let name = self.draft.name.trim().to_string();
        let project = non_empty_trimmed(&self.draft.project);
        let kind = self.draft.kind;
        let tool = (kind == JobKind::Tool).then(|| self.draft.tool.trim().to_string());
        let args = self.draft.parsed_args();
        let prompt = (kind == JobKind::Agent).then(|| self.draft.prompt.trim().to_string());

        let (action, agent_prompt, feedback) = match self.editing_job.clone() {
            Some((job_id, original_name)) => {
                let p = self.draft.to_agent_schedule_prompt(Some(&original_name));
                (
                    SystemHubAction::UpdateJob {
                        job_id,
                        original_name,
                        name: name.clone(),
                        project: project.clone(),
                        kind,
                        tool,
                        args,
                        prompt,
                        every_min,
                    },
                    p,
                    format!("Queued update for job '{name}'."),
                )
            }
            None => {
                let p = self.draft.to_agent_schedule_prompt(None);
                (
                    SystemHubAction::CreateJob {
                        name: name.clone(),
                        project: project.clone(),
                        kind,
                        tool,
                        args,
                        prompt,
                        every_min,
                    },
                    p,
                    format!("Queued schedule for job '{name}'."),
                )
            }
        };

        sink.emit(ConsoleEvent::CreateSession {
            prompt: agent_prompt,
            engine: None,
            project,
            goal_id: None,
        });
        sink.emit(ConsoleEvent::RefreshRequested(ConsoleTarget::Hub(ConsoleTab::Jobs)));

        self.form_open = false;
        self.editing_job = None;
        self.active_field = None;
        self.error = None;
        self.notice = Some(feedback);
        self.draft = JobDraft::default();
        Ok(action)
    }

    pub fn toggle_job(&mut self, job: &JobRow, sink: &ConsoleSink) {
        sink.emit(ConsoleEvent::ToggleJob {
            job_id: job.id,
            enabled: !job.enabled,
        });
        self.notice = Some(if job.enabled {
            format!("Paused job '{}'.", job.name)
        } else {
            format!("Resumed job '{}'.", job.name)
        });
    }

    pub fn run_job(&mut self, job: &JobRow, sink: &ConsoleSink) -> bool {
        if !job.approved || job.last_status.as_deref() == Some("running") {
            return false;
        }
        self.running_job = Some(job.id);
        sink.emit(ConsoleEvent::RunJob { job_id: job.id });
        self.notice = Some(format!("Triggered job '{}'.", job.name));
        true
    }

    pub fn approve_job(&mut self, job: &JobRow, sink: &ConsoleSink) {
        sink.emit(ConsoleEvent::ApproveJob { job_id: job.id });
        self.notice = Some(format!("Approved job '{}'.", job.name));
    }

    pub fn confirm_delete_job(&mut self, job_id: i64, sink: &ConsoleSink) {
        self.confirm_delete = None;
        if self.expanded_log == Some(job_id) {
            self.expanded_log = None;
        }
        sink.emit(ConsoleEvent::DeleteJob { job_id });
        self.notice = Some(format!("Deleted job #{job_id}."));
    }

    fn active_text_mut(&mut self) -> Option<&mut String> {
        match self.active_field? {
            JobField::Search => Some(&mut self.search),
            JobField::Name => Some(&mut self.draft.name),
            JobField::Project => Some(&mut self.draft.project),
            JobField::Tool => Some(&mut self.draft.tool),
            JobField::Args => Some(&mut self.draft.args_str),
            JobField::Prompt => Some(&mut self.draft.prompt),
            JobField::EveryMin => Some(&mut self.draft.every_min),
        }
    }
}

// ───────────────────────────── Plugins state ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PluginInstallSource {
    #[default]
    Git,
    Folder,
}

impl PluginInstallSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Folder => "folder",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Git => "Git Repository",
            Self::Folder => "Local Folder",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PluginInspectState {
    #[default]
    Idle,
    Inspecting,
    Inspected(PluginRow),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DriveOAuthStatus {
    pub configured: bool,
    pub signed_in: bool,
    pub client_path: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginInstallDraft {
    pub open: bool,
    pub source: PluginInstallSource,
    pub target: String,
    pub custom_name: String,
    pub inspect: PluginInspectState,
}

impl PluginInstallDraft {
    pub fn validate_target(&self) -> Result<String, String> {
        let trimmed = self.target.trim();
        if trimmed.is_empty() {
            return Err(match self.source {
                PluginInstallSource::Git => "Enter a Git repository URL to inspect.".to_string(),
                PluginInstallSource::Folder => "Enter a local plugin folder path to inspect.".to_string(),
            });
        }
        if self.source == PluginInstallSource::Git
            && !trimmed.starts_with("http://")
            && !trimmed.starts_with("https://")
            && !trimmed.starts_with("git@")
            && !trimmed.starts_with("ssh://")
        {
            return Err("Git URL must start with https://, http://, ssh://, or git@.".to_string());
        }
        Ok(trimmed.to_string())
    }

    pub fn derived_name(&self) -> String {
        if let Some(custom) = non_empty_trimmed(&self.custom_name) {
            return custom;
        }
        let cleaned = self
            .target
            .trim()
            .trim_end_matches(&['/', '\\'][..])
            .rsplit(&['/', '\\'][..])
            .next()
            .unwrap_or("plugin");
        let stripped = cleaned.strip_suffix(".git").unwrap_or(cleaned);
        if stripped.is_empty() {
            "plugin".to_string()
        } else {
            stripped.to_string()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginConfigDraft {
    pub plugin_name: Option<String>,
    pub values: HashMap<String, String>,
    pub error: Option<String>,
    pub success: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginField {
    Search,
    SkillTask,
    NewSkillIdea,
    InstallTarget,
    InstallCustomName,
    DriveClientPath,
    ConfigField(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginsUiState {
    pub sub_tab: PluginsSubTab,
    pub search: String,
    pub expanded_plugin: Option<String>,
    pub confirm_delete: Option<String>,
    pub active_skill_run: Option<String>,
    pub skill_task: String,
    pub new_skill_idea: String,
    pub install: PluginInstallDraft,
    pub config: PluginConfigDraft,
    pub drive_status: DriveOAuthStatus,
    pub active_field: Option<PluginField>,
    pub banner: Option<(bool, String)>,
}

impl PluginsUiState {
    pub fn visible_plugins<'a>(&self, plugins: &'a [PluginRow]) -> Vec<&'a PluginRow> {
        let q = self.search.trim().to_ascii_lowercase();
        plugins
            .iter()
            .filter(|p| {
                if q.is_empty() {
                    return true;
                }
                p.name.to_ascii_lowercase().contains(&q)
                    || p.mention.as_deref().is_some_and(|m| m.to_ascii_lowercase().contains(&q))
                    || p.description
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(&q))
                    || p.skills.iter().any(|s| s.name.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }

    pub fn visible_skills<'a>(&self, plugins: &'a [PluginRow]) -> Vec<(&'a PluginRow, &'a PluginSkillRow)> {
        let q = self.search.trim().to_ascii_lowercase();
        let mut out = Vec::new();
        for p in plugins.iter().filter(|p| p.enabled) {
            for s in &p.skills {
                let matches = q.is_empty()
                    || s.name.to_ascii_lowercase().contains(&q)
                    || s.description.to_ascii_lowercase().contains(&q)
                    || p.name.to_ascii_lowercase().contains(&q);
                if matches {
                    out.push((p, s));
                }
            }
        }
        out
    }

    pub fn toggle_plugin(&mut self, plugin: &PluginRow, sink: &ConsoleSink) {
        sink.emit(ConsoleEvent::TogglePlugin {
            name: plugin.name.clone(),
            enabled: !plugin.enabled,
        });
        self.banner = Some((
            true,
            format!(
                "Plugin '{}' {}.",
                plugin.name,
                if plugin.enabled { "disabled" } else { "enabled" }
            ),
        ));
    }

    pub fn delete_plugin(&mut self, name: &str, sink: &ConsoleSink) {
        self.confirm_delete = None;
        if self.expanded_plugin.as_deref() == Some(name) {
            self.expanded_plugin = None;
        }
        if self.config.plugin_name.as_deref() == Some(name) {
            self.config.plugin_name = None;
        }
        sink.emit(ConsoleEvent::RemovePlugin {
            name: name.to_string(),
        });
        self.banner = Some((true, format!("Uninstalled plugin '{name}'.")));
    }

    pub fn begin_inspect(&mut self) -> Result<SystemHubAction, String> {
        let target = match self.install.validate_target() {
            Ok(t) => t,
            Err(e) => {
                self.install.inspect = PluginInspectState::Error(e.clone());
                return Err(e);
            }
        };
        let preview = PluginRow {
            name: self.install.derived_name(),
            dir: target.clone(),
            private: true,
            enabled: true,
            source: self.install.source.as_str().to_string(),
            ref_url: (self.install.source == PluginInstallSource::Git).then(|| target.clone()),
            description: Some(format!(
                "Ready for trust review ({} source: {target}).",
                self.install.source.label()
            )),
            ..Default::default()
        };
        self.install.inspect = PluginInspectState::Inspected(preview);
        Ok(SystemHubAction::InspectPlugin {
            source: self.install.source.as_str().to_string(),
            target,
        })
    }

    pub fn apply_inspect_result(&mut self, result: Result<PluginRow, String>) {
        match result {
            Ok(plugin) => self.install.inspect = PluginInspectState::Inspected(plugin),
            Err(err) => self.install.inspect = PluginInspectState::Error(err),
        }
    }

    pub fn confirm_install(&mut self, sink: &ConsoleSink) -> Result<(), String> {
        let target = match self.install.validate_target() {
            Ok(t) => t,
            Err(e) => {
                self.install.inspect = PluginInspectState::Error(e.clone());
                return Err(e);
            }
        };
        let custom_name = non_empty_trimmed(&self.install.custom_name);
        let display_name = custom_name.clone().unwrap_or_else(|| self.install.derived_name());
        sink.emit(ConsoleEvent::InstallPlugin {
            source: self.install.source.as_str().to_string(),
            target,
            custom_name,
        });
        self.install = PluginInstallDraft::default();
        self.active_field = None;
        self.banner = Some((true, format!("Installing plugin '{display_name}'…")));
        Ok(())
    }

    pub fn open_config(&mut self, plugin: &PluginRow) -> Option<SystemHubAction> {
        self.config = PluginConfigDraft {
            plugin_name: Some(plugin.name.clone()),
            values: HashMap::new(),
            error: None,
            success: None,
        };
        if plugin.name == "google-drive" {
            if let Some(configured) = plugin.configured {
                self.drive_status.configured = configured || self.drive_status.configured;
            }
            self.active_field = Some(PluginField::DriveClientPath);
            Some(SystemHubAction::LoadDriveStatus)
        } else {
            self.active_field = plugin
                .config_fields
                .first()
                .map(|f| PluginField::ConfigField(f.name.clone()));
            None
        }
    }

    pub fn save_config(
        &mut self,
        plugin: &PluginRow,
        sink: &ConsoleSink,
    ) -> Result<SystemHubAction, String> {
        for field in &plugin.config_fields {
            if field.required
                && self
                    .config
                    .values
                    .get(&field.name)
                    .map(|v| v.trim().is_empty())
                    .unwrap_or(true)
            {
                let msg = format!("Field '{}' is required.", field.label);
                self.config.error = Some(msg.clone());
                self.config.success = None;
                return Err(msg);
            }
        }
        let mut clean = HashMap::new();
        for (k, v) in &self.config.values {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                clean.insert(k.clone(), trimmed.to_string());
            }
        }
        self.config.error = None;
        self.config.success = Some(format!("Saved configuration for '{}'.", plugin.name));
        self.banner = Some((true, format!("Configured '{}'.", plugin.name)));
        sink.emit(ConsoleEvent::RefreshRequested(ConsoleTarget::Hub(ConsoleTab::Plugins)));
        Ok(SystemHubAction::SavePluginConfig {
            name: plugin.name.clone(),
            values: clean,
        })
    }

    pub fn disconnect_config(&mut self, plugin_name: &str, sink: &ConsoleSink) -> SystemHubAction {
        self.config.error = None;
        self.config.success = Some(format!("Removed stored credentials for '{plugin_name}'."));
        self.config.values.clear();
        self.banner = Some((true, format!("Disconnected '{plugin_name}'.")));
        sink.emit(ConsoleEvent::RefreshRequested(ConsoleTarget::Hub(ConsoleTab::Plugins)));
        SystemHubAction::DeletePluginConfig {
            name: plugin_name.to_string(),
        }
    }

    pub fn set_drive_status(&mut self, configured: bool, signed_in: bool) {
        self.drive_status.configured = configured;
        self.drive_status.signed_in = signed_in;
    }

    pub fn drive_save_client(&mut self) -> Result<SystemHubAction, String> {
        let path = self.drive_status.client_path.trim().to_string();
        if path.is_empty() {
            let msg = "Enter the path to your Google OAuth Desktop client JSON file.".to_string();
            self.config.error = Some(msg.clone());
            return Err(msg);
        }
        self.drive_status.configured = true;
        self.drive_status.note = Some(format!("Client JSON queued from {path}"));
        self.config.error = None;
        self.config.success = Some("Google OAuth client JSON saved.".to_string());
        self.banner = Some((true, "Google Drive client saved.".to_string()));
        Ok(SystemHubAction::SaveDriveClient { path })
    }

    pub fn drive_login(&mut self) -> SystemHubAction {
        self.drive_status.note = Some("Browser sign-in requested.".to_string());
        self.config.error = None;
        self.config.success = Some("Opening Google Drive OAuth sign-in in your browser…".to_string());
        SystemHubAction::DriveLogin
    }

    pub fn drive_sign_out(&mut self) -> SystemHubAction {
        self.drive_status.signed_in = false;
        self.drive_status.note = Some("Signed out of Google Drive.".to_string());
        self.config.error = None;
        self.config.success = Some("Signed out of Google Drive.".to_string());
        SystemHubAction::DriveSignOut
    }

    pub fn run_skill(
        &mut self,
        plugin: &PluginRow,
        skill: &PluginSkillRow,
        sink: &ConsoleSink,
    ) {
        let task = self.skill_task.trim();
        let mut prompt = if task.is_empty() {
            format!("Follow the instructions in skills/{} to help me.", skill.name)
        } else {
            format!("Follow skills/{} to: {task}", skill.name)
        };
        if let Some(m) = plugin.mention.as_deref().filter(|s| !s.is_empty()) {
            prompt.push_str(&format!(" @{m}"));
        }
        self.active_skill_run = None;
        self.skill_task.clear();
        sink.emit(ConsoleEvent::CreateSession {
            prompt,
            engine: None,
            project: None,
            goal_id: None,
        });
    }

    pub fn map_plugin(&mut self, plugin: &PluginRow, sink: &ConsoleSink) {
        let out_path = format!("maps/plugins/{}.md", plugin.name);
        let prompt = if plugin.dir.trim().is_empty() {
            format!(
                "Read plugin '{}' and generate a concise code map at `{out_path}` covering its skills, tools, entry points, and configuration.",
                plugin.name
            )
        } else {
            format!(
                "Read plugin '{}' at `{}` and generate a concise code map at `{out_path}` covering its skills, tools, entry points, and configuration.",
                plugin.name, plugin.dir
            )
        };
        sink.emit(ConsoleEvent::CreateSession {
            prompt,
            engine: None,
            project: None,
            goal_id: None,
        });
        let action = if plugin.map_path.is_some() {
            "Re-map"
        } else {
            "Map"
        };
        self.banner = Some((
            true,
            format!("{action} session started for plugin '{}' ({out_path}).", plugin.name),
        ));
    }

    pub fn create_skill_from_idea(&mut self, sink: &ConsoleSink) -> bool {
        let idea = self.new_skill_idea.trim();
        if idea.is_empty() {
            return false;
        }
        let prompt = format!(
            "Create a new skill in workspace/plugins/my-skills/skills/<kebab-case-name>/SKILL.md (your private plugin) for: {idea}. \
             Follow the format of existing SKILL.md files (title, **Description:** line, numbered instructions). \
             If it needs a script, put it in workspace/plugins/my-skills/tools/ with a first comment line saying what it does."
        );
        self.new_skill_idea.clear();
        sink.emit(ConsoleEvent::CreateSession {
            prompt,
            engine: None,
            project: None,
            goal_id: None,
        });
        true
    }

    fn active_text_mut(&mut self) -> Option<&mut String> {
        match self.active_field.clone()? {
            PluginField::Search => Some(&mut self.search),
            PluginField::SkillTask => Some(&mut self.skill_task),
            PluginField::NewSkillIdea => Some(&mut self.new_skill_idea),
            PluginField::InstallTarget => Some(&mut self.install.target),
            PluginField::InstallCustomName => Some(&mut self.install.custom_name),
            PluginField::DriveClientPath => Some(&mut self.drive_status.client_path),
            PluginField::ConfigField(name) => Some(self.config.values.entry(name).or_default()),
        }
    }
}

// ───────────────────────────── MCPs state ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpTransport {
    #[default]
    Stdio,
    Http,
    Sse,
}

impl McpTransport {
    pub const ALL: &'static [Self] = &[Self::Stdio, Self::Http, Self::Sse];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Stdio => "STDIO",
            Self::Http => "HTTP",
            Self::Sse => "SSE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpField {
    Search,
    Name,
    Command,
    Args,
    EnvLines,
    Url,
    HeaderLines,
    Description,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpDraft {
    pub name: String,
    pub transport: McpTransport,
    pub command: String,
    pub args_str: String,
    pub env_lines: String,
    pub url: String,
    pub header_lines: String,
    pub description: String,
}

impl McpDraft {
    pub fn parsed_args(&self) -> Vec<String> {
        if self.transport != McpTransport::Stdio {
            return Vec::new();
        }
        self.args_str
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    pub fn parse_env(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for line in self.env_lines.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim();
                if !key.is_empty() {
                    out.insert(key.to_string(), v.trim().to_string());
                }
            }
        }
        out
    }

    pub fn parse_headers(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for line in self.header_lines.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim();
                if !key.is_empty() {
                    out.insert(key.to_string(), v.trim().to_string());
                }
            }
        }
        out
    }

    /// Client-side duplicate conflict check matching `McpsPanel.tsx`.
    pub fn duplicate_conflict(&self, servers: &[McpServerRow]) -> Option<String> {
        let clean_name = self.name.trim().to_ascii_lowercase();
        let clean_url = self.url.trim().to_ascii_lowercase().trim_end_matches('/').to_string();
        let clean_cmd = self.command.trim().to_ascii_lowercase();

        if clean_name.is_empty() && clean_url.is_empty() && clean_cmd.is_empty() {
            return None;
        }

        if !clean_name.is_empty() {
            if let Some(m) = servers.iter().find(|s| {
                s.name.eq_ignore_ascii_case(&clean_name) || s.alias.eq_ignore_ascii_case(&clean_name)
            }) {
                return Some(format!(
                    "An MCP server named '{}' already exists in {}.",
                    m.name, m.source
                ));
            }
        }

        if self.transport != McpTransport::Stdio && !clean_url.is_empty() {
            if let Some(m) = servers.iter().find(|s| {
                s.url.as_deref().is_some_and(|u| {
                    u.trim().to_ascii_lowercase().trim_end_matches('/') == clean_url
                })
            }) {
                return Some(format!(
                    "Endpoint URL matches existing server '@{}' in {}.",
                    m.name, m.source
                ));
            }
        }

        if self.transport == McpTransport::Stdio && !clean_cmd.is_empty() {
            let args_joined = self.parsed_args().join(" ").to_ascii_lowercase();
            let full_cmd = format!("{clean_cmd} {args_joined}").trim().to_string();
            if let Some(m) = servers.iter().find(|s| {
                s.command.as_deref().is_some_and(|c| {
                    let existing = format!("{} {}", c.to_ascii_lowercase(), s.args.join(" ").to_ascii_lowercase())
                        .trim()
                        .to_string();
                    existing == full_cmd
                })
            }) {
                return Some(format!(
                    "Command line matches existing server '@{}' in {}.",
                    m.name, m.source
                ));
            }
        }

        None
    }

    pub fn validate(&self, servers: &[McpServerRow]) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Server name is required.".to_string());
        }
        if let Some(conflict) = self.duplicate_conflict(servers) {
            return Err(conflict);
        }
        match self.transport {
            McpTransport::Stdio => {
                if self.command.trim().is_empty() {
                    return Err("Command / executable is required for STDIO servers.".to_string());
                }
            }
            McpTransport::Http | McpTransport::Sse => {
                if self.url.trim().is_empty() {
                    return Err("Endpoint URL is required for HTTP/SSE servers.".to_string());
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpsUiState {
    pub search: String,
    pub source_filter: Option<String>,
    pub form_open: bool,
    pub confirm_delete: Option<String>,
    pub draft: McpDraft,
    pub active_field: Option<McpField>,
    pub error: Option<String>,
    pub banner: Option<(bool, String)>,
}

impl McpsUiState {
    pub fn available_sources(servers: &[McpServerRow]) -> Vec<String> {
        let mut sources = Vec::new();
        for s in servers {
            if !s.source.trim().is_empty()
                && !sources.iter().any(|x: &String| x.eq_ignore_ascii_case(&s.source))
            {
                sources.push(s.source.clone());
            }
        }
        sources.sort_by_key(|s| s.to_ascii_lowercase());
        sources
    }

    pub fn visible_servers<'a>(&self, servers: &'a [McpServerRow]) -> Vec<&'a McpServerRow> {
        let q = self.search.trim().to_ascii_lowercase();
        servers
            .iter()
            .filter(|s| {
                if let Some(src) = &self.source_filter {
                    if !s.source.eq_ignore_ascii_case(src) {
                        return false;
                    }
                }
                if q.is_empty() {
                    return true;
                }
                s.name.to_ascii_lowercase().contains(&q)
                    || s.alias.to_ascii_lowercase().contains(&q)
                    || s.source.to_ascii_lowercase().contains(&q)
                    || s.server_type.to_ascii_lowercase().contains(&q)
                    || s.command.as_deref().is_some_and(|c| c.to_ascii_lowercase().contains(&q))
                    || s.url.as_deref().is_some_and(|u| u.to_ascii_lowercase().contains(&q))
                    || s.description.as_deref().is_some_and(|d| d.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }

    pub fn submit(
        &mut self,
        servers: &[McpServerRow],
        sink: &ConsoleSink,
    ) -> Result<SystemHubAction, String> {
        if let Err(err) = self.draft.validate(servers) {
            self.error = Some(err.clone());
            return Err(err);
        }

        let name = self.draft.name.trim().to_string();
        let server_type = self.draft.transport.as_str().to_string();
        let command = (self.draft.transport == McpTransport::Stdio)
            .then(|| self.draft.command.trim().to_string());
        let args = self.draft.parsed_args();
        let url = (self.draft.transport != McpTransport::Stdio)
            .then(|| self.draft.url.trim().to_string());
        let env = self.draft.parse_env();
        let headers = self.draft.parse_headers();
        let description = non_empty_trimmed(&self.draft.description);

        sink.emit(ConsoleEvent::AddMcpServer {
            name: name.clone(),
            server_type: server_type.clone(),
            command: command.clone(),
            args: args.clone(),
            url: url.clone(),
        });

        let action = SystemHubAction::AddMcpDetailed {
            name: name.clone(),
            server_type,
            command,
            args,
            env,
            url,
            headers,
            description,
        };

        self.form_open = false;
        self.draft = McpDraft::default();
        self.active_field = None;
        self.error = None;
        self.banner = Some((true, format!("Added MCP server '@{name}'.")));
        Ok(action)
    }

    pub fn delete_server(
        &mut self,
        server: &McpServerRow,
        sink: &ConsoleSink,
    ) -> Result<(), String> {
        if server.read_only {
            let msg = format!(
                "Server '{}' is managed by {} (read-only in Relie).",
                server.name, server.source
            );
            self.banner = Some((false, msg.clone()));
            return Err(msg);
        }
        self.confirm_delete = None;
        sink.emit(ConsoleEvent::RemoveMcpServer {
            name: server.name.clone(),
        });
        self.banner = Some((true, format!("Removed MCP server '{}'.", server.name)));
        Ok(())
    }

    fn active_text_mut(&mut self) -> Option<&mut String> {
        match self.active_field? {
            McpField::Search => Some(&mut self.search),
            McpField::Name => Some(&mut self.draft.name),
            McpField::Command => Some(&mut self.draft.command),
            McpField::Args => Some(&mut self.draft.args_str),
            McpField::EnvLines => Some(&mut self.draft.env_lines),
            McpField::Url => Some(&mut self.draft.url),
            McpField::HeaderLines => Some(&mut self.draft.header_lines),
            McpField::Description => Some(&mut self.draft.description),
        }
    }
}

// ───────────────────────────── Memories state ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MemoryScopeFilter {
    #[default]
    All,
    Global,
    Project(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryField {
    Search,
    CreateKey,
    CreateProject,
    CreateContent,
    EditKey,
    EditProject,
    EditContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryDraft {
    pub key: String,
    pub content: String,
    pub kind: String,
    pub project: String,
}

impl Default for MemoryDraft {
    fn default() -> Self {
        Self {
            key: String::new(),
            content: String::new(),
            kind: "preference".to_string(),
            project: String::new(),
        }
    }
}

impl MemoryDraft {
    pub fn from_row(m: &MemoryRow) -> Self {
        Self {
            key: m.key.clone(),
            content: m.content.clone(),
            kind: if m.kind.trim().is_empty() {
                "memory".to_string()
            } else {
                m.kind.clone()
            },
            project: m.project.clone().unwrap_or_default(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.key.trim().is_empty() {
            return Err("Memory key is required.".to_string());
        }
        if self.content.trim().is_empty() {
            return Err("Memory content is required.".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryBudget {
    pub chars: usize,
    pub max_chars: usize,
    pub percent: u8,
    pub near_budget: bool,
    pub over_budget: bool,
}

/// Estimates prompt characters injected by `memories` (mirrors `estimatePromptChars` in `MemoriesPanel.tsx`).
pub fn estimate_prompt_chars(memories: &[MemoryRow]) -> usize {
    if memories.is_empty() {
        return 0;
    }
    const HEADER: &str = "Persistent memories (use the memory tool, save / delete, to keep current):";
    let mut total = HEADER.len();
    for m in memories {
        let content_clean: String = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
        if content_clean.is_empty() {
            continue;
        }
        let kind = if m.kind.trim().is_empty() { "memory" } else { m.kind.trim() };
        let key_part = if m.key.trim().is_empty() { m.id.as_str() } else { m.key.trim() };
        let scope = match m.project.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => format!("|{p}"),
            None => String::new(),
        };
        total += format!("\n- [{kind}{scope}] {key_part}: {content_clean}").len();
    }
    total
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoriesUiState {
    pub search: String,
    pub scope_filter: MemoryScopeFilter,
    pub kind_filter: String,
    pub form_open: bool,
    pub draft: MemoryDraft,
    pub editing_id: Option<String>,
    pub edit_draft: MemoryDraft,
    pub confirm_delete: Option<String>,
    pub active_field: Option<MemoryField>,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl Default for MemoriesUiState {
    fn default() -> Self {
        Self {
            search: String::new(),
            scope_filter: MemoryScopeFilter::All,
            kind_filter: "all".to_string(),
            form_open: false,
            draft: MemoryDraft::default(),
            editing_id: None,
            edit_draft: MemoryDraft::default(),
            confirm_delete: None,
            active_field: None,
            error: None,
            notice: None,
        }
    }
}

impl MemoriesUiState {
    pub fn budget(memories: &[MemoryRow]) -> MemoryBudget {
        let chars = estimate_prompt_chars(memories);
        let pct = ((chars.saturating_mul(100)) / MEMORIES_MAX_CHARS.max(1)).min(100) as u8;
        let over_budget = chars > MEMORIES_MAX_CHARS;
        let near_budget = !over_budget && chars * 100 >= MEMORIES_MAX_CHARS * 85;
        MemoryBudget {
            chars,
            max_chars: MEMORIES_MAX_CHARS,
            percent: pct,
            near_budget,
            over_budget,
        }
    }

    pub fn available_projects(known_projects: &[String], memories: &[MemoryRow]) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for p in known_projects
            .iter()
            .map(String::as_str)
            .chain(memories.iter().filter_map(|m| m.project.as_deref()))
        {
            let trimmed = p.trim();
            if !trimmed.is_empty() && !seen.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
                seen.push(trimmed.to_string());
            }
        }
        seen.sort_by_key(|s| s.to_ascii_lowercase());
        seen
    }

    pub fn available_kinds(memories: &[MemoryRow]) -> Vec<String> {
        let mut kinds: Vec<String> = vec!["all".to_string()];
        for &k in DEFAULT_MEMORY_KINDS {
            kinds.push(k.to_string());
        }
        for m in memories {
            let k = m.kind.trim().to_ascii_lowercase();
            if !k.is_empty() && !kinds.iter().any(|x| x == &k) {
                kinds.push(k);
            }
        }
        kinds
    }

    pub fn visible_memories<'a>(&self, memories: &'a [MemoryRow]) -> Vec<&'a MemoryRow> {
        let q = self.search.trim().to_ascii_lowercase();
        memories
            .iter()
            .filter(|m| {
                let kind = if m.kind.trim().is_empty() {
                    "memory".to_string()
                } else {
                    m.kind.trim().to_ascii_lowercase()
                };
                if self.kind_filter != "all" && kind != self.kind_filter {
                    return false;
                }
                match &self.scope_filter {
                    MemoryScopeFilter::All => {}
                    MemoryScopeFilter::Global => {
                        if m.project.as_deref().is_some_and(|p| !p.trim().is_empty()) {
                            return false;
                        }
                    }
                    MemoryScopeFilter::Project(proj) => {
                        if !m
                            .project
                            .as_deref()
                            .is_some_and(|p| p.trim().eq_ignore_ascii_case(proj))
                        {
                            return false;
                        }
                    }
                }
                if q.is_empty() {
                    return true;
                }
                m.key.to_ascii_lowercase().contains(&q)
                    || m.content.to_ascii_lowercase().contains(&q)
                    || kind.contains(&q)
                    || m.project.as_deref().is_some_and(|p| p.to_ascii_lowercase().contains(&q))
                    || m.source_session
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }

    pub fn submit_create(&mut self, sink: &ConsoleSink) -> Result<(), String> {
        if let Err(e) = self.draft.validate() {
            self.error = Some(e.clone());
            return Err(e);
        }
        let key = self.draft.key.trim().to_string();
        let content = self.draft.content.trim().to_string();
        let kind = non_empty_trimmed(&self.draft.kind).unwrap_or_else(|| "preference".to_string());
        let project = non_empty_trimmed(&self.draft.project);

        sink.emit(ConsoleEvent::SaveMemory {
            key: key.clone(),
            content,
            kind,
            project,
        });
        self.form_open = false;
        self.draft = MemoryDraft::default();
        self.active_field = None;
        self.error = None;
        self.notice = Some(format!("Saved memory '{key}'."));
        Ok(())
    }

    pub fn start_edit(&mut self, memory: &MemoryRow) {
        self.editing_id = Some(memory.id.clone());
        self.edit_draft = MemoryDraft::from_row(memory);
        self.active_field = Some(MemoryField::EditContent);
        self.error = None;
    }

    pub fn submit_edit(
        &mut self,
        original: &MemoryRow,
        sink: &ConsoleSink,
    ) -> Result<SystemHubAction, String> {
        if let Err(e) = self.edit_draft.validate() {
            self.error = Some(e.clone());
            return Err(e);
        }
        let key = self.edit_draft.key.trim().to_string();
        let content = self.edit_draft.content.trim().to_string();
        let kind = non_empty_trimmed(&self.edit_draft.kind).unwrap_or_else(|| "memory".to_string());
        let project = non_empty_trimmed(&self.edit_draft.project);

        let scope_changed = !original.key.eq_ignore_ascii_case(&key) || original.project != project;
        if scope_changed {
            sink.emit(ConsoleEvent::DeleteMemory {
                id: original.id.clone(),
            });
        }
        sink.emit(ConsoleEvent::SaveMemory {
            key: key.clone(),
            content: content.clone(),
            kind: kind.clone(),
            project: project.clone(),
        });

        let action = SystemHubAction::UpdateMemory {
            id: original.id.clone(),
            key: key.clone(),
            content,
            kind,
            project,
        };
        self.editing_id = None;
        self.active_field = None;
        self.error = None;
        self.notice = Some(format!("Updated memory '{key}'."));
        Ok(action)
    }

    pub fn delete_memory(&mut self, id: &str, sink: &ConsoleSink) {
        self.confirm_delete = None;
        if self.editing_id.as_deref() == Some(id) {
            self.editing_id = None;
        }
        sink.emit(ConsoleEvent::DeleteMemory { id: id.to_string() });
        self.notice = Some("Deleted memory.".to_string());
    }

    fn active_text_mut(&mut self) -> Option<&mut String> {
        match self.active_field? {
            MemoryField::Search => Some(&mut self.search),
            MemoryField::CreateKey => Some(&mut self.draft.key),
            MemoryField::CreateProject => Some(&mut self.draft.project),
            MemoryField::CreateContent => Some(&mut self.draft.content),
            MemoryField::EditKey => Some(&mut self.edit_draft.key),
            MemoryField::EditProject => Some(&mut self.edit_draft.project),
            MemoryField::EditContent => Some(&mut self.edit_draft.content),
        }
    }
}

// ───────────────────────────── Routines state ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoutinesUiState {
    pub search: String,
    pub search_focused: bool,
    pub expanded: HashSet<String>,
    pub confirm_delete: Option<String>,
    pub running_name: Option<String>,
    pub notice: Option<String>,
}

impl RoutinesUiState {
    pub fn visible_routines<'a>(&self, routines: &'a [RoutineRow]) -> Vec<&'a RoutineRow> {
        let q = self.search.trim().to_ascii_lowercase();
        routines
            .iter()
            .filter(|r| {
                if q.is_empty() {
                    return true;
                }
                r.name.to_ascii_lowercase().contains(&q)
                    || r.steps.iter().any(|s| {
                        s.tool.to_ascii_lowercase().contains(&q)
                            || s.args_json.to_ascii_lowercase().contains(&q)
                    })
            })
            .collect()
    }

    pub fn toggle_expand(&mut self, name: &str) {
        if !self.expanded.remove(name) {
            self.expanded.insert(name.to_string());
        }
    }

    pub fn run_routine(&mut self, name: &str, sink: &ConsoleSink) {
        self.running_name = Some(name.to_string());
        self.expanded.insert(name.to_string());
        sink.emit(ConsoleEvent::RunRoutine {
            name: name.to_string(),
        });
        self.notice = Some(format!("Running routine '{name}'…"));
    }

    pub fn delete_routine(&mut self, name: &str, sink: &ConsoleSink) {
        self.confirm_delete = None;
        self.expanded.remove(name);
        if self.running_name.as_deref() == Some(name) {
            self.running_name = None;
        }
        sink.emit(ConsoleEvent::DeleteRoutine {
            name: name.to_string(),
        });
        self.notice = Some(format!("Deleted routine '{name}'."));
    }
}

// ───────────────────────────── Core Info snapshot ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreInfoSnapshot {
    pub workspace: String,
    pub server_version: String,
    pub open_sessions: u32,
    pub closed_sessions: u32,
    pub active_goals: u32,
    pub documents: u32,
    pub active_plugins: u32,
    pub total_plugins: u32,
    pub mcps: u32,
    pub enabled_jobs: u32,
    pub total_jobs: u32,
    pub memories: u32,
    pub routines: u32,
}

impl CoreInfoSnapshot {
    pub fn from_model(model: &ConsoleModel) -> Self {
        let core = &model.system.core;
        let workspace = if !core.workspace.trim().is_empty() {
            core.workspace.clone()
        } else if !model.settings.workspace.trim().is_empty() {
            model.settings.workspace.clone()
        } else {
            "(not configured)".to_string()
        };
        let server_version = if core.server_version.trim().is_empty() {
            "local".to_string()
        } else {
            core.server_version.clone()
        };
        let live_goals = model
            .goals
            .values()
            .filter(|g| !g.status.is_closed() && g.kind == GoalKind::Goal)
            .count() as u32;
        let active_plugins = model
            .system
            .plugins
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .count() as u32;
        let total_plugins = model
            .system
            .plugins
            .plugins
            .len()
            .max(model.hub_count(ConsoleTab::Plugins).unwrap_or(0) as usize)
            as u32;
        let enabled_jobs = model.work.jobs.jobs.iter().filter(|j| j.enabled).count() as u32;
        let total_jobs = model
            .work
            .jobs
            .jobs
            .len()
            .max(model.hub_count(ConsoleTab::Jobs).unwrap_or(0) as usize) as u32;
        Self {
            workspace,
            server_version,
            open_sessions: core.open_sessions.max(model.sessions.len() as u32),
            closed_sessions: core
                .closed_sessions
                .max(model.work.history.sessions.len() as u32),
            active_goals: core.active_goals.max(live_goals),
            documents: core
                .documents
                .max(model.hub_count(ConsoleTab::Library).unwrap_or(0)),
            active_plugins,
            total_plugins,
            mcps: model
                .system
                .mcps
                .servers
                .len()
                .max(model.hub_count(ConsoleTab::Mcps).unwrap_or(0) as usize) as u32,
            enabled_jobs,
            total_jobs,
            memories: model
                .work
                .memories
                .memories
                .len()
                .max(model.hub_count(ConsoleTab::Memories).unwrap_or(0) as usize)
                as u32,
            routines: model
                .work
                .routines
                .routines
                .len()
                .max(model.hub_count(ConsoleTab::Routines).unwrap_or(0) as usize)
                as u32,
        }
    }
}

// ───────────────────────────── aggregated UI state ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemHubsUiState {
    pub jobs: JobsUiState,
    pub plugins: PluginsUiState,
    pub mcps: McpsUiState,
    pub memories: MemoriesUiState,
    pub routines: RoutinesUiState,
    pub cursor: ActiveCursor,
    pub last_field_tag: String,
    pub pending_clipboard: Option<String>,
    pub pending_actions: Vec<SystemHubAction>,
}

impl SystemHubsUiState {
    pub fn push_action(&mut self, action: SystemHubAction) {
        self.pending_actions.push(action);
    }

    pub fn take_actions(&mut self) -> Vec<SystemHubAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn sync_cursor_field(&mut self, tag: String) {
        if self.last_field_tag != tag {
            self.last_field_tag = tag;
            self.cursor.reset();
        }
    }

    fn apply_editor_key(
        cursor: &mut ActiveCursor,
        pending_clipboard: &mut Option<String>,
        buf: &mut String,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        cfg: TextKeyConfig,
    ) -> bool {
        match cursor.edit(buf, |b| b.handle_key(key, key_char, ctrl, alt, shift, cfg)) {
            TextKeyAction::Edited => true,
            TextKeyAction::Copy(s) | TextKeyAction::Cut(s) => {
                *pending_clipboard = Some(s);
                true
            }
            TextKeyAction::Ignored | TextKeyAction::Submit | TextKeyAction::Paste => false,
        }
    }

    /// Handles keyboard input for the active Automation/System hub tab.
    /// Returns `true` when the key was consumed by an active input field or modal.
    pub fn handle_key(
        &mut self,
        tab: ConsoleTab,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        model: &ConsoleModel,
        sink: &ConsoleSink,
    ) -> bool {
        match tab {
            ConsoleTab::Jobs => self.handle_jobs_key(key, key_char, ctrl, alt, shift, sink),
            ConsoleTab::Plugins => {
                self.handle_plugins_key(key, key_char, ctrl, alt, shift, model, sink)
            }
            ConsoleTab::Mcps => self.handle_mcps_key(key, key_char, ctrl, alt, shift, model, sink),
            ConsoleTab::Memories => {
                self.handle_memories_key(key, key_char, ctrl, alt, shift, model, sink)
            }
            ConsoleTab::Routines => self.handle_routines_key(key, key_char, ctrl, alt, shift),
            _ => false,
        }
    }

    fn handle_jobs_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        sink: &ConsoleSink,
    ) -> bool {
        let tag = format!("jobs:{:?}", self.jobs.active_field);
        self.sync_cursor_field(tag);
        if key == "escape" && !ctrl && !alt && !shift {
            if let Some(buf) = self.jobs.active_text_mut() {
                if self.cursor.edit(buf, |b| b.clear_selection()) {
                    return true;
                }
            }
            if self.jobs.active_field.take().is_some() {
                self.cursor.reset();
                return true;
            }
            if self.jobs.form_open {
                self.jobs.form_open = false;
                self.jobs.editing_job = None;
                return true;
            }
            return false;
        }
        if key == "enter" && !ctrl && !alt && !shift && self.jobs.form_open && self.jobs.active_field.is_some() {
            if let Ok(action) = self.jobs.submit(sink) {
                self.push_action(action);
            }
            self.cursor.reset();
            return true;
        }
        let cfg = if self.jobs.active_field == Some(JobField::EveryMin) {
            TextKeyConfig::numeric()
        } else {
            TextKeyConfig::single_line()
        };
        let Some(buf) = self.jobs.active_text_mut() else {
            return false;
        };
        Self::apply_editor_key(
            &mut self.cursor,
            &mut self.pending_clipboard,
            buf,
            key,
            key_char,
            ctrl,
            alt,
            shift,
            cfg,
        )
    }

    fn handle_plugins_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        model: &ConsoleModel,
        sink: &ConsoleSink,
    ) -> bool {
        let tag = format!("plugins:{:?}", self.plugins.active_field);
        self.sync_cursor_field(tag);
        if key == "escape" && !ctrl && !alt && !shift {
            if let Some(buf) = self.plugins.active_text_mut() {
                if self.cursor.edit(buf, |b| b.clear_selection()) {
                    return true;
                }
            }
            if self.plugins.active_field.take().is_some() {
                self.cursor.reset();
                return true;
            }
            if self.plugins.install.open {
                self.plugins.install.open = false;
                return true;
            }
            if self.plugins.config.plugin_name.is_some() {
                self.plugins.config.plugin_name = None;
                return true;
            }
            return false;
        }
        if key == "enter" && !ctrl && !alt && !shift {
            match self.plugins.active_field.clone() {
                Some(PluginField::InstallTarget | PluginField::InstallCustomName) => {
                    if let Ok(action) = self.plugins.begin_inspect() {
                        self.push_action(action);
                    }
                    return true;
                }
                Some(PluginField::DriveClientPath) => {
                    if let Ok(action) = self.plugins.drive_save_client() {
                        self.push_action(action);
                    }
                    return true;
                }
                Some(PluginField::ConfigField(_)) => {
                    if let Some(name) = self.plugins.config.plugin_name.clone() {
                        if let Some(p) = model.system.plugins.plugins.iter().find(|p| p.name == name) {
                            if let Ok(action) = self.plugins.save_config(p, sink) {
                                self.push_action(action);
                            }
                        }
                    }
                    return true;
                }
                Some(PluginField::NewSkillIdea) => {
                    return self.plugins.create_skill_from_idea(sink);
                }
                _ => {}
            }
        }
        let Some(buf) = self.plugins.active_text_mut() else {
            return false;
        };
        let edited = Self::apply_editor_key(
            &mut self.cursor,
            &mut self.pending_clipboard,
            buf,
            key,
            key_char,
            ctrl,
            alt,
            shift,
            TextKeyConfig::single_line(),
        );
        if edited && self.plugins.active_field == Some(PluginField::InstallTarget) {
            self.plugins.install.inspect = PluginInspectState::Idle;
        }
        edited
    }

    fn handle_mcps_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        model: &ConsoleModel,
        sink: &ConsoleSink,
    ) -> bool {
        let tag = format!("mcps:{:?}", self.mcps.active_field);
        self.sync_cursor_field(tag);
        if key == "escape" && !ctrl && !alt && !shift {
            if let Some(buf) = self.mcps.active_text_mut() {
                if self.cursor.edit(buf, |b| b.clear_selection()) {
                    return true;
                }
            }
            if self.mcps.active_field.take().is_some() {
                self.cursor.reset();
                return true;
            }
            if self.mcps.form_open {
                self.mcps.form_open = false;
                return true;
            }
            return false;
        }
        let is_multiline = matches!(
            self.mcps.active_field,
            Some(McpField::EnvLines | McpField::HeaderLines)
        );
        if key == "enter" && !ctrl && !alt && !shift && self.mcps.form_open && !is_multiline {
            if self.mcps.active_field.is_some() {
                if let Ok(action) = self.mcps.submit(&model.system.mcps.servers, sink) {
                    self.push_action(action);
                }
                self.cursor.reset();
                return true;
            }
        }
        let cfg = if is_multiline {
            TextKeyConfig::multiline_field()
        } else {
            TextKeyConfig::single_line()
        };
        let Some(buf) = self.mcps.active_text_mut() else {
            return false;
        };
        Self::apply_editor_key(
            &mut self.cursor,
            &mut self.pending_clipboard,
            buf,
            key,
            key_char,
            ctrl,
            alt,
            shift,
            cfg,
        )
    }

    fn handle_memories_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        model: &ConsoleModel,
        sink: &ConsoleSink,
    ) -> bool {
        let tag = format!("memories:{:?}", self.memories.active_field);
        self.sync_cursor_field(tag);
        if key == "escape" && !ctrl && !alt && !shift {
            if let Some(buf) = self.memories.active_text_mut() {
                if self.cursor.edit(buf, |b| b.clear_selection()) {
                    return true;
                }
            }
            if self.memories.active_field.take().is_some() {
                self.cursor.reset();
                return true;
            }
            if self.memories.editing_id.is_some() {
                self.memories.editing_id = None;
                return true;
            }
            if self.memories.form_open {
                self.memories.form_open = false;
                return true;
            }
            return false;
        }
        if key == "enter" && !ctrl && !alt && !shift {
            match self.memories.active_field {
                Some(MemoryField::CreateKey | MemoryField::CreateProject | MemoryField::CreateContent) => {
                    let _ = self.memories.submit_create(sink);
                    self.cursor.reset();
                    return true;
                }
                Some(MemoryField::EditKey | MemoryField::EditProject | MemoryField::EditContent) => {
                    if let Some(id) = self.memories.editing_id.clone() {
                        if let Some(orig) = model.work.memories.memories.iter().find(|m| m.id == id) {
                            if let Ok(action) = self.memories.submit_edit(orig, sink) {
                                self.push_action(action);
                            }
                        }
                    }
                    self.cursor.reset();
                    return true;
                }
                _ => {}
            }
        }
        let Some(buf) = self.memories.active_text_mut() else {
            return false;
        };
        Self::apply_editor_key(
            &mut self.cursor,
            &mut self.pending_clipboard,
            buf,
            key,
            key_char,
            ctrl,
            alt,
            shift,
            TextKeyConfig::single_line(),
        )
    }

    fn handle_routines_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> bool {
        if !self.routines.search_focused {
            return false;
        }
        self.sync_cursor_field("routines:search".to_string());
        if key == "escape" && !ctrl && !alt && !shift {
            if self.cursor.edit(&mut self.routines.search, |b| b.clear_selection()) {
                return true;
            }
            self.routines.search_focused = false;
            self.cursor.reset();
            return true;
        }
        Self::apply_editor_key(
            &mut self.cursor,
            &mut self.pending_clipboard,
            &mut self.routines.search,
            key,
            key_char,
            ctrl,
            alt,
            shift,
            TextKeyConfig::single_line(),
        )
    }

    /// Pastes text into the active Automation/System hub text input, if one is focused.
    pub fn paste_text(&mut self, tab: ConsoleTab, text: &str) -> bool {
        let cfg = match tab {
            ConsoleTab::Jobs if self.jobs.active_field == Some(JobField::EveryMin) => {
                TextKeyConfig::numeric()
            }
            ConsoleTab::Mcps
                if matches!(
                    self.mcps.active_field,
                    Some(McpField::EnvLines | McpField::HeaderLines)
                ) =>
            {
                TextKeyConfig::multiline_field()
            }
            _ => TextKeyConfig::single_line(),
        };
        let tag = match tab {
            ConsoleTab::Jobs => format!("jobs:{:?}", self.jobs.active_field),
            ConsoleTab::Plugins => format!("plugins:{:?}", self.plugins.active_field),
            ConsoleTab::Mcps => format!("mcps:{:?}", self.mcps.active_field),
            ConsoleTab::Memories => format!("memories:{:?}", self.memories.active_field),
            ConsoleTab::Routines => "routines:search".to_string(),
            _ => String::new(),
        };
        self.sync_cursor_field(tag);
        let buf = match tab {
            ConsoleTab::Jobs => self.jobs.active_text_mut(),
            ConsoleTab::Plugins => self.plugins.active_text_mut(),
            ConsoleTab::Mcps => self.mcps.active_text_mut(),
            ConsoleTab::Memories => self.memories.active_text_mut(),
            ConsoleTab::Routines if self.routines.search_focused => Some(&mut self.routines.search),
            _ => None,
        };
        let Some(buf) = buf else { return false };
        self.cursor.edit(buf, |b| b.insert_str(text, cfg))
    }
}

thread_local! {
    static UI_STATE: RefCell<SystemHubsUiState> = RefCell::new(SystemHubsUiState::default());
}

/// Drains any clipboard text produced by `Ctrl+C`/`Ctrl+X` inside a System Hub text field.
pub fn take_clipboard() -> Option<String> {
    UI_STATE.with(|cell| cell.borrow_mut().pending_clipboard.take())
}

fn with_ui_state<R>(f: impl FnOnce(&mut SystemHubsUiState) -> R) -> R {
    UI_STATE.with(|cell| f(&mut cell.borrow_mut()))
}

/// Drains any extended [`SystemHubAction`]s queued by interactive controls in the System hubs.
pub fn take_pending_actions() -> Vec<SystemHubAction> {
    with_ui_state(SystemHubsUiState::take_actions)
}

/// Feeds an async `/api/drive/status` response into the Plugins config panel.
pub fn set_drive_status(configured: bool, signed_in: bool) {
    with_ui_state(|ui| ui.plugins.set_drive_status(configured, signed_in));
}

/// Feeds an async `/api/plugins/inspect` response into the Plugins install trust-review modal.
pub fn set_inspected_plugin(result: Result<PluginRow, String>) {
    with_ui_state(|ui| ui.plugins.apply_inspect_result(result));
}

/// Clears local interactive UI state (used when resetting the console window or in tests).
pub fn reset_ui_state() {
    with_ui_state(|ui| *ui = SystemHubsUiState::default());
}

/// Returns `true` when `tab` is owned by the Automation & System hubs module.
pub fn handles_tab(tab: ConsoleTab) -> bool {
    matches!(
        tab,
        ConsoleTab::Jobs
            | ConsoleTab::Plugins
            | ConsoleTab::Mcps
            | ConsoleTab::Memories
            | ConsoleTab::Routines
            | ConsoleTab::CoreBrain
    )
}

/// Routes a keyboard event to the active Automation/System hub's local inputs/modals.
pub fn handle_key(
    tab: ConsoleTab,
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    model: &ConsoleModel,
    sink: &ConsoleSink,
) -> bool {
    with_ui_state(|ui| ui.handle_key(tab, key, key_char, ctrl, alt, shift, model, sink))
}

/// Pastes clipboard text into whichever Automation/System hub input is focused.
pub fn paste_text(tab: ConsoleTab, text: &str) -> bool {
    with_ui_state(|ui| ui.paste_text(tab, text))
}

// ───────────────────────────── public GPUI entrypoints ─────────────────────────────

/// Renders the active Automation or System hub panel based on `model.target`.
pub fn render(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let tab = model.target.tab().unwrap_or(ConsoleTab::CoreBrain);
    render_tab(tab, model, sink)
}

/// Backwards-compatible entrypoint used by [`crate::console::view::ConsoleView`].
pub fn render_system_hub(tab: ConsoleTab, model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    render_tab(tab, model, sink)
}

/// Renders a specific Automation or System hub tab (`Jobs`, `Plugins`, `Mcps`, `Memories`,
/// `Routines`, `CoreBrain`).
pub fn render_tab(tab: ConsoleTab, model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let ui = with_ui_state(|s| s.clone());
    render_tab_with_state(tab, model, sink, &ui)
}

/// Pure render helper accepting an explicit [`SystemHubsUiState`] snapshot.
pub fn render_tab_with_state(
    tab: ConsoleTab,
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &SystemHubsUiState,
) -> AnyElement {
    let content = match tab {
        ConsoleTab::Jobs => render_jobs(model, sink, &ui.jobs),
        ConsoleTab::Plugins => render_plugins(model, sink, &ui.plugins),
        ConsoleTab::Mcps => render_mcps(model, sink, &ui.mcps),
        ConsoleTab::Memories => render_memories(model, sink, &ui.memories),
        ConsoleTab::Routines => render_routines(model, sink, &ui.routines),
        ConsoleTab::CoreBrain | _ => render_core_info(model, sink),
    };

    div()
        .id(SharedString::from(format!("sys-hub-scroll-{}", tab.id())))
        .size_full()
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .p(px(16.0))
        .gap(px(12.0))
        .text_color(rgb(TEXT_BODY))
        .child(content)
        .into_any_element()
}

// ───────────────────────────── shared GPUI primitives ─────────────────────────────

fn card() -> gpui::Div {
    div()
        .w_full()
        .rounded(px(12.0))
        .bg(alpha(BG_CARD, 0.92))
        .border_1()
        .border_color(alpha(BORDER_SUBTLE, 0.16))
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
}

fn sub_panel() -> gpui::Div {
    div()
        .w_full()
        .rounded(px(10.0))
        .bg(alpha(BG_PANEL, 0.72))
        .border_1()
        .border_color(alpha(BORDER_SUBTLE, 0.14))
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
}

fn badge(text: impl Into<SharedString>, color: u32) -> gpui::Div {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(alpha(color, 0.14))
        .border_1()
        .border_color(alpha(color, 0.34))
        .font_family("Consolas")
        .text_size(px(10.0))
        .text_color(rgb(color))
        .child(text.into())
}

fn neutral_badge(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(alpha(0xFFFFFF, 0.06))
        .border_1()
        .border_color(alpha(BORDER_SUBTLE, 0.2))
        .font_family("Consolas")
        .text_size(px(10.0))
        .text_color(rgb(TEXT_MUTED))
        .child(text.into())
}

fn action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    accent: Option<u32>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(id.into())
        .flex_none()
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(label.into());

    let styled = match (accent, disabled) {
        (Some(c), false) => base
            .cursor_pointer()
            .bg(alpha(c, 0.2))
            .border_1()
            .border_color(alpha(c, 0.48))
            .text_color(rgb(c))
            .hover(move |s| s.bg(alpha(c, 0.3))),
        (Some(c), true) => base
            .opacity(0.45)
            .bg(alpha(c, 0.1))
            .border_1()
            .border_color(alpha(c, 0.25))
            .text_color(rgb(c)),
        (None, false) => base
            .cursor_pointer()
            .bg(alpha(0xFFFFFF, 0.05))
            .border_1()
            .border_color(alpha(BORDER_SUBTLE, 0.2))
            .text_color(rgb(TEXT_BODY))
            .hover(|s| s.bg(alpha(0xFFFFFF, 0.1)).text_color(rgb(TEXT_PRIMARY))),
        (None, true) => base
            .opacity(0.45)
            .bg(alpha(0xFFFFFF, 0.03))
            .border_1()
            .border_color(alpha(BORDER_SUBTLE, 0.12))
            .text_color(rgb(TEXT_MUTED)),
    };

    if disabled {
        styled
    } else {
        styled.on_click(on_click)
    }
}

fn filter_pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(7.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .border_1()
        .when(active, |d| {
            d.bg(alpha(ACCENT_SKY, 0.18))
                .border_color(alpha(ACCENT_SKY, 0.48))
                .text_color(rgb(ACCENT_SKY))
        })
        .when(!active, |d| {
            d.bg(alpha(0xFFFFFF, 0.04))
                .border_color(alpha(BORDER_SUBTLE, 0.16))
                .text_color(rgb(TEXT_MUTED))
                .hover(|s| s.bg(alpha(0xFFFFFF, 0.08)).text_color(rgb(TEXT_PRIMARY)))
        })
        .child(label.into())
        .on_click(on_click)
}

fn text_input_box(
    id: impl Into<SharedString>,
    label: Option<&str>,
    value: &str,
    placeholder: &str,
    focused: bool,
    mono: bool,
    masked: bool,
    on_focus: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let shown = if masked {
        "•".repeat(value.chars().count().min(32))
    } else {
        value.to_string()
    };
    let buf = if focused {
        UI_STATE.with(|cell| cell.borrow().cursor.buffer_for(&shown))
    } else {
        TextBuffer::new(shown)
    };
    let display = render_text_buffer(
        &buf,
        placeholder,
        TextInputRenderStyle {
            focused,
            caret_visible: true,
            line_height: 16.0,
            text_color: TEXT_PRIMARY,
            placeholder_color: TEXT_FAINT,
            caret_color: ACCENT_SKY,
        },
    );

    let field = div()
        .id(id.into())
        .w_full()
        .min_h(px(30.0))
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(alpha(BG_INPUT, 0.92))
        .border_1()
        .border_color(if focused {
            alpha(ACCENT_SKY, 0.72)
        } else {
            alpha(BORDER_SUBTLE, 0.22)
        })
        .text_size(px(12.0))
        .when(mono, |d| d.font_family("Consolas"))
        .cursor_text()
        .overflow_hidden()
        .child(display)
        .on_click(on_focus);

    let mut wrapper = div().w_full().flex().flex_col().gap(px(4.0));
    if let Some(lbl) = label {
        wrapper = wrapper.child(
            div()
                .font_family("Consolas")
                .text_size(px(10.0))
                .text_color(rgb(TEXT_MUTED))
                .child(lbl.to_string()),
        );
    }
    wrapper.child(field)
}

fn banner_box(ok: bool, text: &str) -> gpui::Div {
    let color = if ok { ACCENT_EMERALD } else { ACCENT_RED };
    div()
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(10.0))
        .bg(alpha(color, 0.14))
        .border_1()
        .border_color(alpha(color, 0.38))
        .text_size(px(11.5))
        .text_color(rgb(color))
        .child(text.to_string())
}

fn hub_header(
    title: &str,
    subtitle: &str,
    count_label: Option<String>,
    tab: ConsoleTab,
    sink: &ConsoleSink,
    primary_action: Option<gpui::Stateful<gpui::Div>>,
) -> gpui::Div {
    let refresh_sink = sink.clone();
    div()
        .w_full()
        .pb(px(10.0))
        .border_b_1()
        .border_color(alpha(BORDER_SUBTLE, 0.16))
        .flex()
        .items_start()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(title.to_string()),
                        )
                        .when_some(count_label, |d, c| d.child(neutral_badge(c))),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(TEXT_MUTED))
                        .child(subtitle.to_string()),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(action_button(
                    SharedString::from(format!("refresh-{}", tab.id())),
                    "↻ Refresh",
                    None,
                    false,
                    move |_, window, _| {
                        refresh_sink.emit(ConsoleEvent::RefreshRequested(ConsoleTarget::Hub(tab)));
                        window.refresh();
                    },
                ))
                .when_some(primary_action, |d, btn| d.child(btn)),
        )
}

// ───────────────────────────── 1. JOBS HUB ─────────────────────────────

/// Renders the Background Jobs hub (`ConsoleTab::Jobs`).
pub fn render_jobs(model: &ConsoleModel, sink: &ConsoleSink, ui: &JobsUiState) -> gpui::Div {
    let all_jobs = &model.work.jobs.jobs;
    let visible = ui.visible_jobs(all_jobs);
    let tools = JobsUiState::available_tools(&model.system.plugins.plugins);
    let plugins_snapshot = model.system.plugins.plugins.clone();

    let new_btn = action_button(
        "jobs-toggle-create",
        if ui.form_open { "✕ Cancel" } else { "+ New Job" },
        Some(if ui.form_open { TEXT_MUTED } else { ACCENT_AMBER }),
        false,
        move |_, window, _| {
            with_ui_state(|s| {
                if s.jobs.form_open {
                    s.jobs.form_open = false;
                    s.jobs.editing_job = None;
                    s.jobs.active_field = None;
                } else {
                    s.jobs.open_create(&plugins_snapshot);
                }
            });
            window.refresh();
        },
    );

    let mut root = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(hub_header(
            "Background Jobs",
            "Recurring script runs and agent schedules filed under projects.",
            Some(format!("{} job(s)", all_jobs.len())),
            ConsoleTab::Jobs,
            sink,
            Some(new_btn),
        ));

    if let Some(err) = &ui.error {
        root = root.child(banner_box(false, err));
    } else if let Some(note) = &ui.notice {
        root = root.child(banner_box(true, note));
    }

    // Create / Edit Job form
    if ui.form_open {
        let heading = match &ui.editing_job {
            Some((_, orig)) => format!("Edit Job · {orig}"),
            None => "Schedule a New Job".to_string(),
        };
        let submit_label = if ui.editing_job.is_some() {
            "Save Job"
        } else {
            "Create Schedule"
        };
        let submit_sink = sink.clone();

        let mut form = card()
            .border_color(alpha(ACCENT_SKY, 0.35))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(heading),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(filter_pill(
                                "jobs-kind-tool",
                                "Tool (Zero tokens)",
                                ui.draft.kind == JobKind::Tool,
                                |_, window, _| {
                                    with_ui_state(|s| s.jobs.draft.kind = JobKind::Tool);
                                    window.refresh();
                                },
                            ))
                            .child(filter_pill(
                                "jobs-kind-agent",
                                "Agent Session",
                                ui.draft.kind == JobKind::Agent,
                                |_, window, _| {
                                    with_ui_state(|s| s.jobs.draft.kind = JobKind::Agent);
                                    window.refresh();
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(div().flex_1().child(text_input_box(
                        "jobs-input-name",
                        Some("JOB NAME *"),
                        &ui.draft.name,
                        "e.g. jira-app-open",
                        ui.active_field == Some(JobField::Name),
                        true,
                        false,
                        |_, window, _| {
                            with_ui_state(|s| s.jobs.active_field = Some(JobField::Name));
                            window.refresh();
                        },
                    )))
                    .child(div().flex_1().child(text_input_box(
                        "jobs-input-project",
                        Some("PROJECT (OPTIONAL)"),
                        &ui.draft.project,
                        "e.g. Engineering",
                        ui.active_field == Some(JobField::Project),
                        false,
                        false,
                        |_, window, _| {
                            with_ui_state(|s| s.jobs.active_field = Some(JobField::Project));
                            window.refresh();
                        },
                    ))),
            );

        if ui.draft.kind == JobKind::Tool {
            let mut tool_pills = div().flex().flex_wrap().gap(px(4.0));
            for (t_name, t_plugin) in tools.iter().take(8) {
                let tn = t_name.clone();
                let active = ui.draft.tool.eq_ignore_ascii_case(t_name);
                tool_pills = tool_pills.child(filter_pill(
                    SharedString::from(format!("jobs-tool-pick-{t_name}")),
                    format!("{t_name} ({t_plugin})"),
                    active,
                    move |_, window, _| {
                        let pick = tn.clone();
                        with_ui_state(|s| s.jobs.draft.tool = pick);
                        window.refresh();
                    },
                ));
            }
            form = form
                .child(text_input_box(
                    "jobs-input-tool",
                    Some("PLUGIN TOOL *"),
                    &ui.draft.tool,
                    "e.g. jira-api.ps1",
                    ui.active_field == Some(JobField::Tool),
                    true,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.jobs.active_field = Some(JobField::Tool));
                        window.refresh();
                    },
                ))
                .child(tool_pills)
                .child(text_input_box(
                    "jobs-input-args",
                    Some("ARGUMENTS (supports {out}, {out_abs}, {project})"),
                    &ui.draft.args_str,
                    "e.g. pull -Project APP",
                    ui.active_field == Some(JobField::Args),
                    true,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.jobs.active_field = Some(JobField::Args));
                        window.refresh();
                    },
                ));
        } else {
            form = form.child(text_input_box(
                "jobs-input-prompt",
                Some("AGENT PROMPT *"),
                &ui.draft.prompt,
                "e.g. Pull @jira-api issues and summarize under the project wiki.",
                ui.active_field == Some(JobField::Prompt),
                false,
                false,
                |_, window, _| {
                    with_ui_state(|s| s.jobs.active_field = Some(JobField::Prompt));
                    window.refresh();
                },
            ));
        }

        let mut presets = div().flex().items_center().gap(px(4.0)).flex_wrap();
        for &mins in JOB_INTERVAL_PRESETS {
            let label = if mins >= 1440 {
                "Daily".to_string()
            } else {
                format!("{mins}m")
            };
            let active = ui.draft.every_min.trim() == mins.to_string();
            presets = presets.child(filter_pill(
                SharedString::from(format!("jobs-int-{mins}")),
                label,
                active,
                move |_, window, _| {
                    with_ui_state(|s| s.jobs.draft.every_min = mins.to_string());
                    window.refresh();
                },
            ));
        }

        form = form.child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(text_input_box(
                            "jobs-input-interval",
                            Some("INTERVAL (MINUTES, 1–10080)"),
                            &ui.draft.every_min,
                            "10",
                            ui.active_field == Some(JobField::EveryMin),
                            true,
                            false,
                            |_, window, _| {
                                with_ui_state(|s| s.jobs.active_field = Some(JobField::EveryMin));
                                window.refresh();
                            },
                        ))
                        .child(presets),
                )
                .child(action_button(
                    "jobs-submit",
                    submit_label,
                    Some(ACCENT_EMERALD),
                    false,
                    move |_, window, _| {
                        with_ui_state(|s| {
                            if let Ok(action) = s.jobs.submit(&submit_sink) {
                                s.push_action(action);
                            }
                        });
                        window.refresh();
                    },
                )),
        );

        root = root.child(form);
    }

    // Search + Status filter row
    let mut filter_row = div().flex().items_center().gap(px(6.0)).flex_wrap();
    for &flt in JobStatusFilter::ALL {
        filter_row = filter_row.child(filter_pill(
            SharedString::from(format!("jobs-filter-{}", flt.label())),
            flt.label(),
            ui.status_filter == flt,
            move |_, window, _| {
                with_ui_state(|s| s.jobs.status_filter = flt);
                window.refresh();
            },
        ));
    }

    root = root
        .child(text_input_box(
            "jobs-search",
            None,
            &ui.search,
            "Filter jobs by name, project, tool, or status…",
            ui.active_field == Some(JobField::Search),
            false,
            false,
            |_, window, _| {
                with_ui_state(|s| s.jobs.active_field = Some(JobField::Search));
                window.refresh();
            },
        ))
        .child(filter_row);

    // Job list or empty state
    if visible.is_empty() {
        let ask_sink = sink.clone();
        let empty_text = if all_jobs.is_empty() {
            "No background jobs scheduled yet. Click + New Job above or ask an agent to schedule one."
        } else {
            "No jobs match the current filter."
        };
        root = root.child(
            card()
                .items_center()
                .py(px(20.0))
                .child(div().text_size(px(12.0)).text_color(rgb(TEXT_MUTED)).child(empty_text))
                .when(all_jobs.is_empty(), |d| {
                    d.child(action_button(
                        "jobs-ask-agent",
                        "✦ Ask agent to schedule a job",
                        Some(ACCENT_SKY),
                        false,
                        move |_, window, _| {
                            ask_sink.emit(ConsoleEvent::CreateSession {
                                prompt: "Help me schedule a recurring background job using jobs.ps1."
                                    .to_string(),
                                engine: None,
                                project: None,
                                goal_id: None,
                            });
                            window.refresh();
                        },
                    ))
                }),
        );
        return root;
    }

    let mut list = div().w_full().flex().flex_col().gap(px(8.0));
    for job in visible {
        let is_running =
            job.last_status.as_deref() == Some("running") || ui.running_job == Some(job.id);
        let log_open = ui.expanded_log == Some(job.id);
        let confirming = ui.confirm_delete == Some(job.id);

        let border_col = if !job.approved {
            alpha(ACCENT_AMBER, 0.48)
        } else if !job.enabled {
            alpha(BORDER_SUBTLE, 0.12)
        } else {
            alpha(BORDER_SUBTLE, 0.2)
        };

        let job_for_approve = job.clone();
        let approve_sink = sink.clone();
        let job_for_run = job.clone();
        let run_sink = sink.clone();
        let job_for_toggle = job.clone();
        let toggle_sink = sink.clone();
        let job_for_edit = job.clone();
        let job_id_del = job.id;
        let del_sink = sink.clone();
        let job_id_log = job.id;

        let status_el = if is_running {
            badge("● running…", ACCENT_SKY)
        } else if job.last_status.as_deref() == Some("ok") {
            badge("✓ ok", ACCENT_EMERALD)
        } else if job.last_status.as_deref() == Some("error") {
            badge("! error", ACCENT_RED)
        } else if !job.approved {
            badge("needs approval", ACCENT_AMBER)
        } else {
            neutral_badge("idle")
        };

        let detail_line = match job.kind {
            JobKind::Tool => format!(
                "{} {}",
                job.tool.as_deref().unwrap_or("(no tool)"),
                job.args.join(" ")
            )
            .trim()
            .to_string(),
            JobKind::Agent => job
                .prompt
                .clone()
                .unwrap_or_else(|| "(no prompt)".to_string()),
        };

        let mut actions_row = div().flex_none().flex().items_center().gap(px(4.0));
        if !job.approved {
            actions_row = actions_row.child(action_button(
                SharedString::from(format!("job-approve-{}", job.id)),
                "Approve",
                Some(ACCENT_AMBER),
                false,
                move |_, window, _| {
                    let j = job_for_approve.clone();
                    let sk = approve_sink.clone();
                    with_ui_state(|s| s.jobs.approve_job(&j, &sk));
                    window.refresh();
                },
            ));
        }
        actions_row = actions_row
            .child(action_button(
                SharedString::from(format!("job-run-{}", job.id)),
                if is_running { "…" } else { "▶ Run" },
                Some(ACCENT_SKY),
                is_running || !job.approved,
                move |_, window, _| {
                    let j = job_for_run.clone();
                    let sk = run_sink.clone();
                    with_ui_state(|s| {
                        s.jobs.run_job(&j, &sk);
                    });
                    window.refresh();
                },
            ))
            .child(action_button(
                SharedString::from(format!("job-toggle-{}", job.id)),
                if job.enabled { "Pause" } else { "Resume" },
                None,
                false,
                move |_, window, _| {
                    let j = job_for_toggle.clone();
                    let sk = toggle_sink.clone();
                    with_ui_state(|s| s.jobs.toggle_job(&j, &sk));
                    window.refresh();
                },
            ))
            .child(action_button(
                SharedString::from(format!("job-edit-{}", job.id)),
                "Edit",
                None,
                false,
                move |_, window, _| {
                    let j = job_for_edit.clone();
                    with_ui_state(|s| s.jobs.open_edit(&j));
                    window.refresh();
                },
            ));

        if confirming {
            actions_row = actions_row
                .child(action_button(
                    SharedString::from(format!("job-del-yes-{}", job.id)),
                    "Confirm",
                    Some(ACCENT_RED),
                    false,
                    move |_, window, _| {
                        let sk = del_sink.clone();
                        with_ui_state(|s| s.jobs.confirm_delete_job(job_id_del, &sk));
                        window.refresh();
                    },
                ))
                .child(action_button(
                    SharedString::from(format!("job-del-no-{}", job.id)),
                    "No",
                    None,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.jobs.confirm_delete = None);
                        window.refresh();
                    },
                ));
        } else {
            actions_row = actions_row.child(action_button(
                SharedString::from(format!("job-del-{}", job.id)),
                "Delete",
                Some(ACCENT_RED),
                false,
                move |_, window, _| {
                    with_ui_state(|s| s.jobs.confirm_delete = Some(job_id_del));
                    window.refresh();
                },
            ));
        }

        let mut item = card()
            .border_color(border_col)
            .when(!job.enabled, |d| d.opacity(0.7))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(job.name.clone()),
                            )
                            .when_some(job.project.clone(), |d, p| d.child(badge(p, ACCENT_AMBER)))
                            .child(badge(
                                if job.kind == JobKind::Tool {
                                    "tool"
                                } else {
                                    "agent"
                                },
                                if job.kind == JobKind::Tool {
                                    ACCENT_SKY
                                } else {
                                    ACCENT_PURPLE
                                },
                            )),
                    )
                    .child(actions_row),
            )
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_MUTED))
                    .truncate()
                    .child(format!("$ {detail_line}")),
            )
            .child(
                div()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(alpha(BORDER_SUBTLE, 0.12))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.5))
                            .text_color(rgb(TEXT_FAINT))
                            .child(format!(
                                "Every {}m · Last: {}",
                                job.every_min,
                                job.last_run_at.as_deref().unwrap_or("Never")
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(status_el)
                            .child(action_button(
                                SharedString::from(format!("job-log-{}", job.id)),
                                if log_open { "Log ▾" } else { "Log ▸" },
                                None,
                                false,
                                move |_, window, _| {
                                    with_ui_state(|s| {
                                        s.jobs.expanded_log = if s.jobs.expanded_log == Some(job_id_log) {
                                            None
                                        } else {
                                            Some(job_id_log)
                                        };
                                    });
                                    window.refresh();
                                },
                            )),
                    ),
            );

        if log_open {
            let out_dir = job.out_dir.as_deref().unwrap_or(&job.name);
            let ask_job_name = job.name.clone();
            let ask_job_proj = job.project.clone();
            let ask_sink = sink.clone();
            item = item.child(
                sub_panel()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.0))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(format!("OUTPUT LOG (library/{out_dir}):")),
                            )
                            .when_some(ask_job_proj.clone(), |d, proj| {
                                d.child(action_button(
                                    SharedString::from(format!("job-ask-out-{}", job.id)),
                                    "Ask agent about output →",
                                    Some(ACCENT_SKY),
                                    false,
                                    move |_, window, _| {
                                        ask_sink.emit(ConsoleEvent::CreateSession {
                                            prompt: format!(
                                                "Check the output of job {ask_job_name} in project {proj} and summarize."
                                            ),
                                            engine: None,
                                            project: Some(proj.clone()),
                                            goal_id: None,
                                        });
                                        window.refresh();
                                    },
                                ))
                            }),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.5))
                            .text_color(rgb(TEXT_BODY))
                            .child(
                                job.last_output
                                    .clone()
                                    .unwrap_or_else(|| "No output recorded yet.".to_string()),
                            ),
                    ),
            );
        }

        list = list.child(item);
    }

    root.child(list)
}

// ───────────────────────────── 2. PLUGINS HUB ─────────────────────────────

/// Renders the Plugins & Skills hub (`ConsoleTab::Plugins`).
pub fn render_plugins(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &PluginsUiState,
) -> gpui::Div {
    let all_plugins = &model.system.plugins.plugins;
    let visible_plugins = ui.visible_plugins(all_plugins);
    let visible_skills = ui.visible_skills(all_plugins);
    let active_count = all_plugins.iter().filter(|p| p.enabled).count();

    let install_btn = action_button(
        "plugins-open-install",
        if ui.install.open {
            "✕ Close Install"
        } else {
            "+ Install Plugin"
        },
        Some(if ui.install.open { TEXT_MUTED } else { ACCENT_AMBER }),
        false,
        |_, window, _| {
            with_ui_state(|s| {
                s.plugins.install.open = !s.plugins.install.open;
                s.plugins.install.inspect = PluginInspectState::Idle;
                s.plugins.active_field = s
                    .plugins
                    .install
                    .open
                    .then_some(PluginField::InstallTarget);
            });
            window.refresh();
        },
    );

    let mut root = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(hub_header(
            "Plugins & Skills",
            "Extend agents with domain skills, scripts, credentials, and Google Drive OAuth.",
            Some(format!("{active_count}/{} active", all_plugins.len())),
            ConsoleTab::Plugins,
            sink,
            Some(install_btn),
        ));

    if let Some((ok, msg)) = &ui.banner {
        root = root.child(banner_box(*ok, msg));
    }

    // Install & Inspect Panel
    if ui.install.open {
        root = root.child(render_plugin_install_panel(ui, sink));
    }

    // Plugin Config Editor & Drive OAuth Panel
    if let Some(cfg_name) = &ui.config.plugin_name {
        if let Some(plugin) = all_plugins.iter().find(|p| &p.name == cfg_name) {
            root = root.child(render_plugin_config_panel(plugin, ui, sink));
        }
    }

    // Mode sub-tabs + Search
    root = root
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(filter_pill(
                            "plugins-tab-plugins",
                            format!("Plugins ({})", all_plugins.len()),
                            ui.sub_tab == PluginsSubTab::Plugins,
                            |_, window, _| {
                                with_ui_state(|s| s.plugins.sub_tab = PluginsSubTab::Plugins);
                                window.refresh();
                            },
                        ))
                        .child(filter_pill(
                            "plugins-tab-skills",
                            format!("All Skills ({})", visible_skills.len()),
                            ui.sub_tab == PluginsSubTab::Skills,
                            |_, window, _| {
                                with_ui_state(|s| s.plugins.sub_tab = PluginsSubTab::Skills);
                                window.refresh();
                            },
                        )),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.0))
                        .text_color(rgb(TEXT_FAINT))
                        .child("plugins/ & workspace/plugins/"),
                ),
        )
        .child(text_input_box(
            "plugins-search",
            None,
            &ui.search,
            if ui.sub_tab == PluginsSubTab::Plugins {
                "Filter plugins by name, @mention, description, or skill…"
            } else {
                "Filter active skills by name, plugin, or description…"
            },
            ui.active_field == Some(PluginField::Search),
            false,
            false,
            |_, window, _| {
                with_ui_state(|s| s.plugins.active_field = Some(PluginField::Search));
                window.refresh();
            },
        ));

    match ui.sub_tab {
        PluginsSubTab::Plugins => {
            if visible_plugins.is_empty() {
                root = root.child(
                    card().items_center().py(px(18.0)).child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(TEXT_FAINT))
                            .child("No plugins match the current filter."),
                    ),
                );
                return root;
            }

            let mut list = div().w_full().flex().flex_col().gap(px(8.0));
            for p in visible_plugins {
                let is_expanded = ui.expanded_plugin.as_deref() == Some(p.name.as_str());
                let is_drive = p.name == "google-drive";
                let configurable = p.configured.is_some() || !p.config_fields.is_empty() || is_drive;
                let confirming = ui.confirm_delete.as_deref() == Some(p.name.as_str());

                let p_toggle = p.clone();
                let toggle_sink = sink.clone();
                let p_map = p.clone();
                let map_sink = sink.clone();
                let p_name_expand = p.name.clone();
                let p_cfg = p.clone();

                let mut badges_row = div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(p.name.clone()),
                    );

                if let Some(ver) = &p.version {
                    badges_row = badges_row.child(neutral_badge(format!("v{ver}")));
                }
                badges_row = badges_row.child(if p.private {
                    badge(
                        if p.source.is_empty() {
                            "private".to_string()
                        } else {
                            p.source.clone()
                        },
                        ACCENT_AMBER,
                    )
                } else {
                    neutral_badge(if p.source.is_empty() {
                        "built-in".to_string()
                    } else {
                        p.source.clone()
                    })
                });

                if let Some(mention) = &p.mention {
                    badges_row = badges_row.child(badge(format!("@{mention}"), ACCENT_SKY));
                }

                if p.map_stale {
                    badges_row = badges_row.child(badge("Stale", ACCENT_AMBER));
                }

                if configurable {
                    let configured = if is_drive {
                        ui.drive_status.signed_in || p.configured.unwrap_or(false)
                    } else {
                        p.configured.unwrap_or(false)
                    };
                    let status_label = if is_drive {
                        if ui.drive_status.signed_in {
                            "✓ Drive Signed In"
                        } else if ui.drive_status.configured || configured {
                            "OAuth Client Ready"
                        } else {
                            "🔑 Setup Drive"
                        }
                    } else if configured {
                        "✓ Connected"
                    } else {
                        "🔑 Setup needed"
                    };
                    let p_badge_cfg = p_cfg.clone();
                    badges_row = badges_row.child(action_button(
                        SharedString::from(format!("plugin-cfg-badge-{}", p.name)),
                        status_label,
                        Some(if configured { ACCENT_EMERALD } else { ACCENT_AMBER }),
                        false,
                        move |_, window, _| {
                            let target_p = p_badge_cfg.clone();
                            with_ui_state(|s| {
                                if let Some(act) = s.plugins.open_config(&target_p) {
                                    s.push_action(act);
                                }
                            });
                            window.refresh();
                        },
                    ));
                }

                let desc = p.description.clone().unwrap_or_else(|| {
                    if !p.skills.is_empty() || !p.tools.is_empty() {
                        format!("{} skill(s), {} tool(s)", p.skills.len(), p.tools.len())
                    } else {
                        "No description".to_string()
                    }
                });

                let mut item = card()
                    .when(!p.enabled, |d| d.opacity(0.7))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(badges_row)
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(desc),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(action_button(
                                        SharedString::from(format!("plugin-map-{}", p.name)),
                                        if p.map_path.is_some() { "Re-map" } else { "Map" },
                                        Some(if p.map_stale { ACCENT_AMBER } else { ACCENT_SKY }),
                                        false,
                                        move |_, window, _| {
                                            let plugin = p_map.clone();
                                            let sk = map_sink.clone();
                                            with_ui_state(|s| s.plugins.map_plugin(&plugin, &sk));
                                            window.refresh();
                                        },
                                    ))
                                    .child(action_button(
                                        SharedString::from(format!("plugin-toggle-{}", p.name)),
                                        if p.enabled { "Active" } else { "Disabled" },
                                        Some(if p.enabled { ACCENT_EMERALD } else { TEXT_MUTED }),
                                        false,
                                        move |_, window, _| {
                                            let plugin = p_toggle.clone();
                                            let sk = toggle_sink.clone();
                                            with_ui_state(|s| s.plugins.toggle_plugin(&plugin, &sk));
                                            window.refresh();
                                        },
                                    ))
                                    .child(action_button(
                                        SharedString::from(format!("plugin-expand-{}", p.name)),
                                        if is_expanded { "▾" } else { "▸" },
                                        None,
                                        false,
                                        move |_, window, _| {
                                            let pname = p_name_expand.clone();
                                            with_ui_state(|s| {
                                                s.plugins.expanded_plugin =
                                                    if s.plugins.expanded_plugin.as_deref()
                                                        == Some(pname.as_str())
                                                    {
                                                        None
                                                    } else {
                                                        Some(pname)
                                                    };
                                            });
                                            window.refresh();
                                        },
                                    )),
                            ),
                    );

                if is_expanded {
                    let mut details = div()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(alpha(BORDER_SUBTLE, 0.14))
                        .flex()
                        .flex_col()
                        .gap(px(8.0));

                    if configurable {
                        let p_open_cfg = p.clone();
                        let cfg_status = if is_drive {
                            format!(
                                "Client JSON: {} · OAuth: {}",
                                if ui.drive_status.configured { "Configured" } else { "Missing" },
                                if ui.drive_status.signed_in { "Signed in" } else { "Signed out" }
                            )
                        } else if p.configured.unwrap_or(false) {
                            "Credentials configured".to_string()
                        } else {
                            "Missing credentials — click Setup to configure.".to_string()
                        };
                        details = details.child(
                            sub_panel()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(TEXT_PRIMARY))
                                                .child(if is_drive {
                                                    "Google Drive OAuth"
                                                } else {
                                                    "Configuration & Credentials"
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(cfg_status),
                                        ),
                                )
                                .child(action_button(
                                    SharedString::from(format!("plugin-cfg-open-{}", p.name)),
                                    if p.configured.unwrap_or(false) {
                                        "Configure"
                                    } else {
                                        "Setup"
                                    },
                                    Some(ACCENT_SKY),
                                    false,
                                    move |_, window, _| {
                                        let target = p_open_cfg.clone();
                                        with_ui_state(|s| {
                                            if let Some(act) = s.plugins.open_config(&target) {
                                                s.push_action(act);
                                            }
                                        });
                                        window.refresh();
                                    },
                                )),
                        );
                    }

                    if !p.skills.is_empty() {
                        let mut skills_box = div().flex().flex_col().gap(px(4.0)).child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(10.0))
                                .text_color(rgb(TEXT_FAINT))
                                .child(format!("SKILLS ({})", p.skills.len())),
                        );
                        for sk in &p.skills {
                            let run_plugin = p.clone();
                            let run_skill = sk.clone();
                            let run_sink = sink.clone();
                            skills_box = skills_box.child(
                                sub_panel().child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .font_family("Consolas")
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(TEXT_PRIMARY))
                                                        .child(sk.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(rgb(TEXT_MUTED))
                                                        .child(sk.description.clone()),
                                                ),
                                        )
                                        .child(action_button(
                                            SharedString::from(format!(
                                                "plugin-run-skill-{}-{}",
                                                p.name, sk.name
                                            )),
                                            "✦ Run",
                                            Some(ACCENT_SKY),
                                            false,
                                            move |_, window, _| {
                                                let rp = run_plugin.clone();
                                                let rs = run_skill.clone();
                                                let s_out = run_sink.clone();
                                                with_ui_state(|st| st.plugins.run_skill(&rp, &rs, &s_out));
                                                window.refresh();
                                            },
                                        )),
                                ),
                            );
                        }
                        details = details.child(skills_box);
                    }

                    if !p.tools.is_empty() {
                        let mut tools_box = div().flex().flex_col().gap(px(4.0)).child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(10.0))
                                .text_color(rgb(TEXT_FAINT))
                                .child(format!("ALLOWED TOOLS ({})", p.tools.len())),
                        );
                        for tool in &p.tools {
                            tools_box = tools_box.child(
                                sub_panel()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .font_family("Consolas")
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(TEXT_PRIMARY))
                                                    .child(tool.name.clone()),
                                            )
                                            .when_some(p.mention.clone(), |d, m| {
                                                d.child(neutral_badge(format!("gated by @{m}")))
                                            }),
                                    )
                                    .when(!tool.description.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(tool.description.clone()),
                                        )
                                    })
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(px(10.5))
                                            .text_color(rgb(ACCENT_SKY))
                                            .child(tool.command.clone()),
                                    ),
                            );
                        }
                        details = details.child(tools_box);
                    }

                    // Footer path + uninstall for private plugins
                    let pname_del = p.name.clone();
                    let pname_confirm = p.name.clone();
                    let del_sink = sink.clone();
                    let mut footer = div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .font_family("Consolas")
                                .text_size(px(10.0))
                                .text_color(rgb(TEXT_FAINT))
                                .truncate()
                                .child(format!("Path: {}", p.dir)),
                        );

                    if p.private {
                        if confirming {
                            footer = footer.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(action_button(
                                        SharedString::from(format!("plugin-del-yes-{}", p.name)),
                                        "Confirm Uninstall",
                                        Some(ACCENT_RED),
                                        false,
                                        move |_, window, _| {
                                            let pn = pname_confirm.clone();
                                            let sk = del_sink.clone();
                                            with_ui_state(|s| s.plugins.delete_plugin(&pn, &sk));
                                            window.refresh();
                                        },
                                    ))
                                    .child(action_button(
                                        SharedString::from(format!("plugin-del-no-{}", p.name)),
                                        "Cancel",
                                        None,
                                        false,
                                        |_, window, _| {
                                            with_ui_state(|s| s.plugins.confirm_delete = None);
                                            window.refresh();
                                        },
                                    )),
                            );
                        } else {
                            footer = footer.child(action_button(
                                SharedString::from(format!("plugin-del-{}", p.name)),
                                "Uninstall",
                                Some(ACCENT_RED),
                                false,
                                move |_, window, _| {
                                    let pn = pname_del.clone();
                                    with_ui_state(|s| s.plugins.confirm_delete = Some(pn));
                                    window.refresh();
                                },
                            ));
                        }
                    }

                    item = item.child(details.child(footer));
                }

                list = list.child(item);
            }
            root.child(list)
        }
        PluginsSubTab::Skills => {
            let create_sink = sink.clone();
            let mut skills_root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(text_input_box(
                        "plugins-new-skill-idea",
                        None,
                        &ui.new_skill_idea,
                        "New skill: describe what it should do…",
                        ui.active_field == Some(PluginField::NewSkillIdea),
                        false,
                        false,
                        |_, window, _| {
                            with_ui_state(|s| {
                                s.plugins.active_field = Some(PluginField::NewSkillIdea);
                            });
                            window.refresh();
                        },
                    )))
                    .child(action_button(
                        "plugins-create-skill",
                        "Create Skill",
                        Some(ACCENT_SKY),
                        ui.new_skill_idea.trim().is_empty(),
                        move |_, window, _| {
                            let sk = create_sink.clone();
                            with_ui_state(|s| {
                                s.plugins.create_skill_from_idea(&sk);
                            });
                            window.refresh();
                        },
                    )),
            );

            if visible_skills.is_empty() {
                skills_root = skills_root.child(
                    card().items_center().py(px(18.0)).child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(TEXT_FAINT))
                            .child("No active skills match the current filter."),
                    ),
                );
                return skills_root;
            }

            let mut list = div().w_full().flex().flex_col().gap(px(8.0));
            for (p, s) in visible_skills {
                let run_p = p.clone();
                let run_s = s.clone();
                let run_sink = sink.clone();
                list = list.child(
                    card().child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .font_family("Consolas")
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT_PRIMARY))
                                                    .child(s.name.clone()),
                                            )
                                            .child(if p.private {
                                                badge(p.name.clone(), ACCENT_AMBER)
                                            } else {
                                                neutral_badge(p.name.clone())
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(s.description.clone()),
                                    ),
                            )
                            .child(action_button(
                                SharedString::from(format!("all-skill-run-{}-{}", p.name, s.name)),
                                "✦ Run",
                                Some(ACCENT_SKY),
                                false,
                                move |_, window, _| {
                                    let rp = run_p.clone();
                                    let rs = run_s.clone();
                                    let sk = run_sink.clone();
                                    with_ui_state(|st| st.plugins.run_skill(&rp, &rs, &sk));
                                    window.refresh();
                                },
                            )),
                    ),
                );
            }
            skills_root.child(list)
        }
    }
}

fn render_plugin_install_panel(ui: &PluginsUiState, sink: &ConsoleSink) -> gpui::Div {
    let mut panel = card()
        .border_color(alpha(ACCENT_SKY, 0.42))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Install Plugin"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(filter_pill(
                            "plugin-src-git",
                            "Git Repository",
                            ui.install.source == PluginInstallSource::Git,
                            |_, window, _| {
                                with_ui_state(|s| {
                                    s.plugins.install.source = PluginInstallSource::Git;
                                    s.plugins.install.inspect = PluginInspectState::Idle;
                                });
                                window.refresh();
                            },
                        ))
                        .child(filter_pill(
                            "plugin-src-folder",
                            "Local Folder",
                            ui.install.source == PluginInstallSource::Folder,
                            |_, window, _| {
                                with_ui_state(|s| {
                                    s.plugins.install.source = PluginInstallSource::Folder;
                                    s.plugins.install.inspect = PluginInspectState::Idle;
                                });
                                window.refresh();
                            },
                        )),
                ),
        )
        .child(text_input_box(
            "plugin-install-target",
            Some(if ui.install.source == PluginInstallSource::Git {
                "GIT REPOSITORY URL *"
            } else {
                "LOCAL FOLDER PATH *"
            }),
            &ui.install.target,
            if ui.install.source == PluginInstallSource::Git {
                "https://github.com/org/relie-plugin-example.git"
            } else {
                "C:\\Users\\you\\source\\my-plugin"
            },
            ui.active_field == Some(PluginField::InstallTarget),
            true,
            false,
            |_, window, _| {
                with_ui_state(|s| s.plugins.active_field = Some(PluginField::InstallTarget));
                window.refresh();
            },
        ))
        .child(text_input_box(
            "plugin-install-name",
            Some("CUSTOM PLUGIN NAME (OPTIONAL)"),
            &ui.install.custom_name,
            "Leave blank to use repository or folder name",
            ui.active_field == Some(PluginField::InstallCustomName),
            true,
            false,
            |_, window, _| {
                with_ui_state(|s| s.plugins.active_field = Some(PluginField::InstallCustomName));
                window.refresh();
            },
        ));

    match &ui.install.inspect {
        PluginInspectState::Error(err) => {
            panel = panel.child(banner_box(false, err));
        }
        PluginInspectState::Inspecting => {
            panel = panel.child(banner_box(true, "Inspecting plugin manifest & permissions…"));
        }
        PluginInspectState::Inspected(preview) => {
            let install_sink = sink.clone();
            panel = panel.child(
                sub_panel()
                    .border_color(alpha(ACCENT_AMBER, 0.45))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(ACCENT_AMBER))
                            .child("⚠ Review Capabilities & Permissions"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(TEXT_MUTED))
                            .child("Plugins run scripts on your PC with your user permissions. Only install plugins from sources you trust."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(preview.name.clone()),
                            )
                            .child(match &preview.mention {
                                Some(m) => badge(format!("Requires @{m}"), ACCENT_SKY),
                                None => neutral_badge("No mention gate"),
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!(
                                "{} skill(s) · {} permitted tool(s)",
                                preview.skills.len(),
                                preview.tools.len()
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .child(action_button(
                                "plugin-install-back",
                                "Back",
                                None,
                                false,
                                |_, window, _| {
                                    with_ui_state(|s| {
                                        s.plugins.install.inspect = PluginInspectState::Idle;
                                    });
                                    window.refresh();
                                },
                            ))
                            .child(action_button(
                                "plugin-install-confirm",
                                "Trust & Install Plugin",
                                Some(ACCENT_EMERALD),
                                false,
                                move |_, window, _| {
                                    let sk = install_sink.clone();
                                    with_ui_state(|s| {
                                        let _ = s.plugins.confirm_install(&sk);
                                    });
                                    window.refresh();
                                },
                            )),
                    ),
            );
        }
        PluginInspectState::Idle => {}
    }

    if !matches!(ui.install.inspect, PluginInspectState::Inspected(_)) {
        panel = panel.child(
            div().flex().justify_end().child(action_button(
                "plugin-inspect-btn",
                "Inspect & Review Permissions",
                Some(ACCENT_SKY),
                ui.install.target.trim().is_empty(),
                |_, window, _| {
                    with_ui_state(|s| {
                        if let Ok(action) = s.plugins.begin_inspect() {
                            s.push_action(action);
                        }
                    });
                    window.refresh();
                },
            )),
        );
    }

    panel
}

fn render_plugin_config_panel(
    plugin: &PluginRow,
    ui: &PluginsUiState,
    sink: &ConsoleSink,
) -> gpui::Div {
    let is_drive = plugin.name == "google-drive";
    let mut panel = card()
        .border_color(alpha(ACCENT_SKY, 0.45))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(format!("Configure · {}", plugin.name)),
                )
                .child(action_button(
                    "plugin-cfg-close",
                    "✕ Close",
                    None,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| {
                            s.plugins.config.plugin_name = None;
                            s.plugins.active_field = None;
                        });
                        window.refresh();
                    },
                )),
        );

    if let Some(err) = &ui.config.error {
        panel = panel.child(banner_box(false, err));
    }
    if let Some(ok) = &ui.config.success {
        panel = panel.child(banner_box(true, ok));
    }

    if is_drive {
        let drive = &ui.drive_status;
        panel = panel
            .child(
                sub_panel()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_wrap()
                            .child(badge(
                                if drive.configured {
                                    "✓ OAuth Client Configured"
                                } else {
                                    "OAuth Client Missing"
                                },
                                if drive.configured {
                                    ACCENT_EMERALD
                                } else {
                                    ACCENT_AMBER
                                },
                            ))
                            .child(badge(
                                if drive.signed_in {
                                    "✓ Signed in to Google Drive"
                                } else {
                                    "Signed out"
                                },
                                if drive.signed_in {
                                    ACCENT_EMERALD
                                } else {
                                    TEXT_MUTED
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(TEXT_MUTED))
                            .child("Google Cloud Console → APIs & Services → enable Drive API → Credentials → Create OAuth client (Desktop app) → download JSON."),
                    )
                    .when_some(drive.note.clone(), |d, n| {
                        d.child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(10.5))
                                .text_color(rgb(ACCENT_SKY))
                                .child(n),
                        )
                    }),
            )
            .child(text_input_box(
                "plugin-drive-client-path",
                Some("OAUTH CLIENT JSON PATH"),
                &drive.client_path,
                "C:\\Users\\you\\Downloads\\client_secret.json",
                ui.active_field == Some(PluginField::DriveClientPath),
                true,
                false,
                |_, window, _| {
                    with_ui_state(|s| s.plugins.active_field = Some(PluginField::DriveClientPath));
                    window.refresh();
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(action_button(
                        "plugin-drive-check",
                        "↻ Check Status",
                        None,
                        false,
                        |_, window, _| {
                            with_ui_state(|s| s.push_action(SystemHubAction::LoadDriveStatus));
                            window.refresh();
                        },
                    ))
                    .child(action_button(
                        "plugin-drive-save-client",
                        if drive.configured {
                            "Replace Client JSON"
                        } else {
                            "Save Client JSON"
                        },
                        Some(ACCENT_SKY),
                        false,
                        |_, window, _| {
                            with_ui_state(|s| {
                                if let Ok(act) = s.plugins.drive_save_client() {
                                    s.push_action(act);
                                }
                            });
                            window.refresh();
                        },
                    ))
                    .when(drive.configured && !drive.signed_in, |d| {
                        d.child(action_button(
                            "plugin-drive-login",
                            "Sign in with Google",
                            Some(ACCENT_EMERALD),
                            false,
                            |_, window, _| {
                                with_ui_state(|s| {
                                    let act = s.plugins.drive_login();
                                    s.push_action(act);
                                });
                                window.refresh();
                            },
                        ))
                    })
                    .when(drive.signed_in, |d| {
                        d.child(action_button(
                            "plugin-drive-signout",
                            "Sign out",
                            Some(ACCENT_RED),
                            false,
                            |_, window, _| {
                                with_ui_state(|s| {
                                    let act = s.plugins.drive_sign_out();
                                    s.push_action(act);
                                });
                                window.refresh();
                            },
                        ))
                    }),
            );
        return panel;
    }

    // Generic plugin credential fields editor
    if plugin.configured.unwrap_or(false) {
        let pname_disc = plugin.name.clone();
        let disc_sink = sink.clone();
        panel = panel.child(
            sub_panel()
                .border_color(alpha(ACCENT_EMERALD, 0.35))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(ACCENT_EMERALD))
                        .child("✓ Currently configured"),
                )
                .child(action_button(
                    "plugin-cfg-disconnect",
                    "Disconnect",
                    Some(ACCENT_RED),
                    false,
                    move |_, window, _| {
                        let pn = pname_disc.clone();
                        let sk = disc_sink.clone();
                        with_ui_state(|s| {
                            let act = s.plugins.disconnect_config(&pn, &sk);
                            s.push_action(act);
                        });
                        window.refresh();
                    },
                )),
        );
    }

    for field in &plugin.config_fields {
        let val = ui
            .config
            .values
            .get(&field.name)
            .map(String::as_str)
            .unwrap_or("");
        let label = if field.required {
            format!("{} *", field.label.to_ascii_uppercase())
        } else {
            field.label.to_ascii_uppercase()
        };
        let is_secret = field
            .field_type
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("password"));
        let fname = field.name.clone();
        let focused = ui.active_field == Some(PluginField::ConfigField(field.name.clone()));

        panel = panel
            .child(text_input_box(
                SharedString::from(format!("plugin-cfg-field-{}", field.name)),
                Some(&label),
                val,
                field.placeholder.as_deref().unwrap_or(""),
                focused,
                true,
                is_secret,
                move |_, window, _| {
                    let f = fname.clone();
                    with_ui_state(|s| s.plugins.active_field = Some(PluginField::ConfigField(f)));
                    window.refresh();
                },
            ))
            .when_some(field.help.clone(), |d, h| {
                d.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(rgb(TEXT_FAINT))
                        .child(h),
                )
            });
    }

    let save_plugin = plugin.clone();
    let save_sink = sink.clone();
    panel.child(
        div().flex().justify_end().gap(px(6.0)).child(action_button(
            "plugin-cfg-save",
            "Test & Save",
            Some(ACCENT_EMERALD),
            false,
            move |_, window, _| {
                let p = save_plugin.clone();
                let sk = save_sink.clone();
                with_ui_state(|s| {
                    if let Ok(act) = s.plugins.save_config(&p, &sk) {
                        s.push_action(act);
                    }
                });
                window.refresh();
            },
        )),
    )
}

// ───────────────────────────── 3. MCPS HUB ─────────────────────────────

/// Renders the MCP Servers hub (`ConsoleTab::Mcps`).
pub fn render_mcps(model: &ConsoleModel, sink: &ConsoleSink, ui: &McpsUiState) -> gpui::Div {
    let all_servers = &model.system.mcps.servers;
    let visible = ui.visible_servers(all_servers);
    let sources = McpsUiState::available_sources(all_servers);
    let duplicate = ui.draft.duplicate_conflict(all_servers);

    let add_btn = action_button(
        "mcps-toggle-add",
        if ui.form_open { "✕ Cancel" } else { "+ Add MCP" },
        Some(if ui.form_open { TEXT_MUTED } else { ACCENT_AMBER }),
        false,
        |_, window, _| {
            with_ui_state(|s| {
                s.mcps.form_open = !s.mcps.form_open;
                s.mcps.error = None;
                s.mcps.active_field = s.mcps.form_open.then_some(McpField::Name);
            });
            window.refresh();
        },
    );

    let mut root = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(hub_header(
            "MCP Servers",
            "Unified Model Context Protocol servers across Claude, AGY & Relie.",
            Some(format!("{} server(s)", all_servers.len())),
            ConsoleTab::Mcps,
            sink,
            Some(add_btn),
        ));

    if let Some((ok, msg)) = &ui.banner {
        root = root.child(banner_box(*ok, msg));
    }

    // Add MCP Form
    if ui.form_open {
        let servers_snapshot = all_servers.clone();
        let submit_sink = sink.clone();

        let mut transport_row = div().flex().items_center().gap(px(6.0));
        for &tr in McpTransport::ALL {
            transport_row = transport_row.child(filter_pill(
                SharedString::from(format!("mcp-tr-{}", tr.as_str())),
                tr.label(),
                ui.draft.transport == tr,
                move |_, window, _| {
                    with_ui_state(|s| s.mcps.draft.transport = tr);
                    window.refresh();
                },
            ));
        }

        let mut form = card()
            .border_color(alpha(ACCENT_SKY, 0.4))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Add MCP Server"),
                    )
                    .child(transport_row),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_MUTED))
                    .child("Registers into workspace/secrets/mcp.json and shares with Claude & AGY via @mention."),
            );

        if let Some(conflict) = &duplicate {
            form = form.child(
                sub_panel()
                    .border_color(alpha(ACCENT_AMBER, 0.5))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(ACCENT_AMBER))
                            .child(format!("⚠ Duplicate Detected: {conflict}")),
                    ),
            );
        }
        if let Some(err) = &ui.error {
            form = form.child(banner_box(false, err));
        }

        form = form.child(text_input_box(
            "mcp-input-name",
            Some("SERVER NAME *"),
            &ui.draft.name,
            "e.g. github, filesystem, brave-search",
            ui.active_field == Some(McpField::Name),
            true,
            false,
            |_, window, _| {
                with_ui_state(|s| s.mcps.active_field = Some(McpField::Name));
                window.refresh();
            },
        ));

        if ui.draft.transport == McpTransport::Stdio {
            form = form
                .child(text_input_box(
                    "mcp-input-cmd",
                    Some("COMMAND / EXECUTABLE *"),
                    &ui.draft.command,
                    "e.g. npx, python, node, docker",
                    ui.active_field == Some(McpField::Command),
                    true,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.mcps.active_field = Some(McpField::Command));
                        window.refresh();
                    },
                ))
                .child(text_input_box(
                    "mcp-input-args",
                    Some("ARGUMENTS (SPACE-SEPARATED)"),
                    &ui.draft.args_str,
                    "e.g. -y @modelcontextprotocol/server-github",
                    ui.active_field == Some(McpField::Args),
                    true,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.mcps.active_field = Some(McpField::Args));
                        window.refresh();
                    },
                ))
                .child(text_input_box(
                    "mcp-input-env",
                    Some("ENVIRONMENT VARIABLES (KEY=VALUE, ONE PER LINE)"),
                    &ui.draft.env_lines,
                    "GITHUB_PERSONAL_ACCESS_TOKEN=ghp_...",
                    ui.active_field == Some(McpField::EnvLines),
                    true,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.mcps.active_field = Some(McpField::EnvLines));
                        window.refresh();
                    },
                ));
        } else {
            form = form
                .child(text_input_box(
                    "mcp-input-url",
                    Some("ENDPOINT URL *"),
                    &ui.draft.url,
                    "https://mcp.company.com/v1",
                    ui.active_field == Some(McpField::Url),
                    true,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.mcps.active_field = Some(McpField::Url));
                        window.refresh();
                    },
                ))
                .child(text_input_box(
                    "mcp-input-headers",
                    Some("HTTP HEADERS (HEADER: VALUE, ONE PER LINE)"),
                    &ui.draft.header_lines,
                    "Authorization: Bearer my-api-key",
                    ui.active_field == Some(McpField::HeaderLines),
                    true,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.mcps.active_field = Some(McpField::HeaderLines));
                        window.refresh();
                    },
                ));
        }

        form = form
            .child(text_input_box(
                "mcp-input-desc",
                Some("DESCRIPTION (OPTIONAL)"),
                &ui.draft.description,
                "Short note about what tools this server provides",
                ui.active_field == Some(McpField::Description),
                false,
                false,
                |_, window, _| {
                    with_ui_state(|s| s.mcps.active_field = Some(McpField::Description));
                    window.refresh();
                },
            ))
            .child(
                div().flex().justify_end().gap(px(6.0)).child(action_button(
                    "mcp-submit",
                    "Save MCP Server",
                    Some(ACCENT_EMERALD),
                    ui.draft.name.trim().is_empty() || duplicate.is_some(),
                    move |_, window, _| {
                        let srv = servers_snapshot.clone();
                        let sk = submit_sink.clone();
                        with_ui_state(|s| {
                            if let Ok(act) = s.mcps.submit(&srv, &sk) {
                                s.push_action(act);
                            }
                        });
                        window.refresh();
                    },
                )),
            );

        root = root.child(form);
    }

    // Search + Source filter pills
    let mut source_row = div().flex().items_center().flex_wrap().gap(px(6.0)).child(
        filter_pill(
            "mcp-src-all",
            "All sources",
            ui.source_filter.is_none(),
            |_, window, _| {
                with_ui_state(|s| s.mcps.source_filter = None);
                window.refresh();
            },
        ),
    );
    for src in sources {
        let active = ui
            .source_filter
            .as_deref()
            .is_some_and(|x| x.eq_ignore_ascii_case(&src));
        let src_click = src.clone();
        source_row = source_row.child(filter_pill(
            SharedString::from(format!("mcp-src-{src}")),
            src,
            active,
            move |_, window, _| {
                let picked = src_click.clone();
                with_ui_state(|s| s.mcps.source_filter = Some(picked));
                window.refresh();
            },
        ));
    }

    root = root
        .child(text_input_box(
            "mcp-search",
            None,
            &ui.search,
            "Filter MCP servers by name, @alias, transport, or command…",
            ui.active_field == Some(McpField::Search),
            false,
            false,
            |_, window, _| {
                with_ui_state(|s| s.mcps.active_field = Some(McpField::Search));
                window.refresh();
            },
        ))
        .child(source_row);

    if visible.is_empty() {
        return root.child(
            card().items_center().py(px(18.0)).child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_FAINT))
                    .child("No MCP servers match the current filter."),
            ),
        );
    }

    let mut list = div().w_full().flex().flex_col().gap(px(8.0));
    for s in visible {
        let confirming = ui.confirm_delete.as_deref() == Some(s.name.as_str());
        let src_col = match s.source.as_str() {
            "relie" => ACCENT_AMBER,
            "claude" => ACCENT_PURPLE,
            "claude.ai" => ACCENT_INDIGO,
            _ => ACCENT_SKY,
        };
        let endpoint = if s.server_type.eq_ignore_ascii_case("stdio") {
            s.command.as_deref().map(|c| {
                format!("{c} {}", s.args.join(" ")).trim().to_string()
            })
        } else {
            s.url.clone()
        };

        let s_del = s.clone();
        let del_sink = sink.clone();
        let s_name_del = s.name.clone();

        let mut right_actions = div().flex_none().flex().items_center().gap(px(4.0));
        if s.read_only {
            right_actions = right_actions.child(neutral_badge(format!("read-only ({})", s.source)));
        } else if confirming {
            right_actions = right_actions
                .child(action_button(
                    SharedString::from(format!("mcp-del-yes-{}", s.name)),
                    "Confirm",
                    Some(ACCENT_RED),
                    false,
                    move |_, window, _| {
                        let srv = s_del.clone();
                        let sk = del_sink.clone();
                        with_ui_state(|st| {
                            let _ = st.mcps.delete_server(&srv, &sk);
                        });
                        window.refresh();
                    },
                ))
                .child(action_button(
                    SharedString::from(format!("mcp-del-no-{}", s.name)),
                    "No",
                    None,
                    false,
                    |_, window, _| {
                        with_ui_state(|st| st.mcps.confirm_delete = None);
                        window.refresh();
                    },
                ));
        } else {
            right_actions = right_actions.child(action_button(
                SharedString::from(format!("mcp-del-{}", s.name)),
                "Delete",
                Some(ACCENT_RED),
                false,
                move |_, window, _| {
                    let n = s_name_del.clone();
                    with_ui_state(|st| st.mcps.confirm_delete = Some(n));
                    window.refresh();
                },
            ));
        }

        let item = card()
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(s.name.clone()),
                                    )
                                    .child(badge(format!("@{}", s.alias), ACCENT_SKY))
                                    .child(badge(s.source.clone(), src_col))
                                    .child(neutral_badge(s.server_type.clone())),
                            )
                            .when_some(s.description.clone(), |d, desc| {
                                d.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(desc),
                                )
                            }),
                    )
                    .child(right_actions),
            )
            .when_some(endpoint, |d, ep| {
                d.child(
                    sub_panel().child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(11.0))
                            .text_color(rgb(TEXT_BODY))
                            .child(ep),
                    ),
                )
            });

        list = list.child(item);
    }

    root.child(list)
}

// ───────────────────────────── 4. MEMORIES HUB ─────────────────────────────

/// Renders the Persistent Memories hub (`ConsoleTab::Memories`).
pub fn render_memories(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &MemoriesUiState,
) -> gpui::Div {
    let all_memories = &model.work.memories.memories;
    let visible = ui.visible_memories(all_memories);
    let budget = MemoriesUiState::budget(all_memories);
    let projects = MemoriesUiState::available_projects(&model.work.projects.projects, all_memories);
    let kinds = MemoriesUiState::available_kinds(all_memories);

    let remember_btn = action_button(
        "mem-toggle-create",
        if ui.form_open { "✕ Cancel" } else { "+ Remember" },
        Some(if ui.form_open { TEXT_MUTED } else { ACCENT_AMBER }),
        false,
        |_, window, _| {
            with_ui_state(|s| {
                s.memories.form_open = !s.memories.form_open;
                s.memories.error = None;
                s.memories.active_field = s
                    .memories
                    .form_open
                    .then_some(MemoryField::CreateKey);
            });
            window.refresh();
        },
    );

    let budget_col = if budget.over_budget {
        ACCENT_RED
    } else if budget.near_budget {
        ACCENT_AMBER
    } else {
        ACCENT_SKY
    };

    let mut root = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(hub_header(
            "Persistent Memories",
            "Durable preferences, gotchas, facts, and user context injected into agent sessions.",
            Some(format!("{} item(s)", all_memories.len())),
            ConsoleTab::Memories,
            sink,
            Some(remember_btn),
        ))
        // Prompt Injection Budget Bar
        .child(
            card()
                .py(px(9.0))
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(TEXT_MUTED))
                                .child("Prompt injection budget"),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(budget_col))
                                .child(format!("{} / {}", budget.chars, budget.max_chars)),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .bg(alpha(BG_PANEL, 0.9))
                        .border_1()
                        .border_color(alpha(BORDER_SUBTLE, 0.16))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(budget.percent as f32 / 100.0))
                                .rounded_full()
                                .bg(rgb(budget_col)),
                        ),
                )
                .when(budget.over_budget, |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(ACCENT_RED))
                            .child(format!(
                                "Exceeds {MEMORIES_MAX_CHARS}-char cap — prune stale entries or move multi-step workflows to skills."
                            )),
                    )
                }),
        );

    if let Some(err) = &ui.error {
        root = root.child(banner_box(false, err));
    } else if let Some(note) = &ui.notice {
        root = root.child(banner_box(true, note));
    }

    // Create (+ Remember) Form
    if ui.form_open {
        let save_sink = sink.clone();
        let mut kind_pills = div().flex().items_center().flex_wrap().gap(px(4.0));
        for &k in DEFAULT_MEMORY_KINDS {
            kind_pills = kind_pills.child(filter_pill(
                SharedString::from(format!("mem-new-kind-{k}")),
                capitalize_first(k),
                ui.draft.kind.eq_ignore_ascii_case(k),
                move |_, window, _| {
                    with_ui_state(|s| s.memories.draft.kind = k.to_string());
                    window.refresh();
                },
            ));
        }

        let mut form = card()
            .border_color(alpha(ACCENT_SKY, 0.42))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(div().flex_1().child(text_input_box(
                        "mem-new-key",
                        Some("KEY *"),
                        &ui.draft.key,
                        "e.g. pkg-manager, api-port",
                        ui.active_field == Some(MemoryField::CreateKey),
                        true,
                        false,
                        |_, window, _| {
                            with_ui_state(|s| s.memories.active_field = Some(MemoryField::CreateKey));
                            window.refresh();
                        },
                    )))
                    .child(div().flex_1().child(text_input_box(
                        "mem-new-project",
                        Some("PROJECT (BLANK = GLOBAL)"),
                        &ui.draft.project,
                        "Global or project name",
                        ui.active_field == Some(MemoryField::CreateProject),
                        false,
                        false,
                        |_, window, _| {
                            with_ui_state(|s| {
                                s.memories.active_field = Some(MemoryField::CreateProject);
                            });
                            window.refresh();
                        },
                    ))),
            )
            .child(kind_pills)
            .child(text_input_box(
                "mem-new-content",
                Some("CONTENT *"),
                &ui.draft.content,
                "One crisp sentence (aim for <= 120 chars)…",
                ui.active_field == Some(MemoryField::CreateContent),
                false,
                false,
                |_, window, _| {
                    with_ui_state(|s| s.memories.active_field = Some(MemoryField::CreateContent));
                    window.refresh();
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.0))
                            .text_color(rgb(TEXT_FAINT))
                            .child(format!(
                                "{} chars · {}",
                                ui.draft.content.trim().len(),
                                non_empty_trimmed(&ui.draft.project)
                                    .map(|p| format!("Project: {p}"))
                                    .unwrap_or_else(|| "Global".to_string())
                            )),
                    )
                    .child(action_button(
                        "mem-new-save",
                        "Save Memory",
                        Some(ACCENT_EMERALD),
                        ui.draft.key.trim().is_empty() || ui.draft.content.trim().is_empty(),
                        move |_, window, _| {
                            let sk = save_sink.clone();
                            with_ui_state(|s| {
                                let _ = s.memories.submit_create(&sk);
                            });
                            window.refresh();
                        },
                    )),
            );

        if !projects.is_empty() {
            let mut proj_picks = div().flex().items_center().flex_wrap().gap(px(4.0)).child(
                filter_pill(
                    "mem-new-proj-global",
                    "Global",
                    ui.draft.project.trim().is_empty(),
                    |_, window, _| {
                        with_ui_state(|s| s.memories.draft.project.clear());
                        window.refresh();
                    },
                ),
            );
            for p in projects.iter().take(6) {
                let p_val = p.clone();
                proj_picks = proj_picks.child(filter_pill(
                    SharedString::from(format!("mem-new-proj-{p}")),
                    p.clone(),
                    ui.draft.project.trim().eq_ignore_ascii_case(p),
                    move |_, window, _| {
                        let picked = p_val.clone();
                        with_ui_state(|s| s.memories.draft.project = picked);
                        window.refresh();
                    },
                ));
            }
            form = form.child(proj_picks);
        }

        root = root.child(form);
    }

    // Search + Scope (Project) filter + Kind filter
    let mut scope_row = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(5.0))
        .child(filter_pill(
            "mem-scope-all",
            "All scopes",
            ui.scope_filter == MemoryScopeFilter::All,
            |_, window, _| {
                with_ui_state(|s| s.memories.scope_filter = MemoryScopeFilter::All);
                window.refresh();
            },
        ))
        .child(filter_pill(
            "mem-scope-global",
            "Global",
            ui.scope_filter == MemoryScopeFilter::Global,
            |_, window, _| {
                with_ui_state(|s| s.memories.scope_filter = MemoryScopeFilter::Global);
                window.refresh();
            },
        ));

    for proj in &projects {
        let active = matches!(&ui.scope_filter, MemoryScopeFilter::Project(p) if p.eq_ignore_ascii_case(proj));
        let proj_click = proj.clone();
        scope_row = scope_row.child(filter_pill(
            SharedString::from(format!("mem-scope-proj-{proj}")),
            proj.clone(),
            active,
            move |_, window, _| {
                let picked = proj_click.clone();
                with_ui_state(|s| s.memories.scope_filter = MemoryScopeFilter::Project(picked));
                window.refresh();
            },
        ));
    }

    let mut kind_row = div().flex().items_center().flex_wrap().gap(px(5.0));
    for k in kinds {
        let active = ui.kind_filter.eq_ignore_ascii_case(&k);
        let k_click = k.clone();
        kind_row = kind_row.child(filter_pill(
            SharedString::from(format!("mem-kind-{k}")),
            capitalize_first(&k),
            active,
            move |_, window, _| {
                let picked = k_click.clone();
                with_ui_state(|s| s.memories.kind_filter = picked);
                window.refresh();
            },
        ));
    }

    let curate_sink = sink.clone();
    root = root
        .child(text_input_box(
            "mem-search",
            None,
            &ui.search,
            "Search key, content, project, or session…",
            ui.active_field == Some(MemoryField::Search),
            false,
            false,
            |_, window, _| {
                with_ui_state(|s| s.memories.active_field = Some(MemoryField::Search));
                window.refresh();
            },
        ))
        .child(scope_row)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.0))
                .child(kind_row)
                .child(action_button(
                    "mem-curate",
                    "✦ Curate with agent",
                    Some(ACCENT_SKY),
                    false,
                    move |_, window, _| {
                        curate_sink.emit(ConsoleEvent::CreateSession {
                            prompt: "Review and consolidate persistent memories: remove duplicates, clarify stale facts, and keep total prompt size within 2,400 chars.".to_string(),
                            engine: None,
                            project: None,
                            goal_id: None,
                        });
                        window.refresh();
                    },
                )),
        );

    if visible.is_empty() {
        let empty = if all_memories.is_empty() {
            "No persistent memories yet. Click + Remember above or let agents save facts as they work."
        } else {
            "No memories match the current filter."
        };
        return root.child(
            card().items_center().py(px(18.0)).child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_FAINT))
                    .child(empty),
            ),
        );
    }

    let mut list = div().w_full().flex().flex_col().gap(px(8.0));
    for m in visible {
        let is_editing = ui.editing_id.as_deref() == Some(m.id.as_str());
        let confirming = ui.confirm_delete.as_deref() == Some(m.id.as_str());

        if is_editing {
            let orig = m.clone();
            let save_sink = sink.clone();
            let mut edit_kinds = div().flex().items_center().flex_wrap().gap(px(4.0));
            for &k in DEFAULT_MEMORY_KINDS {
                edit_kinds = edit_kinds.child(filter_pill(
                    SharedString::from(format!("mem-edit-kind-{}-{k}", m.id)),
                    capitalize_first(k),
                    ui.edit_draft.kind.eq_ignore_ascii_case(k),
                    move |_, window, _| {
                        with_ui_state(|s| s.memories.edit_draft.kind = k.to_string());
                        window.refresh();
                    },
                ));
            }
            list = list.child(
                card()
                    .border_color(alpha(ACCENT_SKY, 0.45))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(div().flex_1().child(text_input_box(
                                SharedString::from(format!("mem-edit-key-{}", m.id)),
                                Some("KEY *"),
                                &ui.edit_draft.key,
                                "key",
                                ui.active_field == Some(MemoryField::EditKey),
                                true,
                                false,
                                |_, window, _| {
                                    with_ui_state(|s| {
                                        s.memories.active_field = Some(MemoryField::EditKey);
                                    });
                                    window.refresh();
                                },
                            )))
                            .child(div().flex_1().child(text_input_box(
                                SharedString::from(format!("mem-edit-proj-{}", m.id)),
                                Some("PROJECT (BLANK = GLOBAL)"),
                                &ui.edit_draft.project,
                                "Global",
                                ui.active_field == Some(MemoryField::EditProject),
                                false,
                                false,
                                |_, window, _| {
                                    with_ui_state(|s| {
                                        s.memories.active_field = Some(MemoryField::EditProject);
                                    });
                                    window.refresh();
                                },
                            ))),
                    )
                    .child(edit_kinds)
                    .child(text_input_box(
                        SharedString::from(format!("mem-edit-content-{}", m.id)),
                        Some("CONTENT *"),
                        &ui.edit_draft.content,
                        "Content…",
                        ui.active_field == Some(MemoryField::EditContent),
                        false,
                        false,
                        |_, window, _| {
                            with_ui_state(|s| {
                                s.memories.active_field = Some(MemoryField::EditContent);
                            });
                            window.refresh();
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .child(action_button(
                                SharedString::from(format!("mem-edit-cancel-{}", m.id)),
                                "Cancel",
                                None,
                                false,
                                |_, window, _| {
                                    with_ui_state(|s| {
                                        s.memories.editing_id = None;
                                        s.memories.active_field = None;
                                    });
                                    window.refresh();
                                },
                            ))
                            .child(action_button(
                                SharedString::from(format!("mem-edit-save-{}", m.id)),
                                "Save",
                                Some(ACCENT_EMERALD),
                                ui.edit_draft.key.trim().is_empty()
                                    || ui.edit_draft.content.trim().is_empty(),
                                move |_, window, _| {
                                    let o = orig.clone();
                                    let sk = save_sink.clone();
                                    with_ui_state(|s| {
                                        if let Ok(act) = s.memories.submit_edit(&o, &sk) {
                                            s.push_action(act);
                                        }
                                    });
                                    window.refresh();
                                },
                            )),
                    ),
            );
            continue;
        }

        let m_edit = m.clone();
        let m_id_del = m.id.clone();
        let m_id_yes = m.id.clone();
        let del_sink = sink.clone();
        let kind_lbl = if m.kind.trim().is_empty() {
            "memory".to_string()
        } else {
            m.kind.clone()
        };

        let mut right = div().flex_none().flex().items_center().gap(px(4.0)).child(
            action_button(
                SharedString::from(format!("mem-edit-{}", m.id)),
                "Edit",
                None,
                false,
                move |_, window, _| {
                    let row = m_edit.clone();
                    with_ui_state(|s| s.memories.start_edit(&row));
                    window.refresh();
                },
            ),
        );

        if confirming {
            right = right
                .child(action_button(
                    SharedString::from(format!("mem-del-yes-{}", m.id)),
                    "Confirm",
                    Some(ACCENT_RED),
                    false,
                    move |_, window, _| {
                        let id = m_id_yes.clone();
                        let sk = del_sink.clone();
                        with_ui_state(|s| s.memories.delete_memory(&id, &sk));
                        window.refresh();
                    },
                ))
                .child(action_button(
                    SharedString::from(format!("mem-del-no-{}", m.id)),
                    "No",
                    None,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.memories.confirm_delete = None);
                        window.refresh();
                    },
                ));
        } else {
            right = right.child(action_button(
                SharedString::from(format!("mem-del-{}", m.id)),
                "Delete",
                Some(ACCENT_RED),
                false,
                move |_, window, _| {
                    let id = m_id_del.clone();
                    with_ui_state(|s| s.memories.confirm_delete = Some(id));
                    window.refresh();
                },
            ));
        }

        let stamp = m.updated_at.as_deref().or(m.created_at.as_deref());
        list = list.child(
            card()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .when(!m.key.trim().is_empty(), |d| {
                                    d.child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(m.key.clone()),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(TEXT_BODY))
                                        .child(m.content.clone()),
                                ),
                        )
                        .child(right),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(5.0))
                        .child(badge(kind_lbl, ACCENT_SKY))
                        .child(match m.project.as_deref().filter(|p| !p.trim().is_empty()) {
                            Some(proj) => badge(proj.to_string(), ACCENT_AMBER),
                            None => neutral_badge("Global"),
                        })
                        .when_some(m.source_session.clone(), |d, sess| {
                            d.child(neutral_badge(format!("session:{sess}")))
                        })
                        .when_some(stamp, |d, ts| {
                            d.child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.0))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(format!("· {ts}")),
                            )
                        }),
                ),
        );
    }

    root.child(list)
}

// ───────────────────────────── 5. ROUTINES HUB ─────────────────────────────

/// Renders the Voice Routines hub (`ConsoleTab::Routines`).
pub fn render_routines(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &RoutinesUiState,
) -> gpui::Div {
    let all_routines = &model.work.routines.routines;
    let visible = ui.visible_routines(all_routines);

    let mut root = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(hub_header(
            "Voice Routines",
            "Deterministic tool macros saved from recent actions and replayed with zero LLM cost.",
            Some(format!("{} routine(s)", all_routines.len())),
            ConsoleTab::Routines,
            sink,
            None,
        ));

    if let Some(note) = &ui.notice {
        root = root.child(banner_box(true, note));
    }

    if !all_routines.is_empty() {
        root = root.child(text_input_box(
            "routines-search",
            None,
            &ui.search,
            "Filter routines by name or tool…",
            ui.search_focused,
            false,
            false,
            |_, window, _| {
                with_ui_state(|s| s.routines.search_focused = true);
                window.refresh();
            },
        ));
    }

    if visible.is_empty() {
        let ask_sink = sink.clone();
        let empty_msg = if all_routines.is_empty() {
            "No saved routines yet. Perform a sequence of actions in Talk mode and say \"save routine morning\" to record one."
        } else {
            "No routines match the current filter."
        };
        return root.child(
            card()
                .items_center()
                .py(px(20.0))
                .child(div().text_size(px(12.0)).text_color(rgb(TEXT_MUTED)).child(empty_msg))
                .when(all_routines.is_empty(), |d| {
                    d.child(action_button(
                        "routines-ask-agent",
                        "⚡ Ask agent to save a routine",
                        Some(ACCENT_SKY),
                        false,
                        move |_, window, _| {
                            ask_sink.emit(ConsoleEvent::CreateSession {
                                prompt: "Help me create a voice routine using the voice_routine tool from my recent actions.".to_string(),
                                engine: None,
                                project: None,
                                goal_id: None,
                            });
                            window.refresh();
                        },
                    ))
                }),
        );
    }

    let mut list = div().w_full().flex().flex_col().gap(px(8.0));
    for r in visible {
        let is_expanded = ui.expanded.contains(&r.name);
        let is_running = model.work.routines.running_name.as_deref() == Some(r.name.as_str())
            || ui.running_name.as_deref() == Some(r.name.as_str());
        let confirming = ui.confirm_delete.as_deref() == Some(r.name.as_str());

        let r_name_exp = r.name.clone();
        let r_name_run = r.name.clone();
        let run_sink = sink.clone();
        let r_name_del = r.name.clone();
        let r_name_yes = r.name.clone();
        let del_sink = sink.clone();

        let mut right = div().flex_none().flex().items_center().gap(px(5.0)).child(
            action_button(
                SharedString::from(format!("routine-run-{}", r.name)),
                if is_running { "Running…" } else { "▶ Run" },
                Some(ACCENT_EMERALD),
                is_running,
                move |_, window, _| {
                    let name = r_name_run.clone();
                    let sk = run_sink.clone();
                    with_ui_state(|s| s.routines.run_routine(&name, &sk));
                    window.refresh();
                },
            ),
        );

        if confirming {
            right = right
                .child(action_button(
                    SharedString::from(format!("routine-del-yes-{}", r.name)),
                    "Confirm",
                    Some(ACCENT_RED),
                    false,
                    move |_, window, _| {
                        let name = r_name_yes.clone();
                        let sk = del_sink.clone();
                        with_ui_state(|s| s.routines.delete_routine(&name, &sk));
                        window.refresh();
                    },
                ))
                .child(action_button(
                    SharedString::from(format!("routine-del-no-{}", r.name)),
                    "No",
                    None,
                    false,
                    |_, window, _| {
                        with_ui_state(|s| s.routines.confirm_delete = None);
                        window.refresh();
                    },
                ));
        } else {
            right = right.child(action_button(
                SharedString::from(format!("routine-del-{}", r.name)),
                "Delete",
                Some(ACCENT_RED),
                is_running,
                move |_, window, _| {
                    let name = r_name_del.clone();
                    with_ui_state(|s| s.routines.confirm_delete = Some(name));
                    window.refresh();
                },
            ));
        }

        let mut item = card().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .id(SharedString::from(format!("routine-toggle-{}", r.name)))
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(alpha(0xFFFFFF, 0.05)))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .on_click(move |_, window, _| {
                            let name = r_name_exp.clone();
                            with_ui_state(|s| s.routines.toggle_expand(&name));
                            window.refresh();
                        })
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(rgb(TEXT_MUTED))
                                .child(if is_expanded { "▾" } else { "▸" }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(TEXT_PRIMARY))
                                                .child(r.name.clone()),
                                        )
                                        .child(neutral_badge(format!(
                                            "{} {}",
                                            r.steps.len(),
                                            if r.steps.len() == 1 { "step" } else { "steps" }
                                        )))
                                        .child(badge(
                                            format!(
                                                "{} {}",
                                                r.run_count,
                                                if r.run_count == 1 { "run" } else { "runs" }
                                            ),
                                            ACCENT_AMBER,
                                        )),
                                )
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(10.5))
                                        .text_color(rgb(TEXT_FAINT))
                                        .child(format!(
                                            "Last run: {}",
                                            r.last_run_at.as_deref().unwrap_or("Never")
                                        )),
                                ),
                        ),
                )
                .child(right),
        );

        if is_expanded {
            let mut steps_el = sub_panel().child(
                div()
                    .font_family("Consolas")
                    .text_size(px(10.0))
                    .text_color(rgb(TEXT_FAINT))
                    .child(format!("STEPS ({})", r.steps.len())),
            );
            for (idx, step) in r.steps.iter().enumerate() {
                let args = if step.args_json.trim().is_empty() {
                    "{}".to_string()
                } else {
                    step.args_json.clone()
                };
                steps_el = steps_el.child(
                    div()
                        .rounded(px(8.0))
                        .bg(alpha(0xFFFFFF, 0.03))
                        .border_1()
                        .border_color(alpha(BORDER_SUBTLE, 0.14))
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(10.0))
                                        .text_color(rgb(TEXT_FAINT))
                                        .child(format!("#{}", idx + 1)),
                                )
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(ACCENT_SKY))
                                        .child(step.tool.clone()),
                                ),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(10.5))
                                .text_color(rgb(TEXT_MUTED))
                                .child(args),
                        ),
                );
            }
            item = item.child(steps_el);
        }

        list = list.child(item);
    }

    root.child(list)
}

// ───────────────────────────── 6. CORE INFO HUB ─────────────────────────────

/// Renders the Core Info hub (`ConsoleTab::CoreBrain`).
pub fn render_core_info(model: &ConsoleModel, sink: &ConsoleSink) -> gpui::Div {
    let snap = CoreInfoSnapshot::from_model(model);

    let stat_tile = |label: &str, value: String, accent: u32| -> gpui::Div {
        div()
            .flex_1()
            .min_w(px(140.0))
            .rounded(px(10.0))
            .bg(alpha(BG_CARD, 0.9))
            .border_1()
            .border_color(alpha(BORDER_SUBTLE, 0.16))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(10.0))
                    .text_color(rgb(TEXT_FAINT))
                    .child(label.to_string()),
            )
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(14.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(accent))
                    .child(value),
            )
    };

    // Quick-jump hub cards for all 12 hubs (excluding CoreBrain itself)
    let mut hub_grid = div().w_full().flex().flex_wrap().gap(px(8.0));
    for &tab in ConsoleTab::ALL.iter().filter(|&&t| t != ConsoleTab::CoreBrain) {
        let count = model.hub_count(tab);
        let jump_sink = sink.clone();
        let hint = tab.shortcut_key().map(|c| c.to_string());
        hub_grid = hub_grid.child(
            div()
                .id(SharedString::from(format!("core-jump-{}", tab.id())))
                .min_w(px(160.0))
                .flex_1()
                .rounded(px(10.0))
                .bg(alpha(BG_CARD, 0.9))
                .border_1()
                .border_color(alpha(BORDER_SUBTLE, 0.18))
                .p(px(10.0))
                .cursor_pointer()
                .hover(|s| {
                    s.border_color(alpha(ACCENT_SKY, 0.55))
                        .bg(alpha(ACCENT_SKY, 0.08))
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .on_click(move |_, window, _| {
                    jump_sink.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Hub(tab)));
                    window.refresh();
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(hint, |d, k| {
                            d.child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.0))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(k),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(tab.label()),
                        ),
                )
                .when_some(count, |d, c| d.child(badge(c.to_string(), ACCENT_SKY))),
        );
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(hub_header(
            "Core Info",
            "Relie Autonomous Engine architecture, live runtime telemetry, and module launcher.",
            Some(format!("v{}", snap.server_version)),
            ConsoleTab::CoreBrain,
            sink,
            None,
        ))
        // Architecture overview card
        .child(
            card()
                .border_color(alpha(ACCENT_SKY, 0.3))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_SKY))
                        .child("✦ RELIE AUTONOMOUS ENGINE ARCHITECTURE"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_BODY))
                        .child("Every prompt hires an agent (claude -p or agy) that works inside workspace/ at its own project sector. Several can run concurrently; click a radar target or project desk to read its Living Context (next/<Project>.md), answer A/B/C decision gates, or steer it directly."),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(TEXT_MUTED))
                        .child("Sessions, the Library FTS5 index, and spaced-repetition flashcards live in workspace/relie.db, served by the Rust server (relie/server)."),
                )
                .child(
                    sub_panel()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(10.5))
                                .text_color(rgb(TEXT_FAINT))
                                .child("WORKSPACE"),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(11.0))
                                .text_color(rgb(TEXT_PRIMARY))
                                .truncate()
                                .child(snap.workspace),
                        ),
                ),
        )
        // Runtime telemetry grid
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(stat_tile(
                    "OPEN SESSIONS",
                    snap.open_sessions.to_string(),
                    ACCENT_SKY,
                ))
                .child(stat_tile(
                    "ACTIVE GOALS",
                    snap.active_goals.to_string(),
                    ACCENT_AMBER,
                ))
                .child(stat_tile(
                    "LIBRARY DOCS",
                    snap.documents.to_string(),
                    ACCENT_EMERALD,
                ))
                .child(stat_tile(
                    "CLOSED SESSIONS",
                    snap.closed_sessions.to_string(),
                    TEXT_MUTED,
                ))
                .child(stat_tile(
                    "PLUGINS (ACTIVE/TOTAL)",
                    format!("{}/{}", snap.active_plugins, snap.total_plugins),
                    ACCENT_EMERALD,
                ))
                .child(stat_tile("MCP SERVERS", snap.mcps.to_string(), ACCENT_PURPLE))
                .child(stat_tile(
                    "JOBS (ENABLED/TOTAL)",
                    format!("{}/{}", snap.enabled_jobs, snap.total_jobs),
                    ACCENT_AMBER,
                ))
                .child(stat_tile(
                    "MEMORIES / ROUTINES",
                    format!("{} / {}", snap.memories, snap.routines),
                    ACCENT_SKY,
                )),
        )
        // Module quick-jump grid
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .text_color(rgb(TEXT_FAINT))
                        .child("SYSTEM MODULES"),
                )
                .child(hub_grid),
        )
}

// ───────────────────────────── text helpers ─────────────────────────────

fn non_empty_trimmed(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

// ───────────────────────────── unit tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::model::{
        ConsoleCommand, CoreInfoState, GoalStatus, GoalSummary, PluginConfigField, PluginToolRow,
        RoutineStepRow, SessionSummary,
    };

    fn sample_job(id: i64, name: &str, enabled: bool, approved: bool) -> JobRow {
        JobRow {
            id,
            name: name.to_string(),
            project: Some("Engineering".to_string()),
            kind: JobKind::Tool,
            tool: Some("jira-api.ps1".to_string()),
            args: vec!["pull".into(), "-Project".into(), "ENG".into()],
            prompt: None,
            every_min: 15,
            out_dir: Some("Engineering/jira".to_string()),
            enabled,
            approved,
            created_by: "user".to_string(),
            last_run_at: Some("2026-11-24T09:00:00Z".to_string()),
            next_run_at: None,
            last_status: Some("ok".to_string()),
            last_output: Some("Synced 4 tickets.".to_string()),
            last_session: None,
            created_at: "2026-11-24T08:00:00Z".to_string(),
        }
    }

    #[test]
    fn handles_all_six_automation_and_system_tabs() {
        for tab in [
            ConsoleTab::Jobs,
            ConsoleTab::Plugins,
            ConsoleTab::Mcps,
            ConsoleTab::Memories,
            ConsoleTab::Routines,
            ConsoleTab::CoreBrain,
        ] {
            assert!(handles_tab(tab), "expected hubs_system to handle {tab:?}");
        }
        assert!(!handles_tab(ConsoleTab::Projects));
        assert!(!handles_tab(ConsoleTab::Settings));
    }

    #[test]
    fn jobs_crud_toggle_approve_run_and_filters() {
        let (sink, rx) = ConsoleSink::channel();
        let mut ui = JobsUiState::default();

        let jobs = vec![
            sample_job(1, "jira-sync", true, true),
            sample_job(2, "paused-sync", false, true),
            sample_job(3, "agent-digest", true, false),
        ];

        // Filters
        assert_eq!(ui.visible_jobs(&jobs).len(), 3);
        ui.status_filter = JobStatusFilter::Active;
        assert_eq!(ui.visible_jobs(&jobs).len(), 1);
        ui.status_filter = JobStatusFilter::Paused;
        assert_eq!(ui.visible_jobs(&jobs)[0].id, 2);
        ui.status_filter = JobStatusFilter::NeedsApproval;
        assert_eq!(ui.visible_jobs(&jobs)[0].id, 3);
        ui.status_filter = JobStatusFilter::All;
        ui.search = "digest".to_string();
        assert_eq!(ui.visible_jobs(&jobs).len(), 1);

        // Run guarded by approval
        assert!(!ui.run_job(&jobs[2], &sink));
        assert!(ui.run_job(&jobs[0], &sink));
        assert_eq!(rx.try_recv().unwrap(), ConsoleEvent::RunJob { job_id: 1 });

        // Toggle & Approve & Delete
        ui.toggle_job(&jobs[0], &sink);
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::ToggleJob {
                job_id: 1,
                enabled: false
            }
        );

        ui.approve_job(&jobs[2], &sink);
        assert_eq!(rx.try_recv().unwrap(), ConsoleEvent::ApproveJob { job_id: 3 });

        ui.confirm_delete_job(2, &sink);
        assert_eq!(rx.try_recv().unwrap(), ConsoleEvent::DeleteJob { job_id: 2 });

        // Create validation + submission
        ui.open_create(&[]);
        assert!(ui.submit(&sink).is_err());
        ui.draft.name = "nightly-brief".to_string();
        ui.draft.project = "Engineering".to_string();
        ui.draft.kind = JobKind::Agent;
        ui.draft.prompt = "Summarize open goals".to_string();
        ui.draft.every_min = "60".to_string();
        let created = ui.submit(&sink).expect("valid create");
        assert!(matches!(
            created,
            SystemHubAction::CreateJob {
                ref name,
                every_min: 60,
                kind: JobKind::Agent,
                ..
            } if name == "nightly-brief"
        ));
        assert!(matches!(rx.try_recv().unwrap(), ConsoleEvent::CreateSession { .. }));
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::RefreshRequested(ConsoleTarget::Hub(ConsoleTab::Jobs))
        );

        // Edit existing job
        ui.open_edit(&jobs[0]);
        ui.draft.every_min = "30".to_string();
        let updated = ui.submit(&sink).expect("valid edit");
        assert!(matches!(
            updated,
            SystemHubAction::UpdateJob {
                job_id: 1,
                every_min: 30,
                ..
            }
        ));
    }

    #[test]
    fn plugins_toggle_delete_inspect_install_config_and_drive_oauth() {
        let (sink, rx) = ConsoleSink::channel();
        let mut ui = PluginsUiState::default();

        let jira = PluginRow {
            name: "jira-api".into(),
            dir: "plugins/jira-api".into(),
            private: false,
            enabled: true,
            source: "built-in".into(),
            mention: Some("jira".into()),
            configured: Some(false),
            skills: vec![PluginSkillRow {
                name: "jira-api".into(),
                description: "Sync Jira issues".into(),
                file: "SKILL.md".into(),
            }],
            tools: vec![PluginToolRow {
                name: "jira-api.ps1".into(),
                description: "Jira REST tool".into(),
                command: "pwsh jira-api.ps1".into(),
            }],
            config_fields: vec![
                PluginConfigField {
                    name: "domain".into(),
                    label: "Jira Domain".into(),
                    required: true,
                    ..Default::default()
                },
                PluginConfigField {
                    name: "token".into(),
                    label: "API Token".into(),
                    field_type: Some("password".into()),
                    required: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let drive = PluginRow {
            name: "google-drive".into(),
            dir: "plugins/google-drive".into(),
            private: false,
            enabled: true,
            source: "built-in".into(),
            mention: Some("drive".into()),
            configured: Some(false),
            ..Default::default()
        };
        let private_p = PluginRow {
            name: "custom-kit".into(),
            dir: "workspace/plugins/custom-kit".into(),
            private: true,
            enabled: true,
            source: "git".into(),
            ..Default::default()
        };
        let all = vec![jira.clone(), drive.clone(), private_p.clone()];

        // Filter & Skills flattening
        assert_eq!(ui.visible_plugins(&all).len(), 3);
        assert_eq!(ui.visible_skills(&all).len(), 1);
        ui.search = "drive".into();
        assert_eq!(ui.visible_plugins(&all).len(), 1);
        ui.search.clear();

        // Toggle & Delete
        ui.toggle_plugin(&jira, &sink);
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::TogglePlugin {
                name: "jira-api".into(),
                enabled: false
            }
        );
        ui.delete_plugin("custom-kit", &sink);
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::RemovePlugin {
                name: "custom-kit".into()
            }
        );

        // Two-step Inspect -> Trust & Install
        ui.install.open = true;
        ui.install.source = PluginInstallSource::Git;
        ui.install.target = "not-a-url".into();
        assert!(ui.begin_inspect().is_err());

        ui.install.target = "https://github.com/org/relie-demo.git".into();
        let inspect_act = ui.begin_inspect().expect("inspect ok");
        assert_eq!(
            inspect_act,
            SystemHubAction::InspectPlugin {
                source: "git".into(),
                target: "https://github.com/org/relie-demo.git".into(),
            }
        );
        assert!(matches!(ui.install.inspect, PluginInspectState::Inspected(ref p) if p.name == "relie-demo"));

        ui.confirm_install(&sink).expect("install ok");
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::InstallPlugin {
                source: "git".into(),
                target: "https://github.com/org/relie-demo.git".into(),
                custom_name: None,
            }
        );

        // Plugin Config Editor validation + save + disconnect
        assert!(ui.open_config(&jira).is_none());
        assert!(ui.save_config(&jira, &sink).is_err());
        ui.config.values.insert("domain".into(), "acme.atlassian.net".into());
        ui.config.values.insert("token".into(), "secret-123".into());
        let saved = ui.save_config(&jira, &sink).expect("config saved");
        assert!(matches!(saved, SystemHubAction::SavePluginConfig { ref name, ref values } if name == "jira-api" && values.len() == 2));
        let _ = rx.try_recv(); // refresh

        let disc = ui.disconnect_config("jira-api", &sink);
        assert_eq!(
            disc,
            SystemHubAction::DeletePluginConfig {
                name: "jira-api".into()
            }
        );
        let _ = rx.try_recv();

        // Google Drive OAuth status & lifecycle
        assert_eq!(ui.open_config(&drive), Some(SystemHubAction::LoadDriveStatus));
        assert!(ui.drive_save_client().is_err());
        ui.drive_status.client_path = "C:/keys/client.json".into();
        assert_eq!(
            ui.drive_save_client().unwrap(),
            SystemHubAction::SaveDriveClient {
                path: "C:/keys/client.json".into()
            }
        );
        assert!(ui.drive_status.configured);
        assert_eq!(ui.drive_login(), SystemHubAction::DriveLogin);
        ui.set_drive_status(true, true);
        assert!(ui.drive_status.signed_in);
        assert_eq!(ui.drive_sign_out(), SystemHubAction::DriveSignOut);
        assert!(!ui.drive_status.signed_in);
    }

    #[test]
    fn mcps_list_duplicate_detection_add_and_delete() {
        let (sink, rx) = ConsoleSink::channel();
        let mut ui = McpsUiState::default();

        let servers = vec![
            McpServerRow {
                name: "github".into(),
                alias: "github".into(),
                server_type: "stdio".into(),
                command: Some("npx".into()),
                args: vec!["-y".into(), "@mcp/github".into()],
                url: None,
                source: "relie".into(),
                read_only: false,
                description: Some("GitHub API".into()),
            },
            McpServerRow {
                name: "rovo".into(),
                alias: "atlassian".into(),
                server_type: "http".into(),
                command: None,
                args: vec![],
                url: Some("https://mcp.atlassian.com/v1/".into()),
                source: "claude".into(),
                read_only: true,
                description: None,
            },
        ];

        assert_eq!(McpsUiState::available_sources(&servers), vec!["claude", "relie"]);
        ui.source_filter = Some("relie".into());
        assert_eq!(ui.visible_servers(&servers).len(), 1);
        ui.source_filter = None;

        // Duplicate detection: name, command, and normalized URL
        ui.draft.name = "GITHUB".into();
        assert!(ui.draft.duplicate_conflict(&servers).is_some());

        ui.draft.name = "github-2".into();
        ui.draft.command = "npx".into();
        ui.draft.args_str = "-y @mcp/github".into();
        assert!(ui.draft.duplicate_conflict(&servers).is_some());

        ui.draft.transport = McpTransport::Http;
        ui.draft.url = "https://mcp.atlassian.com/v1".into();
        assert!(ui.draft.duplicate_conflict(&servers).is_some());

        // Valid HTTP MCP add with headers
        ui.draft.name = "custom-api".into();
        ui.draft.url = "https://mcp.example.com/v1".into();
        ui.draft.header_lines = "Authorization: Bearer tok123\nX-Env: prod".into();
        let act = ui.submit(&servers, &sink).expect("valid mcp add");
        assert!(matches!(
            act,
            SystemHubAction::AddMcpDetailed { ref name, ref headers, .. }
            if name == "custom-api" && headers.get("Authorization").map(String::as_str) == Some("Bearer tok123")
        ));
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::AddMcpServer {
                name: "custom-api".into(),
                server_type: "http".into(),
                command: None,
                args: vec![],
                url: Some("https://mcp.example.com/v1".into()),
            }
        );

        // Delete read-only refused; Relie server allowed
        assert!(ui.delete_server(&servers[1], &sink).is_err());
        assert!(ui.delete_server(&servers[0], &sink).is_ok());
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::RemoveMcpServer {
                name: "github".into()
            }
        );
    }

    #[test]
    fn memories_project_and_kind_filters_budget_and_crud() {
        let (sink, rx) = ConsoleSink::channel();
        let mut ui = MemoriesUiState::default();

        let memories = vec![
            MemoryRow {
                id: "1".into(),
                key: "editor".into(),
                content: "Prefer native GPUI views over WebView2.".into(),
                kind: "preference".into(),
                project: Some("Engineering".into()),
                source_session: Some("sess-1".into()),
                ..Default::default()
            },
            MemoryRow {
                id: "2".into(),
                key: "timezone".into(),
                content: "America/Bogota UTC-5".into(),
                kind: "fact".into(),
                project: None,
                ..Default::default()
            },
            MemoryRow {
                id: "3".into(),
                key: "gpui-gotcha".into(),
                content: "serde_json is dev-only in island-gpui.".into(),
                kind: "gotcha".into(),
                project: Some("Engineering".into()),
                ..Default::default()
            },
        ];

        // Budget calculation
        let budget = MemoriesUiState::budget(&memories);
        assert!(budget.chars > 0);
        assert_eq!(budget.max_chars, MEMORIES_MAX_CHARS);
        assert!(!budget.over_budget);

        // Project & Kind filters
        ui.scope_filter = MemoryScopeFilter::Global;
        assert_eq!(ui.visible_memories(&memories).len(), 1);
        assert_eq!(ui.visible_memories(&memories)[0].key, "timezone");

        ui.scope_filter = MemoryScopeFilter::Project("engineering".into());
        assert_eq!(ui.visible_memories(&memories).len(), 2);

        ui.kind_filter = "gotcha".into();
        assert_eq!(ui.visible_memories(&memories).len(), 1);
        assert_eq!(ui.visible_memories(&memories)[0].key, "gpui-gotcha");

        // Create memory
        ui.draft.key = "pkg-manager".into();
        ui.draft.content = "Use pnpm for UI workspace.".into();
        ui.draft.kind = "preference".into();
        ui.draft.project = "Engineering".into();
        ui.submit_create(&sink).expect("create ok");
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::SaveMemory {
                key: "pkg-manager".into(),
                content: "Use pnpm for UI workspace.".into(),
                kind: "preference".into(),
                project: Some("Engineering".into()),
            }
        );

        // Edit memory with key rename -> deletes old id & saves updated key
        ui.start_edit(&memories[0]);
        ui.edit_draft.key = "ui-renderer".into();
        ui.edit_draft.content = "Use native GPUI.".into();
        let edit_act = ui.submit_edit(&memories[0], &sink).expect("edit ok");
        assert!(matches!(edit_act, SystemHubAction::UpdateMemory { ref id, ref key, .. } if id == "1" && key == "ui-renderer"));
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::DeleteMemory { id: "1".into() }
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::SaveMemory {
                key: "ui-renderer".into(),
                content: "Use native GPUI.".into(),
                kind: "preference".into(),
                project: Some("Engineering".into()),
            }
        );

        // Delete memory
        ui.delete_memory("2", &sink);
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::DeleteMemory { id: "2".into() }
        );
    }

    #[test]
    fn routines_list_expand_run_and_delete() {
        let (sink, rx) = ConsoleSink::channel();
        let mut ui = RoutinesUiState::default();

        let routines = vec![
            RoutineRow {
                name: "morning".into(),
                steps: vec![
                    RoutineStepRow {
                        tool: "clock_action".into(),
                        args_json: r#"{"action":"in"}"#.into(),
                    },
                    RoutineStepRow {
                        tool: "music".into(),
                        args_json: r#"{"cmd":"play"}"#.into(),
                    },
                ],
                created_at: "2026-11-24".into(),
                last_run_at: Some("2026-11-24T08:00:00Z".into()),
                run_count: 5,
            },
            RoutineRow {
                name: "standup".into(),
                steps: vec![],
                created_at: "2026-11-24".into(),
                last_run_at: None,
                run_count: 0,
            },
        ];

        ui.search = "music".into();
        assert_eq!(ui.visible_routines(&routines).len(), 1);
        assert_eq!(ui.visible_routines(&routines)[0].name, "morning");

        ui.toggle_expand("morning");
        assert!(ui.expanded.contains("morning"));
        ui.toggle_expand("morning");
        assert!(!ui.expanded.contains("morning"));

        ui.run_routine("morning", &sink);
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::RunRoutine {
                name: "morning".into()
            }
        );
        assert!(ui.expanded.contains("morning"));

        ui.delete_routine("morning", &sink);
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::DeleteRoutine {
                name: "morning".into()
            }
        );
        assert!(!ui.expanded.contains("morning"));
    }

    #[test]
    fn core_info_snapshot_aggregates_live_model_state() {
        let mut model = ConsoleModel::new(true);
        model.apply(ConsoleCommand::SetCoreInfo(CoreInfoState {
            workspace: "C:/ws".into(),
            server_version: "0.3.39".into(),
            open_sessions: 1,
            closed_sessions: 12,
            documents: 40,
            active_goals: 1,
        }));
        model.apply(ConsoleCommand::SetSessions(vec![
            SessionSummary {
                id: "s1".into(),
                status: "running".into(),
                ..Default::default()
            },
            SessionSummary {
                id: "s2".into(),
                status: "idle".into(),
                ..Default::default()
            },
        ]));
        model.apply(ConsoleCommand::SetGoals(vec![
            GoalSummary {
                id: 1,
                status: GoalStatus::Working,
                ..Default::default()
            },
            GoalSummary {
                id: 2,
                status: GoalStatus::Waiting,
                ..Default::default()
            },
            GoalSummary {
                id: 3,
                status: GoalStatus::Done,
                ..Default::default()
            },
        ]));

        let snap = CoreInfoSnapshot::from_model(&model);
        assert_eq!(snap.workspace, "C:/ws");
        assert_eq!(snap.server_version, "0.3.39");
        assert_eq!(snap.open_sessions, 2);
        assert_eq!(snap.closed_sessions, 12);
        assert_eq!(snap.active_goals, 2);
        assert_eq!(snap.documents, 40);
    }

    #[test]
    fn keyboard_editing_updates_active_fields_and_closes_on_escape() {
        let (sink, rx) = ConsoleSink::channel();
        let model = ConsoleModel::new(true);
        let mut ui = SystemHubsUiState::default();

        // Typing into Memories create form + Enter submits
        ui.memories.form_open = true;
        ui.memories.active_field = Some(MemoryField::CreateKey);
        assert!(ui.handle_key(ConsoleTab::Memories, "k", Some("k"), false, false, false, &model, &sink));
        assert!(ui.handle_key(ConsoleTab::Memories, "1", Some("1"), false, false, false, &model, &sink));
        assert_eq!(ui.memories.draft.key, "k1");

        ui.memories.active_field = Some(MemoryField::CreateContent);
        assert!(ui.handle_key(ConsoleTab::Memories, "o", Some("o"), false, false, false, &model, &sink));
        assert!(ui.handle_key(ConsoleTab::Memories, "k", Some("k"), false, false, false, &model, &sink));
        assert!(ui.handle_key(ConsoleTab::Memories, "enter", None, false, false, false, &model, &sink));
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::SaveMemory {
                key: "k1".into(),
                content: "ok".into(),
                kind: "preference".into(),
                project: None,
            }
        );

        // Numeric-only interval field rejects letters
        ui.jobs.form_open = true;
        ui.jobs.draft.every_min.clear();
        ui.jobs.active_field = Some(JobField::EveryMin);
        assert!(!ui.handle_key(ConsoleTab::Jobs, "a", Some("a"), false, false, false, &model, &sink));
        assert!(ui.handle_key(ConsoleTab::Jobs, "5", Some("5"), false, false, false, &model, &sink));
        assert_eq!(ui.jobs.draft.every_min, "5");

        // Escape clears focus first, then closes form
        assert!(ui.handle_key(ConsoleTab::Jobs, "escape", None, false, false, false, &model, &sink));
        assert!(ui.jobs.active_field.is_none());
        assert!(ui.jobs.form_open);
        assert!(ui.handle_key(ConsoleTab::Jobs, "escape", None, false, false, false, &model, &sink));
        assert!(!ui.jobs.form_open);
    }

    #[test]
    fn render_builds_element_trees_for_all_six_hubs_without_panicking() {
        reset_ui_state();
        let (sink, _rx) = ConsoleSink::channel();
        let mut model = ConsoleModel::new(true);
        model.apply(ConsoleCommand::SetJobs(vec![sample_job(1, "jira-sync", true, true)]));
        model.apply(ConsoleCommand::SetPlugins(vec![
            PluginRow {
                name: "google-drive".into(),
                enabled: true,
                configured: Some(false),
                ..Default::default()
            },
            PluginRow {
                name: "jira-api".into(),
                dir: "plugins/jira-api".into(),
                enabled: true,
                map_path: Some("maps/plugins/jira-api.md".into()),
                map_stale: true,
                ..Default::default()
            },
        ]));
        model.apply(ConsoleCommand::SetMcps(vec![McpServerRow {
            name: "github".into(),
            alias: "github".into(),
            server_type: "stdio".into(),
            command: Some("npx".into()),
            source: "relie".into(),
            ..Default::default()
        }]));
        model.apply(ConsoleCommand::SetMemories(vec![MemoryRow {
            id: "1".into(),
            key: "editor".into(),
            content: "GPUI".into(),
            kind: "preference".into(),
            ..Default::default()
        }]));
        model.apply(ConsoleCommand::SetRoutines(vec![RoutineRow {
            name: "morning".into(),
            steps: vec![RoutineStepRow {
                tool: "clock_action".into(),
                args_json: "{}".into(),
            }],
            ..Default::default()
        }]));

        for tab in [
            ConsoleTab::Jobs,
            ConsoleTab::Plugins,
            ConsoleTab::Mcps,
            ConsoleTab::Memories,
            ConsoleTab::Routines,
            ConsoleTab::CoreBrain,
        ] {
            model.select_tab(tab);
            let _el = render(&model, &sink);
            let _el2 = render_system_hub(tab, &model, &sink);
        }
    }

    #[test]
    fn plugins_map_and_remap_emit_create_session() {
        let (sink, rx) = ConsoleSink::channel();
        let mut ui = PluginsUiState::default();

        let unmapped = PluginRow {
            name: "jira-api".into(),
            dir: "plugins/jira-api".into(),
            enabled: true,
            map_path: None,
            map_stale: false,
            ..Default::default()
        };
        ui.map_plugin(&unmapped, &sink);
        match rx.try_recv().unwrap() {
            ConsoleEvent::CreateSession {
                prompt,
                engine,
                project,
                goal_id,
            } => {
                assert!(prompt.contains("maps/plugins/jira-api.md"));
                assert!(prompt.contains("plugins/jira-api"));
                assert_eq!(engine, None);
                assert_eq!(project, None);
                assert_eq!(goal_id, None);
            }
            other => panic!("expected CreateSession, got {other:?}"),
        }
        assert!(ui
            .banner
            .as_ref()
            .is_some_and(|(ok, msg)| *ok && msg.starts_with("Map session started")));

        let stale = PluginRow {
            name: "custom-kit".into(),
            dir: "workspace/plugins/custom-kit".into(),
            enabled: true,
            map_path: Some("maps/plugins/custom-kit/CODEMAP.md".into()),
            map_stale: true,
            ..Default::default()
        };
        ui.map_plugin(&stale, &sink);
        match rx.try_recv().unwrap() {
            ConsoleEvent::CreateSession { prompt, .. } => {
                assert!(prompt.contains("maps/plugins/custom-kit.md"));
                assert!(prompt.contains("workspace/plugins/custom-kit"));
            }
            other => panic!("expected CreateSession, got {other:?}"),
        }
        assert!(ui
            .banner
            .as_ref()
            .is_some_and(|(ok, msg)| *ok && msg.starts_with("Re-map session started")));
    }
}
