//! Native GPUI operations inspection panel (`ops_panel`).
//!
//! Renders a compact, radar-styled HUD card explaining what the circles and
//! session moons in the Ops ring represent across three modes:
//! - [`OpsPanelMode::SectorList`]: all goals in the focused sector with ring & status tags.
//! - [`OpsPanelMode::GoalDetail`]: full details for a selected goal and its sessions.
//! - [`OpsPanelMode::SessionSummary`]: summary card for a selected `>_` session moon.
//!
//! Includes a keyboard-hint footer (`F` / `D` / `V`) and dispatches user
//! interactions via [`OpsPanelAction`].
//!
//! [`render_ops_focus_card`] is the seamless single-focus HUD card: one goal at a
//! time with an `ALL` / `A` / `W` filter bar, a stepper, inline Approve / Allow /
//! Deny / Open / Close buttons and an `F` / `D` / `V` / `A` / `W` footer.

use crate::ops_model::{
    ago, is_running_body, is_waiting_body, status_color, status_of,
    CosmicBody, CosmicMoon, CosmicRing, Status, Triage, DONE_GREEN, ERROR_RED, NEED_AMBER,
    OPEN_SLATE, RUN_BLUE, WAVE_DONE, WAVE_RUN,
};
use crate::text_input::{render_text_buffer, TextBuffer, TextInputRenderStyle};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClickEvent, CursorStyle, FontWeight, MouseButton, Rgba,
    SharedString,
};
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

/// Panel width in logical pixels.
pub const OPS_PANEL_WIDTH: f32 = 312.0;
/// Default width of the sector focus details panel docked beside the compact wheel selector.
pub const OPS_FOCUS_CARD_WIDTH: f32 = 620.0;
/// Minimum responsive width of the sector focus details panel.
pub const OPS_FOCUS_CARD_MIN_WIDTH: f32 = 460.0;
/// Maximum responsive width of the sector focus details panel.
pub const OPS_FOCUS_CARD_MAX_WIDTH: f32 = 780.0;
/// Typical rendered height of the focus card, used to centre it on the ring.
pub const OPS_FOCUS_CARD_EST_HEIGHT: f32 = 520.0;
/// Y offset (from the card top) of the goal title row, where the tactical connector lands.
pub const OPS_FOCUS_CARD_ANCHOR_Y: f32 = 136.0;
/// Width of the card + docked quick chat column while a quick chat is open.
pub const OPS_QUICK_CHAT_WIDTH: f32 = 620.0;
/// Smallest useful height for the docked quick chat (transcript + composer).
pub const OPS_QUICK_CHAT_MIN_HEIGHT: f32 = 260.0;
/// Target width fraction for the triage queue column in sector focus view (~62%).
pub const OPS_QUEUE_WIDTH_FRAC: f32 = 0.62;
/// Width and height in logical pixels of the labeled radar minimap.
pub const OPS_MINIMAP_SIZE_PX: f32 = 340.0;

#[inline]
fn rgba_u32(hex: u32, a: f32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a: a.clamp(0.0, 1.0),
    }
}

/// A session (`>_` moon) displayed inside Goal Detail or Session Summary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpsPanelSession {
    pub id: String,
    pub title: String,
    pub engine: String,
    pub last: Option<String>,
    pub running: bool,
    pub error: bool,
    pub unseen: bool,
    pub wave: bool,
    pub parent_goal_id: Option<String>,
    pub parent_goal_title: Option<String>,
    pub updated_at_ms: Option<u64>,
}

impl OpsPanelSession {
    /// Builds an [`OpsPanelSession`] from a [`CosmicMoon`] and optional parent goal metadata.
    pub fn from_moon(
        moon: &CosmicMoon,
        parent_goal_id: Option<String>,
        parent_goal_title: Option<String>,
    ) -> Self {
        Self {
            id: moon.id.clone(),
            title: moon.title.clone(),
            engine: moon.engine.clone(),
            last: moon
                .last
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            running: moon.running,
            error: moon.error,
            unseen: moon.unseen,
            wave: moon.wave,
            parent_goal_id,
            parent_goal_title,
            updated_at_ms: moon.waiting_since,
        }
    }

    /// Accent color for this session based on its live state.
    pub fn accent_color(&self) -> u32 {
        if self.running {
            if self.wave {
                WAVE_RUN
            } else {
                RUN_BLUE
            }
        } else if self.error {
            ERROR_RED
        } else if self.unseen {
            if self.wave {
                WAVE_DONE
            } else {
                DONE_GREEN
            }
        } else {
            0x7DD3FC
        }
    }

    /// Short uppercase state label for badges.
    pub fn state_label(&self) -> &'static str {
        if self.running {
            if self.wave {
                "WAVE RUN"
            } else {
                "RUNNING"
            }
        } else if self.error {
            "ERROR"
        } else if self.unseen {
            if self.wave {
                "WAVE DONE"
            } else {
                "DONE"
            }
        } else {
            "IDLE"
        }
    }
}

/// A goal circle displayed in Sector List or Goal Detail.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OpsPanelItem {
    pub id: String,
    pub label: String,
    pub title: String,
    pub sector: String,
    pub ring: CosmicRing,
    pub status: Status,
    pub running: bool,
    pub unseen: u32,
    pub locked: bool,
    pub wave: bool,
    pub queue_rank: Option<u32>,
    pub done_at: Option<u64>,
    pub sessions: Vec<OpsPanelSession>,
}

impl Default for Status {
    fn default() -> Self {
        Self::Open
    }
}

impl OpsPanelItem {
    /// Builds an [`OpsPanelItem`] from a [`CosmicBody`].
    pub fn from_body(body: &CosmicBody) -> Self {
        let sessions = body
            .moons
            .iter()
            .map(|m| {
                OpsPanelSession::from_moon(m, Some(body.id.clone()), Some(body.title.clone()))
            })
            .collect();
        Self {
            id: body.id.clone(),
            label: body.label.clone(),
            title: body.title.clone(),
            sector: body.sector.clone(),
            ring: body.ring,
            status: status_of(body),
            running: body.running,
            unseen: body.unseen,
            locked: body.locked,
            wave: body.wave,
            queue_rank: body.queue_rank,
            done_at: body.done_at,
            sessions,
        }
    }

    /// Accent color for this goal's ring/status dot.
    pub fn accent_color(&self) -> u32 {
        status_color(self.status, self.wave)
    }

    /// Display title, falling back to `label` or `id` when `title` is empty.
    pub fn display_title(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.label.is_empty() {
            &self.label
        } else {
            &self.id
        }
    }
}

/// Active view mode of the Ops inspection panel.
#[derive(Debug, Clone, PartialEq)]
pub enum OpsPanelMode {
    SectorList {
        sector: String,
        items: Vec<OpsPanelItem>,
        selected_id: Option<String>,
    },
    GoalDetail {
        item: OpsPanelItem,
    },
    SessionSummary {
        session: OpsPanelSession,
    },
}

/// User-triggered actions emitted by [`render_ops_panel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsPanelAction {
    SelectGoal(String),
    OpenSession(String),
    FocusSector(String),
    BackToSector(String),
    OpenDrawer,
    ToggleView,
    Close,
}

/// Callback type for [`OpsPanelProps::on_action`].
pub type OpsPanelActionHandler = Arc<dyn Fn(OpsPanelAction) + Send + Sync>;

/// Input properties for [`render_ops_panel`].
#[derive(Clone)]
pub struct OpsPanelProps {
    pub mode: OpsPanelMode,
    pub now_ms: u64,
    pub parked: bool,
    pub pinned: bool,
    pub on_action: Option<OpsPanelActionHandler>,
}

impl fmt::Debug for OpsPanelProps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpsPanelProps")
            .field("mode", &self.mode)
            .field("now_ms", &self.now_ms)
            .field("parked", &self.parked)
            .field("pinned", &self.pinned)
            .field("has_on_action", &self.on_action.is_some())
            .finish()
    }
}

impl OpsPanelProps {
    /// Creates props for the given mode with default flags and no action handler.
    pub fn new(mode: OpsPanelMode) -> Self {
        Self {
            mode,
            now_ms: 0,
            parked: false,
            pinned: false,
            on_action: None,
        }
    }

    /// Attaches an action callback.
    pub fn with_on_action(mut self, handler: OpsPanelActionHandler) -> Self {
        self.on_action = Some(handler);
        self
    }
}

/// Shortcut hint definition (`key`, `label`, `action`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsPanelHint {
    pub key: &'static str,
    pub label: &'static str,
    pub action: OpsPanelAction,
}

/// Returns the `F`/`D`/`V` keyboard hints shown in the panel footer.
pub fn ops_panel_hints(mode: &OpsPanelMode) -> [OpsPanelHint; 3] {
    let focus_target = match mode {
        OpsPanelMode::SectorList { sector, .. } => sector.clone(),
        OpsPanelMode::GoalDetail { item } => item.sector.clone(),
        OpsPanelMode::SessionSummary { session } => {
            session.parent_goal_id.clone().unwrap_or_default()
        }
    };
    [
        OpsPanelHint {
            key: "F",
            label: "Focus",
            action: OpsPanelAction::FocusSector(focus_target),
        },
        OpsPanelHint {
            key: "D",
            label: "Drawer",
            action: OpsPanelAction::OpenDrawer,
        },
        OpsPanelHint {
            key: "V",
            label: "View",
            action: OpsPanelAction::ToggleView,
        },
    ]
}

/// Short uppercase label for a [`CosmicRing`].
pub fn ring_label(ring: CosmicRing) -> &'static str {
    match ring {
        CosmicRing::Now => "NOW",
        CosmicRing::Run => "RUN",
        CosmicRing::Idle => "IDLE",
    }
}

/// Short uppercase label for a [`Status`].
pub fn status_label(status: Status, wave: bool) -> &'static str {
    if wave {
        match status {
            Status::Run => return "WAVE RUN",
            Status::Done => return "WAVE DONE",
            _ => {}
        }
    }
    match status {
        Status::Run => "RUNNING",
        Status::Now => "NEEDS YOU",
        Status::Done => "DONE",
        Status::Open => "OPEN",
        Status::Error => "ERROR",
    }
}

/// Renders the Ops inspection panel for Sector List, Goal Detail, or Session Summary.
pub fn render_ops_panel(props: &OpsPanelProps) -> AnyElement {
    let header = render_header(props);
    let body = match &props.mode {
        OpsPanelMode::SectorList {
            sector,
            items,
            selected_id,
        } => render_sector_list(sector, items, selected_id.as_deref(), props),
        OpsPanelMode::GoalDetail { item } => render_goal_detail(item, props),
        OpsPanelMode::SessionSummary { session } => render_session_summary(session, props),
    };
    let footer = render_hints_footer(&props.mode, props.parked, props.on_action.as_ref());

    div()
        .id("ops-panel")
        .w(px(OPS_PANEL_WIDTH))
        .rounded(px(8.0))
        .border_1()
        .border_color(rgba_u32(RUN_BLUE, 0.35))
        .bg(rgba_u32(0x020617, 0.92))
        .shadow_lg()
        .flex()
        .flex_col()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

fn emit(handler: Option<&OpsPanelActionHandler>, parked: bool, action: OpsPanelAction) {
    if !parked {
        if let Some(cb) = handler {
            cb(action);
        }
    }
}

fn render_header(props: &OpsPanelProps) -> AnyElement {
    let (eyebrow, title, back_sector) = match &props.mode {
        OpsPanelMode::SectorList { sector, items, .. } => (
            format!("SECTOR · {}", items.len()),
            if sector.is_empty() {
                "ALL SECTORS".to_string()
            } else {
                sector.to_uppercase()
            },
            None,
        ),
        OpsPanelMode::GoalDetail { item } => (
            format!("GOAL · {}", ring_label(item.ring)),
            item.display_title().to_string(),
            Some(item.sector.clone()),
        ),
        OpsPanelMode::SessionSummary { session } => (
            format!("SESSION · {}", session.state_label()),
            if session.title.is_empty() {
                session.id.clone()
            } else {
                session.title.clone()
            },
            None,
        ),
    };

    let handler_back = props.on_action.clone();
    let handler_close = props.on_action.clone();
    let parked = props.parked;

    div()
        .px(px(12.0))
        .py(px(9.0))
        .border_b_1()
        .border_color(rgba_u32(0xFFFFFF, 0.08))
        .bg(rgba_u32(0x0B1528, 0.72))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(back_sector, |d, sector| {
                            let cb = handler_back.clone();
                            d.child(
                                div()
                                    .id("ops-panel-back")
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.0))
                                    .text_color(rgb(0x7DD3FC))
                                    .when(!parked, |s| {
                                        s.cursor(CursorStyle::PointingHand)
                                            .hover(|h| h.text_color(rgb(0xFFFFFF)))
                                    })
                                    .on_click(move |_: &ClickEvent, _w, _cx| {
                                        emit(
                                            cb.as_ref(),
                                            parked,
                                            OpsPanelAction::BackToSector(sector.clone()),
                                        );
                                    })
                                    .child("←"),
                            )
                        })
                        .child(
                            div()
                                .font_family("Cascadia Mono")
                                .text_size(px(9.5))
                                .text_color(rgba_u32(0x7DD3FC, 0.85))
                                .child(eyebrow),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xF8FAFC))
                        .truncate()
                        .child(title),
                ),
        )
        .child(
            div()
                .id("ops-panel-close")
                .size(px(22.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(rgba_u32(0xFFFFFF, 0.1))
                .flex()
                .items_center()
                .justify_center()
                .font_family("Cascadia Mono")
                .text_size(px(10.0))
                .text_color(rgba_u32(0xCBD5E1, 0.75))
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand)
                        .hover(|s| s.border_color(rgba_u32(RUN_BLUE, 0.6)).text_color(rgb(0xFFFFFF)))
                })
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit(handler_close.as_ref(), parked, OpsPanelAction::Close);
                })
                .child("✕"),
        )
        .into_any_element()
}

