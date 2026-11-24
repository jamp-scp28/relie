//! Native GPUI Session Console and Goal Inspector for the Brain Console.
//!
//! Exports:
//! - [`render`]: unified entry point dispatching on [`ConsoleTarget::Session`] vs [`ConsoleTarget::Goal`].
//! - [`render_session_panel`]: scrollable turns + live logs, approval/`AskUserQuestion` cards,
//!   Send/Redirect/Queue/Stop/Close composer, queued follow-ups, and permissions bar.
//! - [`render_goal_panel`]: Goal Inspector with status/scope header, lifecycle controls, commit gates,
//!   proposals (approve / dismiss / promote), parallel batch progress & launch, linked sessions,
//!   parked ideas, and event timeline.

use crate::console::model::{
    ApprovalQuestion, BatchDraft, BatchRow, BatchTaskRow, ConsoleEngine, ConsoleEvent,
    ConsoleModel, ConsoleSink, ConsoleTarget, DraftBatchTask, GoalDetailState, GoalEventRow,
    GoalProposal, GoalStatus, GoalSummary, ParkedIdea, PermissionMode, ProposalKind,
    SessionApproval, SessionDetailState, SessionPermissions, SessionSummary, SessionTurn, TurnRole,
    MAX_SESSION_LOGS,
};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClickEvent, FontWeight, Hsla, MouseButton, SharedString,
};
use std::collections::{BTreeMap, HashSet};

// ───────────────────────────── palette & styling helpers ─────────────────────────────

const BG_SURFACE: u32 = 0x0F172A;
const BG_WELL: u32 = 0x020617;
const BG_ELEVATED: u32 = 0x1E293B;
const TEXT_PRIMARY: u32 = 0xF1F5F9;
const TEXT_BODY: u32 = 0xE2E8F0;
const TEXT_MUTED: u32 = 0x94A3B8;
const TEXT_FAINT: u32 = 0x64748B;

const ACCENT_SKY: u32 = 0x38BDF8;
const ACCENT_BLUE: u32 = 0x0EA5E9;
const ACCENT_EMERALD: u32 = 0x34D399;
const ACCENT_AMBER: u32 = 0xFBBF24;
const ACCENT_ROSE: u32 = 0xFB7185;
const ACCENT_RED: u32 = 0xE11D48;
const ACCENT_VIOLET: u32 = 0xA78BFA;

const LONG_USER_TURN_CHARS: usize = 1400;
const USER_PREVIEW_CHARS: usize = 700;

#[inline]
fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a.clamp(0.0, 1.0);
    c
}

#[inline]
fn mono_font() -> &'static str {
    "Cascadia Mono"
}

fn badge(label: impl Into<SharedString>, fg: u32, bg_hex: u32, border_hex: u32) -> gpui::Div {
    div()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(6.0))
        .bg(alpha(bg_hex, 0.16))
        .border_1()
        .border_color(alpha(border_hex, 0.42))
        .font_family(mono_font())
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .child(label.into())
}

fn action_button(
    id: (&'static str, usize),
    label: impl Into<SharedString>,
    accent: Option<u32>,
    filled: bool,
    disabled: bool,
    on_press: impl Fn() + 'static,
) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .border_1()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(label.into());

    let styled = if disabled {
        base.bg(alpha(0xFFFFFF, 0.03))
            .border_color(alpha(0xFFFFFF, 0.08))
            .text_color(alpha(TEXT_MUTED, 0.45))
    } else if let Some(c) = accent {
        if filled {
            base.bg(alpha(c, 0.88))
                .border_color(alpha(c, 0.95))
                .text_color(rgb(0x020617))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(c)))
        } else {
            base.bg(alpha(c, 0.14))
                .border_color(alpha(c, 0.42))
                .text_color(rgb(c))
                .cursor_pointer()
                .hover(move |s| s.bg(alpha(c, 0.24)).border_color(alpha(c, 0.68)))
        }
    } else {
        base.bg(alpha(0xFFFFFF, 0.05))
            .border_color(alpha(0xFFFFFF, 0.12))
            .text_color(rgb(TEXT_BODY))
            .cursor_pointer()
            .hover(|s| s.bg(alpha(0xFFFFFF, 0.10)).border_color(alpha(0xFFFFFF, 0.22)))
    };

    styled
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(!disabled, |d| {
            d.on_click(move |_: &ClickEvent, _window, _cx| {
                on_press();
            })
        })
}

fn section_heading(title: impl Into<SharedString>, right_hint: Option<SharedString>) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(TEXT_MUTED))
                .child(title.into()),
        )
        .when_some(right_hint, |d, hint| {
            d.child(
                div()
                    .font_family(mono_font())
                    .text_size(px(10.0))
                    .text_color(rgb(TEXT_FAINT))
                    .child(hint),
            )
        })
}

// ───────────────────────────── pure helpers (unit-tested) ─────────────────────────────

/// Resolves the active session detail state from the console model.
pub fn resolve_session(model: &ConsoleModel) -> Option<&SessionDetailState> {
    match &model.target {
        ConsoleTarget::Session(id) => model
            .session
            .as_ref()
            .filter(|s| s.session_id == *id)
            .or(model.session.as_ref()),
        _ => model.session.as_ref(),
    }
}

/// Resolves the live or detail [`SessionSummary`] for a session view.
pub fn resolve_session_summary<'a>(
    model: &'a ConsoleModel,
    detail: &'a SessionDetailState,
) -> Option<&'a SessionSummary> {
    detail
        .session
        .as_ref()
        .or_else(|| model.sessions.get(&detail.session_id))
}

/// Returns all pending approvals matching `detail.session_id`, deduplicated by approval ID.
pub fn resolve_session_approvals<'a>(
    model: &'a ConsoleModel,
    detail: &'a SessionDetailState,
) -> Vec<&'a SessionApproval> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for a in &detail.approvals {
        if seen.insert(a.id.as_str()) {
            out.push(a);
        }
    }
    for a in &model.approvals {
        if a.session_id.as_deref() == Some(detail.session_id.as_str())
            && seen.insert(a.id.as_str())
        {
            out.push(a);
        }
    }
    out
}

/// Resolves the active goal detail state from the console model.
pub fn resolve_goal(model: &ConsoleModel) -> Option<&GoalDetailState> {
    match &model.target {
        ConsoleTarget::Goal(id) => model
            .goal
            .as_ref()
            .filter(|g| g.goal_id == *id)
            .or(model.goal.as_ref()),
        _ => model.goal.as_ref(),
    }
}

/// Resolves the live or detail [`GoalSummary`] for a goal view.
pub fn resolve_goal_summary<'a>(
    model: &'a ConsoleModel,
    detail: &'a GoalDetailState,
) -> Option<&'a GoalSummary> {
    detail
        .goal
        .as_ref()
        .or_else(|| model.goals.get(&detail.goal_id))
}

/// Status badge metadata for a session status string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusTone {
    pub label: &'static str,
    pub color: u32,
}

pub fn session_status_tone(status: &str) -> StatusTone {
    if status.eq_ignore_ascii_case("running") {
        StatusTone {
            label: "RUNNING",
            color: ACCENT_SKY,
        }
    } else if status.eq_ignore_ascii_case("error") || status.eq_ignore_ascii_case("failed") {
        StatusTone {
            label: "ERROR",
            color: ACCENT_ROSE,
        }
    } else if status.eq_ignore_ascii_case("closed") {
        StatusTone {
            label: "CLOSED",
            color: TEXT_FAINT,
        }
    } else {
        StatusTone {
            label: "IDLE",
            color: ACCENT_EMERALD,
        }
    }
}

pub fn goal_status_tone(status: GoalStatus) -> StatusTone {
    match status {
        GoalStatus::Open => StatusTone {
            label: "OPEN",
            color: TEXT_MUTED,
        },
        GoalStatus::Working => StatusTone {
            label: "WORKING",
            color: ACCENT_SKY,
        },
        GoalStatus::Waiting => StatusTone {
            label: "WAITING",
            color: ACCENT_AMBER,
        },
        GoalStatus::Blocked => StatusTone {
            label: "BLOCKED",
            color: ACCENT_ROSE,
        },
        GoalStatus::Reopened => StatusTone {
            label: "REOPENED",
            color: ACCENT_AMBER,
        },
        GoalStatus::Done => StatusTone {
            label: "DONE",
            color: ACCENT_EMERALD,
        },
        GoalStatus::Dropped => StatusTone {
            label: "DROPPED",
            color: TEXT_FAINT,
        },
    }
}

/// Escapes a string literal according to RFC 8259 JSON rules.
fn push_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Encodes `AskUserQuestion` answers (`{ question: answer, ... }`) as a JSON object string
/// for [`ConsoleEvent::AnswerApproval::answers_json`].
pub fn encode_answers_json(pairs: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(64);
    out.push('{');
    for (idx, (k, v)) in pairs.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        push_json_escaped(&mut out, k);
        out.push(':');
        push_json_escaped(&mut out, v);
    }
    out.push('}');
    out
}

/// Builds the appropriate [`ConsoleEvent::SendMessage`] for the composer text and session state.
///
/// - `force_queue = true`: queues the follow-up (`queue: true, redirect: false`).
/// - `running = true, force_queue = false`: redirects the running agent (`redirect: true, queue: false`).
/// - `running = false, force_queue = false`: sends a normal message (`redirect: false, queue: false`).
pub fn build_composer_event(
    session_id: &str,
    composer: &str,
    running: bool,
    force_queue: bool,
) -> Option<ConsoleEvent> {
    let prompt = composer.trim();
    if prompt.is_empty() {
        return None;
    }
    let (redirect, queue) = if force_queue {
        (false, true)
    } else if running {
        (true, false)
    } else {
        (false, false)
    };
    Some(ConsoleEvent::SendMessage {
        session_id: session_id.to_string(),
        prompt: prompt.to_string(),
        redirect,
        queue,
    })
}

/// Effective permission mode (explicit override or server default).
pub fn effective_permission_mode(perms: &SessionPermissions) -> PermissionMode {
    perms.permission_mode.unwrap_or(perms.default_permission_mode)
}

/// Builds an [`ConsoleEvent::UpdateSessionPermissions`] switching only the permission mode.
pub fn build_permission_mode_event(
    perms: &SessionPermissions,
    next_mode: PermissionMode,
) -> ConsoleEvent {
    ConsoleEvent::UpdateSessionPermissions {
        session_id: perms.session_id.clone(),
        dirs: perms.dirs.clone(),
        mcp: perms.mcp.clone(),
        permission_mode: Some(next_mode),
    }
}

/// Builds an [`ConsoleEvent::UpdateSessionPermissions`] adding or removing a granted folder.
pub fn build_toggle_dir_event(perms: &SessionPermissions, path: &str) -> ConsoleEvent {
    let mut dirs = perms.dirs.clone();
    if let Some(pos) = dirs.iter().position(|d| d.eq_ignore_ascii_case(path)) {
        dirs.remove(pos);
    } else if !path.trim().is_empty() {
        dirs.push(path.trim().to_string());
    }
    ConsoleEvent::UpdateSessionPermissions {
        session_id: perms.session_id.clone(),
        dirs,
        mcp: perms.mcp.clone(),
        permission_mode: perms.permission_mode,
    }
}

/// Builds an [`ConsoleEvent::UpdateSessionPermissions`] adding or removing a granted MCP server.
pub fn build_toggle_mcp_event(perms: &SessionPermissions, server: &str) -> ConsoleEvent {
    let mut mcp = perms.mcp.clone();
    if let Some(pos) = mcp.iter().position(|s| s.eq_ignore_ascii_case(server)) {
        mcp.remove(pos);
    } else if !server.trim().is_empty() {
        mcp.push(server.trim().to_string());
    }
    ConsoleEvent::UpdateSessionPermissions {
        session_id: perms.session_id.clone(),
        dirs: perms.dirs.clone(),
        mcp,
        permission_mode: perms.permission_mode,
    }
}

/// Heuristic check matching `SessionPanel.tsx`: detects when the last turn or logs suggest
/// missing folder/MCP/tool permissions.
pub fn detect_permission_hint(detail: &SessionDetailState) -> bool {
    let needles = [
        "permission denied",
        "access denied",
        "not allowed",
        "--add-dir",
        "requires approval",
        "needs permission",
    ];
    let has_needle = |text: &str| {
        let lower = text.to_ascii_lowercase();
        needles.iter().any(|n| lower.contains(n))
    };
    if let Some(last) = detail.turns.last() {
        if matches!(last.role, TurnRole::Error | TurnRole::Agent) && has_needle(&last.text) {
            return true;
        }
    }
    detail.logs.iter().rev().take(8).any(|l| has_needle(l))
}

