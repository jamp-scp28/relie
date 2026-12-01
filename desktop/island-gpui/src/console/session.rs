//! Native GPUI Session Console and Goal Inspector for the Brain Console.
//!
//! Exports:
//! - [`render`]: unified entry point dispatching on [`ConsoleTarget::Session`] vs [`ConsoleTarget::Goal`].
//! - [`render_session_panel`]: scrollable turns + live logs, approval/`AskUserQuestion` cards,
//!   Send/Redirect/Queue/Stop/Close composer, queued follow-ups, and permissions bar.
//! - [`render_goal_panel`]: Goal Inspector with status/scope header, lifecycle controls, commit gates,
//!   proposals (approve / dismiss / promote), parallel batch progress & launch, and parked ideas
//!   (linked sessions live in the left sidebar).

use crate::console::model::{
    ApprovalQuestion, BatchDraft, BatchRow, BatchTaskRow, ConsoleDictation, ConsoleEngine,
    ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTarget, DraftBatchTask, GoalChatDraft,
    GoalDetailState, GoalKind, GoalProposal, GoalStatus, GoalSummary, GoalUiAction,
    ParkedIdea, PermissionMode, ProposalKind, SessionApproval, SessionDetailState,
    SessionPermissions, SessionSummary, SessionTurn, SessionUiAction, TurnRole,
    one_line_title,
};
use crate::selectable::{selectable_styled, selectable_text, LinkClickHandler, SelectableText};
use crate::text_input::{
    clamp_scroll_y, scrollable_text_box, TextBuffer, TextInputRenderStyle, TextKeyAction,
    TextKeyConfig,
};
use gpui::{
    div, img, prelude::*, px, rgb, AnyElement, ClickEvent, FontStyle, FontWeight, HighlightStyle,
    Hsla, MouseButton, ObjectFit, ScrollHandle, SharedString, StrikethroughStyle, StyledText,
    UnderlineStyle,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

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
        ConsoleTarget::Session(id) => model.session.as_ref().filter(|s| s.session_id == *id),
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
        ConsoleTarget::Goal(id) => model.goal.as_ref().filter(|g| g.goal_id == *id),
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

/// What a key press did to the session composer (see [`apply_composer_key`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerKey {
    /// Not a composer key: let the shell handle it (Esc, Ctrl+digits, Ctrl+Tab...).
    Ignored,
    /// The draft, cursor, or selection changed.
    Edited,
    /// Plain Enter: send (or redirect when the agent is running).
    Submit,
    /// Ctrl+C with selected text.
    Copy(String),
    /// Ctrl+X with selected text (already removed from buffer).
    Cut(String),
    /// Ctrl+V: caller handles image/text paste at cursor.
    Paste,
}

/// Applies one key press to the composer draft `buf` via the shared [`TextBuffer`] editor.
pub fn apply_composer_key(
    buf: &mut TextBuffer,
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> ComposerKey {
    match buf.handle_key(key, key_char, ctrl, alt, shift, TextKeyConfig::chat()) {
        TextKeyAction::Ignored => ComposerKey::Ignored,
        TextKeyAction::Edited => ComposerKey::Edited,
        TextKeyAction::Submit => ComposerKey::Submit,
        TextKeyAction::Copy(s) => ComposerKey::Copy(s),
        TextKeyAction::Cut(s) => ComposerKey::Cut(s),
        TextKeyAction::Paste => ComposerKey::Paste,
    }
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
    OrderedItem { marker: String, text: String },
    Quote(String),
    Rule,
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
    Code { lang: String, content: String },
    Paragraph(String),
}

fn parse_table_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let cells: Vec<String> = inner.split('|').map(|c| c.trim().to_string()).collect();
    if cells.len() >= 2 {
        Some(cells)
    } else {
        None
    }
}

fn is_table_separator(line: &str) -> bool {
    let Some(cells) = parse_table_row(line) else {
        return false;
    };
    !cells.is_empty()
        && cells.iter().all(|c| {
            let s = c.trim();
            !s.is_empty()
                && s.chars().all(|ch| ch == '-' || ch == ':')
                && s.chars().filter(|&ch| ch == '-').count() >= 2
        })
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let s = trimmed.trim();
    if s.len() < 3 {
        return false;
    }
    let first = s.chars().next().unwrap_or(' ');
    matches!(first, '-' | '*' | '_')
        && s.chars().all(|c| c == first || c == ' ')
        && s.chars().filter(|&c| c == first).count() >= 3
}

fn parse_ordered_item(trimmed: &str) -> Option<(String, String)> {
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let rest = &trimmed[digits_len..];
    let after_punct = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))?;
    Some((
        trimmed[..digits_len].to_string(),
        after_punct.trim().to_string(),
    ))
}

/// Parses raw markdown-like agent output into clean visual blocks for native GPUI rendering.
pub fn parse_message_blocks(text: &str) -> Vec<MessageBlock> {
    let mut blocks = Vec::new();
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_lines: Vec<&str> = Vec::new();
    let mut para_lines: Vec<&str> = Vec::new();
    let mut quote_lines: Vec<String> = Vec::new();

    let flush_para = |para_lines: &mut Vec<&str>, blocks: &mut Vec<MessageBlock>| {
        if !para_lines.is_empty() {
            blocks.push(MessageBlock::Paragraph(para_lines.join("\n")));
            para_lines.clear();
        }
    };
    let flush_quote = |quote_lines: &mut Vec<String>, blocks: &mut Vec<MessageBlock>| {
        if !quote_lines.is_empty() {
            blocks.push(MessageBlock::Quote(quote_lines.join("\n")));
            quote_lines.clear();
        }
    };

    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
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
                flush_quote(&mut quote_lines, &mut blocks);
                code_lang = rest.trim().to_string();
                in_code = true;
            }
            i += 1;
            continue;
        }
        if in_code {
            code_lines.push(line);
            i += 1;
            continue;
        }
        if trimmed.is_empty() {
            flush_para(&mut para_lines, &mut blocks);
            flush_quote(&mut quote_lines, &mut blocks);
            i += 1;
            continue;
        }
        if let Some(q) = trimmed.strip_prefix("> ").or_else(|| (trimmed == ">").then_some("")) {
            flush_para(&mut para_lines, &mut blocks);
            quote_lines.push(q.to_string());
            i += 1;
            continue;
        }
        flush_quote(&mut quote_lines, &mut blocks);

        // GitHub-flavored markdown table: header row + separator row + 0..N body rows.
        if i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            if let Some(headers) = parse_table_row(trimmed) {
                flush_para(&mut para_lines, &mut blocks);
                i += 2;
                let mut rows = Vec::new();
                while i < lines.len() {
                    let row_trimmed = lines[i].trim();
                    if row_trimmed.is_empty() {
                        break;
                    }
                    let Some(mut row) = parse_table_row(row_trimmed) else {
                        break;
                    };
                    row.resize(headers.len(), String::new());
                    row.truncate(headers.len());
                    rows.push(row);
                    i += 1;
                }
                blocks.push(MessageBlock::Table { headers, rows });
                continue;
            }
        }

        if is_horizontal_rule(trimmed) {
            flush_para(&mut para_lines, &mut blocks);
            blocks.push(MessageBlock::Rule);
            i += 1;
            continue;
        }
        if trimmed.starts_with('#') {
            let heading = trimmed.trim_start_matches('#').trim();
            if !heading.is_empty() {
                flush_para(&mut para_lines, &mut blocks);
                blocks.push(MessageBlock::Heading(heading.to_string()));
                i += 1;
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
            i += 1;
            continue;
        }
        if let Some((marker, item)) = parse_ordered_item(trimmed) {
            flush_para(&mut para_lines, &mut blocks);
            blocks.push(MessageBlock::OrderedItem { marker, text: item });
            i += 1;
            continue;
        }
        para_lines.push(line);
        i += 1;
    }

    if in_code {
        blocks.push(MessageBlock::Code {
            lang: code_lang,
            content: code_lines.join("\n"),
        });
    } else {
        flush_para(&mut para_lines, &mut blocks);
        flush_quote(&mut quote_lines, &mut blocks);
    }

    blocks
}