fn render_sector_list(
    _sector: &str,
    items: &[OpsPanelItem],
    selected_id: Option<&str>,
    props: &OpsPanelProps,
) -> AnyElement {
    if items.is_empty() {
        return div()
            .px(px(12.0))
            .py(px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .font_family("Cascadia Mono")
            .text_size(px(10.5))
            .text_color(rgba_u32(OPEN_SLATE, 0.75))
            .child("NO GOALS IN SECTOR")
            .into_any_element();
    }

    let mut list = div()
        .px(px(10.0))
        .py(px(8.0))
        .flex()
        .flex_col()
        .gap(px(5.0));

    for item in items {
        let col_hex = item.accent_color();
        let selected = selected_id == Some(item.id.as_str());
        let id = item.id.clone();
        let handler = props.on_action.clone();
        let parked = props.parked;

        let mut meta = format!("{} · {}", ring_label(item.ring), status_label(item.status, item.wave));
        if !item.sessions.is_empty() {
            meta.push_str(&format!(" · {} >_", item.sessions.len()));
        }

        let row = div()
            .id(SharedString::from(format!("ops-panel-item-{}", item.id)))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(rgba_u32(col_hex, if selected { 0.9 } else { 0.32 }))
            .bg(rgba_u32(
                if selected { 0x0B1528 } else { 0x050B18 },
                if selected { 0.95 } else { 0.8 },
            ))
            .flex()
            .items_center()
            .gap(px(8.0))
            .when(!parked, |d| {
                d.cursor(CursorStyle::PointingHand).hover(move |s| {
                    s.border_color(rgba_u32(col_hex, 0.92))
                        .bg(rgba_u32(0x0B1528, 0.94))
                })
            })
            .on_click(move |_: &ClickEvent, _w, _cx| {
                emit(handler.as_ref(), parked, OpsPanelAction::SelectGoal(id.clone()));
            })
            .child(
                div()
                    .size(px(7.0))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(col_hex)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(0xF1F5F9))
                            .truncate()
                            .child(item.display_title().to_string()),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(9.5))
                            .text_color(rgba_u32(col_hex, 0.85))
                            .child(meta),
                    ),
            );

        let row = if item.status == Status::Done {
            if let Some(done_at) = item.done_at {
                row.child(
                    div()
                        .flex_none()
                        .font_family("Cascadia Mono")
                        .text_size(px(9.5))
                        .text_color(rgba_u32(DONE_GREEN, 0.85))
                        .child(ago(done_at, props.now_ms)),
                )
            } else {
                row
            }
        } else {
            row
        };

        list = list.child(row);
    }

    list.into_any_element()
}

fn render_goal_detail(item: &OpsPanelItem, props: &OpsPanelProps) -> AnyElement {
    let col_hex = item.accent_color();
    let mut badges = div().flex().flex_wrap().gap(px(5.0));
    badges = badges
        .child(pill_badge(status_label(item.status, item.wave), col_hex))
        .child(pill_badge(&format!("RING {}", ring_label(item.ring)), 0x7DD3FC));
    if let Some(rank) = item.queue_rank {
        badges = badges.child(pill_badge(&format!("QUEUE #{rank}"), NEED_AMBER));
    }
    if item.locked {
        badges = badges.child(pill_badge("PINNED", 0xE2E8F0));
    }
    if item.unseen > 0 {
        badges = badges.child(pill_badge(&format!("{} UNSEEN", item.unseen), DONE_GREEN));
    }

    let mut sessions_col = div().flex().flex_col().gap(px(4.0));
    if item.sessions.is_empty() {
        sessions_col = sessions_col.child(
            div()
                .font_family("Cascadia Mono")
                .text_size(px(10.0))
                .text_color(rgba_u32(OPEN_SLATE, 0.7))
                .child("No attached sessions"),
        );
    } else {
        for sess in &item.sessions {
            sessions_col = sessions_col.child(render_session_row(sess, props));
        }
    }

    div()
        .px(px(12.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(badges)
        .when(!item.sector.is_empty(), |d| {
            d.child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(10.0))
                    .text_color(rgba_u32(0xCBD5E1, 0.75))
                    .child(format!("Sector: {}", item.sector)),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(9.5))
                        .text_color(rgba_u32(0x94A3B8, 0.9))
                        .child(format!("SESSIONS ({})", item.sessions.len())),
                )
                .child(sessions_col),
        )
        .into_any_element()
}

fn render_session_summary(session: &OpsPanelSession, props: &OpsPanelProps) -> AnyElement {
    let col_hex = session.accent_color();
    let sid = session.id.clone();
    let handler_open = props.on_action.clone();
    let handler_goal = props.on_action.clone();
    let parked = props.parked;

    let mut badges = div().flex().flex_wrap().gap(px(5.0));
    badges = badges.child(pill_badge(session.state_label(), col_hex));
    if session.unseen {
        badges = badges.child(pill_badge("UNREAD", DONE_GREEN));
    }
    if let Some(updated) = session.updated_at_ms {
        badges = badges.child(pill_badge(&ago(updated, props.now_ms), 0x94A3B8));
    }

    let parent_title = session
        .parent_goal_title
        .clone()
        .or_else(|| session.parent_goal_id.clone());

    div()
        .px(px(12.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(badges)
        .when_some(parent_title, |d, goal_label| {
            let gid = session.parent_goal_id.clone();
            let cb = handler_goal.clone();
            d.child(
                div()
                    .id("ops-panel-parent-goal")
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgba_u32(0xFFFFFF, 0.08))
                    .bg(rgba_u32(0x050B18, 0.8))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .when(gid.is_some() && !parked, |s| {
                        s.cursor(CursorStyle::PointingHand)
                            .hover(|h| h.border_color(rgba_u32(RUN_BLUE, 0.6)))
                    })
                    .on_click(move |_: &ClickEvent, _w, _cx| {
                        if let Some(goal_id) = &gid {
                            emit(cb.as_ref(), parked, OpsPanelAction::SelectGoal(goal_id.clone()));
                        }
                    })
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(9.0))
                            .text_color(rgba_u32(0x94A3B8, 0.85))
                            .child("PARENT GOAL"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(0xE2E8F0))
                            .truncate()
                            .child(goal_label),
                    ),
            )
        })
        .child(
            div()
                .id("ops-panel-open-session")
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(rgba_u32(col_hex, 0.55))
                .bg(rgba_u32(0x0B1528, 0.9))
                .flex()
                .items_center()
                .justify_center()
                .font_family("Cascadia Mono")
                .text_size(px(10.5))
                .text_color(rgb(0xF8FAFC))
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand).hover(move |s| {
                        s.border_color(rgba_u32(col_hex, 0.95))
                            .bg(rgba_u32(0x13223D, 0.95))
                    })
                })
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit(handler_open.as_ref(), parked, OpsPanelAction::OpenSession(sid.clone()));
                })
                .child(">_ OPEN SESSION"),
        )
        .into_any_element()
}

fn render_session_row(session: &OpsPanelSession, props: &OpsPanelProps) -> AnyElement {
    let col_hex = session.accent_color();
    let sid = session.id.clone();
    let handler = props.on_action.clone();
    let parked = props.parked;

    div()
        .id(SharedString::from(format!("ops-panel-sess-{}", session.id)))
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(rgba_u32(col_hex, 0.35))
        .bg(rgba_u32(0x050B18, 0.82))
        .flex()
        .items_center()
        .gap(px(6.0))
        .when(!parked, |d| {
            d.cursor(CursorStyle::PointingHand).hover(move |s| {
                s.border_color(rgba_u32(col_hex, 0.92))
                    .bg(rgba_u32(0x0B1528, 0.95))
            })
        })
        .on_click(move |_: &ClickEvent, _w, _cx| {
            emit(handler.as_ref(), parked, OpsPanelAction::OpenSession(sid.clone()));
        })
        .child(
            div()
                .font_family("Cascadia Mono")
                .text_size(px(10.0))
                .text_color(rgb(col_hex))
                .child(">_"),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(px(11.0))
                .text_color(rgb(0xE2E8F0))
                .truncate()
                .child(if session.title.is_empty() {
                    session.id.clone()
                } else {
                    session.title.clone()
                }),
        )
        .child(
            div()
                .flex_none()
                .font_family("Cascadia Mono")
                .text_size(px(9.0))
                .text_color(rgba_u32(col_hex, 0.85))
                .child(session.state_label()),
        )
        .into_any_element()
}

fn pill_badge(label: &str, color_hex: u32) -> AnyElement {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(rgba_u32(color_hex, 0.45))
        .bg(rgba_u32(color_hex, 0.12))
        .font_family("Cascadia Mono")
        .text_size(px(9.5))
        .text_color(rgb(color_hex))
        .child(label.to_string())
        .into_any_element()
}

fn render_hints_footer(
    mode: &OpsPanelMode,
    parked: bool,
    handler: Option<&OpsPanelActionHandler>,
) -> AnyElement {
    let hints = ops_panel_hints(mode);
    let mut row = div()
        .px(px(12.0))
        .py(px(7.0))
        .border_t_1()
        .border_color(rgba_u32(0xFFFFFF, 0.08))
        .bg(rgba_u32(0x020617, 0.95))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0));

    for hint in hints {
        let action = hint.action.clone();
        let cb = handler.cloned();
        row = row.child(
            div()
                .id(SharedString::from(format!("ops-panel-hint-{}", hint.key)))
                .flex()
                .items_center()
                .gap(px(4.0))
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand)
                        .hover(|s| s.text_color(rgb(0xFFFFFF)))
                })
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit(cb.as_ref(), parked, action.clone());
                })
                .child(
                    div()
                        .px(px(4.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(rgba_u32(0x7DD3FC, 0.38))
                        .bg(rgba_u32(0x0B1528, 0.9))
                        .font_family("Cascadia Mono")
                        .text_size(px(9.5))
                        .text_color(rgb(0x7DD3FC))
                        .child(hint.key),
                )
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(9.5))
                        .text_color(rgba_u32(0xCBD5E1, 0.78))
                        .child(hint.label),
                ),
        );
    }

    row.into_any_element()
}

// ---------------------------------------------------------------------------
// Single-focus HUD card
// ---------------------------------------------------------------------------
//
// A seamless card that shows ONE goal of the focused sector at a time:
// - filter bar (`ALL` / `A` running / `W` waiting on you) with live counts,
// - stepper (`‹ 2 / 5 ›`) cycling through the filtered goals,
// - goal + sessions summary,
// - inline decisions: Approve (proposal), Allow / Deny (approval), Open, Close,
// - `F` / `D` / `V` / `A` / `W` keyboard-hint footer.

/// Top offset (logical px) where the Ops HUD card is anchored inside the Ops view.
pub const OPS_PANEL_ANCHOR_Y_PX: f32 = 16.0;

/// Smart filter applied to the goals of the focused sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpsFocusFilter {
    /// Every goal in the sector.
    #[default]
    All,
    /// `A`: goals with running work (goal or any session running).
    Active,
    /// `W`: goals waiting on the user (needs-you, proposal or approval pending).
    Waiting,
}

impl OpsFocusFilter {
    /// All filters in filter-bar order.
    pub const ALL: [OpsFocusFilter; 3] = [Self::All, Self::Active, Self::Waiting];

    /// Short key shown on the filter chip.
    pub fn key(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Active => "A",
            Self::Waiting => "W",
        }
    }

    /// Human label (tooltips / footer).
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Running",
            Self::Waiting => "Waiting",
        }
    }

    /// Accent color of the chip.
    pub fn color(self) -> u32 {
        match self {
            Self::All => 0x7DD3FC,
            Self::Active => RUN_BLUE,
            Self::Waiting => NEED_AMBER,
        }
    }

    /// Whether `goal` passes this filter.
    pub fn matches(self, goal: &OpsFocusGoal) -> bool {
        match self {
            Self::All => true,
            Self::Active => goal.is_active(),
            Self::Waiting => goal.is_waiting(),
        }
    }

    /// Pressing a filter key again toggles back to [`OpsFocusFilter::All`].
    pub fn toggled(self, current: OpsFocusFilter) -> OpsFocusFilter {
        if self == current {
            Self::All
        } else {
            self
        }
    }
}

/// A pending plan / proposal on a goal that the user can approve.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpsFocusProposal {
    pub id: String,
    pub summary: String,
    pub kind: String,
}

/// A pending tool/permission approval on a goal (Allow / Deny).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpsFocusApproval {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub session_id: Option<String>,
}

/// One goal shown by the focus card.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OpsFocusGoal {
    pub id: String,
    pub kind: String,
    pub goal_id: Option<i64>,
    pub title: String,
    pub full_prompt: Option<String>,
    pub summary: Option<String>,
    pub sector: String,
    pub ring: CosmicRing,
    pub status: Status,
    pub triage: Option<Triage>,
    pub why: Option<String>,
    pub waiting_since: Option<u64>,
    pub running: bool,
    pub wave: bool,
    pub autopilot: bool,
    pub gates: u32,
    pub tasks: u32,
    pub parked_count: u32,
    pub open_proposals: u32,
    pub approvals: u32,
    pub unseen: u32,
    pub done_at: Option<u64>,
    pub sessions: Vec<OpsPanelSession>,
    pub proposal: Option<OpsFocusProposal>,
    pub approval: Option<OpsFocusApproval>,
}

