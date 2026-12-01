//! Pure translation layer between [`crate::console_bridge`] (HTTP/SSE protocol, raw hub JSON) and the
//! native GPUI Console model ([`island_gpui::console`]).
//!
//! Direction of travel:
//! - **bridge → Console**: [`bridge_event_to_console`] turns one [`ConsoleBridgeCommand`] (what the
//!   bridge pushes out, often carrying raw `/api/*` JSON) into zero or more typed
//!   [`ConsoleCommand`]s (`SessionSummary`, `GoalSummary`, `JobRow`, `PluginRow`, …).
//! - **Console → bridge**: [`console_command_to_bridge`] turns one [`ConsoleEvent`] (a user action in
//!   the Console window) into the [`ConsoleBridgeEvent`] the bridge executes, or `None` when the
//!   action is window-local.
//!
//! No I/O and no GPUI windowing here, so it unit-tests on its own:
//! `cargo test -p relie-desktop --lib console_map`.
//!
//! Hub rows are parsed leniently: one malformed field in a row falls back to that field's default
//! instead of dropping the row (or the whole hub), and non-object entries are skipped.
//!
//! Some bridge snapshots (`SetProposals`, `SetParked`, `SetGoalEvents`, `SetGateDiff`, link files,
//! plugin config, Telegram/Drive status, study state) have no stand-alone Console command: the
//! Console only accepts a *complete* `SetGoalDetail`. They map to an empty Vec; a stateful host can
//! cache those slices and call [`goal_detail_command`] to assemble the full goal view.

use std::collections::HashMap;

use island_gpui::console::model::{
    ApprovalQuestion, AvailableLink, AvailableService, BatchDraft, BatchReviewRow, BatchRow,
    BatchTaskRow, ConsoleDictation, ConsoleEngine, CoreInfoState, GoalEventRow, GoalKind,
    GoalProposal, GoalStatus, GoalSummary, JobRow, LearnSubjectRow, LibraryDocRow, LinkRow,
    LocalModelStatus, LocalVoiceModel, McpServerRow, MemoryRow, ModelChoice, ParkedIdea,
    PasteTarget, PermissionMode, PluginRow, PreflightPacket, ProgramCheckRow, ProjectContextRow,
    ProjectItemRow, ProjectMetaRow, ProposalKind, RiskTier, RoutineRow, SessionApproval, NoteRow,
    SessionPermissions, SessionSummary, SessionTurn, SettingsValues, ShortcutRow, ToastKind,
    TurnRole, VoiceKeyStatus,
};
use island_gpui::console::{ConsoleCommand, ConsoleEvent, ConsoleTab, ConsoleTarget};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::console_bridge::{
    parse_sessions, parse_settings, ConsoleApproval, ConsoleBatchRow, ConsoleBridgeCommand,
    ConsoleBridgeEvent, ConsoleGoalEvent, ConsoleGoalRow, ConsoleModelCatalog, ConsoleParkedRow,
    ConsoleProposalRow, ConsoleSessionPermissions, ConsoleSessionRow, ConsoleSessionTurn,
    ConsoleSettingsSnapshot, ConsoleSseEvent, HubId,
};
use crate::omnibar_bridge::DictationPhase;

// ---------------------------------------------------------------------------------------------
// Hub id <-> Console tab
// ---------------------------------------------------------------------------------------------

/// Maps a bridge hub to its Console sidebar tab.
pub fn hub_to_tab(hub: HubId) -> ConsoleTab {
    match hub {
        HubId::Projects => ConsoleTab::Projects,
        HubId::Jobs => ConsoleTab::Jobs,
        HubId::Launchpad => ConsoleTab::Launchpad,
        HubId::Plugins => ConsoleTab::Plugins,
        HubId::Mcps => ConsoleTab::Mcps,
        HubId::Library => ConsoleTab::Library,
        HubId::Links => ConsoleTab::Links,
        HubId::History => ConsoleTab::History,
        HubId::Learn => ConsoleTab::Learn,
        HubId::Routines => ConsoleTab::Routines,
        HubId::Memories => ConsoleTab::Memories,
        HubId::Notes => ConsoleTab::Notes,
        HubId::Settings => ConsoleTab::Settings,
    }
}