/// Parses inline markdown (`**bold**`, `*italic*`, `` `code` ``, `~~strike~~`, `[label](url)`,
/// and bare `http(s)://` / `file://` URLs) into plain display text, non-overlapping sorted GPUI
/// [`HighlightStyle`] byte ranges, and clickable `(byte_range, url)` link spans.
pub fn parse_inline_markdown(
    text: &str,
) -> (
    String,
    Vec<(Range<usize>, HighlightStyle)>,
    Vec<(Range<usize>, String)>,
) {
    let mut out = String::with_capacity(text.len());
    let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    let link_highlight = || HighlightStyle {
        color: Some(rgb(ACCENT_SKY).into()),
        underline: Some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(rgb(ACCENT_SKY).into()),
            wavy: false,
        }),
        ..Default::default()
    };

    while i < text.len() {
        // Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(rel_end) = text[i + 1..].find('`') {
                let code = &text[i + 1..i + 1 + rel_end];
                if !code.is_empty() && !code.contains('\n') {
                    let start = out.len();
                    out.push_str(code);
                    let end = out.len();
                    runs.push((
                        start..end,
                        HighlightStyle {
                            color: Some(rgb(0x93C5FD).into()),
                            background_color: Some(alpha(0xFFFFFF, 0.08)),
                            ..Default::default()
                        },
                    ));
                    i += 1 + rel_end + 1;
                    continue;
                }
            }
        }

        // Markdown link: [label](url)
        if bytes[i] == b'[' {
            if let Some(close_bracket) = text[i + 1..].find(']') {
                let label_end = i + 1 + close_bracket;
                if text[label_end + 1..].starts_with('(') {
                    if let Some(close_paren) = text[label_end + 2..].find(')') {
                        let label = &text[i + 1..label_end];
                        let url = &text[label_end + 2..label_end + 2 + close_paren];
                        if !label.is_empty() && !label.contains('\n') && !url.contains('\n') {
                            let (inner, _, _) = parse_inline_markdown(label);
                            let start = out.len();
                            out.push_str(&inner);
                            let end = out.len();
                            if start < end {
                                runs.push((start..end, link_highlight()));
                                let trimmed_url = url.trim();
                                if !trimmed_url.is_empty() {
                                    links.push((start..end, trimmed_url.to_string()));
                                }
                            }
                            i = label_end + 2 + close_paren + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // Bare URL: https://..., http://..., file://...
        let bare_scheme_len = if text[i..].starts_with("https://") {
            Some(8)
        } else if text[i..].starts_with("http://") || text[i..].starts_with("file://") {
            Some(7)
        } else {
            None
        };
        if let Some(scheme_len) = bare_scheme_len {
            let rest = &text[i..];
            let raw_end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ']'))
                .unwrap_or(rest.len());
            let mut url_slice = &rest[..raw_end];
            while let Some(last) = url_slice.chars().last() {
                let trim_punct = matches!(last, '.' | ',' | ';' | ':' | '!' | '?');
                let trim_unbalanced_paren = last == ')'
                    && url_slice.matches(')').count() > url_slice.matches('(').count();
                if trim_punct || trim_unbalanced_paren {
                    url_slice = &url_slice[..url_slice.len() - last.len_utf8()];
                } else {
                    break;
                }
            }
            if url_slice.len() > scheme_len {
                let start = out.len();
                out.push_str(url_slice);
                let end = out.len();
                runs.push((start..end, link_highlight()));
                links.push((start..end, url_slice.to_string()));
                i += url_slice.len();
                continue;
            }
        }

        // Bold + italic: ***...***
        if text[i..].starts_with("***") {
            if let Some(rel_end) = text[i + 3..].find("***") {
                let inner = &text[i + 3..i + 3 + rel_end];
                if !inner.is_empty() {
                    let start = out.len();
                    out.push_str(inner);
                    let end = out.len();
                    runs.push((
                        start..end,
                        HighlightStyle {
                            color: Some(rgb(TEXT_PRIMARY).into()),
                            font_weight: Some(FontWeight::BOLD),
                            font_style: Some(FontStyle::Italic),
                            ..Default::default()
                        },
                    ));
                    i += 3 + rel_end + 3;
                    continue;
                }
            }
        }

        // Bold: **...** or __...__
        if text[i..].starts_with("**") || text[i..].starts_with("__") {
            let delim = &text[i..i + 2];
            if let Some(rel_end) = text[i + 2..].find(delim) {
                let inner = &text[i + 2..i + 2 + rel_end];
                if !inner.is_empty() {
                    let (plain_inner, inner_runs, inner_links) = parse_inline_markdown(inner);
                    let start = out.len();
                    out.push_str(&plain_inner);
                    let end = out.len();
                    for (r, url) in inner_links {
                        links.push((start + r.start..start + r.end, url));
                    }
                    if inner_runs.is_empty() {
                        runs.push((
                            start..end,
                            HighlightStyle {
                                color: Some(rgb(TEXT_PRIMARY).into()),
                                font_weight: Some(FontWeight::BOLD),
                                ..Default::default()
                            },
                        ));
                    } else {
                        let mut cursor = start;
                        for (r, mut st) in inner_runs {
                            let rs = start + r.start;
                            let re = start + r.end;
                            if cursor < rs {
                                runs.push((
                                    cursor..rs,
                                    HighlightStyle {
                                        color: Some(rgb(TEXT_PRIMARY).into()),
                                        font_weight: Some(FontWeight::BOLD),
                                        ..Default::default()
                                    },
                                ));
                            }
                            st.font_weight = Some(FontWeight::BOLD);
                            runs.push((rs..re, st));
                            cursor = re;
                        }
                        if cursor < end {
                            runs.push((
                                cursor..end,
                                HighlightStyle {
                                    color: Some(rgb(TEXT_PRIMARY).into()),
                                    font_weight: Some(FontWeight::BOLD),
                                    ..Default::default()
                                },
                            ));
                        }
                    }
                    i += 2 + rel_end + 2;
                    continue;
                }
            }
        }

        // Strikethrough: ~~...~~
        if text[i..].starts_with("~~") {
            if let Some(rel_end) = text[i + 2..].find("~~") {
                let inner = &text[i + 2..i + 2 + rel_end];
                if !inner.is_empty() {
                    let start = out.len();
                    out.push_str(inner);
                    let end = out.len();
                    runs.push((
                        start..end,
                        HighlightStyle {
                            color: Some(rgb(TEXT_MUTED).into()),
                            strikethrough: Some(StrikethroughStyle {
                                thickness: px(1.0),
                                color: Some(rgb(TEXT_MUTED).into()),
                            }),
                            ..Default::default()
                        },
                    ));
                    i += 2 + rel_end + 2;
                    continue;
                }
            }
        }

        // Italic: *...* (single asterisk, not followed by whitespace)
        if bytes[i] == b'*'
            && !text[i..].starts_with("**")
            && text[i + 1..].chars().next().is_some_and(|c| !c.is_whitespace())
        {
            if let Some(rel_end) = text[i + 1..].find('*') {
                let inner = &text[i + 1..i + 1 + rel_end];
                if !inner.is_empty()
                    && !inner.contains('\n')
                    && inner.chars().last().is_some_and(|c| !c.is_whitespace())
                {
                    let start = out.len();
                    out.push_str(inner);
                    let end = out.len();
                    runs.push((
                        start..end,
                        HighlightStyle {
                            font_style: Some(FontStyle::Italic),
                            ..Default::default()
                        },
                    ));
                    i += 1 + rel_end + 1;
                    continue;
                }
            }
        }

        // Literal character
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, runs, links)
}

fn render_inline_text(text: &str, on_link: Option<&LinkClickHandler>) -> SelectableText {
    let (plain, runs, links) = parse_inline_markdown(text);
    let mut el = if runs.is_empty() {
        selectable_text(plain)
    } else {
        let styled = StyledText::new(plain.clone()).with_highlights(runs);
        selectable_styled(plain, styled)
    };
    if !links.is_empty() {
        el = el.with_links(links);
        if let Some(handler) = on_link {
            let h = Rc::clone(handler);
            el = el.on_link_click(move |url, window, cx| h(url, window, cx));
        }
    }
    el
}

/// Partitioned proposals for the Goal Inspector.
#[derive(Debug, Clone, Default)]
pub struct GoalProposalBuckets<'a> {
    pub gates: Vec<&'a GoalProposal>,
    pub done_and_review: Vec<&'a GoalProposal>,
    pub steps: Vec<&'a GoalProposal>,
}

/// Splits goal proposals into commit/release gates, completion/review notices, and step proposals.
/// Deduplicates identical gate entries (keeping the first/newest occurrence).
pub fn partition_proposals(proposals: &[GoalProposal]) -> GoalProposalBuckets<'_> {
    let mut buckets = GoalProposalBuckets::default();
    let mut seen_gates = std::collections::BTreeSet::new();
    for p in proposals {
        match p.kind {
            ProposalKind::Gate => {
                let key = if !p.text.trim().is_empty() {
                    p.text.trim()
                } else {
                    p.title.trim()
                };
                if key.is_empty() || seen_gates.insert(key) {
                    buckets.gates.push(p);
                }
            }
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
    pub can_resolve: bool,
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
    let can_resolve = failed > 0
        && running == 0
        && !batch.status.eq_ignore_ascii_case("running")
        && !batch.status.eq_ignore_ascii_case("merged")
        && !batch.status.eq_ignore_ascii_case("cancelled");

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
        can_resolve,
        has_issues: failed > 0,
        waves: wave_map
            .into_iter()
            .map(|(w, (done, active))| (w, done, active))
            .collect(),
    }
}

/// Parses a leading `[Wave N]` or `[WN]` tag (case-insensitive) and returns `(Some(wave), rest)`.
/// Matches `server/src/app/goals.rs::is_wave_step` and `ui/lib/priorities.ts::parseStepCategory`.
pub fn parse_wave_tag(raw: &str) -> (Option<u32>, &str) {
    let trimmed = raw.trim();
    if let Some(after_open) = trimmed.strip_prefix('[') {
        if let Some(close_idx) = after_open.find(']') {
            let tag = after_open[..close_idx].trim();
            let rest_raw = &after_open[close_idx + 1..];
            let lower = tag.to_ascii_lowercase();
            let num_str = lower
                .strip_prefix("wave")
                .map(str::trim)
                .or_else(|| lower.strip_prefix('w').map(str::trim));
            if let Some(digits) = num_str.filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())) {
                if let Ok(n) = digits.parse::<u32>() {
                    let clean = rest_raw.trim_start().trim_start_matches([':', '-']).trim();
                    let body = if clean.is_empty() { trimmed } else { clean };
                    return (Some(n.max(1)), body);
                }
            }
        }
    }
    (None, trimmed)
}

/// Splits a step's text into a one-line headline and the remaining detail.
///
/// Drops `[Wave N]` and `[Immediate]`/`[Next]`/`[Verify]`-style tags and list bullets, then takes
/// the first line, cut at its first sentence when long. A proposal's `title` is its *session's*
/// title (`server/src/infra/db/proposals.rs::list_proposals`), so it can't tell steps apart.
pub fn step_summary(raw: &str) -> (String, String) {
    const MAX: usize = 140;
    let s = strip_step_tags(raw).1;
    let (first, rest) = s.split_once('\n').unwrap_or((s, ""));
    let first = first.trim();
    let (head, tail) = if first.chars().count() > MAX {
        match first.find(". ").filter(|&i| first[..i].chars().count() < MAX) {
            Some(i) => (&first[..=i], &first[i + 2..]),
            None => (first, ""),
        }
    } else {
        (first, "")
    };
    let detail = format!("{tail} {rest}").split_whitespace().collect::<Vec<_>>().join(" ");
    (truncate_chars(head, MAX), detail)
}

