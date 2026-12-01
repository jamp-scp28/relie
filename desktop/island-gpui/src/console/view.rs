//! Root GPUI view (`ConsoleView`) for the native Brain Console window.
//!
//! The shell owns everything around the routed panel:
//! - two separate panels behind a Workspace / Sessions switch: the Workspace sidebar lists every
//!   [`ConsoleTab`] grouped by [`HubGroup`] (with `Ctrl+N` hints and hub badges); the Sessions &
//!   Goals sidebar lists open sessions (live first) and open goals (needing you first). Back/Esc
//!   never crosses from one panel into the other;
//! - a typed session composer (Enter sends or redirects, Shift/Ctrl+Enter newline, Ctrl+V paste);
//! - a header with back navigation, the current title, refresh and hide controls;
//! - keyboard shortcuts (`Esc` back/hide, `Ctrl+1..9`/`Ctrl+0` jump to a hub, `Ctrl+Tab` cycle hubs,
//!   `Ctrl+G` jump from a session to its goal, `Ctrl+R` refresh, `H` (or `Ctrl+H` while typing)
//!   home: close every open view at once and land back on the ring);
//! - a bottom-right toast stack fed by [`ConsoleCommand::SetToast`] that auto-dismisses.
//!
//! The routed body comes from [`session::render`], [`hubs_work::render_work_hub`],
//! [`hubs_system::render_system_hub`] and the `settings::render_*` panels.
//!
//! Panels emit through [`ConsoleView::sink`], which is an internal channel: the view handles
//! [`ConsoleEvent::TargetChanged`] locally (so in-panel links navigate instantly) and then forwards
//! every event unchanged to the host's event channel.

use crate::console::file_preview::{self, FilePreviewState};
use crate::console::hubs_system::{self, render_system_hub};
use crate::console::notes;
use crate::console::hubs_work::{self, render_work_hub_with_preview, FilePreviewHandler};
use crate::console::model::{
    ConsoleCommand, ConsoleDictation, ConsoleEffect, ConsoleEvent, ConsoleModel, ConsoleSink,
    ConsoleTab, ConsoleTarget, GoalKind, GoalUiAction, HubGroup, PasteTarget, ToastKind,
};
use crate::console::session::{self, ComposerKey, GoalChatKey};
use crate::console::settings::{self, render_settings_panel, render_setup_wizard};
use crate::{selectable, win32, DICTATION_HOLD};
use async_channel::{Receiver, Sender};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClickEvent, ClipboardItem, Context, FocusHandle,
    FontWeight, Hsla, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ScrollHandle, SharedString, Subscription, Task, Window,
};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

// ───────────────────────────── palette ─────────────────────────────

const BG_ROOT: u32 = 0x0B1120;
const BG_SIDEBAR: u32 = 0x0F172A;
const BG_HEADER: u32 = 0x0F172A;
const BORDER: u32 = 0x1E293B;
const TEXT_BODY: u32 = 0xE2E8F0;
const TEXT_MUTED: u32 = 0x94A3B8;
const TEXT_DIM: u32 = 0x64748B;
const ACCENT_SKY: u32 = 0x38BDF8;
const ACCENT_GREEN: u32 = 0x34D399;
const ACCENT_RED: u32 = 0xF87171;
const ACCENT_AMBER: u32 = 0xFBBF24;

const SIDEBAR_W: f32 = 212.0;
const HEADER_H: f32 = 46.0;
/// Max toasts kept on screen; older ones are dropped first.
const MAX_TOASTS: usize = 4;
/// Max sessions / goals listed (each) in the Sessions & Goals sidebar.
const MAX_WORK_ROWS: usize = 40;

fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a.clamp(0.0, 1.0);
    c
}

fn group_label(group: HubGroup) -> &'static str {
    match group {
        HubGroup::Work => "Work",
        HubGroup::System => "System",
        HubGroup::Settings => "Settings",
    }
}

fn toast_accent(kind: ToastKind) -> u32 {
    match kind {
        ToastKind::Info => ACCENT_SKY,
        ToastKind::Success => ACCENT_GREEN,
        ToastKind::Error => ACCENT_RED,
    }
}

fn toast_ttl(kind: ToastKind) -> Duration {
    match kind {
        ToastKind::Error => Duration::from_secs(8),
        _ => Duration::from_secs(4),
    }
}

/// Short sidebar/header glyph per tab (plain text: no icon font dependency).
fn tab_glyph(tab: ConsoleTab) -> &'static str {
    match tab {
        ConsoleTab::Projects => "▦",
        ConsoleTab::Jobs => "⏱",
        ConsoleTab::Launchpad => "➚",
        ConsoleTab::Plugins => "⧉",
        ConsoleTab::Mcps => "⇄",
        ConsoleTab::Library => "▤",
        ConsoleTab::Links => "⛓",
        ConsoleTab::History => "↺",
        ConsoleTab::Learn => "✎",
        ConsoleTab::Routines => "↻",
        ConsoleTab::Memories => "◈",
        ConsoleTab::Notes => "✐",
        ConsoleTab::Settings => "⚙",
        ConsoleTab::CoreBrain => "◉",
    }
}

/// Keyboard action resolved from a key press (pure, unit-tested).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ShellKey {
    Back,
    SelectTab(ConsoleTab),
    StepTab(isize),
    JumpToGoal,
    Refresh,
    /// Close the whole Console (drawer or sessions, whatever back stack) and return to the ring.
    Home,
}

/// `Ctrl+N` opens the Notes hub (new note).
pub fn is_notes_key(key: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
    ctrl && !alt && !shift && key.eq_ignore_ascii_case("n")
}

fn resolve_shell_key(key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<ShellKey> {
    if alt {
        return None;
    }
    if !ctrl {
        return match key {
            "escape" => Some(ShellKey::Back),
            "h" if !shift => Some(ShellKey::Home),
            _ => None,
        };
    }
    match key {
        "h" if !shift => Some(ShellKey::Home),
        "tab" => Some(ShellKey::StepTab(if shift { -1 } else { 1 })),
        "g" if !shift => Some(ShellKey::JumpToGoal),
        "r" if !shift => Some(ShellKey::Refresh),
        k if !shift && k.len() == 1 => {
            let ch = k.chars().next()?;
            ConsoleTab::from_shortcut(ch).map(ShellKey::SelectTab)
        }
        _ => None,
    }
}

/// The Console is two separate panels sharing one modal: the workspace hubs (projects, jobs,
/// settings...) and the sessions & goals the agents work on. Each has its own sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsoleMode {
    Hubs,
    Work,
}

fn mode_of(target: &ConsoleTarget) -> ConsoleMode {
    match target {
        ConsoleTarget::Session(_) | ConsoleTarget::Goal(_) => ConsoleMode::Work,
        ConsoleTarget::Hub(_) | ConsoleTarget::Setup => ConsoleMode::Hubs,
    }
}

/// Computes the next sidebar goal scope on a target change.
///
/// Opening a goal scopes the sidebar to that goal. Opening a session never auto-scopes when the
/// sidebar is unfiltered; if the sidebar is already scoped to a goal, navigating to a session
/// belonging to that same goal preserves the scope and navigating to any other session clears it.
fn next_scoped_goal(
    current_scope: Option<i64>,
    target: &ConsoleTarget,
    session_goal_id: Option<i64>,
    session_in_scoped_goal: bool,
) -> Option<i64> {
    match target {
        ConsoleTarget::Goal(gid) => Some(*gid),
        ConsoleTarget::Session(_) => match current_scope {
            Some(scoped) if session_goal_id == Some(scoped) || session_in_scoped_goal => {
                Some(scoped)
            }
            _ => None,
        },
        ConsoleTarget::Hub(_) | ConsoleTarget::Setup => None,
    }
}

// ───────────────────────────── options ─────────────────────────────

/// Window configuration for spawning the Brain Console.
#[derive(Debug, Clone)]
pub struct ConsoleOptions {
    pub start_visible: bool,
    pub width: f32,
    pub height: f32,
    pub initial_target: ConsoleTarget,
}

impl Default for ConsoleOptions {
    fn default() -> Self {
        Self {
            start_visible: false,
            width: 1040.0,
            height: 760.0,
            initial_target: ConsoleTarget::default(),
        }
    }
}

// ───────────────────────────── view ─────────────────────────────

#[derive(Debug, Clone)]
struct ToastEntry {
    id: u64,
    kind: ToastKind,
    text: SharedString,
}