/// Lightweight structured block parsed from an agent turn's markdown text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageBlock {
    Heading(String),
    Bullet(String),
    Code { lang: String, content: String },
    Paragraph(String),
}

/// Parses raw markdown-like agent output into clean visual blocks for native GPUI rendering.
pub fn parse_message_blocks(text: &str) -> Vec<MessageBlock> {
    let mut blocks = Vec::new();
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_lines: Vec<&str> = Vec::new();
    let mut para_lines: Vec<&str> = Vec::new();

    let flush_para = |para_lines: &mut Vec<&str>, blocks: &mut Vec<MessageBlock>| {
        if !para_lines.is_empty() {
            blocks.push(MessageBlock::Paragraph(para_lines.join("\n")));
            para_lines.clear();
        }
    };

    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if in_code {
                blocks.push(MessageBlock::Code {
                    lang: std::mem::take(&mut code_lang),
                    content: code_lines.join("\n"),
                });
                code_lines.clear();
                in_code = false;
            } else {
                flush_para(&mut para_lines, &mut blocks);
                code_lang = rest.trim().to_string();
                in_code = true;
            }
            continue;
        }
        if in_code {
            code_lines.push(line);
            continue;
        }
        if trimmed.is_empty() {
            flush_para(&mut para_lines, &mut blocks);
            continue;
        }
        if trimmed.starts_with('#') {
            let heading = trimmed.trim_start_matches('#').trim();
            if !heading.is_empty() {
                flush_para(&mut para_lines, &mut blocks);
                blocks.push(MessageBlock::Heading(heading.to_string()));
                continue;
            }
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            flush_para(&mut para_lines, &mut blocks);
            blocks.push(MessageBlock::Bullet(item.trim().to_string()));
            continue;
        }
        para_lines.push(line);
    }

    if in_code {
        blocks.push(MessageBlock::Code {
            lang: code_lang,
            content: code_lines.join("\n"),
        });
    } else {
        flush_para(&mut para_lines, &mut blocks);
    }

    blocks
}

/// Partitioned proposals for the Goal Inspector.
#[derive(Debug, Clone, Default)]
pub struct GoalProposalBuckets<'a> {
    pub gates: Vec<&'a GoalProposal>,
    pub done_and_review: Vec<&'a GoalProposal>,
    pub steps: Vec<&'a GoalProposal>,
}

/// Splits goal proposals into commit/release gates, completion/review notices, and step proposals.
pub fn partition_proposals(proposals: &[GoalProposal]) -> GoalProposalBuckets<'_> {
    let mut buckets = GoalProposalBuckets::default();
    for p in proposals {
        match p.kind {
            ProposalKind::Gate => buckets.gates.push(p),
            ProposalKind::Done | ProposalKind::Review => buckets.done_and_review.push(p),
            ProposalKind::Step => buckets.steps.push(p),
        }
    }
    buckets
}

/// Computed progress metrics for a [`BatchRow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchProgressSummary {
    pub total: usize,
    pub completed: usize,
    pub running: usize,
    pub failed: usize,
    pub queued: usize,
    pub skipped: usize,
    pub percent: u8,
    pub can_merge: bool,
    pub can_cancel: bool,
    pub has_issues: bool,
    /// `(wave_number, completed_in_wave, active_in_wave)` sorted ascending by wave.
    pub waves: Vec<(u32, usize, usize)>,
}

pub fn summarize_batch(batch: &BatchRow) -> BatchProgressSummary {
    let mut total = 0usize;
    let mut completed = 0usize;
    let mut running = 0usize;
    let mut failed = 0usize;
    let mut queued = 0usize;
    let mut skipped = 0usize;
    let mut wave_map: BTreeMap<u32, (usize, usize)> = BTreeMap::new();

    for t in &batch.tasks {
        let st = t.status.trim().to_ascii_lowercase();
        if st == "skipped" {
            skipped += 1;
            continue;
        }
        total += 1;
        let entry = wave_map.entry(t.wave).or_insert((0, 0));
        entry.1 += 1;
        match st.as_str() {
            "merged" | "done" => {
                completed += 1;
                entry.0 += 1;
            }
            "running" | "merging" => running += 1,
            "failed" | "conflict" => failed += 1,
            _ => queued += 1,
        }
    }

    let percent = if total == 0 {
        if batch.status.eq_ignore_ascii_case("completed")
            || batch.status.eq_ignore_ascii_case("merged")
        {
            100
        } else {
            0
        }
    } else {
        ((completed * 100) / total).min(100) as u8
    };

    let can_merge = batch.status.eq_ignore_ascii_case("completed")
        && !batch.integration_branch.trim().is_empty();
    let can_cancel = batch.status.eq_ignore_ascii_case("running");

    BatchProgressSummary {
        total,
        completed,
        running,
        failed,
        queued,
        skipped,
        percent,
        can_merge,
        can_cancel,
        has_issues: failed > 0,
        waves: wave_map
            .into_iter()
            .map(|(w, (done, active))| (w, done, active))
            .collect(),
    }
}

/// Builds a [`BatchDraft`] from a goal's step proposals for one-click "Run All in Parallel".
pub fn build_batch_draft_from_proposals(
    goal_id: i64,
    goal: Option<&GoalSummary>,
    steps: &[&GoalProposal],
) -> BatchDraft {
    let title = goal
        .map(|g| format!("Goal #{}: {}", g.id, g.title))
        .unwrap_or_else(|| format!("Goal #{goal_id} Batch"));
    let source_session_id = steps
        .first()
        .map(|p| p.session.clone())
        .filter(|s| !s.is_empty());
    let tasks = steps
        .iter()
        .map(|p| {
            let prompt = if !p.text.trim().is_empty() {
                p.text.clone()
            } else {
                p.title.clone()
            };
            let title = if !p.title.trim().is_empty() {
                p.title.clone()
            } else {
                truncate_chars(&p.text, 90)
            };
            DraftBatchTask {
                proposal_id: p.id,
                title,
                prompt,
                extra_context: String::new(),
                wave: 1,
                engine: p.engine.unwrap_or(ConsoleEngine::Claude),
                skip: false,
            }
        })
        .collect();

    BatchDraft {
        title,
        goal_id: Some(goal_id),
        source_session_id,
        repo_root: String::new(),
        max_concurrency: 3,
        tasks,
    }
}

/// Sorts linked sessions so running/errored sessions surface first, then newest updated first.
pub fn sort_linked_sessions(sessions: &[SessionSummary]) -> Vec<&SessionSummary> {
    let mut list: Vec<&SessionSummary> = sessions.iter().collect();
    let rank = |s: &SessionSummary| -> u8 {
        if s.status.eq_ignore_ascii_case("error") || s.status.eq_ignore_ascii_case("failed") {
            0
        } else if s.is_running() {
            1
        } else if s.is_closed() {
            3
        } else {
            2
        }
    };
    list.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            let ta = if a.updated_at.is_empty() {
                &a.created_at
            } else {
                &a.updated_at
            };
            let tb = if b.updated_at.is_empty() {
                &b.created_at
            } else {
                &b.updated_at
            };
            tb.cmp(ta)
        })
    });
    list
}

/// Formats an ISO-8601 timestamp into a compact `HH:MM` or `MM-DD HH:MM` display string.
pub fn short_timestamp(ts: &str) -> String {
    let trimmed = ts.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((_, time_part)) = trimmed.split_once('T') {
        let hhmm: String = time_part.chars().take(5).collect();
        if !hhmm.is_empty() {
            return hhmm;
        }
    }
    trimmed.chars().take(16).collect()
}

/// Extracts the final folder name from a Windows or POSIX repository path.
pub fn short_repo_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

fn option_letter(index: usize) -> String {
    if index < 26 {
        let ch = (b'A' + index as u8) as char;
        format!("{ch}.")
    } else {
        format!("{}.", index + 1)
    }
}

// ───────────────────────────── public render entry points ─────────────────────────────

/// Unified GPUI entry point rendering either the Session Console or the Goal Inspector
/// based on `model.target`.
pub fn render(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    match &model.target {
        ConsoleTarget::Session(_) => render_session_panel(model, sink),
        ConsoleTarget::Goal(_) => render_goal_panel(model, sink),
        _ => {
            if model.session.is_some() {
                render_session_panel(model, sink)
            } else if model.goal.is_some() {
                render_goal_panel(model, sink)
            } else {
                render_empty_state(
                    "No Session or Goal Selected",
                    "Pick an active session or goal from Relie Ops or the sidebar to inspect it here.",
                )
            }
        }
    }
}

/// Renders the native GPUI Session Console: header, permissions bar, scrollable turns + live logs,
/// approval / `AskUserQuestion` cards, queued follow-ups, and Send/Redirect/Queue/Stop/Close composer.
pub fn render_session_panel(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let Some(detail) = resolve_session(model) else {
        return render_empty_state(
            "Session Unavailable",
            "Select an active or archived session to view its transcript and send orders.",
        );
    };

    let summary = resolve_session_summary(model, detail);
    let running = summary.is_some_and(SessionSummary::is_running);
    let closed = summary.is_some_and(SessionSummary::is_closed);
    let approvals = resolve_session_approvals(model, detail);

    div()
        .id("session-console-root")
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .text_color(rgb(TEXT_BODY))
        .child(render_session_header(
            model, detail, summary, running, closed, sink,
        ))
        .child(render_permissions_bar(detail, summary, running, sink))
        .child(render_session_stream(detail, running, &approvals, sink))
        .child(render_session_composer(detail, running, closed, sink))
        .into_any_element()
}

/// Renders the native GPUI Goal Inspector: status/scope header, lifecycle controls, commit gates,
/// proposals (approve / dismiss / promote), parallel batch progress, linked sessions, parked ideas,
/// and audit timeline.
pub fn render_goal_panel(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let Some(detail) = resolve_goal(model) else {
        return render_empty_state(
            "Goal Unavailable",
            "Select a goal from Relie Ops or a linked session to inspect proposals, gates, and batches.",
        );
    };

    let summary = resolve_goal_summary(model, detail);
    let buckets = partition_proposals(&detail.proposals);
    let linked_sessions = sort_linked_sessions(&detail.sessions);

    div()
        .id("goal-inspector-root")
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .text_color(rgb(TEXT_BODY))
        .child(render_goal_header(model, detail, summary, sink))
        .child(
            div()
                .id("goal-inspector-scroll")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .when(detail.loading && summary.is_none(), |d| {
                    d.child(render_inline_notice(
                        "Loading goal details, proposals, and batch status…",
                        ACCENT_SKY,
                    ))
                })
                .when_some(detail.error.as_ref(), |d, err| {
                    d.child(render_inline_notice(err.clone(), ACCENT_ROSE))
                })
                .when(!buckets.gates.is_empty(), |d| {
                    d.child(render_gates_section(&buckets.gates, sink))
                })
                .when(!buckets.done_and_review.is_empty(), |d| {
                    d.child(render_done_review_section(
                        detail.goal_id,
                        &buckets.done_and_review,
                        sink,
                    ))
                })
                .child(render_proposals_section(
                    detail,
                    summary,
                    &buckets.steps,
                    sink,
                ))
                .when(!detail.batches.is_empty(), |d| {
                    d.child(render_batches_section(&detail.batches, sink))
                })
                .child(render_linked_sessions_section(&linked_sessions, sink))
                .when(!detail.parked.is_empty(), |d| {
                    d.child(render_parked_section(&detail.parked, sink))
                })
                .when(!detail.events.is_empty(), |d| {
                    d.child(render_events_section(&detail.events, sink))
                }),
        )
        .into_any_element()
}

fn render_empty_state(title: &str, subtitle: &str) -> AnyElement {
    div()
        .size_full()
        .p(px(24.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT_PRIMARY))
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT_MUTED))
                .child(subtitle.to_string()),
        )
        .into_any_element()
}

fn render_inline_notice(text: impl Into<SharedString>, color: u32) -> gpui::Div {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(alpha(color, 0.12))
        .border_1()
        .border_color(alpha(color, 0.38))
        .text_size(px(11.5))
        .text_color(rgb(color))
        .child(text.into())
}

// ───────────────────────────── Session Console sections ─────────────────────────────