/// Strips leading bullets and `[Wave N]` / `[Immediate]`-style tags in any order, returning the wave.
pub fn strip_step_tags(raw: &str) -> (Option<u32>, &str) {
    let mut wave = None;
    let mut s = raw.trim();
    for _ in 0..4 {
        let t = s.trim_start_matches(['-', '*', '•']).trim_start();
        let (w, t) = parse_wave_tag(t);
        wave = wave.or(w);
        let t = match t.strip_prefix('[').and_then(|r| r.find(']').map(|i| (&r[..i], &r[i + 1..]))) {
            Some((tag, rest))
                if !tag.is_empty() && tag.len() <= 16 && tag.chars().all(|c| c.is_alphanumeric() || c == ' ') =>
            {
                rest.trim_start()
            }
            _ => t,
        };
        if t.len() == s.len() {
            break;
        }
        s = t;
    }
    (wave, s.trim())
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
            let raw_prompt = if !p.text.trim().is_empty() {
                p.text.as_str()
            } else {
                p.title.as_str()
            };
            let (wave_from_text, clean_prompt) = strip_step_tags(raw_prompt);
            let wave = wave_from_text.or(parse_wave_tag(p.title.as_str()).0).unwrap_or(1);
            let prompt = clean_prompt.to_string();
            // `p.title` is the source session's title, identical for every step of one chat.
            let headline = step_summary(&prompt).0;
            let title = if headline.is_empty() { one_line_title(&p.title) } else { headline };
            DraftBatchTask {
                proposal_id: p.id,
                title,
                prompt,
                extra_context: String::new(),
                wave,
                engine: p.engine.unwrap_or(ConsoleEngine::Claude),
                model: String::new(),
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

/// Optional GPUI focus handles, focus state, scroll handle, and link handler for the Session & Goal panels.
#[derive(Clone, Default)]
pub struct ComposerFocus<'a> {
    pub composer: Option<(&'a gpui::FocusHandle, bool)>,
    pub goal_chat: Option<(&'a gpui::FocusHandle, bool)>,
    pub session_scroll: Option<&'a ScrollHandle>,
    pub on_link_click: Option<LinkClickHandler>,
}

/// Unified GPUI entry point rendering either the Session Console or the Goal Inspector
/// based on `model.target`.
pub fn render(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    render_with_focus(model, sink, ComposerFocus::default())
}

/// Renders the Session Console or Goal Inspector with clickable GPUI focus handles on the
/// prompt boxes.
pub fn render_with_focus(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    focus: ComposerFocus<'_>,
) -> AnyElement {
    match &model.target {
        ConsoleTarget::Session(_) => render_session_panel_with_focus(
            model,
            sink,
            focus.composer,
            focus.session_scroll,
            focus.on_link_click.as_ref(),
        ),
        ConsoleTarget::Goal(_) => render_goal_panel_with_focus(model, sink, focus.goal_chat),
        _ => {
            if model.session.is_some() {
                render_session_panel_with_focus(
                    model,
                    sink,
                    focus.composer,
                    focus.session_scroll,
                    focus.on_link_click.as_ref(),
                )
            } else if model.goal.is_some() {
                render_goal_panel_with_focus(model, sink, focus.goal_chat)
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
    render_session_panel_with_focus(model, sink, None, None, None)
}

fn render_session_panel_with_focus(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    composer_focus: Option<(&gpui::FocusHandle, bool)>,
    session_scroll: Option<&ScrollHandle>,
    on_link: Option<&LinkClickHandler>,
) -> AnyElement {
    let Some(detail) = resolve_session(model) else {
        return render_empty_state(
            "Session Unavailable",
            "Select an active or archived session to view its transcript and send orders.",
        );
    };

    let summary = resolve_session_summary(model, detail);
    let running = summary.is_some_and(SessionSummary::is_running);
    let live_running = running || detail.pending_prompt.is_some();
    let closed = summary.is_some_and(SessionSummary::is_closed);
    let approvals = resolve_session_approvals(model, detail);

    div()
        .id("session-console-root")
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .text_color(rgb(TEXT_BODY))
        // Quick chat (compact) keeps only the transcript and composer; the host draws a slim title.
        .when(!model.compact, |d| {
            d.child(render_session_header(
                model, detail, summary, running, closed, sink,
            ))
            .child(render_permissions_bar(detail, summary, running, sink))
        })
        .child(render_session_stream(
            detail,
            live_running,
            &approvals,
            session_scroll,
            on_link,
            sink,
        ))
        .child(render_session_composer(
            detail,
            running,
            closed,
            model.dictation,
            composer_focus,
            sink,
        ))
        .into_any_element()
}

/// Renders the native GPUI Goal Inspector: status/scope header, lifecycle controls, commit gates,
/// proposals (approve / dismiss / promote), parallel batch progress, and parked ideas.
/// Linked sessions are shown in the goal-scoped left sidebar instead of duplicated here.
pub fn render_goal_panel(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    render_goal_panel_with_focus(model, sink, None)
}

fn render_goal_panel_with_focus(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    goal_chat_focus: Option<(&gpui::FocusHandle, bool)>,
) -> AnyElement {
    let Some(detail) = resolve_goal(model) else {
        return render_empty_state(
            "Goal Unavailable",
            "Select a goal from Relie Ops or a linked session to inspect proposals, gates, and batches.",
        );
    };

    let summary = resolve_goal_summary(model, detail);
    if summary.is_none() && !detail.loading {
        return render_empty_state(
            "Goal Unavailable",
            "This goal or group was closed or removed. Select another item from the sidebar.",
        );
    }
    let buckets = partition_proposals(&detail.proposals);

    div()
        .id("goal-inspector-root")
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .text_color(rgb(TEXT_BODY))
        .when(!model.compact, |d| d.child(render_goal_header(model, detail, summary, sink)))
        .child(
            div()
                .id("goal-inspector-scroll")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .p(px(if model.compact { 10.0 } else { 16.0 }))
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
                .when_some(detail.new_chat.as_ref(), |d, draft| {
                    d.child(render_goal_chat_form(
                        model,
                        detail.goal_id,
                        draft,
                        detail.open_model_dropdown == Some(0),
                        goal_chat_focus,
                        sink,
                    ))
                })
                // Quick chat: just the new-chat form; the inspector sections live in the full view.
                .when(model.compact && detail.new_chat.is_none() && !detail.loading, |d| {
                    d.child(render_inline_notice(
                        "No chat open. Press Ctrl+D to dictate a new one, or expand for the full goal view.",
                        ACCENT_SKY,
                    ))
                })
                .when(!model.compact && !buckets.gates.is_empty(), |d| {
                    d.child(render_gates_section(&buckets.gates, sink))
                })
                .when(!model.compact && !buckets.done_and_review.is_empty(), |d| {
                    d.child(render_done_review_section(
                        detail.goal_id,
                        &buckets.done_and_review,
                        sink,
                    ))
                })
                .when(!model.compact, |d| {
                    d.child(render_proposals_section(
                        model,
                        detail,
                        summary,
                        &buckets.steps,
                        sink,
                    ))
                })
                .when(!model.compact && !detail.batches.is_empty(), |d| {
                    d.child(render_batches_section(
                        &detail.batches,
                        &detail.sessions,
                        &detail.selected_findings,
                        sink,
                    ))
                })
                .when(!model.compact && !detail.parked.is_empty(), |d| {
                    d.child(render_parked_section(&detail.parked, sink))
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
    let engine = summary.map(|s| s.engine.as_str()).unwrap_or("claude");
    let model_name = summary.and_then(|s| s.model.as_deref());
    let project = summary.and_then(|s| s.project.as_deref());
    let goal_id = summary.and_then(|s| s.goal_id);
    let is_claude = engine.eq_ignore_ascii_case("claude");
    let can_compact = is_claude && !running && !closed && !detail.turns.is_empty();
    // The Console bar above already shows the title, Back (within Work) and Refresh, so this row
    // only carries status chips and lifecycle actions. Back stays here only for hops from a hub,
    // which the Console bar doesn't offer.
    let hub_back = hub_return_target(model);

    let sid = detail.session_id.clone();

    div()
        .flex_none()
        .px(px(16.0))
        .py(px(8.0))
        .bg(alpha(BG_SURFACE, 0.92))
        .border_b_1()
        .border_color(alpha(0xFFFFFF, 0.10))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .when_some(hub_back, |d, prev| {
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
                        .font_family(mono_font())
                        .text_size(px(10.0))
                        .text_color(rgb(TEXT_FAINT))
                        .child(detail.session_id.clone()),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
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
        )
}

/// Back target the session/goal panels draw themselves: only a hop back to a hub. Back within
/// sessions & goals lives in the Console bar, so drawing it here too would duplicate it.
fn hub_return_target(model: &ConsoleModel) -> Option<ConsoleTarget> {
    model
        .return_target
        .clone()
        .filter(|t| matches!(t, ConsoleTarget::Hub(_) | ConsoleTarget::Setup))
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
    session_scroll: Option<&ScrollHandle>,
    on_link: Option<&LinkClickHandler>,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    let show_logs = running
        || !detail.activity_bullets.is_empty()
        || !detail.files_changed.is_empty()
        || !detail.logs.is_empty();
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
        .when_some(session_scroll, |d, handle| d.track_scroll(handle))
        .child(
            div()
                .w_full()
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
                .children({
                    const INITIAL_VISIBLE_TURNS: usize = 30;
                    let total = detail.turns.len();
                    let hidden = if detail.show_all_turns {
                        0
                    } else {
                        total.saturating_sub(INITIAL_VISIBLE_TURNS)
                    };
                    let mut items: Vec<gpui::AnyElement> = Vec::new();
                    if hidden > 0 {
                        let s = sink.clone();
                        items.push(
                            div()
                                .id("session-show-earlier-turns")
                                .flex_shrink_0()
                                .w_full()
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .bg(alpha(BG_ELEVATED, 0.72))
                                .border_1()
                                .border_color(alpha(ACCENT_SKY, 0.25))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|d| d.bg(alpha(ACCENT_SKY, 0.14)))
                                .text_size(px(11.0))
                                .font_family(mono_font())
                                .text_color(rgb(ACCENT_SKY))
                                .child(format!("Show {hidden} earlier turns"))
                                .on_click(move |_: &ClickEvent, _w, _cx| {
                                    s.emit(ConsoleEvent::SessionUi(SessionUiAction::ShowAllTurns));
                                })
                                .into_any_element(),
                        );
                    }
                    items.extend(
                        detail.turns[hidden..]
                            .iter()
                            .enumerate()
                            .map(|(i, turn)| {
                                render_turn_card(hidden + i, turn, on_link).into_any_element()
                            }),
                    );
                    items
                })
                .when_some(detail.pending_prompt.as_ref(), |d, pending| {
                    d.child(render_pending_prompt_card(pending))
                })
                .when(show_logs, |d| d.child(render_live_logs_box(detail, running, sink)))
                .children(
                    approvals
                        .iter()
                        .enumerate()
                        .map(|(idx, a)| render_approval_card(idx, a, sink)),
                ),
        )
}

fn render_turn_card(
    idx: usize,
    turn: &SessionTurn,
    on_link: Option<&LinkClickHandler>,
) -> gpui::Stateful<gpui::Div> {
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
                        .child(selectable_text(body)),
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
                    .child(selectable_text(turn.text.clone())),
            ),
        TurnRole::Agent => {
            let blocks = cached_message_blocks(&turn.text);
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
                .children(blocks.iter().enumerate().map(|(block_idx, block)| {
                    render_message_block(block, idx, block_idx, on_link)
                }))
        }
    }
}

fn mermaid_block_key(turn_idx: usize, block_idx: usize, content: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    turn_idx.hash(&mut hasher);
    block_idx.hash(&mut hasher);
    content.hash(&mut hasher);
    hasher.finish()
}

thread_local! {
    /// Set of Mermaid block keys currently toggled to "Source" view (default is Diagram).
    static MERMAID_SOURCE_BLOCKS: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

fn is_mermaid_source_mode(key: u64) -> bool {
    MERMAID_SOURCE_BLOCKS.with(|set| set.borrow().contains(&key))
}

fn set_mermaid_source_mode(key: u64, show_source: bool) {
    MERMAID_SOURCE_BLOCKS.with(|set| {
        let mut set = set.borrow_mut();
        if show_source {
            if set.len() > 256 {
                set.clear();
            }
            set.insert(key);
        } else {
            set.remove(&key);
        }
    });
}

fn render_mermaid_block(turn_idx: usize, block_idx: usize, content: &str) -> gpui::Div {
    let key = mermaid_block_key(turn_idx, block_idx, content);
    let show_source = is_mermaid_source_mode(key);

    let toggle_btn = |id_prefix: &'static str, label: &'static str, active: bool, target_source: bool| {
        div()
            .id((id_prefix, key as usize))
            .px(px(7.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .font_family(mono_font())
            .text_size(px(9.5))
            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
            .bg(if active {
                alpha(ACCENT_SKY, 0.20)
            } else {
                alpha(0xFFFFFF, 0.0)
            })
            .text_color(rgb(if active { ACCENT_SKY } else { TEXT_FAINT }))
            .hover(move |s| {
                if active {
                    s
                } else {
                    s.bg(alpha(0xFFFFFF, 0.06)).text_color(rgb(TEXT_BODY))
                }
            })
            .on_click(move |_: &ClickEvent, window, cx| {
                set_mermaid_source_mode(key, target_source);
                cx.stop_propagation();
                window.refresh();
            })
            .child(label)
    };

    let header = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(9.5))
                .text_color(rgb(TEXT_FAINT))
                .child("mermaid"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(6.0))
                .bg(alpha(0xFFFFFF, 0.04))
                .border_1()
                .border_color(alpha(0xFFFFFF, 0.08))
                .child(toggle_btn("mermaid-diagram", "Diagram", !show_source, false))
                .child(toggle_btn("mermaid-source", "Source", show_source, true)),
        );

    let body = if show_source {
        div()
            .font_family(mono_font())
            .text_size(px(11.0))
            .line_height(px(16.0))
            .text_color(rgb(0xCBD5E1))
            .child(selectable_text(content.to_string()))
    } else {
        match crate::console::mermaid::render_mermaid_image(content) {
            Ok(image) => div()
                .w_full()
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(rgb(0xF8FAFC))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    img(image)
                        .max_w_full()
                        .max_h(px(420.0))
                        .object_fit(ObjectFit::Contain),
                ),
            Err(err) => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(alpha(ACCENT_AMBER, 0.12))
                        .border_1()
                        .border_color(alpha(ACCENT_AMBER, 0.35))
                        .font_family(mono_font())
                        .text_size(px(10.0))
                        .text_color(rgb(ACCENT_AMBER))
                        .child(format!("Mermaid diagram error: {err}")),
                )
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(rgb(0xCBD5E1))
                        .child(selectable_text(content.to_string())),
                ),
        }
    };

    div()
        .w_full()
        .p(px(9.0))
        .rounded(px(8.0))
        .bg(alpha(BG_WELL, 0.88))
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.08))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(header)
        .child(body)
}

fn cached_message_blocks(text: &str) -> Arc<Vec<MessageBlock>> {
    const MAX_CACHED_TURNS: usize = 256;
    thread_local! {
        static CACHE: RefCell<HashMap<(u64, usize), Arc<Vec<MessageBlock>>>> =
            RefCell::new(HashMap::with_capacity(64));
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    let key = (hasher.finish(), text.len());
    CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        if let Some(hit) = map.get(&key) {
            return Arc::clone(hit);
        }
        let parsed = Arc::new(parse_message_blocks(text));
        if map.len() >= MAX_CACHED_TURNS {
            map.clear();
        }
        map.insert(key, Arc::clone(&parsed));
        parsed
    })
}

fn render_message_block(
    block: &MessageBlock,
    turn_idx: usize,
    block_idx: usize,
    on_link: Option<&LinkClickHandler>,
) -> gpui::Div {
    match block {
        MessageBlock::Heading(h) => div()
            .pt(px(4.0))
            .text_size(px(13.5))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(TEXT_PRIMARY))
            .child(render_inline_text(h, on_link)),
        MessageBlock::Bullet(item) => div()
            .pl(px(8.0))
            .flex()
            .items_start()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .line_height(px(18.0))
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
                    .child(render_inline_text(item, on_link)),
            ),
        MessageBlock::OrderedItem { marker, text } => div()
            .pl(px(6.0))
            .flex()
            .items_start()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .line_height(px(18.0))
                    .text_color(rgb(ACCENT_SKY))
                    .child(format!("{marker}.")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(rgb(TEXT_BODY))
                    .child(render_inline_text(text, on_link)),
            ),
        MessageBlock::Quote(q) => div()
            .pl(px(10.0))
            .py(px(2.0))
            .border_l_2()
            .border_color(alpha(ACCENT_SKY, 0.45))
            .text_size(px(12.0))
            .line_height(px(18.0))
            .text_color(rgb(TEXT_MUTED))
            .child(render_inline_text(q, on_link)),
        MessageBlock::Rule => div()
            .w_full()
            .h(px(1.0))
            .my(px(4.0))
            .bg(alpha(0xFFFFFF, 0.10)),
        MessageBlock::Table { headers, rows } => div()
            .w_full()
            .rounded(px(8.0))
            .border_1()
            .border_color(alpha(0xFFFFFF, 0.10))
            .bg(alpha(BG_WELL, 0.55))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .bg(alpha(0xFFFFFF, 0.05))
                    .border_b_1()
                    .border_color(alpha(0xFFFFFF, 0.10))
                    .flex()
                    .items_start()
                    .children(headers.iter().map(|h| {
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(8.0))
                            .py(px(6.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(16.0))
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(render_inline_text(h, on_link))
                    })),
            )
            .children(rows.iter().enumerate().map(|(r_idx, row)| {
                div()
                    .w_full()
                    .when(r_idx > 0, |d| {
                        d.border_t_1().border_color(alpha(0xFFFFFF, 0.06))
                    })
                    .flex()
                    .items_start()
                    .children(row.iter().map(|cell| {
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .text_size(px(11.5))
                            .line_height(px(16.0))
                            .text_color(rgb(TEXT_BODY))
                            .child(render_inline_text(cell, on_link))
                    }))
            })),
        MessageBlock::Code { lang, content } if lang.trim().eq_ignore_ascii_case("mermaid") => {
            render_mermaid_block(turn_idx, block_idx, content)
        }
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
                        .child(lang.clone()),
                )
            })
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(rgb(0xCBD5E1))
                    .child(selectable_text(content.clone())),
            ),
        MessageBlock::Paragraph(p) => div()
            .text_size(px(12.0))
            .line_height(px(18.0))
            .text_color(rgb(TEXT_BODY))
            .child(render_inline_text(p, on_link)),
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
                .child(selectable_text(preview)),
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

