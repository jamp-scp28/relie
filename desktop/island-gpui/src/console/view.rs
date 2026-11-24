//! Root GPUI view (`ConsoleView`) for the native Brain Console window.
//!
//! Compiling stub — Wave 2 wires full sidebar navigation, keyboard handling, and styling.

use crate::console::hubs_system::render_system_hub;
use crate::console::hubs_work::render_work_hub;
use crate::console::model::{
    ConsoleCommand, ConsoleEffect, ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTarget, HubGroup,
};
use crate::console::session::{render_goal_panel, render_session_panel};
use crate::console::settings::{render_settings_panel, render_setup_wizard};
use crate::win32;
use async_channel::{Receiver, Sender};
use gpui::{div, prelude::*, rgb, Context, FocusHandle, Task, Window};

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

/// Root GPUI view for the native Brain Console.
pub struct ConsoleView {
    pub model: ConsoleModel,
    pub sink: ConsoleSink,
    hwnd: Option<win32::Hwnd>,
    quit_app_on_close: bool,
    focus: FocusHandle,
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
        let sink = ConsoleSink::new(events);

        let hwnd = win32::hwnd_of(window);
        if let Some(h) = hwnd {
            let ready_sink = sink.clone();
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

        Self {
            model,
            sink,
            hwnd,
            quit_app_on_close,
            focus: cx.focus_handle(),
            _tasks: vec![command_loop],
        }
    }

    fn run_win32(&self, cx: &mut Context<Self>, f: impl FnOnce(win32::Hwnd) + 'static) {
        if let Some(h) = self.hwnd {
            cx.foreground_executor().spawn(async move { f(h) }).detach();
        }
    }

    fn handle_command(&mut self, cmd: ConsoleCommand, window: &mut Window, cx: &mut Context<Self>) {
        match self.model.apply(cmd) {
            ConsoleEffect::None => {}
            ConsoleEffect::Show => {
                self.run_win32(cx, |h| win32::set_visible_activating(h, true));
                window.refresh();
                self.sink.emit(ConsoleEvent::VisibilityChanged(true));
            }
            ConsoleEffect::Hide => {
                self.run_win32(cx, |h| win32::set_visible(h, false));
                self.sink.emit(ConsoleEvent::VisibilityChanged(false));
            }
            ConsoleEffect::Quit => {
                window.remove_window();
                if self.quit_app_on_close {
                    cx.quit();
                }
            }
        }
        cx.notify();
    }
}

impl Render for ConsoleView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.model.target {
            ConsoleTarget::Session(_) => render_session_panel(&self.model, &self.sink),
            ConsoleTarget::Goal(_) => render_goal_panel(&self.model, &self.sink),
            ConsoleTarget::Setup => render_setup_wizard(&self.model, &self.sink),
            ConsoleTarget::Hub(tab) => match tab.group() {
                HubGroup::Work => render_work_hub(*tab, &self.model, &self.sink),
                HubGroup::System => render_system_hub(*tab, &self.model, &self.sink),
                HubGroup::Settings => render_settings_panel(&self.model, &self.sink),
            },
        };

        div()
            .id("console-root")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(0x0B1120))
            .text_color(rgb(0xE2E8F0))
            .font_family("Segoe UI")
            .flex()
            .flex_col()
            .child(body)
    }
}
