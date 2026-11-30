//! Relie's floating `island` as a native GPUI window (DirectX 11 on Windows) instead of a WebView2 page.
//!
//! The host (relie-desktop) talks to it only through two channels:
//! - [`IslandCommand`]s in: voice phase, approvals, guide step, DND, Point & Ask answer stream, show/hide.
//! - [`IslandEvent`]s out: what the user clicked or typed (allow/deny, guide feedback, Point & Ask question…).
//!
//! The island never does HTTP itself; the host's server client turns events into `/api/*` calls and feeds
//! SSE updates back as commands. Everything except drawing lives in [`IslandModel`], which is pure and
//! unit-tested; [`IslandView`] renders it and owns the Win32 window tweaks in [`win32`].
//!
//! ```no_run
//! let island = island_gpui::spawn_island(island_gpui::IslandOptions::default()).unwrap();
//! island.send(island_gpui::IslandCommand::SetDnd { on: true, missed: 2 });
//! while let Ok(ev) = island.events.recv_blocking() { println!("{ev:?}"); }
//! ```

pub mod cards;
pub mod console;
pub mod face;
pub mod guide_overlay;
pub mod omnibar_model;
pub mod omnibar_view;
pub mod ops_ground;
pub mod ops_model;
pub mod ops_panel;
pub mod ops_view;
pub mod selectable;
pub mod text_input;
pub mod win32;

pub use cards::{ActiveGuide, PendingApproval, PointAsk};
pub use face::FaceMode;
pub use omnibar_view::{OmnibarCommand, OmnibarEvent, OmnibarView};
pub use ops_model::{OpsCommand, OpsEvent, OpsModel};
pub use ops_view::OpsView;
pub use console::{ConsoleCommand, ConsoleEvent, ConsoleOptions, ConsoleTarget, ConsoleView};

use async_channel::{Receiver, Sender};
use cards::KeyAction;
use face::{FaceAnim, FaceRaster};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, rgba, size, App, Application, Bounds, ClipboardEntry,
    ClipboardItem, Context, FocusHandle, ImageFormat, KeyDownEvent, KeyUpEvent, Keystroke,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Task, TitlebarOptions,
    Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions,
};

