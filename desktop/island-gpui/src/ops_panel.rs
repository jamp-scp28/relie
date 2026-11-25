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

use crate::ops_model::{
    ago, status_color, status_of, CosmicBody, CosmicMoon, CosmicRing, Status, DONE_GREEN,
    ERROR_RED, NEED_AMBER, OPEN_SLATE, RUN_BLUE, WAVE_DONE, WAVE_RUN,
};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClickEvent, CursorStyle, FontWeight, MouseButton, Rgba,
    SharedString,
};
use std::fmt;
use std::sync::Arc;

/// Panel width in logical pixels.
pub const OPS_PANEL_WIDTH: f32 = 312.0;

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
            running: moon.running,
            error: moon.error,
            unseen: moon.unseen,
            wave: moon.wave,
            parent_goal_id,
            parent_goal_title,
            updated_at_ms: None,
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
}