impl OpsFocusGoal {
    /// Builds a focus goal from a legacy [`OpsPanelItem`] (no proposal/approval).
    pub fn from_item(item: &OpsPanelItem) -> Self {
        Self {
            id: item.id.clone(),
            kind: "goal".to_string(),
            goal_id: None,
            title: item.display_title().to_string(),
            full_prompt: None,
            summary: None,
            sector: item.sector.clone(),
            ring: item.ring,
            status: item.status,
            triage: None,
            why: None,
            waiting_since: None,
            running: item.running,
            wave: item.wave,
            autopilot: false,
            gates: 0,
            tasks: 0,
            parked_count: 0,
            open_proposals: 0,
            approvals: 0,
            unseen: item.unseen,
            done_at: item.done_at,
            sessions: item.sessions.clone(),
            proposal: None,
            approval: None,
        }
    }

    /// Builds a focus goal straight from a [`CosmicBody`].
    pub fn from_body(body: &CosmicBody) -> Self {
        let mut g = Self::from_item(&OpsPanelItem::from_body(body));
        g.kind = if body.kind.is_empty() {
            "goal".to_string()
        } else {
            body.kind.clone()
        };
        g.goal_id = body.goal_id;
        g.full_prompt = body.full_title.clone();
        g.summary = body
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        g.waiting_since = body.waiting_since;
        g.autopilot = body.autopilot;
        g.gates = body.gates;
        g.tasks = body.tasks;
        g.parked_count = body.parked;
        g.open_proposals = body.open_proposals.max(body.proposals.len() as u32);
        g.approvals = body.approvals.max(body.approval_requests.len() as u32);
        g
    }

    /// Number of sessions currently running.
    pub fn running_sessions(&self) -> usize {
        self.sessions.iter().filter(|s| s.running).count()
    }

    /// Goal has live work (goal itself or any session running).
    pub fn is_active(&self) -> bool {
        self.running || self.status == Status::Run || self.running_sessions() > 0
    }

    /// Goal is waiting on the user.
    pub fn is_waiting(&self) -> bool {
        self.status == Status::Now
            || self.proposal.is_some()
            || self.approval.is_some()
            || self.triage.is_some_and(Triage::needs_you)
    }

    /// Accent color for the goal.
    pub fn accent_color(&self) -> u32 {
        if let Some(t) = self.triage {
            triage_color(t)
        } else if self.approval.is_some() || self.proposal.is_some() {
            NEED_AMBER
        } else {
            status_color(self.status, self.wave)
        }
    }

    /// Who the quick chat (`N`) talks to: the session most likely waiting on the user
    /// (finished-unread, then running, then first listed), else the goal itself.
    pub fn quick_chat_target(&self) -> String {
        self.sessions
            .iter()
            .find(|s| s.unseen && !s.running)
            .or_else(|| self.sessions.iter().find(|s| s.running))
            .or_else(|| self.sessions.first())
            .map_or_else(|| self.id.clone(), |s| s.id.clone())
    }

    /// Whether `target` (a quick chat target) is this goal or one of its sessions.
    pub fn owns_chat_target(&self, target: &str) -> bool {
        self.id == target || self.sessions.iter().any(|s| s.id == target)
    }

    /// One-line sessions summary, e.g. `3 >_ · 1 running · 1 error`.
    pub fn sessions_summary(&self) -> String {
        if self.sessions.is_empty() {
            return "No sessions".to_string();
        }
        let mut out = format!("{} >_", self.sessions.len());
        let run = self.running_sessions();
        if run > 0 {
            out.push_str(&format!(" · {run} running"));
        }
        let err = self.sessions.iter().filter(|s| s.error).count();
        if err > 0 {
            out.push_str(&format!(" · {err} error"));
        }
        let unread = self.sessions.iter().filter(|s| s.unseen && !s.running).count();
        if unread > 0 {
            out.push_str(&format!(" · {unread} unread"));
        }
        out
    }
}

/// Actions emitted by [`render_ops_focus_card`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsFocusAction {
    SetFilter(OpsFocusFilter),
    /// Move the stepper by `-1` / `+1` (wraps).
    Step(i32),
    ToggleFullPrompt(String),
    StartRename(String),
    CommitRename,
    CancelRename,
    ApproveProposal { goal_id: String, proposal_id: String },
    AllowApproval { goal_id: String, approval_id: String },
    DenyApproval { goal_id: String, approval_id: String },
    OpenGoal(String),
    OpenSession(String),
    /// Open (or retarget) the compact quick chat on a session id or goal body id.
    QuickChat(String),
    FocusSector(String),
    OpenDrawer,
    ToggleView,
    Close,
}

/// Callback type for [`OpsFocusCardProps::on_action`].
pub type OpsFocusActionHandler = Arc<dyn Fn(OpsFocusAction) + Send + Sync>;

/// Input properties for [`render_ops_focus_card`].
#[derive(Clone, Default)]
pub struct OpsFocusCardProps {
    pub sector: String,
    pub goals: Vec<OpsFocusGoal>,
    pub filter: OpsFocusFilter,
    /// Stepper position inside the *filtered* list (clamped when rendering).
    pub index: usize,
    pub now_ms: u64,
    pub parked: bool,
    /// Responsive card width computed by the host view (`None` falls back to `OPS_FOCUS_CARD_WIDTH`).
    pub width: Option<f32>,
    /// Maximum height in logical pixels so the card stays inside the viewport and scrolls cleanly.
    pub max_height: Option<f32>,
    /// Session id / goal body id of the docked quick chat, when one is open. The card then widens
    /// to the chat column, drops its footer and routes session-row clicks to the chat.
    pub chat_target: Option<String>,
    /// Goal id whose full original prompt is currently expanded.
    pub full_prompt_id: Option<String>,
    /// Active inline title rename `(goal_id, text_buffer)`.
    pub rename: Option<(String, TextBuffer)>,
    pub on_action: Option<OpsFocusActionHandler>,
}

impl fmt::Debug for OpsFocusCardProps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpsFocusCardProps")
            .field("sector", &self.sector)
            .field("goals", &self.goals)
            .field("filter", &self.filter)
            .field("index", &self.index)
            .field("now_ms", &self.now_ms)
            .field("parked", &self.parked)
            .field("chat_target", &self.chat_target)
            .field("full_prompt_id", &self.full_prompt_id)
            .field("renaming", &self.rename.as_ref().map(|(id, _)| id))
            .field("has_on_action", &self.on_action.is_some())
            .finish()
    }
}

impl OpsFocusCardProps {
    pub fn new(sector: impl Into<String>, goals: Vec<OpsFocusGoal>) -> Self {
        Self {
            sector: sector.into(),
            goals,
            ..Default::default()
        }
    }

    pub fn with_on_action(mut self, handler: OpsFocusActionHandler) -> Self {
        self.on_action = Some(handler);
        self
    }

    /// Goals passing `filter`.
    pub fn filtered_by(&self, filter: OpsFocusFilter) -> Vec<&OpsFocusGoal> {
        self.goals.iter().filter(|g| filter.matches(g)).collect()
    }

    /// Goals passing the active filter.
    pub fn filtered(&self) -> Vec<&OpsFocusGoal> {
        self.filtered_by(self.filter)
    }

    /// Count for a filter chip.
    pub fn count(&self, filter: OpsFocusFilter) -> usize {
        self.goals.iter().filter(|g| filter.matches(g)).count()
    }

    /// Clamped stepper position and total (`(0, 0)` when empty).
    pub fn position(&self) -> (usize, usize) {
        let total = self.count(self.filter);
        if total == 0 {
            (0, 0)
        } else {
            (self.index.min(total - 1), total)
        }
    }

    /// Goal currently in focus.
    pub fn current(&self) -> Option<&OpsFocusGoal> {
        let (idx, total) = self.position();
        if total == 0 {
            None
        } else {
            self.filtered().into_iter().nth(idx)
        }
    }
}

/// Wrapping stepper arithmetic: new index after moving `delta` within `len` items.
pub fn ops_focus_step(index: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let len_i = len as i64;
    ((index.min(len - 1) as i64 + delta as i64).rem_euclid(len_i)) as usize
}

/// Footer hint definition for the focus card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsFocusHint {
    pub key: &'static str,
    pub label: &'static str,
    pub action: OpsFocusAction,
    /// Highlighted (e.g. the active filter).
    pub active: bool,
}

/// Returns the `F` / `D` / `V` / `N` hints of the focus card footer (`A` / `W` live in the
/// filter bar right under the header).
pub fn ops_focus_hints(props: &OpsFocusCardProps) -> [OpsFocusHint; 4] {
    let focus_target = props
        .current()
        .map(|g| g.sector.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| props.sector.clone());
    [
        OpsFocusHint {
            key: "F",
            label: "Focus",
            action: OpsFocusAction::FocusSector(focus_target),
            active: false,
        },
        OpsFocusHint {
            key: "D",
            label: "Drawer",
            action: OpsFocusAction::OpenDrawer,
            active: false,
        },
        OpsFocusHint {
            key: "V",
            label: "View",
            action: OpsFocusAction::ToggleView,
            active: false,
        },
        OpsFocusHint {
            key: "N",
            label: "Chat",
            action: OpsFocusAction::QuickChat(
                props
                    .current()
                    .map(OpsFocusGoal::quick_chat_target)
                    .unwrap_or_default(),
            ),
            active: props.chat_target.is_some(),
        },
    ]
}

fn emit_focus(handler: Option<&OpsFocusActionHandler>, parked: bool, action: OpsFocusAction) {
    if !parked {
        if let Some(cb) = handler {
            cb(action);
        }
    }
}

/// Renders the seamless single-focus HUD card.
pub fn render_ops_focus_card(props: &OpsFocusCardProps) -> AnyElement {
    let current = props.current().cloned();
    let accent = current.as_ref().map(|g| g.accent_color()).unwrap_or(RUN_BLUE);

    let card_w = props.width.unwrap_or(if props.chat_target.is_some() {
        OPS_QUICK_CHAT_WIDTH
    } else {
        OPS_FOCUS_CARD_WIDTH
    });

    let mut card = div()
        .id("ops-focus-card")
        .w(px(card_w))
        .when_some(props.max_height, |d, mh| d.max_h(px(mh)))
        .rounded(px(12.0))
        .border_1()
        .border_color(rgba_u32(accent, 0.34))
        .bg(rgba_u32(0x020617, 0.92))
        .shadow_lg()
        .flex()
        .flex_col()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        // Accent hairline across the top edge ties the card to the selected node's colour.
        .child(div().flex_none().h(px(2.0)).w_full().bg(rgba_u32(accent, 0.78)))
        .child(div().flex_none().child(render_focus_top(props)))
        .child(div().flex_none().child(render_focus_filter_bar(props)));

    card = match current {
        Some(goal) => card.child(render_focus_goal(&goal, props)),
        None => card.child(
            div()
                .mx(px(14.0))
                .mb(px(12.0))
                .py(px(28.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(rgba_u32(0xFFFFFF, 0.06))
                .flex()
                .items_center()
                .justify_center()
                .font_family("Cascadia Mono")
                .text_size(px(11.5))
                .text_color(rgba_u32(OPEN_SLATE, 0.8))
                .child(match props.filter {
                    OpsFocusFilter::All => "NO GOALS IN SECTOR",
                    OpsFocusFilter::Active => "NOTHING RUNNING",
                    OpsFocusFilter::Waiting => "NOTHING WAITING ON YOU",
                }),
        ),
    };

    // With the quick chat docked right below, the card stays compact: no hint footer.
    card.when(props.chat_target.is_none(), |c| {
        c.child(div().flex_none().child(render_focus_footer(props)))
    })
    .into_any_element()
}

fn focus_icon_button(
    id: &'static str,
    glyph: &'static str,
    enabled: bool,
    handler: Option<OpsFocusActionHandler>,
    action: OpsFocusAction,
) -> AnyElement {
    div()
        .id(id)
        .size(px(26.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgba_u32(0xFFFFFF, if enabled { 0.1 } else { 0.04 }))
        .flex()
        .items_center()
        .justify_center()
        .font_family("Cascadia Mono")
        .text_size(px(13.0))
        .text_color(rgba_u32(0xCBD5E1, if enabled { 0.85 } else { 0.3 }))
        .when(enabled, |d| {
            d.cursor(CursorStyle::PointingHand).hover(|s| {
                s.bg(rgba_u32(0xFFFFFF, 0.08))
                    .border_color(rgba_u32(0xFFFFFF, 0.3))
                    .text_color(rgb(0xFFFFFF))
            })
        })
        .on_click(move |_: &ClickEvent, _w, _cx| {
            if enabled {
                emit_focus(handler.as_ref(), false, action.clone());
            }
        })
        .child(glyph)
        .into_any_element()
}

fn render_focus_top(props: &OpsFocusCardProps) -> AnyElement {
    let (idx, total) = props.position();
    let can_step = total > 1 && !props.parked;
    let stepper_label = if total == 0 {
        "0 / 0".to_string()
    } else {
        format!("{} / {}", idx + 1, total)
    };
    let sector = if props.sector.is_empty() {
        "ALL SECTORS".to_string()
    } else {
        props.sector.to_uppercase()
    };
    let n = props.goals.len();
    let eyebrow = format!("SECTOR · {n} GOAL{}", if n == 1 { "" } else { "S" });

    div()
        .px(px(16.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.0))
                        .text_color(rgba_u32(0x7DD3FC, 0.8))
                        .child(eyebrow),
                )
                .child(
                    div()
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xF8FAFC))
                        .truncate()
                        .child(sector),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(focus_icon_button(
                    "ops-focus-prev",
                    "‹",
                    can_step,
                    props.on_action.clone(),
                    OpsFocusAction::Step(-1),
                ))
                .child(
                    div()
                        .min_w(px(44.0))
                        .flex()
                        .justify_center()
                        .font_family("Cascadia Mono")
                        .text_size(px(11.5))
                        .text_color(rgba_u32(0xE2E8F0, 0.9))
                        .child(stepper_label),
                )
                .child(focus_icon_button(
                    "ops-focus-next",
                    "›",
                    can_step,
                    props.on_action.clone(),
                    OpsFocusAction::Step(1),
                ))
                .child(div().w(px(4.0)))
                .child(focus_icon_button(
                    "ops-focus-close",
                    "✕",
                    !props.parked,
                    props.on_action.clone(),
                    OpsFocusAction::Close,
                )),
        )
        .into_any_element()
}