/// Fallback 3-bullet summary derived client-side from raw log lines when the server
/// hasn't sent a structured `session_activity` snapshot yet.
pub fn fallback_activity_bullets(logs: &[String]) -> Vec<String> {
    if logs.is_empty() {
        return Vec::new();
    }
    let mut edited = Vec::new();
    let mut reads = 0usize;
    let mut commands = Vec::new();
    let mut latest = None;

    for raw in logs {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("ACP ") {
            continue;
        }
        latest = Some(line.to_string());
        if let Some(rest) = line.strip_prefix("✎ Edit ").or_else(|| line.strip_prefix("✎ Write ")) {
            let file = rest.split(" (").next().unwrap_or(rest).trim().to_string();
            if !file.is_empty() && !edited.contains(&file) {
                edited.push(file);
            }
        } else if line.starts_with("📄 Read ") {
            reads += 1;
        } else if let Some(rest) = line.strip_prefix("⚡ Run ") {
            commands.push(rest.to_string());
        }
    }

    let mut out = Vec::new();
    if let Some(last) = latest {
        out.push(format!("Latest: {last}"));
    }
    if !edited.is_empty() {
        let preview = if edited.len() <= 3 {
            edited.join(", ")
        } else {
            format!("{}, {}, {} (+{} more)", edited[0], edited[1], edited[2], edited.len() - 3)
        };
        out.push(format!("Changes ({}): {preview}", edited.len()));
    } else if reads > 0 {
        out.push(format!("Inspected {reads} file(s)"));
    }
    if let Some(cmd) = commands.last() {
        out.push(format!("Ran {} command(s) (last: {cmd})", commands.len()));
    }
    out.truncate(3);
    out
}

fn bullet_accent(text: &str) -> u32 {
    let lower = text.to_ascii_lowercase();
    if lower.contains("failed") || lower.starts_with("✗") || lower.contains("error") {
        ACCENT_ROSE
    } else if lower.starts_with("waiting") {
        ACCENT_AMBER
    } else if lower.starts_with("changes") || lower.starts_with("✎") {
        ACCENT_EMERALD
    } else if lower.starts_with("now:")
        || lower.starts_with("step ")
        || lower.starts_with("check")
        || lower.starts_with("running")
        || lower.starts_with("ran ")
    {
        ACCENT_SKY
    } else {
        TEXT_MUTED
    }
}

fn log_line_color(line: &str) -> u32 {
    if line.starts_with("✗") || line.starts_with("⚠") || line.to_ascii_lowercase().contains("failed") {
        ACCENT_ROSE
    } else if line.starts_with("? ") {
        ACCENT_AMBER
    } else if line.starts_with("✎ ") {
        ACCENT_EMERALD
    } else if line.starts_with("⚡ ") || line.starts_with("Plan ") {
        ACCENT_SKY
    } else {
        0xCBD5E1
    }
}

