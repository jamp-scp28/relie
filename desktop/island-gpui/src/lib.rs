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
pub mod face;
pub mod omnibar_model;
pub mod omnibar_view;
pub mod win32;

pub use cards::{ActiveGuide, PendingApproval, PointAsk};
pub use face::FaceMode;

use async_channel::{Receiver, Sender};
use cards::KeyAction;
use face::{FaceAnim, FaceRaster};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, rgba, size, App, Application, Bounds, ClipboardItem, Context, Entity,
    FocusHandle, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Task, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind,
    WindowOptions,
};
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
/// Animated faces (speaking, thinking, easing) redraw at ~30 fps instead of every vsync: each frame is a
/// full SVG re-raster, so vsync-rate frames cost ~45% of a core.
pub const ANIM_FRAME: Duration = Duration::from_millis(33);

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

        // Wakes the view for idle blinks, the Point & Ask caret and flash expiry without per-frame rendering.
        // Re-renders only when something visible changed: most 100 ms float ticks leave the snapped pose where
        // it was, and each skipped render saves a full GPUI frame and DirectX present.
        let ticker = cx.spawn_in(window, async move |this, cx| loop {
            let wait = this
                .update_in(cx, |view, _w, cx| {
                    let now = Instant::now();
                    let mut dirty = view.model.expire_stale_voice(now);
                    if view.model.point_ask.is_some() {
                        view.caret_on = !view.caret_on;
                        dirty = true;
                    }
                    let mode = view.model.face_mode(now);
                    if dirty || face::face_changed(&view.face, mode, view.model.level, &view.face_raster, now) {
                        cx.notify();
                    }
                    view.next_tick(now)
                })
                .ok();
            let Some(wait) = wait else { break };
            cx.background_executor().timer(wait).await;
        });

        Self {
            model: IslandModel::new(visible),
            events,
            hwnd,
            face: FaceAnim::new(Instant::now()),
            face_raster: FaceRaster::default(),
            focus: cx.focus_handle(),
            caret_on: true,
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
        if self.model.point_ask.is_some() {
            return Duration::from_millis(530);
        }
        let mut wake = self.face.next_wake(now);
        if let Some((_, until)) = self.model.flash {
            if until > now {
                wake = wake.min(until);
            }
        }
        wake.saturating_duration_since(now).max(Duration::from_millis(50))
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
        if let KeyAction::Submit(question) = p.handle_key("enter", None, false, false) {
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
            p.handle_key(&ks.key, ks.key_char.as_deref(), ks.modifiers.control, ks.modifiers.alt)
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
                        }
                    }
                }
            }
            Some(KeyAction::Copy) => {
                if let Some(p) = &self.model.point_ask {
                    if !p.question.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(p.question.clone()));
                    }
                }
            }
            Some(KeyAction::Edited) => self.caret_on = true,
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
        if self.frame_pending {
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

        div()
            .id("island-root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(Self::on_key_up))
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

/// Window options for the pill: transparent popup (tool window), created hidden and unfocused;
/// [`win32::apply_overlay_styles`] then strips the frame and shows it.
///
/// `titlebar` is deliberately `Some` with `appears_transparent: false`: with no titlebar GPUI insets the
/// client area by an invisible resize border (~9px left/right/bottom) that would block clicks around the
/// pill. Once the style is `WS_POPUP` the default non-client calculation leaves no frame at all.
pub fn window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(win32::COLLAPSED_W), px(win32::COLLAPSED_H)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("Relie Island".into()),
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

/// Host → GPUI Omnibar window.
#[derive(Debug, Clone)]
pub enum OmnibarHostCommand {
    Show { prefill: Option<String> },
    Hide,
    Toggle,
    Quit,
    View(omnibar_view::OmnibarCommand),
}

/// GPUI Omnibar window → host.
#[derive(Debug, Clone)]
pub enum OmnibarHostEvent {
    Ready { hwnd: isize },
    Failed(String),
    Opened,
    Closed,
    Exited,
    View(omnibar_view::OmnibarEvent),
}

/// Handle to a running GPUI Omnibar window.
pub struct OmnibarHandle {
    commands: Sender<OmnibarHostCommand>,
    pub events: Receiver<OmnibarHostEvent>,
    thread: Option<JoinHandle<()>>,
}

impl OmnibarHandle {
    pub fn send(&self, cmd: OmnibarHostCommand) -> bool {
        self.commands.try_send(cmd).is_ok()
    }

    pub fn sender(&self) -> Sender<OmnibarHostCommand> {
        self.commands.clone()
    }

    pub fn shutdown(mut self) {
        let _ = self.commands.try_send(OmnibarHostCommand::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct OmnibarWindow {
    view: Entity<omnibar_view::OmnibarView>,
    view_cmd_tx: Sender<omnibar_view::OmnibarCommand>,
    events: Sender<OmnibarHostEvent>,
    hwnd: Option<win32::Hwnd>,
    visible: bool,
    last_height: f32,
    _tasks: Vec<Task<()>>,
}

impl OmnibarWindow {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        commands: Receiver<OmnibarHostCommand>,
        events: Sender<OmnibarHostEvent>,
    ) -> Self {
        let hwnd = win32::hwnd_of(window);
        let (view_cmd_tx, view_cmd_rx) = async_channel::unbounded();
        let (view_ev_tx, view_ev_rx) = async_channel::unbounded();
        let view = cx.new(|cx| omnibar_view::OmnibarView::new(window, cx, view_cmd_rx, view_ev_tx, None));
        let initial_h = view.read(cx).model.desired_height();

        if let Some(h) = hwnd {
            let ready_events = events.clone();
            cx.spawn_in(window, async move |_, _| {
                win32::apply_overlay_styles(h);
                win32::place_bottom_center(h, win32::OMNIBAR_W, initial_h);
                let _ = ready_events.try_send(OmnibarHostEvent::Ready { hwnd: h.as_isize() });
            })
            .detach();
        }

        let cmd_loop = cx.spawn_in(window, async move |this, cx| {
            while let Ok(cmd) = commands.recv().await {
                if this.update_in(cx, |win, window, cx| win.handle_command(cmd, window, cx)).is_err() {
                    break;
                }
            }
        });

        let events_out = events.clone();
        let ev_loop = cx.spawn_in(window, async move |this, cx| {
            while let Ok(ev) = view_ev_rx.recv().await {
                if matches!(ev, omnibar_view::OmnibarEvent::Close) {
                    let _ = this.update_in(cx, |win, _, cx| win.hide(cx));
                } else {
                    let _ = events_out.try_send(OmnibarHostEvent::View(ev));
                }
            }
        });

        Self {
            view,
            view_cmd_tx,
            events,
            hwnd,
            visible: false,
            last_height: initial_h,
            _tasks: vec![cmd_loop, ev_loop],
        }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_visible = self.visible;
        self.visible = true;
        let _ = self.view_cmd_tx.try_send(omnibar_view::OmnibarCommand::Focus);
        window.refresh();
        if let Some(h) = self.hwnd {
            cx.foreground_executor()
                .spawn(async move {
                    win32::set_activatable(h, true);
                    win32::set_visible(h, true);
                    win32::reassert_topmost(h);
                })
                .detach();
        }
        if !was_visible {
            let _ = self.events.try_send(OmnibarHostEvent::Opened);
        }
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        self.visible = false;
        if let Some(h) = self.hwnd {
            cx.foreground_executor()
                .spawn(async move {
                    win32::set_activatable(h, false);
                    win32::set_visible(h, false);
                })
                .detach();
        }
        let _ = self.events.try_send(OmnibarHostEvent::Closed);
    }

    fn handle_command(&mut self, cmd: OmnibarHostCommand, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            OmnibarHostCommand::Show { prefill } => {
                if let Some(text) = prefill {
                    let _ = self.view_cmd_tx.try_send(omnibar_view::OmnibarCommand::AddText(text));
                }
                self.show(window, cx);
            }
            OmnibarHostCommand::Hide => self.hide(cx),
            OmnibarHostCommand::Toggle => {
                if self.visible {
                    self.hide(cx);
                } else {
                    self.show(window, cx);
                }
            }
            OmnibarHostCommand::Quit => cx.quit(),
            OmnibarHostCommand::View(vcmd) => {
                let hide_after = matches!(vcmd, omnibar_view::OmnibarCommand::Submitted);
                let _ = self.view_cmd_tx.try_send(vcmd);
                if hide_after {
                    self.hide(cx);
                }
            }
        }
    }
}

impl Render for OmnibarWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let h = self.view.read(cx).model.desired_height();
        if (h - self.last_height).abs() > 0.5 {
            self.last_height = h;
            if let Some(hwnd) = self.hwnd {
                cx.foreground_executor()
                    .spawn(async move {
                        win32::resize_omnibar_anchored(hwnd, win32::OMNIBAR_W, h);
                    })
                    .detach();
            }
        }
        div().size_full().child(self.view.clone())
    }
}

/// Starts the GPUI Omnibar on its own thread (hidden until `OmnibarHostCommand::Show` / `Toggle`).
pub fn spawn_omnibar() -> std::io::Result<OmnibarHandle> {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let thread = std::thread::Builder::new()
        .name("relie-omnibar".into())
        .spawn(move || run_omnibar(cmd_rx, ev_tx))?;
    Ok(OmnibarHandle { commands: cmd_tx, events: ev_rx, thread: Some(thread) })
}

fn omnibar_window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(win32::OMNIBAR_W), px(92.0)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("Relie Omnibar".into()),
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

fn run_omnibar(commands: Receiver<OmnibarHostCommand>, events: Sender<OmnibarHostEvent>) {
    let exit_events = events.clone();
    Application::new().run(move |cx: &mut App| {
        let ev = events.clone();
        let opened = cx.open_window(omnibar_window_options(), move |window, cx| {
            cx.new(|cx| OmnibarWindow::new(window, cx, commands, ev))
        });
        if let Err(e) = opened {
            let _ = events.try_send(OmnibarHostEvent::Failed(e.to_string()));
            cx.quit();
        }
    });
    let _ = exit_events.try_send(OmnibarHostEvent::Exited);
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
}