fn render_session_header(
    model: &ConsoleModel,
    detail: &SessionDetailState,
    summary: Option<&SessionSummary>,
    running: bool,
    closed: bool,
    sink: &ConsoleSink,
) -> gpui::Div {
    let status = summary.map(|s| s.status.as_str()).unwrap_or("idle");
    let tone = session_status_tone(status);
    let title = summary
        .map(|s| s.title.as_str())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("Agent Session");
    let engine = summary.map(|s| s.engine.as_str()).unwrap_or("claude");
    let model_name = summary.and_then(|s| s.model.as_deref());
    let project = summary.and_then(|s| s.project.as_deref());
    let goal_id = summary.and_then(|s| s.goal_id);
    let is_claude = engine.eq_ignore_ascii_case("claude");
    let can_compact = is_claude && !running && !closed && !detail.turns.is_empty();

    let sid = detail.session_id.clone();

    div()
        .flex_none()
        .px(px(16.0))
        .py(px(10.0))
        .bg(alpha(BG_SURFACE, 0.92))
        .border_b_1()
        .border_color(alpha(0xFFFFFF, 0.10))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when_some(model.return_target.clone(), |d, prev| {
                            let s = sink.clone();
                            d.child(action_button(
                                ("sess-back", 0),
                                "← Back",
                                None,
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::TargetChanged(prev.clone()));
                                },
                            ))
                        })
                        .child(
                            div()
                                .size(px(8.0))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(tone.color)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .overflow_hidden()
                                .child(truncate_chars(title, 84)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child({
                            let s = sink.clone();
                            let id = sid.clone();
                            action_button(("sess-refresh", 0), "↻", None, false, false, move || {
                                s.emit(ConsoleEvent::RefreshRequested(ConsoleTarget::Session(
                                    id.clone(),
                                )));
                            })
                        })
                        .when(can_compact, |d| {
                            let s = sink.clone();
                            let id = sid.clone();
                            d.child(action_button(
                                ("sess-compact", 0),
                                "Compact",
                                Some(ACCENT_SKY),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::SendMessage {
                                        session_id: id.clone(),
                                        prompt: "/compact".to_string(),
                                        redirect: false,
                                        queue: false,
                                    });
                                },
                            ))
                        })
                        .when(running, |d| {
                            let s = sink.clone();
                            let id = sid.clone();
                            d.child(action_button(
                                ("sess-stop", 0),
                                "■ Stop",
                                Some(ACCENT_AMBER),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::StopSession {
                                        session_id: id.clone(),
                                    });
                                },
                            ))
                        })
                        .when(!closed, |d| {
                            let s = sink.clone();
                            let id = sid.clone();
                            d.child(action_button(
                                ("sess-close", 0),
                                "✕ Close",
                                Some(ACCENT_ROSE),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::CloseSession {
                                        session_id: id.clone(),
                                    });
                                },
                            ))
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(badge(tone.label, tone.color, tone.color, tone.color))
                .child(badge(
                    match model_name {
                        Some(m) if !m.is_empty() => format!("{engine} · {m}"),
                        _ => engine.to_string(),
                    },
                    ACCENT_SKY,
                    ACCENT_SKY,
                    ACCENT_SKY,
                ))
                .when_some(project, |d, proj| {
                    d.child(badge(
                        format!("p:{proj}"),
                        TEXT_BODY,
                        0xFFFFFF,
                        0xFFFFFF,
                    ))
                })
                .when_some(goal_id, |d, gid| {
                    let s = sink.clone();
                    d.child(action_button(
                        ("sess-goal-jump", gid as usize),
                        format!("◎ Goal #{gid} [G]"),
                        Some(ACCENT_AMBER),
                        false,
                        false,
                        move || {
                            s.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Goal(gid)));
                        },
                    ))
                })
                .child(
                    div()
                        .ml_auto()
                        .font_family(mono_font())
                        .text_size(px(10.0))
                        .text_color(rgb(TEXT_FAINT))
                        .child(detail.session_id.clone()),
                ),
        )
}

fn render_permissions_bar(
    detail: &SessionDetailState,
    summary: Option<&SessionSummary>,
    running: bool,
    sink: &ConsoleSink,
) -> gpui::Div {
    let Some(perms) = detail.permissions.as_ref() else {
        return div()
            .flex_none()
            .px(px(16.0))
            .py(px(6.0))
            .bg(alpha(BG_WELL, 0.55))
            .border_b_1()
            .border_color(alpha(0xFFFFFF, 0.07))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(10.5))
                    .text_color(rgb(TEXT_FAINT))
                    .child("Permissions: workspace default (loading grants…)"),
            );
    };

    let active_mode = effective_permission_mode(perms);
    let is_claude = summary
        .map(|s| s.engine.eq_ignore_ascii_case("claude"))
        .unwrap_or_else(|| perms.engine.eq_ignore_ascii_case("claude"));
    let stuck_hint = detect_permission_hint(detail) && active_mode != PermissionMode::BypassPermissions;

    let ungranted_links: Vec<_> = perms
        .available_links
        .iter()
        .filter(|l| !perms.dirs.iter().any(|d| d.eq_ignore_ascii_case(&l.path)))
        .collect();
    let ungranted_services: Vec<_> = perms
        .available_services
        .iter()
        .filter(|sv| !perms.mcp.iter().any(|m| m.eq_ignore_ascii_case(&sv.server)))
        .collect();

    div()
        .flex_none()
        .px(px(16.0))
        .py(px(8.0))
        .bg(alpha(BG_WELL, 0.62))
        .border_b_1()
        .border_color(alpha(0xFFFFFF, 0.08))
        .flex()
        .flex_col()
        .gap(px(6.0))
        // Compact primary permissions bar row
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(TEXT_MUTED))
                        .child("PERMISSIONS"),
                )
                // Mode selector chips (Safe / Auto / Bypass)
                .when(is_claude, |d| {
                    let modes = [
                        (PermissionMode::AcceptEdits, "Safe", ACCENT_SKY),
                        (PermissionMode::Auto, "Auto", ACCENT_SKY),
                        (PermissionMode::BypassPermissions, "⚡ Bypass", ACCENT_AMBER),
                    ];
                    modes.into_iter().enumerate().fold(d, |row, (idx, (mode, lbl, accent))| {
                        let selected = active_mode == mode;
                        let ev = build_permission_mode_event(perms, mode);
                        let s = sink.clone();
                        row.child(
                            div()
                                .id(("perm-mode", idx))
                                .px(px(8.0))
                                .py(px(2.5))
                                .rounded(px(6.0))
                                .border_1()
                                .font_family(mono_font())
                                .text_size(px(10.0))
                                .font_weight(if selected {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .bg(if selected {
                                    alpha(accent, 0.22)
                                } else {
                                    alpha(0xFFFFFF, 0.04)
                                })
                                .border_color(if selected {
                                    alpha(accent, 0.65)
                                } else {
                                    alpha(0xFFFFFF, 0.10)
                                })
                                .text_color(if selected {
                                    rgb(accent)
                                } else {
                                    rgb(TEXT_MUTED)
                                })
                                .cursor_pointer()
                                .hover(move |st| st.border_color(alpha(accent, 0.65)).text_color(rgb(TEXT_PRIMARY)))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_: &ClickEvent, _w, _cx| {
                                    s.emit(ev.clone());
                                })
                                .child(lbl),
                        )
                    })
                })
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.0))
                        .text_color(rgb(TEXT_FAINT))
                        .child(format!(
                            "· Dirs {} · MCP {}",
                            perms.dirs.len(),
                            perms.mcp.len()
                        )),
                )
                .when(stuck_hint && is_claude && !running, |d| {
                    let ev = build_permission_mode_event(perms, PermissionMode::BypassPermissions);
                    let s = sink.clone();
                    d.child(action_button(
                        ("perm-quick-bypass", 0),
                        "⚠ Permission blocked · Grant Bypass",
                        Some(ACCENT_AMBER),
                        false,
                        false,
                        move || {
                            s.emit(ev.clone());
                        },
                    ))
                }),
        )
        // Granted folders & MCP pills (plus quick-grant available pills when permissions_open or few items)
        .when(
            detail.permissions_open
                || !perms.dirs.is_empty()
                || !perms.mcp.is_empty()
                || !ungranted_links.is_empty()
                || !ungranted_services.is_empty(),
            |d| {
                let mut chip_row = div().flex().flex_wrap().items_center().gap(px(5.0));

                for (idx, dir) in perms.dirs.iter().enumerate() {
                    let label = perms
                        .available_links
                        .iter()
                        .find(|l| l.path.eq_ignore_ascii_case(dir))
                        .map(|l| format!("📁 @{} ×", l.name))
                        .unwrap_or_else(|| format!("📁 {} ×", short_repo_name(dir)));
                    let ev = build_toggle_dir_event(perms, dir);
                    let s = sink.clone();
                    chip_row = chip_row.child(
                        div()
                            .id(("perm-dir-rm", idx))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(alpha(ACCENT_AMBER, 0.14))
                            .border_1()
                            .border_color(alpha(ACCENT_AMBER, 0.35))
                            .font_family(mono_font())
                            .text_size(px(10.0))
                            .text_color(rgb(0xFDE68A))
                            .cursor_pointer()
                            .hover(|st| st.border_color(alpha(ACCENT_ROSE, 0.65)).text_color(rgb(ACCENT_ROSE)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_: &ClickEvent, _w, _cx| {
                                s.emit(ev.clone());
                            })
                            .child(label),
                    );
                }

                for (idx, srv) in perms.mcp.iter().enumerate() {
                    let ev = build_toggle_mcp_event(perms, srv);
                    let s = sink.clone();
                    chip_row = chip_row.child(
                        div()
                            .id(("perm-mcp-rm", idx))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(alpha(ACCENT_SKY, 0.14))
                            .border_1()
                            .border_color(alpha(ACCENT_SKY, 0.35))
                            .font_family(mono_font())
                            .text_size(px(10.0))
                            .text_color(rgb(0xBAE6FD))
                            .cursor_pointer()
                            .hover(|st| st.border_color(alpha(ACCENT_ROSE, 0.65)).text_color(rgb(ACCENT_ROSE)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_: &ClickEvent, _w, _cx| {
                                s.emit(ev.clone());
                            })
                            .child(format!("🔌 @{srv} ×")),
                    );
                }

                let link_cap = if detail.permissions_open { 12 } else { 4 };
                for (idx, link) in ungranted_links.iter().take(link_cap).enumerate() {
                    let ev = build_toggle_dir_event(perms, &link.path);
                    let s = sink.clone();
                    chip_row = chip_row.child(
                        div()
                            .id(("perm-dir-add", idx))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(alpha(0xFFFFFF, 0.04))
                            .border_1()
                            .border_color(alpha(0xFFFFFF, 0.10))
                            .font_family(mono_font())
                            .text_size(px(10.0))
                            .text_color(rgb(TEXT_MUTED))
                            .cursor_pointer()
                            .hover(|st| st.border_color(alpha(ACCENT_AMBER, 0.55)).text_color(rgb(TEXT_PRIMARY)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_: &ClickEvent, _w, _cx| {
                                s.emit(ev.clone());
                            })
                            .child(format!("+ @{}", link.name)),
                    );
                }

                let srv_cap = if detail.permissions_open { 12 } else { 4 };
                for (idx, srv) in ungranted_services.iter().take(srv_cap).enumerate() {
                    let ev = build_toggle_mcp_event(perms, &srv.server);
                    let s = sink.clone();
                    let alias = if srv.alias.is_empty() {
                        &srv.server
                    } else {
                        &srv.alias
                    };
                    chip_row = chip_row.child(
                        div()
                            .id(("perm-mcp-add", idx))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(alpha(0xFFFFFF, 0.04))
                            .border_1()
                            .border_color(alpha(0xFFFFFF, 0.10))
                            .font_family(mono_font())
                            .text_size(px(10.0))
                            .text_color(rgb(TEXT_MUTED))
                            .cursor_pointer()
                            .hover(|st| st.border_color(alpha(ACCENT_SKY, 0.55)).text_color(rgb(TEXT_PRIMARY)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_: &ClickEvent, _w, _cx| {
                                s.emit(ev.clone());
                            })
                            .child(format!("+ @{alias}")),
                    );
                }

                d.child(chip_row)
            },
        )
}

fn render_session_stream(
    detail: &SessionDetailState,
    running: bool,
    approvals: &[&SessionApproval],
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    let show_logs = running || !detail.logs.is_empty();
    let empty_transcript = detail.turns.is_empty()
        && detail.pending_prompt.is_none()
        && !show_logs
        && approvals.is_empty()
        && !detail.loading;

    div()
        .id("session-transcript-scroll")
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .when(detail.loading && detail.turns.is_empty(), |d| {
            d.child(render_inline_notice("Loading session transcript…", ACCENT_SKY))
        })
        .when_some(detail.error.as_ref(), |d, err| {
            d.child(render_inline_notice(err.clone(), ACCENT_ROSE))
        })
        .when(empty_transcript, |d| {
            d.child(
                div()
                    .py(px(28.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT_MUTED))
                            .child("No conversation turns yet."),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(10.5))
                            .text_color(rgb(TEXT_FAINT))
                            .child("Send a prompt below to instruct this agent."),
                    ),
            )
        })
        .children(
            detail
                .turns
                .iter()
                .enumerate()
                .map(|(idx, turn)| render_turn_card(idx, turn)),
        )
        .when_some(detail.pending_prompt.as_ref(), |d, pending| {
            d.child(render_pending_prompt_card(pending))
        })
        .when(show_logs, |d| d.child(render_live_logs_box(detail, running)))
        .children(
            approvals
                .iter()
                .enumerate()
                .map(|(idx, a)| render_approval_card(idx, a, sink)),
        )
}

fn render_turn_card(idx: usize, turn: &SessionTurn) -> gpui::Stateful<gpui::Div> {
    let ts = short_timestamp(&turn.created_at);
    match turn.role {
        TurnRole::User => {
            let char_count = turn.text.chars().count();
            let is_long = char_count > LONG_USER_TURN_CHARS;
            let body = if is_long {
                truncate_chars(&turn.text, USER_PREVIEW_CHARS)
            } else {
                turn.text.clone()
            };
            div()
                .id(("turn-user", idx))
                .ml(px(40.0))
                .p(px(11.0))
                .rounded(px(12.0))
                .bg(alpha(ACCENT_BLUE, 0.14))
                .border_1()
                .border_color(alpha(ACCENT_SKY, 0.34))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(ACCENT_SKY))
                                .child("YOU"),
                        )
                        .when(!ts.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(ts),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(body),
                )
                .when(is_long, |d| {
                    let lines = turn.text.lines().count();
                    d.child(
                        div()
                            .pt(px(4.0))
                            .border_t_1()
                            .border_color(alpha(ACCENT_SKY, 0.22))
                            .font_family(mono_font())
                            .text_size(px(10.0))
                            .text_color(rgb(ACCENT_SKY))
                            .child(format!("📎 Long prompt · {char_count} chars · {lines} lines")),
                    )
                })
        }
        TurnRole::Error => div()
            .id(("turn-error", idx))
            .mr(px(24.0))
            .p(px(11.0))
            .rounded(px(12.0))
            .bg(alpha(ACCENT_RED, 0.14))
            .border_1()
            .border_color(alpha(ACCENT_ROSE, 0.40))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(ACCENT_ROSE))
                            .child("ERROR"),
                    )
                    .when(!ts.is_empty(), |d| {
                        d.child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .text_color(rgb(TEXT_FAINT))
                                .child(ts),
                        )
                    }),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.5))
                    .line_height(px(17.0))
                    .text_color(rgb(0xFECDD3))
                    .child(turn.text.clone()),
            ),
        TurnRole::Agent => {
            let blocks = parse_message_blocks(&turn.text);
            div()
                .id(("turn-agent", idx))
                .mr(px(24.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(alpha(BG_SURFACE, 0.92))
                .border_1()
                .border_color(alpha(0xFFFFFF, 0.10))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(ACCENT_EMERALD))
                                .child("AGENT"),
                        )
                        .when(!ts.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(ts),
                            )
                        }),
                )
                .children(blocks.into_iter().map(render_message_block))
        }
    }
}

