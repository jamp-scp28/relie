//! Work hub panels (Projects, Jobs, Launchpad, Library, Links, History, Learn, Routines, Memories).
//!
//! Compiling stub — filled in by Wave 2 workers.

use crate::console::model::{ConsoleModel, ConsoleSink, ConsoleTab};
use gpui::{div, prelude::*, px, rgb, AnyElement};

/// Renders the active work hub tab inside the Brain Console content pane.
pub fn render_work_hub(tab: ConsoleTab, model: &ConsoleModel, _sink: &ConsoleSink) -> AnyElement {
    let count = model.hub_count(tab).unwrap_or(0);
    div()
        .size_full()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .text_color(rgb(0xE2E8F0))
        .child(div().text_size(px(14.0)).child(tab.label()))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(0x94A3B8))
                .child(format!("Work hub stub ({count} item(s))")),
        )
        .into_any_element()
}