/// Maps a Console tab to its bridge hub (`CoreBrain` has no hub of its own).
pub fn tab_to_hub(tab: ConsoleTab) -> Option<HubId> {
    Some(match tab {
        ConsoleTab::Projects => HubId::Projects,
        ConsoleTab::Jobs => HubId::Jobs,
        ConsoleTab::Launchpad => HubId::Launchpad,
        ConsoleTab::Plugins => HubId::Plugins,
        ConsoleTab::Mcps => HubId::Mcps,
        ConsoleTab::Library => HubId::Library,
        ConsoleTab::Links => HubId::Links,
        ConsoleTab::History => HubId::History,
        ConsoleTab::Learn => HubId::Learn,
        ConsoleTab::Routines => HubId::Routines,
        ConsoleTab::Memories => HubId::Memories,
        ConsoleTab::Notes => HubId::Notes,
        ConsoleTab::Settings => HubId::Settings,
        ConsoleTab::CoreBrain => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// Lenient JSON helpers
// ---------------------------------------------------------------------------------------------

/// Drops `null` members so `#[serde(default)]` fills them instead of failing on non-`Option` fields.
fn strip_nulls(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(_, x)| !x.is_null())
                .map(|(k, x)| (k.clone(), x.clone()))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Deserializes one JSON object into `T`; a field with the wrong shape falls back to its default
/// instead of discarding the whole row. Non-objects yield `None`.
pub fn lenient<T>(v: &Value) -> Option<T>
where
    T: Serialize + DeserializeOwned + Default,
{
    let clean = strip_nulls(v);
    let obj = clean.as_object()?;
    if let Ok(t) = serde_json::from_value::<T>(clean.clone()) {
        return Some(t);
    }
    let mut base = match serde_json::to_value(T::default()) {
        Ok(Value::Object(m)) => m,
        _ => return None,
    };
    for (k, val) in obj {
        let prev = base.insert(k.clone(), val.clone());
        if serde_json::from_value::<T>(Value::Object(base.clone())).is_err() {
            match prev {
                Some(p) => base.insert(k.clone(), p),
                None => base.remove(k),
            };
        }
    }
    serde_json::from_value(Value::Object(base)).ok()
}

/// The array at `v[key]`, or `v` itself when it is a bare array.
fn array_at<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .or_else(|| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn rows<T>(v: &Value, key: &str) -> Vec<T>
where
    T: Serialize + DeserializeOwned + Default,
{
    array_at(v, key).iter().filter_map(lenient).collect()
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| match x {
                    Value::String(s) => Some(s.clone()),
                    Value::Object(_) => x
                        .get("name")
                        .or_else(|| x.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

// ---------------------------------------------------------------------------------------------
// Core rows (bridge snapshot -> Console model)
// ---------------------------------------------------------------------------------------------

pub fn session_summary(s: &ConsoleSessionRow) -> SessionSummary {
    SessionSummary {
        id: s.id.clone(),
        title: s.title.clone(),
        engine: s.engine.clone(),
        status: s.status.clone(),
        project: s.project.clone(),
        goal_id: s.goal_id,
        model: s.model.clone(),
        last: s.last.clone(),
        created_at: s.created_at.clone(),
        updated_at: s.updated_at.clone(),
    }
}

pub fn session_turn(t: &ConsoleSessionTurn) -> SessionTurn {
    let role = match t.role.trim().to_ascii_lowercase().as_str() {
        "user" => TurnRole::User,
        "error" => TurnRole::Error,
        _ => TurnRole::Agent,
    };
    SessionTurn { id: t.id, role, text: t.text.clone(), created_at: t.created_at.clone() }
}

/// Parses `"acceptEdits" | "auto" | "bypassPermissions"`; anything else is `None`.
pub fn parse_permission_mode(s: &str) -> Option<PermissionMode> {
    serde_json::from_value(Value::String(s.trim().to_string())).ok()
}

pub fn permission_mode_str(m: PermissionMode) -> &'static str {
    match m {
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Auto => "auto",
        PermissionMode::BypassPermissions => "bypassPermissions",
    }
}

pub fn session_permissions(p: &ConsoleSessionPermissions) -> SessionPermissions {
    SessionPermissions {
        session_id: p.session_id.clone(),
        engine: p.engine.clone(),
        dirs: p.dirs.clone(),
        mcp: p.mcp.clone(),
        permission_mode: p.permission_mode.as_deref().and_then(parse_permission_mode),
        default_permission_mode: parse_permission_mode(&p.default_permission_mode).unwrap_or_default(),
        available_links: p.available_links.iter().filter_map(lenient::<AvailableLink>).collect(),
        available_services: p.available_services.iter().filter_map(lenient::<AvailableService>).collect(),
    }
}

/// `AskUserQuestion` prompts carry `input.questions[]`; plain permission prompts have none.
pub fn session_approval(a: &ConsoleApproval) -> SessionApproval {
    SessionApproval {
        id: a.id.clone(),
        session_id: a.session_id.clone(),
        tool: a.tool.clone(),
        summary: a.summary.clone(),
        prompt: a.prompt.clone(),
        questions: rows::<ApprovalQuestion>(&a.input, "questions")
            .into_iter()
            .filter(|q| !q.question.trim().is_empty())
            .collect(),
    }
}

pub fn goal_summary(g: &ConsoleGoalRow) -> GoalSummary {
    GoalSummary {
        id: g.id,
        project: g.project.clone(),
        title: g.title.clone(),
        status: GoalStatus::parse(&g.status),
        kind: if g.kind.eq_ignore_ascii_case("group") { GoalKind::Group } else { GoalKind::Goal },
        done_when: g.done_when.clone(),
        non_goals: g.non_goals.clone(),
        sessions: g.sessions,
        live_sessions: g.live_sessions,
        max_open: g.max_open,
        open_proposals: g.open_proposals,
        autopilot: g.autopilot,
        tasks: g.tasks,
        parked: g.parked,
        gates: g.gates,
        created_at: g.created_at.clone(),
        closed_at: g.closed_at.clone(),
        last_event_at: g.last_event_at.clone(),
        ..Default::default()
    }
}

pub fn goal_proposal(p: &ConsoleProposalRow) -> GoalProposal {
    let raw = &p.raw;
    let mut out: GoalProposal = lenient(raw).unwrap_or_default();
    out.id = p.id;
    out.session = p.session_id.clone().unwrap_or(out.session);
    out.goal_id = p.goal_id.or(out.goal_id);
    out.project = p.project.clone().or(out.project);
    out.kind = match p.kind.trim().to_ascii_lowercase().as_str() {
        "done" => ProposalKind::Done,
        "review" => ProposalKind::Review,
        "gate" => ProposalKind::Gate,
        _ => ProposalKind::Step,
    };
    if out.title.is_empty() {
        out.title = p.title.clone();
    }
    if out.text.is_empty() {
        out.text = if p.body.is_empty() { p.title.clone() } else { p.body.clone() };
    }
    if out.engine.is_none() {
        out.engine = raw.get("engine").and_then(Value::as_str).map(ConsoleEngine::parse);
    }
    out
}

pub fn goal_event_row(e: &ConsoleGoalEvent) -> GoalEventRow {
    GoalEventRow {
        id: e.id,
        at: e.created_at.clone(),
        kind: e.kind.clone(),
        session: e.session_id.clone(),
        data: e.detail.clone(),
    }
}

pub fn parked_idea(p: &ConsoleParkedRow) -> ParkedIdea {
    ParkedIdea {
        id: p.id,
        project: p.project.clone(),
        goal_id: p.goal_id,
        session: String::new(),
        text: p.title.clone(),
    }
}

pub fn batch_row(b: &ConsoleBatchRow) -> BatchRow {
    let mut out: BatchRow = lenient(&b.raw).unwrap_or_default();
    out.id = b.id;
    out.goal_id = b.goal_id.or(out.goal_id);
    if out.title.is_empty() {
        out.title = b.title.clone();
    }
    if out.status.is_empty() {
        out.status = b.status.clone();
    }
    if out.repo_root.is_empty() {
        out.repo_root = b.repo_root.clone().unwrap_or_default();
    }
    if out.base_branch.is_empty() {
        out.base_branch = b.base_branch.clone().unwrap_or_default();
    }
    if out.integration_branch.is_empty() {
        out.integration_branch = b.merge_branch.clone().unwrap_or_default();
    }
    if out.tasks.is_empty() {
        out.tasks = b.tasks.iter().filter_map(lenient::<BatchTaskRow>).collect();
    }
    for t in &mut out.tasks {
        if t.batch_id == 0 {
            t.batch_id = b.id;
        }
    }
    if out.preflight.is_none() {
        out.preflight = b.preflight.as_ref().and_then(lenient::<PreflightPacket>);
    }
    if out.risk_tier.is_none() {
        out.risk_tier = b
            .risk_tier
            .as_deref()
            .and_then(|s| serde_json::from_value::<RiskTier>(Value::String(s.to_string())).ok())
            .or_else(|| out.preflight.as_ref().map(|p| p.risk_tier));
    }
    if out.reviews.is_empty() && !b.reviews.is_empty() {
        out.reviews = b.reviews.iter().filter_map(lenient::<BatchReviewRow>).collect();
    }
    for r in &mut out.reviews {
        if r.result.is_none() {
            if let Some(raw) = r.result_json.as_deref() {
                r.result = serde_json::from_str(raw).ok();
            }
        }
    }
    out
}

pub fn settings_values(settings: &Value) -> SettingsValues {
    lenient(settings).unwrap_or_default()
}

fn settings_command(st: &ConsoleSettingsSnapshot) -> ConsoleCommand {
    ConsoleCommand::SetSettings {
        values: settings_values(&st.settings),
        first_run: st.first_run,
        workspace: st.workspace.clone(),
        next_workspace: st.next_workspace.clone(),
    }
}

fn model_commands(m: &ConsoleModelCatalog) -> Vec<ConsoleCommand> {
    let conv = |list: &[crate::console_bridge::ConsoleModelOption]| -> Vec<ModelChoice> {
        list.iter().map(|o| ModelChoice { id: o.id.clone(), label: o.label.clone() }).collect()
    };
    vec![
        ConsoleCommand::SetModels { engine: ConsoleEngine::Claude, models: conv(&m.claude) },
        ConsoleCommand::SetModels { engine: ConsoleEngine::Agy, models: conv(&m.agy) },
    ]
}

/// Assembles a complete `SetGoalDetail` from cached bridge slices (the Console replaces the whole
/// goal view on this command, so callers must pass every slice they have).
#[allow(clippy::too_many_arguments)]
pub fn goal_detail_command(
    goal_id: i64,
    goals: &[ConsoleGoalRow],
    proposals: &[ConsoleProposalRow],
    events: &[ConsoleGoalEvent],
    parked: &[ConsoleParkedRow],
    sessions: &[ConsoleSessionRow],
    batches: &[ConsoleBatchRow],
) -> ConsoleCommand {
    ConsoleCommand::SetGoalDetail {
        goal_id,
        goal: goals.iter().find(|g| g.id == goal_id).map(goal_summary),
        proposals: proposals
            .iter()
            .filter(|p| p.goal_id == Some(goal_id) && p.status.eq_ignore_ascii_case("open"))
            .map(goal_proposal)
            .collect(),
        events: events.iter().filter(|e| e.goal_id == goal_id).map(goal_event_row).collect(),
        parked: parked.iter().filter(|p| p.goal_id == Some(goal_id)).map(parked_idea).collect(),
        sessions: sessions.iter().filter(|s| s.goal_id == Some(goal_id)).map(session_summary).collect(),
        batches: batches.iter().filter(|b| b.goal_id == Some(goal_id)).map(batch_row).collect(),
    }
}

// ---------------------------------------------------------------------------------------------
// Hub JSON (raw `/api/*` payloads -> typed Console rows)
// ---------------------------------------------------------------------------------------------

/// `GET /api/projects`: `{ projects, archived, meta, items, contexts }`.
pub fn parse_projects_hub(v: &Value) -> ConsoleCommand {
    let contexts = v
        .get("contexts")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, c)| Some((k.clone(), lenient::<ProjectContextRow>(c)?)))
                .collect()
        })
        .unwrap_or_default();
    ConsoleCommand::SetProjects {
        projects: strings(v, "projects"),
        archived: strings(v, "archived"),
        meta: rows::<ProjectMetaRow>(v, "meta").into_iter().filter(|m| !m.name.is_empty()).collect(),
        items: rows::<ProjectItemRow>(v, "items"),
        contexts,
    }
}

/// `GET /api/jobs`: `{ jobs: [...] }`.
pub fn parse_jobs(v: &Value) -> Vec<JobRow> {
    rows(v, "jobs")
}

/// `GET /api/notes`: `{ notes: [{ id, text, updatedAt }] }` (newest edit first).
pub fn parse_notes(v: &Value) -> Vec<NoteRow> {
    rows(v, "notes")
}

/// `GET /api/shortcuts`: `{ shortcuts: [...] }`.
pub fn parse_shortcuts(v: &Value) -> Vec<ShortcutRow> {
    rows(v, "shortcuts")
}

/// Flattens the server's nested `config: { fields, configured }` into `configFields`/`configured`.
fn plugin_row(p: &Value) -> Option<PluginRow> {
    let mut row: PluginRow = lenient(p)?;
    if let Some(cfg) = p.get("config").filter(|c| c.is_object()) {
        if row.config_fields.is_empty() {
            row.config_fields = array_at(cfg, "fields")
                .iter()
                .filter_map(|f| {
                    let mut f2 = strip_nulls(f);
                    if let Some(obj) = f2.as_object_mut() {
                        if let Some(t) = obj.remove("type") {
                            obj.entry("fieldType").or_insert(t);
                        }
                        if obj.get("placeholder").and_then(Value::as_str) == Some("") {
                            obj.remove("placeholder");
                        }
                    }
                    lenient(&f2)
                })
                .collect();
        }
        if row.configured.is_none() {
            row.configured = cfg.get("configured").and_then(Value::as_bool);
        }
    }
    (!row.name.is_empty()).then_some(row)
}

/// `GET /api/plugins`: `{ plugins: [...] }`.
pub fn parse_plugins(v: &Value) -> Vec<PluginRow> {
    array_at(v, "plugins").iter().filter_map(plugin_row).collect()
}

/// `GET /api/mcps`: `{ servers: [...] }`.
pub fn parse_mcps(v: &Value) -> Vec<McpServerRow> {
    rows::<McpServerRow>(v, "servers").into_iter().filter(|s| !s.name.is_empty()).collect()
}

/// `GET /api/library` (+ merged `gaps`): `{ documents, folders, gaps: { folder: [files] } }`.
pub fn parse_library_hub(v: &Value) -> ConsoleCommand {
    let gaps = v
        .get("gaps")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, files)| {
                    let list = files
                        .as_array()
                        .map(|a| a.iter().filter_map(|f| f.as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    (k.clone(), list)
                })
                .collect()
        })
        .unwrap_or_default();
    ConsoleCommand::SetLibrary {
        documents: parse_library_docs(v, "documents"),
        folders: strings(v, "folders"),
        gaps,
    }
}

fn parse_library_docs(v: &Value, key: &str) -> Vec<LibraryDocRow> {
    rows::<LibraryDocRow>(v, key).into_iter().filter(|d| !d.path.is_empty()).collect()
}

/// `GET /api/links`: `{ links: [...] }`.
pub fn parse_links(v: &Value) -> Vec<LinkRow> {
    rows::<LinkRow>(v, "links").into_iter().filter(|l| !l.name.is_empty()).collect()
}