fn render_message_block(block: MessageBlock) -> gpui::Div {
    match block {
        MessageBlock::Heading(h) => div()
            .pt(px(2.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(TEXT_PRIMARY))
            .child(h),
        MessageBlock::Bullet(item) => div()
            .pl(px(8.0))
            .flex()
            .items_start()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .text_color(rgb(ACCENT_SKY))
                    .child("•"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(rgb(TEXT_BODY))
                    .child(item),
            ),
        MessageBlock::Code { lang, content } => div()
            .w_full()
            .p(px(9.0))
            .rounded(px(8.0))
            .bg(alpha(BG_WELL, 0.88))
            .border_1()
            .border_color(alpha(0xFFFFFF, 0.08))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .when(!lang.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(9.5))
                        .text_color(rgb(TEXT_FAINT))
                        .child(lang),
                )
            })
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(rgb(0xCBD5E1))
                    .child(content),
            ),
        MessageBlock::Paragraph(p) => div()
            .text_size(px(12.0))
            .line_height(px(18.0))
            .text_color(rgb(TEXT_BODY))
            .child(p),
    }
}

fn render_pending_prompt_card(text: &str) -> gpui::Div {
    let preview = if text.chars().count() > LONG_USER_TURN_CHARS {
        truncate_chars(text, USER_PREVIEW_CHARS)
    } else {
        text.to_string()
    };
    div()
        .ml(px(40.0))
        .p(px(11.0))
        .rounded(px(12.0))
        .bg(alpha(ACCENT_BLUE, 0.09))
        .border_1()
        .border_color(alpha(ACCENT_SKY, 0.30))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(alpha(TEXT_PRIMARY, 0.85))
                .child(preview),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .font_family(mono_font())
                .text_size(px(10.0))
                .text_color(rgb(ACCENT_SKY))
                .child("● Sending…"),
        )
}

fn render_live_logs_box(detail: &SessionDetailState, running: bool) -> gpui::Div {
    let header_color = if running { ACCENT_SKY } else { TEXT_MUTED };
    let header_label = if running {
        "● LIVE LOGS"
    } else {
        "RECENT LOGS"
    };
    div()
        .mr(px(24.0))
        .rounded(px(12.0))
        .bg(alpha(BG_WELL, 0.88))
        .border_1()
        .border_color(if running {
            alpha(ACCENT_SKY, 0.35)
        } else {
            alpha(0xFFFFFF, 0.09)
        })
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .bg(alpha(0xFFFFFF, 0.03))
                .border_b_1()
                .border_color(alpha(0xFFFFFF, 0.07))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(header_color))
                        .child(header_label),
                )
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(9.5))
                        .text_color(rgb(TEXT_FAINT))
                        .child(format!("{} / {MAX_SESSION_LOGS} lines", detail.logs.len())),
                ),
        )
        .child(
            div()
                .id("session-live-logs-scroll")
                .max_h(px(156.0))
                .overflow_y_scroll()
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .font_family(mono_font())
                .text_size(px(10.5))
                .line_height(px(15.0))
                .text_color(rgb(TEXT_MUTED))
                .when(detail.logs.is_empty(), |d| {
                    d.child(div().text_color(rgb(ACCENT_SKY)).child("Thinking…"))
                })
                .children(detail.logs.iter().map(|line| {
                    div()
                        .w_full()
                        .text_color(rgb(0xCBD5E1))
                        .child(line.clone())
                })),
        )
}

fn render_approval_card(
    idx: usize,
    approval: &SessionApproval,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    if approval.is_question() {
        render_ask_user_question_card(idx, approval, sink)
    } else {
        render_tool_approval_card(idx, approval, sink)
    }
}

fn render_ask_user_question_card(
    card_idx: usize,
    approval: &SessionApproval,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    let skip_id = approval.id.clone();
    let skip_sink = sink.clone();

    div()
        .id(("approval-question-card", card_idx))
        .mr(px(24.0))
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(alpha(ACCENT_BLUE, 0.12))
        .border_1()
        .border_color(alpha(ACCENT_SKY, 0.45))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_SKY))
                        .child("✦ The agent is asking you"),
                )
                .child(badge("AskUserQuestion", ACCENT_SKY, ACCENT_SKY, ACCENT_SKY)),
        )
        .children(
            approval
                .questions
                .iter()
                .enumerate()
                .map(|(qi, q)| render_question_block(card_idx, qi, &approval.id, q, sink)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .pt(px(4.0))
                .border_t_1()
                .border_color(alpha(0xFFFFFF, 0.08))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.0))
                        .text_color(rgb(TEXT_FAINT))
                        .child("Tap an option to answer immediately"),
                )
                .child(action_button(
                    ("approval-skip", card_idx),
                    "Skip",
                    None,
                    false,
                    false,
                    move || {
                        skip_sink.emit(ConsoleEvent::AnswerApproval {
                            id: skip_id.clone(),
                            allow: false,
                            answers_json: None,
                            message: Some(
                                "The user skipped the question; decide yourself or ask in your reply."
                                    .to_string(),
                            ),
                        });
                    },
                )),
        )
}

fn render_question_block(
    card_idx: usize,
    q_idx: usize,
    approval_id: &str,
    q: &ApprovalQuestion,
    sink: &ConsoleSink,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .when_some(q.header.as_ref().filter(|h| !h.trim().is_empty()), |d, h| {
                    d.child(badge(h.to_uppercase(), ACCENT_AMBER, ACCENT_AMBER, ACCENT_AMBER))
                })
                .when(q.multi_select, |d| {
                    d.child(badge("MULTI", TEXT_MUTED, 0xFFFFFF, 0xFFFFFF))
                })
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(q.question.clone()),
                ),
        )
        .children(q.options.iter().enumerate().map(|(oi, opt)| {
            let aid = approval_id.to_string();
            let answers_json = encode_answers_json(&[(q.question.as_str(), opt.label.as_str())]);
            let s = sink.clone();
            let unique_id = card_idx * 10_000 + q_idx * 100 + oi;
            div()
                .id(("approval-q-opt", unique_id))
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(alpha(BG_SURFACE, 0.92))
                .border_1()
                .border_color(alpha(0xFFFFFF, 0.12))
                .cursor_pointer()
                .hover(|st| {
                    st.bg(alpha(ACCENT_BLUE, 0.22))
                        .border_color(alpha(ACCENT_SKY, 0.65))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    s.emit(ConsoleEvent::AnswerApproval {
                        id: aid.clone(),
                        allow: true,
                        answers_json: Some(answers_json.clone()),
                        message: None,
                    });
                })
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .font_family(mono_font())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_AMBER))
                        .child(option_letter(oi)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(opt.label.clone()),
                        )
                        .when_some(
                            opt.description.as_ref().filter(|d| !d.trim().is_empty()),
                            |d, desc| {
                                d.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(desc.clone()),
                                )
                            },
                        ),
                )
        }))
}

fn render_tool_approval_card(
    idx: usize,
    approval: &SessionApproval,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    let tool_name = approval.tool.as_deref().unwrap_or("Tool");
    let allow_id = approval.id.clone();
    let deny_id = approval.id.clone();
    let allow_sink = sink.clone();
    let deny_sink = sink.clone();

    div()
        .id(("approval-tool-card", idx))
        .mr(px(24.0))
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(alpha(ACCENT_AMBER, 0.10))
        .border_1()
        .border_color(alpha(ACCENT_AMBER, 0.45))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_AMBER))
                        .child(format!("⚠ Approval Needed · {tool_name}")),
                )
                .child(badge(
                    approval.id.clone(),
                    TEXT_MUTED,
                    0xFFFFFF,
                    0xFFFFFF,
                )),
        )
        .child(
            div()
                .w_full()
                .p(px(8.0))
                .rounded(px(8.0))
                .bg(alpha(BG_WELL, 0.85))
                .border_1()
                .border_color(alpha(0xFFFFFF, 0.08))
                .font_family(mono_font())
                .text_size(px(11.0))
                .line_height(px(16.0))
                .text_color(rgb(TEXT_PRIMARY))
                .child(approval.label().to_string()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(action_button(
                    ("approval-deny", idx),
                    "✕ Deny",
                    Some(ACCENT_ROSE),
                    false,
                    false,
                    move || {
                        deny_sink.emit(ConsoleEvent::AnswerApproval {
                            id: deny_id.clone(),
                            allow: false,
                            answers_json: None,
                            message: None,
                        });
                    },
                ))
                .child(action_button(
                    ("approval-allow", idx),
                    "✓ Allow",
                    Some(ACCENT_EMERALD),
                    true,
                    false,
                    move || {
                        allow_sink.emit(ConsoleEvent::AnswerApproval {
                            id: allow_id.clone(),
                            allow: true,
                            answers_json: None,
                            message: None,
                        });
                    },
                )),
        )
}