/// Segmented `All / [A] Running / [W] Waiting` filter row, each segment with its live count.
fn render_focus_filter_bar(props: &OpsFocusCardProps) -> AnyElement {
    let mut bar = div().px(px(16.0)).pb(px(12.0)).flex().items_center().gap(px(6.0));
    for filter in OpsFocusFilter::ALL {
        let active = props.filter == filter;
        let col = filter.color();
        let count = props.count(filter);
        let cb = props.on_action.clone();
        let parked = props.parked;
        bar = bar.child(
            div()
                .id(SharedString::from(format!("ops-focus-filter-{}", filter.key())))
                .flex_1()
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(rgba_u32(col, if active { 0.85 } else { 0.2 }))
                .bg(rgba_u32(col, if active { 0.16 } else { 0.03 }))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.border_color(rgba_u32(col, 0.8)).bg(rgba_u32(col, 0.1)))
                })
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit_focus(cb.as_ref(), parked, OpsFocusAction::SetFilter(filter));
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(filter != OpsFocusFilter::All, |d| {
                            d.child(
                                div()
                                    .px(px(4.0))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(rgba_u32(col, if active { 0.9 } else { 0.45 }))
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.0))
                                    .text_color(rgb(col))
                                    .child(filter.key()),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.5))
                                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .text_color(rgba_u32(0xE2E8F0, if active { 1.0 } else { 0.7 }))
                                .child(filter.label()),
                        ),
                )
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba_u32(
                            col,
                            if active {
                                1.0
                            } else if count > 0 {
                                0.8
                            } else {
                                0.4
                            },
                        ))
                        .child(count.to_string()),
                ),
        );
    }
    bar.into_any_element()
}

fn focus_button(
    id: SharedString,
    label: &'static str,
    color: u32,
    primary: bool,
    parked: bool,
    handler: Option<OpsFocusActionHandler>,
    action: OpsFocusAction,
) -> AnyElement {
    div()
        .id(id)
        .h(px(30.0))
        .px(px(14.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(rgba_u32(color, if primary { 0.7 } else { 0.32 }))
        .bg(rgba_u32(color, if primary { 0.2 } else { 0.05 }))
        .flex()
        .items_center()
        .justify_center()
        .font_family("Cascadia Mono")
        .text_size(px(11.5))
        .when(primary, |d| d.font_weight(FontWeight::SEMIBOLD))
        .text_color(rgb(if primary { 0xF8FAFC } else { color }))
        .when(!parked, |d| {
            d.cursor(CursorStyle::PointingHand).hover(move |s| {
                s.border_color(rgba_u32(color, 0.95))
                    .bg(rgba_u32(color, 0.3))
            })
        })
        .on_click(move |_: &ClickEvent, _w, _cx| {
            emit_focus(handler.as_ref(), parked, action.clone());
        })
        .child(label)
        .into_any_element()
}

/// Compact session cap in the focus card so it stays scannable and never dominates the viewport.
const FOCUS_CARD_MAX_SESSIONS: usize = 2;
/// Single session row while the quick chat is docked under the card.
const FOCUS_CARD_MAX_SESSIONS_CHAT: usize = 1;

/// Strips raw markdown syntax (links, inline code, bold/italic, headings, bullet dumps) and
/// extracts a calm, readable plain-text takeaway capped at `max_chars`.
pub fn clean_triage_snippet(raw: &str, max_chars: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut in_code_fence = false;

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        if trimmed.is_empty() {
            // Once we have a solid opening summary, stop before verbose follow-up sections.
            if !parts.is_empty() {
                break;
            }
            continue;
        }
        // Horizontal rules or markdown subheadings after our opening summary -> stop.
        if trimmed.chars().all(|c| c == '-' || c == '=' || c == '*' || c == '_') && trimmed.len() >= 3
        {
            if !parts.is_empty() {
                break;
            }
            continue;
        }
        let is_heading = trimmed.starts_with('#');
        let is_bullet = trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("• ");
        if !parts.is_empty() && (is_heading || is_bullet) {
            break;
        }

        let line = if is_heading {
            trimmed.trim_start_matches('#').trim()
        } else if is_bullet {
            trimmed[2..].trim()
        } else {
            trimmed
        };
        let cleaned = strip_inline_markdown(line);
        if !cleaned.is_empty() {
            parts.push(cleaned);
            if parts.len() >= 2 {
                break;
            }
        }
    }

    let joined = parts.join(" ");
    let collapsed = collapse_whitespace(&joined);
    truncate_words(&collapsed, max_chars)
}

fn strip_inline_markdown(s: &str) -> String {
    // 1. Replace markdown links `[label](url)` with `label`.
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(close_bracket) = s[i + 1..].find(']') {
                let label_end = i + 1 + close_bracket;
                if label_end + 1 < bytes.len() && bytes[label_end + 1] == b'(' {
                    if let Some(close_paren) = s[label_end + 2..].find(')') {
                        let label = &s[i + 1..label_end];
                        out.push_str(label);
                        i = label_end + 2 + close_paren + 1;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    // 2. Strip inline code ticks, bold/strikethrough markers, and stray emphasis.
    out = out
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "");
    out
}

fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn truncate_words(s: &str, max_chars: usize) -> String {
    if max_chars == 0 || s.chars().count() <= max_chars {
        return s.to_string();
    }
    let cutoff: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    let trimmed = match cutoff.rfind(' ') {
        Some(idx) if idx > max_chars / 2 => &cutoff[..idx],
        _ => cutoff.as_str(),
    };
    format!("{}…", trimmed.trim_end_matches(|c: char| matches!(c, ',' | ';' | ':' | '-')))
}

fn render_focus_goal(goal: &OpsFocusGoal, props: &OpsFocusCardProps) -> AnyElement {
    let col = goal.accent_color();
    let parked = props.parked;
    let cb = props.on_action.clone();
    let chat_target = props.chat_target.as_deref();
    let is_chatting_here = chat_target.is_some_and(|t| goal.owns_chat_target(t));
    let has_blocking_decision = goal.approval.is_some() || goal.proposal.is_some();

    // Calm, high-signal status strip: goal ID + primary status/age + only essential flags.
    let mut badges = div().flex().flex_wrap().items_center().gap(px(6.0));
    let kind_tag = if let Some(gid) = goal.goal_id {
        format!("#{gid}")
    } else if goal.kind.eq_ignore_ascii_case("session") {
        "SESSION".to_string()
    } else {
        "GOAL".to_string()
    };
    badges = badges.child(pill_badge(&kind_tag, 0x94A3B8));
    if let Some(triage) = goal.triage {
        let tcol = triage_color(triage);
        let status_chip = if triage.needs_you() {
            if let Some(ws) = goal.waiting_since {
                format!("{} · {}", triage_label(triage), ago(ws, props.now_ms))
            } else {
                triage_label(triage).to_string()
            }
        } else if triage == Triage::Done {
            if let Some(done_at) = goal.done_at {
                format!("DONE · {}", ago(done_at, props.now_ms))
            } else {
                "DONE".to_string()
            }
        } else {
            triage_label(triage).to_string()
        };
        badges = badges.child(pill_badge(&status_chip, tcol));
    } else {
        badges = badges.child(pill_badge(
            status_label(goal.status, goal.wave),
            status_color(goal.status, goal.wave),
        ));
    }
    if goal.autopilot {
        badges = badges.child(pill_badge("AUTOPILOT", RUN_BLUE));
    }
    if goal.gates > 0 && !has_blocking_decision {
        badges = badges.child(pill_badge(
            &format!("{} GATE{}", goal.gates, if goal.gates == 1 { "" } else { "S" }),
            NEED_AMBER,
        ));
    }
    if goal.unseen > 0 {
        badges = badges.child(pill_badge(&format!("{} UNSEEN", goal.unseen), DONE_GREEN));
    }

    // Compact sessions list: single-line rows (`>_ Title [STATE]`) without raw-markdown dumps.
    let mut sessions_col = div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .p(px(5.0))
        .rounded(px(8.0))
        .bg(rgba_u32(0x020617, 0.52))
        .border_1()
        .border_color(rgba_u32(0xFFFFFF, 0.06));
    let max_sessions = if chat_target.is_some() {
        FOCUS_CARD_MAX_SESSIONS_CHAT
    } else {
        FOCUS_CARD_MAX_SESSIONS
    };
    for sess in goal.sessions.iter().take(max_sessions) {
        let sid = sess.id.clone();
        let scol = sess.accent_color();
        let scb = cb.clone();
        let chatting = chat_target == Some(sess.id.as_str());
        let row_action = if chat_target.is_some() {
            OpsFocusAction::QuickChat(sid.clone())
        } else {
            OpsFocusAction::OpenSession(sid.clone())
        };
        let row_el = div()
            .id(SharedString::from(format!("ops-focus-sess-{}", sess.id)))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .when(chatting, |d| {
                d.bg(rgba_u32(0x38BDF8, 0.12))
                    .border_1()
                    .border_color(rgba_u32(0x38BDF8, 0.45))
            })
            .when(!parked, |d| {
                d.cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(rgba_u32(0xFFFFFF, 0.06)))
            })
            .on_click(move |_: &ClickEvent, _w, _cx| {
                emit_focus(scb.as_ref(), parked, row_action.clone());
            })
            .child(
                div()
                    .flex_none()
                    .font_family("Cascadia Mono")
                    .text_size(px(10.0))
                    .text_color(rgb(scol))
                    .child(">_"),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_size(px(12.0))
                    .text_color(rgb(0xE2E8F0))
                    .truncate()
                    .child(if sess.title.is_empty() {
                        sess.id.clone()
                    } else {
                        sess.title.clone()
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(3.0))
                    .bg(rgba_u32(scol, 0.14))
                    .font_family("Cascadia Mono")
                    .text_size(px(9.0))
                    .text_color(rgba_u32(scol, 0.95))
                    .child(sess.state_label()),
            );
        sessions_col = sessions_col.child(row_el);
    }
    if goal.sessions.len() > max_sessions {
        sessions_col = sessions_col.child(
            div()
                .px(px(8.0))
                .py(px(2.0))
                .font_family("Cascadia Mono")
                .text_size(px(9.5))
                .text_color(rgba_u32(OPEN_SLATE, 0.85))
                .child(format!(
                    "+{} more in Console",
                    goal.sessions.len() - max_sessions
                )),
        );
    }

    // Dedicated decision callout (approval or proposal) with cleaned plain-text summary.
    let decision_card: Option<AnyElement> = if let Some(approval) = &goal.approval {
        let clean_approval = clean_triage_snippet(&approval.summary, 180);
        let mut header_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(NEED_AMBER))
                            .child("NEEDS YOUR APPROVAL"),
                    )
                    .when(!approval.tool.is_empty(), |d| {
                        d.child(pill_badge(&approval.tool, NEED_AMBER))
                    }),
            );
        if goal.approvals > 1 {
            header_row = header_row.child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(9.5))
                    .text_color(rgba_u32(NEED_AMBER, 0.8))
                    .child(format!("+{} more", goal.approvals - 1)),
            );
        }
        let decision_btns = div()
            .pt(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(focus_button(
                "ops-focus-allow".into(),
                "Allow",
                DONE_GREEN,
                true,
                parked,
                cb.clone(),
                OpsFocusAction::AllowApproval {
                    goal_id: goal.id.clone(),
                    approval_id: approval.id.clone(),
                },
            ))
            .child(focus_button(
                "ops-focus-deny".into(),
                "Deny",
                ERROR_RED,
                false,
                parked,
                cb.clone(),
                OpsFocusAction::DenyApproval {
                    goal_id: goal.id.clone(),
                    approval_id: approval.id.clone(),
                },
            ));
        Some(
            div()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .border_l_2()
                .border_color(rgba_u32(NEED_AMBER, 0.9))
                .bg(rgba_u32(NEED_AMBER, 0.09))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(header_row)
                .when(!clean_approval.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(rgb(0xF1F5F9))
                            .line_clamp(3)
                            .child(clean_approval),
                    )
                })
                .child(decision_btns)
                .into_any_element(),
        )
    } else if let Some(proposal) = &goal.proposal {
        let clean_proposal = clean_triage_snippet(&proposal.summary, 180);
        let mut header_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(NEED_AMBER))
                            .child("NEXT STEP"),
                    )
                    .when(!proposal.kind.is_empty(), |d| {
                        d.child(pill_badge(&proposal.kind.to_uppercase(), NEED_AMBER))
                    }),
            );
        if goal.open_proposals > 1 {
            header_row = header_row.child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(9.5))
                    .text_color(rgba_u32(NEED_AMBER, 0.8))
                    .child(format!("+{} more", goal.open_proposals - 1)),
            );
        }
        let decision_btns = div()
            .pt(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(focus_button(
                "ops-focus-approve".into(),
                "Approve Step",
                NEED_AMBER,
                true,
                parked,
                cb.clone(),
                OpsFocusAction::ApproveProposal {
                    goal_id: goal.id.clone(),
                    proposal_id: proposal.id.clone(),
                },
            ));
        Some(
            div()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .border_l_2()
                .border_color(rgba_u32(NEED_AMBER, 0.9))
                .bg(rgba_u32(NEED_AMBER, 0.09))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(header_row)
                .when(!clean_proposal.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(rgb(0xF1F5F9))
                            .line_clamp(3)
                            .child(clean_proposal),
                    )
                })
                .child(decision_btns)
                .into_any_element(),
        )
    } else {
        None
    };

    // Pinned bottom primary action bar: Reply / Chat + Open Console, always visible.
    let reply_btn = div().flex_1().child(
        div()
            .id("ops-focus-chat")
            .w_full()
            .h(px(34.0))
            .px(px(14.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(rgba_u32(
                0x38BDF8,
                if is_chatting_here || !has_blocking_decision { 0.8 } else { 0.42 },
            ))
            .bg(rgba_u32(
                0x38BDF8,
                if is_chatting_here {
                    0.26
                } else if !has_blocking_decision {
                    0.18
                } else {
                    0.08
                },
            ))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .font_family("Cascadia Mono")
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xF8FAFC))
            .when(!parked, |d| {
                d.cursor(CursorStyle::PointingHand).hover(|s| {
                    s.border_color(rgba_u32(0x38BDF8, 0.98))
                        .bg(rgba_u32(0x38BDF8, 0.3))
                })
            })
            .on_click({
                let cb_chat = cb.clone();
                let target = goal.quick_chat_target();
                move |_: &ClickEvent, _w, _cx| {
                    emit_focus(cb_chat.as_ref(), parked, OpsFocusAction::QuickChat(target.clone()));
                }
            })
            .child(if is_chatting_here {
                "Replying · N"
            } else {
                "Quick Reply · N"
            }),
    );

    let open_btn = div().flex_1().child(
        div()
            .id("ops-focus-open")
            .w_full()
            .h(px(34.0))
            .px(px(14.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(rgba_u32(0x94A3B8, 0.35))
            .bg(rgba_u32(0x94A3B8, 0.08))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .font_family("Cascadia Mono")
            .text_size(px(11.5))
            .text_color(rgb(0xE2E8F0))
            .when(!parked, |d| {
                d.cursor(CursorStyle::PointingHand).hover(|s| {
                    s.border_color(rgba_u32(0x7DD3FC, 0.85))
                        .bg(rgba_u32(0x7DD3FC, 0.18))
                        .text_color(rgb(0xFFFFFF))
                })
            })
            .on_click({
                let cb_open = cb.clone();
                let gid = goal.id.clone();
                move |_: &ClickEvent, _w, _cx| {
                    emit_focus(cb_open.as_ref(), parked, OpsFocusAction::OpenGoal(gid.clone()));
                }
            })
            .child("Open Console · Enter"),
    );

    let actions = div()
        .flex_none()
        .pt(px(10.0))
        .border_t_1()
        .border_color(rgba_u32(0xFFFFFF, 0.07))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(reply_btn)
        .child(open_btn);

    let sessions_label = format!("SESSIONS · {}", goal.sessions_summary().to_uppercase());
    let rename_buf = props
        .rename
        .as_ref()
        .and_then(|(id, buf)| (id == &goal.id).then_some(buf));
    let has_full_prompt = goal
        .full_prompt
        .as_deref()
        .is_some_and(|fp| !fp.is_empty() && fp != goal.title);
    let show_full_prompt =
        has_full_prompt && props.full_prompt_id.as_deref() == Some(goal.id.as_str());

    // Single concise plain-text context blurb (no raw markdown, no duplicating the decision box).
    let context_snippet: Option<String> = if has_blocking_decision {
        goal.summary
            .as_deref()
            .map(|s| clean_triage_snippet(s, 200))
            .filter(|s| !s.is_empty())
    } else {
        let raw = goal
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| goal.why.as_deref().map(str::trim).filter(|s| !s.is_empty()));
        raw.map(|s| clean_triage_snippet(s, 200))
            .filter(|s| !s.is_empty())
    };

    let title_block: AnyElement = if let Some(buf) = rename_buf {
        let cb_save = props.on_action.clone();
        let cb_cancel = props.on_action.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgba_u32(RUN_BLUE, 0.75))
                    .bg(rgba_u32(0x020617, 0.92))
                    .text_size(px(14.0))
                    .child(render_text_buffer(
                        buf,
                        "Goal title...",
                        TextInputRenderStyle {
                            focused: true,
                            caret_visible: true,
                            line_height: 20.0,
                            text_color: 0xF8FAFC,
                            placeholder_color: 0x64748B,
                            caret_color: RUN_BLUE,
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(focus_button(
                        "ops-focus-rename-save".into(),
                        "Save",
                        DONE_GREEN,
                        true,
                        parked,
                        cb_save,
                        OpsFocusAction::CommitRename,
                    ))
                    .child(focus_button(
                        "ops-focus-rename-cancel".into(),
                        "Cancel",
                        0x94A3B8,
                        false,
                        parked,
                        cb_cancel,
                        OpsFocusAction::CancelRename,
                    )),
            )
            .into_any_element()
    } else {
        let cb_rename = props.on_action.clone();
        let gid_rename = goal.id.clone();
        let cb_prompt = props.on_action.clone();
        let gid_prompt = goal.id.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .child(
                        div()
                            .mt(px(7.0))
                            .size(px(9.0))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(col)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(15.5))
                            .line_height(px(21.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xF8FAFC))
                            .line_clamp(2)
                            .child(goal.title.clone()),
                    )
                    .when(!parked, |d| {
                        d.child(
                            div()
                                .id("ops-focus-rename-btn")
                                .flex_none()
                                .h(px(24.0))
                                .px(px(7.0))
                                .rounded(px(5.0))
                                .border_1()
                                .border_color(rgba_u32(0xFFFFFF, 0.08))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(4.0))
                                .font_family("Cascadia Mono")
                                .text_size(px(10.0))
                                .text_color(rgba_u32(0x94A3B8, 0.85))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|s| {
                                    s.border_color(rgba_u32(RUN_BLUE, 0.55))
                                        .bg(rgba_u32(RUN_BLUE, 0.12))
                                        .text_color(rgb(0xF8FAFC))
                                })
                                .on_click(move |_: &ClickEvent, _w, _cx| {
                                    emit_focus(
                                        cb_rename.as_ref(),
                                        false,
                                        OpsFocusAction::StartRename(gid_rename.clone()),
                                    );
                                })
                                .child("✎ R"),
                        )
                    }),
            )
            .when(has_full_prompt, |d| {
                d.child(
                    div()
                        .pl(px(19.0))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id("ops-focus-full-prompt-toggle")
                                .font_family("Cascadia Mono")
                                .text_size(px(10.0))
                                .text_color(rgba_u32(0x7DD3FC, 0.82))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|s| s.text_color(rgb(0xFFFFFF)))
                                .on_click(move |_: &ClickEvent, _w, _cx| {
                                    emit_focus(
                                        cb_prompt.as_ref(),
                                        false,
                                        OpsFocusAction::ToggleFullPrompt(gid_prompt.clone()),
                                    );
                                })
                                .child(if show_full_prompt {
                                    "▾ Hide full prompt · E"
                                } else {
                                    "▸ Full prompt · E"
                                }),
                        ),
                )
            })
            .when(show_full_prompt, |d| {
                let fp = goal.full_prompt.clone().unwrap_or_default();
                d.child(
                    div()
                        .mt(px(3.0))
                        .px(px(11.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .bg(rgba_u32(0x020617, 0.78))
                        .border_1()
                        .border_color(rgba_u32(0xFFFFFF, 0.08))
                        .text_size(px(12.0))
                        .line_height(px(17.5))
                        .text_color(rgba_u32(0xCBD5E1, 0.94))
                        .line_clamp(6)
                        .child(fp),
                )
            })
            .into_any_element()
    };

    let situation_well = context_snippet.map(|text| {
        div()
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(7.0))
            .border_l_2()
            .border_color(rgba_u32(col, 0.55))
            .bg(rgba_u32(0x020617, 0.48))
            .text_size(px(12.5))
            .line_height(px(18.5))
            .text_color(rgb(0xCBD5E1))
            .line_clamp(3)
            .child(text)
    });

    let scroll_body = div()
        .id("ops-focus-body-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .pb(px(4.0))
        .child(badges)
        .child(title_block)
        .when_some(situation_well, |d, well| d.child(well))
        .when_some(decision_card, |d, card| d.child(card))
        .when(!goal.sessions.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(9.5))
                            .text_color(rgba_u32(0x94A3B8, 0.85))
                            .child(sessions_label),
                    )
                    .child(sessions_col),
            )
        });

    div()
        .mx(px(14.0))
        .mb(px(12.0))
        .px(px(14.0))
        .py(px(12.0))
        .flex_1()
        .min_h_0()
        .rounded(px(10.0))
        .bg(rgba_u32(0x0B1528, 0.76))
        .border_1()
        .border_color(rgba_u32(col, 0.24))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(scroll_body)
        .child(actions)
        .into_any_element()
}