fn is_dictation_key(ks: &Keystroke) -> bool {
    ks.modifiers.control && !ks.modifiers.alt && ks.key.eq_ignore_ascii_case("d")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkAction {
    OpenExternalUrl(String),
    PreviewFile(PathBuf),
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &input[i + 1..i + 3];
            if let Ok(val) = u8::from_str_radix(hex, 16) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Classifies a clicked chat link into either an external URL (opened in the OS browser)
/// or a local file path (opened in the native GPUI file preview modal).
pub(crate) fn classify_chat_link(raw_url: &str, workspace: Option<&Path>) -> Option<LinkAction> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
    {
        return Some(LinkAction::OpenExternalUrl(trimmed.to_string()));
    }
    if lower.starts_with("file://") {
        let mut rest = &trimmed[7..];
        if let Some(after_local) = rest
            .strip_prefix("localhost/")
            .or_else(|| rest.strip_prefix("LOCALHOST/"))
        {
            rest = &rest[rest.len() - after_local.len() - 1..];
        }
        let no_frag = rest.split(['#', '?']).next().unwrap_or(rest);
        let decoded = percent_decode_path(no_frag);
        let bytes = decoded.as_bytes();
        // Strip leading slash before Windows drive letter: `/C:/foo` -> `C:/foo`.
        let normalized = if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            &decoded[1..]
        } else {
            decoded.as_str()
        };
        if normalized.is_empty() {
            return None;
        }
        return Some(LinkAction::PreviewFile(PathBuf::from(normalized)));
    }

    let clean = trimmed.split('#').next().unwrap_or(trimmed).trim();
    if clean.is_empty() {
        return None;
    }
    let candidate = Path::new(clean);
    if candidate.is_absolute() {
        return Some(LinkAction::PreviewFile(candidate.to_path_buf()));
    }
    if let Some(ws) = workspace {
        let direct = ws.join(clean);
        if direct.exists() {
            return Some(LinkAction::PreviewFile(direct));
        }
        let in_library = ws.join("library").join(clean);
        if in_library.exists() {
            return Some(LinkAction::PreviewFile(in_library));
        }
        return Some(LinkAction::PreviewFile(direct));
    }
    Some(LinkAction::PreviewFile(candidate.to_path_buf()))
}

/// Resolves a Library document path (typically relative to `<workspace>/library/`) to a filesystem path.
pub(crate) fn resolve_library_file_path(workspace: Option<&Path>, raw_path: &str) -> PathBuf {
    let trimmed = raw_path.trim();
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return p.to_path_buf();
    }
    if let Some(ws) = workspace {
        let rel = trimmed.trim_start_matches(['/', '\\']);
        let direct = ws.join(rel);
        if direct.exists() {
            return direct;
        }
        return ws.join("library").join(rel);
    }
    p.to_path_buf()
}