fn render_live_logs_box(detail: &SessionDetailState, running: bool, sink: &ConsoleSink) -> gpui::Div {
    let header_color = if running { ACCENT_SKY } else { TEXT_MUTED };
    let header_label = if running {
        "● LIVE ACTIVITY"
    } else {
        "LAST TURN ACTIVITY"
    };
    let bullets: Vec<String> = if !detail.activity_bullets.is_empty() {
        detail.activity_bullets.iter().take(3).cloned().collect()
    } else {
        fallback_activity_bullets(&detail.logs)
    };
    let show_raw_logs = !detail.logs.is_empty() && (detail.logs_expanded || bullets.is_empty());
    let log_count = detail.logs.len();
    let toggle_label = if detail.logs_expanded {
        format!("Hide logs ({log_count})")
    } else {
        format!("Raw logs ({log_count})")
    };
    let s_toggle = sink.clone();

    div()
        .flex_shrink_0()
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
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(header_color))
                                .child(header_label),
                        )
                        .when(running, |d| {
                            let step_text = detail
                                .active_step
                                .clone()
                                .unwrap_or_else(|| "Working…".to_string());
                            d.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(alpha(ACCENT_SKY, 0.12))
                                    .border_1()
                                    .border_color(alpha(ACCENT_SKY, 0.28))
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(ACCENT_SKY))
                                    .child(step_text),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(!detail.files_changed.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(ACCENT_EMERALD))
                                    .child(format!("{} edited", detail.files_changed.len())),
                            )
                        })
                        .when(log_count > 0, |d| {
                            d.child(
                                div()
                                    .id("session-logs-toggle")
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(alpha(0xFFFFFF, 0.05))
                                    .border_1()
                                    .border_color(alpha(0xFFFFFF, 0.10))
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(TEXT_MUTED))
                                    .cursor_pointer()
                                    .hover(|st| {
                                        st.bg(alpha(0xFFFFFF, 0.10))
                                            .text_color(rgb(TEXT_PRIMARY))
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(move |_: &ClickEvent, _w, _cx| {
                                        s_toggle.emit(ConsoleEvent::SessionUi(
                                            SessionUiAction::ToggleLogs,
                                        ));
                                    })
                                    .child(toggle_label),
                            )
                        }),
                ),
        )
        .child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .when(bullets.is_empty() && running, |d| {
                    d.child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(11.0))
                            .text_color(rgb(ACCENT_SKY))
                            .child("Thinking…"),
                    )
                })
                .children(bullets.into_iter().enumerate().map(|(idx, bullet)| {
                    let dot_color = bullet_accent(&bullet);
                    div()
                        .id(("activity-bullet", idx))
                        .flex()
                        .items_start()
                        .gap(px(7.0))
                        .child(
                            div()
                                .mt(px(1.0))
                                .font_family(mono_font())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(dot_color))
                                .child("•"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .line_height(px(16.0))
                                .text_color(rgb(TEXT_BODY))
                                .child(selectable_text(bullet)),
                        )
                }))
                .when(!detail.files_changed.is_empty(), |d| {
                    d.child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(detail.files_changed.iter().take(6).map(|f| {
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(alpha(ACCENT_EMERALD, 0.12))
                                    .border_1()
                                    .border_color(alpha(ACCENT_EMERALD, 0.30))
                                    .font_family(mono_font())
                                    .text_size(px(9.5))
                                    .text_color(rgb(ACCENT_EMERALD))
                                    .child(f.clone())
                            }))
                            .when(detail.files_changed.len() > 6, |row| {
                                row.child(
                                    div()
                                        .font_family(mono_font())
                                        .text_size(px(9.5))
                                        .text_color(rgb(TEXT_FAINT))
                                        .child(format!("+{} more", detail.files_changed.len() - 6)),
                                )
                            }),
                    )
                }),
        )
        .when(show_raw_logs, |d| {
            d.child(
                div()
                    .id("session-live-logs-scroll")
                    .max_h(px(156.0))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(alpha(0xFFFFFF, 0.06))
                    .px(px(10.0))
                    .py(px(7.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .font_family(mono_font())
                    .text_size(px(10.0))
                    .line_height(px(14.5))
                    .children(detail.logs[detail.logs.len().saturating_sub(120)..].iter().map(|line| {
                        let color = log_line_color(line);
                        div()
                            .w_full()
                            .text_color(rgb(color))
                            .child(selectable_text(line.clone()))
                    })),
            )
        })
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
                .child(selectable_text(approval.label().to_string())),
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
    dictation: ConsoleDictation,
    composer_focus: Option<(&gpui::FocusHandle, bool)>,
    sink: &ConsoleSink,
) -> gpui::Div {
    let raw_empty = detail.composer.is_empty();
    let trimmed_empty = detail.composer.trim().is_empty();
    let focused = composer_focus.is_some_and(|(_, f)| f);
    let placeholder = match dictation {
        ConsoleDictation::Recording => "● Listening… release Ctrl+D, or tap Mic again",
        ConsoleDictation::Transcribing => "Transcribing voice…",
        ConsoleDictation::Off if running => "Redirect agent midway… (Enter) or click Queue",
        ConsoleDictation::Off if closed => "Reopen session with a new order…",
        ConsoleDictation::Off => "Give more orders… (Enter send · Ctrl+Enter newline · Ctrl+D talk · Ctrl+V image)",
    };

    let sid = detail.session_id.clone();
    let composer_text = detail.composer.as_str().to_string();
    let char_count = detail.composer.len();
    let line_count = detail.composer.line_count();
    let mic_accent = match dictation {
        ConsoleDictation::Recording => Some(ACCENT_ROSE),
        ConsoleDictation::Transcribing => Some(ACCENT_VIOLET),
        ConsoleDictation::Off => None,
    };
    let mic_label = match dictation {
        ConsoleDictation::Recording => "● Rec",
        ConsoleDictation::Transcribing => "…",
        ConsoleDictation::Off => "🎙",
    };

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
                .child(scrollable_text_box(
                    "session-composer-box",
                    div()
                        .id("session-composer-box")
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(36.0))
                        .max_h(px(120.0))
                        .overflow_y_scroll()
                        .cursor_text()
                        .px(px(11.0))
                        .py(px(8.0))
                        .rounded(px(10.0))
                        .bg(alpha(BG_WELL, 0.86))
                        .border_1()
                        .border_color(if dictation == ConsoleDictation::Recording {
                            alpha(ACCENT_ROSE, 0.70)
                        } else if focused {
                            alpha(ACCENT_SKY, 0.75)
                        } else if raw_empty {
                            alpha(0xFFFFFF, 0.12)
                        } else {
                            alpha(ACCENT_SKY, 0.55)
                        })
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(if dictation == ConsoleDictation::Recording {
                            rgb(ACCENT_SKY)
                        } else if raw_empty {
                            rgb(TEXT_FAINT)
                        } else {
                            rgb(TEXT_PRIMARY)
                        })
                        .when_some(composer_focus.map(|(h, _)| h.clone()), |d, handle| {
                            d.track_focus(&handle).on_mouse_down(
                                MouseButton::Left,
                                move |_, window, cx| {
                                    crate::selectable::clear(window, cx);
                                    window.focus(&handle);
                                    cx.stop_propagation();
                                    window.refresh();
                                },
                            )
                        }),
                    &detail.composer,
                    placeholder,
                    TextInputRenderStyle {
                        focused,
                        caret_visible: true,
                        line_height: 18.0,
                        text_color: TEXT_PRIMARY,
                        placeholder_color: if dictation == ConsoleDictation::Recording {
                            ACCENT_SKY
                        } else {
                            TEXT_FAINT
                        },
                        caret_color: ACCENT_SKY,
                    },
                ))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        // Dictation mic button (Ctrl+D)
                        .child({
                            let s = sink.clone();
                            action_button(
                                ("composer-mic", 0),
                                mic_label,
                                mic_accent,
                                dictation == ConsoleDictation::Recording,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::DictationToggle);
                                },
                            )
                        })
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
                    "Enter: redirect · Queue: run next · Ctrl+D: talk · Ctrl+V: paste image"
                } else {
                    "Enter: send · Queue: follow-up · Ctrl+D: talk · Ctrl+V: paste image"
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
    let is_group = summary.is_some_and(|g| g.kind == GoalKind::Group);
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
                                .when_some(hub_return_target(model), |d, prev| {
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
                                    if is_group {
                                        format!("LOOSE #{gid}")
                                    } else {
                                        format!("GOAL #{gid}")
                                    },
                                    if is_group { ACCENT_SKY } else { ACCENT_AMBER },
                                    if is_group { ACCENT_SKY } else { ACCENT_AMBER },
                                    if is_group { ACCENT_SKY } else { ACCENT_AMBER },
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
                        // Autopilot toggle (real goals only)
                        .when(!is_group, |d| {
                            let s = sink.clone();
                            let next = !autopilot;
                            d.child(action_button(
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
                            ))
                        })
                        // Open the New Chat form (real goals only; groups have no goal scope).
                        .when(!is_group && !status.is_closed(), |d| {
                            let s = sink.clone();
                            let open = detail.new_chat.is_some();
                            let engine = default_goal_engine(model, detail);
                            d.child(action_button(
                                ("goal-new-sess", gid as usize),
                                if open { "✕ New Chat" } else { "+ New Chat" },
                                Some(ACCENT_SKY),
                                open,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::GoalUi(if open {
                                        GoalUiAction::CancelChatDraft
                                    } else {
                                        GoalUiAction::OpenChatDraft { engine }
                                    }));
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
                        .when(!is_group && status.is_closed(), |d| {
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
                    .when(!is_group, |row| {
                        row.child(format!("Chain: {}/{}", g.depth, g.max_depth.max(1)))
                    })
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
                            .child(selectable_text(body)),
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
                            .child(selectable_text(p.text.clone())),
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

/// Returns true when "Run All in Parallel" should be offered for the current step proposals:
/// either 2+ steps exist, or at least one step carries an explicit `[Wave N]` / `[WN]` tag.
pub fn should_offer_batch_run(steps: &[&GoalProposal]) -> bool {
    steps.len() >= 2
        || (!steps.is_empty()
            && steps
                .iter()
                .any(|p| parse_wave_tag(&p.text).0.is_some() || parse_wave_tag(&p.title).0.is_some()))
}

/// Returns the step proposals that should render as standalone cards below the batch review
/// form. While a [`BatchDraft`] is open, every proposal already represented in `draft.tasks` is
/// omitted so the user doesn't see the same items duplicated underneath the review panel.
pub fn visible_step_proposals<'a>(
    steps: &[&'a GoalProposal],
    draft: Option<&BatchDraft>,
) -> Vec<&'a GoalProposal> {
    match draft {
        None => steps.to_vec(),
        Some(d) => {
            let covered: HashSet<i64> = d.tasks.iter().map(|t| t.proposal_id).collect();
            steps.iter().copied().filter(|p| !covered.contains(&p.id)).collect()
        }
    }
}

fn render_proposals_section(
    model: &ConsoleModel,
    detail: &GoalDetailState,
    summary: Option<&GoalSummary>,
    steps: &[&GoalProposal],
    sink: &ConsoleSink,
) -> gpui::Div {
    let batch_draft_opt = detail.batch_draft.clone().or_else(|| {
        if should_offer_batch_run(steps) {
            Some(build_batch_draft_from_proposals(
                detail.goal_id,
                summary,
                steps,
            ))
        } else {
            None
        }
    });
    let standalone_steps = visible_step_proposals(steps, detail.batch_draft.as_ref());
    let reviewing_batch = detail.batch_draft.is_some();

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
                        .text_color(if reviewing_batch { rgb(ACCENT_SKY) } else { rgb(TEXT_MUTED) })
                        .child(if reviewing_batch {
                            format!("PROPOSED NEXT STEPS ({}) · BATCH REVIEW", steps.len())
                        } else {
                            format!("PROPOSED NEXT STEPS ({})", steps.len())
                        }),
                )
                // Opens the review (agent, model, wave per task); Launch lives in the review.
                .when(!reviewing_batch, |d| {
                    d.when_some(batch_draft_opt.clone(), |d, draft| {
                        let count = draft.active_count();
                        let s = sink.clone();
                        d.child(action_button(
                            ("goal-run-batch", detail.goal_id as usize),
                            format!("⊞ Run All in Parallel ({count})…"),
                            Some(ACCENT_SKY),
                            true,
                            count == 0,
                            move || {
                                s.emit(ConsoleEvent::GoalUi(GoalUiAction::OpenBatchDraft(
                                    draft.clone(),
                                )));
                            },
                        ))
                    })
                }),
        )
        .when_some(detail.batch_draft.as_ref(), |d, draft| {
            d.child(render_batch_review(
                model,
                detail.open_model_dropdown,
                draft,
                sink,
            ))
        })
        .when(steps.is_empty() && !reviewing_batch, |d| {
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
            standalone_steps
                .iter()
                .map(|p| render_step_proposal_card(p, sink)),
        )
}

/// Agent for a goal's new chat: the newest linked chat's engine, else Settings' default.
pub fn default_goal_engine(model: &ConsoleModel, detail: &GoalDetailState) -> ConsoleEngine {
    detail
        .sessions
        .iter()
        .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
        .map(|s| ConsoleEngine::parse(&s.engine))
        .unwrap_or(model.settings.values.engine)
}

/// What a key press does to the goal's New Chat form (see [`apply_goal_chat_key`]).
#[derive(Debug, Clone, PartialEq)]
pub enum GoalChatKey {
    Ignored,
    Edited,
    Cancel,
    /// Enter: start the chat with this event.
    Start(ConsoleEvent),
    Copy(String),
    Cut(String),
    Paste,
}

/// Applies one key press to an open New Chat form: typing edits the message, Enter starts the
/// chat with the picked agent and model, Esc clears selection first then closes the form.
pub fn apply_goal_chat_key(
    goal_id: i64,
    draft: &mut GoalChatDraft,
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> GoalChatKey {
    if key == "escape" {
        if draft.text.clear_selection() {
            return GoalChatKey::Edited;
        }
        return GoalChatKey::Cancel;
    }
    match apply_composer_key(&mut draft.text, key, key_char, ctrl, alt, shift) {
        ComposerKey::Ignored => GoalChatKey::Ignored,
        ComposerKey::Edited => GoalChatKey::Edited,
        ComposerKey::Submit => GoalChatKey::Start(build_goal_chat_event(goal_id, draft)),
        ComposerKey::Copy(s) => GoalChatKey::Copy(s),
        ComposerKey::Cut(s) => GoalChatKey::Cut(s),
        ComposerKey::Paste => GoalChatKey::Paste,
    }
}

/// The [`ConsoleEvent::StartGoalChat`] for a New Chat form. An empty message lets the agent pick
/// the next step toward the goal's Done when.
pub fn build_goal_chat_event(goal_id: i64, draft: &GoalChatDraft) -> ConsoleEvent {
    let model = draft.model.trim();
    ConsoleEvent::StartGoalChat {
        goal_id,
        prompt: draft.text.trim().to_string(),
        engine: draft.engine,
        model: (!model.is_empty()).then(|| model.to_string()),
    }
}

fn picker_label(text: &'static str) -> gpui::Div {
    div()
        .w(px(52.0))
        .flex_none()
        .font_family(mono_font())
        .text_size(px(9.5))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(TEXT_FAINT))
        .child(text)
}

fn picker_chip(
    id: (&'static str, usize),
    label: impl Into<SharedString>,
    selected: bool,
    on_press: impl Fn() + 'static,
) -> gpui::Stateful<gpui::Div> {
    action_button(id, label, if selected { Some(ACCENT_SKY) } else { None }, selected, false, on_press)
}

thread_local! {
    /// Per-slot scroll handles for open model picker dropdowns so GPUI's wheel events stay
    /// isolated to the menu instead of also scrolling `#goal-inspector-scroll`.
    static MODEL_DROPDOWN_SCROLLS: RefCell<HashMap<usize, ScrollHandle>> =
        RefCell::new(HashMap::new());
}

fn model_dropdown_scroll(slot: usize) -> ScrollHandle {
    MODEL_DROPDOWN_SCROLLS.with(|m| {
        m.borrow_mut()
            .entry(slot)
            .or_insert_with(ScrollHandle::new)
            .clone()
    })
}

/// Agent chips (Claude / Antigravity) and a compact scrollable dropdown for the picked agent's
/// models. `slot` keeps element ids unique across several pickers on one screen.
fn render_agent_model_picker(
    model: &ConsoleModel,
    slot: usize,
    dropdown_open: bool,
    engine: ConsoleEngine,
    current_model: &str,
    sink: &ConsoleSink,
    on_engine: impl Fn(ConsoleEngine) -> GoalUiAction + Clone + 'static,
    on_model: impl Fn(String) -> GoalUiAction + Clone + 'static,
) -> gpui::Div {
    let models = model.models_for(engine);
    let current = current_model.trim().to_string();
    let listed = current.is_empty() || models.iter().any(|m| m.id == current);
    let default_name = match engine {
        ConsoleEngine::Claude => model.settings.values.claude_model.trim(),
        ConsoleEngine::Agy => model.settings.values.agy_model.trim(),
    };
    let default_label = if default_name.is_empty() {
        "Default".to_string()
    } else {
        format!("Default ({default_name})")
    };

    let selected_label = if current.is_empty() {
        default_label.clone()
    } else if current == "mixed" {
        "Mixed (choose to set all)".to_string()
    } else {
        models
            .iter()
            .find(|m| m.id == current)
            .map(|m| {
                if m.label.trim().is_empty() {
                    m.id.clone()
                } else {
                    m.label.clone()
                }
            })
            .unwrap_or_else(|| current.clone())
    };

    let mut engine_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .child(picker_label("AGENT"));
    for (n, e) in [ConsoleEngine::Claude, ConsoleEngine::Agy].into_iter().enumerate() {
        let s = sink.clone();
        let f = on_engine.clone();
        engine_row = engine_row.child(picker_chip(
            ("pick-engine", slot * 4 + n),
            match e {
                ConsoleEngine::Claude => "Claude",
                ConsoleEngine::Agy => "Antigravity",
            },
            e == engine,
            move || {
                s.emit(ConsoleEvent::GoalUi(f(e)));
            },
        ));
    }

    let trigger = {
        let s = sink.clone();
        action_button(
            ("pick-model-trigger", slot),
            format!("◈ {} {}", selected_label, if dropdown_open { "▴" } else { "▾" }),
            if dropdown_open || !current.is_empty() {
                Some(ACCENT_SKY)
            } else {
                None
            },
            false,
            false,
            move || {
                s.emit(ConsoleEvent::GoalUi(GoalUiAction::ToggleModelDropdown(slot)));
            },
        )
    };

    let model_row = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(picker_label("MODEL"))
        .child(trigger);

    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(engine_row)
        .child(model_row);

    if dropdown_open {
        let option_row = |id: (&'static str, usize),
                          label: String,
                          selected: bool,
                          on_pick: Box<dyn Fn() + 'static>| {
            div()
                .id(id)
                .flex_none()
                .w_full()
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_size(px(11.5))
                .cursor_pointer()
                .when(selected, |d| {
                    d.bg(alpha(ACCENT_SKY, 0.16))
                        .text_color(rgb(ACCENT_SKY))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |d| {
                    d.text_color(rgb(TEXT_BODY))
                        .hover(|s| s.bg(alpha(0xFFFFFF, 0.06)))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_: &ClickEvent, _w, _cx| on_pick())
                .child(div().flex_1().truncate().child(label))
                .when(selected, |d| d.child(div().text_size(px(10.5)).child("✓")))
        };

        let scroll_handle = model_dropdown_scroll(slot);
        let wheel_handle = scroll_handle.clone();
        let mut menu = div()
            .id(("pick-model-menu", slot))
            .ml(px(57.0))
            .max_w(px(360.0))
            .max_h(px(210.0))
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .on_scroll_wheel(move |_, window, cx| {
                // GPUI 0.2 otherwise propagates wheel events to `#goal-inspector-scroll`,
                // causing the whole panel to jump while scrolling through model options.
                let max = f32::from(wheel_handle.max_offset().height);
                if max > 0.5 {
                    let mut off = wheel_handle.offset();
                    off.y = px(clamp_scroll_y(f32::from(off.y), max));
                    wheel_handle.set_offset(off);
                }
                cx.stop_propagation();
                window.refresh();
            })
            .p(px(4.0))
            .rounded(px(9.0))
            .bg(alpha(BG_WELL, 0.98))
            .border_1()
            .border_color(alpha(ACCENT_SKY, 0.45))
            .flex()
            .flex_col()
            .gap(px(2.0));

        {
            let s = sink.clone();
            let f = on_model.clone();
            menu = menu.child(option_row(
                ("pick-model", slot * 1000),
                default_label,
                current.is_empty(),
                Box::new(move || {
                    s.emit(ConsoleEvent::GoalUi(f(String::new())));
                }),
            ));
        }
        if !listed && current != "mixed" {
            let s = sink.clone();
            let f = on_model.clone();
            let cur = current.clone();
            menu = menu.child(option_row(
                ("pick-model", slot * 1000 + 999),
                format!("{cur} (custom)"),
                true,
                Box::new(move || {
                    s.emit(ConsoleEvent::GoalUi(f(cur.clone())));
                }),
            ));
        }
        for (i, m) in models.iter().enumerate() {
            let s = sink.clone();
            let f = on_model.clone();
            let id = m.id.clone();
            let label = if m.label.trim().is_empty() {
                m.id.clone()
            } else {
                m.label.clone()
            };
            menu = menu.child(option_row(
                ("pick-model", slot * 1000 + i + 1),
                label,
                m.id == current,
                Box::new(move || {
                    s.emit(ConsoleEvent::GoalUi(f(id.clone())));
                }),
            ));
        }
        col = col.child(menu);
    }

    col
}

/// The goal's New Chat form: type the message, pick agent and model, then Start.
fn render_goal_chat_form(
    model: &ConsoleModel,
    goal_id: i64,
    draft: &GoalChatDraft,
    dropdown_open: bool,
    goal_chat_focus: Option<(&gpui::FocusHandle, bool)>,
    sink: &ConsoleSink,
) -> gpui::Div {
    let raw_empty = draft.text.is_empty();
    let focused = goal_chat_focus.is_some_and(|(_, f)| f);
    let start_event = build_goal_chat_event(goal_id, draft);
    let s_start = sink.clone();
    let s_cancel = sink.clone();
    let s_mic = sink.clone();
    let dictation = model.dictation;
    let mic_accent = match dictation {
        ConsoleDictation::Recording => Some(ACCENT_ROSE),
        ConsoleDictation::Transcribing => Some(ACCENT_VIOLET),
        ConsoleDictation::Off => None,
    };
    let mic_label = match dictation {
        ConsoleDictation::Recording => "● Listening…",
        ConsoleDictation::Transcribing => "Transcribing…",
        ConsoleDictation::Off => "🎙 Ctrl+D",
    };
    let placeholder = match dictation {
        ConsoleDictation::Recording => "● Listening… release Ctrl+D, or tap again to transcribe",
        ConsoleDictation::Transcribing => "Transcribing voice…",
        ConsoleDictation::Off => "Type what the new chat should do… (Ctrl+D talk · Ctrl+V paste image · Enter starts · Shift+Enter newline · Esc cancels)",
    };
    div()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(ACCENT_BLUE, 0.08))
        .border_1()
        .border_color(alpha(ACCENT_SKY, 0.40))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_SKY))
                        .child(format!("NEW CHAT FOR GOAL #{goal_id}")),
                )
                .when(dictation != ConsoleDictation::Off, |d| {
                    d.child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(10.0))
                            .text_color(rgb(if dictation == ConsoleDictation::Recording {
                                ACCENT_ROSE
                            } else {
                                ACCENT_VIOLET
                            }))
                            .child(if dictation == ConsoleDictation::Recording {
                                "● LISTENING"
                            } else {
                                "TRANSCRIBING…"
                            }),
                    )
                }),
        )
        .child(scrollable_text_box(
            "goal-chat-box",
            div()
                .id("goal-chat-box")
                .min_h(px(54.0))
                .max_h(px(160.0))
                .overflow_y_scroll()
                .cursor_text()
                .px(px(11.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(alpha(BG_WELL, 0.86))
                .border_1()
                .border_color(if dictation == ConsoleDictation::Recording {
                    alpha(ACCENT_ROSE, 0.70)
                } else if focused {
                    alpha(ACCENT_SKY, 0.85)
                } else if raw_empty {
                    alpha(ACCENT_SKY, 0.35)
                } else {
                    alpha(ACCENT_SKY, 0.65)
                })
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(if dictation == ConsoleDictation::Recording && raw_empty {
                    rgb(ACCENT_SKY)
                } else if raw_empty {
                    rgb(TEXT_FAINT)
                } else {
                    rgb(TEXT_PRIMARY)
                })
                .when_some(goal_chat_focus.map(|(h, _)| h.clone()), |d, handle| {
                    let s_focus = sink.clone();
                    d.track_focus(&handle).on_mouse_down(
                        MouseButton::Left,
                        move |_, window, cx| {
                            crate::selectable::clear(window, cx);
                            window.focus(&handle);
                            s_focus.emit(ConsoleEvent::GoalUi(GoalUiAction::CloseModelDropdown));
                            cx.stop_propagation();
                            window.refresh();
                        },
                    )
                }),
            &draft.text,
            placeholder,
            TextInputRenderStyle {
                focused,
                caret_visible: true,
                line_height: 18.0,
                text_color: TEXT_PRIMARY,
                placeholder_color: if dictation == ConsoleDictation::Recording {
                    ACCENT_SKY
                } else {
                    TEXT_FAINT
                },
                caret_color: ACCENT_SKY,
            },
        ))
        .child(render_agent_model_picker(
            model,
            0,
            dropdown_open,
            draft.engine,
            &draft.model,
            sink,
            GoalUiAction::SetChatEngine,
            GoalUiAction::SetChatModel,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(action_button(
                    ("goal-chat-mic", 0),
                    mic_label,
                    mic_accent,
                    dictation == ConsoleDictation::Recording,
                    false,
                    move || {
                        s_mic.emit(ConsoleEvent::DictationToggle);
                    },
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_button(
                            ("goal-chat-cancel", 0),
                            "Cancel",
                            None,
                            false,
                            false,
                            move || {
                                s_cancel.emit(ConsoleEvent::GoalUi(GoalUiAction::CancelChatDraft));
                            },
                        ))
                        .child(action_button(
                            ("goal-chat-start", 0),
                            "▶ Start chat",
                            Some(ACCENT_EMERALD),
                            true,
                            false,
                            move || {
                                s_start.emit(start_event.clone());
                            },
                        )),
                ),
        )
}

/// Review before a parallel batch runs: per task skip, wave, agent and model; Launch sends it.
fn render_batch_review(
    model: &ConsoleModel,
    open_dropdown: Option<usize>,
    draft: &BatchDraft,
    sink: &ConsoleSink,
) -> gpui::Div {
    let active = draft.active_count();
    let launch_draft = draft.clone();
    let s_launch = sink.clone();
    let s_cancel = sink.clone();
    let conc = draft.max_concurrency.max(1);
    // The "All tasks" picker shows a value only when every task agrees.
    let all_engine = draft.tasks.first().map(|t| t.engine).unwrap_or_default();
    let same_engine = draft.tasks.iter().all(|t| t.engine == all_engine);
    let all_model = draft.tasks.first().map(|t| t.model.clone()).unwrap_or_default();
    let same_model = same_engine && draft.tasks.iter().all(|t| t.model == all_model);
    let shown_model = if same_model { all_model.clone() } else { "mixed".to_string() };

    let mut card = div()
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(alpha(ACCENT_BLUE, 0.10))
        .border_1()
        .border_color(alpha(ACCENT_SKY, 0.35))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    // Long goal titles shrink and end in "…" instead of running past the card edge.
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .font_family(mono_font())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_SKY))
                        .child(format!(
                            "REVIEW BATCH · {} ({active}/{} tasks)",
                            draft.title,
                            draft.tasks.len()
                        )),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child({
                            let s = sink.clone();
                            action_button(("draft-conc-dec", 0), "−", None, false, conc <= 1, move || {
                                s.emit(ConsoleEvent::GoalUi(GoalUiAction::SetConcurrency(conc - 1)));
                            })
                        })
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(10.5))
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!("{conc} at once")),
                        )
                        .child({
                            let s = sink.clone();
                            action_button(("draft-conc-inc", 0), "+", None, false, conc >= 8, move || {
                                s.emit(ConsoleEvent::GoalUi(GoalUiAction::SetConcurrency(conc + 1)));
                            })
                        })
                        .child(action_button(("draft-cancel", 0), "Cancel", None, false, false, move || {
                            s_cancel.emit(ConsoleEvent::GoalUi(GoalUiAction::CloseBatchDraft));
                        }))
                        .child(action_button(
                            ("draft-launch", 0),
                            format!("▶ Launch {active}"),
                            Some(ACCENT_EMERALD),
                            true,
                            active == 0,
                            move || {
                                s_launch.emit(ConsoleEvent::LaunchBatch(launch_draft.clone()));
                            },
                        )),
                ),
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
        .child(
            div()
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(alpha(BG_WELL, 0.60))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(TEXT_MUTED))
                        .child("ALL TASKS"),
                )
                .child(render_agent_model_picker(
                    model,
                    1,
                    open_dropdown == Some(1),
                    all_engine,
                    &shown_model,
                    sink,
                    GoalUiAction::SetAllEngine,
                    GoalUiAction::SetAllModel,
                )),
        );

    for (i, t) in draft.tasks.iter().enumerate() {
        let wave = t.wave.max(1);
        let skip = t.skip;
        let s_skip = sink.clone();
        let s_wdec = sink.clone();
        let s_winc = sink.clone();
        // What the worker will actually do, under its one-line headline.
        let (headline, rest) = step_summary(&t.prompt);
        let detail = if headline.trim() == t.title.trim() { rest } else { one_line_title(&t.prompt) };
        card = card.child(
            div()
                .p(px(8.0))
                .rounded(px(10.0))
                .bg(alpha(BG_WELL, if skip { 0.30 } else { 0.72 }))
                .border_1()
                .border_color(alpha(0xFFFFFF, 0.08))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_button(
                            ("draft-skip", i),
                            if skip { "☐ Skip" } else { "☑ Run" },
                            if skip { None } else { Some(ACCENT_EMERALD) },
                            false,
                            false,
                            move || {
                                s_skip.emit(ConsoleEvent::GoalUi(GoalUiAction::SetTaskSkip {
                                    index: i,
                                    skip: !skip,
                                }));
                            },
                        ))
                        .child(action_button(("draft-wave-dec", i), "−", None, false, wave <= 1, move || {
                            s_wdec.emit(ConsoleEvent::GoalUi(GoalUiAction::SetTaskWave {
                                index: i,
                                wave: wave - 1,
                            }));
                        }))
                        .child(badge(format!("WAVE {wave}"), ACCENT_AMBER, ACCENT_AMBER, ACCENT_AMBER))
                        .child(action_button(("draft-wave-inc", i), "+", None, false, wave >= 9, move || {
                            s_winc.emit(ConsoleEvent::GoalUi(GoalUiAction::SetTaskWave {
                                index: i,
                                wave: wave + 1,
                            }));
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if skip { rgb(TEXT_FAINT) } else { rgb(TEXT_PRIMARY) })
                                .child(truncate_chars(&t.title, 140)),
                        ),
                )
                .when(!skip && !detail.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .line_height(px(15.0))
                            .text_color(rgb(TEXT_MUTED))
                            .child(truncate_chars(&detail, 260)),
                    )
                })
                .when(!skip, |d| {
                    d.child(render_agent_model_picker(
                        model,
                        i + 2,
                        open_dropdown == Some(i + 2),
                        t.engine,
                        &t.model,
                        sink,
                        move |engine| GoalUiAction::SetTaskEngine { index: i, engine },
                        move |model| GoalUiAction::SetTaskModel { index: i, model },
                    ))
                }),
        );
    }
    card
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

    let (wave_from_text, _) = strip_step_tags(&p.text);
    let wave_tag = wave_from_text.or(parse_wave_tag(&p.title).0);
    // `p.title` is the session's title (same for every step of a chat); the step is in `text`.
    let (headline, detail_text) = step_summary(&p.text);
    let heading = if headline.is_empty() { one_line_title(&p.title) } else { headline };
    let clean_text = detail_text.as_str();
    let show_detail = !clean_text.is_empty();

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
                                .when_some(wave_tag, |d, w| {
                                    d.child(badge(
                                        format!("WAVE {w}"),
                                        ACCENT_AMBER,
                                        ACCENT_AMBER,
                                        ACCENT_AMBER,
                                    ))
                                })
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
                    .child(truncate_chars(clean_text, 280)),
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