fn render_focus_footer(props: &OpsFocusCardProps) -> AnyElement {
    let mut row = div()
        .px(px(16.0))
        .py(px(9.0))
        .border_t_1()
        .border_color(rgba_u32(0xFFFFFF, 0.06))
        .bg(rgba_u32(0x000000, 0.18))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0));

    for hint in ops_focus_hints(props) {
        let action = hint.action.clone();
        let cb = props.on_action.clone();
        let parked = props.parked;
        let key_col = if hint.active { NEED_AMBER } else { 0x7DD3FC };
        row = row.child(
            div()
                .id(SharedString::from(format!("ops-focus-hint-{}", hint.key)))
                .flex()
                .items_center()
                .gap(px(5.0))
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand)
                        .hover(|s| s.text_color(rgb(0xFFFFFF)))
                })
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit_focus(cb.as_ref(), parked, action.clone());
                })
                .child(
                    div()
                        .px(px(5.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(rgba_u32(key_col, if hint.active { 0.8 } else { 0.38 }))
                        .bg(rgba_u32(key_col, if hint.active { 0.18 } else { 0.0 }))
                        .font_family("Cascadia Mono")
                        .text_size(px(10.0))
                        .text_color(rgb(key_col))
                        .child(hint.key),
                )
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.0))
                        .text_color(rgba_u32(0xCBD5E1, 0.75))
                        .child(hint.label),
                ),
        );
    }
    row.into_any_element()
}

// ───────────────────────────── Triage Queue Column & Overview Tiles ─────────────────────────────

/// Uppercase chip label for a [`Triage`] state.
pub fn triage_label(triage: Triage) -> &'static str {
    match triage {
        Triage::NeedsAnswer => "NEEDS ANSWER",
        Triage::NeedsApprove => "APPROVE",
        Triage::Failed => "FAILED",
        Triage::Stalled => "STALLED",
        Triage::Running => "RUNNING",
        Triage::Done => "DONE",
        Triage::NotStarted => "IDLE",
    }
}

/// Accent color for a [`Triage`] state.
pub fn triage_color(triage: Triage) -> u32 {
    match triage {
        Triage::NeedsAnswer | Triage::NeedsApprove => NEED_AMBER,
        Triage::Failed => ERROR_RED,
        Triage::Stalled => 0xF97316,
        Triage::Running => RUN_BLUE,
        Triage::Done => DONE_GREEN,
        Triage::NotStarted => OPEN_SLATE,
    }
}

/// One-line explanation of why a goal sits in its current [`Triage`] bucket.
pub fn why_line_for_body(
    body: &CosmicBody,
    triage: Triage,
    waiting_since: Option<u64>,
    now_ms: u64,
) -> String {
    if let Some(a) = body.approval_requests.first() {
        return if a.summary.is_empty() {
            format!("Waiting on {}", a.tool)
        } else {
            format!("{}: {}", a.tool, a.summary)
        };
    }
    if let Some(p) = body.proposals.first() {
        let title = p
            .full_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&p.title);
        return format!("Proposed: {title}");
    }
    let summary = body
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match triage {
        Triage::Failed => summary.unwrap_or("Error / failed").to_string(),
        Triage::Stalled => {
            let age = waiting_since
                .map(|ws| ago(ws, now_ms))
                .unwrap_or_else(|| "10m+".to_string());
            match summary {
                Some(s) => format!("Stalled {age} · {s}"),
                None => format!("Stalled · waiting {age}"),
            }
        }
        Triage::NeedsAnswer => summary.unwrap_or("Waiting for your answer").to_string(),
        Triage::NeedsApprove => summary.unwrap_or("Needs approval or gate check").to_string(),
        Triage::Running => {
            let run_n = body.moons.iter().filter(|m| m.running).count();
            match (run_n, summary) {
                (n, Some(s)) if n > 0 => format!("{n} running >_ · {s}"),
                (n, None) if n > 0 => format!("{n} running >_"),
                (_, Some(s)) => s.to_string(),
                _ => "Agent working".to_string(),
            }
        }
        Triage::Done => summary.unwrap_or("Completed").to_string(),
        Triage::NotStarted => summary.unwrap_or("Ready / not started").to_string(),
    }
}

/// One goal row inside the triage-first queue column.
#[derive(Debug, Clone, PartialEq)]
pub struct OpsQueueRow {
    pub id: String,
    pub title: String,
    pub full_prompt: String,
    pub sector: String,
    pub kind: String,
    pub triage: Triage,
    pub why: String,
    pub waiting_since: Option<u64>,
    pub wave: bool,
    pub running_sessions: usize,
    pub sessions: Vec<OpsPanelSession>,
    pub proposal: Option<OpsFocusProposal>,
    pub approval: Option<OpsFocusApproval>,
    pub is_running: bool,
    pub is_waiting: bool,
}