/// Root GPUI view for the native Brain Console. It has no window of its own: the Ops radar
/// window hosts it as a modal layer (see `OpsView`), showing it while `model.visible`.
pub struct ConsoleView {
    pub model: ConsoleModel,
    /// Sink handed to every panel. Events land on an internal channel, are handled locally where
    /// relevant (`TargetChanged`), then forwarded to the host.
    pub sink: ConsoleSink,
    /// Direct line to the host's event channel (window lifecycle events).
    host: ConsoleSink,
    focus: FocusHandle,
    composer_focus: FocusHandle,
    goal_chat_focus: FocusHandle,
    session_scroll: ScrollHandle,
    wants_focus: bool,
    wants_composer_focus: bool,
    wants_goal_chat_focus: bool,
    pending_scroll_to_bottom: bool,
    dictation_down: Option<Instant>,
    /// Quick chat opened on a goal: open its new-chat draft once the goal detail arrives.
    compact_goal_chat_pending: bool,
    /// Native modal previewer state for Library documents and clicked chat file links.
    file_preview: FilePreviewState,
    toasts: Vec<ToastEntry>,
    next_toast_id: u64,
    /// Last hub shown, so switching back from Sessions & Goals lands where the user was.
    last_hub: ConsoleTarget,
    /// Last session/goal shown, so switching back from the hubs reopens it.
    last_work: Option<ConsoleTarget>,
    /// When the user opens a goal, scopes the sidebar to that goal and its linked sessions.
    /// Clicking a session from the unfiltered list never auto-scopes; browsing a goal's linked
    /// sessions preserves the scope until the user clicks "All Sessions & Goals" or navigates away.
    scoped_goal_id: Option<i64>,
    /// Incremented on every explicit `ConsoleEffect::Show` so the hosting Ops window re-raises
    /// and focuses itself even when the Console layer was already open behind another app.
    show_seq: u64,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl ConsoleView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        commands: Receiver<ConsoleCommand>,
        events: Sender<ConsoleEvent>,
        initial_target: ConsoleTarget,
        visible: bool,
    ) -> Self {
        let mut model = ConsoleModel::new(visible);
        let initial_is_session = matches!(&initial_target, ConsoleTarget::Session(_));
        model.navigate(initial_target);
        let host = ConsoleSink::new(events);
        let (sink, panel_events) = ConsoleSink::channel();

        // Ready carries the hosting (Ops) window's handle.
        let hwnd = win32::hwnd_of(window).map(|h| h.as_isize()).unwrap_or(0);
        host.emit(ConsoleEvent::Ready { hwnd });

        let command_loop = cx.spawn_in(window, async move |this, cx| {
            while let Ok(cmd) = commands.recv().await {
                if this
                    .update_in(cx, |view, window, cx| view.handle_command(cmd, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        let event_loop = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = panel_events.recv().await {
                if this
                    .update_in(cx, |view, window, cx| view.handle_panel_event(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        let focus = cx.focus_handle();
        let composer_focus = cx.focus_handle();
        let goal_chat_focus = cx.focus_handle();
        let session_scroll = ScrollHandle::new();
        if initial_is_session {
            session_scroll.scroll_to_bottom();
        }

        let subs = vec![
            cx.on_focus(&composer_focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&composer_focus, window, |_, _, cx| cx.notify()),
            cx.on_focus(&goal_chat_focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&goal_chat_focus, window, |_, _, cx| cx.notify()),
        ];

        let scoped_goal_id = match &model.target {
            ConsoleTarget::Goal(gid) => Some(*gid),
            _ => None,
        };

        Self {
            model,
            sink,
            host,
            focus,
            composer_focus,
            goal_chat_focus,
            session_scroll,
            wants_focus: visible,
            wants_composer_focus: visible && initial_is_session,
            wants_goal_chat_focus: false,
            pending_scroll_to_bottom: initial_is_session,
            dictation_down: None,
            compact_goal_chat_pending: false,
            file_preview: FilePreviewState::default(),
            toasts: Vec::new(),
            next_toast_id: 1,
            last_hub: ConsoleTarget::default(),
            last_work: None,
            scoped_goal_id,
            show_seq: 0,
            _subs: subs,
            _tasks: vec![command_loop, event_loop],
        }
    }

    fn sync_scope_for_target(&mut self) {
        let (session_goal_id, session_in_scoped_goal) = match &self.model.target {
            ConsoleTarget::Session(sid) => {
                let goal_id = self
                    .model
                    .sessions
                    .get(sid)
                    .and_then(|s| s.goal_id)
                    .or_else(|| {
                        self.model
                            .session
                            .as_ref()
                            .filter(|d| d.session_id == *sid)
                            .and_then(|d| d.goal_id())
                    });
                let in_goal = self.scoped_goal_id.is_some_and(|scoped| {
                    self.model
                        .goal
                        .as_ref()
                        .filter(|g| g.goal_id == scoped)
                        .is_some_and(|g| g.sessions.iter().any(|s| s.id == *sid))
                });
                (goal_id, in_goal)
            }
            _ => (None, false),
        };
        self.scoped_goal_id = next_scoped_goal(
            self.scoped_goal_id,
            &self.model.target,
            session_goal_id,
            session_in_scoped_goal,
        );
    }

    fn is_goal_chat_open(&self) -> bool {
        matches!(
            self.model.target,
            ConsoleTarget::Goal(gid)
                if self
                    .model
                    .goal
                    .as_ref()
                    .is_some_and(|g| g.goal_id == gid && g.new_chat.is_some())
        )
    }

    fn is_session_open(&self) -> bool {
        matches!(
            &self.model.target,
            ConsoleTarget::Session(id)
                if self.model.session.as_ref().is_some_and(|s| s.session_id == *id)
        )
    }

    fn is_session_near_bottom(&self) -> bool {
        if self.pending_scroll_to_bottom {
            return true;
        }
        let max_y = self.session_scroll.max_offset().height;
        if max_y <= px(0.0) {
            return true;
        }
        (max_y + self.session_scroll.offset().y) <= px(80.0)
    }

    fn schedule_scroll_to_bottom(&mut self) {
        self.pending_scroll_to_bottom = true;
        self.session_scroll.scroll_to_bottom();
    }

    fn focus_active_target(&mut self, window: &mut Window) {
        if self.is_goal_chat_open() {
            self.wants_goal_chat_focus = true;
            window.focus(&self.goal_chat_focus);
        } else if self.is_session_open() {
            self.wants_composer_focus = true;
            window.focus(&self.composer_focus);
        } else {
            self.wants_focus = true;
            window.focus(&self.focus);
        }
    }

    /// Whether the hosting window should show the Console layer.
    pub fn is_open(&self) -> bool {
        self.model.visible
    }

    /// Whether the Console is the compact quick chat docked beside the Ops focus card.
    pub fn is_compact(&self) -> bool {
        self.model.visible && self.model.compact
    }

    /// Whether keyboard focus is inside the Console (its root, composer or goal chat).
    pub fn has_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
            || self.composer_focus.is_focused(window)
            || self.goal_chat_focus.is_focused(window)
    }

    /// Hands the keyboard to the quick chat's composer (or goal chat draft).
    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_active_target(window);
        cx.notify();
    }

    /// Grows the quick chat into the full modal Console on the same target.
    pub fn expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.model.compact {
            return;
        }
        self.model.compact = false;
        self.compact_goal_chat_pending = false;
        self.focus_active_target(window);
        cx.notify();
    }

    /// Opens the goal's new-chat draft for a quick chat on a goal, once its detail is loaded.
    fn open_pending_compact_goal_chat(&mut self, window: &mut Window) {
        if !self.compact_goal_chat_pending {
            return;
        }
        let ConsoleTarget::Goal(gid) = self.model.target else {
            self.compact_goal_chat_pending = false;
            return;
        };
        if !self.model.compact || !self.model.visible {
            self.compact_goal_chat_pending = false;
            return;
        }
        let Some(detail) = self.model.goal.as_ref().filter(|d| d.goal_id == gid && !d.loading) else {
            return;
        };
        self.compact_goal_chat_pending = false;
        if detail.new_chat.is_none() {
            let engine = session::default_goal_engine(&self.model, detail);
            self.model.apply_goal_ui(GoalUiAction::OpenChatDraft { engine });
        }
        self.wants_goal_chat_focus = true;
        window.focus(&self.goal_chat_focus);
    }

    /// Monotonic counter bumped on every explicit `Show`/`Open` command so the host window
    /// re-activates even when the Console was already open.
    pub fn show_seq(&self) -> u64 {
        self.show_seq
    }

    // ── host commands ──

    fn handle_command(&mut self, cmd: ConsoleCommand, window: &mut Window, cx: &mut Context<Self>) {
        let prev_visible = self.model.visible;
        let prev_target = self.model.target.clone();
        let prev_session_id = self.model.session.as_ref().map(|d| d.session_id.clone());
        let prev_loading = self.model.session.as_ref().is_some_and(|d| d.loading);
        let prev_turns = self.model.session.as_ref().map_or(0, |d| d.turns.len());
        let prev_running = self
            .model
            .session
            .as_ref()
            .is_some_and(|d| d.is_running());
        let prev_pending = self
            .model
            .session
            .as_ref()
            .is_some_and(|d| d.pending_prompt.is_some());
        let was_near_bottom = self.is_session_near_bottom();
        let is_activity_reset = matches!(
            &cmd,
            ConsoleCommand::SetSessionActivity { reset: true, .. }
        );
        let is_stream_update = matches!(
            &cmd,
            ConsoleCommand::AppendSessionLog { .. }
                | ConsoleCommand::SetSessionActivity { .. }
                | ConsoleCommand::SetSessionDetail { .. }
                | ConsoleCommand::UpsertSession(_)
                | ConsoleCommand::SetSessions(_)
        );
        let toast = match &cmd {
            ConsoleCommand::SetToast { kind, text } => Some((*kind, text.clone())),
            ConsoleCommand::ClearToast => {
                self.toasts.clear();
                None
            }
            _ => None,
        };
        if let ConsoleCommand::OpenCompact(target) = &cmd {
            self.compact_goal_chat_pending = matches!(target, ConsoleTarget::Goal(_));
        }
        let effect = self.model.apply(cmd);
        self.open_pending_compact_goal_chat(window);
        let target_changed = prev_target != self.model.target;
        if target_changed {
            selectable::clear(window, cx);
        }
        if !prev_visible && self.model.visible {
            self.scoped_goal_id = match &self.model.target {
                ConsoleTarget::Goal(gid) => Some(*gid),
                _ => None,
            };
        } else if target_changed {
            self.sync_scope_for_target();
        }
        if self.is_session_open() {
            if let Some(detail) = self.model.session.as_ref() {
                let entered_session = prev_target != self.model.target
                    || prev_session_id.as_deref() != Some(detail.session_id.as_str());
                let finished_initial_load = prev_loading && !detail.loading;
                let new_turns = detail.turns.len() > prev_turns;
                let started_turn = (!prev_running && detail.is_running())
                    || is_activity_reset
                    || (new_turns && prev_pending);
                if entered_session
                    || finished_initial_load
                    || started_turn
                    || (is_stream_update && (was_near_bottom || (new_turns && prev_turns == 0)))
                {
                    self.schedule_scroll_to_bottom();
                }
            }
        }
        match effect {
            ConsoleEffect::None => {
                if self.model.visible && self.is_session_open() {
                    let loaded_new_session = self
                        .model
                        .session
                        .as_ref()
                        .is_some_and(|d| prev_session_id.as_deref() != Some(d.session_id.as_str()));
                    if loaded_new_session {
                        self.focus_active_target(window);
                    }
                }
            }
            ConsoleEffect::Show => {
                self.show_seq = self.show_seq.wrapping_add(1);
                // Opened on Notes (Ctrl+N from the Ops view): land in the draft box, ready to type.
                if self.model.target == ConsoleTarget::Hub(ConsoleTab::Notes) {
                    notes::focus_draft();
                }
                self.focus_active_target(window);
                window.refresh();
                self.host.emit(ConsoleEvent::VisibilityChanged(true));
            }
            ConsoleEffect::Hide => {
                self.cancel_live_dictation();
                self.host.emit(ConsoleEvent::VisibilityChanged(false));
            }
            ConsoleEffect::Quit => {
                // The hosting window owns the lifetime; just close the layer.
                self.cancel_live_dictation();
                self.model.visible = false;
                self.host.emit(ConsoleEvent::Exited);
                cx.notify();
                return;
            }
        }
        if let Some((kind, text)) = toast {
            self.push_toast(kind, text, cx);
        }
        cx.notify();
    }

    fn cancel_live_dictation(&mut self) {
        self.dictation_down = None;
        if self.model.dictation != ConsoleDictation::Off {
            self.model.dictation = ConsoleDictation::Off;
            self.host.emit(ConsoleEvent::DictationCancel);
        }
    }

    // ── panel events ──

    fn handle_panel_event(&mut self, event: ConsoleEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Console-local session & goal view edits stay inside the Console.
        if let ConsoleEvent::SessionUi(action) = event {
            if self.model.apply_session_ui(action) {
                cx.notify();
            }
            return;
        }
        if let ConsoleEvent::GoalUi(action) = event {
            let opening_chat = matches!(action, GoalUiAction::OpenChatDraft { .. });
            let closing_chat = matches!(action, GoalUiAction::CancelChatDraft);
            if self.model.apply_goal_ui(action) {
                cx.notify();
            }
            if opening_chat {
                self.wants_goal_chat_focus = true;
                window.focus(&self.goal_chat_focus);
                cx.notify();
            } else if closing_chat {
                self.wants_goal_chat_focus = false;
                self.wants_focus = true;
                window.focus(&self.focus);
                cx.notify();
            }
            return;
        }
        if let ConsoleEvent::StartGoalChat { goal_id, .. } = &event {
            if let Some(detail) = self.model.goal.as_mut().filter(|d| d.goal_id == *goal_id) {
                detail.new_chat = None;
                self.wants_goal_chat_focus = false;
                self.wants_focus = true;
                window.focus(&self.focus);
                cx.notify();
            }
        }
        if let ConsoleEvent::LaunchBatch(draft) = &event {
            if let Some(gid) = draft.goal_id {
                if let Some(detail) = self.model.goal.as_mut().filter(|d| d.goal_id == gid) {
                    detail.batch_draft = None;
                    cx.notify();
                }
            }
        }
        // A sent message leaves the composer and shows as the pending turn until the bridge
        // returns the refreshed transcript.
        if let ConsoleEvent::SendMessage { session_id, prompt, queue, .. } = &event {
            if let Some(detail) = self.model.session.as_mut().filter(|d| d.session_id == *session_id) {
                if detail.composer.trim() == prompt.as_str() {
                    detail.composer.clear();
                }
                if !*queue || !detail.is_running() {
                    detail.pending_prompt = Some(prompt.clone());
                    detail.activity_bullets.clear();
                    detail.files_changed.clear();
                    detail.active_step = None;
                    detail.logs.clear();
                    self.schedule_scroll_to_bottom();
                }
                cx.notify();
            }
        }
        if let ConsoleEvent::TargetChanged(target) = &event {
            if self.model.target != *target {
                self.model.navigate(target.clone());
                self.sync_scope_for_target();
                if matches!(self.model.target, ConsoleTarget::Session(_)) {
                    self.schedule_scroll_to_bottom();
                }
                self.focus_active_target(window);
                cx.notify();
            }
        }
        self.host.emit(event);
    }

    // ── navigation ──

    /// Navigates locally and tells the host so it can load data for the new target.
    /// Shows the Notes hub with the draft box focused (the quick chat grows into the full Console).
    fn open_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.compact {
            self.expand(window, cx);
        }
        notes::focus_draft();
        self.go_to(ConsoleTarget::Hub(ConsoleTab::Notes), window, cx);
        window.refresh();
        cx.notify();
    }

    fn go_to(&mut self, target: ConsoleTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.target == target {
            if let ConsoleTarget::Goal(gid) = target {
                if self.scoped_goal_id != Some(gid) {
                    self.scoped_goal_id = Some(gid);
                    cx.notify();
                }
            }
            return;
        }
        match &target {
            ConsoleTarget::Hub(tab) => self.model.select_tab(*tab),
            _ => self.model.navigate(target.clone()),
        }
        self.sync_scope_for_target();
        if matches!(self.model.target, ConsoleTarget::Session(_)) {
            self.schedule_scroll_to_bottom();
        }
        self.host.emit(ConsoleEvent::TargetChanged(target));
        self.focus_active_target(window);
        cx.notify();
    }

    /// Esc / back button: pop the return target, else leave a detail view for its hub, else hide.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.back_stays_in_mode() {
            self.hide(cx);
            return;
        }
        if self.model.go_back() {
            self.sync_scope_for_target();
            if matches!(self.model.target, ConsoleTarget::Session(_)) {
                self.schedule_scroll_to_bottom();
            }
            self.focus_active_target(window);
            self.host
                .emit(ConsoleEvent::TargetChanged(self.model.target.clone()));
            cx.notify();
            return;
        }
        if !matches!(self.model.target, ConsoleTarget::Hub(_)) {
            self.go_to(ConsoleTarget::default(), window, cx);
            return;
        }
        self.hide(cx);
    }

    /// Whether Back/Esc has somewhere to go inside the current panel. The Sessions & Goals panel
    /// never steps back into a hub (that is the other panel); it closes instead.
    fn back_stays_in_mode(&self) -> bool {
        match mode_of(&self.model.target) {
            ConsoleMode::Hubs => true,
            ConsoleMode::Work => self
                .model
                .return_target
                .as_ref()
                .is_some_and(|t| mode_of(t) == ConsoleMode::Work),
        }
    }

    /// Switches between the two panels, reopening whatever was last shown in the other one.
    fn switch_mode(&mut self, mode: ConsoleMode, window: &mut Window, cx: &mut Context<Self>) {
        if mode_of(&self.model.target) == mode {
            return;
        }
        let target = match mode {
            ConsoleMode::Hubs => Some(self.last_hub.clone()),
            ConsoleMode::Work => self
                .last_work
                .clone()
                .filter(|t| match t {
                    ConsoleTarget::Session(id) => self.model.sessions.contains_key(id),
                    ConsoleTarget::Goal(id) => self.model.goals.contains_key(id),
                    _ => false,
                })
                .or_else(|| self.first_work_target()),
        };
        match target {
            Some(t) => {
                // Entering a panel starts a fresh back stack: no hops across panels.
                self.go_to(t, window, cx);
                self.model.return_target = None;
            }
            None => self.push_toast(ToastKind::Info, "No sessions or goals yet.".into(), cx),
        }
    }

    /// Running session first, then any open session, then goals needing attention, then any goal.
    fn first_work_target(&self) -> Option<ConsoleTarget> {
        let mut sessions: Vec<_> = self.model.sessions.values().filter(|s| !s.is_closed()).collect();
        sessions.sort_by(|a, b| {
            b.is_running()
                .cmp(&a.is_running())
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        if let Some(s) = sessions.first() {
            return Some(ConsoleTarget::Session(s.id.clone()));
        }
        let mut goals: Vec<_> = self
            .model
            .goals
            .values()
            .filter(|g| !g.status.is_closed() && g.kind == GoalKind::Goal)
            .collect();
        goals.sort_by_key(|g| (!g.status.needs_attention(), std::cmp::Reverse(g.id)));
        goals.first().map(|g| ConsoleTarget::Goal(g.id))
    }

    /// `H`: drop the whole back stack and close the Console, straight back to the ring.
    fn go_home(&mut self, cx: &mut Context<Self>) {
        self.model.return_target = None;
        self.hide(cx);
    }

    /// Closes the Console layer (Esc on a hub, the close button, a click on the backdrop).
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        if !self.model.visible {
            return;
        }
        self.cancel_live_dictation();
        self.model.visible = false;
        self.model.compact = false;
        self.compact_goal_chat_pending = false;
        self.host.emit(ConsoleEvent::VisibilityChanged(false));
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.host
            .emit(ConsoleEvent::RefreshRequested(self.model.target.clone()));
        cx.notify();
    }

    // ── toasts ──

    fn push_toast(&mut self, kind: ToastKind, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        // Collapse identical consecutive toasts instead of stacking duplicates.
        if self
            .toasts
            .last()
            .is_some_and(|t| t.kind == kind && t.text.as_ref() == text)
        {
            return;
        }
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(ToastEntry {
            id,
            kind,
            text: text.into(),
        });
        if self.toasts.len() > MAX_TOASTS {
            let excess = self.toasts.len() - MAX_TOASTS;
            self.toasts.drain(..excess);
        }
        let ttl = toast_ttl(kind);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ttl).await;
            let _ = this.update(cx, |view, cx| view.dismiss_toast(id, cx));
        })
        .detach();
    }

    fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let before = self.toasts.len();
        self.toasts.retain(|t| t.id != id);
        if self.toasts.len() != before {
            if self.toasts.is_empty() {
                self.model.toast = None;
            }
            cx.notify();
        }
    }

    // ── keyboard ──

    fn handle_prompt_clipboard_paste(
        &mut self,
        target: PasteTarget,
        current_chars: usize,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let item = cx.read_from_clipboard();
        if let Some(img) = crate::extract_clipboard_image(item.as_ref()) {
            self.host.emit(ConsoleEvent::PasteImage {
                target,
                mime: img.mime,
                bytes: img.bytes,
            });
            self.push_toast(ToastKind::Info, "Attaching image…".to_string(), cx);
            return None;
        }
        let text = item.and_then(|i| i.text())?;
        if super::model::should_offload_paste(current_chars, &text) {
            self.host.emit(ConsoleEvent::PasteText { target, text });
            self.push_toast(ToastKind::Info, "Attaching pasted text…".to_string(), cx);
            return None;
        }
        Some(text)
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if ev.is_held && is_dictation_key(ks) {
            cx.stop_propagation();
            return;
        }
        let m = &ks.modifiers;
        let key = ks.key.to_ascii_lowercase();

        if key == "escape" && self.model.dictation == ConsoleDictation::Recording {
            self.cancel_live_dictation();
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if key == "escape" && !m.control && !m.alt && !m.shift && selectable::clear(window, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if self.file_preview.is_open()
            && key == "escape"
            && !m.control
            && !m.alt
            && !m.shift
        {
            self.file_preview.close();
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Quick chat: Esc closes it (no back-stack), Ctrl+E grows it into the full Console.
        if self.model.compact && !m.alt && !m.shift {
            if key == "escape" && !m.control {
                self.hide(cx);
                cx.stop_propagation();
                return;
            }
            if key == "e" && m.control {
                self.expand(window, cx);
                cx.stop_propagation();
                return;
            }
        }

        if m.control && !m.alt && !m.shift && key == "c" {
            if let Some(text) = selectable::selected_text(window, cx) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.push_toast(ToastKind::Info, "Copied to clipboard".to_string(), cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        if is_dictation_key(ks) {
            if let ConsoleTarget::Goal(gid) = self.model.target {
                let open_engine = self
                    .model
                    .goal
                    .as_ref()
                    .filter(|d| d.goal_id == gid && d.new_chat.is_none())
                    .map(|detail| session::default_goal_engine(&self.model, detail));
                if let Some(engine) = open_engine {
                    self.model.apply_goal_ui(GoalUiAction::OpenChatDraft { engine });
                    self.wants_goal_chat_focus = true;
                    window.focus(&self.goal_chat_focus);
                }
            }
            self.dictation_down = Some(Instant::now());
            self.host.emit(ConsoleEvent::DictationToggle);
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Ctrl+N: jump to the Notes hub with the new-note box focused, from anywhere in the Console.
        if is_notes_key(&key, m.control, m.alt, m.shift) {
            self.open_notes(window, cx);
            cx.stop_propagation();
            return;
        }

        // The session composer gets first pick of typing keys; shell chords fall through.
        if let ConsoleTarget::Session(id) = &self.model.target {
            let id = id.clone();
            let running = self.model.sessions.get(&id).is_some_and(|s| s.is_running())
                || self
                    .model
                    .session
                    .as_ref()
                    .and_then(|d| d.session.as_ref())
                    .is_some_and(|s| s.id == id && s.is_running());
            if let Some(detail) = self.model.session.as_mut().filter(|d| d.session_id == id) {
                match session::apply_composer_key(
                    &mut detail.composer,
                    &key,
                    ks.key_char.as_deref(),
                    m.control,
                    m.alt,
                    m.shift,
                ) {
                    ComposerKey::Ignored => {}
                    ComposerKey::Edited => {
                        selectable::clear(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    ComposerKey::Copy(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.push_toast(ToastKind::Info, "Copied to clipboard".to_string(), cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    ComposerKey::Cut(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    ComposerKey::Paste => {
                        let current_chars = detail.composer.as_str().chars().count();
                        if let Some(text) = self.handle_prompt_clipboard_paste(
                            PasteTarget::Session(id.clone()),
                            current_chars,
                            cx,
                        ) {
                            if let Some(detail) =
                                self.model.session.as_mut().filter(|d| d.session_id == id)
                            {
                                detail.composer.insert_str(
                                    &text,
                                    crate::text_input::TextKeyConfig::chat(),
                                );
                            }
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    ComposerKey::Submit => {
                        cx.stop_propagation();
                        if let Some(ev) = session::build_composer_event(
                            &id,
                            detail.composer.as_str(),
                            running,
                            false,
                        ) {
                            // Through the panel sink so the draft clears exactly like a button send.
                            self.sink.emit(ev);
                        }
                        return;
                    }
                }
            }
        }

        // An open New Chat form (or model dropdown) on a goal gets first pick of typing keys.
        if let ConsoleTarget::Goal(gid) = self.model.target {
            if key == "escape"
                && self
                    .model
                    .goal
                    .as_ref()
                    .is_some_and(|d| d.goal_id == gid && d.open_model_dropdown.is_some())
            {
                self.sink.emit(ConsoleEvent::GoalUi(GoalUiAction::CloseModelDropdown));
                cx.stop_propagation();
                return;
            }
            if let Some(draft) = self
                .model
                .goal
                .as_mut()
                .filter(|d| d.goal_id == gid)
                .and_then(|d| d.new_chat.as_mut())
            {
                match session::apply_goal_chat_key(
                    gid,
                    draft,
                    &key,
                    ks.key_char.as_deref(),
                    m.control,
                    m.alt,
                    m.shift,
                ) {
                    GoalChatKey::Ignored => {}
                    GoalChatKey::Edited => {
                        selectable::clear(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    GoalChatKey::Copy(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.push_toast(ToastKind::Info, "Copied to clipboard".to_string(), cx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    GoalChatKey::Cut(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    GoalChatKey::Paste => {
                        let current_chars = draft.text.as_str().chars().count();
                        if let Some(text) = self.handle_prompt_clipboard_paste(
                            PasteTarget::GoalChat(gid),
                            current_chars,
                            cx,
                        ) {
                            if let Some(draft) = self
                                .model
                                .goal
                                .as_mut()
                                .filter(|d| d.goal_id == gid)
                                .and_then(|d| d.new_chat.as_mut())
                            {
                                draft.text.insert_str(
                                    &text,
                                    crate::text_input::TextKeyConfig::chat(),
                                );
                            }
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    GoalChatKey::Cancel => {
                        cx.stop_propagation();
                        self.sink.emit(ConsoleEvent::GoalUi(GoalUiAction::CancelChatDraft));
                        return;
                    }
                    GoalChatKey::Start(ev) => {
                        cx.stop_propagation();
                        self.sink.emit(ev);
                        return;
                    }
                }
            }
        }

        // Hub-local keyboard handling (modals, lists, settings) gets first pick, so Esc closes
        // dialogs/dropdowns before it navigates back.
        match self.model.target {
            ConsoleTarget::Hub(ConsoleTab::Settings) | ConsoleTarget::Setup => {
                if m.control && !m.alt && !m.shift && key == "v" {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        if settings::paste_text(&text, &self.model) {
                            cx.stop_propagation();
                            window.refresh();
                            return;
                        }
                    }
                }
                if settings::handle_key(
                    &ks.key,
                    ks.key_char.as_deref(),
                    m.control,
                    m.alt,
                    m.shift,
                    &self.model,
                    &self.sink,
                ) {
                    if let Some(clip) = settings::take_clipboard() {
                        cx.write_to_clipboard(ClipboardItem::new_string(clip));
                    }
                    cx.stop_propagation();
                    window.refresh();
                    return;
                }
            }
            ConsoleTarget::Hub(ConsoleTab::Notes) => {
                if m.control && !m.alt && !m.shift && key == "v" {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        if notes::paste_text(&text) {
                            cx.stop_propagation();
                            window.refresh();
                            return;
                        }
                    }
                }
                if notes::handle_key(
                    &ks.key,
                    ks.key_char.as_deref(),
                    m.control,
                    m.alt,
                    m.shift,
                    &self.sink,
                ) {
                    if let Some(clip) = notes::take_clipboard() {
                        cx.write_to_clipboard(ClipboardItem::new_string(clip));
                    }
                    cx.stop_propagation();
                    window.refresh();
                    return;
                }
            }
            ConsoleTarget::Hub(tab) if hubs_system::handles_tab(tab) => {
                if m.control && !m.alt && !m.shift && key == "v" {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        if hubs_system::paste_text(tab, &text) {
                            cx.stop_propagation();
                            window.refresh();
                            return;
                        }
                    }
                }
                if hubs_system::handle_key(
                    tab,
                    &ks.key,
                    ks.key_char.as_deref(),
                    m.control,
                    m.alt,
                    m.shift,
                    &self.model,
                    &self.sink,
                ) {
                    if let Some(clip) = hubs_system::take_clipboard() {
                        cx.write_to_clipboard(ClipboardItem::new_string(clip));
                    }
                    cx.stop_propagation();
                    window.refresh();
                    return;
                }
            }
            ConsoleTarget::Hub(tab) if hubs_work::handles_tab(tab) => {
                if m.control && !m.alt && !m.shift && key == "v" {
                    if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        if hubs_work::paste_text(tab, &text) {
                            cx.stop_propagation();
                            window.refresh();
                            return;
                        }
                    }
                }
                if hubs_work::handle_key(
                    tab,
                    &ks.key,
                    ks.key_char.as_deref(),
                    m.control,
                    m.alt,
                    m.shift,
                    &self.model,
                    &self.sink,
                ) {
                    if let Some(clip) = hubs_work::take_clipboard() {
                        cx.write_to_clipboard(ClipboardItem::new_string(clip));
                    }
                    cx.stop_propagation();
                    window.refresh();
                    return;
                }
            }
            _ => {}
        }

        let Some(action) = resolve_shell_key(&key, m.control, m.alt, m.shift) else {
            return;
        };
        cx.stop_propagation();
        match action {
            ShellKey::Back => self.go_back(window, cx),
            ShellKey::Home => self.go_home(cx),
            ShellKey::SelectTab(tab) => self.go_to(ConsoleTarget::Hub(tab), window, cx),
            ShellKey::StepTab(delta) => {
                let current = self.model.target.tab().unwrap_or_default();
                let next = if delta >= 0 { current.next() } else { current.prev() };
                self.go_to(ConsoleTarget::Hub(next), window, cx);
            }
            ShellKey::JumpToGoal => {
                if let Some(goal_id) = self.model.jump_session_to_goal() {
                    self.sync_scope_for_target();
                    self.focus_active_target(window);
                    self.host
                        .emit(ConsoleEvent::TargetChanged(ConsoleTarget::Goal(goal_id)));
                    cx.notify();
                }
            }
            ShellKey::Refresh => self.refresh(cx),
        }
    }

    fn on_key_up(&mut self, ev: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !ev.keystroke.key.eq_ignore_ascii_case("d") {
            return;
        }
        let Some(since) = self.dictation_down.take() else {
            return;
        };
        if since.elapsed() >= DICTATION_HOLD {
            self.host.emit(ConsoleEvent::DictationStop);
        }
        cx.stop_propagation();
    }

    // ── file preview & chat links ──

    fn workspace_root(&self) -> Option<PathBuf> {
        let ws = if !self.model.settings.workspace.trim().is_empty() {
            self.model.settings.workspace.trim()
        } else if !self.model.system.core.workspace.trim().is_empty() {
            self.model.system.core.workspace.trim()
        } else {
            return None;
        };
        Some(PathBuf::from(ws))
    }

    fn open_file_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.file_preview = FilePreviewState::open_path(path);
        cx.notify();
    }

    fn handle_chat_link(&mut self, raw_url: &str, cx: &mut Context<Self>) {
        let ws = self.workspace_root();
        match classify_chat_link(raw_url, ws.as_deref()) {
            Some(LinkAction::OpenExternalUrl(url)) => {
                if let Err(err) = file_preview::open_externally(Path::new(&url)) {
                    self.push_toast(ToastKind::Error, err, cx);
                    cx.notify();
                }
            }
            Some(LinkAction::PreviewFile(path)) => {
                self.open_file_preview(path, cx);
            }
            None => {}
        }
    }

    // ── rendering ──

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.model.target {
            ConsoleTarget::Session(_) | ConsoleTarget::Goal(_) => {
                let link_entity = cx.entity().downgrade();
                let on_link_click: selectable::LinkClickHandler =
                    Rc::new(move |url, _window, app| {
                        let url = url.to_string();
                        let _ = link_entity.update(app, |view, cx| {
                            view.handle_chat_link(&url, cx);
                        });
                    });
                session::render_with_focus(
                    &self.model,
                    &self.sink,
                    session::ComposerFocus {
                        composer: Some((&self.composer_focus, self.composer_focus.is_focused(window))),
                        goal_chat: Some((
                            &self.goal_chat_focus,
                            self.goal_chat_focus.is_focused(window),
                        )),
                        session_scroll: Some(&self.session_scroll),
                        on_link_click: Some(on_link_click),
                    },
                )
            }
            ConsoleTarget::Setup => render_setup_wizard(&self.model, &self.sink),
            ConsoleTarget::Hub(tab) => match tab.group() {
                HubGroup::Work => {
                    let preview_entity = cx.entity().downgrade();
                    let on_preview: FilePreviewHandler = Rc::new(move |rel_path, _window, app| {
                        let rel_path = rel_path.to_string();
                        let _ = preview_entity.update(app, |view, cx| {
                            let ws = view.workspace_root();
                            let path = resolve_library_file_path(ws.as_deref(), &rel_path);
                            view.open_file_preview(path, cx);
                        });
                    });
                    render_work_hub_with_preview(*tab, &self.model, &self.sink, Some(on_preview))
                }
                HubGroup::System => render_system_hub(*tab, &self.model, &self.sink),
                HubGroup::Settings => render_settings_panel(&self.model, &self.sink),
            },
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = mode_of(&self.model.target);
        let mut nav = div()
            .id("console-sidebar-nav")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(8.0))
            .pb(px(10.0));

        let scoped_gid = (mode == ConsoleMode::Work).then_some(self.scoped_goal_id).flatten();
        nav = match mode {
            ConsoleMode::Hubs => {
                let active_tab = self.model.target.tab();
                for group in [HubGroup::Work, HubGroup::System, HubGroup::Settings] {
                    nav = nav.child(section_label(group_label(group)));
                    for &tab in ConsoleTab::ALL.iter().filter(|t| t.group() == group) {
                        nav = nav.child(self.render_tab_row(tab, active_tab == Some(tab), cx));
                    }
                }
                nav
            }
            ConsoleMode::Work => match scoped_gid {
                Some(gid) => nav.child(self.render_scoped_goal_nav(gid, cx)),
                None => nav.child(self.render_work_nav(cx)),
            },
        };

        let setup_active = self.model.target == ConsoleTarget::Setup;
        let header_title: SharedString = match (mode, scoped_gid) {
            (ConsoleMode::Hubs, _) => "Workspace".into(),
            (ConsoleMode::Work, Some(gid)) => format!("Goal #{gid}").into(),
            (ConsoleMode::Work, None) => "Sessions & Goals".into(),
        };
        div()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(BG_SIDEBAR))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h(px(HEADER_H))
                    .flex_none()
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(rgb(match mode {
                                ConsoleMode::Hubs => ACCENT_SKY,
                                ConsoleMode::Work => ACCENT_GREEN,
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(header_title),
                    ),
            )
            .child(match scoped_gid {
                Some(_) => self.render_unscope_bar(cx).into_any_element(),
                None => self.render_mode_switch(mode, cx).into_any_element(),
            })
            .child(nav)
            .when(mode == ConsoleMode::Hubs, |s| {
                s.child(
                    div()
                        .flex_none()
                        .border_t_1()
                        .border_color(rgb(BORDER))
                        .p(px(8.0))
                        .child(
                            nav_row("console-nav-setup", 0)
                                .when(setup_active, |s| s.bg(alpha(ACCENT_SKY, 0.14)))
                                .child(glyph("✦", setup_active))
                                .child(div().flex_1().child("Setup Wizard"))
                                .on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                                    view.go_to(ConsoleTarget::Setup, window, cx)
                                })),
                        ),
                )
            })
    }

    fn render_unscope_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .mx(px(8.0))
            .mb(px(6.0))
            .child(
                div()
                    .id("console-unscope-goal")
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(alpha(TEXT_BODY, 0.04))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_size(px(11.5))
                    .text_color(rgb(TEXT_MUTED))
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(TEXT_BODY, 0.08)).text_color(rgb(TEXT_BODY)))
                    .child("‹ All Sessions & Goals")
                    .on_click(cx.listener(|view, _: &ClickEvent, _w, cx| {
                        view.scoped_goal_id = None;
                        cx.notify();
                    })),
            )
    }

    /// Goal-scoped sidebar: shows only the focused goal and its linked sessions (no Workspace or
    /// unrelated sessions/goals).
    fn render_scoped_goal_nav(&self, gid: i64, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap(px(2.0));
        let goal_summary = self
            .model
            .goals
            .get(&gid)
            .or_else(|| self.model.goal.as_ref().filter(|g| g.goal_id == gid).and_then(|g| g.goal.as_ref()));
        let goal_title = goal_summary
            .map(|g| format!("#{} {}", g.id, g.title))
            .unwrap_or_else(|| format!("Goal #{gid}"));
        let goal_accent = if goal_summary.is_some_and(|g| g.status.needs_attention()) {
            ACCENT_AMBER
        } else {
            ACCENT_SKY
        };
        let goal_target = ConsoleTarget::Goal(gid);
        let goal_active = self.model.target == goal_target;

        col = col
            .child(section_label("Goal"))
            .child(
                nav_row("console-scoped-goal", 0)
                    .when(goal_active, |r| r.bg(alpha(goal_accent, 0.14)).text_color(rgb(TEXT_BODY)))
                    .child(div().flex_none().size(px(6.0)).rounded_full().bg(rgb(goal_accent)))
                    .child(div().flex_1().truncate().text_size(px(12.0)).child(goal_title))
                    .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                        view.go_to(goal_target.clone(), window, cx)
                    })),
            );

        let mut linked: Vec<&crate::console::model::SessionSummary> = self
            .model
            .sessions
            .values()
            .filter(|s| !s.is_closed() && s.goal_id == Some(gid))
            .collect();
        if let Some(detail) = self.model.goal.as_ref().filter(|g| g.goal_id == gid) {
            for s in &detail.sessions {
                if !s.is_closed() && !linked.iter().any(|existing| existing.id == s.id) {
                    linked.push(s);
                }
            }
        }
        linked.sort_by(|a, b| {
            b.is_running()
                .cmp(&a.is_running())
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        linked.truncate(MAX_WORK_ROWS);

        let (live, idle): (Vec<_>, Vec<_>) = linked.into_iter().partition(|s| s.is_running());
        if live.is_empty() && idle.is_empty() {
            return col
                .child(section_label("Linked sessions"))
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(8.0))
                        .text_size(px(11.5))
                        .text_color(rgb(TEXT_DIM))
                        .child("No sessions in this goal yet."),
                )
                .into_any_element();
        }

        let mut row_ix = 0usize;
        for (label, list, accent) in [
            ("Running", &live, ACCENT_GREEN),
            ("Linked sessions", &idle, TEXT_DIM),
        ] {
            if list.is_empty() {
                continue;
            }
            col = col.child(section_label(label));
            for s in list.iter() {
                let target = ConsoleTarget::Session(s.id.clone());
                let active = self.model.target == target;
                let title = if s.title.trim().is_empty() {
                    s.id.clone()
                } else {
                    s.title.clone()
                };
                col = col.child(
                    nav_row("console-scoped-session", row_ix)
                        .when(active, |r| r.bg(alpha(ACCENT_GREEN, 0.14)).text_color(rgb(TEXT_BODY)))
                        .child(div().flex_none().size(px(6.0)).rounded_full().bg(rgb(accent)))
                        .child(div().flex_1().truncate().text_size(px(12.0)).child(title))
                        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                            view.go_to(target.clone(), window, cx)
                        })),
                );
                row_ix += 1;
            }
        }
        col.into_any_element()
    }

    /// Two-way switch between the Workspace hubs and the Sessions & Goals panel.
    fn render_mode_switch(&self, mode: ConsoleMode, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.model.sessions.values().filter(|s| s.is_running()).count();
        let pill = |id: usize, label: &'static str, this: ConsoleMode, accent: u32| {
            let active = mode == this;
            div()
                .id(("console-mode", id))
                .flex_1()
                .px(px(6.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .flex()
                .justify_center()
                .items_center()
                .gap(px(4.0))
                .text_size(px(11.5))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(rgb(if active { TEXT_BODY } else { TEXT_MUTED }))
                .when(active, |s| s.bg(alpha(accent, 0.18)))
                .cursor_pointer()
                .when(!active, |s| {
                    s.hover(|s| s.bg(alpha(TEXT_BODY, 0.06)).text_color(rgb(TEXT_BODY)))
                })
                .child(label)
        };
        div()
            .flex_none()
            .mx(px(8.0))
            .mb(px(6.0))
            .p(px(3.0))
            .rounded(px(8.0))
            .bg(alpha(TEXT_BODY, 0.04))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .gap(px(3.0))
            .child(
                pill(0, "Workspace", ConsoleMode::Hubs, ACCENT_SKY).on_click(cx.listener(
                    |view, _: &ClickEvent, window, cx| view.switch_mode(ConsoleMode::Hubs, window, cx),
                )),
            )
            .child(
                pill(1, "Sessions", ConsoleMode::Work, ACCENT_GREEN)
                    .when(live > 0, |s| s.child(badge_pill(live.to_string(), ACCENT_GREEN)))
                    .on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                        view.switch_mode(ConsoleMode::Work, window, cx)
                    })),
            )
    }

    fn render_tab_row(&self, tab: ConsoleTab, active: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let badge = self.model.hub_count(tab).filter(|n| *n > 0);
        let hint = tab.shortcut_key().map(|c| format!("^{c}"));
        nav_row("console-nav-tab", tab.index())
            .when(active, |s| s.bg(alpha(ACCENT_SKY, 0.14)).text_color(rgb(TEXT_BODY)))
            .child(glyph(tab_glyph(tab), active))
            .child(div().flex_1().truncate().child(tab.label()))
            .when_some(badge, |s, n| s.child(badge_pill(n.to_string(), ACCENT_SKY)))
            .when_some(hint, |s, h| {
                s.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(TEXT_DIM))
                        .child(h),
                )
            })
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                view.go_to(ConsoleTarget::Hub(tab), window, cx)
            }))
    }

    /// The Sessions & Goals sidebar: live sessions, other open sessions, goals needing you, then
    /// the remaining open goals.
    fn render_work_nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut sessions: Vec<_> = self
            .model
            .sessions
            .values()
            .filter(|s| !s.is_closed())
            .collect();
        sessions.sort_by(|a, b| {
            b.is_running()
                .cmp(&a.is_running())
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        sessions.truncate(MAX_WORK_ROWS);
        let (live, idle): (Vec<_>, Vec<_>) = sessions.into_iter().partition(|s| s.is_running());

        let mut goals: Vec<_> = self
            .model
            .goals
            .values()
            .filter(|g| !g.status.is_closed() && g.kind == GoalKind::Goal)
            .collect();
        goals.sort_by_key(|g| std::cmp::Reverse(g.id));
        goals.truncate(MAX_WORK_ROWS);
        let (attention, other): (Vec<_>, Vec<_>) =
            goals.into_iter().partition(|g| g.status.needs_attention());

        let mut loose: Vec<_> = self
            .model
            .goals
            .values()
            .filter(|g| {
                !g.status.is_closed()
                    && g.kind == GoalKind::Group
                    && (g.open_proposals > 0
                        || g.gates > 0
                        || g.parked > 0
                        || g.tasks > 0
                        || g.live_sessions > 0)
            })
            .collect();
        loose.sort_by_key(|g| std::cmp::Reverse(g.id));
        loose.truncate(MAX_WORK_ROWS);

        let mut col = div().flex().flex_col().gap(px(2.0));
        if live.is_empty()
            && idle.is_empty()
            && attention.is_empty()
            && other.is_empty()
            && loose.is_empty()
        {
            return col
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(12.0))
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_DIM))
                        .child("No open sessions or goals."),
                )
                .into_any_element();
        }

        let mut row_ix = 0usize;
        for (label, list, accent) in [
            ("Live sessions", &live, ACCENT_GREEN),
            ("Sessions", &idle, TEXT_DIM),
        ] {
            if list.is_empty() {
                continue;
            }
            col = col.child(section_label(label));
            for s in list.iter() {
                let target = ConsoleTarget::Session(s.id.clone());
                let active = self.model.target == target;
                let title = if s.title.trim().is_empty() {
                    s.id.clone()
                } else {
                    s.title.clone()
                };
                col = col.child(
                    nav_row("console-nav-session", row_ix)
                        .when(active, |r| r.bg(alpha(ACCENT_GREEN, 0.14)).text_color(rgb(TEXT_BODY)))
                        .child(div().flex_none().size(px(6.0)).rounded_full().bg(rgb(accent)))
                        .child(div().flex_1().truncate().text_size(px(12.0)).child(title))
                        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                            view.go_to(target.clone(), window, cx)
                        })),
                );
                row_ix += 1;
            }
        }

        for (label, list, accent) in [
            ("Goals needing you", &attention, ACCENT_AMBER),
            ("Goals", &other, ACCENT_SKY),
            ("Loose", &loose, TEXT_MUTED),
        ] {
            if list.is_empty() {
                continue;
            }
            col = col.child(section_label(label));
            for g in list.iter() {
                let target = ConsoleTarget::Goal(g.id);
                let active = self.model.target == target;
                let text = if g.kind == GoalKind::Group {
                    match g.project.as_deref().filter(|p| !p.trim().is_empty()) {
                        Some(p) => format!("#{} {} · {}", g.id, g.title, p),
                        None => format!("#{} {}", g.id, g.title),
                    }
                } else {
                    format!("#{} {}", g.id, g.title)
                };
                col = col.child(
                    nav_row("console-nav-goal", row_ix)
                        .when(active, |r| r.bg(alpha(accent, 0.14)).text_color(rgb(TEXT_BODY)))
                        .child(div().flex_none().size(px(6.0)).rounded_full().bg(rgb(accent)))
                        .child(div().flex_1().truncate().text_size(px(12.0)).child(text))
                        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                            view.go_to(target.clone(), window, cx)
                        })),
                );
                row_ix += 1;
            }
        }
        col.into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_go_back = self.back_stays_in_mode()
            && (self.model.return_target.is_some()
                || !matches!(self.model.target, ConsoleTarget::Hub(_)));
        let crumb: SharedString = match &self.model.target {
            ConsoleTarget::Hub(tab) => group_label(tab.group()).into(),
            ConsoleTarget::Session(_) => "Session".into(),
            ConsoleTarget::Goal(_) => "Goal".into(),
            ConsoleTarget::Setup => "Setup".into(),
        };
        let back_label: SharedString = match &self.model.return_target {
            Some(ConsoleTarget::Hub(tab)) => format!("‹ {}", tab.label()).into(),
            Some(ConsoleTarget::Goal(id)) => format!("‹ Goal #{id}").into(),
            Some(ConsoleTarget::Session(_)) => "‹ Session".into(),
            Some(ConsoleTarget::Setup) => "‹ Setup".into(),
            None => format!("‹ {}", ConsoleTab::default().label()).into(),
        };
        let approvals = self.model.approvals.len();

        div()
            .h(px(HEADER_H))
            .flex_none()
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .bg(rgb(BG_HEADER))
            .border_b_1()
            .border_color(rgb(BORDER))
            .when(can_go_back, |h| {
                h.child(
                    header_button("console-header-back", back_label).on_click(cx.listener(
                        |view, _: &ClickEvent, window, cx| view.go_back(window, cx),
                    )),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(TEXT_DIM))
                            .child(crumb.to_uppercase()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.model.header_title()),
                    ),
            )
            .when(approvals > 0, |h| {
                h.child(badge_pill(
                    format!("{approvals} approval{}", if approvals == 1 { "" } else { "s" }),
                    ACCENT_AMBER,
                ))
            })
            .child(
                header_button("console-header-refresh", "↻ Refresh".into()).on_click(
                    cx.listener(|view, _: &ClickEvent, _window, cx| view.refresh(cx)),
                ),
            )
            .child(
                header_button("console-header-hide", "✕".into())
                    .on_click(cx.listener(|view, _: &ClickEvent, _window, cx| view.hide(cx))),
            )
    }

    fn render_toasts(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.toasts.is_empty() {
            return None;
        }
        let mut stack = div()
            .absolute()
            .bottom(px(16.0))
            .right(px(16.0))
            .w(px(320.0))
            .flex()
            .flex_col()
            .gap(px(8.0));
        for toast in &self.toasts {
            let accent = toast_accent(toast.kind);
            let id = toast.id;
            stack = stack.child(
                div()
                    .id(("console-toast", id as usize))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(rgb(BG_SIDEBAR))
                    .border_1()
                    .border_color(alpha(accent, 0.6))
                    .shadow_lg()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(rgb(accent)).bg(rgb(0x162032)))
                    .child(div().mt(px(5.0)).size(px(7.0)).rounded_full().bg(rgb(accent)))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(rgb(TEXT_BODY))
                            .child(toast.text.clone()),
                    )
                    .child(div().text_size(px(11.0)).text_color(rgb(TEXT_DIM)).child("✕"))
                    .on_click(cx.listener(move |view, _: &ClickEvent, _window, cx| {
                        view.dismiss_toast(id, cx)
                    })),
            );
        }
        Some(stack)
    }
}