fn render_session_composer(
    detail: &SessionDetailState,
    running: bool,
    closed: bool,
    sink: &ConsoleSink,
) -> gpui::Div {
    let trimmed_empty = detail.composer.trim().is_empty();
    let placeholder = if running {
        "Redirect agent midway… (Enter) or click Queue"
    } else if closed {
        "Reopen session with a new order…"
    } else {
        "Give more orders… (Enter to send · Ctrl+Enter for new line)"
    };

    let sid = detail.session_id.clone();
    let composer_text = detail.composer.clone();
    let char_count = detail.composer.chars().count();
    let line_count = detail.composer.lines().count().max(1);

    div()
        .flex_none()
        .px(px(16.0))
        .py(px(10.0))
        .bg(alpha(BG_SURFACE, 0.96))
        .border_t_1()
        .border_color(alpha(0xFFFFFF, 0.10))
        .flex()
        .flex_col()
        .gap(px(8.0))
        // Queued follow-ups list
        .when(!detail.queue.is_empty(), |d| {
            d.child(
                div()
                    .p(px(8.0))
                    .rounded(px(10.0))
                    .bg(alpha(BG_WELL, 0.72))
                    .border_1()
                    .border_color(alpha(ACCENT_SKY, 0.25))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(section_heading(
                        format!("QUEUED FOLLOW-UPS ({})", detail.queue.len()),
                        Some("Runs automatically in order".into()),
                    ))
                    .child(
                        div()
                            .id("session-queue-scroll")
                            .max_h(px(92.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .children(detail.queue.iter().enumerate().map(|(q_idx, item)| {
                                let s = sink.clone();
                                let q_sid = sid.clone();
                                div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(7.0))
                                    .bg(alpha(0xFFFFFF, 0.04))
                                    .border_1()
                                    .border_color(alpha(0xFFFFFF, 0.08))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .font_family(mono_font())
                                            .text_size(px(11.0))
                                            .text_color(rgb(TEXT_BODY))
                                            .overflow_hidden()
                                            .child(format!("#{} {}", q_idx + 1, item)),
                                    )
                                    .child(
                                        div()
                                            .id(("queue-rm", q_idx))
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(5.0))
                                            .font_family(mono_font())
                                            .text_size(px(10.5))
                                            .text_color(rgb(TEXT_MUTED))
                                            .cursor_pointer()
                                            .hover(|st| {
                                                st.bg(alpha(ACCENT_ROSE, 0.20))
                                                    .text_color(rgb(ACCENT_ROSE))
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(move |_: &ClickEvent, _w, _cx| {
                                                s.emit(ConsoleEvent::RemoveQueueItem {
                                                    session_id: q_sid.clone(),
                                                    index: q_idx,
                                                });
                                            })
                                            .child("✕"),
                                    )
                            })),
                    ),
            )
        })
        // Composer input box + primary/secondary action buttons
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(8.0))
                .child(
                    div()
                        .id("session-composer-box")
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(36.0))
                        .max_h(px(120.0))
                        .overflow_y_scroll()
                        .px(px(11.0))
                        .py(px(8.0))
                        .rounded(px(10.0))
                        .bg(alpha(BG_WELL, 0.86))
                        .border_1()
                        .border_color(if trimmed_empty {
                            alpha(0xFFFFFF, 0.12)
                        } else {
                            alpha(ACCENT_SKY, 0.55)
                        })
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(if trimmed_empty {
                            rgb(TEXT_FAINT)
                        } else {
                            rgb(TEXT_PRIMARY)
                        })
                        .child(if trimmed_empty {
                            placeholder.to_string()
                        } else {
                            format!("{}▏", detail.composer)
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        // Queue button (always available when text is non-empty)
                        .child({
                            let s = sink.clone();
                            let id = sid.clone();
                            let txt = composer_text.clone();
                            action_button(
                                ("composer-queue", 0),
                                "≡ Queue",
                                Some(ACCENT_SKY),
                                false,
                                trimmed_empty,
                                move || {
                                    if let Some(ev) =
                                        build_composer_event(&id, &txt, running, true)
                                    {
                                        s.emit(ev);
                                    }
                                },
                            )
                        })
                        // Send (or Redirect when running) primary button
                        .child({
                            let s = sink.clone();
                            let id = sid.clone();
                            let txt = composer_text.clone();
                            let (label, accent) = if running {
                                ("↪ Redirect", ACCENT_AMBER)
                            } else {
                                ("↵ Send", ACCENT_SKY)
                            };
                            action_button(
                                ("composer-send", 0),
                                label,
                                Some(accent),
                                true,
                                trimmed_empty,
                                move || {
                                    if let Some(ev) =
                                        build_composer_event(&id, &txt, running, false)
                                    {
                                        s.emit(ev);
                                    }
                                },
                            )
                        })
                        // Stop button when running
                        .when(running, |d| {
                            let s = sink.clone();
                            let id = sid.clone();
                            d.child(action_button(
                                ("composer-stop", 0),
                                "■ Stop",
                                Some(ACCENT_ROSE),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::StopSession {
                                        session_id: id.clone(),
                                    });
                                },
                            ))
                        })
                        // Close button when open
                        .when(!closed, |d| {
                            let s = sink.clone();
                            let id = sid.clone();
                            d.child(action_button(
                                ("composer-close", 0),
                                "Close",
                                None,
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::CloseSession {
                                        session_id: id.clone(),
                                    });
                                },
                            ))
                        }),
                ),
        )
        // Subtle footer hints
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .font_family(mono_font())
                .text_size(px(10.0))
                .text_color(rgb(TEXT_FAINT))
                .child(if running {
                    "Enter: redirect mid-turn · Queue: run next when turn finishes"
                } else {
                    "Enter: send · Queue: append to follow-up queue"
                })
                .when(char_count > 0, |d| {
                    d.child(format!("{line_count}L · {char_count} chars"))
                }),
        )
}

// ───────────────────────────── Goal Inspector sections ─────────────────────────────

fn render_goal_header(
    model: &ConsoleModel,
    detail: &GoalDetailState,
    summary: Option<&GoalSummary>,
    sink: &ConsoleSink,
) -> gpui::Div {
    let gid = detail.goal_id;
    let status = summary.map(|g| g.status).unwrap_or(GoalStatus::Open);
    let tone = goal_status_tone(status);
    let title = summary
        .map(|g| g.title.as_str())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("Goal Inspector");
    let autopilot = summary.is_some_and(|g| g.autopilot);
    let project = summary.and_then(|g| g.project.clone());
    let done_when = summary.map(|g| g.done_when.as_str()).unwrap_or("").trim();
    let non_goals = summary.map(|g| g.non_goals.as_str()).unwrap_or("").trim();

    div()
        .flex_none()
        .px(px(16.0))
        .py(px(12.0))
        .bg(alpha(BG_SURFACE, 0.94))
        .border_b_1()
        .border_color(alpha(0xFFFFFF, 0.10))
        .flex()
        .flex_col()
        .gap(px(10.0))
        // Top title & lifecycle buttons row
        .child(
            div()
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
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .when_some(model.return_target.clone(), |d, prev| {
                                    let s = sink.clone();
                                    d.child(action_button(
                                        ("goal-back", 0),
                                        "← Back",
                                        None,
                                        false,
                                        false,
                                        move || {
                                            s.emit(ConsoleEvent::TargetChanged(prev.clone()));
                                        },
                                    ))
                                })
                                .child(badge(
                                    format!("GOAL #{gid}"),
                                    ACCENT_AMBER,
                                    ACCENT_AMBER,
                                    ACCENT_AMBER,
                                ))
                                .child(badge(tone.label, tone.color, tone.color, tone.color))
                                .when_some(project.clone(), |d, p| {
                                    d.child(badge(format!("p:{p}"), TEXT_BODY, 0xFFFFFF, 0xFFFFFF))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(title.to_string()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        // Autopilot toggle
                        .child({
                            let s = sink.clone();
                            let next = !autopilot;
                            action_button(
                                ("goal-autopilot", gid as usize),
                                if autopilot {
                                    "⚡ Autopilot ON"
                                } else {
                                    "Autopilot OFF"
                                },
                                if autopilot { Some(ACCENT_VIOLET) } else { None },
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::ToggleGoalAutopilot {
                                        goal_id: gid,
                                        autopilot: next,
                                    });
                                },
                            )
                        })
                        // Start a new session attached to this goal
                        .when(!status.is_closed(), |d| {
                            let s = sink.clone();
                            let proj = project.clone();
                            let goal_title = title.to_string();
                            d.child(action_button(
                                ("goal-new-sess", gid as usize),
                                "+ New Chat",
                                Some(ACCENT_SKY),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::CreateSession {
                                        prompt: format!(
                                            "Continue Goal #{gid}: {goal_title}"
                                        ),
                                        engine: None,
                                        project: proj.clone(),
                                        goal_id: Some(gid),
                                    });
                                },
                            ))
                        })
                        // Close / Reopen controls
                        .when(!status.is_closed(), |d| {
                            let s_done = sink.clone();
                            let s_drop = sink.clone();
                            d.child(action_button(
                                ("goal-done", gid as usize),
                                "✓ Mark Done",
                                Some(ACCENT_EMERALD),
                                true,
                                false,
                                move || {
                                    s_done.emit(ConsoleEvent::CloseGoal {
                                        goal_id: gid,
                                        status: GoalStatus::Done,
                                    });
                                },
                            ))
                            .child(action_button(
                                ("goal-drop", gid as usize),
                                "Drop",
                                Some(ACCENT_ROSE),
                                false,
                                false,
                                move || {
                                    s_drop.emit(ConsoleEvent::CloseGoal {
                                        goal_id: gid,
                                        status: GoalStatus::Dropped,
                                    });
                                },
                            ))
                        })
                        .when(status.is_closed(), |d| {
                            let s = sink.clone();
                            d.child(action_button(
                                ("goal-reopen", gid as usize),
                                "↺ Reopen",
                                Some(ACCENT_AMBER),
                                true,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::ReopenGoal { goal_id: gid });
                                },
                            ))
                        })
                        .child({
                            let s = sink.clone();
                            action_button(
                                ("goal-refresh", gid as usize),
                                "↻",
                                None,
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::RefreshRequested(ConsoleTarget::Goal(
                                        gid,
                                    )));
                                },
                            )
                        }),
                ),
        )
        // Compact stats strip
        .when_some(summary, |d, g| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .font_family(mono_font())
                    .text_size(px(10.5))
                    .text_color(rgb(TEXT_MUTED))
                    .child(format!("Sessions: {}/{} live", g.live_sessions, g.sessions))
                    .child(format!("Chain: {}/{}", g.depth, g.max_depth.max(1)))
                    .child(format!("Open steps: {}", detail.proposals.len()))
                    .child(format!("Gates: {}", g.gates))
                    .child(format!("Batches: {}", detail.batches.len()))
                    .when(g.reopen_count > 0, |row| {
                        row.child(
                            div()
                                .text_color(rgb(ACCENT_AMBER))
                                .child(format!("Reopened ×{}", g.reopen_count)),
                        )
                    }),
            )
        })
        // Scope card (Done When / Out of Scope)
        .when(!done_when.is_empty() || !non_goals.is_empty(), |d| {
            d.child(
                div()
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(alpha(BG_WELL, 0.72))
                    .border_1()
                    .border_color(alpha(0xFFFFFF, 0.08))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when(!done_when.is_empty(), |box_d| {
                        box_d.child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .child(badge("DONE WHEN", ACCENT_EMERALD, ACCENT_EMERALD, ACCENT_EMERALD))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(11.5))
                                        .text_color(rgb(TEXT_BODY))
                                        .child(done_when.to_string()),
                                ),
                        )
                    })
                    .when(!non_goals.is_empty(), |box_d| {
                        box_d.child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .child(badge("OUT OF SCOPE", TEXT_MUTED, 0xFFFFFF, 0xFFFFFF))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(11.5))
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(non_goals.to_string()),
                                ),
                        )
                    }),
            )
        })
}