impl OpsQueueRow {
    /// Builds a queue row from a [`CosmicBody`] and its computed [`Triage`].
    pub fn from_body(
        body: &CosmicBody,
        triage: Triage,
        waiting_since: Option<u64>,
        now_ms: u64,
    ) -> Self {
        let title = if !body.title.is_empty() {
            body.title.clone()
        } else if !body.label.is_empty() {
            body.label.clone()
        } else {
            body.id.clone()
        };
        let full_prompt = body
            .full_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&title)
            .to_string();
        let sessions: Vec<OpsPanelSession> = body
            .moons
            .iter()
            .map(|m| OpsPanelSession::from_moon(m, Some(body.id.clone()), Some(title.clone())))
            .collect();
        let running_sessions = sessions.iter().filter(|s| s.running).count();
        let proposal = body.proposals.first().map(|p| OpsFocusProposal {
            id: p.id.to_string(),
            summary: p
                .full_title
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&p.title)
                .to_string(),
            kind: p.kind.clone(),
        });
        let approval = body.approval_requests.first().map(|a| OpsFocusApproval {
            id: a.id.clone(),
            tool: a.tool.clone(),
            summary: if a.summary.is_empty() {
                a.tool.clone()
            } else {
                a.summary.clone()
            },
            session_id: (!a.session.is_empty()).then(|| a.session.clone()),
        });
        let kind = if body.kind.is_empty() {
            "goal".to_string()
        } else {
            body.kind.clone()
        };
        Self {
            id: body.id.clone(),
            title,
            full_prompt,
            sector: body.sector.clone(),
            kind,
            triage,
            why: why_line_for_body(body, triage, waiting_since, now_ms),
            waiting_since,
            wave: body.wave,
            running_sessions,
            sessions,
            proposal,
            approval,
            is_running: is_running_body(body),
            is_waiting: is_waiting_body(body) || triage.needs_you(),
        }
    }

    pub fn matches_filter(&self, filter: OpsFocusFilter) -> bool {
        match filter {
            OpsFocusFilter::All => true,
            OpsFocusFilter::Active => self.is_running,
            OpsFocusFilter::Waiting => self.is_waiting,
        }
    }

    pub fn quick_chat_target(&self) -> String {
        self.sessions
            .iter()
            .find(|s| s.unseen && !s.running)
            .or_else(|| self.sessions.iter().find(|s| s.running))
            .or_else(|| self.sessions.first())
            .map_or_else(|| self.id.clone(), |s| s.id.clone())
    }
}

/// Actions emitted by [`render_ops_queue`] and [`render_ops_overview_tiles`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsQueueAction {
    SetFilter(OpsFocusFilter),
    Select(String),
    ToggleExpand(String),
    ToggleFullPrompt(String),
    StartRename(String),
    CommitRename,
    CancelRename,
    ApproveProposal { goal_id: String, proposal_id: String },
    AllowApproval { goal_id: String, approval_id: String },
    DenyApproval { goal_id: String, approval_id: String },
    OpenGoal(String),
    OpenSession(String),
    QuickChat(String),
    FocusSector(String),
    ClickIntake,
    Overview,
    OpenDrawer,
}

pub type OpsQueueActionHandler = Arc<dyn Fn(OpsQueueAction) + Send + Sync>;

/// Input properties for [`render_ops_queue`].
#[derive(Clone, Default)]
pub struct OpsQueueProps {
    pub sector: String,
    pub rows: Vec<OpsQueueRow>,
    pub filter: OpsFocusFilter,
    pub selected_id: Option<String>,
    pub expanded_ids: HashSet<String>,
    pub full_prompt_id: Option<String>,
    pub rename: Option<(String, TextBuffer)>,
    pub now_ms: u64,
    pub parked: bool,
    pub chat_target: Option<String>,
    pub on_action: Option<OpsQueueActionHandler>,
}

impl fmt::Debug for OpsQueueProps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpsQueueProps")
            .field("sector", &self.sector)
            .field("rows", &self.rows.len())
            .field("filter", &self.filter)
            .field("selected_id", &self.selected_id)
            .field("expanded_ids", &self.expanded_ids.len())
            .field("full_prompt_id", &self.full_prompt_id)
            .field("renaming", &self.rename.as_ref().map(|(id, _)| id))
            .field("parked", &self.parked)
            .finish()
    }
}

impl OpsQueueProps {
    pub fn count(&self, filter: OpsFocusFilter) -> usize {
        self.rows.iter().filter(|r| r.matches_filter(filter)).count()
    }

    pub fn filtered_rows(&self) -> Vec<&OpsQueueRow> {
        self.rows
            .iter()
            .filter(|r| r.matches_filter(self.filter))
            .collect()
    }
}

fn emit_queue(handler: Option<&OpsQueueActionHandler>, parked: bool, action: OpsQueueAction) {
    if !parked {
        if let Some(cb) = handler {
            cb(action);
        }
    }
}

fn queue_btn(
    id: SharedString,
    label: &str,
    color: u32,
    primary: bool,
    parked: bool,
    handler: Option<OpsQueueActionHandler>,
    action: OpsQueueAction,
) -> AnyElement {
    div()
        .id(id)
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgba_u32(color, if primary { 0.72 } else { 0.3 }))
        .bg(rgba_u32(color, if primary { 0.2 } else { 0.06 }))
        .flex()
        .items_center()
        .justify_center()
        .font_family("Cascadia Mono")
        .text_size(px(10.5))
        .when(primary, |d| d.font_weight(FontWeight::SEMIBOLD))
        .text_color(rgb(if primary { 0xF8FAFC } else { color }))
        .when(!parked, |d| {
            d.cursor(CursorStyle::PointingHand).hover(move |s| {
                s.border_color(rgba_u32(color, 0.95))
                    .bg(rgba_u32(color, 0.28))
            })
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_: &ClickEvent, _w, _cx| {
            emit_queue(handler.as_ref(), parked, action.clone());
        })
        .child(label.to_string())
        .into_any_element()
}

/// Renders the triage-first queue column (~62% width) with expandable rows, status chips,
/// why-line, full-prompt tooltip/E, and inline rename with R (`text_input.rs`).
pub fn render_ops_queue(props: &OpsQueueProps) -> AnyElement {
    let parked = props.parked;
    let cb = props.on_action.clone();
    let total = props.rows.len();
    let sector = if props.sector.is_empty() {
        "ALL SECTORS".to_string()
    } else {
        props.sector.to_uppercase()
    };

    // Header bar
    let header = div()
        .px(px(16.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_baseline()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xF8FAFC))
                        .truncate()
                        .child(sector),
                )
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.5))
                        .text_color(rgba_u32(0x7DD3FC, 0.8))
                        .child(format!("{total} GOAL{}", if total == 1 { "" } else { "S" })),
                ),
        )
        .child(queue_btn(
            "ops-queue-overview".into(),
            "✕ OVERVIEW",
            0x94A3B8,
            false,
            false,
            cb.clone(),
            OpsQueueAction::Overview,
        ));

    // Filter bar (ALL / A Running / W Waiting)
    let mut filter_bar = div()
        .px(px(16.0))
        .pb(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0));
    for filter in OpsFocusFilter::ALL {
        let active = props.filter == filter;
        let col = filter.color();
        let count = props.count(filter);
        let fcb = cb.clone();
        filter_bar = filter_bar.child(
            div()
                .id(SharedString::from(format!("ops-queue-filter-{}", filter.key())))
                .flex_1()
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(rgba_u32(col, if active { 0.85 } else { 0.2 }))
                .bg(rgba_u32(col, if active { 0.16 } else { 0.03 }))
                .flex()
                .items_center()
                .justify_between()
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.border_color(rgba_u32(col, 0.8)).bg(rgba_u32(col, 0.1)))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit_queue(fcb.as_ref(), parked, OpsQueueAction::SetFilter(filter));
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(filter != OpsFocusFilter::All, |d| {
                            d.child(
                                div()
                                    .px(px(4.0))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(rgba_u32(col, 0.5))
                                    .font_family("Cascadia Mono")
                                    .text_size(px(9.5))
                                    .text_color(rgb(col))
                                    .child(filter.key()),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.5))
                                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .text_color(rgba_u32(0xE2E8F0, if active { 1.0 } else { 0.72 }))
                                .child(filter.label()),
                        ),
                )
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(col))
                        .child(count.to_string()),
                ),
        );
    }

    // Scrollable rows
    let filtered = props.filtered_rows();
    let mut list = div()
        .id("ops-queue-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(12.0))
        .pb(px(10.0))
        .flex()
        .flex_col()
        .gap(px(6.0));

    if filtered.is_empty() {
        list = list.child(
            div()
                .py(px(32.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(rgba_u32(0xFFFFFF, 0.06))
                .flex()
                .items_center()
                .justify_center()
                .font_family("Cascadia Mono")
                .text_size(px(11.5))
                .text_color(rgba_u32(OPEN_SLATE, 0.85))
                .child(match props.filter {
                    OpsFocusFilter::All => "NO GOALS IN SECTOR",
                    OpsFocusFilter::Active => "NOTHING RUNNING",
                    OpsFocusFilter::Waiting => "NOTHING WAITING ON YOU",
                }),
        );
    } else {
        for row in filtered {
            let selected = props.selected_id.as_deref() == Some(row.id.as_str());
            let expanded = props.expanded_ids.contains(&row.id);
            let show_prompt = props.full_prompt_id.as_deref() == Some(row.id.as_str());
            let rename_buf = props
                .rename
                .as_ref()
                .and_then(|(rid, buf)| (rid == &row.id).then_some(buf));
            list = list.child(render_queue_row(
                row,
                selected,
                expanded,
                show_prompt,
                rename_buf,
                props,
            ));
        }
    }

    // Footer hints
    let footer = div()
        .px(px(16.0))
        .py(px(8.0))
        .border_t_1()
        .border_color(rgba_u32(0xFFFFFF, 0.06))
        .bg(rgba_u32(0x000000, 0.22))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.0))
        .font_family("Cascadia Mono")
        .text_size(px(10.0))
        .text_color(rgba_u32(0xCBD5E1, 0.72))
        .child("J/K · ↑/↓ Nav")
        .child("Enter Open")
        .child("E Full prompt")
        .child("R Rename")
        .child("N Chat")
        .child("A/W Filter")
        .child("0/Esc Overview");

    div()
        .id("ops-queue-column")
        .size_full()
        .rounded(px(12.0))
        .border_1()
        .border_color(rgba_u32(RUN_BLUE, 0.3))
        .bg(rgba_u32(0x020617, 0.92))
        .shadow_lg()
        .flex()
        .flex_col()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(div().h(px(2.0)).w_full().bg(rgba_u32(RUN_BLUE, 0.7)))
        .child(header)
        .child(filter_bar)
        .child(list)
        .child(footer)
        .into_any_element()
}

