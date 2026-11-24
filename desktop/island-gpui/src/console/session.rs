//! Session transcript/composer and Goal/Batch detail views for the native GPUI Brain Console.
//!
//! Compiling stub — filled in by Wave 2 workers.

use crate::console::model::{ConsoleModel, ConsoleSink};
use gpui::{div, prelude::*, px, rgb, AnyElement};

/// Renders the active agent session transcript, live logs, approvals, and composer.
pub fn render_session_panel(model: &ConsoleModel, _sink: &ConsoleSink) -> AnyElement {
    let title = model.header_title();
    let turns = model.session.as_ref().map_or(0, |s| s.turns.len());
    div()
        .size_full()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .text_color(rgb(0xE2E8F0))
        .child(div().text_size(px(14.0)).child(title))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(0x94A3B8))
                .child(format!("Session panel stub ({turns} turn(s))")),
        )
        .into_any_element()
}

/// Renders the active goal details, proposals/gates, linked sessions, and batch orchestration.
pub fn render_goal_panel(model: &ConsoleModel, _sink: &ConsoleSink) -> AnyElement {
    let title = model.header_title();
    let proposals = model.goal.as_ref().map_or(0, |g| g.proposals.len());
    div()
        .size_full()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .text_color(rgb(0xE2E8F0))
        .child(div().text_size(px(14.0)).child(title))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(0x94A3B8))
                .child(format!("Goal panel stub ({proposals} proposal(s))")),
        )
        .into_any_element()
}
