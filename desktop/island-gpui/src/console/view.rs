//! Root GPUI view (`ConsoleView`) for the native Brain Console window.
//!
//! The shell owns everything around the routed panel:
//! - a sidebar listing every [`ConsoleTab`] grouped by [`HubGroup`] (with `Ctrl+N` hints and hub
//!   badges) plus quick links to live sessions and goals needing attention;
//! - a header with back navigation, the current title, refresh and hide controls;
//! - keyboard shortcuts (`Esc` back/hide, `Ctrl+1..9`/`Ctrl+0` jump to a hub, `Ctrl+Tab` cycle hubs,
//!   `Ctrl+G` jump from a session to its goal, `Ctrl+R` refresh);
//! - a bottom-right toast stack fed by [`ConsoleCommand::SetToast`] that auto-dismisses.
//!
//! The routed body comes from [`session::render`], [`hubs_work::render_work_hub`],
//! [`hubs_system::render_system_hub`] and the `settings::render_*` panels.
//!
//! Panels emit through [`ConsoleView::sink`], which is an internal channel: the view handles
//! [`ConsoleEvent::TargetChanged`] locally (so in-panel links navigate instantly) and then forwards
//! every event unchanged to the host's event channel.

use crate::console::hubs_system::{self, render_system_hub};
use crate::console::hubs_work::render_work_hub;
use crate::console::model::{
    ConsoleCommand, ConsoleEffect, ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTab,
    ConsoleTarget, HubGroup, ToastKind,
};
use crate::console::session;
use crate::console::settings::{render_settings_panel, render_setup_wizard};
use crate::win32;
use async_channel::{Receiver, Sender};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClickEvent, Context, FocusHandle, FontWeight, Hsla,
    KeyDownEvent, SharedString, Task, Window,
};
use std::time::Duration;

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
/// Max live sessions / goals listed in the sidebar quick-links section.
const MAX_QUICK_LINKS: usize = 6;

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
}