fn render_gates_section(gates: &[&GoalProposal], sink: &ConsoleSink) -> gpui::Div {
    div()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(ACCENT_AMBER, 0.08))
        .border_1()
        .border_color(alpha(ACCENT_AMBER, 0.42))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section_heading(
            format!("⚠ COMMIT & RELEASE GATES ({})", gates.len()),
            Some("Always requires your explicit approval".into()),
        ))
        .children(gates.iter().map(|p| {
            let pid = p.id;
            let engine = p.engine;
            let s_approve = sink.clone();
            let s_dismiss = sink.clone();
            let sess_id = p.session.clone();
            let s_sess = sink.clone();
            let body = if !p.text.trim().is_empty() {
                p.text.clone()
            } else {
                p.title.clone()
            };

            div()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(alpha(BG_WELL, 0.80))
                .border_1()
                .border_color(alpha(ACCENT_AMBER, 0.30))
                .flex()
                .flex_col()
                .gap(px(8.0))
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
                                .child(badge("GATE", ACCENT_AMBER, ACCENT_AMBER, ACCENT_AMBER))
                                .when(!p.title.trim().is_empty(), |d| {
                                    d.child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(p.title.clone()),
                                    )
                                }),
                        )
                        .when(!sess_id.is_empty(), |d| {
                            d.child(action_button(
                                ("gate-sess", pid as usize),
                                format!("↗ {}", truncate_chars(&sess_id, 18)),
                                None,
                                false,
                                false,
                                move || {
                                    s_sess.emit(ConsoleEvent::TargetChanged(
                                        ConsoleTarget::Session(sess_id.clone()),
                                    ));
                                },
                            ))
                        }),
                )
                .when(!body.is_empty() && body != p.title, |d| {
                    d.child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(rgb(0xFDE68A))
                            .child(body),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(action_button(
                            ("gate-dismiss", pid as usize),
                            "Dismiss",
                            Some(ACCENT_ROSE),
                            false,
                            false,
                            move || {
                                s_dismiss.emit(ConsoleEvent::DismissProposal { proposal_id: pid });
                            },
                        ))
                        .child(action_button(
                            ("gate-approve", pid as usize),
                            "✓ Approve Gate",
                            Some(ACCENT_AMBER),
                            true,
                            false,
                            move || {
                                s_approve.emit(ConsoleEvent::ApproveProposal {
                                    proposal_id: pid,
                                    engine,
                                });
                            },
                        )),
                )
        }))
}

fn render_done_review_section(
    goal_id: i64,
    items: &[&GoalProposal],
    sink: &ConsoleSink,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(items.iter().map(|p| {
            let is_done = p.kind == ProposalKind::Done;
            let accent = if is_done { ACCENT_EMERALD } else { ACCENT_VIOLET };
            let kind_label = if is_done { "DONE NOTICE" } else { "CHAIN REVIEW" };
            let pid = p.id;
            let engine = p.engine;
            let s_primary = sink.clone();
            let s_dismiss = sink.clone();

            div()
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(alpha(accent, 0.10))
                .border_1()
                .border_color(alpha(accent, 0.40))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge(kind_label, accent, accent, accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(if !p.title.trim().is_empty() {
                                    p.title.clone()
                                } else {
                                    p.text.clone()
                                }),
                        ),
                )
                .when(!p.text.trim().is_empty() && p.text != p.title, |d| {
                    d.child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(17.0))
                            .text_color(rgb(TEXT_BODY))
                            .child(p.text.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(action_button(
                            ("notice-dismiss", pid as usize),
                            "Dismiss",
                            None,
                            false,
                            false,
                            move || {
                                s_dismiss.emit(ConsoleEvent::DismissProposal { proposal_id: pid });
                            },
                        ))
                        .child(if is_done {
                            action_button(
                                ("notice-mark-done", pid as usize),
                                "✓ Close Goal as Done",
                                Some(ACCENT_EMERALD),
                                true,
                                false,
                                move || {
                                    s_primary.emit(ConsoleEvent::CloseGoal {
                                        goal_id,
                                        status: GoalStatus::Done,
                                    });
                                },
                            )
                        } else {
                            action_button(
                                ("notice-approve", pid as usize),
                                "▶ Continue Chain",
                                Some(ACCENT_VIOLET),
                                true,
                                false,
                                move || {
                                    s_primary.emit(ConsoleEvent::ApproveProposal {
                                        proposal_id: pid,
                                        engine,
                                    });
                                },
                            )
                        }),
                )
        }))
}

fn render_proposals_section(
    detail: &GoalDetailState,
    summary: Option<&GoalSummary>,
    steps: &[&GoalProposal],
    sink: &ConsoleSink,
) -> gpui::Div {
    let batch_draft_opt = detail.batch_draft.clone().or_else(|| {
        if steps.len() >= 2 {
            Some(build_batch_draft_from_proposals(
                detail.goal_id,
                summary,
                steps,
            ))
        } else {
            None
        }
    });

    div()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(BG_SURFACE, 0.86))
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.10))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!("PROPOSED NEXT STEPS ({})", steps.len())),
                )
                .when_some(batch_draft_opt.clone(), |d, draft| {
                    let count = draft.active_count();
                    let s = sink.clone();
                    d.child(action_button(
                        ("goal-run-batch", detail.goal_id as usize),
                        format!("⊞ Run All in Parallel ({count})"),
                        Some(ACCENT_SKY),
                        true,
                        count == 0,
                        move || {
                            s.emit(ConsoleEvent::LaunchBatch(draft.clone()));
                        },
                    ))
                }),
        )
        // Explicit BatchDraft preview card when the host has populated `detail.batch_draft`
        .when_some(detail.batch_draft.as_ref(), |d, draft| {
            d.child(render_batch_draft_preview(draft, sink))
        })
        .when(steps.is_empty(), |d| {
            d.child(
                div()
                    .py(px(12.0))
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_FAINT))
                    .child("No pending step proposals for this goal."),
            )
        })
        .children(
            steps
                .iter()
                .map(|p| render_step_proposal_card(p, sink)),
        )
}

fn render_batch_draft_preview(draft: &BatchDraft, sink: &ConsoleSink) -> gpui::Div {
    let active = draft.active_count();
    let launch_draft = draft.clone();
    let s = sink.clone();
    div()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(alpha(ACCENT_BLUE, 0.10))
        .border_1()
        .border_color(alpha(ACCENT_SKY, 0.35))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_SKY))
                        .child(format!(
                            "BATCH DRAFT · {} ({active}/{} tasks · {}x)",
                            draft.title,
                            draft.tasks.len(),
                            draft.max_concurrency
                        )),
                )
                .child(action_button(
                    ("draft-launch", 0),
                    format!("▶ Launch {active}"),
                    Some(ACCENT_SKY),
                    true,
                    active == 0,
                    move || {
                        s.emit(ConsoleEvent::LaunchBatch(launch_draft.clone()));
                    },
                )),
        )
        .when(!draft.repo_root.is_empty(), |d| {
            d.child(
                div()
                    .font_family(mono_font())
                    .text_size(px(10.0))
                    .text_color(rgb(TEXT_MUTED))
                    .child(format!("Repo: {}", draft.repo_root)),
            )
        })
}

fn render_step_proposal_card(
    p: &GoalProposal,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    let pid = p.id;
    let default_engine = p.engine.unwrap_or(ConsoleEngine::Claude);
    let alt_engine = match default_engine {
        ConsoleEngine::Claude => ConsoleEngine::Agy,
        ConsoleEngine::Agy => ConsoleEngine::Claude,
    };

    let s_approve = sink.clone();
    let s_alt = sink.clone();
    let s_promote = sink.clone();
    let s_dismiss = sink.clone();
    let s_sess = sink.clone();
    let sess_id = p.session.clone();

    let heading = if !p.title.trim().is_empty() {
        p.title.clone()
    } else {
        truncate_chars(&p.text, 110)
    };
    let show_detail = !p.text.trim().is_empty() && p.text.trim() != heading.trim();

    div()
        .id(("proposal-card", pid as usize))
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(alpha(BG_WELL, 0.72))
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.09))
        .flex()
        .flex_col()
        .gap(px(7.0))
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
                                .flex_wrap()
                                .items_center()
                                .gap(px(5.0))
                                .child(badge("STEP", ACCENT_SKY, ACCENT_SKY, ACCENT_SKY))
                                .child(badge(
                                    default_engine.as_str(),
                                    TEXT_MUTED,
                                    0xFFFFFF,
                                    0xFFFFFF,
                                ))
                                .when(p.depth > 0, |d| {
                                    d.child(badge(
                                        format!("d{}", p.depth),
                                        TEXT_FAINT,
                                        0xFFFFFF,
                                        0xFFFFFF,
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .line_height(px(17.0))
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(heading),
                        ),
                )
                .when(!sess_id.is_empty(), |d| {
                    d.child(action_button(
                        ("proposal-sess", pid as usize),
                        format!("↗ {}", truncate_chars(&sess_id, 14)),
                        None,
                        false,
                        false,
                        move || {
                            s_sess.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Session(
                                sess_id.clone(),
                            )));
                        },
                    ))
                }),
        )
        .when(show_detail, |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(rgb(TEXT_MUTED))
                    .child(truncate_chars(&p.text, 280)),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(action_button(
                    ("proposal-dismiss", pid as usize),
                    "Dismiss",
                    Some(ACCENT_ROSE),
                    false,
                    false,
                    move || {
                        s_dismiss.emit(ConsoleEvent::DismissProposal { proposal_id: pid });
                    },
                ))
                .child(action_button(
                    ("proposal-promote", pid as usize),
                    "◎ Promote to Goal",
                    Some(ACCENT_VIOLET),
                    false,
                    false,
                    move || {
                        s_promote.emit(ConsoleEvent::PromoteProposalToGoal {
                            proposal_id: pid,
                            done_when: String::new(),
                            non_goals: String::new(),
                        });
                    },
                ))
                .child(action_button(
                    ("proposal-alt-engine", pid as usize),
                    format!("Run ({})", alt_engine.as_str()),
                    None,
                    false,
                    false,
                    move || {
                        s_alt.emit(ConsoleEvent::ApproveProposal {
                            proposal_id: pid,
                            engine: Some(alt_engine),
                        });
                    },
                ))
                .child(action_button(
                    ("proposal-approve", pid as usize),
                    "✓ Approve",
                    Some(ACCENT_EMERALD),
                    true,
                    false,
                    move || {
                        s_approve.emit(ConsoleEvent::ApproveProposal {
                            proposal_id: pid,
                            engine: Some(default_engine),
                        });
                    },
                )),
        )
}

fn render_batches_section(batches: &[BatchRow], sink: &ConsoleSink) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_heading(
            format!("PARALLEL BATCH PROGRESS ({})", batches.len()),
            None,
        ))
        .children(batches.iter().map(|b| render_batch_card(b, sink)))
}

fn render_batch_card(batch: &BatchRow, sink: &ConsoleSink) -> gpui::Stateful<gpui::Div> {
    let stats = summarize_batch(batch);
    let accent = if batch.status.eq_ignore_ascii_case("completed")
        || batch.status.eq_ignore_ascii_case("merged")
    {
        ACCENT_VIOLET
    } else if batch.status.eq_ignore_ascii_case("failed") || stats.has_issues {
        ACCENT_ROSE
    } else if batch.status.eq_ignore_ascii_case("running") {
        ACCENT_SKY
    } else {
        TEXT_MUTED
    };

    let bid = batch.id;
    let base_branch = if batch.base_branch.is_empty() {
        "main"
    } else {
        batch.base_branch.as_str()
    };

    div()
        .id(("batch-card", bid as usize))
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(BG_SURFACE, 0.90))
        .border_1()
        .border_color(alpha(accent, 0.42))
        .flex()
        .flex_col()
        .gap(px(9.0))
        // Batch header + Merge / Cancel controls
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
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(format!("⊞ #{} {}", batch.id, batch.title)),
                                )
                                .child(badge(
                                    batch.status.to_uppercase(),
                                    accent,
                                    accent,
                                    accent,
                                )),
                        )
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(10.0))
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!(
                                    "{}{} → {} · {}/{} merged ({}%)",
                                    if batch.repo_root.is_empty() {
                                        String::new()
                                    } else {
                                        format!("{} · ", short_repo_name(&batch.repo_root))
                                    },
                                    if batch.integration_branch.is_empty() {
                                        "worktree"
                                    } else {
                                        batch.integration_branch.as_str()
                                    },
                                    base_branch,
                                    stats.completed,
                                    stats.total,
                                    stats.percent
                                )),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(stats.can_merge, |d| {
                            let s = sink.clone();
                            d.child(action_button(
                                ("batch-merge", bid as usize),
                                format!("⑂ Merge to {base_branch}"),
                                Some(ACCENT_EMERALD),
                                true,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::MergeBatch { batch_id: bid });
                                },
                            ))
                        })
                        .when(stats.can_cancel, |d| {
                            let s = sink.clone();
                            d.child(action_button(
                                ("batch-cancel", bid as usize),
                                "✕ Cancel",
                                Some(ACCENT_ROSE),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::CancelBatch { batch_id: bid });
                                },
                            ))
                        }),
                ),
        )
        // Progress bar + Wave breakdown pills
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .bg(alpha(0xFFFFFF, 0.08))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(stats.percent as f32 / 100.0))
                                .bg(rgb(accent)),
                        ),
                )
                .when(!stats.waves.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.0))
                            .children(stats.waves.iter().map(|(w, done, total)| {
                                let w_color = if done == total {
                                    ACCENT_EMERALD
                                } else {
                                    ACCENT_SKY
                                };
                                badge(format!("W{w}: {done}/{total}"), w_color, w_color, w_color)
                            }))
                            .when(stats.failed > 0, |row| {
                                row.child(badge(
                                    format!("{} failed", stats.failed),
                                    ACCENT_ROSE,
                                    ACCENT_ROSE,
                                    ACCENT_ROSE,
                                ))
                            }),
                    )
                }),
        )
        // Individual worker tasks
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(
                    batch
                        .tasks
                        .iter()
                        .map(|task| render_batch_task_row(task, sink)),
                ),
        )
}