/// `GET /api/learn`: `{ subjects, problems }`.
pub fn parse_learn_hub(v: &Value) -> ConsoleCommand {
    ConsoleCommand::SetLearn {
        subjects: rows::<LearnSubjectRow>(v, "subjects").into_iter().filter(|s| !s.name.is_empty()).collect(),
        problems: strings(v, "problems"),
    }
}

/// `GET /api/routines`: `{ routines: [{ name, steps: [{ tool, args }], ... }] }`. Step `args` (any
/// JSON) becomes the row's `argsJson` string.
pub fn parse_routines(v: &Value) -> Vec<RoutineRow> {
    array_at(v, "routines")
        .iter()
        .filter_map(|r| {
            let mut r2 = strip_nulls(r);
            if let Some(steps) = r2.get_mut("steps").and_then(Value::as_array_mut) {
                for s in steps.iter_mut() {
                    if let Some(obj) = s.as_object_mut() {
                        if !obj.contains_key("argsJson") {
                            let args = obj.remove("args").unwrap_or(Value::Null);
                            let text = match args {
                                Value::Null => String::new(),
                                Value::String(s) => s,
                                other => other.to_string(),
                            };
                            obj.insert("argsJson".into(), Value::String(text));
                        }
                    }
                }
            }
            lenient::<RoutineRow>(&r2)
        })
        .filter(|r| !r.name.is_empty())
        .collect()
}

/// `GET /api/memories`: `{ memories: [...] }` or a bare array; numeric ids become strings.
pub fn parse_memories(v: &Value) -> Vec<MemoryRow> {
    array_at(v, "memories")
        .iter()
        .filter_map(|m| {
            let mut m2 = strip_nulls(m);
            if let Some(obj) = m2.as_object_mut() {
                if let Some(id) = obj.get("id").filter(|x| x.is_number()).map(Value::to_string) {
                    obj.insert("id".into(), Value::String(id));
                }
            }
            lenient::<MemoryRow>(&m2)
        })
        .filter(|m| !m.id.is_empty())
        .collect()
}

/// `GET /api/settings/checks`: `{ checks: [...] }`.
pub fn parse_program_checks(v: &Value) -> Vec<ProgramCheckRow> {
    rows::<ProgramCheckRow>(v, "checks").into_iter().filter(|c| !c.name.is_empty()).collect()
}