/// An image extracted from the clipboard ready to upload to `/api/attachments`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedImage {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Extracts an image from GPUI's `ClipboardItem`, falling back to Win32 `CF_HDROP` / `CF_DIB`
/// when the clipboard holds a bitmap or copied image file that GPUI's reader skips.
pub fn extract_clipboard_image(item: Option<&ClipboardItem>) -> Option<PastedImage> {
    if let Some(item) = item {
        for entry in item.entries() {
            if let ClipboardEntry::Image(img) = entry {
                match img.format {
                    ImageFormat::Png => {
                        return Some(PastedImage { mime: "image/png", bytes: img.bytes.clone() });
                    }
                    ImageFormat::Jpeg => {
                        return Some(PastedImage { mime: "image/jpeg", bytes: img.bytes.clone() });
                    }
                    ImageFormat::Gif => {
                        return Some(PastedImage { mime: "image/gif", bytes: img.bytes.clone() });
                    }
                    ImageFormat::Webp => {
                        return Some(PastedImage { mime: "image/webp", bytes: img.bytes.clone() });
                    }
                    ImageFormat::Bmp => {
                        if let Ok(decoded) =
                            image::load_from_memory_with_format(&img.bytes, image::ImageFormat::Bmp)
                        {
                            let mut png = Vec::new();
                            if decoded
                                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                                .is_ok()
                            {
                                return Some(PastedImage { mime: "image/png", bytes: png });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    win32::read_clipboard_image().map(|(_, mime, bytes)| PastedImage { mime, bytes })
}
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::rc::Rc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Voice pipeline phase, same values as `VoicePhase` in `ui/app/island/page.tsx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoicePhase {
    #[default]
    Idle,
    Listening,
    Thinking,
    Speaking,
    PointAsk,
}

impl VoicePhase {
    /// Unknown or missing states read as `Idle`, like the web island does.
    pub fn parse(s: &str) -> Self {
        match s {
            "listening" => Self::Listening,
            "thinking" => Self::Thinking,
            "speaking" => Self::Speaking,
            "point_ask" => Self::PointAsk,
            _ => Self::Idle,
        }
    }
}

/// Host → island.
#[derive(Debug, Clone, PartialEq)]
pub enum IslandCommand {
    /// Push-to-talk / voice pipeline phase (`Ctrl+Alt+S` held → `Listening`, waiting on ask → `Thinking`…).
    SetPhase(VoicePhase),
    /// TTS playback state (from the `talking`/`speak` SSE events).
    SetSpeaking(bool),
    /// 0..1 mic or playback level, drives the listening/speaking face.
    SetLevel(f32),
    /// Full pending list (oldest first); the card shows the first one.
    SetApprovals(Vec<PendingApproval>),
    SetGuide(Option<ActiveGuide>),
    SetDnd { on: bool, missed: u32 },
    /// Quick tap of `Ctrl+Alt+S` or tray: open the Point & Ask card and take keyboard focus.
    OpenPointAsk { context: Option<String> },
    /// Foreground window title captured after the card opened from a face click.
    SetPointAskContext(Option<String>),
    /// Dictation transcript replaces the typed question.
    SetPointAskQuestion(String),
    /// Streamed answer chunk from `/api/voice/ask/stream`.
    AppendAnswer(String),
    /// Answer stream ended (or failed: pass the error text as a last `AppendAnswer`).
    FinishAnswer,
    ClosePointAsk,
    /// Show a transient expression (~1.5s): `Alert` on a new event, `Happy` when a session finishes.
    Flash(FaceMode),
    Show,
    Hide,
    /// Tray "Toggle Floating Island".
    Toggle,
    /// Close the window and end the GPUI loop (the island thread exits).
    Quit,
}

/// Island → host.
#[derive(Debug, Clone, PartialEq)]
pub enum IslandEvent {
    /// The window exists; `hwnd` lets the host keep its own topmost/z-order logic in sync.
    Ready { hwnd: isize },
    /// GPUI could not create the window (no DX11 device, etc.): the host should fall back to WebView2.
    Failed(String),
    ApprovalAnswered { id: String, allow: bool },
    /// Guide Skip (`keep: false`) / Keep (`keep: true`) → `POST /api/guide/feedback`.
    GuideFeedback { keep: bool },
    /// Guide ✕ or Escape → `POST /api/guide/clear`.
    GuideClear,
    /// Opened from a face click: the host should capture screen context and send `SetPointAskContext`.
    PointAskOpened,
    PointAskSubmit { question: String, context: Option<String> },
    PointAskClosed,
    /// Ctrl+D pressed inside Point & Ask (auto-repeat is swallowed): start, or stop if a tap-started recording is live.
    DictationToggle,
    /// D released after holding Ctrl+D ≥ [`DICTATION_HOLD`]: stop and transcribe if recording (hold-to-talk).
    DictationStop,
    /// Stop Speaking (✕) button on the face.
    StopSpeaking,
    /// DND badge clicked; `on` is the requested state → `POST /api/voice/dnd`.
    DndToggled { on: bool },
    VisibilityChanged(bool),
    /// The GPUI loop ended.
    Exited,
}

/// Holding Ctrl+D at least this long is hold-to-talk; shorter is a tap that toggles (matches `ui/lib/useDictation.ts`).
pub const DICTATION_HOLD: Duration = Duration::from_millis(350);

/// How long `IslandCommand::Flash` expressions last (matches the web island).
pub const FLASH: Duration = Duration::from_millis(1500);
/// Face size inside the pill (logical px, same as `<RobotFace size={56}>`... plus padding).
pub const FACE_SIZE: f32 = 64.0;
/// `speaking` phase with no TTS playing (TTS off, or playback already ended before the event) → idle.
pub const SPEAKING_GRACE: Duration = Duration::from_secs(12);
/// Longest a voice ask may show `thinking` without any voice update.
pub const THINKING_MAX: Duration = Duration::from_secs(90);
/// `listening` with no mic level for this long means the key-up / end event was lost.
pub const LISTENING_MAX: Duration = Duration::from_secs(30);
/// TTS reported playing with no update at all for this long is treated as ended.
pub const SPEAKING_MAX: Duration = Duration::from_secs(300);
/// Animated faces (speaking, thinking, easing) redraw at ~60 fps; [`FaceRaster`] caches rasterized
/// frames in an LRU so repeated/snapped poses are free.
pub const ANIM_FRAME: Duration = Duration::from_millis(16);
/// Caret blink half-period in Point & Ask.
const CARET_BLINK: Duration = Duration::from_millis(530);

/// The web island capped expanded content at 440px.
pub const MAX_EXPANDED_H: f32 = 440.0;

/// What the window has to do after a command, beyond re-rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    Show,
    Hide,
    /// Take (true) or give back (false) keyboard focus for Point & Ask.
    Focus(bool),
    Quit,
}

/// All island state, free of GPUI so it can be unit-tested.
#[derive(Debug, Clone)]
pub struct IslandModel {
    pub phase: VoicePhase,
    pub speaking: bool,
    pub level: f32,
    pub approvals: Vec<PendingApproval>,
    pub guide: Option<ActiveGuide>,
    pub point_ask: Option<PointAsk>,
    pub dnd: bool,
    pub missed: u32,
    pub flash: Option<(FaceMode, Instant)>,
    pub visible: bool,
    /// Last phase / speaking / level update, for [`IslandModel::expire_stale_voice`].
    pub voice_at: Instant,
}

impl IslandModel {
    pub fn new(visible: bool) -> Self {
        Self {
            phase: VoicePhase::Idle,
            speaking: false,
            level: 0.0,
            approvals: Vec::new(),
            guide: None,
            point_ask: None,
            dnd: false,
            missed: 0,
            flash: None,
            visible,
            voice_at: Instant::now(),
        }
    }

    /// Drops a voice phase that nothing will ever end. The server emits `voice_state` `thinking`/`speaking`
    /// but never `idle` (the web island reset itself locally), so without this the face stayed in an
    /// animated mode forever and the island re-rendered at full frame rate for hours (~40% of a core).
    /// Returns true when it changed the phase.
    pub fn expire_stale_voice(&mut self, now: Instant) -> bool {
        let quiet = now.saturating_duration_since(self.voice_at);
        let stale = match self.phase {
            VoicePhase::Speaking => !self.speaking && quiet > SPEAKING_GRACE,
            VoicePhase::Thinking => !self.point_ask.as_ref().is_some_and(|p| p.busy) && quiet > THINKING_MAX,
            VoicePhase::Listening => quiet > LISTENING_MAX,
            VoicePhase::Idle | VoicePhase::PointAsk => false,
        };
        let stuck_tts = self.speaking && quiet > SPEAKING_MAX;
        if stuck_tts {
            self.speaking = false;
        }
        if stale || (stuck_tts && self.phase == VoicePhase::Speaking) {
            self.phase = VoicePhase::Idle;
            self.level = 0.0;
            return true;
        }
        stuck_tts
    }

    pub fn apply(&mut self, cmd: IslandCommand, now: Instant) -> Effect {
        use IslandCommand as C;
        match cmd {
            C::SetPhase(p) => {
                self.phase = p;
                self.voice_at = now;
                if p == VoicePhase::Idle {
                    self.level = 0.0;
                }
            }
            C::SetSpeaking(s) => {
                self.speaking = s;
                self.voice_at = now;
                // TTS playback ended: the server's `speaking` phase has no `idle` counterpart.
                if !s && self.phase == VoicePhase::Speaking {
                    self.phase = VoicePhase::Idle;
                    self.level = 0.0;
                }
            }
            C::SetLevel(l) => {
                self.level = if l.is_finite() { l.clamp(0.0, 1.0) } else { 0.0 };
                self.voice_at = now;
            }
            C::SetApprovals(a) => self.approvals = a,
            C::SetGuide(g) => self.guide = g,
            C::SetDnd { on, missed } => {
                self.dnd = on;
                self.missed = missed;
            }
            C::OpenPointAsk { context } => {
                self.point_ask = Some(PointAsk { context, ..Default::default() });
                self.phase = VoicePhase::PointAsk;
                if !self.visible {
                    self.visible = true;
                    // Show first; focus follows on the next render (the window must be visible to take it).
                    return Effect::Show;
                }
                return Effect::Focus(true);
            }
            C::SetPointAskContext(ctx) => {
                if let Some(p) = &mut self.point_ask {
                    p.context = ctx;
                }
            }
            C::SetPointAskQuestion(q) => {
                if let Some(p) = &mut self.point_ask {
                    p.set_question(q.chars().take(cards::MAX_QUESTION).collect());
                }
            }
            C::AppendAnswer(chunk) => {
                if let Some(p) = &mut self.point_ask {
                    p.answer.push_str(&chunk);
                }
            }
            C::FinishAnswer => {
                if let Some(p) = &mut self.point_ask {
                    p.busy = false;
                }
                if self.phase == VoicePhase::Thinking {
                    self.phase = VoicePhase::PointAsk;
                }
            }
            C::ClosePointAsk => return self.close_point_ask(),
            C::Flash(mode) => self.flash = Some((mode, now + FLASH)),
            C::Show => {
                self.visible = true;
                return Effect::Show;
            }
            C::Hide => {
                self.visible = false;
                self.point_ask = None;
                return Effect::Hide;
            }
            C::Toggle => return self.apply(if self.visible { C::Hide } else { C::Show }, now),
            C::Quit => return Effect::Quit,
        }
        Effect::None
    }

    fn close_point_ask(&mut self) -> Effect {
        if self.point_ask.take().is_none() {
            return Effect::None;
        }
        if self.phase == VoicePhase::PointAsk {
            self.phase = VoicePhase::Idle;
        }
        Effect::Focus(false)
    }

    /// The guide card shows only while the step is still being learned (or forced).
    pub fn guide_card(&self) -> Option<&ActiveGuide> {
        self.guide.as_ref().filter(|g| g.shows_card())
    }

    /// Any card open → the pill grows to `EXPANDED_W`.
    pub fn expanded(&self) -> bool {
        !self.approvals.is_empty() || self.guide_card().is_some() || self.point_ask.is_some()
    }

    /// Same precedence as `faceMode` in page.tsx, with `Flash` overriding the calm states.
    pub fn face_mode(&self, now: Instant) -> FaceMode {
        let flash = self.flash.filter(|(_, until)| now < *until).map(|(m, _)| m);
        if self.phase == VoicePhase::Listening {
            FaceMode::Listening
        } else if self.speaking || self.phase == VoicePhase::Speaking {
            FaceMode::Speaking
        } else if self.phase == VoicePhase::Thinking || self.point_ask.as_ref().is_some_and(|p| p.busy) {
            FaceMode::Thinking
        } else if let Some(m) = flash {
            m
        } else if !self.approvals.is_empty() {
            FaceMode::Worried
        } else if self.guide.is_some() {
            FaceMode::Alert
        } else if self.point_ask.is_some() {
            FaceMode::Listening
        } else {
            FaceMode::Idle
        }
    }

    /// Logical window size for the current content (bottom-right anchored by [`win32::resize_anchored`]),
    /// from the per-card estimates. The view prefers the measured layout height ([`Self::desired_size_for`]).
    pub fn desired_size(&self) -> (f32, f32) {
        self.desired_size_for(None)
    }

    /// Like [`Self::desired_size`], using `measured_cards` (laid-out height of the cards column) when known.
    pub fn desired_size_for(&self, measured_cards: Option<f32>) -> (f32, f32) {
        if !self.expanded() {
            return (win32::COLLAPSED_W, win32::COLLAPSED_H);
        }
        if let Some(cards) = measured_cards.filter(|h| *h > 0.0) {
            return (win32::EXPANDED_W, (win32::COLLAPSED_H + cards).ceil().clamp(win32::COLLAPSED_H, MAX_EXPANDED_H));
        }
        let mut h = win32::COLLAPSED_H;
        if let Some(a) = self.approvals.first() {
            h += cards::approval_height(a);
        }
        if let Some(g) = self.guide_card() {
            h += cards::guide_height(g);
        }
        if let Some(p) = &self.point_ask {
            h += cards::point_ask_height(p);
        }
        (win32::EXPANDED_W, h.clamp(win32::COLLAPSED_H, MAX_EXPANDED_H))
    }

    /// Optimistically drops an answered approval so the next one (or the collapsed pill) shows at once.
    pub fn remove_approval(&mut self, id: &str) {
        self.approvals.retain(|a| a.id != id);
    }
}

fn is_dictation_key(ks: &Keystroke) -> bool {
    ks.modifiers.control && !ks.modifiers.alt && ks.key.eq_ignore_ascii_case("d")
}

/// The GPUI root view of the island window.
pub struct IslandView {
    pub model: IslandModel,
    events: Sender<IslandEvent>,
    hwnd: Option<win32::Hwnd>,
    face: FaceAnim,
    face_raster: FaceRaster,
    focus: FocusHandle,
    caret_on: bool,
    next_caret: Instant,
    wants_focus: bool,
    release_focus: bool,
    face_press_pos: Option<Point<Pixels>>,
    /// When Ctrl+D went down (non-repeat); a D key-up ≥ [`DICTATION_HOLD`] later stops hold-to-talk.
    dictation_down: Option<Instant>,
    /// Laid-out height of the cards column, written during prepaint (0 = not measured yet).
    measured_cards: Rc<Cell<f32>>,
    last_size: (f32, f32),
    /// A ~30 fps animation frame timer is armed (see [`ANIM_FRAME`]).
    frame_pending: bool,
    _tasks: Vec<Task<()>>,
}

impl IslandView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        commands: Receiver<IslandCommand>,
        events: Sender<IslandEvent>,
        visible: bool,
    ) -> Self {
        let hwnd = win32::hwnd_of(window);
        if let Some(h) = hwnd {
            // Win32 calls re-enter GPUI's wndproc (WM_SIZE, WM_STYLECHANGED); run them after this update.
            // The window was created hidden so its temporary caption frame is never seen.
            // Emit Ready only after styles, placement, and initial show/refresh have run so callers
            // see the final HWND state and the first GPUI frame is presented on show.
            let ready_events = events.clone();
            cx.spawn_in(window, async move |this, cx| {
                win32::apply_overlay_styles(h);
                win32::place_bottom_right(h, win32::COLLAPSED_W, win32::COLLAPSED_H);
                if visible {
                    win32::set_visible(h, true);
                    let _ = this.update_in(cx, |_, window, _| window.refresh());
                }
                let _ = ready_events.try_send(IslandEvent::Ready { hwnd: h.as_isize() });
            })
            .detach();
        }

        let command_loop = cx.spawn_in(window, async move |this, cx| {
            while let Ok(cmd) = commands.recv().await {
                if this.update_in(cx, |view, window, cx| view.handle_command(cmd, window, cx)).is_err() {
                    break;
                }
            }
        });

        // Wakes the view for idle drift/blinks, the Point & Ask caret, and flash/voice expiry without
        // competing with `schedule_frame` when an active mode is already animating at `ANIM_FRAME`.
        let ticker = cx.spawn_in(window, async move |this, cx| loop {
            let wait = this
                .update_in(cx, |view, _w, cx| {
                    let now = Instant::now();
                    let mut dirty = view.model.expire_stale_voice(now);
                    if !view.model.visible {
                        return Duration::from_secs(1);
                    }
                    if view.model.point_ask.is_some() && now >= view.next_caret {
                        view.caret_on = !view.caret_on;
                        view.next_caret = now + CARET_BLINK;
                        dirty = true;
                    }
                    if dirty
                        || (!view.frame_pending
                            && face::face_changed(
                                &view.face,
                                view.model.face_mode(now),
                                view.model.level,
                                &view.face_raster,
                                now,
                            ))
                    {
                        cx.notify();
                    }
                    view.next_tick(now)
                })
                .ok();
            let Some(wait) = wait else { break };
            cx.background_executor().timer(wait).await;
        });

        let now = Instant::now();
        Self {
            model: IslandModel::new(visible),
            events,
            hwnd,
            face: FaceAnim::new(now),
            face_raster: FaceRaster::default(),
            focus: cx.focus_handle(),
            caret_on: true,
            next_caret: now + CARET_BLINK,
            wants_focus: false,
            release_focus: false,
            face_press_pos: None,
            dictation_down: None,
            measured_cards: Rc::new(Cell::new(0.0)),
            last_size: (win32::COLLAPSED_W, win32::COLLAPSED_H),
            frame_pending: false,
            _tasks: vec![command_loop, ticker],
        }
    }

    fn next_tick(&self, now: Instant) -> Duration {
        // When `schedule_frame` is driving an active animation at `ANIM_FRAME`, the ticker only needs
        // to wake for low-frequency housekeeping (caret blink, flash expiry, stale-voice expiry).
        let mut wake = if self.frame_pending {
            now + Duration::from_millis(250)
        } else {
            self.face.next_wake(now)
        };
        if self.model.point_ask.is_some() {
            wake = wake.min(self.next_caret);
        }
        if let Some((_, until)) = self.model.flash {
            if until > now {
                wake = wake.min(until);
            }
        }
        wake.saturating_duration_since(now).max(Duration::from_millis(16))
    }

    pub(crate) fn emit(&self, ev: IslandEvent) {
        let _ = self.events.try_send(ev);
    }

    fn run_win32(&self, cx: &mut Context<Self>, f: impl FnOnce(win32::Hwnd) + 'static) {
        if let Some(h) = self.hwnd {
            cx.foreground_executor().spawn(async move { f(h) }).detach();
        }
    }

    fn handle_command(&mut self, cmd: IslandCommand, window: &mut Window, cx: &mut Context<Self>) {
        let effect = self.model.apply(cmd, Instant::now());
        self.apply_effect(effect, window, cx);
        cx.notify();
    }

    fn apply_effect(&mut self, effect: Effect, window: &mut Window, cx: &mut Context<Self>) {
        match effect {
            Effect::None => {}
            Effect::Show | Effect::Hide => {
                let visible = effect == Effect::Show;
                self.wants_focus = visible && self.model.point_ask.is_some();
                self.run_win32(cx, move |h| win32::set_visible(h, visible));
                if visible {
                    window.refresh();
                }
                self.emit(IslandEvent::VisibilityChanged(visible));
            }
            Effect::Focus(take) => {
                self.wants_focus = take;
                if !take {
                    self.run_win32(cx, |h| win32::set_activatable(h, false));
                }
            }
            Effect::Quit => {
                window.remove_window();
                cx.quit();
            }
        }
    }

    pub(crate) fn answer_approval(&mut self, id: &str, allow: bool) {
        self.model.remove_approval(id);
        self.emit(IslandEvent::ApprovalAnswered { id: id.to_string(), allow });
    }

    pub(crate) fn guide_feedback(&mut self, keep: bool) {
        self.model.guide = None;
        self.emit(IslandEvent::GuideFeedback { keep });
    }

    pub(crate) fn toggle_dnd(&mut self) {
        let on = !self.model.dnd;
        self.model.dnd = on;
        self.emit(IslandEvent::DndToggled { on });
    }

    pub(crate) fn submit_point_ask(&mut self) {
        let Some(p) = &mut self.model.point_ask else { return };
        if let KeyAction::Submit(question) = p.handle_key("enter", None, false, false, false) {
            let context = p.context.clone();
            self.emit(IslandEvent::PointAskSubmit { question, context });
        }
    }

    pub(crate) fn focus_input(&self, window: &mut Window) {
        self.focus.focus(window);
    }

    pub(crate) fn close_point_ask(&mut self) {
        if self.model.close_point_ask() != Effect::None {
            self.wants_focus = false;
            // Applied in the next render via `run_win32` (never call Win32 from inside a GPUI event handler).
            self.release_focus = true;
            self.emit(IslandEvent::PointAskClosed);
        }
    }

    fn face_mouse_down(&mut self, ev: &MouseDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.face_press_pos = Some(ev.position);
    }

    fn face_mouse_move(&mut self, ev: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.face_press_pos else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.face_press_pos = None;
            return;
        }
        let dx = f32::from(ev.position.x - start.x);
        let dy = f32::from(ev.position.y - start.y);
        if dx.hypot(dy) >= 4.0 {
            self.face_press_pos = None;
            self.run_win32(cx, win32::start_drag);
        }
    }

    fn face_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.face_press_pos.take().is_none() {
            return;
        }
        if self.model.point_ask.is_some() {
            self.close_point_ask();
        } else {
            self.model.apply(IslandCommand::OpenPointAsk { context: None }, Instant::now());
            self.wants_focus = true;
            self.emit(IslandEvent::PointAskOpened);
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if self.model.point_ask.is_none() {
            if ks.key == "escape" && self.model.guide_card().is_some() {
                self.model.guide = None;
                self.emit(IslandEvent::GuideClear);
                cx.notify();
            }
            return;
        }
        if ev.is_held && is_dictation_key(ks) {
            // OS auto-repeat while Ctrl+D is held: swallow it, or each repeat toggles the mic straight back off.
            cx.stop_propagation();
            return;
        }
        let action = self.model.point_ask.as_mut().map(|p| {
            p.handle_key(
                &ks.key,
                ks.key_char.as_deref(),
                ks.modifiers.control,
                ks.modifiers.alt,
                ks.modifiers.shift,
            )
        });
        match action {
            Some(KeyAction::Submit(question)) => {
                let context = self.model.point_ask.as_ref().and_then(|p| p.context.clone());
                self.emit(IslandEvent::PointAskSubmit { question, context });
            }
            Some(KeyAction::Close) => self.close_point_ask(),
            Some(KeyAction::ToggleDictation) => {
                self.dictation_down = Some(Instant::now());
                self.emit(IslandEvent::DictationToggle);
            }
            Some(KeyAction::Paste) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    if let Some(p) = &mut self.model.point_ask {
                        if p.insert_str(&text) {
                            self.caret_on = true;
                            self.next_caret = Instant::now() + CARET_BLINK;
                        }
                    }
                }
            }
            Some(KeyAction::Copy) => {
                if let Some(text) = selectable::selected_text(_window, cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                } else if let Some(p) = &self.model.point_ask {
                    if let Some(sel) = p.selected_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(sel));
                    } else if !p.question.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(p.question.clone()));
                    }
                }
            }
            Some(KeyAction::Cut(text)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.caret_on = true;
                self.next_caret = Instant::now() + CARET_BLINK;
            }
            Some(KeyAction::Edited) => {
                self.caret_on = true;
                self.next_caret = Instant::now() + CARET_BLINK;
            }
            Some(KeyAction::Ignored) | None => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_key_up(&mut self, ev: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !ev.keystroke.key.eq_ignore_ascii_case("d") {
            return;
        }
        let Some(since) = self.dictation_down.take() else { return };
        if since.elapsed() >= DICTATION_HOLD {
            self.emit(IslandEvent::DictationStop);
        }
        cx.stop_propagation();
    }

    /// Resizes the native window when the content's desired size changed (deferred, bottom-right anchored).
    /// Next animation frame in [`ANIM_FRAME`] rather than at vsync rate (`request_animation_frame`).
    fn schedule_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.frame_pending || !self.model.visible {
            return;
        }
        self.frame_pending = true;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(ANIM_FRAME).await;
            let _ = this.update_in(cx, |view, _w, cx| {
                view.frame_pending = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_size(&mut self, cx: &mut Context<Self>) {
        if !self.model.expanded() {
            self.measured_cards.set(0.0);
        }
        let (w, h) = self.model.desired_size_for(Some(self.measured_cards.get()));
        let (w, h) = win32::clamp_logical(w, h);
        if (w, h) != self.last_size {
            self.last_size = (w, h);
            self.run_win32(cx, move |hwnd| {
                win32::resize_anchored(hwnd, w, h);
            });
        }
    }
}

impl Render for IslandView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        selectable::begin_frame(window, cx);
        let now = Instant::now();
        self.sync_size(cx);
        if self.wants_focus && self.model.visible {
            self.wants_focus = false;
            self.run_win32(cx, |h| win32::set_activatable(h, true));
            self.focus.focus(window);
        }
        if std::mem::take(&mut self.release_focus) {
            self.run_win32(cx, |h| win32::set_activatable(h, false));
        }

        self.model.expire_stale_voice(now);
        let mode = self.model.face_mode(now);
        if self.face.step(mode, self.model.level, (0.0, 0.0), now) {
            self.schedule_frame(window, cx);
        }

        let expanded = self.model.expanded();
        let more = self.model.approvals.len().saturating_sub(1);
        let approval = self.model.approvals.first().cloned();
        let guide = self.model.guide_card().cloned();
        let point_ask = self.model.point_ask.clone();

        // Fixed width (not w_full) so the measured height doesn't depend on the window's current width,
        // and flex_none so it keeps its natural height while the window is still the old size.
        let measured = self.measured_cards.clone();
        let mut cards_col = div().relative().flex_none().w(px(win32::EXPANDED_W - 4.0)).flex().flex_col().child(
            canvas(
                move |bounds, window, _cx| {
                    let h = f32::from(bounds.size.height);
                    if (measured.get() - h).abs() > 0.5 {
                        measured.set(h);
                        // Can't refresh mid-draw; re-render right after this frame to resize the window.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        if let Some(a) = &approval {
            cards_col = cards_col.child(cards::approval_card(a, more, cx));
        }
        if let Some(g) = &guide {
            cards_col = cards_col.child(cards::guide_card(g, cx));
        }
        if let Some(p) = &point_ask {
            cards_col = cards_col.child(cards::point_ask_card(p, self.model.phase, self.caret_on, cx));
        }

        let mouse_up_entity = cx.entity().downgrade();
        div()
            .id("island-root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_view, ev: &MouseDownEvent, window, cx| {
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
                cx.listener(|_view, ev: &MouseDownEvent, window, cx| {
                    if let Some(text) = selectable::copy_on_right_click(ev, window, cx) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.stop_propagation();
                    }
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .items_end()
            .px(px(2.0))
            .font_family("Segoe UI")
            .when(expanded, |d| d.child(cards_col))
            .child(
                div()
                    .id("face")
                    .relative()
                    .flex_none()
                    .size(px(FACE_SIZE + 12.0))
                    .p(px(6.0))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::face_mouse_down))
                    .on_mouse_move(cx.listener(Self::face_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::face_mouse_up))
                    .child(face::render_face(&self.face, mode, FACE_SIZE, &mut self.face_raster, window))
                    .when(mode == FaceMode::Speaking, |d| {
                        d.child(
                            div()
                                .id("stop-speaking")
                                .absolute()
                                .top(px(0.0))
                                .right(px(0.0))
                                .size(px(20.0))
                                .rounded_full()
                                .bg(rgba(0x0F172AE6))
                                .border_1()
                                .border_color(rgba(0xFFFFFF33))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.0))
                                .text_color(rgb(0xE2E8F0))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0xE11D48)).text_color(rgb(0xFFFFFF)))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_up(MouseButton::Left, cx.listener(|view, _, _, cx| {
                                    cx.stop_propagation();
                                    view.model.speaking = false;
                                    if view.model.phase == VoicePhase::Speaking {
                                        view.model.phase = VoicePhase::Idle;
                                    }
                                    view.emit(IslandEvent::StopSpeaking);
                                    cx.notify();
                                }))
                                .child("✕"),
                        )
                    })
                    .child(cards::dnd_badge(self.model.dnd, self.model.missed, cx)),
            )
    }
}

/// Options for [`spawn_island`].
#[derive(Debug, Clone)]
pub struct IslandOptions {
    /// Show the pill immediately (the WebView2 island was always visible at startup).
    pub start_visible: bool,
}

impl Default for IslandOptions {
    fn default() -> Self {
        Self { start_visible: true }
    }
}

/// Handle to a running island: send commands, receive events.
pub struct IslandHandle {
    commands: Sender<IslandCommand>,
    pub events: Receiver<IslandEvent>,
    thread: Option<JoinHandle<()>>,
}

impl IslandHandle {
    /// Non-blocking; false if the island has exited.
    pub fn send(&self, cmd: IslandCommand) -> bool {
        self.commands.try_send(cmd).is_ok()
    }

    /// A cloneable sender for other threads (shortcut handler, tray, SSE client).
    pub fn sender(&self) -> Sender<IslandCommand> {
        self.commands.clone()
    }

    /// Asks the island to quit and waits for its thread.
    pub fn shutdown(mut self) {
        let _ = self.commands.try_send(IslandCommand::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Options for [`spawn_omnibar`] and [`spawn_shared`].
#[derive(Debug, Clone, Default)]
pub struct OmnibarOptions {
    /// Show the omnibar immediately on startup (normally `false`, opened by hotkey/tray).
    pub start_visible: bool,
    /// Optional default project (`p:<name>`) pre-populated in the input.
    pub default_project: Option<String>,
}

/// Handle to a running omnibar window: send commands, receive events.
pub struct OmnibarHandle {
    commands: Sender<OmnibarCommand>,
    pub events: Receiver<OmnibarEvent>,
    thread: Option<JoinHandle<()>>,
}

impl OmnibarHandle {
    /// Non-blocking; false if the omnibar has exited.
    pub fn send(&self, cmd: OmnibarCommand) -> bool {
        self.commands.try_send(cmd).is_ok()
    }

    /// A cloneable sender for other threads (hotkey, tray, bridge).
    pub fn sender(&self) -> Sender<OmnibarCommand> {
        self.commands.clone()
    }

    /// Asks the omnibar to quit and waits for its thread if this handle owns it.
    pub fn shutdown(mut self) {
        let _ = self.commands.try_send(OmnibarCommand::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Options for [`spawn_ops`] and [`spawn_shared`].
#[derive(Debug, Clone)]
pub struct OpsOptions {
    /// Show the 2D operations radar window immediately on startup.
    pub start_visible: bool,
    /// Initial window width in logical pixels.
    pub width: f32,
    /// Initial window height in logical pixels.
    pub height: f32,
}

impl Default for OpsOptions {
    fn default() -> Self {
        Self {
            start_visible: false,
            width: 1120.0,
            height: 760.0,
        }
    }
}

/// Handle to a running 2D operations radar window: send commands, receive events.
pub struct OpsHandle {
    commands: Sender<OpsCommand>,
    pub events: Receiver<OpsEvent>,
    thread: Option<JoinHandle<()>>,
}

impl OpsHandle {
    /// Non-blocking; false if the ops view has exited.
    pub fn send(&self, cmd: OpsCommand) -> bool {
        self.commands.try_send(cmd).is_ok()
    }

    /// A cloneable sender for other threads (bridge, tray, hotkeys).
    pub fn sender(&self) -> Sender<OpsCommand> {
        self.commands.clone()
    }

    /// Asks the ops view to quit and waits for its thread if this handle owns it.
    pub fn shutdown(mut self) {
        let _ = self.commands.try_send(OpsCommand::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Handle to the native Brain Console (a modal layer inside the Ops radar window): send commands, receive events.
pub struct ConsoleHandle {
    commands: Sender<ConsoleCommand>,
    pub events: Receiver<ConsoleEvent>,
    thread: Option<JoinHandle<()>>,
}

impl ConsoleHandle {
    /// Non-blocking; false if the console has exited.
    pub fn send(&self, cmd: ConsoleCommand) -> bool {
        self.commands.try_send(cmd).is_ok()
    }

    /// A cloneable sender for other threads (bridge, tray, ops, omnibar jumps).
    pub fn sender(&self) -> Sender<ConsoleCommand> {
        self.commands.clone()
    }

    /// Asks the console to quit and waits for its thread if this handle owns it.
    pub fn shutdown(mut self) {
        let _ = self.commands.try_send(ConsoleCommand::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts the island on its own thread with its own GPUI event loop, next to the host's (Tauri) loop.
/// On Windows GPUI treats the thread that creates the platform as its UI thread, so this does not need
/// the process main thread.
pub fn spawn_island(options: IslandOptions) -> std::io::Result<IslandHandle> {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let thread = std::thread::Builder::new()
        .name("relie-island".into())
        .spawn(move || run_island(options, cmd_rx, ev_tx))?;
    Ok(IslandHandle { commands: cmd_tx, events: ev_rx, thread: Some(thread) })
}

/// Starts the omnibar on its own thread with its own GPUI event loop.
/// Prefer [`spawn_shared`] when running both the island and the omnibar in the same process.
pub fn spawn_omnibar(options: OmnibarOptions) -> std::io::Result<OmnibarHandle> {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let thread = std::thread::Builder::new()
        .name("relie-omnibar".into())
        .spawn(move || run_omnibar(options, cmd_rx, ev_tx))?;
    Ok(OmnibarHandle { commands: cmd_tx, events: ev_rx, thread: Some(thread) })
}

/// Starts the island, omnibar, 2D ops radar, and Brain Console on a single shared GPUI
/// [`Application`] thread.
///
/// [`IslandHandle`] owns the thread; calling `island.shutdown()` quits the shared GPUI loop.
pub fn spawn_shared(
    island: IslandOptions,
    omnibar: OmnibarOptions,
    ops: OpsOptions,
    console: ConsoleOptions,
) -> std::io::Result<(IslandHandle, OmnibarHandle, OpsHandle, ConsoleHandle)> {
    let (island_cmd_tx, island_cmd_rx) = async_channel::unbounded();
    let (island_ev_tx, island_ev_rx) = async_channel::unbounded();
    let (omni_cmd_tx, omni_cmd_rx) = async_channel::unbounded();
    let (omni_ev_tx, omni_ev_rx) = async_channel::unbounded();
    let (ops_cmd_tx, ops_cmd_rx) = async_channel::unbounded();
    let (ops_ev_tx, ops_ev_rx) = async_channel::unbounded();
    let (console_cmd_tx, console_cmd_rx) = async_channel::unbounded();
    let (console_ev_tx, console_ev_rx) = async_channel::unbounded();
    let thread = std::thread::Builder::new()
        .name("relie-gpui".into())
        .spawn(move || {
            run_shared(
                island,
                island_cmd_rx,
                island_ev_tx,
                omnibar,
                omni_cmd_rx,
                omni_ev_tx,
                ops,
                ops_cmd_rx,
                ops_ev_tx,
                console,
                console_cmd_rx,
                console_ev_tx,
            )
        })?;
    Ok((
        IslandHandle { commands: island_cmd_tx, events: island_ev_rx, thread: Some(thread) },
        OmnibarHandle { commands: omni_cmd_tx, events: omni_ev_rx, thread: None },
        OpsHandle { commands: ops_cmd_tx, events: ops_ev_rx, thread: None },
        ConsoleHandle { commands: console_cmd_tx, events: console_ev_rx, thread: None },
    ))
}

/// Starts the 2D operations radar on its own thread with its own GPUI event loop.
/// Prefer [`spawn_shared`] when running alongside the island and omnibar in the same process.
pub fn spawn_ops(options: OpsOptions) -> std::io::Result<OpsHandle> {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let thread = std::thread::Builder::new()
        .name("relie-ops".into())
        .spawn(move || run_ops(options, cmd_rx, ev_tx))?;
    Ok(OpsHandle { commands: cmd_tx, events: ev_rx, thread: Some(thread) })
}

fn overlay_window_options(title: &'static str, width: f32, height: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(width), px(height)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Server),
        ..Default::default()
    }
}

/// Window options for the pill: transparent popup (tool window), created hidden and unfocused;
/// [`win32::apply_overlay_styles`] then strips the frame and shows it.
///
/// `titlebar` is deliberately `Some` with `appears_transparent: false`: with no titlebar GPUI insets the
/// client area by an invisible resize border (~9px left/right/bottom) that would block clicks around the
/// pill. Once the style is `WS_POPUP` the default non-client calculation leaves no frame at all.
pub fn window_options() -> WindowOptions {
    overlay_window_options("Relie Island", win32::COLLAPSED_W, win32::COLLAPSED_H)
}

/// Window options for the omnibar: transparent popup (tool window), created hidden and unfocused;
/// [`win32::apply_activating_overlay_styles`] then strips the frame and configures it as a
/// centered-top activating overlay.
pub fn omnibar_window_options() -> WindowOptions {
    overlay_window_options("Relie Omnibar", win32::OMNIBAR_W, win32::OMNIBAR_MIN_H)
}

/// Runs the island's GPUI loop on the current thread until `IslandCommand::Quit`.
pub fn run_island(options: IslandOptions, commands: Receiver<IslandCommand>, events: Sender<IslandEvent>) {
    let exit_events = events.clone();
    Application::new().run(move |cx: &mut App| {
        let ev = events.clone();
        let visible = options.start_visible;
        let opened = cx.open_window(window_options(), move |window, cx| {
            cx.new(|cx| IslandView::new(window, cx, commands, ev, visible))
        });
        if let Err(e) = opened {
            let _ = events.try_send(IslandEvent::Failed(e.to_string()));
            cx.quit();
        }
    });
    let _ = exit_events.try_send(IslandEvent::Exited);
}

/// Runs the omnibar's GPUI loop on the current thread until `OmnibarCommand::Quit`.
pub fn run_omnibar(options: OmnibarOptions, commands: Receiver<OmnibarCommand>, events: Sender<OmnibarEvent>) {
    let exit_events = events.clone();
    Application::new().run(move |cx: &mut App| {
        let ev = events.clone();
        let visible = options.start_visible;
        let default_project = options.default_project;
        let opened = cx.open_window(omnibar_window_options(), move |window, cx| {
            cx.new(|cx| OmnibarView::new(window, cx, commands, ev, default_project.as_deref(), visible, true))
        });
        if let Err(e) = opened {
            let _ = events.try_send(OmnibarEvent::Failed(e.to_string()));
            cx.quit();
        }
    });
    let _ = exit_events.try_send(OmnibarEvent::Exited);
}

/// Window options for the 2D operations radar window.
pub fn ops_window_options(options: &OpsOptions) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(120.0), px(80.0)),
            size: size(px(options.width.max(320.0)), px(options.height.max(240.0))),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("Relie Ops".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        focus: options.start_visible,
        show: options.start_visible,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Opaque,
        window_decorations: Some(WindowDecorations::Server),
        ..Default::default()
    }
}

/// Runs the 2D operations radar's GPUI loop on the current thread until `OpsCommand::Quit`.
pub fn run_ops(options: OpsOptions, commands: Receiver<OpsCommand>, events: Sender<OpsEvent>) {
    let exit_events = events.clone();
    Application::new().run(move |cx: &mut App| {
        let ev = events.clone();
        let visible = options.start_visible;
        let opened = cx.open_window(ops_window_options(&options), move |window, cx| {
            cx.new(|cx| OpsView::new(window, cx, commands, ev, visible, true, None))
        });
        if let Err(e) = opened {
            let _ = events.try_send(OpsEvent::Failed(e.to_string()));
            cx.quit();
        }
    });
    let _ = exit_events.try_send(OpsEvent::Exited);
}

/// Runs the island, omnibar, 2D ops radar, and Brain Console in a single shared GPUI
/// [`Application`] loop.
#[allow(clippy::too_many_arguments)]
pub fn run_shared(
    island: IslandOptions,
    island_commands: Receiver<IslandCommand>,
    island_events: Sender<IslandEvent>,
    omnibar: OmnibarOptions,
    omnibar_commands: Receiver<OmnibarCommand>,
    omnibar_events: Sender<OmnibarEvent>,
    ops: OpsOptions,
    ops_commands: Receiver<OpsCommand>,
    ops_events: Sender<OpsEvent>,
    console: ConsoleOptions,
    console_commands: Receiver<ConsoleCommand>,
    console_events: Sender<ConsoleEvent>,
) {
    let island_exit = island_events.clone();
    let omnibar_exit = omnibar_events.clone();
    let ops_exit = ops_events.clone();
    let console_exit = console_events.clone();
    Application::new().run(move |cx: &mut App| {
        let ev = island_events.clone();
        let visible = island.start_visible;
        let opened_island = cx.open_window(window_options(), move |window, cx| {
            cx.new(|cx| IslandView::new(window, cx, island_commands, ev, visible))
        });
        if let Err(e) = opened_island {
            let _ = island_events.try_send(IslandEvent::Failed(e.to_string()));
            cx.quit();
            return;
        }

        let omni_ev = omnibar_events.clone();
        let omni_visible = omnibar.start_visible;
        let default_project = omnibar.default_project;
        let opened_omni = cx.open_window(omnibar_window_options(), move |window, cx| {
            cx.new(|cx| {
                OmnibarView::new(window, cx, omnibar_commands, omni_ev, default_project.as_deref(), omni_visible, false)
            })
        });
        if let Err(e) = opened_omni {
            let _ = omnibar_events.try_send(OmnibarEvent::Failed(e.to_string()));
        }

        // The Brain Console lives inside the Ops radar window as a modal layer, not a window
        // of its own.
        let ops_ev = ops_events.clone();
        let ops_visible = ops.start_visible || console.start_visible;
        let console_ev = console_events.clone();
        let console_visible = console.start_visible;
        let initial_target = console.initial_target.clone();
        let opened_ops = cx.open_window(ops_window_options(&ops), move |window, cx| {
            let console_view = cx.new(|cx| {
                ConsoleView::new(window, cx, console_commands, console_ev, initial_target, console_visible)
            });
            cx.new(|cx| OpsView::new(window, cx, ops_commands, ops_ev, ops_visible, false, Some(console_view)))
        });
        if let Err(e) = opened_ops {
            let _ = ops_events.try_send(OpsEvent::Failed(e.to_string()));
            let _ = console_events.try_send(ConsoleEvent::Failed(e.to_string()));
        }
    });
    let _ = island_exit.try_send(IslandEvent::Exited);
    let _ = omnibar_exit.try_send(OmnibarEvent::Exited);
    let _ = ops_exit.try_send(OpsEvent::Exited);
    let _ = console_exit.try_send(ConsoleEvent::Exited);
}

#[cfg(test)]
mod tests {
    use super::*;
    use IslandCommand as C;

    fn approval(id: &str) -> PendingApproval {
        PendingApproval { id: id.into(), summary: Some(format!("approve {id}")), ..Default::default() }
    }

    fn guide(level: u32) -> ActiveGuide {
        ActiveGuide { caption: "Click Save".into(), step: 1, total: 3, level, ..Default::default() }
    }

    #[test]
    fn collapsed_by_default() {
        let m = IslandModel::new(true);
        assert!(!m.expanded());
        assert_eq!(m.desired_size(), (win32::COLLAPSED_W, win32::COLLAPSED_H));
        assert_eq!(m.face_mode(Instant::now()), FaceMode::Idle);
    }

    #[test]
    fn face_mode_precedence_matches_web_island() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::SetGuide(Some(guide(5))), now);
        assert_eq!(m.face_mode(now), FaceMode::Alert, "any guide → alert, even when its card is hidden");
        m.apply(C::SetApprovals(vec![approval("a")]), now);
        assert_eq!(m.face_mode(now), FaceMode::Worried);
        m.apply(C::SetPhase(VoicePhase::Thinking), now);
        assert_eq!(m.face_mode(now), FaceMode::Thinking);
        m.apply(C::SetSpeaking(true), now);
        assert_eq!(m.face_mode(now), FaceMode::Speaking);
        m.apply(C::SetPhase(VoicePhase::Listening), now);
        assert_eq!(m.face_mode(now), FaceMode::Listening);
    }

    #[test]
    fn tts_end_leaves_server_speaking_phase() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::SetPhase(VoicePhase::Speaking), now);
        m.apply(C::SetSpeaking(true), now);
        assert_eq!(m.face_mode(now), FaceMode::Speaking);
        m.apply(C::SetSpeaking(false), now);
        assert_eq!(m.phase, VoicePhase::Idle);
        assert_eq!(m.face_mode(now), FaceMode::Idle, "the face must stop animating when playback ends");
    }

    #[test]
    fn stale_voice_phases_expire_to_idle() {
        let t0 = Instant::now();
        // Server says `speaking` but TTS never plays (TTS off / already finished): idle after the grace.
        let mut m = IslandModel::new(true);
        m.apply(C::SetPhase(VoicePhase::Speaking), t0);
        assert!(!m.expire_stale_voice(t0 + SPEAKING_GRACE - Duration::from_millis(1)));
        assert!(m.expire_stale_voice(t0 + SPEAKING_GRACE + Duration::from_millis(1)));
        assert_eq!(m.face_mode(t0 + SPEAKING_GRACE * 2), FaceMode::Idle);

        // Playing TTS keeps the speaking phase well past the grace.
        let mut m = IslandModel::new(true);
        m.apply(C::SetPhase(VoicePhase::Speaking), t0);
        m.apply(C::SetSpeaking(true), t0);
        assert!(!m.expire_stale_voice(t0 + SPEAKING_GRACE * 5));
        assert_eq!(m.phase, VoicePhase::Speaking);
        // …but not forever.
        assert!(m.expire_stale_voice(t0 + SPEAKING_MAX + Duration::from_secs(1)));
        assert!(!m.speaking);
        assert_eq!(m.phase, VoicePhase::Idle);

        // Thinking with no answer ever arriving.
        let mut m = IslandModel::new(true);
        m.apply(C::SetPhase(VoicePhase::Thinking), t0);
        assert!(!m.expire_stale_voice(t0 + THINKING_MAX - Duration::from_secs(1)));
        assert!(m.expire_stale_voice(t0 + THINKING_MAX + Duration::from_secs(1)));

        // Listening stays while mic levels keep arriving; a lost key-up expires it.
        let mut m = IslandModel::new(true);
        m.apply(C::SetPhase(VoicePhase::Listening), t0);
        m.apply(C::SetLevel(0.3), t0 + LISTENING_MAX);
        assert!(!m.expire_stale_voice(t0 + LISTENING_MAX + Duration::from_secs(1)));
        assert!(m.expire_stale_voice(t0 + LISTENING_MAX * 2 + Duration::from_secs(1)));
        assert_eq!(m.level, 0.0);

        // Idle never "expires".
        let mut m = IslandModel::new(true);
        assert!(!m.expire_stale_voice(t0 + Duration::from_secs(3600)));
    }

    #[test]
    fn flash_overrides_calm_states_then_expires() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::SetApprovals(vec![approval("a")]), now);
        m.apply(C::Flash(FaceMode::Happy), now);
        assert_eq!(m.face_mode(now), FaceMode::Happy);
        assert_eq!(m.face_mode(now + FLASH + Duration::from_millis(1)), FaceMode::Worried);
        m.apply(C::SetPhase(VoicePhase::Listening), now);
        assert_eq!(m.face_mode(now), FaceMode::Listening, "voice states beat flashes");
    }

    #[test]
    fn cards_expand_and_grow_the_window() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::SetGuide(Some(guide(3))), now);
        assert!(!m.expanded(), "learned guide step: face only");
        m.apply(C::SetApprovals(vec![approval("a"), approval("b")]), now);
        let (w, h1) = m.desired_size();
        assert_eq!(w, win32::EXPANDED_W);
        m.apply(C::SetGuide(Some(guide(0))), now);
        let (_, h2) = m.desired_size();
        assert!(h2 > h1);
        m.apply(C::OpenPointAsk { context: None }, now);
        m.apply(C::AppendAnswer("long answer ".repeat(80)), now);
        assert_eq!(m.desired_size().1, MAX_EXPANDED_H, "capped like the web island");
    }

    #[test]
    fn measured_height_wins_over_estimates() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        assert_eq!(m.desired_size_for(Some(300.0)), (win32::COLLAPSED_W, win32::COLLAPSED_H), "collapsed ignores it");
        m.apply(C::SetApprovals(vec![approval("a")]), now);
        assert_eq!(m.desired_size_for(Some(120.4)), (win32::EXPANDED_W, 201.0));
        assert_eq!(m.desired_size_for(Some(0.0)), m.desired_size(), "unmeasured falls back to estimates");
        assert_eq!(m.desired_size_for(Some(9999.0)).1, MAX_EXPANDED_H);
    }

    #[test]
    fn answering_approvals_pops_the_queue() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::SetApprovals(vec![approval("a"), approval("b")]), now);
        m.remove_approval("a");
        assert_eq!(m.approvals.first().map(|a| a.id.as_str()), Some("b"));
        m.remove_approval("b");
        assert!(!m.expanded());
    }

    #[test]
    fn point_ask_lifecycle() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        assert_eq!(m.apply(C::OpenPointAsk { context: Some("Chrome".into()) }, now), Effect::Focus(true));
        assert_eq!(m.phase, VoicePhase::PointAsk);
        assert_eq!(m.face_mode(now), FaceMode::Listening);
        m.apply(C::SetPointAskQuestion("what is this?".into()), now);
        m.point_ask.as_mut().unwrap().busy = true;
        assert_eq!(m.face_mode(now), FaceMode::Thinking, "waiting on the answer");
        m.apply(C::AppendAnswer("A ".into()), now);
        m.apply(C::AppendAnswer("button.".into()), now);
        m.apply(C::FinishAnswer, now);
        let p = m.point_ask.as_ref().unwrap();
        assert_eq!((p.answer.as_str(), p.busy, p.context.as_deref()), ("A button.", false, Some("Chrome")));
        assert_eq!(m.apply(C::ClosePointAsk, now), Effect::Focus(false));
        assert_eq!(m.phase, VoicePhase::Idle);
        assert_eq!(m.apply(C::ClosePointAsk, now), Effect::None, "closing twice is a no-op");
    }

    #[test]
    fn point_ask_while_hidden_shows_the_island() {
        let now = Instant::now();
        let mut m = IslandModel::new(false);
        assert_eq!(m.apply(C::OpenPointAsk { context: None }, now), Effect::Show);
        assert!(m.visible);
    }

    #[test]
    fn toggle_show_hide() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::OpenPointAsk { context: None }, now);
        assert_eq!(m.apply(C::Toggle, now), Effect::Hide);
        assert!(!m.visible && m.point_ask.is_none(), "hiding drops the Point & Ask card");
        assert_eq!(m.apply(C::Toggle, now), Effect::Show);
        assert_eq!(m.apply(C::Quit, now), Effect::Quit);
    }

    #[test]
    fn level_is_sanitized_and_reset_on_idle() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::SetLevel(f32::NAN), now);
        assert_eq!(m.level, 0.0);
        m.apply(C::SetLevel(3.0), now);
        assert_eq!(m.level, 1.0);
        m.apply(C::SetPhase(VoicePhase::Idle), now);
        assert_eq!(m.level, 0.0);
    }

    #[test]
    fn dnd_and_phase_wire_names() {
        let now = Instant::now();
        let mut m = IslandModel::new(true);
        m.apply(C::SetDnd { on: true, missed: 3 }, now);
        assert!(m.dnd && m.missed == 3);
        assert_eq!(serde_json::from_str::<VoicePhase>("\"point_ask\"").unwrap(), VoicePhase::PointAsk);
    }

    #[test]
    fn window_options_are_frameless_transparent_popup() {
        let o = window_options();
        assert!(!o.focus && !o.show && !o.is_resizable);
        assert!(o.titlebar.is_some_and(|t| !t.appears_transparent), "no GPUI resize-border insets");
        assert_eq!(o.kind, WindowKind::PopUp);
        assert_eq!(o.window_background, WindowBackgroundAppearance::Transparent);
    }

    #[test]
    fn ops_window_options_use_standard_normal_window() {
        let o = ops_window_options(&OpsOptions::default());
        assert_eq!(o.kind, WindowKind::Normal);
        assert!(o.is_minimizable && o.is_resizable && o.is_movable);
        assert!(
            o.titlebar.is_some_and(|t| !t.appears_transparent),
            "keep OS titlebar with minimize/maximize/close controls"
        );
    }
}