fn render_batches_section(
    batches: &[BatchRow],
    sessions: &[SessionSummary],
    selected_findings: &BTreeMap<i64, BTreeSet<String>>,
    sink: &ConsoleSink,
) -> gpui::Div {
    let empty = BTreeSet::new();
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_heading(
            format!("PARALLEL BATCH PROGRESS ({})", batches.len()),
            None,
        ))
        .children(batches.iter().map(|b| {
            let sel = selected_findings.get(&b.id).unwrap_or(&empty);
            render_batch_card(b, sessions, sel, sink)
        }))
}

fn render_batch_card(
    batch: &BatchRow,
    sessions: &[SessionSummary],
    selected_findings: &BTreeSet<String>,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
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
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(alpha(BG_SURFACE, 0.90))
        .border_1()
        .border_color(alpha(accent, 0.42))
        .flex()
        .flex_col()
        .gap(px(9.0))
        // Batch header: one row (title · status · actions) and one meta line. The old
        // wrapping row let the title shrink to zero width, so it stacked word by word
        // into a tall invisible column under the Cancel button.
        .child(
            div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("⊞ #{} {}", batch.id, one_line_title(&batch.title))),
                        )
                        .child(div().flex_none().child(badge(
                            batch.status.to_uppercase(),
                            accent,
                            accent,
                            accent,
                        )))
                        .when(stats.can_merge, |d| {
                            let s = sink.clone();
                            d.child(div().flex_none().child(action_button(
                                ("batch-merge", bid as usize),
                                format!("⑂ Merge to {base_branch}"),
                                Some(ACCENT_EMERALD),
                                true,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::MergeBatch { batch_id: bid });
                                },
                            )))
                        })
                        .when(stats.can_resolve, |d| {
                            let s = sink.clone();
                            d.child(div().flex_none().child(action_button(
                                ("batch-resolve", bid as usize),
                                "⚡ Resolve & Unblock",
                                Some(ACCENT_AMBER),
                                true,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::ResolveBatch { batch_id: bid });
                                },
                            )))
                        })
                        .when(stats.can_cancel, |d| {
                            let s = sink.clone();
                            d.child(div().flex_none().child(action_button(
                                ("batch-cancel", bid as usize),
                                "✕ Cancel",
                                Some(ACCENT_ROSE),
                                false,
                                false,
                                move || {
                                    s.emit(ConsoleEvent::CancelBatch { batch_id: bid });
                                },
                            )))
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .truncate()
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
        // Decision Packet (preflight risk/drift/verify/flowmap + review findings)
        .when_some(
            crate::console::review_card::render_decision_packet(batch, selected_findings, sink),
            |d, card| d.child(card),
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
                        .map(|task| render_batch_task_row(task, sessions, sink)),
                ),
        )
}

