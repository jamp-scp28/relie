//! Click-through walkthrough guide highlight overlay (replaces WebView2 `ui/app/overlay/page.tsx`).
//!
//! Compiling stub — Wave 2 renders the animated click beacon and floating tooltip pill.

use crate::win32;
use async_channel::{Receiver, Sender};
use gpui::{div, prelude::*, Context, Task, Window};
use serde::{Deserialize, Serialize};

/// Target screen rectangle in physical pixels (`ActiveGuide.rect` in `overlay/page.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GuideRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Active walkthrough highlight payload (`/api/guide` → `guide`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OverlayGuide {
    pub step_key: String,
    pub caption: String,
    pub detail: String,
    pub rect: GuideRect,
    pub step: u32,
    pub total: u32,
    pub level: u32,
    pub force: bool,
}

impl OverlayGuide {
    /// Visible while the user is still learning the step (`level < 2`) or when forced.
    pub fn is_visible(&self) -> bool {
        self.level < 2 || self.force
    }

    /// Full explanation bubble shows at level 0 or when forced.
    pub fn shows_bubble(&self) -> bool {
        self.level == 0 || self.force
    }

    /// Subtle click-ring-only hint at level 1 (unless forced).
    pub fn is_subtle_only(&self) -> bool {
        self.level == 1 && !self.force
    }
}

/// Host → guide overlay window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuideOverlayCommand {
    SetGuide(Option<OverlayGuide>),
    Show,
    Hide,
    Quit,
}

/// Guide overlay window → host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuideOverlayEvent {
    Ready { hwnd: isize },
    Failed(String),
    Exited,
}

/// Pure-Rust state for the click-through guide overlay.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GuideOverlayModel {
    pub guide: Option<OverlayGuide>,
    pub visible: bool,
}

impl GuideOverlayModel {
    pub fn active_guide(&self) -> Option<&OverlayGuide> {
        self.guide.as_ref().filter(|g| g.is_visible())
    }
}

/// Spawn options for the guide overlay window.
#[derive(Debug, Clone, Default)]
pub struct GuideOverlayOptions {
    pub start_visible: bool,
}

/// Root GPUI view for the transparent click-through guide highlight overlay.
pub struct GuideOverlayView {
    pub model: GuideOverlayModel,
    events: Sender<GuideOverlayEvent>,
    hwnd: Option<win32::Hwnd>,
    quit_app_on_close: bool,
    _tasks: Vec<Task<()>>,
}

impl GuideOverlayView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        commands: Receiver<GuideOverlayCommand>,
        events: Sender<GuideOverlayEvent>,
        visible: bool,
        quit_app_on_close: bool,
    ) -> Self {
        let hwnd = win32::hwnd_of(window);
        if let Some(h) = hwnd {
            let ready_events = events.clone();
            cx.spawn_in(window, async move |_, _| {
                let _ = ready_events.try_send(GuideOverlayEvent::Ready { hwnd: h.as_isize() });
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
            model: GuideOverlayModel { guide: None, visible },
            events,
            hwnd,
            quit_app_on_close,
            _tasks: vec![command_loop],
        }
    }

    fn handle_command(
        &mut self,
        cmd: GuideOverlayCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            GuideOverlayCommand::SetGuide(g) => self.model.guide = g,
            GuideOverlayCommand::Show => {
                self.model.visible = true;
                if let Some(h) = self.hwnd {
                    cx.foreground_executor()
                        .spawn(async move { win32::set_visible(h, true) })
                        .detach();
                }
            }
            GuideOverlayCommand::Hide => {
                self.model.visible = false;
                if let Some(h) = self.hwnd {
                    cx.foreground_executor()
                        .spawn(async move { win32::set_visible(h, false) })
                        .detach();
                }
            }
            GuideOverlayCommand::Quit => {
                let _ = self.events.try_send(GuideOverlayEvent::Exited);
                window.remove_window();
                if self.quit_app_on_close {
                    cx.quit();
                }
            }
        }
        cx.notify();
    }
}

impl Render for GuideOverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}