fn render_batch_task_row(task: &BatchTaskRow, sink: &ConsoleSink) -> gpui::Div {
    let st = task.status.trim().to_ascii_lowercase();
    let (icon, color, status_label) = match st.as_str() {
        "merged" => ("✓", ACCENT_EMERALD, "merged · cleaned"),
        "done" => ("✓", ACCENT_EMERALD, "done"),
        "running" | "merging" => ("●", ACCENT_SKY, task.status.as_str()),
        "failed" | "conflict" => ("⚠", ACCENT_ROSE, task.status.as_str()),
        "skipped" => ("–", TEXT_FAINT, "skipped"),
        _ => ("○", TEXT_MUTED, task.status.as_str()),
    };

    let session_opt = task.session_id.clone().filter(|s| !s.is_empty());

    div()
        .p(px(7.0))
        .rounded(px(8.0))
        .bg(alpha(BG_WELL, 0.65))
        .border_1()
        .border_color(if st == "failed" || st == "conflict" {
            alpha(ACCENT_ROSE, 0.35)
        } else {
            alpha(0xFFFFFF, 0.07)
        })
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .text_color(rgb(TEXT_FAINT))
                                .child(format!("W{}", task.wave)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_size(px(10.5))
                                .text_color(rgb(color))
                                .child(icon),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .text_color(if st == "skipped" {
                                    rgb(TEXT_FAINT)
                                } else {
                                    rgb(TEXT_BODY)
                                })
                                .overflow_hidden()
                                .child(truncate_chars(&task.title, 78)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(task.engine.as_ref().filter(|e| !e.is_empty()), |d, eng| {
                            d.child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(eng.clone()),
                            )
                        })
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .text_color(rgb(color))
                                .child(status_label.to_string()),
                        )
                        .when_some(session_opt, |d, sid| {
                            let s = sink.clone();
                            d.child(action_button(
                                ("batch-task-sess", task.id as usize),
                                "Open ↗",
                                Some(ACCENT_SKY),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Session(
                                        sid.clone(),
                                    )));
                                },
                            ))
                        }),
                ),
        )
        .when_some(task.error.as_ref().filter(|e| !e.trim().is_empty()), |d, err| {
            d.child(
                div()
                    .pl(px(22.0))
                    .font_family(mono_font())
                    .text_size(px(10.0))
                    .text_color(rgb(ACCENT_ROSE))
                    .child(truncate_chars(err, 180)),
            )
        })
}

fn render_linked_sessions_section(
    sessions: &[&SessionSummary],
    sink: &ConsoleSink,
) -> gpui::Div {
    div()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(BG_SURFACE, 0.86))
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.10))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section_heading(
            format!("LINKED SESSIONS ({})", sessions.len()),
            Some("Click to open transcript".into()),
        ))
        .when(sessions.is_empty(), |d| {
            d.child(
                div()
                    .py(px(8.0))
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_FAINT))
                    .child("No sessions linked to this goal yet."),
            )
        })
        .children(sessions.iter().enumerate().map(|(idx, sess)| {
            let tone = session_status_tone(&sess.status);
            let sid = sess.id.clone();
            let s = sink.clone();
            let ts = short_timestamp(if sess.updated_at.is_empty() {
                &sess.created_at
            } else {
                &sess.updated_at
            });
            div()
                .id(("goal-linked-sess", idx))
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(alpha(BG_WELL, 0.68))
                .border_1()
                .border_color(if sess.is_running() {
                    alpha(ACCENT_SKY, 0.35)
                } else {
                    alpha(0xFFFFFF, 0.08)
                })
                .cursor_pointer()
                .hover(|st| {
                    st.bg(alpha(BG_ELEVATED, 0.72))
                        .border_color(alpha(ACCENT_SKY, 0.55))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    s.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Session(
                        sid.clone(),
                    )));
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .size(px(7.0))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(tone.color)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .overflow_hidden()
                                        .child(truncate_chars(
                                            if sess.title.trim().is_empty() {
                                                &sess.id
                                            } else {
                                                &sess.title
                                            },
                                            72,
                                        )),
                                )
                                .when_some(
                                    sess.last.as_ref().filter(|l| !l.trim().is_empty()),
                                    |d, last| {
                                        d.child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(rgb(TEXT_FAINT))
                                                .overflow_hidden()
                                                .child(truncate_chars(last, 92)),
                                        )
                                    },
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(badge(tone.label, tone.color, tone.color, tone.color))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .text_color(rgb(TEXT_FAINT))
                                .child(sess.engine.clone()),
                        )
                        .when(!ts.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(ts),
                            )
                        }),
                )
        }))
}

fn render_parked_section(parked: &[ParkedIdea], sink: &ConsoleSink) -> gpui::Div {
    div()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(BG_SURFACE, 0.78))
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.08))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_heading(
            format!("PARKED IDEAS ({})", parked.len()),
            Some("Off-goal notes saved for later".into()),
        ))
        .children(parked.iter().map(|idea| {
            let sid = idea.session.clone();
            let s = sink.clone();
            div()
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(alpha(BG_WELL, 0.60))
                .border_1()
                .border_color(alpha(0xFFFFFF, 0.06))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(rgb(TEXT_MUTED))
                        .child(idea.text.clone()),
                )
                .when(!sid.is_empty(), |d| {
                    d.child(action_button(
                        ("parked-sess", idea.id as usize),
                        "↗",
                        None,
                        false,
                        false,
                        move || {
                            s.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Session(
                                sid.clone(),
                            )));
                        },
                    ))
                })
        }))
}

fn render_events_section(events: &[GoalEventRow], sink: &ConsoleSink) -> gpui::Div {
    div()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(BG_SURFACE, 0.78))
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.08))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_heading(
            format!("GOAL TIMELINE ({})", events.len()),
            None,
        ))
        .children(events.iter().take(20).map(|ev| {
            let ts = short_timestamp(&ev.at);
            let sess = ev.session.clone().filter(|s| !s.is_empty());
            div()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(alpha(BG_WELL, 0.55))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(!ts.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(ts),
                            )
                        })
                        .child(badge(ev.kind.clone(), ACCENT_SKY, ACCENT_SKY, ACCENT_SKY))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.0))
                                .text_color(rgb(TEXT_MUTED))
                                .overflow_hidden()
                                .child(truncate_chars(&ev.data, 120)),
                        ),
                )
                .when_some(sess, |d, sid| {
                    let s = sink.clone();
                    d.child(action_button(
                        ("event-sess", ev.id as usize),
                        "↗",
                        None,
                        false,
                        false,
                        move || {
                            s.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Session(
                                sid.clone(),
                            )));
                        },
                    ))
                })
        }))
}

