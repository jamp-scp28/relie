//! Native GPUI Brain Console (replaces the WebView2 `/drawer` window).
//!
//! - [`model`]: pure-Rust state machine, navigation, typed session/goal/hub/settings state,
//!   [`ConsoleCommand`], [`ConsoleEvent`], and [`ConsoleSink`] (zero GPUI imports).
//! - [`view`]: root GPUI [`ConsoleView`] window and sidebar/header shell.
//! - [`session`]: session transcript/composer and goal/batch orchestration views.
//! - [`hubs_work`]: work hub panels (Projects, Jobs, Launchpad, Library, Links, History, Learn,
//!   Routines, Memories).
//! - [`hubs_system`]: system hub panels (Plugins, MCPs, Core Info).
//! - [`notes`]: Notes hub (the quick notepad over `/api/notes`, opened with `Ctrl+N`).
//! - [`mermaid`]: pure-Rust Mermaid-to-SVG rendering and rasterization with content-hash caching.
//! - [`settings`]: Settings tabs and Setup Wizard.
//! - [`file_preview`]: modal file previewer for `.md`, text/code, and image files.

pub mod file_preview;
pub mod hubs_system;
pub mod hubs_work;
pub mod mermaid;
pub mod model;
pub mod notes;
pub mod review_card;
pub mod session;
pub mod settings;
pub mod view;

pub use model::{
    ConsoleCommand, ConsoleEffect, ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTab,
    ConsoleTarget, HubGroup,
};
pub use view::{ConsoleOptions, ConsoleView};