// ───────────────────────────── small builders ─────────────────────────────

fn section_label(text: &'static str) -> impl IntoElement {
    div()
        .pt(px(12.0))
        .pb(px(4.0))
        .px(px(8.0))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT_DIM))
        .child(text.to_uppercase())
}

fn nav_row(id: &'static str, index: usize) -> gpui::Stateful<gpui::Div> {
    div()
        .id((id, index))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(13.0))
        .text_color(rgb(TEXT_MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(alpha(TEXT_BODY, 0.06)).text_color(rgb(TEXT_BODY)))
}

fn glyph(text: &'static str, active: bool) -> impl IntoElement {
    div()
        .w(px(16.0))
        .flex_none()
        .text_size(px(12.0))
        .text_color(rgb(if active { ACCENT_SKY } else { TEXT_DIM }))
        .child(text)
}

fn badge_pill(text: String, accent: u32) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(6.0))
        .py(px(1.0))
        .rounded_full()
        .bg(alpha(accent, 0.16))
        .text_size(px(10.0))
        .text_color(rgb(accent))
        .child(text)
}

fn header_button(id: &'static str, label: SharedString) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(12.0))
        .text_color(rgb(TEXT_MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(alpha(TEXT_BODY, 0.06)).text_color(rgb(TEXT_BODY)))
        .child(label)
}

impl ConsoleView {
    /// Title of the quick chat's target: the session or goal title, else a generic label.
    fn compact_title(&self) -> (&'static str, String) {
        match &self.model.target {
            ConsoleTarget::Session(id) => {
                let title = self
                    .model
                    .sessions
                    .get(id)
                    .map(|s| crate::console::model::one_line_title(&s.title))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| id.clone());
                (">_", title)
            }
            ConsoleTarget::Goal(gid) => {
                let title = self
                    .model
                    .goals
                    .get(gid)
                    .map(|g| crate::console::model::one_line_title(&g.title))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| format!("Goal #{gid}"));
                ("◎", format!("New chat · {title}"))
            }
            _ => ("·", "Quick chat".to_string()),
        }
    }

    /// Slim title bar for the quick chat: kind glyph, one-line title, Expand and Close.
    fn render_compact_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (glyph, title) = self.compact_title();
        let icon_btn = |id: &'static str, label: &'static str, tip_hover: u32| {
            div()
                .id(id)
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(rgb(BORDER))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.5))
                .text_color(rgb(TEXT_MUTED))
                .cursor_pointer()
                .hover(move |s| s.bg(alpha(tip_hover, 0.12)).text_color(rgb(TEXT_BODY)))
                .child(label)
        };
        div()
            .flex_none()
            .h(px(38.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .bg(rgb(BG_HEADER))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex_none()
                    .font_family("Cascadia Mono")
                    .text_size(px(11.0))
                    .text_color(rgb(ACCENT_SKY))
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_BODY))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(title),
            )
            .child(
                icon_btn("console-compact-expand", "⤢ Expand", ACCENT_SKY).on_click(cx.listener(
                    |view, _, window, cx| {
                        view.expand(window, cx);
                        cx.stop_propagation();
                    },
                )),
            )
            .child(
                icon_btn("console-compact-close", "✕", ACCENT_RED).on_click(cx.listener(
                    |view, _, _window, cx| {
                        view.hide(cx);
                        cx.stop_propagation();
                    },
                )),
            )
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        selectable::begin_frame(window, cx);
        if self.model.visible
            && self.is_session_open()
            && std::mem::take(&mut self.pending_scroll_to_bottom)
        {
            let scroll = self.session_scroll.clone();
            window.on_next_frame(move |window, _cx| {
                scroll.scroll_to_bottom();
                window.refresh();
            });
        }
        if self.model.visible {
            let goal_chat_open = self.is_goal_chat_open();
            let session_open = self.is_session_open();
            let child_focused = (goal_chat_open && self.goal_chat_focus.is_focused(window))
                || (session_open && self.composer_focus.is_focused(window));
            if std::mem::take(&mut self.wants_goal_chat_focus) && goal_chat_open {
                self.goal_chat_focus.focus(window);
            } else if std::mem::take(&mut self.wants_composer_focus) && session_open {
                self.composer_focus.focus(window);
            } else if std::mem::take(&mut self.wants_focus)
                // The full Console keeps the keyboard; the quick chat shares it with the radar.
                || (!self.model.compact
                    && !child_focused
                    && !self.focus.contains_focused(window, cx))
            {
                self.focus.focus(window);
            }
        }
        let compact = self.model.compact;
        let sidebar = (!compact).then(|| self.render_sidebar(cx).into_any_element());
        let header = if compact {
            self.render_compact_header(cx).into_any_element()
        } else {
            self.render_header(cx).into_any_element()
        };
        let toasts = self.render_toasts(cx);
        let body = self.render_body(window, cx);
        let preview_entity = cx.entity().downgrade();
        let preview_modal = file_preview::render_file_preview_modal(
            &self.file_preview,
            move |action, _window, app| {
                let _ = preview_entity.update(app, |view, cx| {
                    if let Some(msg) =
                        file_preview::handle_file_preview_action(&mut view.file_preview, action, cx)
                    {
                        view.push_toast(ToastKind::Info, msg, cx);
                    }
                    cx.notify();
                });
            },
        );
        match mode_of(&self.model.target) {
            ConsoleMode::Hubs => self.last_hub = self.model.target.clone(),
            ConsoleMode::Work => self.last_work = Some(self.model.target.clone()),
        }

        let mouse_up_entity = cx.entity().downgrade();
        div()
            .id("console-root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(Self::on_key_up))
            // Any click inside the Console keeps the keyboard here (composer, hub inputs).
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, ev: &MouseDownEvent, window, cx| {
                    window.focus(&view.focus);
                    if selectable::on_mouse_down(ev, window, cx) {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|_view, ev: &MouseMoveEvent, window, cx| {
                if selectable::on_mouse_move(ev, window, cx) {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                move |ev: &MouseUpEvent, window, cx| {
                    if selectable::on_mouse_up(ev, window, cx) {
                        let _ = mouse_up_entity.update(cx, |_, cx| cx.notify());
                    }
                },
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|view, ev: &MouseDownEvent, window, cx| {
                    if let Some(text) = selectable::copy_on_right_click(ev, window, cx) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        view.push_toast(ToastKind::Info, "Copied to clipboard".to_string(), cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .relative()
            .size_full()
            .bg(rgb(BG_ROOT))
            .text_color(rgb(TEXT_BODY))
            .font_family("Segoe UI")
            .flex()
            .flex_row()
            .children(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(div().flex_1().min_h_0().overflow_hidden().child(body)),
            )
            .children(preview_modal)
            .children(toasts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_goes_back_without_modifiers() {
        assert_eq!(resolve_shell_key("escape", false, false, false), Some(ShellKey::Back));
        assert_eq!(resolve_shell_key("escape", false, true, false), None);
        assert_eq!(resolve_shell_key("h", false, false, false), Some(ShellKey::Home));
        assert_eq!(resolve_shell_key("h", true, false, false), Some(ShellKey::Home));
        assert_eq!(resolve_shell_key("h", false, true, false), None);
        assert_eq!(resolve_shell_key("h", false, false, true), None);
    }

    #[test]
    fn classify_chat_link_routes_http_file_uri_and_relative_paths() {
        assert_eq!(
            classify_chat_link("https://example.com/path?a=1", None),
            Some(LinkAction::OpenExternalUrl("https://example.com/path?a=1".into()))
        );
        assert_eq!(
            classify_chat_link("file:///C:/Users/demo/My%20Notes.md#L10-L20", None),
            Some(LinkAction::PreviewFile(PathBuf::from("C:/Users/demo/My Notes.md")))
        );
        let ws = Path::new("C:/relie-ws");
        assert_eq!(
            classify_chat_link("library/Relie/spec.md#L5", Some(ws)),
            Some(LinkAction::PreviewFile(ws.join("library/Relie/spec.md")))
        );
        assert_eq!(classify_chat_link("   ", None), None);
    }

    #[test]
    fn resolve_library_file_path_joins_workspace_library() {
        let ws = Path::new("C:/relie-ws");
        assert_eq!(
            resolve_library_file_path(Some(ws), "Relie/architecture.md"),
            ws.join("library").join("Relie/architecture.md")
        );
        assert_eq!(
            resolve_library_file_path(Some(ws), "C:/abs/doc.md"),
            PathBuf::from("C:/abs/doc.md")
        );
    }

    #[test]
    fn ctrl_digits_select_tabs() {
        assert_eq!(
            resolve_shell_key("1", true, false, false),
            Some(ShellKey::SelectTab(ConsoleTab::ALL[0]))
        );
        assert_eq!(
            resolve_shell_key("9", true, false, false),
            Some(ShellKey::SelectTab(ConsoleTab::ALL[8]))
        );
        assert_eq!(
            resolve_shell_key("0", true, false, false),
            Some(ShellKey::SelectTab(ConsoleTab::ALL[9]))
        );
        // Plain digits belong to text inputs.
        assert_eq!(resolve_shell_key("1", false, false, false), None);
    }

    #[test]
    fn ctrl_tab_cycles_and_letters_map() {
        assert_eq!(resolve_shell_key("tab", true, false, false), Some(ShellKey::StepTab(1)));
        assert_eq!(resolve_shell_key("tab", true, false, true), Some(ShellKey::StepTab(-1)));
        assert_eq!(resolve_shell_key("g", true, false, false), Some(ShellKey::JumpToGoal));
        assert_eq!(resolve_shell_key("r", true, false, false), Some(ShellKey::Refresh));
        assert_eq!(resolve_shell_key("x", true, false, false), None);
    }

    #[test]
    fn every_tab_has_a_group_label_and_glyph() {
        for &tab in ConsoleTab::ALL {
            assert!(!group_label(tab.group()).is_empty());
            assert!(!tab_glyph(tab).is_empty());
        }
    }

    #[test]
    fn clicking_session_never_auto_scopes_to_goal() {
        let target = ConsoleTarget::Session("sess-1".into());
        // Unscoped sidebar stays unscoped even if the clicked session belongs to goal #62.
        assert_eq!(next_scoped_goal(None, &target, Some(62), false), None);
        assert_eq!(next_scoped_goal(None, &target, None, false), None);
    }

    #[test]
    fn clicking_goal_scopes_and_preserves_scope_only_for_its_sessions() {
        let goal_62 = ConsoleTarget::Goal(62);
        let sess_in_62 = ConsoleTarget::Session("sess-1".into());
        let sess_in_99 = ConsoleTarget::Session("sess-2".into());
        let sess_loose = ConsoleTarget::Session("sess-3".into());

        // Clicking a goal scopes to it.
        assert_eq!(next_scoped_goal(None, &goal_62, None, false), Some(62));
        // Clicking a session belonging to the scoped goal keeps the scope.
        assert_eq!(next_scoped_goal(Some(62), &sess_in_62, Some(62), false), Some(62));
        assert_eq!(next_scoped_goal(Some(62), &sess_in_62, None, true), Some(62));
        // Clicking a session from another goal or no goal clears the scope.
        assert_eq!(next_scoped_goal(Some(62), &sess_in_99, Some(99), false), None);
        assert_eq!(next_scoped_goal(Some(62), &sess_loose, None, false), None);
        // Switching to a hub clears the scope.
        assert_eq!(
            next_scoped_goal(Some(62), &ConsoleTarget::Hub(ConsoleTab::Projects), None, false),
            None
        );
    }
}