fn resolve_shell_key(key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<ShellKey> {
    if alt {
        return None;
    }
    if !ctrl {
        return (key == "escape").then_some(ShellKey::Back);
    }
    match key {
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

/// Root GPUI view for the native Brain Console.
pub struct ConsoleView {
    pub model: ConsoleModel,
    /// Sink handed to every panel. Events land on an internal channel, are handled locally where
    /// relevant (`TargetChanged`), then forwarded to the host.
    pub sink: ConsoleSink,
    /// Direct line to the host's event channel (window lifecycle events).
    host: ConsoleSink,
    hwnd: Option<win32::Hwnd>,
    quit_app_on_close: bool,
    focus: FocusHandle,
    toasts: Vec<ToastEntry>,
    next_toast_id: u64,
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
        quit_app_on_close: bool,
    ) -> Self {
        let mut model = ConsoleModel::new(visible);
        model.navigate(initial_target);
        let host = ConsoleSink::new(events);
        let (sink, panel_events) = ConsoleSink::channel();

        let hwnd = win32::hwnd_of(window);
        if let Some(h) = hwnd {
            let ready_sink = host.clone();
            cx.spawn_in(window, async move |this, cx| {
                if visible {
                    win32::set_visible_activating(h, true);
                    let _ = this.update_in(cx, |_, window, _| window.refresh());
                }
                ready_sink.emit(ConsoleEvent::Ready { hwnd: h.as_isize() });
            })
            .detach();
        }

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
        if visible {
            window.focus(&focus);
        }

        Self {
            model,
            sink,
            host,
            hwnd,
            quit_app_on_close,
            focus,
            toasts: Vec::new(),
            next_toast_id: 1,
            _tasks: vec![command_loop, event_loop],
        }
    }

    fn run_win32(&self, cx: &mut Context<Self>, f: impl FnOnce(win32::Hwnd) + 'static) {
        if let Some(h) = self.hwnd {
            cx.foreground_executor().spawn(async move { f(h) }).detach();
        }
    }

    // ── host commands ──

    fn handle_command(&mut self, cmd: ConsoleCommand, window: &mut Window, cx: &mut Context<Self>) {
        let toast = match &cmd {
            ConsoleCommand::SetToast { kind, text } => Some((*kind, text.clone())),
            ConsoleCommand::ClearToast => {
                self.toasts.clear();
                None
            }
            _ => None,
        };
        match self.model.apply(cmd) {
            ConsoleEffect::None => {}
            ConsoleEffect::Show => {
                self.run_win32(cx, |h| win32::set_visible_activating(h, true));
                window.focus(&self.focus);
                window.refresh();
                self.host.emit(ConsoleEvent::VisibilityChanged(true));
            }
            ConsoleEffect::Hide => {
                self.run_win32(cx, |h| win32::set_visible(h, false));
                self.host.emit(ConsoleEvent::VisibilityChanged(false));
            }
            ConsoleEffect::Quit => {
                self.host.emit(ConsoleEvent::Exited);
                window.remove_window();
                if self.quit_app_on_close {
                    cx.quit();
                }
                return;
            }
        }
        if let Some((kind, text)) = toast {
            self.push_toast(kind, text, cx);
        }
        cx.notify();
    }

    // ── panel events ──

    fn handle_panel_event(&mut self, event: ConsoleEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let ConsoleEvent::TargetChanged(target) = &event {
            if self.model.target != *target {
                self.model.navigate(target.clone());
                window.focus(&self.focus);
                cx.notify();
            }
        }
        self.host.emit(event);
    }

    // ── navigation ──

    /// Navigates locally and tells the host so it can load data for the new target.
    fn go_to(&mut self, target: ConsoleTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.target == target {
            return;
        }
        match &target {
            ConsoleTarget::Hub(tab) => self.model.select_tab(*tab),
            _ => self.model.navigate(target.clone()),
        }
        self.host.emit(ConsoleEvent::TargetChanged(target));
        window.focus(&self.focus);
        cx.notify();
    }

    /// Esc / back button: pop the return target, else leave a detail view for its hub, else hide.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.go_back() {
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

    fn hide(&mut self, cx: &mut Context<Self>) {
        if !self.model.visible {
            return;
        }
        self.model.visible = false;
        self.run_win32(cx, |h| win32::set_visible(h, false));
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

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let key = ks.key.to_ascii_lowercase();

        // Hub-local keyboard handling (modals, lists) gets first pick, so Esc closes their
        // dialogs before it navigates back.
        if let ConsoleTarget::Hub(tab) = self.model.target {
            if hubs_system::handles_tab(tab)
                && hubs_system::handle_key(
                    tab,
                    &ks.key,
                    ks.key_char.as_deref(),
                    m.control,
                    m.alt,
                    &self.model,
                    &self.sink,
                )
            {
                cx.stop_propagation();
                window.refresh();
                return;
            }
        }

        let Some(action) = resolve_shell_key(&key, m.control, m.alt, m.shift) else {
            return;
        };
        cx.stop_propagation();
        match action {
            ShellKey::Back => self.go_back(window, cx),
            ShellKey::SelectTab(tab) => self.go_to(ConsoleTarget::Hub(tab), window, cx),
            ShellKey::StepTab(delta) => {
                let current = self.model.target.tab().unwrap_or_default();
                let next = if delta >= 0 { current.next() } else { current.prev() };
                self.go_to(ConsoleTarget::Hub(next), window, cx);
            }
            ShellKey::JumpToGoal => {
                if let Some(goal_id) = self.model.jump_session_to_goal() {
                    self.host
                        .emit(ConsoleEvent::TargetChanged(ConsoleTarget::Goal(goal_id)));
                    cx.notify();
                }
            }
            ShellKey::Refresh => self.refresh(cx),
        }
    }

    // ── rendering ──

    fn render_body(&self) -> AnyElement {
        match &self.model.target {
            ConsoleTarget::Session(_) | ConsoleTarget::Goal(_) => {
                session::render(&self.model, &self.sink)
            }
            ConsoleTarget::Setup => render_setup_wizard(&self.model, &self.sink),
            ConsoleTarget::Hub(tab) => match tab.group() {
                HubGroup::Work => render_work_hub(*tab, &self.model, &self.sink),
                HubGroup::System => render_system_hub(*tab, &self.model, &self.sink),
                HubGroup::Settings => render_settings_panel(&self.model, &self.sink),
            },
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.model.target.tab();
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

        for group in [HubGroup::Work, HubGroup::System, HubGroup::Settings] {
            nav = nav.child(section_label(group_label(group)));
            for &tab in ConsoleTab::ALL.iter().filter(|t| t.group() == group) {
                nav = nav.child(self.render_tab_row(tab, active_tab == Some(tab), cx));
            }
        }

        let quick = self.render_quick_links(cx);
        if let Some(quick) = quick {
            nav = nav.child(quick);
        }

        let setup_active = self.model.target == ConsoleTarget::Setup;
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
                            .bg(rgb(ACCENT_SKY)),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Brain Console"),
                    ),
            )
            .child(nav)
            .child(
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

    /// Running sessions and goals needing attention, for one-click jumps.
    fn render_quick_links(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut sessions: Vec<_> = self
            .model
            .sessions
            .values()
            .filter(|s| s.is_running())
            .collect();
        sessions.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
        sessions.truncate(MAX_QUICK_LINKS);

        let mut goals: Vec<_> = self
            .model
            .goals
            .values()
            .filter(|g| g.status.needs_attention())
            .collect();
        goals.sort_by_key(|g| std::cmp::Reverse(g.id));
        goals.truncate(MAX_QUICK_LINKS);

        if sessions.is_empty() && goals.is_empty() {
            return None;
        }

        let mut col = div().flex().flex_col().gap(px(2.0));
        if !sessions.is_empty() {
            col = col.child(section_label("Live sessions"));
            for (i, s) in sessions.into_iter().enumerate() {
                let target = ConsoleTarget::Session(s.id.clone());
                let active = self.model.target == target;
                let title = if s.title.trim().is_empty() {
                    s.id.clone()
                } else {
                    s.title.clone()
                };
                col = col.child(
                    nav_row("console-nav-session", i)
                        .when(active, |r| r.bg(alpha(ACCENT_GREEN, 0.14)))
                        .child(div().size(px(6.0)).rounded_full().bg(rgb(ACCENT_GREEN)))
                        .child(div().flex_1().truncate().text_size(px(12.0)).child(title))
                        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                            view.go_to(target.clone(), window, cx)
                        })),
                );
            }
        }
        if !goals.is_empty() {
            col = col.child(section_label("Goals needing you"));
            for (i, g) in goals.into_iter().enumerate() {
                let target = ConsoleTarget::Goal(g.id);
                let active = self.model.target == target;
                let label = format!("#{} {}", g.id, g.title);
                col = col.child(
                    nav_row("console-nav-goal", i)
                        .when(active, |r| r.bg(alpha(ACCENT_AMBER, 0.14)))
                        .child(div().size(px(6.0)).rounded_full().bg(rgb(ACCENT_AMBER)))
                        .child(div().flex_1().truncate().text_size(px(12.0)).child(label))
                        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                            view.go_to(target.clone(), window, cx)
                        })),
                );
            }
        }
        Some(col.into_any_element())
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_go_back = self.model.return_target.is_some()
            || !matches!(self.model.target, ConsoleTarget::Hub(_));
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

impl Render for ConsoleView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.render_sidebar(cx);
        let header = self.render_header(cx);
        let toasts = self.render_toasts(cx);
        let body = self.render_body();

        div()
            .id("console-root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .size_full()
            .bg(rgb(BG_ROOT))
            .text_color(rgb(TEXT_BODY))
            .font_family("Segoe UI")
            .flex()
            .flex_row()
            .child(sidebar)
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
}