// ───────────────────────────── unit tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::model::{
        ApprovalQuestionOption, AvailableLink, AvailableService, ConsoleCommand, ConsoleTab,
    };

    fn sample_permissions() -> SessionPermissions {
        SessionPermissions {
            session_id: "sess-42".into(),
            engine: "claude".into(),
            dirs: vec!["C:/repos/relie".into()],
            mcp: vec!["drive".into()],
            permission_mode: None,
            default_permission_mode: PermissionMode::AcceptEdits,
            available_links: vec![
                AvailableLink {
                    name: "relie".into(),
                    path: "C:/repos/relie".into(),
                },
                AvailableLink {
                    name: "flowmap".into(),
                    path: "C:/repos/flowmap".into(),
                },
            ],
            available_services: vec![
                AvailableService {
                    server: "drive".into(),
                    alias: "drive".into(),
                },
                AvailableService {
                    server: "atlassian".into(),
                    alias: "jira".into(),
                },
            ],
        }
    }

    #[test]
    fn composer_event_routes_send_redirect_and_queue() {
        // Empty / whitespace-only composer emits nothing.
        assert_eq!(build_composer_event("s1", "   \n\t ", false, false), None);

        // Idle session -> normal send.
        assert_eq!(
            build_composer_event("s1", "  run tests  ", false, false),
            Some(ConsoleEvent::SendMessage {
                session_id: "s1".into(),
                prompt: "run tests".into(),
                redirect: false,
                queue: false,
            })
        );

        // Running session + primary action -> redirect mid-turn.
        assert_eq!(
            build_composer_event("s1", "switch to gpui", true, false),
            Some(ConsoleEvent::SendMessage {
                session_id: "s1".into(),
                prompt: "switch to gpui".into(),
                redirect: true,
                queue: false,
            })
        );

        // Running or idle session + explicit queue -> queued follow-up.
        assert_eq!(
            build_composer_event("s1", "next check diff", true, true),
            Some(ConsoleEvent::SendMessage {
                session_id: "s1".into(),
                prompt: "next check diff".into(),
                redirect: false,
                queue: true,
            })
        );
    }

    #[test]
    fn answers_json_escapes_special_characters_validly() {
        let json_str = encode_answers_json(&[
            ("Pick \"mode\"\nnow?", "Option A \\ fast\tpath"),
            ("Second", "ok"),
        ]);
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).expect("must be valid JSON");
        assert_eq!(
            parsed["Pick \"mode\"\nnow?"].as_str(),
            Some("Option A \\ fast\tpath")
        );
        assert_eq!(parsed["Second"].as_str(), Some("ok"));
    }

    #[test]
    fn permissions_events_toggle_mode_dirs_and_mcp() {
        let perms = sample_permissions();
        assert_eq!(effective_permission_mode(&perms), PermissionMode::AcceptEdits);

        let mode_ev = build_permission_mode_event(&perms, PermissionMode::BypassPermissions);
        assert_eq!(
            mode_ev,
            ConsoleEvent::UpdateSessionPermissions {
                session_id: "sess-42".into(),
                dirs: vec!["C:/repos/relie".into()],
                mcp: vec!["drive".into()],
                permission_mode: Some(PermissionMode::BypassPermissions),
            }
        );

        // Adding a new link appends it.
        let add_dir = build_toggle_dir_event(&perms, "C:/repos/flowmap");
        assert_eq!(
            add_dir,
            ConsoleEvent::UpdateSessionPermissions {
                session_id: "sess-42".into(),
                dirs: vec!["C:/repos/relie".into(), "C:/repos/flowmap".into()],
                mcp: vec!["drive".into()],
                permission_mode: None,
            }
        );

        // Toggling an existing dir (case-insensitively) removes it.
        let rm_dir = build_toggle_dir_event(&perms, "c:/repos/RELIE");
        assert_eq!(
            rm_dir,
            ConsoleEvent::UpdateSessionPermissions {
                session_id: "sess-42".into(),
                dirs: vec![],
                mcp: vec!["drive".into()],
                permission_mode: None,
            }
        );

        // Toggling MCP adds and removes cleanly.
        let add_mcp = build_toggle_mcp_event(&perms, "atlassian");
        assert_eq!(
            add_mcp,
            ConsoleEvent::UpdateSessionPermissions {
                session_id: "sess-42".into(),
                dirs: vec!["C:/repos/relie".into()],
                mcp: vec!["drive".into(), "atlassian".into()],
                permission_mode: None,
            }
        );
        let rm_mcp = build_toggle_mcp_event(&perms, "DRIVE");
        assert_eq!(
            rm_mcp,
            ConsoleEvent::UpdateSessionPermissions {
                session_id: "sess-42".into(),
                dirs: vec!["C:/repos/relie".into()],
                mcp: vec![],
                permission_mode: None,
            }
        );
    }

    #[test]
    fn parse_message_blocks_extracts_headings_bullets_code_and_paragraphs() {
        let md = "## Summary\nFirst line\nsecond line\n\n- item one\n* item two\n\n```rust\nlet x = 1;\n```\nDone.";
        let blocks = parse_message_blocks(md);
        assert_eq!(
            blocks,
            vec![
                MessageBlock::Heading("Summary".into()),
                MessageBlock::Paragraph("First line\nsecond line".into()),
                MessageBlock::Bullet("item one".into()),
                MessageBlock::Bullet("item two".into()),
                MessageBlock::Code {
                    lang: "rust".into(),
                    content: "let x = 1;".into(),
                },
                MessageBlock::Paragraph("Done.".into()),
            ]
        );
    }

    #[test]
    fn session_approvals_deduplicate_detail_and_global_lists() {
        let mut model = ConsoleModel::new(true);
        model.apply(ConsoleCommand::SetApprovals(vec![
            SessionApproval {
                id: "ap-1".into(),
                session_id: Some("sess-1".into()),
                tool: Some("Bash".into()),
                summary: Some("cargo test".into()),
                ..Default::default()
            },
            SessionApproval {
                id: "ap-2".into(),
                session_id: Some("sess-1".into()),
                tool: Some("AskUserQuestion".into()),
                questions: vec![ApprovalQuestion {
                    header: Some("Mode".into()),
                    question: "Proceed?".into(),
                    multi_select: false,
                    options: vec![ApprovalQuestionOption {
                        label: "Yes".into(),
                        description: None,
                    }],
                }],
                ..Default::default()
            },
            SessionApproval {
                id: "ap-other".into(),
                session_id: Some("sess-2".into()),
                tool: Some("Bash".into()),
                ..Default::default()
            },
        ]));
        model.apply(ConsoleCommand::Navigate(ConsoleTarget::Session(
            "sess-1".into(),
        )));

        let detail = resolve_session(&model).expect("session detail exists");
        let resolved = resolve_session_approvals(&model, detail);
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].id, "ap-1");
        assert_eq!(resolved[1].id, "ap-2");
        assert!(resolved[1].is_question());
    }

    #[test]
    fn goal_proposals_partition_into_gates_notices_and_steps() {
        let proposals = vec![
            GoalProposal {
                id: 1,
                kind: ProposalKind::Step,
                title: "Implement session view".into(),
                ..Default::default()
            },
            GoalProposal {
                id: 2,
                kind: ProposalKind::Gate,
                title: "Commit changes in relie".into(),
                ..Default::default()
            },
            GoalProposal {
                id: 3,
                kind: ProposalKind::Done,
                title: "Goal complete".into(),
                ..Default::default()
            },
            GoalProposal {
                id: 4,
                kind: ProposalKind::Review,
                title: "Review chain".into(),
                ..Default::default()
            },
            GoalProposal {
                id: 5,
                kind: ProposalKind::Step,
                title: "Add unit tests".into(),
                ..Default::default()
            },
        ];

        let buckets = partition_proposals(&proposals);
        assert_eq!(buckets.gates.len(), 1);
        assert_eq!(buckets.gates[0].id, 2);
        assert_eq!(buckets.done_and_review.len(), 2);
        assert_eq!(buckets.steps.len(), 2);

        let goal = GoalSummary {
            id: 58,
            title: "Migrate drawer".into(),
            status: GoalStatus::Working,
            ..Default::default()
        };
        let draft = build_batch_draft_from_proposals(58, Some(&goal), &buckets.steps);
        assert_eq!(draft.goal_id, Some(58));
        assert_eq!(draft.active_count(), 2);
        assert_eq!(draft.tasks[0].proposal_id, 1);
        assert_eq!(draft.tasks[1].proposal_id, 5);
    }

    #[test]
    fn batch_summary_computes_waves_percent_and_controls() {
        let batch = BatchRow {
            id: 12,
            goal_id: Some(58),
            title: "Drawer migration".into(),
            repo_root: r"C:\Users\jorge\source\repos\relie".into(),
            base_branch: "main".into(),
            integration_branch: "relie/goal-58-b12".into(),
            status: "completed".into(),
            max_concurrency: 3,
            tasks: vec![
                BatchTaskRow {
                    id: 72,
                    wave: 1,
                    status: "merged".into(),
                    ..Default::default()
                },
                BatchTaskRow {
                    id: 73,
                    wave: 1,
                    status: "done".into(),
                    ..Default::default()
                },
                BatchTaskRow {
                    id: 74,
                    wave: 2,
                    status: "running".into(),
                    ..Default::default()
                },
                BatchTaskRow {
                    id: 75,
                    wave: 2,
                    status: "failed".into(),
                    ..Default::default()
                },
                BatchTaskRow {
                    id: 76,
                    wave: 2,
                    status: "skipped".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let s = summarize_batch(&batch);
        assert_eq!(s.total, 4);
        assert_eq!(s.completed, 2);
        assert_eq!(s.running, 1);
        assert_eq!(s.failed, 1);
        assert_eq!(s.skipped, 1);
        assert_eq!(s.percent, 50);
        assert!(s.can_merge);
        assert!(!s.can_cancel);
        assert!(s.has_issues);
        assert_eq!(s.waves, vec![(1, 2, 2), (2, 0, 2)]);
        assert_eq!(short_repo_name(&batch.repo_root), "relie");
    }

    #[test]
    fn linked_sessions_sort_error_and_running_first() {
        let sessions = vec![
            SessionSummary {
                id: "s-closed".into(),
                status: "closed".into(),
                updated_at: "2026-11-24T12:00:00Z".into(),
                ..Default::default()
            },
            SessionSummary {
                id: "s-idle".into(),
                status: "idle".into(),
                updated_at: "2026-11-24T11:00:00Z".into(),
                ..Default::default()
            },
            SessionSummary {
                id: "s-run".into(),
                status: "running".into(),
                updated_at: "2026-11-24T10:00:00Z".into(),
                ..Default::default()
            },
            SessionSummary {
                id: "s-err".into(),
                status: "error".into(),
                updated_at: "2026-11-24T09:00:00Z".into(),
                ..Default::default()
            },
        ];

        let sorted = sort_linked_sessions(&sessions);
        let ids: Vec<&str> = sorted.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["s-err", "s-run", "s-idle", "s-closed"]);
    }

    #[test]
    fn render_builds_elements_for_session_goal_and_fallback_targets() {
        let (sink, _rx) = ConsoleSink::channel();
        let mut model = ConsoleModel::new(true);

        // Empty hub fallback renders without panicking.
        model.target = ConsoleTarget::Hub(ConsoleTab::Projects);
        let _ = render(&model, &sink);

        // Full Session Console renders turns, live logs, approvals, AskUserQuestion, queue, permissions.
        model.apply(ConsoleCommand::Open(ConsoleTarget::Session(
            "sess-42".into(),
        )));
        model.apply(ConsoleCommand::SetSessionDetail {
            session_id: "sess-42".into(),
            session: Some(SessionSummary {
                id: "sess-42".into(),
                title: "Implement Session Console".into(),
                engine: "claude".into(),
                status: "running".into(),
                project: Some("Engineering".into()),
                goal_id: Some(58),
                model: Some("sonnet".into()),
                ..Default::default()
            }),
            turns: vec![
                SessionTurn {
                    id: 1,
                    role: TurnRole::User,
                    text: "Build the native session console".into(),
                    created_at: "2026-11-24T10:15:00Z".into(),
                },
                SessionTurn {
                    id: 2,
                    role: TurnRole::Agent,
                    text: "## Plan\n- Render turns\n```rust\nlet ok = true;\n```".into(),
                    created_at: "2026-11-24T10:16:00Z".into(),
                },
                SessionTurn {
                    id: 3,
                    role: TurnRole::Error,
                    text: "Permission denied accessing external dir".into(),
                    created_at: "2026-11-24T10:17:00Z".into(),
                },
            ],
        });
        model.apply(ConsoleCommand::AppendSessionLog {
            session_id: "sess-42".into(),
            text: "Running cargo test -p island-gpui".into(),
        });
        model.apply(ConsoleCommand::SetSessionQueue {
            session_id: "sess-42".into(),
            queue: vec!["Follow up with goal inspector".into()],
        });
        model.apply(ConsoleCommand::SetSessionPermissions {
            session_id: "sess-42".into(),
            permissions: sample_permissions(),
        });
        model.apply(ConsoleCommand::SetApprovals(vec![
            SessionApproval {
                id: "ap-tool".into(),
                session_id: Some("sess-42".into()),
                tool: Some("Bash".into()),
                summary: Some("cargo test".into()),
                ..Default::default()
            },
            SessionApproval {
                id: "ap-ask".into(),
                session_id: Some("sess-42".into()),
                tool: Some("AskUserQuestion".into()),
                questions: vec![ApprovalQuestion {
                    header: Some("Target".into()),
                    question: "Which view?".into(),
                    multi_select: false,
                    options: vec![
                        ApprovalQuestionOption {
                            label: "Session".into(),
                            description: Some("Show transcript".into()),
                        },
                        ApprovalQuestionOption {
                            label: "Goal".into(),
                            description: Some("Show proposals".into()),
                        },
                    ],
                }],
                ..Default::default()
            },
        ]));
        if let Some(s) = model.session.as_mut() {
            s.composer = "check status".into();
            s.pending_prompt = Some("starting…".into());
            s.permissions_open = true;
            assert!(detect_permission_hint(s));
        }
        let _ = render(&model, &sink);
        let _ = render_session_panel(&model, &sink);

        // Full Goal Inspector renders status, gates, proposals, batches, linked sessions, parked, events.
        model.apply(ConsoleCommand::Navigate(ConsoleTarget::Goal(58)));
        model.apply(ConsoleCommand::SetGoalDetail {
            goal_id: 58,
            goal: Some(GoalSummary {
                id: 58,
                project: Some("Engineering".into()),
                title: "Migrate and remove drawer".into(),
                status: GoalStatus::Waiting,
                done_when: "Native GPUI Console replaces WebView2 drawer".into(),
                non_goals: "No server schema changes".into(),
                sessions: 2,
                live_sessions: 1,
                depth: 2,
                max_depth: 4,
                gates: 1,
                autopilot: true,
                reopen_count: 1,
                ..Default::default()
            }),
            proposals: vec![
                GoalProposal {
                    id: 101,
                    session: "sess-42".into(),
                    title: "Commit changes in relie".into(),
                    text: "3 files ready to commit".into(),
                    kind: ProposalKind::Gate,
                    ..Default::default()
                },
                GoalProposal {
                    id: 102,
                    session: "sess-42".into(),
                    title: "Wire ConsoleView sidebar".into(),
                    text: "Connect hubs and keyboard shortcuts".into(),
                    kind: ProposalKind::Step,
                    engine: Some(ConsoleEngine::Claude),
                    depth: 2,
                    ..Default::default()
                },
                GoalProposal {
                    id: 103,
                    session: "sess-42".into(),
                    title: "Verify build and tests".into(),
                    text: "Run full desktop test suite".into(),
                    kind: ProposalKind::Step,
                    engine: Some(ConsoleEngine::Agy),
                    depth: 2,
                    ..Default::default()
                },
                GoalProposal {
                    id: 104,
                    session: "sess-42".into(),
                    title: "Ready to close".into(),
                    text: "All criteria met".into(),
                    kind: ProposalKind::Done,
                    ..Default::default()
                },
            ],
            events: vec![GoalEventRow {
                id: 1,
                at: "2026-11-24T10:16:00Z".into(),
                kind: "status".into(),
                session: Some("sess-42".into()),
                data: "waiting -> working".into(),
            }],
            parked: vec![ParkedIdea {
                id: 1,
                project: Some("Engineering".into()),
                goal_id: Some(58),
                session: "sess-42".into(),
                text: "Add keyboard shortcut cheat sheet".into(),
            }],
            sessions: vec![SessionSummary {
                id: "sess-42".into(),
                title: "Implement Session Console".into(),
                engine: "claude".into(),
                status: "running".into(),
                goal_id: Some(58),
                last: Some("Writing GPUI views".into()),
                updated_at: "2026-11-24T10:16:00Z".into(),
                ..Default::default()
            }],
            batches: vec![BatchRow {
                id: 12,
                goal_id: Some(58),
                title: "Drawer migration".into(),
                repo_root: r"C:\Users\jorge\source\repos\relie".into(),
                base_branch: "main".into(),
                integration_branch: "relie/goal-58-b12".into(),
                status: "completed".into(),
                max_concurrency: 3,
                tasks: vec![BatchTaskRow {
                    id: 74,
                    batch_id: 12,
                    wave: 2,
                    title: "Implement Session Console and Goal Inspector".into(),
                    status: "merged".into(),
                    engine: Some("agy".into()),
                    session_id: Some("sess-42".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
        });
        let _ = render(&model, &sink);
        let _ = render_goal_panel(&model, &sink);
    }
}
