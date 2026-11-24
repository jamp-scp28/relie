//! Settings panel and Setup Wizard views for the native GPUI Brain Console.
//!
//! Compiling stub — filled in by Wave 2 workers.

use crate::console::model::{ConsoleModel, ConsoleSink};
use gpui::{div, prelude::*, px, rgb, AnyElement};

/// Renders the multi-tab Settings panel (`General`, `Agents`, `Voice`, `Learn`, `Integrations`, `Programs`).
pub fn render_settings_panel(model: &ConsoleModel, _sink: &ConsoleSink) -> AnyElement {
    let tab_label = model.settings.tab.label();
    div()
        .size_full()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .text_color(rgb(0xE2E8F0))
        .child(div().text_size(px(14.0)).child(format!("Settings · {tab_label}")))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(0x94A3B8))
                .child(format!("Workspace: {}", model.settings.workspace)),
        )
        .into_any_element()
}

/// Renders the first-run / manual Setup Wizard view.
pub fn render_setup_wizard(model: &ConsoleModel, _sink: &ConsoleSink) -> AnyElement {
    div()
        .size_full()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .text_color(rgb(0xE2E8F0))
        .child(div().text_size(px(14.0)).child("Relie Setup Wizard"))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(0x94A3B8))
                .child(format!("Setup stub · workspace: {}", model.settings.workspace)),
        )
        .into_any_element()
}