fn render_queue_row(
    row: &OpsQueueRow,
    selected: bool,
    expanded: bool,
    show_prompt: bool,
    rename_buf: Option<&TextBuffer>,
    props: &OpsQueueProps,
) -> AnyElement {
    let col = triage_color(row.triage);
    let parked = props.parked;
    let cb = props.on_action.clone();
    let rid = row.id.clone();
    let rid_exp = row.id.clone();
    let rid_prompt = row.id.clone();
    let rid_rename = row.id.clone();

    let age_chip = row
        .waiting_since
        .filter(|_| row.triage.needs_you())
        .map(|ws| ago(ws, props.now_ms));

    let title_el: AnyElement = if let Some(buf) = rename_buf {
        div()
            .flex_1()
            .min_w_0()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(rgba_u32(RUN_BLUE, 0.85))
            .bg(rgba_u32(0x0F172A, 0.95))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div().min_w_0().flex_1().text_size(px(13.0)).child(
                    render_text_buffer(
                        buf,
                        "Goal title...",
                        TextInputRenderStyle {
                            focused: true,
                            caret_visible: true,
                            line_height: 18.0,
                            text_color: 0xF8FAFC,
                            placeholder_color: 0x64748B,
                            caret_color: RUN_BLUE,
                        },
                    ),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .font_family("Cascadia Mono")
                    .text_size(px(9.5))
                    .text_color(rgba_u32(0x7DD3FC, 0.85))
                    .child("Enter ✓ · Esc ✕"),
            )
            .into_any_element()
    } else {
        div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xF8FAFC))
                    .truncate()
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgba_u32(0xCBD5E1, 0.78))
                    .truncate()
                    .child(row.why.clone()),
            )
            .into_any_element()
    };

    let mut card = div()
        .id(SharedString::from(format!("ops-qrow-{}", row.id)))
        .rounded(px(9.0))
        .border_1()
        .border_color(rgba_u32(
            col,
            if selected {
                0.78
            } else if row.triage.needs_you() {
                0.36
            } else {
                0.14
            },
        ))
        .bg(rgba_u32(
            if selected { 0x0F1E36 } else { 0x0B1528 },
            if selected { 0.92 } else { 0.72 },
        ))
        .flex()
        .flex_col()
        .child(
            div()
                .id(SharedString::from(format!("ops-qrow-hdr-{}", row.id)))
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(rgba_u32(0xFFFFFF, 0.03)))
                })
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit_queue(cb.as_ref(), parked, OpsQueueAction::Select(rid.clone()));
                    emit_queue(cb.as_ref(), parked, OpsQueueAction::ToggleExpand(rid.clone()));
                })
                .child(
                    div()
                        .id(SharedString::from(format!("ops-qrow-chev-{}", row.id)))
                        .flex_none()
                        .w(px(16.0))
                        .font_family("Cascadia Mono")
                        .text_size(px(11.0))
                        .text_color(rgba_u32(0x94A3B8, 0.9))
                        .child(if expanded { "▾" } else { "▸" })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click({
                            let cb = props.on_action.clone();
                            move |_: &ClickEvent, _w, _cx| {
                                emit_queue(
                                    cb.as_ref(),
                                    parked,
                                    OpsQueueAction::ToggleExpand(rid_exp.clone()),
                                );
                            }
                        }),
                )
                .child(pill_badge(triage_label(row.triage), col))
                .when_some(age_chip, |d, age| {
                    d.child(pill_badge(&age, col))
                })
                .child(title_el)
                .when(!row.sessions.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgba_u32(0xFFFFFF, 0.05))
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .text_color(if row.running_sessions > 0 {
                                rgb(RUN_BLUE)
                            } else {
                                rgba_u32(0xCBD5E1, 0.75)
                            })
                            .child(if row.running_sessions > 0 {
                                format!("{}/{} >_", row.running_sessions, row.sessions.len())
                            } else {
                                format!("{} >_", row.sessions.len())
                            }),
                    )
                })
                .child(queue_btn(
                    SharedString::from(format!("ops-qrow-e-{}", row.id)),
                    "E",
                    if show_prompt { 0x38BDF8 } else { 0x94A3B8 },
                    show_prompt,
                    parked,
                    props.on_action.clone(),
                    OpsQueueAction::ToggleFullPrompt(rid_prompt),
                ))
                .child(queue_btn(
                    SharedString::from(format!("ops-qrow-r-{}", row.id)),
                    "R",
                    if rename_buf.is_some() { 0x38BDF8 } else { 0x94A3B8 },
                    rename_buf.is_some(),
                    parked,
                    props.on_action.clone(),
                    OpsQueueAction::StartRename(rid_rename),
                )),
        );

    if show_prompt {
        card = card.child(
            div()
                .mx(px(12.0))
                .mb(px(8.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(rgba_u32(0x38BDF8, 0.35))
                .bg(rgba_u32(0x020617, 0.85))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(9.5))
                        .text_color(rgb(0x7DD3FC))
                        .child("FULL PROMPT / TITLE"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(rgb(0xE2E8F0))
                        .child(row.full_prompt.clone()),
                ),
        );
    }

    if expanded {
        let ecb = props.on_action.clone();
        let chat_target = props.chat_target.as_deref();
        let mut body_col = div()
            .px(px(12.0))
            .pb(px(10.0))
            .pt(px(2.0))
            .border_t_1()
            .border_color(rgba_u32(0xFFFFFF, 0.06))
            .flex()
            .flex_col()
            .gap(px(8.0));

        if let Some(a) = &row.approval {
            body_col = body_col.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .border_l_2()
                    .border_color(rgba_u32(NEED_AMBER, 0.85))
                    .bg(rgba_u32(NEED_AMBER, 0.08))
                    .text_size(px(12.0))
                    .text_color(rgb(0xFDE68A))
                    .child(format!("Approval: {}", a.summary)),
            );
        } else if let Some(p) = &row.proposal {
            body_col = body_col.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .border_l_2()
                    .border_color(rgba_u32(NEED_AMBER, 0.85))
                    .bg(rgba_u32(NEED_AMBER, 0.08))
                    .text_size(px(12.0))
                    .text_color(rgb(0xFDE68A))
                    .child(format!("Proposed: {}", p.summary)),
            );
        }

        if !row.sessions.is_empty() {
            let mut sess_box = div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .p(px(4.0))
                .rounded(px(6.0))
                .bg(rgba_u32(0x020617, 0.55));
            for sess in &row.sessions {
                let scol = sess.accent_color();
                let scb = ecb.clone();
                let sid = sess.id.clone();
                let act = if chat_target.is_some() {
                    OpsQueueAction::QuickChat(sid.clone())
                } else {
                    OpsQueueAction::OpenSession(sid.clone())
                };
                sess_box = sess_box.child(
                    div()
                        .id(SharedString::from(format!("ops-qrow-sess-{}-{}", row.id, sess.id)))
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(!parked, |d| {
                            d.cursor(CursorStyle::PointingHand)
                                .hover(|s| s.bg(rgba_u32(0xFFFFFF, 0.06)))
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_: &ClickEvent, _w, _cx| {
                            emit_queue(scb.as_ref(), parked, act.clone());
                        })
                        .child(
                            div()
                                .font_family("Cascadia Mono")
                                .text_size(px(10.0))
                                .text_color(rgb(scol))
                                .child(">_"),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_size(px(11.5))
                                .text_color(rgb(0xE2E8F0))
                                .truncate()
                                .child(if sess.title.is_empty() {
                                    sess.id.clone()
                                } else {
                                    sess.title.clone()
                                }),
                        )
                        .child(pill_badge(sess.state_label(), scol)),
                );
            }
            body_col = body_col.child(sess_box);
        }

        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.0));
        if let Some(a) = &row.approval {
            actions = actions
                .child(queue_btn(
                    SharedString::from(format!("ops-qrow-allow-{}", row.id)),
                    "Allow",
                    DONE_GREEN,
                    true,
                    parked,
                    ecb.clone(),
                    OpsQueueAction::AllowApproval {
                        goal_id: row.id.clone(),
                        approval_id: a.id.clone(),
                    },
                ))
                .child(queue_btn(
                    SharedString::from(format!("ops-qrow-deny-{}", row.id)),
                    "Deny",
                    ERROR_RED,
                    false,
                    parked,
                    ecb.clone(),
                    OpsQueueAction::DenyApproval {
                        goal_id: row.id.clone(),
                        approval_id: a.id.clone(),
                    },
                ));
        } else if let Some(p) = &row.proposal {
            actions = actions.child(queue_btn(
                SharedString::from(format!("ops-qrow-approve-{}", row.id)),
                "Approve",
                NEED_AMBER,
                true,
                parked,
                ecb.clone(),
                OpsQueueAction::ApproveProposal {
                    goal_id: row.id.clone(),
                    proposal_id: p.id.clone(),
                },
            ));
        }
        actions = actions
            .child(queue_btn(
                SharedString::from(format!("ops-qrow-open-{}", row.id)),
                "Open · Enter",
                0x7DD3FC,
                row.approval.is_none() && row.proposal.is_none(),
                parked,
                ecb.clone(),
                OpsQueueAction::OpenGoal(row.id.clone()),
            ))
            .child(queue_btn(
                SharedString::from(format!("ops-qrow-chat-{}", row.id)),
                "Chat · N",
                0x38BDF8,
                false,
                parked,
                ecb,
                OpsQueueAction::QuickChat(row.quick_chat_target()),
            ));
        body_col = body_col.child(actions);
        card = card.child(body_col);
    }

    card.into_any_element()
}

/// Summary card data for one sector tile in the Overview screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsSectorTile {
    pub name: String,
    pub tint: u32,
    pub dock_slot: Option<usize>,
    pub total_goals: usize,
    pub needs_you: usize,
    pub running: usize,
    pub done: usize,
    /// Top urgent goals: `(triage, title, why)`.
    pub preview: Vec<(Triage, String, String)>,
}

/// Renders the Overview sector-tiles grid.
pub fn render_ops_overview_tiles(
    tiles: &[OpsSectorTile],
    unsorted_count: u32,
    parked: bool,
    on_action: Option<OpsQueueActionHandler>,
) -> AnyElement {
    let mut grid = div()
        .id("ops-overview-tiles-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(px(12.0));

    if tiles.is_empty() {
        grid = grid.child(
            div()
                .w_full()
                .py(px(40.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(rgba_u32(0xFFFFFF, 0.08))
                .flex()
                .items_center()
                .justify_center()
                .font_family("Cascadia Mono")
                .text_size(px(12.0))
                .text_color(rgba_u32(OPEN_SLATE, 0.85))
                .child("NO OPEN GOALS"),
        );
    } else {
        for tile in tiles {
            let tname = tile.name.clone();
            let tcb = on_action.clone();
            let border_col = if tile.needs_you > 0 {
                NEED_AMBER
            } else if tile.running > 0 {
                RUN_BLUE
            } else {
                tile.tint
            };
            let mut card = div()
                .id(SharedString::from(format!("ops-sector-tile-{}", tile.name)))
                .min_w(px(250.0))
                .flex_1()
                .p(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(rgba_u32(border_col, if tile.needs_you > 0 { 0.45 } else { 0.22 }))
                .bg(rgba_u32(0x0B1528, 0.78))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .when(!parked, |d| {
                    d.cursor(CursorStyle::PointingHand).hover(move |s| {
                        s.border_color(rgba_u32(border_col, 0.85))
                            .bg(rgba_u32(0x0F1E36, 0.92))
                    })
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_: &ClickEvent, _w, _cx| {
                    emit_queue(
                        tcb.as_ref(),
                        parked,
                        OpsQueueAction::FocusSector(tname.clone()),
                    );
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(div().size(px(8.0)).rounded_full().bg(rgb(tile.tint)))
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xF8FAFC))
                                        .truncate()
                                        .child(tile.name.clone()),
                                ),
                        )
                        .when_some(tile.dock_slot, |d, slot| {
                            d.child(pill_badge(&format!("KEY {slot}"), 0x7DD3FC))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(5.0))
                        .when(tile.needs_you > 0, |d| {
                            d.child(pill_badge(&format!("{} NEEDS YOU", tile.needs_you), NEED_AMBER))
                        })
                        .when(tile.running > 0, |d| {
                            d.child(pill_badge(&format!("{} RUNNING", tile.running), RUN_BLUE))
                        })
                        .when(tile.done > 0, |d| {
                            d.child(pill_badge(&format!("{} DONE", tile.done), DONE_GREEN))
                        })
                        .child(pill_badge(
                            &format!("{} TOTAL", tile.total_goals),
                            OPEN_SLATE,
                        )),
                );

            for (triage, gtitle, why) in &tile.preview {
                let gcol = triage_color(*triage);
                card = card.child(
                    div()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(rgba_u32(0x020617, 0.58))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().size(px(6.0)).rounded_full().bg(rgb(gcol)))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(0xE2E8F0))
                                        .truncate()
                                        .child(gtitle.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgba_u32(0x94A3B8, 0.85))
                                .truncate()
                                .child(why.clone()),
                        ),
                );
            }

            grid = grid.child(card);
        }
    }

    let mut container = div()
        .id("ops-overview-tiles")
        .size_full()
        .p(px(14.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(rgba_u32(0xFFFFFF, 0.1))
        .bg(rgba_u32(0x020617, 0.88))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(11.0))
                        .text_color(rgba_u32(0x7DD3FC, 0.85))
                        .child(format!("SECTORS · {} ACTIVE", tiles.len())),
                )
                .when(unsorted_count > 0, |d| {
                    d.child(queue_btn(
                        "ops-overview-intake".into(),
                        &format!("INTAKE · {unsorted_count} UNSORTED"),
                        NEED_AMBER,
                        true,
                        parked,
                        on_action.clone(),
                        OpsQueueAction::ClickIntake,
                    ))
                }),
        )
        .child(grid);

    container = container.child(
        div()
            .pt(px(6.0))
            .border_t_1()
            .border_color(rgba_u32(0xFFFFFF, 0.06))
            .font_family("Cascadia Mono")
            .text_size(px(10.0))
            .text_color(rgba_u32(0xCBD5E1, 0.72))
            .child("Click a sector or press 1..4 / F to focus · B Drawer · Esc Hide"),
    );

    container.into_any_element()
}