fn render_batch_task_row(
    task: &BatchTaskRow,
    sessions: &[SessionSummary],
    sink: &ConsoleSink,
) -> gpui::Div {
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
    // Older batches stored the source session's title on every task; the prompt says what it does.
    let headline = Some(step_summary(&task.prompt).0)
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| one_line_title(&task.title));
    let result = batch_task_result(task, sessions);

    div()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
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
                                .child(truncate_chars(&headline, 110)),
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
        .when_some(result, |d, last| {
            d.child(
                div()
                    .pl(px(22.0))
                    .text_size(px(10.5))
                    .line_height(px(14.0))
                    .text_color(rgb(TEXT_MUTED))
                    .child(format!("→ {}", truncate_chars(&last, 200))),
            )
        })
}

/// The worker's last reply, flattened to one line: what the task came back with.
fn batch_task_result(task: &BatchTaskRow, sessions: &[SessionSummary]) -> Option<String> {
    let sid = task.session_id.as_deref().filter(|s| !s.is_empty())?;
    let last = sessions.iter().find(|s| s.id == sid)?.last.as_deref()?;
    let flat = last.split_whitespace().collect::<Vec<_>>().join(" ");
    (!flat.is_empty()).then_some(flat)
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
            let idea_id = idea.id;
            let s = sink.clone();
            let s_dismiss = sink.clone();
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
                        ("parked-sess", idea_id as usize),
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
                .child(action_button(
                    ("parked-dismiss", idea_id as usize),
                    "Dismiss",
                    Some(ACCENT_ROSE),
                    false,
                    false,
                    move || {
                        s_dismiss.emit(ConsoleEvent::DismissParked { idea_id });
                    },
                ))
        }))
}