/// `GET /api/settings/voice-keys`: `{ provider: { configured, source } }` (or an array of rows).
pub fn parse_voice_keys(v: &Value) -> Vec<VoiceKeyStatus> {
    if let Some(a) = v.as_array().or_else(|| v.get("keys").and_then(Value::as_array)) {
        return a.iter().filter_map(lenient::<VoiceKeyStatus>).filter(|k| !k.provider.is_empty()).collect();
    }
    let mut out: Vec<VoiceKeyStatus> = v
        .as_object()
        .map(|m| {
            m.iter()
                .filter(|(_, info)| info.is_object())
                .map(|(provider, info)| VoiceKeyStatus {
                    provider: provider.clone(),
                    configured: info.get("configured").and_then(Value::as_bool).unwrap_or(false),
                    source: info.get("source").and_then(Value::as_str).map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.provider.cmp(&b.provider));
    out
}

/// Maps one hub payload from [`ConsoleBridgeCommand::SetHubData`] into typed Console commands.
pub fn hub_data_to_console(hub: HubId, data: &Value) -> Vec<ConsoleCommand> {
    match hub {
        HubId::Projects => vec![parse_projects_hub(data)],
        HubId::Jobs => vec![ConsoleCommand::SetJobs(parse_jobs(data))],
        HubId::Launchpad => vec![ConsoleCommand::SetLaunchpad(parse_shortcuts(data))],
        HubId::Plugins => vec![ConsoleCommand::SetPlugins(parse_plugins(data))],
        HubId::Mcps => vec![ConsoleCommand::SetMcps(parse_mcps(data))],
        HubId::Library => vec![parse_library_hub(data)],
        HubId::Links => vec![ConsoleCommand::SetLinks(parse_links(data))],
        HubId::History => vec![ConsoleCommand::SetHistory(
            parse_sessions(data, true).iter().map(session_summary).collect(),
        )],
        HubId::Learn => vec![parse_learn_hub(data)],
        HubId::Routines => vec![ConsoleCommand::SetRoutines(parse_routines(data))],
        HubId::Memories => vec![ConsoleCommand::SetMemories(parse_memories(data))],
        HubId::Notes => vec![ConsoleCommand::SetNotes(parse_notes(data))],
        HubId::Settings => vec![settings_command(&parse_settings(data))],
    }
}

/// Builds the Core Brain info card from `/api/stats`-like JSON plus the workspace path.
pub fn core_info(stats: &Value, workspace: &str) -> CoreInfoState {
    let n = |k: &str| stats.get(k).and_then(Value::as_u64).unwrap_or(0) as u32;
    CoreInfoState {
        workspace: workspace.to_string(),
        server_version: stats.get("version").and_then(Value::as_str).unwrap_or_default().to_string(),
        open_sessions: n("open"),
        closed_sessions: n("closed"),
        documents: n("documents"),
        active_goals: n("goals"),
    }
}

// ---------------------------------------------------------------------------------------------
// bridge -> Console
// ---------------------------------------------------------------------------------------------

fn toast(kind: ToastKind, text: impl Into<String>) -> ConsoleCommand {
    ConsoleCommand::SetToast { kind, text: text.into() }
}

fn sse_to_console(ev: ConsoleSseEvent) -> Vec<ConsoleCommand> {
    match ev {
        ConsoleSseEvent::SessionUpdated { session } => vec![ConsoleCommand::UpsertSession(session_summary(&session))],
        ConsoleSseEvent::SessionLog { session_id, text } => {
            vec![ConsoleCommand::AppendSessionLog { session_id, text }]
        }
        ConsoleSseEvent::SessionActivity { session_id, activity, reset } => {
            let reset = reset
                || (activity.bullets.is_empty()
                    && activity.files_changed.is_empty()
                    && activity.active_step.is_none()
                    && activity.logs.is_empty());
            vec![ConsoleCommand::SetSessionActivity {
                session_id,
                bullets: activity.bullets,
                files_changed: activity.files_changed,
                active_step: activity.active_step,
                logs: activity.logs,
                reset,
            }]
        }
        ConsoleSseEvent::SessionQueueUpdated { session_id, queue } => {
            vec![ConsoleCommand::SetSessionQueue { session_id, queue }]
        }
        ConsoleSseEvent::FocusSession { session_id } => {
            vec![ConsoleCommand::Open(ConsoleTarget::Session(session_id))]
        }
        ConsoleSseEvent::FocusProject { .. } => {
            vec![ConsoleCommand::Open(ConsoleTarget::Hub(ConsoleTab::Projects))]
        }
        // "something changed" notifications: the bridge refetches and sends fresh snapshots.
        _ => Vec::new(),
    }
}

/// Translates one bridge output into the Console commands that apply it (empty when the Console
/// has nothing to show for it). Raw hub JSON is parsed into typed model rows here.
pub fn bridge_event_to_console(cmd: ConsoleBridgeCommand) -> Vec<ConsoleCommand> {
    use ConsoleBridgeCommand as B;
    match cmd {
        B::SetSessions(list) => vec![ConsoleCommand::SetSessions(list.iter().map(session_summary).collect())],
        B::SetHistorySessions(list) => {
            vec![ConsoleCommand::SetHistory(list.iter().map(session_summary).collect())]
        }
        B::SetSessionDetail(d) => {
            let mut out = vec![ConsoleCommand::SetSessionDetail {
                session_id: d.session_id.clone(),
                session: d.session.as_ref().map(session_summary),
                turns: d.turns.iter().map(session_turn).collect(),
            }];
            if let Some(act) = d.activity {
                out.push(ConsoleCommand::SetSessionActivity {
                    session_id: d.session_id,
                    bullets: act.bullets,
                    files_changed: act.files_changed,
                    active_step: act.active_step,
                    logs: act.logs,
                    reset: false,
                });
            }
            out
        }
        B::SetSessionQueue { session_id, queue } => vec![ConsoleCommand::SetSessionQueue { session_id, queue }],
        B::SetSessionPermissions(p) => vec![ConsoleCommand::SetSessionPermissions {
            session_id: p.session_id.clone(),
            permissions: session_permissions(&p),
        }],
        B::SetApprovals(list) => vec![ConsoleCommand::SetApprovals(list.iter().map(session_approval).collect())],
        B::SetGoals(list) => vec![ConsoleCommand::SetGoals(list.iter().map(goal_summary).collect())],
        B::SetBatches(list) => {
            let mut by_goal: Vec<(i64, Vec<BatchRow>)> = Vec::new();
            for b in &list {
                let Some(gid) = b.goal_id else { continue };
                match by_goal.iter_mut().find(|(g, _)| *g == gid) {
                    Some((_, v)) => v.push(batch_row(b)),
                    None => by_goal.push((gid, vec![batch_row(b)])),
                }
            }
            by_goal
                .into_iter()
                .map(|(goal_id, batches)| ConsoleCommand::SetGoalBatches { goal_id, batches })
                .collect()
        }
        B::SetSettings(st) => vec![settings_command(&st)],
        B::SetModels(m) => model_commands(&m),
        B::SetHubCounts(counts) => vec![ConsoleCommand::SetHubCounts(
            counts.into_iter().map(|(h, n)| (hub_to_tab(h), n.min(u32::MAX as usize) as u32)).collect(),
        )],
        B::SetHubData { hub, data } => hub_data_to_console(hub, &data),
        B::SetLibrarySearch { query, results } => vec![ConsoleCommand::SetLibrarySearch {
            query,
            results: parse_library_docs(&results, "results"),
        }],
        B::SetSettingsChecks(v) => vec![ConsoleCommand::SetProgramChecks(parse_program_checks(&v))],
        B::SetVoiceKeys(v) => vec![ConsoleCommand::SetVoiceKeys(parse_voice_keys(&v))],
        B::SetLocalModelStatus { model, status } => {
            let model = match model.as_str() {
                "parakeet" => LocalVoiceModel::Parakeet,
                "kokoro" => LocalVoiceModel::Kokoro,
                _ => return Vec::new(),
            };
            match lenient::<LocalModelStatus>(&status) {
                Some(status) => vec![ConsoleCommand::SetLocalModelStatus { model, status }],
                None => Vec::new(),
            }
        }
        B::SseEvent(ev) => sse_to_console(ev),
        B::SessionCreated { session_id, .. } => vec![ConsoleCommand::Open(ConsoleTarget::Session(session_id))],
        B::BatchCreated { batch } => {
            let mut out = vec![toast(ToastKind::Success, format!("Batch #{} started", batch.id))];
            if let Some(gid) = batch.goal_id {
                out.push(ConsoleCommand::Navigate(ConsoleTarget::Goal(gid)));
            }
            out
        }
        B::GateCommitted { proposal_id, .. } => {
            vec![toast(ToastKind::Success, format!("Committed gate #{proposal_id}"))]
        }
        B::Note(text) => vec![toast(ToastKind::Info, text)],
        B::Error(text) => vec![toast(ToastKind::Error, text)],
        B::AttachmentUploaded { target_kind, target_id, path } => {
            insert_attachment_ref(&target_kind, target_id, format!("[image: {path}]"))
        }
        B::TextAttachmentUploaded { target_kind, target_id, path, chars, lines } => {
            insert_attachment_ref(
                &target_kind,
                target_id,
                format!("[pasted text ({chars} chars, {lines} lines): {path}]"),
            )
        }
        B::Dictation(phase) => vec![ConsoleCommand::SetDictation(match phase {
            DictationPhase::Idle => ConsoleDictation::Off,
            DictationPhase::Listening => ConsoleDictation::Recording,
            DictationPhase::Transcribing => ConsoleDictation::Transcribing,
        })],
        B::DictationText(text) => vec![ConsoleCommand::DictationResult(text)],
        // Partial goal slices / raw panels with no stand-alone Console command (see module docs).
        B::SetParked(_)
        | B::SetGoalEvents { .. }
        | B::SetProposals(_)
        | B::SetGateDiff(_)
        | B::SetBatchDetail(_)
        | B::SetLinkFiles { .. }
        | B::SetLinkMap { .. }
        | B::SetPluginInspect(_)
        | B::SetPluginConfig { .. }
        | B::SetDriveStatus(_)
        | B::SetStudyState(_)
        | B::MessageSent { .. } => Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// Console -> bridge
// ---------------------------------------------------------------------------------------------

fn target_to_bridge(target: ConsoleTarget, refresh: bool) -> ConsoleBridgeEvent {
    match target {
        ConsoleTarget::Hub(tab) => match tab_to_hub(tab) {
            Some(hub) => ConsoleBridgeEvent::LoadHub(hub),
            None => ConsoleBridgeEvent::RefreshHubCounts,
        },
        ConsoleTarget::Session(id) if refresh => ConsoleBridgeEvent::LoadSession { session_id: id },
        ConsoleTarget::Session(id) => ConsoleBridgeEvent::SelectSession(Some(id)),
        ConsoleTarget::Goal(id) => ConsoleBridgeEvent::SelectGoal(Some(id)),
        ConsoleTarget::Setup if refresh => ConsoleBridgeEvent::RunSettingsChecks,
        ConsoleTarget::Setup => ConsoleBridgeEvent::LoadHub(HubId::Settings),
    }
}

/// `POST /api/batches` body (`StartBatchRequest`) for a reviewed draft; skipped tasks are left out.
pub fn batch_payload(draft: &BatchDraft) -> Value {
    let active: Vec<_> = draft.tasks.iter().filter(|t| !t.skip).collect();
    let consume: Vec<i64> = active.iter().map(|t| t.proposal_id).filter(|id| *id > 0).collect();
    let tasks: Vec<Value> = active
        .iter()
        .map(|t| {
            json!({
                "title": t.title,
                "prompt": t.prompt,
                "extraContext": t.extra_context,
                "wave": t.wave.max(1),
                "engine": t.engine.as_str(),
                "model": non_empty(&t.model),
            })
        })
        .collect();
    let mut body = Map::new();
    body.insert("title".into(), json!(draft.title));
    if let Some(g) = draft.goal_id {
        body.insert("goalId".into(), json!(g));
    }
    if let Some(s) = draft.source_session_id.as_deref().and_then(non_empty) {
        body.insert("sourceSessionId".into(), json!(s));
    }
    if let Some(r) = non_empty(&draft.repo_root) {
        body.insert("repoRoot".into(), json!(r));
    }
    if draft.max_concurrency > 0 {
        body.insert("maxConcurrency".into(), json!(draft.max_concurrency));
    }
    if !consume.is_empty() {
        body.insert("proposalIdsToConsume".into(), json!(consume));
    }
    body.insert("tasks".into(), Value::Array(tasks));
    Value::Object(body)
}

/// Translates one Console action into the bridge request that carries it out; `None` for
/// window-local lifecycle events the bridge doesn't act on.
pub fn console_command_to_bridge(ev: ConsoleEvent) -> Option<ConsoleBridgeEvent> {
    use ConsoleBridgeEvent as B;
    use ConsoleEvent as E;
    Some(match ev {
        E::Ready { .. } | E::Failed(_) => return None,
        E::VisibilityChanged(true) => B::Opened,
        E::VisibilityChanged(false) | E::Exited => B::Closed,
        E::TargetChanged(t) => target_to_bridge(t, false),
        E::RefreshRequested(t) => target_to_bridge(t, true),

        // Sessions
        E::CreateSession { prompt, engine, project, goal_id: Some(id) } => {
            let _ = project; // the goal already pins the project
            B::StartForGoal { id, prompt, engine: engine.map(|e| e.as_str().to_string()), model: None }
        }
        E::StartGoalChat { goal_id, prompt, engine, model } => B::StartForGoal {
            id: goal_id,
            prompt,
            engine: Some(engine.as_str().to_string()),
            model: model.as_deref().and_then(non_empty),
        },
        E::SessionUi(_) | E::GoalUi(_) => return None,
        E::CreateSession { prompt, engine, project, goal_id: None } => B::CreateSession {
            prompt,
            engine: engine.map(|e| e.as_str().to_string()),
            project: project.as_deref().and_then(non_empty),
        },
        E::SendMessage { session_id, prompt, redirect, queue } => {
            B::SendMessage { session_id, prompt, redirect: Some(redirect), queue: Some(queue) }
        }
        E::StopSession { session_id } => B::StopSession { session_id },
        E::CloseSession { session_id } => B::CloseSession { session_id },
        E::RemoveQueueItem { session_id, index } => B::RemoveSessionQueueItem { session_id, index },
        E::AnswerApproval { id, allow, answers_json, message } => B::AnswerApproval {
            id,
            allow,
            answers: answers_json
                .filter(|s| !s.trim().is_empty())
                .map(|s| serde_json::from_str(&s).unwrap_or(Value::String(s))),
            message,
        },
        E::UpdateSessionPermissions { session_id, dirs, mcp, permission_mode } => B::UpdateSessionPermissions {
            session_id,
            dirs: Some(dirs),
            mcp: Some(mcp),
            permission_mode: Some(permission_mode.map(|m| permission_mode_str(m).to_string())),
            resume_prompt: None,
        },
        E::SetSessionGoal { session_id, goal_id } => B::SetSessionGoal { session_id, goal_id },

        // Goals, proposals & batches
        E::ApproveProposal { proposal_id, engine } => B::ApproveProposal {
            id: proposal_id,
            details: None,
            engine: engine.map(|e| e.as_str().to_string()),
            fresh: false,
        },
        E::DismissProposal { proposal_id } => B::DismissProposal { id: proposal_id },
        E::PromoteProposalToGoal { proposal_id, done_when, non_goals } => {
            B::PromoteProposal { id: proposal_id, done_when, non_goals }
        }
        E::UpdateGoal { goal_id, title, done_when, non_goals } => B::UpdateGoal {
            id: goal_id,
            patch: json!({ "title": title, "doneWhen": done_when, "nonGoals": non_goals }),
        },
        E::ToggleGoalAutopilot { goal_id, autopilot } => {
            B::UpdateGoal { id: goal_id, patch: json!({ "autopilot": autopilot }) }
        }
        E::CloseGoal { goal_id, status } => {
            B::UpdateGoal { id: goal_id, patch: json!({ "status": status.as_str() }) }
        }
        E::ReopenGoal { goal_id } => B::ReopenGoal { id: goal_id, reason: "Reopened from the Console".into() },
        E::DismissParked { idea_id } => B::DismissParked { id: idea_id },
        E::LaunchBatch(draft) => B::CreateBatch { payload: batch_payload(&draft) },
        E::CancelBatch { batch_id } => B::CancelBatch { id: batch_id },
        E::MergeBatch { batch_id } => B::MergeBatch { id: batch_id },
        E::ResolveBatch { batch_id } => B::ResolveBatch { id: batch_id },
        E::ReviewBatch { batch_id, profile } => B::ReviewBatch { id: batch_id, profile },
        E::FixBatchFindings { batch_id, finding_ids } => {
            B::FixBatchFindings { id: batch_id, finding_ids }
        }

        // Work hubs
        E::CreateProject { name, category } => B::UpdateProject {
            name: name.trim().to_string(),
            category: non_empty(&category),
            archived: None,
            tools: None,
        },
        E::ArchiveProject { name, archived } => {
            B::UpdateProject { name, category: None, archived: Some(archived), tools: None }
        }
        E::DeleteProject { name } => B::DeleteProject { name },
        E::TagProjectItem { kind, item_ref, project } => B::TagProject { kind, item_ref, project },
        E::RunJob { job_id } => B::RunJobNow { key: job_id.to_string() },
        E::ToggleJob { job_id, enabled } => B::UpdateJob { key: job_id.to_string(), patch: json!({ "enabled": enabled }) },
        E::ApproveJob { job_id } => B::UpdateJob { key: job_id.to_string(), patch: json!({ "approved": true }) },
        E::DeleteJob { job_id } => B::DeleteJob { key: job_id.to_string() },
        E::RunShortcut { shortcut_id, values } => B::OpenShortcut { id: shortcut_id, values },
        E::CreateShortcut { label, kind, value } => {
            let kind = serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "url".into());
            B::AddShortcut { label, kind, value }
        }
        E::DeleteShortcut { shortcut_id } => B::DeleteShortcut { id: shortcut_id },
        E::AddNote { text } => B::AddNote { text },
        E::UpdateNote { note_id, text } => B::UpdateNote { id: note_id, text },
        E::DeleteNote { note_id } => B::DeleteNote { id: note_id },
        E::SearchLibrary { query } => B::SearchLibrary { query },
        E::RevealLibraryPath { path } => B::RevealLibraryPath { path },
        E::TrashLibraryDoc { path } => B::TrashLibraryDoc { path },
        E::AddLink { path, each: true, .. } => B::AddEachLink { path },
        E::AddLink { name, path, each: false } => B::AddLink { name, path },
        E::RemoveLink { name } => B::DeleteLink { name },
        E::BuildCodeMap { link_name } => B::BuildLinkMap { name: link_name, force: false, tokens: None },
        E::SearchHistory { query } => B::SearchHistory { query: non_empty(&query) },
        E::CreateLearnSubject { name } => B::CreateLearnSubject { name },
        E::StartStudy { subject } => B::StudyAction {
            action: "start".into(),
            payload: match subject.as_deref().and_then(non_empty) {
                Some(s) => json!({ "subject": s }),
                None => json!({}),
            },
        },
        E::RunRoutine { name } => B::RunRoutine { name },
        E::DeleteRoutine { name } => B::DeleteRoutine { name },
        E::SaveMemory { key, content, kind, project } => B::CreateMemory {
            key,
            content,
            kind,
            project: project.as_deref().and_then(non_empty),
            source_session: None,
        },
        E::DeleteMemory { id } => B::DeleteMemory { id: id.trim().parse().ok()? },

        // System hubs
        E::TogglePlugin { name, enabled } => B::TogglePlugin { name, enabled },
        E::RemovePlugin { name } => B::DeletePlugin { name },
        E::InstallPlugin { source, target, custom_name } => {
            B::InstallPlugin { source, target, name: custom_name.as_deref().and_then(non_empty) }
        }
        E::AddMcpServer { name, server_type, command, args, url } => {
            let mut p = Map::new();
            p.insert("name".into(), json!(name.trim()));
            p.insert("serverType".into(), json!(non_empty(&server_type).unwrap_or_else(|| "stdio".into())));
            if let Some(c) = command.as_deref().and_then(non_empty) {
                p.insert("command".into(), json!(c));
            }
            if !args.is_empty() {
                p.insert("args".into(), json!(args));
            }
            if let Some(u) = url.as_deref().and_then(non_empty) {
                p.insert("url".into(), json!(u));
            }
            B::AddMcp { payload: Value::Object(p) }
        }
        E::RemoveMcpServer { name } => B::DeleteMcp { name },

        // Settings & setup
        E::SaveSettings(values) => B::UpdateSettings { patch: serde_json::to_value(values).ok()? },
        E::SetWorkspace { path } => B::ChooseWorkspace { path },
        E::SaveVoiceKey { provider, value } => B::SaveVoiceKey { provider, api_key: value },
        E::ClearVoiceKey { provider } => B::DeleteVoiceKey { provider },
        E::RefreshProgramChecks => B::RunSettingsChecks,
        E::TestClaude => B::TestClaudeCheck,
        // `PATCH /api/settings {}` just saves settings.json, which is how setup finishes.
        E::CompleteSetup => B::UpdateSettings { patch: json!({}) },
        E::RefreshLocalVoiceModels => B::LoadLocalVoiceModels,
        E::InstallLocalVoiceModel { model, variant } => B::InstallLocalVoiceModel {
            model: match model {
                LocalVoiceModel::Parakeet => "parakeet".into(),
                LocalVoiceModel::Kokoro => "kokoro".into(),
            },
            variant,
        },

        // Dictation & image / large-text paste
        E::PasteImage { target, mime, bytes } => {
            let (target_kind, target_id) = paste_target_parts(target);
            B::UploadAttachment { target_kind, target_id, mime: mime.to_string(), bytes }
        }
        E::PasteText { target, text } => {
            let (target_kind, target_id) = paste_target_parts(target);
            B::UploadTextAttachment { target_kind, target_id, text }
        }
        E::DictationToggle => B::DictationToggle,
        E::DictationStop => B::DictationStop,
        E::DictationCancel => B::DictationCancel,
    })
}

fn paste_target_parts(target: PasteTarget) -> (String, String) {
    match target {
        PasteTarget::Session(id) => ("session".to_string(), id),
        PasteTarget::GoalChat(gid) => ("goal".to_string(), gid.to_string()),
    }
}

fn insert_attachment_ref(target_kind: &str, target_id: String, reference: String) -> Vec<ConsoleCommand> {
    let target = match target_kind {
        "goal" => target_id.parse::<i64>().ok().map(PasteTarget::GoalChat),
        "session" => Some(PasteTarget::Session(target_id)),
        _ => None,
    };
    match target {
        Some(t) => vec![ConsoleCommand::InsertImageRef { target: t, reference }],
        None => Vec::new(),
    }
}

/// Convenience: `HashMap<HubId, usize>` badge counts keyed by Console tab.
pub fn hub_counts_to_tabs(counts: &HashMap<HubId, usize>) -> HashMap<ConsoleTab, u32> {
    counts.iter().map(|(h, n)| (hub_to_tab(*h), (*n).min(u32::MAX as usize) as u32)).collect()
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_bridge::{parse_approvals, parse_batches, parse_goals, ConsoleSessionDetail};
    use island_gpui::console::model::{DraftBatchTask, JobKind, ShortcutKind};

    fn one(cmd: ConsoleBridgeCommand) -> ConsoleCommand {
        let mut v = bridge_event_to_console(cmd);
        assert_eq!(v.len(), 1, "expected exactly one command, got {v:?}");
        v.remove(0)
    }

    #[test]
    fn hub_tab_roundtrip() {
        for hub in HubId::ALL {
            assert_eq!(tab_to_hub(hub_to_tab(hub)), Some(hub));
        }
        assert_eq!(tab_to_hub(ConsoleTab::CoreBrain), None);
    }

    #[test]
    fn lenient_keeps_row_when_one_field_is_bad() {
        let v = json!({ "id": 3, "name": "sync", "kind": "weird", "everyMin": "soon", "enabled": true, "prompt": null });
        let row: JobRow = lenient(&v).unwrap();
        assert_eq!((row.id, row.name.as_str(), row.enabled), (3, "sync", true));
        assert_eq!(row.kind, JobKind::Tool);
        assert_eq!(row.every_min, 0);
        assert!(lenient::<JobRow>(&json!("nope")).is_none());
    }

    #[test]
    fn sessions_and_detail_map() {
        let rows = parse_sessions(
            &json!({ "sessions": [{ "id": "s1", "title": "T", "status": "running", "goalId": 7, "updatedAt": "2" }] }),
            false,
        );
        match one(ConsoleBridgeCommand::SetSessions(rows.clone())) {
            ConsoleCommand::SetSessions(list) => {
                assert_eq!(list[0].id, "s1");
                assert_eq!(list[0].goal_id, Some(7));
                assert!(list[0].is_running());
            }
            other => panic!("{other:?}"),
        }
        let detail = ConsoleSessionDetail {
            session_id: "s1".into(),
            session: rows.first().cloned(),
            turns: vec![
                ConsoleSessionTurn { id: 1, role: "user".into(), text: "hi".into(), created_at: String::new() },
                ConsoleSessionTurn { id: 2, role: "assistant".into(), text: "yo".into(), created_at: String::new() },
                ConsoleSessionTurn { id: 3, role: "error".into(), text: "x".into(), created_at: String::new() },
            ],
            activity: None,
        };
        match one(ConsoleBridgeCommand::SetSessionDetail(detail)) {
            ConsoleCommand::SetSessionDetail { session_id, session, turns } => {
                assert_eq!(session_id, "s1");
                assert!(session.is_some());
                let roles: Vec<_> = turns.iter().map(|t| t.role).collect();
                assert_eq!(roles, vec![TurnRole::User, TurnRole::Agent, TurnRole::Error]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn permissions_parse_modes_links_and_services() {
        let p = ConsoleSessionPermissions {
            session_id: "s".into(),
            engine: "claude".into(),
            dirs: vec!["C:/a".into()],
            mcp: vec!["jira".into()],
            permission_mode: Some("bypassPermissions".into()),
            default_permission_mode: "auto".into(),
            available_links: vec![json!({ "name": "relie", "path": "C:/r" }), json!(5)],
            available_services: vec![json!({ "server": "jira", "alias": "j" })],
        };
        let sp = session_permissions(&p);
        assert_eq!(sp.permission_mode, Some(PermissionMode::BypassPermissions));
        assert_eq!(sp.default_permission_mode, PermissionMode::Auto);
        assert_eq!(sp.available_links, vec![AvailableLink { name: "relie".into(), path: "C:/r".into() }]);
        assert_eq!(sp.available_services[0].alias, "j");
        assert_eq!(parse_permission_mode("nonsense"), None);
    }

    #[test]
    fn approvals_extract_questions() {
        let list = parse_approvals(&json!([
            { "id": "a1", "sessionId": "s1", "tool": "Bash", "input": { "command": "ls" } },
            { "id": "a2", "session": "s2", "tool": "AskUserQuestion", "input": { "questions": [
                { "header": "Pick", "question": "Which?", "multiSelect": true,
                  "options": [{ "label": "A", "description": "first" }, { "label": "B" }] },
                { "question": "" }
            ] } }
        ]));
        match one(ConsoleBridgeCommand::SetApprovals(list)) {
            ConsoleCommand::SetApprovals(a) => {
                assert!(!a[0].is_question());
                assert_eq!(a[1].session_id.as_deref(), Some("s2"));
                assert_eq!(a[1].questions.len(), 1);
                let q = &a[1].questions[0];
                assert!(q.multi_select);
                assert_eq!(q.options[0].description.as_deref(), Some("first"));
                assert_eq!(q.options[1].label, "B");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn goals_map_status_and_kind() {
        let goals = parse_goals(&json!({ "goals": [
            { "id": 58, "title": "Drawer", "status": "working", "kind": "goal", "autopilot": true, "gates": 1 },
            { "id": 5, "title": "Loose", "status": "open", "kind": "group" }
        ] }));
        match one(ConsoleBridgeCommand::SetGoals(goals)) {
            ConsoleCommand::SetGoals(g) => {
                assert_eq!(g[0].status, GoalStatus::Working);
                assert!(g[0].autopilot);
                assert_eq!(g[0].gates, 1);
                assert_eq!(g[1].kind, GoalKind::Group);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn batches_group_by_goal_and_parse_tasks() {
        let batches = parse_batches(&json!({ "batches": [
            { "id": 14, "goalId": 58, "title": "B14", "status": "running", "repoRoot": "C:/r",
              "baseBranch": "main", "integrationBranch": "relie/goal-58-b14", "maxConcurrency": 4,
              "tasks": [{ "id": 87, "ord": 1, "wave": 1, "title": "map", "status": "running", "sessionId": null }] },
            { "id": 15, "goalId": 58, "title": "B15", "status": "done" },
            { "id": 2, "title": "loose", "status": "done" }
        ] }));
        let cmds = bridge_event_to_console(ConsoleBridgeCommand::SetBatches(batches));
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            ConsoleCommand::SetGoalBatches { goal_id, batches } => {
                assert_eq!(*goal_id, 58);
                assert_eq!(batches.len(), 2);
                let b = &batches[0];
                assert_eq!((b.integration_branch.as_str(), b.max_concurrency), ("relie/goal-58-b14", 4));
                assert_eq!(b.tasks[0].id, 87);
                assert_eq!(b.tasks[0].batch_id, 14);
                assert_eq!(b.tasks[0].session_id, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn batches_map_decision_packet_and_review_actions() {
        let batches = parse_batches(&json!({ "batches": [{
            "id": 99,
            "goalId": 58,
            "title": "B99",
            "status": "completed",
            "riskTier": "critical",
            "preflightJson": r#"{"changedFiles":["a.rs"],"insertions":10,"deletions":2,"verifyPassed":false,"riskTier":"critical"}"#,
            "reviews": [{
                "id": 3,
                "batchId": 99,
                "round": 1,
                "status": "completed",
                "verdict": "CHANGES_REQUESTED",
                "summary": "Fix null check",
                "resultJson": r#"{"verdict":"CHANGES_REQUESTED","summary":"Fix null check","findings":[{"id":"F1","severity":"blocker","location":"a.rs:5","summary":"Handle None"}]}"#
            }]
        }] }));
        let row = batch_row(&batches[0]);
        assert_eq!(row.risk_tier, Some(RiskTier::Critical));
        assert_eq!(row.preflight.as_ref().unwrap().verify_passed, Some(false));
        assert_eq!(row.reviews.len(), 1);
        assert_eq!(row.reviews[0].parsed_result().unwrap().findings[0].id, "F1");

        assert_eq!(
            console_command_to_bridge(ConsoleEvent::ReviewBatch {
                batch_id: 99,
                profile: Some("two-stage".into()),
            }),
            Some(ConsoleBridgeEvent::ReviewBatch {
                id: 99,
                profile: Some("two-stage".into()),
            })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::FixBatchFindings {
                batch_id: 99,
                finding_ids: vec!["F1".into()],
            }),
            Some(ConsoleBridgeEvent::FixBatchFindings {
                id: 99,
                finding_ids: vec!["F1".into()],
            })
        );
    }

    #[test]
    fn goal_detail_assembles_filtered_slices() {
        let goals = parse_goals(&json!({ "goals": [{ "id": 1, "title": "G" }] }));
        let proposals = vec![
            ConsoleProposalRow {
                id: 10,
                session_id: Some("s".into()),
                goal_id: Some(1),
                project: None,
                kind: "gate".into(),
                title: "Push".into(),
                body: String::new(),
                status: "open".into(),
                created_at: String::new(),
                raw: json!({ "id": 10, "text": "Push relie", "engine": "agy" }),
            },
            ConsoleProposalRow {
                id: 11,
                session_id: None,
                goal_id: Some(2),
                project: None,
                kind: "step".into(),
                title: "Other".into(),
                body: String::new(),
                status: "open".into(),
                created_at: String::new(),
                raw: json!({}),
            },
        ];
        let events = vec![ConsoleGoalEvent {
            id: 1,
            goal_id: 1,
            kind: "status".into(),
            detail: "open→working".into(),
            session_id: None,
            created_at: "t".into(),
        }];
        match goal_detail_command(1, &goals, &proposals, &events, &[], &[], &[]) {
            ConsoleCommand::SetGoalDetail { goal, proposals, events, .. } => {
                assert_eq!(goal.unwrap().title, "G");
                assert_eq!(proposals.len(), 1);
                assert_eq!(proposals[0].kind, ProposalKind::Gate);
                assert_eq!(proposals[0].text, "Push relie");
                assert_eq!(proposals[0].engine, Some(ConsoleEngine::Agy));
                assert_eq!(events[0].data, "open→working");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn hub_projects() {
        let data = json!({
            "projects": ["Engineering"], "archived": ["Old"],
            "meta": [{ "name": "Old", "category": null, "archived": true, "tools": ["jira"] }],
            "items": [{ "kind": "library", "ref": "library/Relie", "project": "Engineering" }],
            "contexts": { "Engineering": { "lastDone": "x", "next": [{ "index": 0, "text": "y", "done": false }], "notes": "", "raw": "r" } }
        });
        match one(ConsoleBridgeCommand::SetHubData { hub: HubId::Projects, data }) {
            ConsoleCommand::SetProjects { projects, archived, meta, items, contexts } => {
                assert_eq!(projects, vec!["Engineering"]);
                assert_eq!(archived, vec!["Old"]);
                assert!(meta[0].archived);
                assert_eq!(items[0].item_ref, "library/Relie");
                assert_eq!(contexts["Engineering"].next[0].text, "y");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn hub_jobs_shortcuts_links_mcps() {
        let jobs = parse_jobs(&json!({ "jobs": [{ "id": 1, "name": "jira", "kind": "agent", "args": ["a"],
            "everyMin": 60, "enabled": true, "approved": false, "createdBy": "ui", "nextRunAt": 99, "outDir": null }] }));
        assert_eq!(jobs[0].kind, JobKind::Agent);
        assert_eq!((jobs[0].every_min, jobs[0].next_run_at), (60, Some(99)));

        let sc = parse_shortcuts(&json!({ "shortcuts": [{ "id": 4, "label": "Ask", "kind": "prompt", "value": "hi {x}" }] }));
        assert_eq!(sc[0].kind, ShortcutKind::Prompt);

        let links = parse_links(&json!({ "links": [{ "name": "relie", "path": "C:/r", "createdAt": "t", "mapped": true, "architecture": false }, { "path": "nameless" }] }));
        assert_eq!(links.len(), 1);
        assert!(links[0].mapped);

        let mcps = parse_mcps(&json!({ "servers": [{ "name": "atl", "alias": "atl", "serverType": "http",
            "url": "https://x", "args": [], "env": {}, "source": "workspace", "readOnly": true }] }));
        assert_eq!((mcps[0].server_type.as_str(), mcps[0].read_only), ("http", true));
    }

    #[test]
    fn hub_plugins_flatten_config() {
        let data = json!({ "plugins": [{
            "name": "jira-api", "dir": "C:/p", "private": false, "enabled": true, "source": "builtin",
            "mention": "@jira", "skills": [{ "name": "jira-api", "description": "d", "file": "C:/p/SKILL.md" }],
            "tools": [{ "name": "jira-api.ps1", "description": "t", "command": "powershell" }],
            "config": { "secret": "jira", "fields": [{ "name": "token", "label": "Token", "placeholder": "", "type": "password", "required": true }], "configured": true }
        }] });
        match one(ConsoleBridgeCommand::SetHubData { hub: HubId::Plugins, data }) {
            ConsoleCommand::SetPlugins(p) => {
                assert_eq!(p[0].skills[0].file, "C:/p/SKILL.md");
                assert_eq!(p[0].tools[0].command, "powershell");
                assert_eq!(p[0].config_fields[0].field_type.as_deref(), Some("password"));
                assert_eq!(p[0].config_fields[0].placeholder, None);
                assert_eq!(p[0].configured, Some(true));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn hub_library_and_search() {
        let data = json!({
            "documents": [{ "path": "Relie/a.md", "name": "a.md", "category": "Relie", "size": 10, "modified": "t", "pages": null, "summary": "s" }],
            "folders": ["Relie"],
            "gaps": { "Relie": ["a.md"] }
        });
        match one(ConsoleBridgeCommand::SetHubData { hub: HubId::Library, data }) {
            ConsoleCommand::SetLibrary { documents, folders, gaps } => {
                assert_eq!((documents[0].size, documents[0].pages), (10, None));
                assert_eq!(folders, vec!["Relie"]);
                assert_eq!(gaps["Relie"], vec!["a.md"]);
            }
            other => panic!("{other:?}"),
        }
        let results = json!({ "results": [{ "path": "Relie/a.md", "name": "a.md", "category": "Relie", "snippet": "[hit]" }] });
        match one(ConsoleBridgeCommand::SetLibrarySearch { query: "hit".into(), results }) {
            ConsoleCommand::SetLibrarySearch { query, results } => {
                assert_eq!(query, "hit");
                assert_eq!(results[0].snippet.as_deref(), Some("[hit]"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn hub_learn_routines_memories_history() {
        match one(ConsoleBridgeCommand::SetHubData {
            hub: HubId::Learn,
            data: json!({ "subjects": [{ "name": "Rust", "cards": 5, "new": 2, "due": 1, "learned": 2,
                "newToday": 0, "newPerDay": 20, "pending": ["x.pdf"], "lastStudied": 3, "ready": 3 }], "problems": ["bad card"] }),
        }) {
            ConsoleCommand::SetLearn { subjects, problems } => {
                assert_eq!((subjects[0].new_cards, subjects[0].ready), (2, 3));
                assert_eq!(subjects[0].pending, vec!["x.pdf"]);
                assert_eq!(problems, vec!["bad card"]);
            }
            other => panic!("{other:?}"),
        }

        let r = parse_routines(&json!({ "routines": [{ "name": "morning", "steps": [{ "tool": "music", "args": { "q": "jazz" } }],
            "createdAt": "t", "lastRunAt": null, "runCount": 2 }] }));
        assert_eq!(r[0].steps[0].args_json, r#"{"q":"jazz"}"#);
        assert_eq!(r[0].run_count, 2);

        let m = parse_memories(&json!({ "memories": [{ "id": 42, "key": "k", "content": "c", "kind": "fact", "project": null, "createdAt": "t", "updatedAt": "u" }] }));
        assert_eq!(m[0].id, "42");
        assert_eq!(parse_memories(&json!([{ "id": 1, "key": "bare" }]))[0].key, "bare");

        match one(ConsoleBridgeCommand::SetHubData {
            hub: HubId::History,
            data: json!({ "sessions": [{ "id": "old", "status": "closed", "updatedAt": "1" }] }),
        }) {
            ConsoleCommand::SetHistory(s) => assert!(s[0].is_closed()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn settings_models_checks_voice_keys() {
        let data = json!({ "settings": { "workMin": 25, "engine": "agy", "permissionMode": "auto", "ttsRate": "fast" },
            "firstRun": true, "workspace": "C:/ws", "nextWorkspace": null });
        match one(ConsoleBridgeCommand::SetHubData { hub: HubId::Settings, data }) {
            ConsoleCommand::SetSettings { values, first_run, workspace, next_workspace } => {
                assert_eq!(values.work_min, 25);
                assert_eq!(values.engine, ConsoleEngine::Agy);
                assert_eq!(values.permission_mode, PermissionMode::Auto);
                assert_eq!(values.tts_rate, 1.0, "bad field falls back to default");
                assert!(first_run);
                assert_eq!((workspace.as_str(), next_workspace), ("C:/ws", None));
            }
            other => panic!("{other:?}"),
        }

        let cat = crate::console_bridge::parse_models(&json!({ "claude": [{ "id": "opus" }], "agy": [{ "id": "g", "label": "Gemini" }] }));
        let cmds = bridge_event_to_console(ConsoleBridgeCommand::SetModels(cat));
        assert_eq!(cmds.len(), 2);
        assert!(matches!(&cmds[1], ConsoleCommand::SetModels { engine: ConsoleEngine::Agy, models } if models[0].label == "Gemini"));

        match one(ConsoleBridgeCommand::SetSettingsChecks(json!({ "checks": [{ "name": "git", "required": true, "what": "w", "install": "i", "found": null }] }))) {
            ConsoleCommand::SetProgramChecks(c) => assert_eq!((c[0].name.as_str(), c[0].found.clone()), ("git", None)),
            other => panic!("{other:?}"),
        }

        match one(ConsoleBridgeCommand::SetVoiceKeys(json!({ "openai": { "configured": true, "source": "env" }, "groq": { "configured": false, "source": null } }))) {
            ConsoleCommand::SetVoiceKeys(k) => {
                assert_eq!(k[0].provider, "groq");
                assert!(k[1].configured);
                assert_eq!(k[1].source.as_deref(), Some("env"));
            }
            other => panic!("{other:?}"),
        }

        match one(ConsoleBridgeCommand::SetLocalModelStatus {
            model: "kokoro".into(),
            status: json!({
                "installed": true,
                "loaded": false,
                "activeVariant": "fp16",
                "recommendedVariant": "fp16",
                "variants": { "fp16": { "installed": true }, "int8": { "installed": false } },
                "gpuName": "NVIDIA RTX 4050",
                "gpuVramMb": 6144
            }),
        }) {
            ConsoleCommand::SetLocalModelStatus { model, status } => {
                assert_eq!(model, LocalVoiceModel::Kokoro);
                assert_eq!(status.recommended_variant.as_deref(), Some("fp16"));
                assert_eq!(status.gpu_vram_mb, Some(6144));
                assert!(status.variants.as_ref().and_then(|v| v.fp16.as_ref()).is_some_and(|v| v.installed));
            }
            other => panic!("{other:?}"),
        }

        assert_eq!(
            console_command_to_bridge(ConsoleEvent::RefreshLocalVoiceModels),
            Some(ConsoleBridgeEvent::LoadLocalVoiceModels)
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::InstallLocalVoiceModel {
                model: LocalVoiceModel::Parakeet,
                variant: Some("fp16".into()),
            }),
            Some(ConsoleBridgeEvent::InstallLocalVoiceModel {
                model: "parakeet".into(),
                variant: Some("fp16".into()),
            })
        );
    }

    #[test]
    fn hub_counts_sse_and_feedback() {
        let mut counts = HashMap::new();
        counts.insert(HubId::Jobs, 3usize);
        match one(ConsoleBridgeCommand::SetHubCounts(counts)) {
            ConsoleCommand::SetHubCounts(m) => assert_eq!(m[&ConsoleTab::Jobs], 3),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            one(ConsoleBridgeCommand::SseEvent(ConsoleSseEvent::SessionLog { session_id: "s".into(), text: "t".into() })),
            ConsoleCommand::AppendSessionLog { .. }
        ));
        assert_eq!(
            one(ConsoleBridgeCommand::SseEvent(ConsoleSseEvent::FocusSession { session_id: "s".into() })),
            ConsoleCommand::Open(ConsoleTarget::Session("s".into()))
        );
        assert!(bridge_event_to_console(ConsoleBridgeCommand::SseEvent(ConsoleSseEvent::JobsChanged)).is_empty());
        assert!(bridge_event_to_console(ConsoleBridgeCommand::SetParked(vec![])).is_empty());
        assert_eq!(
            one(ConsoleBridgeCommand::Error("boom".into())),
            ConsoleCommand::SetToast { kind: ToastKind::Error, text: "boom".into() }
        );
        assert_eq!(
            one(ConsoleBridgeCommand::SessionCreated { session_id: "n".into(), project: None }),
            ConsoleCommand::Open(ConsoleTarget::Session("n".into()))
        );
    }

    #[test]
    fn console_lifecycle_and_navigation() {
        assert_eq!(console_command_to_bridge(ConsoleEvent::Ready { hwnd: 1 }), None);
        assert_eq!(console_command_to_bridge(ConsoleEvent::VisibilityChanged(true)), Some(ConsoleBridgeEvent::Opened));
        assert_eq!(console_command_to_bridge(ConsoleEvent::Exited), Some(ConsoleBridgeEvent::Closed));
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::TargetChanged(ConsoleTarget::Hub(ConsoleTab::Jobs))),
            Some(ConsoleBridgeEvent::LoadHub(HubId::Jobs))
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::TargetChanged(ConsoleTarget::Hub(ConsoleTab::CoreBrain))),
            Some(ConsoleBridgeEvent::RefreshHubCounts)
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::TargetChanged(ConsoleTarget::Session("s".into()))),
            Some(ConsoleBridgeEvent::SelectSession(Some("s".into())))
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::RefreshRequested(ConsoleTarget::Session("s".into()))),
            Some(ConsoleBridgeEvent::LoadSession { session_id: "s".into() })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::TargetChanged(ConsoleTarget::Goal(9))),
            Some(ConsoleBridgeEvent::SelectGoal(Some(9)))
        );
    }

    #[test]
    fn console_session_and_goal_actions() {
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::CreateSession {
                prompt: "p".into(),
                engine: Some(ConsoleEngine::Agy),
                project: Some(" ".into()),
                goal_id: None
            }),
            Some(ConsoleBridgeEvent::CreateSession { prompt: "p".into(), engine: Some("agy".into()), project: None })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::CreateSession { prompt: "p".into(), engine: None, project: None, goal_id: Some(58) }),
            Some(ConsoleBridgeEvent::StartForGoal { id: 58, prompt: "p".into(), engine: None, model: None })
        );
        match console_command_to_bridge(ConsoleEvent::AnswerApproval {
            id: "a".into(),
            allow: true,
            answers_json: Some(r#"{"Which?":"A"}"#.into()),
            message: None,
        }) {
            Some(ConsoleBridgeEvent::AnswerApproval { answers: Some(v), .. }) => assert_eq!(v["Which?"], "A"),
            other => panic!("{other:?}"),
        }
        match console_command_to_bridge(ConsoleEvent::UpdateSessionPermissions {
            session_id: "s".into(),
            dirs: vec![],
            mcp: vec!["jira".into()],
            permission_mode: Some(PermissionMode::BypassPermissions),
        }) {
            Some(ConsoleBridgeEvent::UpdateSessionPermissions { permission_mode, mcp, .. }) => {
                assert_eq!(permission_mode, Some(Some("bypassPermissions".into())));
                assert_eq!(mcp, Some(vec!["jira".into()]));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::CloseGoal { goal_id: 3, status: GoalStatus::Done }),
            Some(ConsoleBridgeEvent::UpdateGoal { id: 3, patch: json!({ "status": "done" }) })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::ToggleGoalAutopilot { goal_id: 3, autopilot: true }),
            Some(ConsoleBridgeEvent::UpdateGoal { id: 3, patch: json!({ "autopilot": true }) })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::ApproveProposal { proposal_id: 7, engine: Some(ConsoleEngine::Claude) }),
            Some(ConsoleBridgeEvent::ApproveProposal { id: 7, details: None, engine: Some("claude".into()), fresh: false })
        );
    }

    #[test]
    fn console_launch_batch_payload() {
        let draft = BatchDraft {
            title: "B".into(),
            goal_id: Some(58),
            source_session_id: Some("s".into()),
            repo_root: "C:/r".into(),
            max_concurrency: 3,
            tasks: vec![
                DraftBatchTask { proposal_id: 10, title: "a".into(), prompt: "pa".into(), wave: 1, ..Default::default() },
                DraftBatchTask { proposal_id: 11, title: "b".into(), skip: true, ..Default::default() },
                DraftBatchTask { proposal_id: 0, title: "c".into(), wave: 0, engine: ConsoleEngine::Agy, model: "gemini-3-pro".into(), ..Default::default() },
            ],
        };
        match console_command_to_bridge(ConsoleEvent::LaunchBatch(draft)) {
            Some(ConsoleBridgeEvent::CreateBatch { payload }) => {
                assert_eq!(payload["goalId"], 58);
                assert_eq!(payload["maxConcurrency"], 3);
                assert_eq!(payload["proposalIdsToConsume"], json!([10]));
                let tasks = payload["tasks"].as_array().unwrap();
                assert_eq!(tasks.len(), 2);
                assert_eq!(tasks[1]["engine"], "agy");
                assert_eq!(tasks[1]["model"], "gemini-3-pro");
                assert_eq!(tasks[1]["wave"], 1);
                assert_eq!(tasks[0]["extraContext"], "");
                assert_eq!(tasks[0]["model"], Value::Null);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn console_hub_and_settings_actions() {
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::ApproveJob { job_id: 4 }),
            Some(ConsoleBridgeEvent::UpdateJob { key: "4".into(), patch: json!({ "approved": true }) })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::CreateShortcut { label: "L".into(), kind: ShortcutKind::Prompt, value: "v".into() }),
            Some(ConsoleBridgeEvent::AddShortcut { label: "L".into(), kind: "prompt".into(), value: "v".into() })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::AddLink { name: "x".into(), path: "C:/p".into(), each: true }),
            Some(ConsoleBridgeEvent::AddEachLink { path: "C:/p".into() })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::SearchHistory { query: "  ".into() }),
            Some(ConsoleBridgeEvent::SearchHistory { query: None })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::StartStudy { subject: Some("Rust".into()) }),
            Some(ConsoleBridgeEvent::StudyAction { action: "start".into(), payload: json!({ "subject": "Rust" }) })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::DeleteMemory { id: "12".into() }),
            Some(ConsoleBridgeEvent::DeleteMemory { id: 12 })
        );
        assert_eq!(console_command_to_bridge(ConsoleEvent::DeleteMemory { id: "abc".into() }), None);
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::AddMcpServer {
                name: "atl".into(),
                server_type: "http".into(),
                command: None,
                args: vec![],
                url: Some("https://x".into())
            }),
            Some(ConsoleBridgeEvent::AddMcp { payload: json!({ "name": "atl", "serverType": "http", "url": "https://x" }) })
        );
        match console_command_to_bridge(ConsoleEvent::SaveSettings(SettingsValues { work_min: 25, ..Default::default() })) {
            Some(ConsoleBridgeEvent::UpdateSettings { patch }) => {
                assert_eq!(patch["workMin"], 25);
                assert_eq!(patch["permissionMode"], "acceptEdits");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::CompleteSetup),
            Some(ConsoleBridgeEvent::UpdateSettings { patch: json!({}) })
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::SaveVoiceKey { provider: "groq".into(), value: "k".into() }),
            Some(ConsoleBridgeEvent::SaveVoiceKey { provider: "groq".into(), api_key: "k".into() })
        );
    }

    #[test]
    fn console_dictation_and_image_paste_map_both_ways() {
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::PasteImage {
                target: PasteTarget::GoalChat(58),
                mime: "image/png",
                bytes: vec![1, 2, 3],
            }),
            Some(ConsoleBridgeEvent::UploadAttachment {
                target_kind: "goal".into(),
                target_id: "58".into(),
                mime: "image/png".into(),
                bytes: vec![1, 2, 3],
            })
        );
        assert_eq!(
            one(ConsoleBridgeCommand::AttachmentUploaded {
                target_kind: "goal".into(),
                target_id: "58".into(),
                path: "downloads/attachments/pasted.png".into(),
            }),
            ConsoleCommand::InsertImageRef {
                target: PasteTarget::GoalChat(58),
                reference: "[image: downloads/attachments/pasted.png]".into(),
            }
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::DictationToggle),
            Some(ConsoleBridgeEvent::DictationToggle)
        );
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::PasteText {
                target: PasteTarget::Session("s1".into()),
                text: "huge log".into(),
            }),
            Some(ConsoleBridgeEvent::UploadTextAttachment {
                target_kind: "session".into(),
                target_id: "s1".into(),
                text: "huge log".into(),
            })
        );
        assert_eq!(
            one(ConsoleBridgeCommand::TextAttachmentUploaded {
                target_kind: "session".into(),
                target_id: "s1".into(),
                path: "downloads/attachments/pasted-1.md".into(),
                chars: 40000,
                lines: 500,
            }),
            ConsoleCommand::InsertImageRef {
                target: PasteTarget::Session("s1".into()),
                reference: "[pasted text (40000 chars, 500 lines): downloads/attachments/pasted-1.md]".into(),
            }
        );
        assert_eq!(
            one(ConsoleBridgeCommand::Dictation(DictationPhase::Listening)),
            ConsoleCommand::SetDictation(ConsoleDictation::Recording)
        );
        assert_eq!(
            one(ConsoleBridgeCommand::DictationText("hola".into())),
            ConsoleCommand::DictationResult("hola".into())
        );
    }

    #[test]
    fn session_activity_sse_and_detail_map() {
        use crate::console_bridge::{parse_session_detail, parse_sse_event, ConsoleSseEvent};
        use island_gpui::console::model::SessionUiAction;

        let sse = parse_sse_event(&json!({
            "type": "session_activity",
            "session": "s1",
            "activity": {
                "bullets": ["Now: Editing session.rs", "Changes (1 file): session.rs"],
                "filesChanged": ["session.rs"],
                "activeStep": "Editing session.rs"
            }
        }))
        .unwrap();
        assert!(matches!(sse, ConsoleSseEvent::SessionActivity { .. }));

        match one(ConsoleBridgeCommand::SseEvent(sse)) {
            ConsoleCommand::SetSessionActivity {
                session_id,
                bullets,
                files_changed,
                active_step,
                reset,
                ..
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(bullets.len(), 2);
                assert_eq!(files_changed, vec!["session.rs"]);
                assert_eq!(active_step.as_deref(), Some("Editing session.rs"));
                assert!(!reset);
            }
            other => panic!("{other:?}"),
        }

        let reset_sse = parse_sse_event(&json!({
            "type": "session_activity",
            "session": "s1",
            "reset": true,
            "activity": {
                "bullets": [],
                "filesChanged": [],
                "activeStep": null
            }
        }))
        .unwrap();
        assert!(matches!(reset_sse, ConsoleSseEvent::SessionActivity { reset: true, .. }));
        assert!(matches!(
            one(ConsoleBridgeCommand::SseEvent(reset_sse)),
            ConsoleCommand::SetSessionActivity { reset: true, .. }
        ));

        let detail = parse_session_detail(
            "s1",
            &json!({
                "session": { "id": "s1", "title": "T", "status": "running" },
                "turns": [],
                "activity": {
                    "bullets": ["Step 1/2: Fix logs"],
                    "filesChanged": ["acp.rs"],
                    "activeStep": "Editing acp.rs",
                    "logs": ["✎ Edit acp.rs"]
                }
            }),
        );
        let cmds = bridge_event_to_console(ConsoleBridgeCommand::SetSessionDetail(detail));
        assert_eq!(cmds.len(), 2);
        assert!(matches!(cmds[1], ConsoleCommand::SetSessionActivity { .. }));
        assert_eq!(
            console_command_to_bridge(ConsoleEvent::SessionUi(SessionUiAction::ToggleLogs)),
            None
        );
    }

    #[test]
    fn notes_hub_parses_and_maps_events() {
        let data = json!({ "notes": [
            { "id": 2, "text": "Call dentist
Tuesday", "updatedAt": "2026-11-29T10:00:00+00:00" },
            { "id": 1, "text": "Buy milk", "updatedAt": "2026-11-28T09:00:00+00:00" }
        ] });
        match hub_data_to_console(HubId::Notes, &data).as_slice() {
            [ConsoleCommand::SetNotes(notes)] => {
                assert_eq!(notes.len(), 2);
                assert_eq!(notes[0].id, 2);
                assert_eq!(notes[0].updated_at, "2026-11-29T10:00:00+00:00");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(hub_to_tab(HubId::Notes), ConsoleTab::Notes);
        assert_eq!(tab_to_hub(ConsoleTab::Notes), Some(HubId::Notes));
        assert!(matches!(
            console_command_to_bridge(ConsoleEvent::AddNote { text: "hi".into() }),
            Some(ConsoleBridgeEvent::AddNote { text }) if text == "hi"
        ));
        assert!(matches!(
            console_command_to_bridge(ConsoleEvent::UpdateNote { note_id: 2, text: "x".into() }),
            Some(ConsoleBridgeEvent::UpdateNote { id: 2, .. })
        ));
        assert!(matches!(
            console_command_to_bridge(ConsoleEvent::DeleteNote { note_id: 2 }),
            Some(ConsoleBridgeEvent::DeleteNote { id: 2 })
        ));
        assert!(matches!(
            crate::console_bridge::parse_sse_event(&json!({ "type": "notes" })),
            Some(crate::console_bridge::ConsoleSseEvent::NotesChanged)
        ));
    }
}