/// Compact legend docked beneath the ~340px labeled radar minimap.
pub fn render_minimap_legend() -> AnyElement {
    let items = [
        ("Needs You", NEED_AMBER),
        ("Failed", ERROR_RED),
        ("Running", RUN_BLUE),
        ("Done", DONE_GREEN),
        ("Idle", OPEN_SLATE),
    ];
    let mut row = div()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(rgba_u32(0xFFFFFF, 0.1))
        .bg(rgba_u32(0x020617, 0.88))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0));
    for (label, col) in items {
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().size(px(7.0)).rounded_full().bg(rgb(col)))
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.0))
                        .text_color(rgba_u32(0xCBD5E1, 0.85))
                        .child(label),
                ),
        );
    }
    row = row.child(
        div()
            .font_family("Cascadia Mono")
            .text_size(px(10.0))
            .text_color(rgba_u32(0x7DD3FC, 0.85))
            .child("● size = running >_"),
    );
    row.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn sample_body(id: &str, ring: CosmicRing, running: bool, unseen: u32) -> CosmicBody {
        CosmicBody {
            id: id.into(),
            label: format!("Label {id}"),
            title: format!("Goal {id}"),
            ring,
            sector: "Engineering".into(),
            running,
            unseen,
            locked: false,
            queue_rank: if ring == CosmicRing::Now { Some(1) } else { None },
            moons: vec![CosmicMoon {
                id: format!("sess-{id}"),
                title: format!("Session {id}"),
                running,
                error: false,
                unseen: unseen > 0,
                wave: false,
                ..Default::default()
            }],
            done_at: if unseen > 0 { Some(100_000) } else { None },
            wave: false,
            ..Default::default()
        }
    }

    #[test]
    fn item_from_body_maps_ring_status_and_sessions() {
        let body = sample_body("g1", CosmicRing::Now, false, 0);
        let item = OpsPanelItem::from_body(&body);
        assert_eq!(item.id, "g1");
        assert_eq!(item.status, Status::Now);
        assert_eq!(item.accent_color(), NEED_AMBER);
        assert_eq!(ring_label(item.ring), "NOW");
        assert_eq!(status_label(item.status, item.wave), "NEEDS YOU");
        assert_eq!(item.sessions.len(), 1);
        assert_eq!(item.sessions[0].parent_goal_id.as_deref(), Some("g1"));
        assert_eq!(item.sessions[0].parent_goal_title.as_deref(), Some("Goal g1"));
    }

    #[test]
    fn session_accent_and_labels_cover_all_states() {
        let mut s = OpsPanelSession {
            id: "s1".into(),
            title: "Build".into(),
            ..Default::default()
        };
        assert_eq!(s.state_label(), "IDLE");

        s.unseen = true;
        assert_eq!(s.state_label(), "DONE");
        assert_eq!(s.accent_color(), DONE_GREEN);

        s.wave = true;
        assert_eq!(s.state_label(), "WAVE DONE");
        assert_eq!(s.accent_color(), WAVE_DONE);

        s.error = true;
        s.unseen = false;
        assert_eq!(s.state_label(), "ERROR");
        assert_eq!(s.accent_color(), ERROR_RED);

        s.running = true;
        assert_eq!(s.state_label(), "WAVE RUN");
        assert_eq!(s.accent_color(), WAVE_RUN);

        s.wave = false;
        assert_eq!(s.state_label(), "RUNNING");
        assert_eq!(s.accent_color(), RUN_BLUE);
    }

    #[test]
    fn hints_always_expose_f_d_v_keys_and_actions() {
        let mode = OpsPanelMode::SectorList {
            sector: "Engineering".into(),
            items: vec![],
            selected_id: None,
        };
        let hints = ops_panel_hints(&mode);
        assert_eq!(hints.each_ref().map(|h| h.key), ["F", "D", "V"]);
        assert_eq!(hints[0].action, OpsPanelAction::FocusSector("Engineering".into()));
        assert_eq!(hints[1].action, OpsPanelAction::OpenDrawer);
        assert_eq!(hints[2].action, OpsPanelAction::ToggleView);
    }

    #[test]
    fn emit_respects_parked_flag() {
        let log: Arc<Mutex<Vec<OpsPanelAction>>> = Arc::new(Mutex::new(Vec::new()));
        let log_cb = log.clone();
        let handler: OpsPanelActionHandler = Arc::new(move |a| {
            log_cb.lock().unwrap().push(a);
        });

        emit(Some(&handler), true, OpsPanelAction::OpenDrawer);
        assert!(log.lock().unwrap().is_empty());

        emit(Some(&handler), false, OpsPanelAction::OpenDrawer);
        assert_eq!(*log.lock().unwrap(), vec![OpsPanelAction::OpenDrawer]);
    }

    #[test]
    fn render_ops_panel_builds_elements_for_all_modes() {
        let item_run = OpsPanelItem::from_body(&sample_body("g1", CosmicRing::Run, true, 0));
        let item_done = OpsPanelItem::from_body(&sample_body("g2", CosmicRing::Idle, false, 2));
        let session = item_run.sessions[0].clone();

        let _empty = render_ops_panel(&OpsPanelProps::new(OpsPanelMode::SectorList {
            sector: "Engineering".into(),
            items: vec![],
            selected_id: None,
        }));
        let _sector = render_ops_panel(&OpsPanelProps {
            mode: OpsPanelMode::SectorList {
                sector: "Engineering".into(),
                items: vec![item_run.clone(), item_done],
                selected_id: Some("g1".into()),
            },
            now_ms: 160_000,
            parked: false,
            pinned: true,
            on_action: None,
        });
        let _goal = render_ops_panel(&OpsPanelProps::new(OpsPanelMode::GoalDetail {
            item: item_run,
        }));
        let _sess = render_ops_panel(&OpsPanelProps::new(OpsPanelMode::SessionSummary {
            session,
        }));
    }

    fn focus_goals() -> Vec<OpsFocusGoal> {
        let running = OpsFocusGoal::from_body(&sample_body("g1", CosmicRing::Run, true, 0));
        let needs_you = OpsFocusGoal::from_body(&sample_body("g2", CosmicRing::Now, false, 0));
        let mut proposal = OpsFocusGoal::from_body(&sample_body("g3", CosmicRing::Idle, false, 1));
        proposal.proposal = Some(OpsFocusProposal {
            id: "p1".into(),
            summary: "Plan: 3 tasks".into(),
            kind: "immediate".into(),
        });
        let mut approval = OpsFocusGoal::from_body(&sample_body("g4", CosmicRing::Run, true, 0));
        approval.approval = Some(OpsFocusApproval {
            id: "a1".into(),
            tool: "Bash".into(),
            summary: "Run cargo test".into(),
            session_id: Some("sess-g4".into()),
        });
        let idle = OpsFocusGoal::from_body(&sample_body("g5", CosmicRing::Idle, false, 0));
        vec![running, needs_you, proposal, approval, idle]
    }

    #[test]
    fn focus_filters_split_running_and_waiting() {
        let props = OpsFocusCardProps::new("Engineering", focus_goals());
        assert_eq!(props.count(OpsFocusFilter::All), 5);
        let active: Vec<_> = props
            .filtered_by(OpsFocusFilter::Active)
            .iter()
            .map(|g| g.id.as_str())
            .collect();
        assert_eq!(active, ["g1", "g4"]);
        let waiting: Vec<_> = props
            .filtered_by(OpsFocusFilter::Waiting)
            .iter()
            .map(|g| g.id.as_str())
            .collect();
        assert_eq!(waiting, ["g2", "g3", "g4"]);
        assert_eq!(
            OpsFocusFilter::ALL.map(|f| f.key()),
            ["ALL", "A", "W"]
        );
    }

    #[test]
    fn focus_stepper_clamps_and_wraps() {
        let mut props = OpsFocusCardProps::new("Engineering", focus_goals());
        props.filter = OpsFocusFilter::Waiting;
        props.index = 99;
        assert_eq!(props.position(), (2, 3));
        assert_eq!(props.current().map(|g| g.id.as_str()), Some("g4"));

        assert_eq!(ops_focus_step(0, -1, 3), 2);
        assert_eq!(ops_focus_step(2, 1, 3), 0);
        assert_eq!(ops_focus_step(99, 1, 3), 0);
        assert_eq!(ops_focus_step(0, 1, 0), 0);

        let empty = OpsFocusCardProps::new("Engineering", vec![]);
        assert_eq!(empty.position(), (0, 0));
        assert!(empty.current().is_none());
    }

    #[test]
    fn focus_goal_summary_and_accent() {
        let goals = focus_goals();
        assert_eq!(goals[0].sessions_summary(), "1 >_ · 1 running");
        assert_eq!(goals[2].accent_color(), NEED_AMBER);
        assert!(goals[3].is_active() && goals[3].is_waiting());
        assert!(!goals[4].is_active() && !goals[4].is_waiting());
        let mut bare = goals[4].clone();
        bare.sessions.clear();
        assert_eq!(bare.sessions_summary(), "No sessions");
    }

    #[test]
    fn focus_hints_expose_fdvn_with_quick_chat() {
        let mut props = OpsFocusCardProps::new("Engineering", focus_goals());
        let hints = ops_focus_hints(&props);
        assert_eq!(hints.each_ref().map(|h| h.key), ["F", "D", "V", "N"]);
        assert_eq!(hints[0].action, OpsFocusAction::FocusSector("Engineering".into()));
        assert_eq!(hints[1].action, OpsFocusAction::OpenDrawer);
        assert_eq!(hints[2].action, OpsFocusAction::ToggleView);
        let current = props.current().cloned().unwrap();
        assert_eq!(hints[3].action, OpsFocusAction::QuickChat(current.quick_chat_target()));
        assert!(hints.iter().all(|h| !h.active));

        props.chat_target = Some(current.quick_chat_target());
        assert!(ops_focus_hints(&props)[3].active);
    }

    #[test]
    fn quick_chat_target_prefers_unread_then_running_then_goal() {
        let mut goal = focus_goals().remove(0);
        let s = |id: &str, running: bool, unseen: bool| OpsPanelSession {
            id: id.into(),
            title: id.into(),
            running,
            unseen,
            ..Default::default()
        };
        goal.sessions = vec![s("idle", false, false), s("run", true, false), s("done", false, true)];
        assert_eq!(goal.quick_chat_target(), "done");
        goal.sessions.pop();
        assert_eq!(goal.quick_chat_target(), "run");
        goal.sessions.pop();
        assert_eq!(goal.quick_chat_target(), "idle");
        goal.sessions.clear();
        assert_eq!(goal.quick_chat_target(), goal.id);
        let gid = goal.id.clone();
        assert!(goal.owns_chat_target(&gid));
        assert!(!goal.owns_chat_target("other"));
    }

    #[test]
    fn emit_focus_respects_parked_flag() {
        let log: Arc<Mutex<Vec<OpsFocusAction>>> = Arc::new(Mutex::new(Vec::new()));
        let log_cb = log.clone();
        let handler: OpsFocusActionHandler = Arc::new(move |a| log_cb.lock().unwrap().push(a));
        emit_focus(Some(&handler), true, OpsFocusAction::Close);
        assert!(log.lock().unwrap().is_empty());
        emit_focus(Some(&handler), false, OpsFocusAction::Step(1));
        assert_eq!(*log.lock().unwrap(), vec![OpsFocusAction::Step(1)]);
    }

    #[test]
    fn render_ops_focus_card_builds_for_every_state() {
        assert!(OPS_PANEL_ANCHOR_Y_PX >= 0.0);
        let _empty = render_ops_focus_card(&OpsFocusCardProps::new("", vec![]));
        let goals = focus_goals();
        for (i, filter) in [
            OpsFocusFilter::All,
            OpsFocusFilter::Active,
            OpsFocusFilter::Waiting,
        ]
        .into_iter()
        .enumerate()
        {
            for index in 0..goals.len() {
                let props = OpsFocusCardProps {
                    sector: "Engineering".into(),
                    goals: goals.clone(),
                    filter,
                    index,
                    now_ms: 160_000,
                    parked: i == 1,
                    width: None,
                    max_height: Some(580.0),
                    chat_target: None,
                    full_prompt_id: None,
                    rename: None,
                    on_action: None,
                };
                let _card = render_ops_focus_card(&props);
                let chat = OpsFocusCardProps {
                    chat_target: goals.get(index).map(OpsFocusGoal::quick_chat_target),
                    ..props
                };
                let _docked = render_ops_focus_card(&chat);
            }
        }
    }

    #[test]
    fn triage_labels_colors_and_why_lines_cover_states() {
        assert_eq!(triage_label(Triage::NeedsAnswer), "NEEDS ANSWER");
        assert_eq!(triage_label(Triage::NeedsApprove), "APPROVE");
        assert_eq!(triage_label(Triage::Failed), "FAILED");
        assert_eq!(triage_label(Triage::Stalled), "STALLED");
        assert_eq!(triage_label(Triage::Running), "RUNNING");
        assert_eq!(triage_label(Triage::Done), "DONE");
        assert_eq!(triage_label(Triage::NotStarted), "IDLE");

        assert_eq!(triage_color(Triage::NeedsAnswer), NEED_AMBER);
        assert_eq!(triage_color(Triage::Failed), ERROR_RED);
        assert_eq!(triage_color(Triage::Running), RUN_BLUE);
        assert_eq!(triage_color(Triage::Done), DONE_GREEN);

        let mut b = sample_body("g1", CosmicRing::Run, true, 0);
        assert_eq!(why_line_for_body(&b, Triage::Running, None, 100_000), "1 running >_");

        b.approval_requests.push(crate::ops_model::CosmicApproval {
            id: "ap-1".into(),
            session: "s1".into(),
            tool: "Bash".into(),
            summary: "Run cargo test".into(),
        });
        assert_eq!(
            why_line_for_body(&b, Triage::NeedsApprove, None, 100_000),
            "Bash: Run cargo test"
        );

        let stalled = sample_body("g2", CosmicRing::Idle, false, 0);
        assert_eq!(
            why_line_for_body(&stalled, Triage::Stalled, Some(0), 15 * 60_000),
            "Stalled · waiting 15m"
        );
    }

    #[test]
    fn render_ops_queue_overview_and_legend_build_cleanly() {
        let mut b1 = sample_body("g1", CosmicRing::Now, false, 0);
        b1.full_title = Some("Full untruncated prompt for g1".into());
        let b2 = sample_body("g2", CosmicRing::Run, true, 0);
        let rows = vec![
            OpsQueueRow::from_body(&b1, Triage::NeedsAnswer, Some(60_000), 120_000),
            OpsQueueRow::from_body(&b2, Triage::Running, None, 120_000),
        ];
        let mut expanded_ids = HashSet::new();
        expanded_ids.insert("g1".to_string());
        let props = OpsQueueProps {
            sector: "Engineering".into(),
            rows,
            filter: OpsFocusFilter::All,
            selected_id: Some("g1".into()),
            expanded_ids,
            full_prompt_id: Some("g1".into()),
            rename: Some(("g2".into(), TextBuffer::new("Renamed Goal 2"))),
            now_ms: 120_000,
            parked: false,
            chat_target: None,
            on_action: None,
        };
        let _queue = render_ops_queue(&props);

        let tiles = vec![OpsSectorTile {
            name: "Engineering".into(),
            tint: RUN_BLUE,
            dock_slot: Some(1),
            total_goals: 2,
            needs_you: 1,
            running: 1,
            done: 0,
            preview: vec![(Triage::NeedsAnswer, "Goal g1".into(), "Waiting for your answer".into())],
        }];
        let _overview = render_ops_overview_tiles(&tiles, 2, false, None);
        let _legend = render_minimap_legend();
    }

    #[test]
    fn clean_triage_snippet_strips_markdown_and_verbose_sections() {
        let raw = "Done. Committed Goal #68's dirty files on `main`, resolved the [README.md](file:///C:/Users/jorge/source/repos/relie/README.md) conflict, and merged **cleanly**.\n\n### Commits on `main`\n- `bc1692a` — `chore(ui): remove Next.js`\n- `30e0d1c` — `feat(agents)`";
        let out = clean_triage_snippet(raw, 200);
        assert_eq!(
            out,
            "Done. Committed Goal #68's dirty files on main, resolved the README.md conflict, and merged cleanly."
        );
        assert!(!out.contains("###"));
        assert!(!out.contains("file:///"));
        assert!(!out.contains('`'));
        assert!(!out.contains("**"));

        let truncated = clean_triage_snippet(raw, 48);
        assert!(truncated.ends_with('…'));
        assert!(truncated.chars().count() <= 48);
    }
}