// ───────────────────────────── unit tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::model::{
        ApprovalQuestionOption, AvailableLink, AvailableService, ConsoleCommand, ConsoleTab,
        GoalEventRow,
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
    fn composer_keys_type_submit_and_leave_shortcuts_alone() {
        let mut buf = TextBuffer::default();
        let k = |b: &mut TextBuffer, key: &str, ch: Option<&str>, ctrl, alt, shift| {
            apply_composer_key(b, key, ch, ctrl, alt, shift)
        };
        assert_eq!(k(&mut buf, "h", Some("h"), false, false, false), ComposerKey::Edited);
        assert_eq!(k(&mut buf, "i", Some("I"), false, false, true), ComposerKey::Edited);
        assert_eq!(k(&mut buf, "space", Some(" "), false, false, false), ComposerKey::Edited);
        assert_eq!(buf.as_str(), "hI ");
        // Ctrl+H is the Console's "home" chord: the composer must let it fall through.
        assert_eq!(k(&mut buf, "h", Some("h"), true, false, false), ComposerKey::Ignored);
        assert_eq!(buf.as_str(), "hI ");
        assert_eq!(k(&mut buf, "enter", None, false, false, true), ComposerKey::Edited);
        assert_eq!(buf.as_str(), "hI \n");
        assert_eq!(k(&mut buf, "enter", None, false, false, false), ComposerKey::Submit);
        assert_eq!(k(&mut buf, "backspace", None, false, false, false), ComposerKey::Edited);
        assert_eq!(buf.as_str(), "hI ");

        let mut words = TextBuffer::from("run the tests");
        assert_eq!(k(&mut words, "backspace", None, true, false, false), ComposerKey::Edited);
        assert_eq!(words.as_str(), "run the ");

        // Ctrl+A selects all and Backspace removes it; Ctrl+Left jumps by word.
        let mut sel = TextBuffer::from("alpha beta gamma");
        assert_eq!(k(&mut sel, "left", None, true, false, false), ComposerKey::Edited);
        assert_eq!(sel.cursor, 11);
        assert_eq!(k(&mut sel, "a", Some("a"), true, false, false), ComposerKey::Edited);
        assert_eq!(sel.selected_text().as_deref(), Some("alpha beta gamma"));
        assert_eq!(k(&mut sel, "backspace", None, false, false, false), ComposerKey::Edited);
        assert!(sel.is_empty());

        // Shell shortcuts and Esc pass through untouched.
        let mut keep = TextBuffer::from("draft");
        assert_eq!(k(&mut keep, "1", Some("1"), true, false, false), ComposerKey::Ignored);
        assert_eq!(k(&mut keep, "tab", None, true, false, false), ComposerKey::Ignored);
        assert_eq!(k(&mut keep, "escape", None, false, false, false), ComposerKey::Ignored);
        assert_eq!(keep.as_str(), "draft");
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
    fn parse_message_blocks_extracts_tables_ordered_lists_quotes_and_rules() {
        let md = "### Metrics\n| Name | Value |\n|---|---|\n| RAM | 1.0 GB |\n\n1. First item\n2) Second item\n\n> Note one\n> Note two\n\n---";
        let blocks = parse_message_blocks(md);
        assert_eq!(
            blocks,
            vec![
                MessageBlock::Heading("Metrics".into()),
                MessageBlock::Table {
                    headers: vec!["Name".into(), "Value".into()],
                    rows: vec![vec!["RAM".into(), "1.0 GB".into()]],
                },
                MessageBlock::OrderedItem {
                    marker: "1".into(),
                    text: "First item".into(),
                },
                MessageBlock::OrderedItem {
                    marker: "2".into(),
                    text: "Second item".into(),
                },
                MessageBlock::Quote("Note one\nNote two".into()),
                MessageBlock::Rule,
            ]
        );
    }

    #[test]
    fn parse_inline_markdown_strips_delimiters_and_builds_non_overlapping_runs() {
        let input = "**Yes** `relie.exe` [link](file:///C:/repo) *note* ~~old~~ 2 * 3";
        let (plain, runs, links) = parse_inline_markdown(input);
        assert_eq!(plain, "Yes relie.exe link note old 2 * 3");
        assert_eq!(runs.len(), 5);
        for pair in runs.windows(2) {
            assert!(pair[0].0.end <= pair[1].0.start);
        }
        assert_eq!(&plain[runs[0].0.clone()], "Yes");
        assert_eq!(runs[0].1.font_weight, Some(FontWeight::BOLD));
        assert_eq!(&plain[runs[1].0.clone()], "relie.exe");
        assert!(runs[1].1.background_color.is_some());
        assert_eq!(&plain[runs[2].0.clone()], "link");
        assert!(runs[2].1.underline.is_some());
        assert_eq!(&plain[runs[3].0.clone()], "note");
        assert_eq!(runs[3].1.font_style, Some(FontStyle::Italic));
        assert_eq!(&plain[runs[4].0.clone()], "old");
        assert!(runs[4].1.strikethrough.is_some());
        assert_eq!(links.len(), 1);
        assert_eq!(&plain[links[0].0.clone()], "link");
        assert_eq!(links[0].1, "file:///C:/repo");
    }

    #[test]
    fn parse_inline_markdown_extracts_bare_and_bold_link_spans() {
        let input = "See **[Docs](https://example.com/docs)** and https://rust-lang.org/learn.";
        let (plain, runs, links) = parse_inline_markdown(input);
        assert_eq!(plain, "See Docs and https://rust-lang.org/learn.");
        for pair in runs.windows(2) {
            assert!(pair[0].0.end <= pair[1].0.start);
        }
        assert_eq!(links.len(), 2);
        assert_eq!(&plain[links[0].0.clone()], "Docs");
        assert_eq!(links[0].1, "https://example.com/docs");
        assert_eq!(&plain[links[1].0.clone()], "https://rust-lang.org/learn");
        assert_eq!(links[1].1, "https://rust-lang.org/learn");
    }

    #[test]
    fn mermaid_source_toggle_defaults_to_diagram_and_switches_per_block() {
        let k1 = mermaid_block_key(0, 0, "flowchart TD\nA-->B");
        let k2 = mermaid_block_key(0, 1, "flowchart TD\nA-->B");
        assert!(!is_mermaid_source_mode(k1));
        assert!(!is_mermaid_source_mode(k2));
        set_mermaid_source_mode(k1, true);
        assert!(is_mermaid_source_mode(k1));
        assert!(!is_mermaid_source_mode(k2));
        set_mermaid_source_mode(k1, false);
        assert!(!is_mermaid_source_mode(k1));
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
    fn partition_proposals_deduplicates_identical_gates() {
        let proposals = vec![
            GoalProposal {
                id: 10,
                kind: ProposalKind::Gate,
                text: "[Gate] Merge relie/goal-90-b29 into main (batch #29)".into(),
                ..Default::default()
            },
            GoalProposal {
                id: 11,
                kind: ProposalKind::Gate,
                text: "[Gate] Merge relie/goal-90-b29 into main (batch #29)".into(),
                ..Default::default()
            },
            GoalProposal {
                id: 12,
                kind: ProposalKind::Gate,
                text: "[Gate] Push relie: 1 commit(s) ahead of origin/main.".into(),
                ..Default::default()
            },
        ];

        let buckets = partition_proposals(&proposals);
        assert_eq!(buckets.gates.len(), 2);
        assert_eq!(buckets.gates[0].id, 10);
        assert_eq!(buckets.gates[1].id, 12);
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
        assert!(!s.can_resolve);
        assert!(s.has_issues);
        assert_eq!(s.waves, vec![(1, 2, 2), (2, 0, 2)]);
        assert_eq!(short_repo_name(&batch.repo_root), "relie");
    }

    #[test]
    fn summarize_batch_allows_resolve_only_when_stopped_with_failures() {
        let mut batch = BatchRow {
            id: 12,
            status: "failed".into(),
            tasks: vec![
                BatchTaskRow {
                    id: 1,
                    wave: 1,
                    status: "merged".into(),
                    ..Default::default()
                },
                BatchTaskRow {
                    id: 2,
                    wave: 1,
                    status: "conflict".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let s = summarize_batch(&batch);
        assert!(s.can_resolve);
        assert!(!s.can_merge);
        assert!(!s.can_cancel);

        batch.status = "running".into();
        assert!(!summarize_batch(&batch).can_resolve);

        batch.status = "cancelled".into();
        assert!(!summarize_batch(&batch).can_resolve);

        batch.status = "merged".into();
        assert!(!summarize_batch(&batch).can_resolve);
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

        // Loose group renders Mark Done / Drop without Autopilot / New Chat / Reopen.
        model.apply(ConsoleCommand::Navigate(ConsoleTarget::Goal(5)));
        model.apply(ConsoleCommand::SetGoalDetail {
            goal_id: 5,
            goal: Some(GoalSummary {
                id: 5,
                project: Some("Engineering".into()),
                title: "Loose".into(),
                status: GoalStatus::Open,
                kind: GoalKind::Group,
                open_proposals: 1,
                ..Default::default()
            }),
            proposals: vec![GoalProposal {
                id: 201,
                session: "sess-loose".into(),
                title: "Loose step".into(),
                text: "[Next] Loose step".into(),
                kind: ProposalKind::Step,
                group_id: Some(5),
                ..Default::default()
            }],
            events: vec![],
            parked: vec![],
            sessions: vec![],
            batches: vec![],
        });
        let _ = render_goal_panel(&model, &sink);
    }

    #[test]
    fn fallback_activity_bullets_caps_at_three() {
        let logs = vec![
            "ACP Claude 1.0 · acceptEdits · cwd C:\\ws".into(),
            "📄 Read console/session.rs (L1–50)".into(),
            "✎ Edit console/session.rs".into(),
            "✎ Write domain/activity.rs".into(),
            "⚡ Run cargo test -p island-gpui -q".into(),
        ];
        let bullets = fallback_activity_bullets(&logs);
        assert_eq!(bullets.len(), 3);
        assert!(bullets[0].starts_with("Latest:"));
        assert!(bullets[1].contains("Changes (2): console/session.rs, domain/activity.rs"));
        assert!(bullets[2].contains("Ran 1 command(s)"));
    }

    #[test]
    fn goal_chat_escape_clears_selection_before_cancel() {
        let mut draft = GoalChatDraft {
            text: TextBuffer::from("hello world"),
            ..Default::default()
        };
        assert_eq!(
            apply_goal_chat_key(1, &mut draft, "a", Some("a"), true, false, false),
            GoalChatKey::Edited
        );
        assert_eq!(draft.text.selected_text().as_deref(), Some("hello world"));
        assert_eq!(
            apply_goal_chat_key(1, &mut draft, "escape", None, false, false, false),
            GoalChatKey::Edited
        );
        assert_eq!(draft.text.selection(), None);
        assert_eq!(
            apply_goal_chat_key(1, &mut draft, "escape", None, false, false, false),
            GoalChatKey::Cancel
        );
    }

    #[test]
    fn parse_wave_tag_extracts_wave_and_cleans_text() {
        assert_eq!(parse_wave_tag("[Wave 1] Build parser"), (Some(1), "Build parser"));
        assert_eq!(parse_wave_tag("  [W2]: Wire UI"), (Some(2), "Wire UI"));
        assert_eq!(parse_wave_tag("[wave 3] - Verify"), (Some(3), "Verify"));
        assert_eq!(parse_wave_tag("[Wave 0] Zero clamps to 1"), (Some(1), "Zero clamps to 1"));
        assert_eq!(parse_wave_tag("[Next] Regular step"), (None, "[Next] Regular step"));
        assert_eq!(parse_wave_tag("Plain step"), (None, "Plain step"));
    }

    #[test]
    fn build_batch_draft_preserves_waves_from_proposals() {
        let p1 = GoalProposal {
            id: 1,
            session: "sess-1".into(),
            title: "[Wave 1] Task A".into(),
            text: "[Wave 1] Task A".into(),
            ..Default::default()
        };
        let p2 = GoalProposal {
            id: 2,
            session: "sess-1".into(),
            title: "[W2] Task B".into(),
            text: "[W2] Task B".into(),
            ..Default::default()
        };
        let p3 = GoalProposal {
            id: 3,
            session: "sess-1".into(),
            title: "[Next] Task C".into(),
            text: "[Next] Task C".into(),
            ..Default::default()
        };
        let draft = build_batch_draft_from_proposals(64, None, &[&p1, &p2, &p3]);
        assert_eq!(draft.tasks.len(), 3);
        assert_eq!(draft.tasks[0].wave, 1);
        assert_eq!(draft.tasks[0].title, "Task A");
        assert_eq!(draft.tasks[0].prompt, "Task A");
        assert_eq!(draft.tasks[1].wave, 2);
        assert_eq!(draft.tasks[1].title, "Task B");
        assert_eq!(draft.tasks[1].prompt, "Task B");
        assert_eq!(draft.tasks[2].wave, 1);
    }

    #[test]
    fn batch_draft_titles_come_from_each_step_not_the_session() {
        let session_title = "goal: fixes in relie
Yes — both have FP16 builds";
        let mk = |id, text: &str| GoalProposal {
            id,
            session: "sess-1".into(),
            title: session_title.into(),
            text: text.into(),
            ..Default::default()
        };
        let p1 = mk(1, "[Wave 1] [Immediate] Add FP16 Parakeet model. Swap the ONNX file in models.rs.");
        let p2 = mk(2, "- [Wave 2] Benchmark Kokoro FP16 vs FP32");
        let draft = build_batch_draft_from_proposals(67, None, &[&p1, &p2]);
        assert_eq!(draft.tasks[0].title, "Add FP16 Parakeet model. Swap the ONNX file in models.rs.");
        assert_eq!(draft.tasks[1].title, "Benchmark Kokoro FP16 vs FP32");
        assert_eq!(draft.tasks[1].wave, 2);
    }

    #[test]
    fn step_summary_splits_long_first_line_at_sentence() {
        let long = format!("Fix the header. {}", "x ".repeat(100));
        let (head, detail) = step_summary(&format!("[Next] {long}
second line"));
        assert_eq!(head, "Fix the header.");
        assert!(detail.starts_with("x x"));
        assert!(detail.ends_with("second line"));
        assert_eq!(step_summary("").0, "");
    }

    #[test]
    fn should_offer_batch_run_for_single_wave_step_or_multiple_steps() {
        let wave_step = GoalProposal {
            id: 1,
            session: "sess-1".into(),
            title: String::new(),
            text: "[Wave 2] Wire ops_panel into ops_view.rs".into(),
            ..Default::default()
        };
        let plain_step = GoalProposal {
            id: 2,
            session: "sess-1".into(),
            title: String::new(),
            text: "Plain single step".into(),
            ..Default::default()
        };
        assert!(!should_offer_batch_run(&[]));
        assert!(!should_offer_batch_run(&[&plain_step]));
        assert!(should_offer_batch_run(&[&wave_step]));
        assert!(should_offer_batch_run(&[&plain_step, &plain_step]));
    }

    #[test]
    fn visible_step_proposals_hides_items_already_in_open_batch_draft() {
        let p1 = GoalProposal {
            id: 10,
            session: "sess-1".into(),
            title: "Step 1".into(),
            text: "[Wave 1] Step 1".into(),
            ..Default::default()
        };
        let p2 = GoalProposal {
            id: 11,
            session: "sess-1".into(),
            title: "Step 2".into(),
            text: "[Wave 2] Step 2".into(),
            ..Default::default()
        };
        let p3 = GoalProposal {
            id: 12,
            session: "sess-1".into(),
            title: "Step 3".into(),
            text: "New step arrived later".into(),
            ..Default::default()
        };
        let draft = build_batch_draft_from_proposals(83, None, &[&p1, &p2]);
        assert_eq!(visible_step_proposals(&[&p1, &p2], None).len(), 2);
        assert!(visible_step_proposals(&[&p1, &p2], Some(&draft)).is_empty());
        let extra = visible_step_proposals(&[&p1, &p2, &p3], Some(&draft));
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].id, 12);
    }
}
