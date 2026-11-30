//! Native GPUI 2D operations radar view (`OpsView`), ported from `ui/components/canvas/OpsRadar2D.tsx`.
//!
//! Renders the full [`ops_ground`] background (ocean/land raster, coastlines, circuit sparkles,
//! 3-step tactical grid, radial fade, and 20s expanding center pulse wave), sector scopes (dashed
//! working ring, range rings, crosshair with open center and cardinal/diagonal notches, rotating
//! radar sweep), goal markers with halos, ripples, and spinning hexagonal beam emitters, `>_`
//! session markers with curved dotted links, and the intake pad + sector/hub HUD overlays.

use crate::ops_ground::{self, paint_ground, paint_wave, wave_radius, Ground, GroundView};
use crate::ops_model::{
    status_color, status_of, triage_goal, zone_tint, CosmicBody, DockSector, OpsCommand, OpsEvent,
    OpsModel, PlacedSession, SectorFilter, Status, Zone, DONE_GREEN, FOCUS_CARD_RING_CLEARANCE,
    NEED_AMBER, OPEN_SLATE, RUN_BLUE, SCOPE_R_IDLE, SCOPE_R_NOW, SCOPE_R_RUN, WAVE_DONE, WAVE_RUN,
};
use crate::ops_panel::{
    render_ops_focus_card, why_line_for_body, OpsFocusAction, OpsFocusApproval, OpsFocusCardProps,
    OpsFocusFilter, OpsFocusGoal, OpsFocusProposal, OPS_FOCUS_CARD_ANCHOR_Y,
    OPS_FOCUS_CARD_EST_HEIGHT, OPS_FOCUS_CARD_MAX_WIDTH, OPS_FOCUS_CARD_MIN_WIDTH,
    OPS_FOCUS_CARD_WIDTH, OPS_QUICK_CHAT_MIN_HEIGHT, OPS_QUICK_CHAT_WIDTH,
};
use crate::text_input::{TextBuffer, TextKeyAction, TextKeyConfig};
use crate::console::ConsoleTarget;
use crate::console::ConsoleView;
use crate::win32;
use async_channel::{Receiver, Sender};
use gpui::{
    canvas, div, fill, point, prelude::*, px, quad, rgb, size, transparent_black, AnyElement,
    BorderStyle, Bounds, ClickEvent, Context, Corners, CursorStyle, Edges, Entity, FocusHandle,
    FontWeight, HitboxBehavior, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathBuilder, Pixels, Point, RenderImage, Rgba, ScrollWheelEvent, SharedString,
    Subscription, Task, Window,
};
use std::f32::consts::{PI, SQRT_2};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SWEEP_R: f32 = SCOPE_R_IDLE as f32 + 0.04;
const BEAM_BASE: f32 = 0.075;
const OPS_FRAME: Duration = Duration::from_millis(16);
const PANEL_MARGIN_PX: f32 = 16.0;

#[inline]
fn rgba_u32(hex: u32, a: f32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a: a.clamp(0.0, 1.0),
    }
}

#[inline]
fn world_to_screen(
    wx: f32,
    wy: f32,
    view: &GroundView,
    origin: Point<Pixels>,
    ppu: f32,
) -> Point<Pixels> {
    point(
        px(f32::from(origin.x) + (wx - view.x0) * ppu),
        px(f32::from(origin.y) + (wy - view.y0) * ppu),
    )
}

/// Lightens `0xRRGGBB` toward white (`k > 1.0` matches `lighten(hex, k)` in `OpsRadar2D.tsx`).
#[inline]
pub fn lighten_rgb(hex: u32, k: f32) -> u32 {
    let t = ((k - 1.0) * 0.5).clamp(0.0, 1.0);
    let ch = |shift: u32| -> u32 {
        let v = ((hex >> shift) & 0xFF) as f32;
        (v + (255.0 - v) * t).round().clamp(0.0, 255.0) as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

#[cfg(test)]
#[inline]
fn append_circle(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32) {
    if r <= 0.0 {
        return;
    }
    let right = point(px(cx + r), px(cy));
    let left = point(px(cx - r), px(cy));
    let radii = point(px(r), px(r));
    pb.move_to(right);
    pb.arc_to(radii, px(0.0), false, true, left);
    pb.arc_to(radii, px(0.0), false, true, right);
    pb.close();
}

#[inline]
fn append_arc(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) {
    if r <= 0.0 {
        return;
    }
    let p0 = point(px(cx + a0.cos() * r), px(cy + a0.sin() * r));
    let p1 = point(px(cx + a1.cos() * r), px(cy + a1.sin() * r));
    let large = (a1 - a0).abs() > PI;
    pb.move_to(p0);
    pb.arc_to(point(px(r), px(r)), px(0.0), large, true, p1);
}

#[inline]
fn append_wedge(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) {
    if r <= 0.0 {
        return;
    }
    let p0 = point(px(cx + a0.cos() * r), px(cy + a0.sin() * r));
    let p1 = point(px(cx + a1.cos() * r), px(cy + a1.sin() * r));
    pb.move_to(point(px(cx), px(cy)));
    pb.line_to(p0);
    pb.arc_to(point(px(r), px(r)), px(0.0), false, true, p1);
    pb.close();
}

/// Instanced SDF ring via GPUI `quad(...)` (zero Lyon tessellation, zero MSAA intermediate pass).
#[inline]
fn stroke_circle(window: &mut Window, cx: f32, cy: f32, r: f32, width_px: f32, color: Rgba) {
    if r <= 0.0 || color.a <= 0.002 {
        return;
    }
    let w = width_px.max(0.5);
    let outer_r = r + w * 0.5;
    let d = outer_r * 2.0;
    window.paint_quad(quad(
        Bounds::new(point(px(cx - outer_r), px(cy - outer_r)), size(px(d), px(d))),
        Corners::all(px(outer_r)),
        transparent_black(),
        Edges::all(px(w)),
        color,
        BorderStyle::default(),
    ));
}

/// Instanced SDF disk via GPUI `quad(...)` (zero Lyon tessellation, zero MSAA intermediate pass).
#[inline]
fn fill_circle(window: &mut Window, cx: f32, cy: f32, r: f32, color: Rgba) {
    if r <= 0.0 || color.a <= 0.002 {
        return;
    }
    let d = r * 2.0;
    window.paint_quad(quad(
        Bounds::new(point(px(cx - r), px(cy - r)), size(px(d), px(d))),
        Corners::all(px(r)),
        color,
        Edges::default(),
        transparent_black(),
        BorderStyle::default(),
    ));
}

/// Instanced axis-aligned square outline via GPUI `quad(...)`.
#[inline]
fn stroke_square(window: &mut Window, cx: f32, cy: f32, half: f32, width_px: f32, color: Rgba) {
    if half <= 0.0 || color.a <= 0.002 {
        return;
    }
    let w = width_px.max(0.5);
    let outer_half = half + w * 0.5;
    let d = outer_half * 2.0;
    window.paint_quad(quad(
        Bounds::new(point(px(cx - outer_half), px(cy - outer_half)), size(px(d), px(d))),
        Corners::default(),
        transparent_black(),
        Edges::all(px(w)),
        color,
        BorderStyle::default(),
    ));
}

/// Soft radial halo built from concentric translucent rings/disks.
fn paint_halo(window: &mut Window, cx: f32, cy: f32, r_px: f32, hex: u32, strength: f32) {
    if r_px <= 0.5 || strength <= 0.005 {
        return;
    }
    for (frac, alpha) in [(1.0_f32, 0.08), (0.68, 0.16), (0.38, 0.28)] {
        fill_circle(window, cx, cy, r_px * frac, rgba_u32(hex, strength * alpha));
    }
}

/// Expanding ring ripple driven by `elapsed` seconds.
fn paint_ripple(
    window: &mut Window,
    cx: f32,
    cy: f32,
    base_px: f32,
    max_scale: f32,
    period: f32,
    delay: f32,
    elapsed: f32,
    hex: u32,
) {
    let phase = ((elapsed + delay) / period).rem_euclid(1.0);
    let r = base_px * (1.06 + phase * (max_scale - 1.06));
    let alpha = (1.0 - phase).powf(1.4) * 0.72;
    let color = lighten_rgb(hex, 1.8);
    stroke_circle(window, cx, cy, r, (base_px * 0.12).max(1.0), rgba_u32(color, alpha));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsoleWindowSync {
    None,
    /// Bring the hosting Ops window up (restoring/foregrounding it).
    Raise,
    /// Console closed: hand keyboard focus back to the radar.
    FocusRadar,
}

fn console_window_sync(
    was_open: bool,
    last_show_seq: u64,
    is_open: bool,
    show_seq: u64,
) -> ConsoleWindowSync {
    if is_open && (!was_open || show_seq != last_show_seq) {
        ConsoleWindowSync::Raise
    } else if !is_open && was_open {
        ConsoleWindowSync::FocusRadar
    } else {
        ConsoleWindowSync::None
    }
}

pub struct OpsView {
    model: OpsModel,
    events: Sender<OpsEvent>,
    hwnd: Option<win32::Hwnd>,
    visible: bool,
    quit_app_on_close: bool,
    focus: FocusHandle,
    ground: Ground,
    land_image: Option<Arc<RenderImage>>,
    start_time: Instant,
    last_tick: Instant,
    /// Brain Console hosted as a modal layer over the radar (no separate window).
    console: Option<Entity<ConsoleView>>,
    console_was_open: bool,
    last_console_show_seq: u64,
    /// Channel used by `render_ops_focus_card` click callbacks to dispatch actions onto `OpsView`.
    panel_actions: Sender<OpsFocusAction>,
    full_prompt_id: Option<String>,
    rename: Option<(String, String, TextBuffer)>,
    _console_sub: Option<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl OpsView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        commands: Receiver<OpsCommand>,
        events: Sender<OpsEvent>,
        visible: bool,
        quit_app_on_close: bool,
        console: Option<Entity<ConsoleView>>,
    ) -> Self {
        let mut model = OpsModel::default();
        let bounds = window.bounds();
        let init_w = f32::from(bounds.size.width).max(320.0);
        let init_h = f32::from(bounds.size.height).max(240.0);
        model.apply(OpsCommand::Resize {
            width: init_w as f64,
            height: init_h as f64,
        });

        let ground = ops_ground::build_ground(model.ground_r() as f32);
        let land_image = ground.render_image();

        let hwnd = win32::hwnd_of(window);
        if let Some(h) = hwnd {
            let ready_events = events.clone();
            cx.spawn_in(window, async move |this, cx| {
                if visible {
                    win32::set_visible_normal(h, true);
                    let _ = this.update_in(cx, |_, window, _| window.refresh());
                }
                let _ = ready_events.try_send(OpsEvent::Ready { hwnd: h.as_isize() });
            })
            .detach();
        } else {
            let _ = events.try_send(OpsEvent::Ready { hwnd: 0 });
        }

        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            if quit_app_on_close {
                return true;
            }
            let _ = entity.update(cx, |view, cx| {
                view.set_visible(false, window, cx);
            });
            false
        });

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

        let ticker = cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(OPS_FRAME).await;
            let ok = this
                .update_in(cx, |view, _window, cx| {
                    let now = Instant::now();
                    let dt = (now - view.last_tick).as_secs_f64();
                    view.last_tick = now;
                    let gliding = view.model.tick_glide(dt);
                    let minimized = view.hwnd.is_some_and(win32::is_minimized);
                    // Skip radar repaints while hidden, minimized to taskbar, or covered by the Console.
                    if view.visible && !minimized && (!view.console_modal(cx) || gliding) {
                        cx.notify();
                    }
                })
                .is_ok();
            if !ok {
                break;
            }
        });

        // Opening (or re-opening from the omnibar/tray while already open) brings the Ops window
        // up and foregrounds it; closing the Console hands keyboard focus back to the radar.
        let console_sub = console.as_ref().map(|c| {
            cx.observe_in(c, window, |view: &mut Self, console, window, cx| {
                let (open, show_seq) = {
                    let c = console.read(cx);
                    (c.is_open(), c.show_seq())
                };
                let sync = console_window_sync(
                    view.console_was_open,
                    view.last_console_show_seq,
                    open,
                    show_seq,
                );
                view.console_was_open = open;
                view.last_console_show_seq = show_seq;
                match sync {
                    ConsoleWindowSync::None => return,
                    ConsoleWindowSync::Raise => {
                        if !view.visible {
                            view.set_visible(true, window, cx);
                        } else {
                            view.run_win32(cx, |h| win32::set_visible_normal(h, true));
                        }
                    }
                    ConsoleWindowSync::FocusRadar => {
                        view.focus.focus(window);
                    }
                }
                cx.notify();
            })
        });

        let (panel_tx, panel_rx) = async_channel::unbounded::<OpsFocusAction>();
        let panel_loop = cx.spawn_in(window, async move |this, cx| {
            while let Ok(action) = panel_rx.recv().await {
                if this
                    .update_in(cx, |view, _window, cx| view.handle_panel_action(action, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        let now = Instant::now();
        Self {
            model,
            events,
            hwnd,
            visible,
            quit_app_on_close,
            focus: cx.focus_handle(),
            ground,
            land_image,
            start_time: now,
            last_tick: now,
            console,
            console_was_open: false,
            last_console_show_seq: 0,
            panel_actions: panel_tx,
            full_prompt_id: None,
            rename: None,
            _console_sub: console_sub,
            _tasks: vec![command_loop, ticker, panel_loop],
        }
    }

    fn console_open(&self, cx: &gpui::App) -> bool {
        self.console.as_ref().is_some_and(|c| c.read(cx).is_open())
    }

    /// The full Console modal is up and covers the radar (the docked quick chat does not).
    fn console_modal(&self, cx: &gpui::App) -> bool {
        self.console
            .as_ref()
            .is_some_and(|c| c.read(cx).is_open() && !c.read(cx).is_compact())
    }

    /// Ops id (`sess-…` / `goal-<n>`) the docked quick chat is talking to, when it is open.
    fn quick_chat_target(&self, cx: &gpui::App) -> Option<String> {
        let console = self.console.as_ref()?.read(cx);
        if !console.is_compact() {
            return None;
        }
        quick_chat_ops_id(&console.model.target)
    }

    fn close_console(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.console {
            c.update(cx, |console, cx| console.hide(cx));
        }
    }

    fn emit_all(&self, evs: Vec<OpsEvent>) {
        for ev in evs {
            let _ = self.events.try_send(ev);
        }
    }

    fn emit(&self, ev: OpsEvent) {
        let _ = self.events.try_send(ev);
    }

    fn run_win32(&self, cx: &mut Context<Self>, f: impl FnOnce(win32::Hwnd) + 'static) {
        if let Some(h) = self.hwnd {
            cx.foreground_executor().spawn(async move { f(h) }).detach();
        }
    }

    fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = visible;
        self.run_win32(cx, move |h| win32::set_visible_normal(h, visible));
        if visible {
            window.refresh();
        }
        self.emit(OpsEvent::VisibilityChanged(visible));
        cx.notify();
    }

    fn handle_command(&mut self, cmd: OpsCommand, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            OpsCommand::Show => {
                self.set_visible(true, window, cx);
                return;
            }
            OpsCommand::Hide => {
                self.set_visible(false, window, cx);
                return;
            }
            OpsCommand::Toggle => {
                self.set_visible(!self.visible, window, cx);
                return;
            }
            OpsCommand::Quit => {
                if let Some(old) = self.land_image.take() {
                    let _ = window.drop_image(old);
                }
                window.remove_window();
                if self.quit_app_on_close {
                    cx.quit();
                }
                return;
            }
            other => {
                let evs = self.model.apply(other);
                self.sync_focus_ui();
                self.emit_all(evs);
                let needed_r = self.model.ground_r() as f32;
                if (needed_r - self.ground.radius).abs() > 0.5 && needed_r > self.ground.radius {
                    if let Some(old) = self.land_image.take() {
                        let _ = window.drop_image(old);
                    }
                    self.ground = ops_ground::build_ground(needed_r);
                    self.land_image = self.ground.render_image();
                }
                cx.notify();
            }
        }
    }

    fn ground_view(&self) -> GroundView {
        let (w, h) = self.model.viewport();
        let cam = self.model.cam();
        let vw = cam.span as f32;
        let vh = (cam.span * h / w.max(1.0)) as f32;
        GroundView {
            x0: cam.x as f32 - vw * 0.5,
            y0: cam.y as f32 - vh * 0.5,
            vw,
            vh,
            w: w as f32,
            h: h as f32,
        }
    }

    fn paint_scene(&self, window: &mut Window, bounds: Bounds<Pixels>, cx: &gpui::App) {
        let quick_chat_open = self.quick_chat_target(cx).is_some();
        let elapsed = self.start_time.elapsed().as_secs_f32();
        let view = self.ground_view();
        if view.w <= 1.0 || view.h <= 1.0 || view.vw <= 0.0 || view.vh <= 0.0 {
            return;
        }
        let ppu = view.w / view.vw;
        let origin = bounds.origin;

        // 1. Deep space backdrop + full ops_ground background (land, coast, sparkles, 3-step grid, radial fade).
        window.paint_quad(fill(bounds, rgb(0x02040A)));
        paint_ground(
            window,
            bounds,
            &self.ground,
            self.land_image.as_ref(),
            &view,
            self.model.any_running(),
        );

        // 2. 20s expanding center pulse wave (disabled while the drawer/console is open).
        if !self.console_modal(cx) {
            let r = wave_radius(elapsed, self.ground.radius);
            let strength = if self.model.any_running() { 1.0 } else { 0.45 };
            paint_wave(window, bounds, &view, r, self.ground.radius, strength);
        }

        // 3. Sector scopes (bezel ticks, dashed working ring, range rings, crosshair, rotating sweep).
        let focus_sector = self.model.focus_sector();
        let hover_sector = self.model.hover_sector();
        for z in self.model.zones() {
            let dim = self.model.is_dim(&z.name);
            let focused = focus_sector.is_some_and(|f| f.eq_ignore_ascii_case(&z.name));
            let hovered = hover_sector.is_some_and(|h| h.eq_ignore_ascii_case(&z.name));
            self.paint_zone_floor(window, origin, &view, ppu, z, dim, focused, hovered, elapsed);
        }

        // 4. Focus hub orbit ring (when a sector is focused and has sessions).
        if let Some((hx, hz, hr)) = self.model.focus_hub_ring() {
            let c = world_to_screen(hx as f32, hz as f32, &view, origin, ppu);
            stroke_circle(
                window,
                f32::from(c.x),
                f32::from(c.y),
                hr as f32 * ppu,
                1.0,
                rgba_u32(RUN_BLUE, 0.22),
            );
        }

        // 5. Intake pad.
        self.paint_intake_pad(window, origin, &view, ppu, elapsed);

        // 6. Goal markers (halo, ripples, core/ring, spinning beam emitter, lock frame, 3 o'clock selection).
        let positions = self.model.body_positions();
        let hover_body = self.model.hover_body_id();
        let selected_body = self.model.selected_body_id();
        let sector_focused = focus_sector.is_some();
        let active_filter = self.model.sector_filter();
        let mut connector_target: Option<(f32, f32, f32, u32)> = None;
        for z in self.model.zones() {
            let dim = self.model.is_dim(&z.name);
            for b in &z.bodies {
                let Some(&[bx, _, bz]) = positions.get(&b.id) else {
                    continue;
                };
                let filtered_out = !dim && sector_focused && !active_filter.matches(b);
                let node_dim = dim || filtered_out;
                let hovered = hover_body.is_some_and(|id| id == b.id);
                let selected = !node_dim && selected_body.is_some_and(|id| id == b.id);
                self.paint_goal_marker(
                    window,
                    origin,
                    &view,
                    ppu,
                    b,
                    bx as f32,
                    bz as f32,
                    hovered,
                    selected,
                    node_dim,
                    sector_focused,
                    elapsed,
                );
                if selected && sector_focused {
                    let status = status_of(b);
                    let s = goal_base_radius(status);
                    let running_sessions = b.moons.iter().filter(|m| m.running).count();
                    let reticle_r =
                        s * 1.65 * goal_running_size_boost(running_sessions) * 2.45 * ppu;
                    let center = world_to_screen(bx as f32, bz as f32, &view, origin, ppu);
                    let accent = if !b.proposals.is_empty() || !b.approval_requests.is_empty() {
                        NEED_AMBER
                    } else {
                        status_color(status, b.wave)
                    };
                    connector_target = Some((
                        f32::from(center.x),
                        f32::from(center.y),
                        reticle_r,
                        accent,
                    ));
                }
            }
        }

        // 7. Tactical connector from the 3-o'clock selected circle to the focus card anchor.
        if let Some((cx, cy, reticle_r, accent)) = connector_target {
            let (card_x, card_y) =
                focus_card_origin(&self.model, quick_chat_open).unwrap_or((0.0, 0.0));
            let card_left_x = f32::from(origin.x) + card_x;
            let card_anchor_y = f32::from(origin.y) + card_y + OPS_FOCUS_CARD_ANCHOR_Y;
            if let Some(pts) =
                tactical_connector_points(cx, cy, reticle_r, card_left_x, card_anchor_y)
            {
                let line_col = rgba_u32(lighten_rgb(accent, 1.5), 0.65);
                let mut pb = PathBuilder::stroke(px(1.25));
                pb.move_to(pts[0]);
                pb.line_to(pts[1]);
                pb.line_to(pts[2]);
                pb.line_to(pts[3]);
                if let Ok(path) = pb.build() {
                    window.paint_path(path, line_col);
                }
                fill_circle(window, f32::from(pts[0].x), f32::from(pts[0].y), 2.5, line_col);
                fill_circle(window, f32::from(pts[3].x), f32::from(pts[3].y), 2.5, line_col);
            }
        }

        // 8. Focused session `>_` markers + curved dotted links.
        let hover_moon = self.model.hover_moon_id();
        for s in self.model.focused_sessions() {
            let held = hover_moon.is_some_and(|id| id == s.moon.id);
            self.paint_session_node(window, origin, &view, ppu, s, held, elapsed);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_zone_floor(
        &self,
        window: &mut Window,
        origin: Point<Pixels>,
        view: &GroundView,
        ppu: f32,
        zone: &Zone,
        dim: bool,
        focused: bool,
        hovered: bool,
        elapsed: f32,
    ) {
        let center = world_to_screen(zone.cx as f32, zone.cz as f32, view, origin, ppu);
        let cx = f32::from(center.x);
        let cy = f32::from(center.y);
        let r_idle = SCOPE_R_IDLE as f32;
        let r_run = SCOPE_R_RUN as f32;
        let r_now = SCOPE_R_NOW as f32;
        let tint = zone_tint(zone);
        let quiet = zone.bodies.is_empty();
        let k = if dim { 0.16_f32 } else { 1.0_f32 };
        let ring_hex = lighten_rgb(
            if focused { 0xBAE6FD } else { 0x7DD3FC },
            if focused { 1.5 } else { 1.1 },
        );
        let op = |lo: f32, hi: f32| -> f32 {
            (if focused {
                hi
            } else if hovered {
                (lo + hi) * 0.5
            } else {
                lo
            }) * k
        };

        // Soft sector floor disk.
        let floor_op = if focused {
            0.075
        } else if hovered {
            0.055
        } else if quiet {
            0.012
        } else {
            0.025
        } * k;
        fill_circle(window, cx, cy, (r_idle + 0.35) * ppu, rgba_u32(tint, floor_op));

        if focused || hovered {
            let halo_s = (if focused { 0.42 } else { 0.26 }) * k;
            paint_halo(window, cx, cy, (r_idle + 0.45) * ppu, tint, halo_s);
        }

        // Lit rim inside the scope disk.
        fill_circle(
            window,
            cx,
            cy,
            r_idle * ppu,
            rgba_u32(0x38BDF8, (if focused { 0.08 } else { 0.04 }) * k),
        );

        // Range rings.
        let range_c = rgba_u32(ring_hex, op(0.07, 0.15));
        for rr in [0.16_f32, (r_now + r_run) * 0.5, (r_run + r_idle) * 0.5] {
            stroke_circle(window, cx, cy, rr * ppu, 1.0, range_c);
        }

        // Crosshair with open center (instanced axis-aligned quads) + cardinal/diagonal notches.
        let cross_c = rgba_u32(ring_hex, op(0.13, 0.28));
        let mut notch_pb = PathBuilder::stroke(px(1.0));
        let seg = |pb: &mut PathBuilder, a: f32, r0: f32, r1: f32| {
            let (ca, sa) = (a.cos(), a.sin());
            pb.move_to(point(px(cx + ca * r0 * ppu), px(cy + sa * r0 * ppu)));
            pb.line_to(point(px(cx + ca * r1 * ppu), px(cy + sa * r1 * ppu)));
        };
        for (r0, r1) in [(0.07, r_now - 0.07), (r_now + 0.05, r_idle)] {
            let len = (r1 - r0) * ppu;
            for sign in [-1.0_f32, 1.0_f32] {
                let x = if sign > 0.0 { cx + r0 * ppu } else { cx - r1 * ppu };
                window.paint_quad(fill(
                    Bounds::new(point(px(x), px(cy - 0.5)), size(px(len), px(1.0))),
                    cross_c,
                ));
                let y = if sign > 0.0 { cy + r0 * ppu } else { cy - r1 * ppu };
                window.paint_quad(fill(
                    Bounds::new(point(px(cx - 0.5), px(y)), size(px(1.0), px(len))),
                    cross_c,
                ));
            }
        }
        for q in 0..4 {
            let a = (q as f32) * (PI * 0.5);
            seg(&mut notch_pb, a, r_now - 0.055, r_now + 0.035);
            let d = a + PI * 0.25;
            seg(&mut notch_pb, d, r_run - 0.045, r_run + 0.045);
            seg(&mut notch_pb, d, r_idle - 0.06, r_idle);
        }
        if let Ok(path) = notch_pb.build() {
            window.paint_path(path, rgba_u32(ring_hex, op(0.3, 0.6)));
        }

        // Main rings (`SCOPE_R_IDLE` and `SCOPE_R_NOW`).
        let main_c = rgba_u32(ring_hex, op(0.34, 0.62));
        stroke_circle(window, cx, cy, r_idle * ppu, 1.0, main_c);
        stroke_circle(window, cx, cy, r_now * ppu, 1.0, main_c);

        // Dashed working ring (`SCOPE_R_RUN`, 72 arc dashes).
        let dash_c = rgba_u32(ring_hex, op(0.3, 0.55));
        let mut dash_pb = PathBuilder::stroke(px(1.0));
        let dash_n = 72;
        let dash_step = (PI * 2.0) / dash_n as f32;
        for i in 0..dash_n {
            let a0 = i as f32 * dash_step;
            append_arc(&mut dash_pb, cx, cy, r_run * ppu, a0, a0 + dash_step * 0.62);
        }
        if let Ok(path) = dash_pb.build() {
            window.paint_path(path, dash_c);
        }

        // Rotating radar sweep.
        if !dim && !quiet {
            let speed = if zone.working > 0 { 0.65_f32 } else { 0.25_f32 };
            let head = elapsed * speed;
            let sweep_c = lighten_rgb(tint, 1.4);
            let sweep_r_px = SWEEP_R * ppu;
            for (i, o) in [0.2_f32, 0.14, 0.09, 0.05, 0.025].iter().enumerate() {
                let mut w_pb = PathBuilder::fill();
                let a0 = head - (i as f32 + 1.0) * 0.12;
                let a1 = head - (i as f32) * 0.12;
                append_wedge(&mut w_pb, cx, cy, sweep_r_px, a0, a1);
                if let Ok(path) = w_pb.build() {
                    window.paint_path(path, rgba_u32(sweep_c, o * 1.25));
                }
            }
            let mut line_pb = PathBuilder::stroke(px(1.0));
            line_pb.move_to(point(px(cx), px(cy)));
            line_pb.line_to(point(
                px(cx + head.cos() * sweep_r_px),
                px(cy + head.sin() * sweep_r_px),
            ));
            if let Ok(path) = line_pb.build() {
                window.paint_path(path, rgba_u32(sweep_c, 0.7));
            }
        }

        // Focused outer highlight ring + 3 o'clock index tick.
        if focused {
            let ring_r = r_idle + 0.19;
            stroke_circle(
                window,
                cx,
                cy,
                ring_r * ppu,
                (0.02 * ppu).max(1.2),
                rgba_u32(lighten_rgb(RUN_BLUE, 1.8), 0.85),
            );
            let tx = cx + ring_r * ppu;
            let tick_w = (0.09 * ppu).max(6.0);
            let tick_h = (0.024 * ppu).max(2.0);
            window.paint_quad(fill(
                Bounds::new(
                    point(px(tx - tick_w * 0.5), px(cy - tick_h * 0.5)),
                    size(px(tick_w), px(tick_h)),
                ),
                rgba_u32(0xF8FAFC, 0.9),
            ));
        }
    }

    fn paint_intake_pad(
        &self,
        window: &mut Window,
        origin: Point<Pixels>,
        view: &GroundView,
        ppu: f32,
        elapsed: f32,
    ) {
        let count = self.model.unsorted_count();
        let has = count > 0;
        let hovered = has && self.model.hover_intake();
        let center = world_to_screen(0.0, self.model.intake_y() as f32, view, origin, ppu);
        let cx = f32::from(center.x);
        let cy = f32::from(center.y);
        let color = if has {
            lighten_rgb(NEED_AMBER, if hovered { 1.9 } else { 1.6 })
        } else {
            OPEN_SLATE
        };

        if has {
            paint_ripple(window, cx, cy, 0.16 * ppu, 2.2, 4.8, 0.0, elapsed, NEED_AMBER);
        }
        stroke_circle(
            window,
            cx,
            cy,
            (if hovered { 0.19 } else { 0.17 }) * ppu,
            (if hovered { 0.026 } else { 0.02 } * ppu).max(1.0),
            rgba_u32(color, if hovered { 1.0 } else if has { 0.9 } else { 0.4 }),
        );
        let half = (0.266 * SQRT_2 * 0.5) * ppu;
        stroke_square(
            window,
            cx,
            cy,
            half,
            (0.012 * ppu).max(0.8),
            rgba_u32(color, if hovered { 0.85 } else if has { 0.6 } else { 0.25 }),
        );
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    fn paint_goal_marker(
        &self,
        window: &mut Window,
        origin: Point<Pixels>,
        view: &GroundView,
        ppu: f32,
        body: &CosmicBody,
        bx: f32,
        bz: f32,
        hover: bool,
        selected: bool,
        dim: bool,
        sector_focused: bool,
        elapsed: f32,
    ) {
        let status = status_of(body);
        let color = status_color(status, body.wave);
        let run_color = if body.wave { WAVE_RUN } else { RUN_BLUE };
        let done_color = if body.wave { WAVE_DONE } else { DONE_GREEN };
        let s = goal_base_radius(status);
        let glow = lighten_rgb(color, if status == Status::Open { 1.15 } else { 1.8 });
        let fade = if dim { 0.25_f32 } else { 1.0_f32 };

        let center = world_to_screen(bx, bz, view, origin, ppu);
        let cx = f32::from(center.x);
        let cy = f32::from(center.y);

        if !dim {
            let halo_r = match status {
                Status::Now => 0.95 * 0.5,
                Status::Open => 0.5 * 0.5,
                _ => 0.7 * 0.5,
            };
            let base_strength = match status {
                Status::Now => 0.85,
                Status::Error => 0.5,
                Status::Open => 0.28,
                _ => 0.6,
            };
            let strength = if status == Status::Now {
                let p = 0.5 + 0.5 * (elapsed * 1.1).sin();
                base_strength * (0.5 + 0.5 * p)
            } else {
                base_strength
            };
            paint_halo(window, cx, cy, halo_r * ppu, color, strength);

            if body.running {
                paint_ripple(window, cx, cy, BEAM_BASE * ppu, 2.6, 3.6, 0.0, elapsed, run_color);
            }
            if status == Status::Now {
                let need_c = lighten_rgb(NEED_AMBER, 1.6);
                for (i, m) in [2.6_f32, 3.6, 4.8].iter().enumerate() {
                    stroke_circle(
                        window,
                        cx,
                        cy,
                        (s * m + 0.004) * ppu,
                        (0.008 * ppu).max(0.8),
                        rgba_u32(need_c, 0.7 - i as f32 * 0.18),
                    );
                }
                let delay = if body.running { 1.8 } else { 0.0 };
                paint_ripple(window, cx, cy, s * 1.6 * ppu, 3.4, 4.2, delay, elapsed, NEED_AMBER);
            }
            if status == Status::Done {
                paint_ripple(window, cx, cy, s * 1.5 * ppu, 2.4, 4.4, 0.0, elapsed, done_color);
            }
        }

        // Core marker + outer ring (node size scales with running sessions).
        let scale = goal_marker_scale(sector_focused, selected, hover, body.locked);
        let running_sessions = body.moons.iter().filter(|m| m.running).count();
        let r_px = s * scale * goal_running_size_boost(running_sessions) * ppu;
        fill_circle(window, cx, cy, r_px, rgba_u32(glow, fade));
        stroke_circle(
            window,
            cx,
            cy,
            r_px * 1.8,
            (s * 0.2 * scale * ppu).max(0.9),
            rgba_u32(glow, 0.75 * fade),
        );

        // Spinning hexagonal beam emitter for running goals.
        if !dim && body.running {
            self.paint_beam_emitter(window, cx, cy, ppu, run_color, elapsed);
        }

        // Locked square frame (instanced quad outline).
        if body.locked {
            let half = s * 2.32 * ppu;
            stroke_square(window, cx, cy, half, (s * 0.15 * ppu).max(1.0), rgba_u32(0xFFFFFF, 0.92 * fade));
        }

        // 3 o'clock selected-node highlight reticle.
        if selected {
            stroke_circle(
                window,
                cx,
                cy,
                r_px * 2.05,
                (s * 0.18 * ppu).max(1.3),
                rgba_u32(0xF8FAFC, 0.95),
            );
            stroke_circle(
                window,
                cx,
                cy,
                r_px * 2.45,
                (s * 0.12 * ppu).max(1.0),
                rgba_u32(lighten_rgb(RUN_BLUE, 1.6), 0.78),
            );
        }
    }

    /// The working goal's light column, seen from above: breathing glow, spinning hexagon + arc, hot core.
    fn paint_beam_emitter(
        &self,
        window: &mut Window,
        cx: f32,
        cy: f32,
        ppu: f32,
        hex_color: u32,
        elapsed: f32,
    ) {
        let ec = lighten_rgb(hex_color, 2.0);
        let b = BEAM_BASE * ppu;

        // Breathing glow.
        let pulse = 0.5 + 0.5 * (elapsed * (PI * 2.0 / 2.8)).sin();
        paint_halo(window, cx, cy, b * 3.2, hex_color, 0.45 + 0.45 * pulse);

        // Spinning hexagon + outer arc (14s period).
        let rot = elapsed * (PI * 2.0 / 14.0);
        let hex_r = b * 1.075;
        let mut hex_pb = PathBuilder::stroke(px((b * 0.35).max(1.0)));
        for i in 0..6 {
            let a = rot + (i as f32) * (PI / 3.0);
            let pt = point(px(cx + a.cos() * hex_r), px(cy + a.sin() * hex_r));
            if i == 0 {
                hex_pb.move_to(pt);
            } else {
                hex_pb.line_to(pt);
            }
        }
        hex_pb.close();
        if let Ok(path) = hex_pb.build() {
            window.paint_path(path, rgba_u32(ec, 0.9));
        }

        let mut arc_pb = PathBuilder::stroke(px((b * 0.1).max(0.8)));
        append_arc(&mut arc_pb, cx, cy, b * 1.65, rot, rot + PI * 1.3);
        if let Ok(path) = arc_pb.build() {
            window.paint_path(path, rgba_u32(ec, 0.5));
        }

        // Hot core.
        fill_circle(window, cx, cy, (b * 0.35).max(1.2), rgba_u32(0xF0F9FF, 1.0));
    }

    fn paint_session_node(
        &self,
        window: &mut Window,
        origin: Point<Pixels>,
        view: &GroundView,
        ppu: f32,
        session: &PlacedSession,
        held: bool,
        elapsed: f32,
    ) {
        let m = &session.moon;
        let color = if m.running {
            if m.wave { WAVE_RUN } else { RUN_BLUE }
        } else if m.error {
            crate::ops_model::ERROR_RED
        } else if m.unseen {
            if m.wave { WAVE_DONE } else { DONE_GREEN }
        } else {
            0x7DD3FC
        };
        let ring_c = lighten_rgb(
            color,
            if held {
                2.0
            } else if m.running || m.unseen {
                1.6
            } else {
                1.15
            },
        );
        let core_c = if m.running {
            if m.wave { 0xFFE4E6 } else { 0xE0F2FE }
        } else if m.error {
            0xFECACA
        } else if m.unseen {
            if m.wave { 0xF3E8FF } else { 0xA7F3D0 }
        } else {
            0xFDE68A
        };

        // Curved dotted link from goal to session marker (quadratic Bezier sampled into dashes).
        let p0 = world_to_screen(session.goal_x as f32, session.goal_z as f32, view, origin, ppu);
        let pc = world_to_screen(session.cx as f32, session.cz as f32, view, origin, ppu);
        let p1 = world_to_screen(session.x as f32, session.z as f32, view, origin, ppu);
        let mut link_pb = PathBuilder::stroke(px(((if held { 0.016 } else { 0.011 }) * ppu).max(0.8)));
        let steps = 16;
        for i in (0..steps).step_by(2) {
            let t0 = i as f32 / steps as f32;
            let t1 = ((i + 1) as f32 / steps as f32).min(1.0);
            let q = |t: f32| -> Point<Pixels> {
                let u = 1.0 - t;
                let x = u * u * f32::from(p0.x) + 2.0 * u * t * f32::from(pc.x) + t * t * f32::from(p1.x);
                let y = u * u * f32::from(p0.y) + 2.0 * u * t * f32::from(pc.y) + t * t * f32::from(p1.y);
                point(px(x), px(y))
            };
            link_pb.move_to(q(t0));
            link_pb.line_to(q(t1));
        }
        if let Ok(path) = link_pb.build() {
            window.paint_path(path, rgba_u32(ring_c, if held { 0.92 } else { 0.5 }));
        }

        // Session marker disc + glowing ring + `>_` terminal prompt emblem.
        let breathe = if m.running {
            1.0 + 0.05 * (elapsed * (PI * 2.0 / 3.2)).sin()
        } else {
            1.0
        };
        let scale = (if held { 1.24 } else { 1.0 }) * breathe;
        let cx = f32::from(p1.x);
        let cy = f32::from(p1.y);
        let r_px = 0.088 * scale * ppu;

        fill_circle(window, cx, cy, r_px, rgba_u32(0x050914, 0.86));
        stroke_circle(
            window,
            cx,
            cy,
            r_px,
            (0.016 * scale * ppu).max(1.0),
            rgba_u32(ring_c, if held { 1.0 } else { 0.84 }),
        );

        let stroke_w = (0.014 * scale * ppu).max(1.0);
        let s = scale * ppu;
        let mut chev_pb = PathBuilder::stroke(px(stroke_w));
        chev_pb.move_to(point(px(cx - 0.036 * s), px(cy - 0.024 * s)));
        chev_pb.line_to(point(px(cx - 0.01 * s), px(cy)));
        chev_pb.line_to(point(px(cx - 0.036 * s), px(cy + 0.024 * s)));
        if let Ok(path) = chev_pb.build() {
            window.paint_path(path, rgba_u32(core_c, 0.95));
        }

        let blink_on = !m.running || ((elapsed * 0.9).fract() < 0.6);
        if blink_on {
            window.paint_quad(fill(
                Bounds::new(
                    point(px(cx + 0.004 * s), px(cy + 0.024 * s - stroke_w * 0.5)),
                    size(px(0.034 * s), px(stroke_w)),
                ),
                rgba_u32(core_c, 0.95),
            ));
        }
    }

    fn now_epoch_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn sync_focus_ui(&mut self) {
        if self.model.focus_sector().is_none() {
            self.rename = None;
            self.full_prompt_id = None;
        }
    }

    fn start_rename_for(&mut self, id: &str) {
        if self.model.parked() {
            return;
        }
        let Some(fz) = self.model.focused_zone() else {
            return;
        };
        let Some(body) = fz.bodies.iter().find(|b| b.id == id) else {
            return;
        };
        let title = if !body.title.is_empty() {
            body.title.clone()
        } else if !body.label.is_empty() {
            body.label.clone()
        } else {
            body.id.clone()
        };
        let kind = if body.kind.is_empty() {
            "goal".to_string()
        } else {
            body.kind.clone()
        };
        self.rename = Some((id.to_string(), kind, TextBuffer::new(title)));
    }

    fn commit_rename(&mut self) {
        let Some((id, kind, buf)) = self.rename.take() else {
            return;
        };
        let title = buf.trim().to_string();
        if !title.is_empty() {
            self.emit(OpsEvent::RenameTitle { kind, id, title });
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed into the Console bubble up here; the radar ignores them while it is open.
        if self.console_modal(cx) {
            if ev.keystroke.key == "escape" {
                self.close_console(cx);
                cx.stop_propagation();
            }
            return;
        }
        // Inline rename captures keystrokes via TextBuffer (`text_input.rs`).
        if let Some((_, _, ref mut buf)) = self.rename {
            let ctrl = ev.keystroke.modifiers.control;
            let alt = ev.keystroke.modifiers.alt;
            let shift = ev.keystroke.modifiers.shift;
            match buf.handle_key(
                &ev.keystroke.key,
                ev.keystroke.key_char.as_deref(),
                ctrl,
                alt,
                shift,
                TextKeyConfig::single_line(),
            ) {
                TextKeyAction::Submit => {
                    self.commit_rename();
                    cx.notify();
                }
                TextKeyAction::Edited => cx.notify(),
                TextKeyAction::Ignored if ev.keystroke.key == "escape" => {
                    self.rename = None;
                    cx.notify();
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        // Quick chat docked: typing in it stays there; with the radar focused, Esc closes it
        // first and every radar key keeps working (N retargets it to the new selection).
        if self.console_open(cx) {
            if self.console.as_ref().is_some_and(|c| c.read(cx).has_focus(window, cx)) {
                return;
            }
            let plain = !ev.keystroke.modifiers.control
                && !ev.keystroke.modifiers.alt
                && !ev.keystroke.modifiers.platform;
            if plain && ev.keystroke.key == "escape" {
                self.close_console(cx);
                cx.stop_propagation();
                return;
            }
        }
        // Ctrl+N: open the Console on Notes with the new-note box focused.
        if crate::console::view::is_notes_key(
            &ev.keystroke.key,
            ev.keystroke.modifiers.control,
            ev.keystroke.modifiers.alt,
            ev.keystroke.modifiers.shift,
        ) {
            self.emit(OpsEvent::OpenNotes);
            cx.stop_propagation();
            return;
        }
        if (ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.alt
            && ev.keystroke.key.eq_ignore_ascii_case("b"))
            || (!ev.keystroke.modifiers.control
                && !ev.keystroke.modifiers.alt
                && !ev.keystroke.modifiers.platform
                && ev.keystroke.key.eq_ignore_ascii_case("b"))
        {
            self.emit(OpsEvent::OpenDrawer);
            return;
        }
        let mods_active = ev.keystroke.modifiers.control
            || ev.keystroke.modifiers.alt
            || ev.keystroke.modifiers.platform;
        let sector_focused = self.model.focus_sector().is_some();
        if !mods_active && sector_focused {
            if ev.keystroke.key.eq_ignore_ascii_case("e") {
                if let Some(sel) = self.model.selected_body_id().map(|s| s.to_string()) {
                    if self.full_prompt_id.as_deref() == Some(sel.as_str()) {
                        self.full_prompt_id = None;
                    } else {
                        self.full_prompt_id = Some(sel);
                    }
                    cx.notify();
                }
                return;
            }
            if ev.keystroke.key.eq_ignore_ascii_case("r") && !self.model.parked() {
                if let Some(sel) = self.model.selected_body_id().map(|s| s.to_string()) {
                    self.start_rename_for(&sel);
                    cx.notify();
                }
                return;
            }
        }
        if let Some(cmd) = ops_command_for_key(&ev.keystroke.key, mods_active, sector_focused) {
            let evs = self.model.apply(cmd);
            self.sync_focus_ui();
            self.emit_all(evs);
            cx.notify();
            return;
        }
        if ev.keystroke.key == "escape" {
            if sector_focused {
                self.rename = None;
                self.full_prompt_id = None;
                let evs = self.model.apply(OpsCommand::Overview);
                self.emit_all(evs);
                cx.notify();
            } else {
                self.set_visible(false, window, cx);
            }
        }
    }

    fn zone_pills(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement> {
        let mut out = Vec::new();
        let focus = self.model.focus_sector();
        let hover = self.model.hover_sector();
        let parked = self.model.parked();
        for z in self.model.zones() {
            let (sx, sy) = self.model.world_to_screen(z.cx, z.cz + SCOPE_R_IDLE + 0.20);
            let focused = focus.is_some_and(|f| f.eq_ignore_ascii_case(&z.name));
            let is_hovered = hover.is_some_and(|h| h.eq_ignore_ascii_case(&z.name));
            let on = !self.model.is_dim(&z.name);
            let tint = zone_tint(z);
            let name = z.name.clone();
            out.push(
                div()
                    .absolute()
                    .left(px(sx as f32 - 64.0))
                    .top(px(sy as f32 - 12.0))
                    .w(px(128.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("zone-pill-{}", z.name)))
                            .px(px(10.0))
                            .py(px(3.0))
                            .rounded_full()
                            .border_1()
                            .border_color(if focused {
                                rgba_u32(0x38BDF8, 0.9)
                            } else if is_hovered {
                                rgba_u32(0xFFFFFF, 0.5)
                            } else if on {
                                rgba_u32(0xFFFFFF, 0.2)
                            } else {
                                rgba_u32(0xFFFFFF, 0.1)
                            })
                            .bg(if focused {
                                rgba_u32(0x082F49, 0.95)
                            } else {
                                rgba_u32(0x020617, if on { 0.8 } else { 0.65 })
                            })
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.0))
                            .font_family("Cascadia Mono")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if focused || is_hovered {
                                rgb(0xFFFFFF)
                            } else if on {
                                rgba_u32(0xFFFFFF, 0.82)
                            } else {
                                rgba_u32(0xFFFFFF, 0.4)
                            })
                            .when(!parked, |d| {
                                d.cursor_pointer().hover(move |s| {
                                    s.border_color(rgba_u32(0xFFFFFF, 0.7))
                                        .text_color(rgb(0xFFFFFF))
                                        .bg(rgba_u32(if focused { 0x0C4A6E } else { 0x0F172A }, 0.95))
                                })
                            })
                            .child(div().size(px(6.0)).rounded_full().bg(rgb(tint)))
                            .child(z.name.clone())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _: &ClickEvent, _w, cx| {
                                if view.model.parked() {
                                    return;
                                }
                                let next = if focused { None } else { Some(name.clone()) };
                                let evs = view.model.apply(OpsCommand::SetFocusSector(next.clone()));
                                view.sync_focus_ui();
                                view.emit_all(evs);
                                view.emit(OpsEvent::FocusSector(next));
                                cx.notify();
                            })),
                    ),
            );
        }
        out
    }

    fn handle_panel_action(&mut self, action: OpsFocusAction, cx: &mut Context<Self>) {
        match action {
            OpsFocusAction::ToggleFullPrompt(id) => {
                if self.full_prompt_id.as_deref() == Some(id.as_str()) {
                    self.full_prompt_id = None;
                } else {
                    self.full_prompt_id = Some(id);
                }
            }
            OpsFocusAction::StartRename(id) => {
                self.start_rename_for(&id);
            }
            OpsFocusAction::CommitRename => self.commit_rename(),
            OpsFocusAction::CancelRename => {
                self.rename = None;
            }
            other => {
                if matches!(
                    other,
                    OpsFocusAction::ToggleView
                        | OpsFocusAction::Close
                        | OpsFocusAction::FocusSector(_)
                ) {
                    self.rename = None;
                    self.full_prompt_id = None;
                }
                let evs = apply_focus_action(&mut self.model, other);
                self.emit_all(evs);
            }
        }
        cx.notify();
    }

    fn ops_panel_layer(&self, cx: &gpui::App) -> Option<AnyElement> {
        let chat_target = self.quick_chat_target(cx);
        let chat_panel = chat_target
            .as_ref()
            .and(self.console.clone())
            .map(render_quick_chat_panel);
        let now_ms = Self::now_epoch_ms();
        let Some(mut props) = build_ops_focus_props_at(&self.model, now_ms) else {
            // No focused sector (overview): the quick chat docks on its own at the right edge.
            let (vw, vh) = self.model.viewport();
            let chat = chat_panel?;
            let w = OPS_QUICK_CHAT_WIDTH;
            let h = (vh as f32 - 2.0 * PANEL_MARGIN_PX - FOCUS_CARD_BOTTOM_RESERVE_PX)
                .max(OPS_QUICK_CHAT_MIN_HEIGHT);
            return Some(
                div()
                    .absolute()
                    .top(px(PANEL_MARGIN_PX))
                    .left(px((vw as f32 - w - PANEL_MARGIN_PX).max(PANEL_MARGIN_PX)))
                    .w(px(w))
                    .h(px(h))
                    .flex()
                    .flex_col()
                    .child(chat)
                    .into_any_element(),
            );
        };
        props.chat_target = chat_target;
        props.now_ms = now_ms;
        props.full_prompt_id = self.full_prompt_id.clone();
        props.rename = self
            .rename
            .as_ref()
            .map(|(id, _, buf)| (id.clone(), buf.clone()));
        let tx = self.panel_actions.clone();
        props.on_action = Some(Arc::new(move |action| {
            let _ = tx.try_send(action);
        }));
        let layout = focus_column_layout(&self.model, chat_panel.is_some())?;
        props.width = Some(layout.width);
        props.max_height = Some(layout.max_height);
        let column = div()
            .absolute()
            .top(px(layout.top))
            .left(px(layout.left))
            .w(px(layout.width))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().flex_none().child(render_ops_focus_card(&props)));
        Some(match (chat_panel, layout.height) {
            // Card on top, quick chat filling the rest of the column down to the zoom controls.
            (Some(chat), Some(h)) => column.h(px(h)).child(chat).into_any_element(),
            _ => column.max_h(px(layout.max_height)).into_any_element(),
        })
    }

    fn hovered_session_label(&self) -> Option<impl IntoElement> {
        let sid = self.model.hover_moon_id()?;
        let session = self
            .model
            .focused_sessions()
            .iter()
            .find(|s| s.moon.id == sid)?;
        let (sx, sy) = self.model.world_to_screen(session.x, session.z);
        let on_left = session.angle.cos() < 0.0;
        let label_w = 210.0_f32;
        let (view_w, view_h) = self.model.viewport();
        let raw_x = if on_left {
            sx as f32 - label_w - 14.0
        } else {
            sx as f32 + 14.0
        };
        let x = raw_x.clamp(12.0, (view_w as f32 - label_w - 12.0).max(12.0));
        let y = (sy as f32 - 12.0).clamp(12.0, (view_h as f32 - 36.0).max(12.0));
        let m = &session.moon;
        let col_hex = if m.running {
            if m.wave { WAVE_RUN } else { RUN_BLUE }
        } else if m.error {
            crate::ops_model::ERROR_RED
        } else if m.unseen {
            if m.wave { WAVE_DONE } else { DONE_GREEN }
        } else {
            0x7DD3FC
        };
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(label_w))
                .flex()
                .when(on_left, |d| d.justify_end())
                .when(!on_left, |d| d.justify_start())
                .child(
                    div()
                        .max_w(px(label_w))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(rgba_u32(col_hex, 0.75))
                        .bg(rgba_u32(0x020617, 0.94))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(11.0))
                        .text_color(rgb(0xF8FAFC))
                        .child(
                            div()
                                .flex_none()
                                .font_family("Cascadia Mono")
                                .text_size(px(10.0))
                                .text_color(rgb(col_hex))
                                .child(">_"),
                        )
                        .child(div().truncate().child(m.title.clone())),
                ),
        )
    }
}

/// Space kept free above the right-hand details column for the top sector HUD pill.
const FOCUS_CARD_TOP_RESERVE_PX: f32 = 56.0;
/// Space kept free under the docked focus card for the bottom zoom controls.
const FOCUS_CARD_BOTTOM_RESERVE_PX: f32 = 60.0;

/// Screen-space placement of the right-hand column: the focus card alone, or the card with the
/// quick chat docked under it (then the column runs top-to-bottom).
#[derive(Debug, Clone, Copy, PartialEq)]
struct FocusColumnLayout {
    left: f32,
    top: f32,
    width: f32,
    /// Fixed column height while the quick chat is docked; `None` = the card sizes to its content
    /// up to `max_height`.
    height: Option<f32>,
    /// Maximum height allowed for the focus card so it never overflows the viewport vertically.
    max_height: f32,
}

fn focus_column_layout(model: &OpsModel, chat_open: bool) -> Option<FocusColumnLayout> {
    let fz = model.focused_zone()?;
    let cam = model.focus_cam(fz);
    let (vw, vh) = model.viewport();
    // Anchor against the settled focus camera so the card never stretches or jitters while the
    // radar ring glides into place on sector entry.
    let (edge_x, _) =
        model.world_to_screen_cam(cam, fz.cx + SCOPE_R_IDLE + FOCUS_CARD_RING_CLEARANCE, fz.cz);
    let max_in_viewport = (vw as f32 - 2.0 * PANEL_MARGIN_PX).max(OPS_FOCUS_CARD_MIN_WIDTH);
    let avail_w = (vw as f32 - PANEL_MARGIN_PX) - (edge_x as f32 + 28.0);
    let width = avail_w
        .clamp(OPS_FOCUS_CARD_MIN_WIDTH, OPS_FOCUS_CARD_MAX_WIDTH)
        .min(max_in_viewport);
    let avail_h = (vh as f32 - FOCUS_CARD_TOP_RESERVE_PX - FOCUS_CARD_BOTTOM_RESERVE_PX).max(260.0);
    if !chat_open {
        let est_h = OPS_FOCUS_CARD_EST_HEIGHT.min(avail_h);
        let (left, top) = model.focus_card_origin(
            width as f64,
            est_h as f64,
            FOCUS_CARD_BOTTOM_RESERVE_PX as f64,
        )?;
        let top = (top as f32)
            .max(FOCUS_CARD_TOP_RESERVE_PX)
            .min((vh as f32 - FOCUS_CARD_BOTTOM_RESERVE_PX - est_h).max(FOCUS_CARD_TOP_RESERVE_PX));
        let max_height = (vh as f32 - FOCUS_CARD_BOTTOM_RESERVE_PX - top).max(260.0);
        return Some(FocusColumnLayout {
            left: left as f32,
            top,
            width,
            height: None,
            max_height,
        });
    }
    let height = avail_h.max(OPS_FOCUS_CARD_EST_HEIGHT * 0.45 + OPS_QUICK_CHAT_MIN_HEIGHT);
    let (left, _) = model.focus_card_origin(
        width as f64,
        height as f64,
        FOCUS_CARD_BOTTOM_RESERVE_PX as f64,
    )?;
    let card_max_h = (height - OPS_QUICK_CHAT_MIN_HEIGHT - 8.0).max(220.0);
    Some(FocusColumnLayout {
        left: left as f32,
        top: FOCUS_CARD_TOP_RESERVE_PX,
        width,
        height: Some(height),
        max_height: card_max_h,
    })
}

/// Screen-space top-left of the focus card (top of the right-hand column).
fn focus_card_origin(model: &OpsModel, chat_open: bool) -> Option<(f32, f32)> {
    focus_column_layout(model, chat_open).map(|l| (l.left, l.top))
}

/// Ops selection id for a Console target (inverse of the host's `goal-<n>` mapping).
fn quick_chat_ops_id(target: &ConsoleTarget) -> Option<String> {
    match target {
        ConsoleTarget::Session(id) => Some(id.clone()),
        ConsoleTarget::Goal(gid) => Some(format!("goal-{gid}")),
        _ => None,
    }
}

/// The shared Console, compact, framed to sit under the focus card. Clicks, wheel and drags on
/// it never reach the radar underneath.
fn render_quick_chat_panel(console: Entity<ConsoleView>) -> AnyElement {
    div()
        .id("ops-quick-chat")
        .occlude()
        .flex_1()
        .min_h(px(OPS_QUICK_CHAT_MIN_HEIGHT))
        .w_full()
        .rounded(px(12.0))
        .overflow_hidden()
        .border_1()
        .border_color(rgba_u32(RUN_BLUE, 0.34))
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .child(console)
        .into_any_element()
}

/// The focus card floats beside the ring and stops `FOCUS_CARD_BOTTOM_RESERVE_PX` above the
/// bottom edge, so the zoom controls keep their corner in both modes.
fn zoom_controls_right_px(_sector_focused: bool) -> f32 {
    PANEL_MARGIN_PX
}

fn goal_base_radius(status: Status) -> f32 {
    match status {
        Status::Now => 0.055,
        Status::Open => 0.045,
        _ => 0.05,
    }
}

fn goal_marker_scale(sector_focused: bool, selected: bool, hover: bool, locked: bool) -> f32 {
    if sector_focused {
        if selected {
            1.65
        } else if hover {
            1.0
        } else {
            0.7
        }
    } else if hover || selected || locked {
        1.35
    } else {
        1.0
    }
}

/// Node radius multiplier scaled by the number of running sessions on a goal.
pub(crate) fn goal_running_size_boost(running_sessions: usize) -> f32 {
    1.0 + (running_sessions.min(4) as f32) * 0.28
}

fn tactical_connector_points(
    cx: f32,
    cy: f32,
    reticle_r: f32,
    card_left_x: f32,
    card_anchor_y: f32,
) -> Option<[Point<Pixels>; 4]> {
    let start_x = cx + reticle_r + 4.0;
    if card_left_x <= start_x + 12.0 {
        return None;
    }
    let elbow_x = card_left_x - 14.0;
    let mid_x = (start_x + (card_left_x - start_x) * 0.45).min(elbow_x);
    Some([
        point(px(start_x), px(cy)),
        point(px(mid_x), px(cy)),
        point(px(elbow_x), px(card_anchor_y)),
        point(px(card_left_x), px(card_anchor_y)),
    ])
}

fn ops_command_for_key(key: &str, mods_active: bool, sector_focused: bool) -> Option<OpsCommand> {
    if mods_active {
        return None;
    }
    match key.to_ascii_lowercase().as_str() {
        "+" | "=" => Some(OpsCommand::ZoomIn),
        "-" | "_" => Some(OpsCommand::ZoomOut),
        "0" => Some(OpsCommand::Overview),
        "up" | "k" => Some(OpsCommand::PrevBody),
        "down" | "j" => Some(OpsCommand::NextBody),
        "f" => Some(if sector_focused {
            OpsCommand::NextBody
        } else {
            OpsCommand::Focus
        }),
        "d" => Some(OpsCommand::PrevBody),
        "v" | "enter" => Some(OpsCommand::OpenSelected),
        "s" => Some(OpsCommand::OpenLastSession),
        "n" if sector_focused => Some(OpsCommand::QuickChat),
        "a" => Some(OpsCommand::ToggleFilter(SectorFilter::Running)),
        "w" => Some(OpsCommand::ToggleFilter(SectorFilter::Waiting)),
        "i" => Some(OpsCommand::ToggleFilter(SectorFilter::Idle)),
        "1" | "2" | "3" | "4" => key.parse().ok().map(OpsCommand::JumpDock),
        "`" => Some(OpsCommand::JumpBack),
        _ => None,
    }
}

fn focus_filter_from_sector(f: SectorFilter) -> OpsFocusFilter {
    match f {
        SectorFilter::All => OpsFocusFilter::All,
        SectorFilter::Running => OpsFocusFilter::Active,
        SectorFilter::Waiting => OpsFocusFilter::Waiting,
        SectorFilter::Idle => OpsFocusFilter::Idle,
    }
}

fn sector_filter_from_focus(f: OpsFocusFilter) -> SectorFilter {
    match f {
        OpsFocusFilter::All => SectorFilter::All,
        OpsFocusFilter::Active => SectorFilter::Running,
        OpsFocusFilter::Waiting => SectorFilter::Waiting,
        OpsFocusFilter::Idle => SectorFilter::Idle,
    }
}

fn focus_goal_from_body(body: &CosmicBody, now_ms: u64) -> OpsFocusGoal {
    let mut goal = OpsFocusGoal::from_body(body);
    let triage = triage_goal(body, now_ms);
    let waiting_since = body
        .waiting_since
        .into_iter()
        .chain(body.moons.iter().filter_map(|m| m.waiting_since))
        .chain(body.proposals.iter().filter_map(|p| p.waiting_since))
        .min();
    goal.triage = Some(triage);
    goal.waiting_since = waiting_since;
    goal.why = Some(why_line_for_body(body, triage, waiting_since, now_ms));
    goal.proposal = body.proposals.first().map(|p| OpsFocusProposal {
        id: p.id.to_string(),
        summary: p
            .full_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&p.title)
            .to_string(),
        kind: p.kind.clone(),
    });
    goal.approval = body.approval_requests.first().map(|a| OpsFocusApproval {
        id: a.id.clone(),
        tool: a.tool.clone(),
        summary: if a.summary.is_empty() {
            a.tool.clone()
        } else {
            a.summary.clone()
        },
        session_id: (!a.session.is_empty()).then(|| a.session.clone()),
    });
    goal
}

fn build_ops_focus_props_at(model: &OpsModel, now_ms: u64) -> Option<OpsFocusCardProps> {
    let fz = model.focused_zone()?;
    let goals: Vec<OpsFocusGoal> = model
        .focused_bodies_ordered()
        .into_iter()
        .map(|b| focus_goal_from_body(b, now_ms))
        .collect();
    let filter = focus_filter_from_sector(model.sector_filter());
    let index = model
        .selected_body_id()
        .and_then(|sel| {
            model
                .filtered_bodies_ordered()
                .iter()
                .position(|b| b.id == sel)
        })
        .unwrap_or(0);
    Some(OpsFocusCardProps {
        sector: fz.name.clone(),
        goals,
        filter,
        index,
        now_ms,
        parked: model.parked(),
        width: None,
        max_height: None,
        chat_target: None,
        full_prompt_id: None,
        rename: None,
        on_action: None,
    })
}

#[cfg(test)]
fn build_ops_focus_props(model: &OpsModel) -> Option<OpsFocusCardProps> {
    build_ops_focus_props_at(model, 0)
}

fn apply_focus_action(model: &mut OpsModel, action: OpsFocusAction) -> Vec<OpsEvent> {
    match action {
        OpsFocusAction::SetFilter(filter) => {
            model.apply(OpsCommand::SetFilter(sector_filter_from_focus(filter)))
        }
        OpsFocusAction::Step(delta) => {
            let mut evs = Vec::new();
            let steps = delta.unsigned_abs();
            let cmd = if delta >= 0 {
                OpsCommand::NextBody
            } else {
                OpsCommand::PrevBody
            };
            for _ in 0..steps {
                evs.extend(model.apply(cmd.clone()));
            }
            evs
        }
        OpsFocusAction::ApproveProposal {
            goal_id,
            proposal_id,
        } => {
            if model.parked() {
                return Vec::new();
            }
            match proposal_id.parse::<i64>() {
                Ok(pid) => vec![OpsEvent::ApproveProposal {
                    body_id: goal_id,
                    proposal_id: pid,
                }],
                Err(_) => Vec::new(),
            }
        }
        OpsFocusAction::AllowApproval { approval_id, .. } => {
            if model.parked() {
                Vec::new()
            } else {
                vec![OpsEvent::AnswerApproval {
                    approval_id,
                    allow: true,
                }]
            }
        }
        OpsFocusAction::DenyApproval { approval_id, .. } => {
            if model.parked() {
                Vec::new()
            } else {
                vec![OpsEvent::AnswerApproval {
                    approval_id,
                    allow: false,
                }]
            }
        }
        OpsFocusAction::OpenGoal(id) => {
            if model.parked() {
                Vec::new()
            } else {
                vec![OpsEvent::SelectGoal(id)]
            }
        }
        OpsFocusAction::OpenSession(id) => {
            if model.parked() {
                Vec::new()
            } else {
                vec![OpsEvent::OpenSession(id)]
            }
        }
        OpsFocusAction::QuickChat(id) => {
            if model.parked() || id.is_empty() {
                Vec::new()
            } else {
                vec![OpsEvent::QuickChat(id)]
            }
        }
        OpsFocusAction::FocusSector(sector) => {
            let already_focused = model
                .focus_sector()
                .is_some_and(|f| f.eq_ignore_ascii_case(&sector));
            if sector.is_empty() || already_focused {
                model.apply(OpsCommand::Focus)
            } else {
                let mut evs = model.apply(OpsCommand::SetFocusSector(Some(sector.clone())));
                evs.push(OpsEvent::FocusSector(Some(sector)));
                evs
            }
        }
        OpsFocusAction::OpenDrawer => vec![OpsEvent::OpenDrawer],
        OpsFocusAction::ToggleView | OpsFocusAction::Close => model.apply(OpsCommand::Overview),
        OpsFocusAction::ToggleFullPrompt(_)
        | OpsFocusAction::StartRename(_)
        | OpsFocusAction::CommitRename
        | OpsFocusAction::CancelRename => Vec::new(),
    }
}

impl Render for OpsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view_entity = cx.entity().clone();
        let canvas_el = canvas(
            move |bounds, window, cx| {
                let clickable = view_entity.update(cx, |v, _| {
                    let w = f32::from(bounds.size.width) as f64;
                    let h = f32::from(bounds.size.height) as f64;
                    let (cur_w, cur_h) = v.model.viewport();
                    if (cur_w - w).abs() > 0.5 || (cur_h - h).abs() > 0.5 {
                        v.model.apply(OpsCommand::Resize { width: w, height: h });
                        window.on_next_frame(|window, _| window.refresh());
                    }
                    v.model.is_hover_clickable()
                });
                if clickable && !view_entity.read(cx).console_modal(cx) {
                    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                }
            },
            {
                let view_entity = cx.entity().clone();
                move |bounds, _, window, cx| {
                    view_entity.read(cx).paint_scene(window, bounds, cx);
                }
            },
        )
        .absolute()
        .size_full();

        let (intake_x, intake_y) = self.model.world_to_screen(0.0, self.model.intake_y() + 0.32);
        let unsorted = self.model.unsorted_count();
        let focus_hud = self.model.focus_sector().map(|s| s.to_string());
        let sector_focused = focus_hud.is_some();
        let zones_empty = self.model.zones().is_empty();

        div()
            .id("ops-root")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x02040A))
            .font_family("Segoe UI")
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, ev: &MouseDownEvent, window, cx| {
                    if view.console_modal(cx) {
                        return;
                    }
                    view.focus.focus(window);
                    view.model
                        .pointer_down(f32::from(ev.position.x) as f64, f32::from(ev.position.y) as f64);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|view, ev: &MouseMoveEvent, _w, cx| {
                if view.console_modal(cx) {
                    return;
                }
                let evs = view
                    .model
                    .pointer_move(f32::from(ev.position.x) as f64, f32::from(ev.position.y) as f64);
                let dirty = !evs.is_empty();
                view.emit_all(evs);
                if dirty {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, ev: &MouseUpEvent, _w, cx| {
                    if view.console_modal(cx) {
                        return;
                    }
                    let evs = view
                        .model
                        .pointer_up(f32::from(ev.position.x) as f64, f32::from(ev.position.y) as f64);
                    view.sync_focus_ui();
                    view.emit_all(evs);
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(|view, ev: &ScrollWheelEvent, _w, cx| {
                if view.console_modal(cx) {
                    return;
                }
                let delta = ev.delta.pixel_delta(px(1.0));
                let dy = f32::from(delta.y) as f64;
                if dy.abs() > 0.01 {
                    let evs = view.model.wheel(
                        -dy,
                        f32::from(ev.position.x) as f64,
                        f32::from(ev.position.y) as f64,
                    );
                    view.sync_focus_ui();
                    view.emit_all(evs);
                    cx.notify();
                }
            }))
            .child(canvas_el)
            .children(self.zone_pills(cx))
            .children(self.ops_panel_layer(cx))
            .children(self.hovered_session_label())
            .when(zones_empty, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0))
                        .font_family("Cascadia Mono")
                        .text_color(rgba_u32(0xCBD5E1, 0.5))
                        .child("NO OPEN GOALS"),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(intake_x as f32 - 72.0))
                    .top(px(intake_y as f32))
                    .w(px(144.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("intake-label")
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(if unsorted > 0 {
                                rgba_u32(NEED_AMBER, 0.45)
                            } else {
                                rgba_u32(0xFFFFFF, 0.1)
                            })
                            .bg(rgba_u32(0x000000, 0.78))
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .text_color(if unsorted > 0 {
                                rgb(0xFFEDD5)
                            } else {
                                rgba_u32(0xFFFFFF, 0.35)
                            })
                            .when(unsorted > 0 && !self.model.parked(), |d| {
                                d.cursor_pointer().hover(|s| {
                                    s.border_color(rgba_u32(NEED_AMBER, 0.85))
                                        .bg(rgba_u32(0x1C1917, 0.92))
                                        .text_color(rgb(0xFFFFFF))
                                })
                            })
                            .child(if unsorted > 0 {
                                format!("INTAKE · {unsorted} UNSORTED")
                            } else {
                                "INTAKE · CLEAR".to_string()
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|view, _: &ClickEvent, _w, cx| {
                                if !view.model.parked() && view.model.unsorted_count() > 0 {
                                    view.emit(OpsEvent::ClickIntake);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when_some(focus_hud, |d, sector| {
                d.child(
                    div()
                        .absolute()
                        .top(px(14.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(14.0))
                                .py(px(5.0))
                                .rounded_full()
                                .border_1()
                                .border_color(rgba_u32(RUN_BLUE, 0.45))
                                .bg(rgba_u32(0x020617, 0.92))
                                .cursor(CursorStyle::Arrow)
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .font_family("Cascadia Mono")
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .text_color(rgb(0x7DD3FC))
                                        .child(format!("SECTOR: {}", sector.to_uppercase())),
                                )
                                .child(div().text_color(rgba_u32(0xFFFFFF, 0.3)).child("•"))
                                .child(
                                    div()
                                        .id("hud-overview")
                                        .cursor_pointer()
                                        .text_color(rgba_u32(0xFFFFFF, 0.75))
                                        .hover(|s| s.text_color(rgb(0xFFFFFF)))
                                        .child("✕ OVERVIEW")
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(|view, _: &ClickEvent, _w, cx| {
                                            view.rename = None;
                                            view.full_prompt_id = None;
                                            let evs = view.model.apply(OpsCommand::ResetView);
                                            view.emit_all(evs);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(16.0))
                    .bottom(px(16.0))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("open-drawer-btn")
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(rgba_u32(0xFFFFFF, 0.14))
                            .bg(rgba_u32(0x020617, 0.85))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.0))
                            .font_family("Cascadia Mono")
                            .text_color(rgb(0xCBD5E1))
                            .cursor_pointer()
                            .hover(|s| s.border_color(rgba_u32(RUN_BLUE, 0.6)).text_color(rgb(0xFFFFFF)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|view, _: &ClickEvent, _w, _cx| {
                                view.emit(OpsEvent::OpenDrawer);
                            }))
                            .child("◈ DRAWER")
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(rgba_u32(0x7DD3FC, 0.75))
                                    .child("Ctrl+B"),
                            ),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .right(px(zoom_controls_right_px(sector_focused)))
                    .bottom(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(Self::zoom_btn("zoom-in", "+", cx, |_| OpsCommand::ZoomIn))
                    .child(Self::zoom_btn("zoom-out", "−", cx, |_| OpsCommand::ZoomOut))
                    .child(Self::zoom_btn("zoom-reset", "⌖", cx, |_| OpsCommand::ResetView)),
            )
            .when(sector_focused, |d| d.child(self.sector_dock_bar(cx)))
            .children(self.console_layer(cx))
    }
}

impl OpsView {
    /// The Brain Console as a modal over the radar: a dimmed backdrop (click to close) holding the
    /// Console panel. Occludes the radar so its pan/zoom/hover don't react underneath.
    fn console_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let console = self.console.as_ref()?;
        if !console.read(cx).is_open() {
            return None;
        }
        Some(
            div()
                .id("ops-console-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba_u32(0x000000, 0.55))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _: &MouseDownEvent, _w, cx| {
                        view.close_console(cx);
                        cx.stop_propagation();
                    }),
                )
                .p(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("ops-console-panel")
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .size_full()
                        .max_w(px(1320.0))
                        .rounded(px(10.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgba_u32(0xFFFFFF, 0.12))
                        .shadow_lg()
                        .child(console.clone()),
                ),
        )
    }
}

impl OpsView {
    /// Bottom quick-jump dock shown while a sector is focused: up to 4 recent/active sectors,
    /// each jumpable with its digit key (`` ` `` jumps back to the previous one).
    fn sector_dock_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let parked = self.model.parked();
        let dock = self.model.sector_dock();
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(6.0))
            .py(px(4.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(rgba_u32(0xFFFFFF, 0.08))
            .bg(rgba_u32(0x020617, 0.78));
        for badge in dock {
            row = row.child(Self::dock_badge(badge, parked, cx));
        }
        row = row.child(
            div()
                .px(px(4.0))
                .font_family("Cascadia Mono")
                .text_size(px(10.0))
                .text_color(rgba_u32(0xCBD5E1, 0.45))
                .child("` BACK"),
        );
        let (vw, _) = self.model.viewport();
        let right_reserve = focus_column_layout(&self.model, self.quick_chat_target(cx).is_some())
            .map(|l| (vw as f32 - l.left + 12.0).max(PANEL_MARGIN_PX + 120.0))
            .unwrap_or(OPS_FOCUS_CARD_WIDTH + PANEL_MARGIN_PX * 2.0);
        div()
            .absolute()
            .left(px(PANEL_MARGIN_PX + 140.0))
            .right(px(right_reserve))
            .bottom(px(PANEL_MARGIN_PX - 2.0))
            .flex()
            .justify_center()
            .child(row)
    }

    fn dock_badge(badge: DockSector, parked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = badge.slot;
        let current = badge.current;
        let key_col = if current { 0x38BDF8 } else { 0x7DD3FC };
        let mut el = div()
            .id(SharedString::from(format!("sector-dock-{slot}")))
            .h(px(26.0))
            .max_w(px(180.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if current {
                rgba_u32(0x38BDF8, 0.9)
            } else {
                rgba_u32(0xFFFFFF, 0.14)
            })
            .bg(if current {
                rgba_u32(0x082F49, 0.95)
            } else {
                rgba_u32(0x020617, 0.85)
            })
            .flex()
            .items_center()
            .gap(px(6.0))
            .overflow_hidden()
            .font_family("Cascadia Mono")
            .text_size(px(11.0))
            .text_color(if current {
                rgb(0xFFFFFF)
            } else {
                rgba_u32(0xFFFFFF, 0.78)
            })
            .child(
                div()
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(rgba_u32(key_col, if current { 0.8 } else { 0.38 }))
                    .bg(rgba_u32(key_col, if current { 0.18 } else { 0.0 }))
                    .text_size(px(10.0))
                    .text_color(rgb(key_col))
                    .child(slot.to_string()),
            )
            .child(div().size(px(6.0)).flex_none().rounded_full().bg(rgb(badge.tint)))
            .child(div().truncate().child(badge.name.clone()));
        if badge.running > 0 {
            el = el.child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(0x7DD3FC))
                    .child(format!("▶{}", badge.running)),
            );
        }
        if badge.waiting > 0 {
            el = el.child(
                div()
                    .text_size(px(10.0))
                    .text_color(rgb(NEED_AMBER))
                    .child(format!("●{}", badge.waiting)),
            );
        }
        el.when(!parked && !current, |d| {
            d.cursor_pointer().hover(|s| {
                s.border_color(rgba_u32(0xFFFFFF, 0.6))
                    .text_color(rgb(0xFFFFFF))
                    .bg(rgba_u32(0x0F172A, 0.95))
            })
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |view, _: &ClickEvent, _w, cx| {
            let evs = view.model.apply(OpsCommand::JumpDock(slot));
            view.emit_all(evs);
            cx.notify();
        }))
    }

    fn zoom_btn(
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
        cmd: impl Fn(&Self) -> OpsCommand + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .size(px(26.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(rgba_u32(0xFFFFFF, 0.14))
            .bg(rgba_u32(0x020617, 0.85))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .font_family("Cascadia Mono")
            .text_color(rgb(0xCBD5E1))
            .cursor_pointer()
            .hover(|s| s.border_color(rgba_u32(RUN_BLUE, 0.6)).text_color(rgb(0xFFFFFF)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _: &ClickEvent, _w, cx| {
                let c = cmd(view);
                let evs = view.model.apply(c);
                view.sync_focus_ui();
                view.emit_all(evs);
                cx.notify();
            }))
            .child(label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lighten_rgb_moves_channels_toward_white() {
        assert_eq!(lighten_rgb(0x000000, 1.0), 0x000000);
        assert_eq!(lighten_rgb(0x000000, 3.0), 0xFFFFFF);
        let mid = lighten_rgb(RUN_BLUE, 1.8);
        assert_ne!(mid, RUN_BLUE);
        assert!((mid & 0xFF) >= (RUN_BLUE & 0xFF));
    }

    #[test]
    fn path_builders_accept_scope_and_beam_geometry() {
        let mut pb = PathBuilder::stroke(px(1.0));
        append_circle(&mut pb, 100.0, 100.0, 40.0);
        append_arc(&mut pb, 100.0, 100.0, 25.0, 0.0, PI * 1.3);
        assert!(pb.build().is_ok());

        let mut w_pb = PathBuilder::fill();
        append_wedge(&mut w_pb, 100.0, 100.0, 50.0, -0.12, 0.0);
        assert!(w_pb.build().is_ok());
    }

    #[test]
    fn console_window_sync_raises_on_repeat_open_and_ignores_background_updates() {
        // First open raises the window.
        assert_eq!(console_window_sync(false, 0, true, 1), ConsoleWindowSync::Raise);
        // Background stream updates while already open must not steal focus.
        assert_eq!(console_window_sync(true, 1, true, 1), ConsoleWindowSync::None);
        // Opening a session from the omnibar while Console is already open bumps show_seq -> raises again.
        assert_eq!(console_window_sync(true, 1, true, 2), ConsoleWindowSync::Raise);
        // Closing the Console hands focus back to the radar.
        assert_eq!(console_window_sync(true, 2, false, 2), ConsoleWindowSync::FocusRadar);
        // Subsequent updates while closed do nothing.
        assert_eq!(console_window_sync(false, 2, false, 2), ConsoleWindowSync::None);
    }

    #[test]
    fn ops_panel_only_shown_when_sector_focused() {
        use crate::ops_model::{CosmicApproval, CosmicProposal, CosmicRing};

        let mut model = OpsModel::default();
        model.apply(OpsCommand::SetData {
            bodies: vec![
                CosmicBody {
                    id: "g1".into(),
                    title: "Goal 1".into(),
                    sector: "Relie".into(),
                    ring: CosmicRing::Now,
                    proposals: vec![CosmicProposal {
                        id: 42,
                        title: "Ship it".into(),
                        kind: "immediate".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                CosmicBody {
                    id: "g2".into(),
                    title: "Goal 2".into(),
                    sector: "Relie".into(),
                    ring: CosmicRing::Run,
                    running: true,
                    approval_requests: vec![CosmicApproval {
                        id: "ap-1".into(),
                        session: "s1".into(),
                        tool: "Bash".into(),
                        summary: "Run cargo test".into(),
                    }],
                    ..Default::default()
                },
            ],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: true,
        });
        model.apply(OpsCommand::Resize {
            width: 1440.0,
            height: 800.0,
        });

        assert!(build_ops_focus_props(&model).is_none());

        model.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        let props = build_ops_focus_props(&model).expect("focus props when sector focused");
        assert_eq!(props.sector, "Relie");
        assert_eq!(props.goals.len(), 2);
        assert_eq!(props.filter, OpsFocusFilter::All);
        assert_eq!(props.index, 0);
        assert_eq!(
            props.goals[0].proposal.as_ref().map(|p| p.id.as_str()),
            Some("42")
        );
        assert_eq!(
            props.goals[1].approval.as_ref().map(|a| a.id.as_str()),
            Some("ap-1")
        );
        assert_eq!(props.goals[0].triage, Some(crate::ops_model::Triage::NeedsApprove));
        assert!(props.goals[0].why.as_deref().is_some_and(|w| !w.is_empty()));
        assert_eq!(props.goals[1].triage, Some(crate::ops_model::Triage::NeedsApprove));

        model.apply(OpsCommand::ToggleFilter(SectorFilter::Running));
        let props_run = build_ops_focus_props(&model).expect("filtered focus props");
        assert_eq!(props_run.filter, OpsFocusFilter::Active);
        assert_eq!(props_run.filtered().len(), 1);
        assert_eq!(props_run.current().map(|g| g.id.as_str()), Some("g2"));

        model.apply(OpsCommand::Overview);
        assert!(build_ops_focus_props(&model).is_none());
    }

    #[test]
    fn key_bindings_map_navigation_and_inspector_commands() {
        assert!(matches!(
            ops_command_for_key("f", false, false),
            Some(OpsCommand::Focus)
        ));
        assert!(matches!(
            ops_command_for_key("F", false, true),
            Some(OpsCommand::NextBody)
        ));
        assert!(matches!(
            ops_command_for_key("d", false, true),
            Some(OpsCommand::PrevBody)
        ));
        assert!(matches!(
            ops_command_for_key("v", false, true),
            Some(OpsCommand::OpenSelected)
        ));
        assert!(matches!(
            ops_command_for_key("a", false, true),
            Some(OpsCommand::ToggleFilter(SectorFilter::Running))
        ));
        assert!(matches!(
            ops_command_for_key("w", false, true),
            Some(OpsCommand::ToggleFilter(SectorFilter::Waiting))
        ));
        assert!(matches!(
            ops_command_for_key("i", false, true),
            Some(OpsCommand::ToggleFilter(SectorFilter::Idle))
        ));
        assert!(matches!(
            ops_command_for_key("I", false, false),
            Some(OpsCommand::ToggleFilter(SectorFilter::Idle))
        ));
        assert!(matches!(
            ops_command_for_key("0", false, true),
            Some(OpsCommand::Overview)
        ));
        assert!(matches!(
            ops_command_for_key("up", false, true),
            Some(OpsCommand::PrevBody)
        ));
        assert!(matches!(
            ops_command_for_key("down", false, true),
            Some(OpsCommand::NextBody)
        ));
        assert!(matches!(
            ops_command_for_key("j", false, true),
            Some(OpsCommand::NextBody)
        ));
        assert!(matches!(
            ops_command_for_key("J", false, true),
            Some(OpsCommand::NextBody)
        ));
        assert!(matches!(
            ops_command_for_key("k", false, true),
            Some(OpsCommand::PrevBody)
        ));
        assert!(matches!(
            ops_command_for_key("K", false, true),
            Some(OpsCommand::PrevBody)
        ));
        assert!(matches!(
            ops_command_for_key("s", false, true),
            Some(OpsCommand::OpenLastSession)
        ));
        assert!(matches!(
            ops_command_for_key("S", false, true),
            Some(OpsCommand::OpenLastSession)
        ));
        assert!(matches!(
            ops_command_for_key("enter", false, true),
            Some(OpsCommand::OpenSelected)
        ));
        assert!(matches!(
            ops_command_for_key("n", false, true),
            Some(OpsCommand::QuickChat)
        ));
        assert!(ops_command_for_key("n", false, false).is_none());
        assert!(ops_command_for_key("j", true, true).is_none());
        assert!(ops_command_for_key("k", true, true).is_none());
        assert!(ops_command_for_key("w", true, true).is_none());
        assert!(ops_command_for_key("f", true, false).is_none());
        assert!(matches!(
            ops_command_for_key("1", false, true),
            Some(OpsCommand::JumpDock(1))
        ));
        assert!(matches!(
            ops_command_for_key("4", false, false),
            Some(OpsCommand::JumpDock(4))
        ));
        assert!(ops_command_for_key("5", false, true).is_none());
        assert!(ops_command_for_key("2", true, true).is_none());
        assert!(matches!(
            ops_command_for_key("`", false, true),
            Some(OpsCommand::JumpBack)
        ));
    }

    #[test]
    fn panel_actions_update_model_and_emit_events() {
        let mut model = OpsModel::default();
        model.apply(OpsCommand::SetData {
            bodies: vec![
                CosmicBody {
                    id: "g1".into(),
                    title: "Goal 1".into(),
                    sector: "Relie".into(),
                    ..Default::default()
                },
                CosmicBody {
                    id: "g2".into(),
                    title: "Goal 2".into(),
                    sector: "Relie".into(),
                    running: true,
                    ..Default::default()
                },
            ],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: true,
        });
        model.apply(OpsCommand::Resize {
            width: 1200.0,
            height: 800.0,
        });

        let evs = apply_focus_action(&mut model, OpsFocusAction::FocusSector("Relie".into()));
        assert_eq!(model.focus_sector(), Some("Relie"));
        assert_eq!(evs, vec![OpsEvent::FocusSector(Some("Relie".into()))]);
        assert_eq!(model.selected_body_id(), Some("g1"));

        apply_focus_action(&mut model, OpsFocusAction::Step(1));
        assert_eq!(model.selected_body_id(), Some("g2"));
        apply_focus_action(&mut model, OpsFocusAction::Step(-1));
        assert_eq!(model.selected_body_id(), Some("g1"));

        apply_focus_action(&mut model, OpsFocusAction::SetFilter(OpsFocusFilter::Active));
        assert_eq!(model.sector_filter(), SectorFilter::Running);
        assert_eq!(model.selected_body_id(), Some("g2"));

        assert_eq!(
            apply_focus_action(
                &mut model,
                OpsFocusAction::ApproveProposal {
                    goal_id: "g1".into(),
                    proposal_id: "42".into(),
                }
            ),
            vec![OpsEvent::ApproveProposal {
                body_id: "g1".into(),
                proposal_id: 42,
            }]
        );
        assert_eq!(
            apply_focus_action(
                &mut model,
                OpsFocusAction::AllowApproval {
                    goal_id: "g2".into(),
                    approval_id: "ap-1".into(),
                }
            ),
            vec![OpsEvent::AnswerApproval {
                approval_id: "ap-1".into(),
                allow: true,
            }]
        );
        assert_eq!(
            apply_focus_action(
                &mut model,
                OpsFocusAction::DenyApproval {
                    goal_id: "g2".into(),
                    approval_id: "ap-1".into(),
                }
            ),
            vec![OpsEvent::AnswerApproval {
                approval_id: "ap-1".into(),
                allow: false,
            }]
        );
        assert_eq!(
            apply_focus_action(&mut model, OpsFocusAction::OpenGoal("g1".into())),
            vec![OpsEvent::SelectGoal("g1".into())]
        );
        assert_eq!(
            apply_focus_action(&mut model, OpsFocusAction::OpenSession("s1".into())),
            vec![OpsEvent::OpenSession("s1".into())]
        );
        assert_eq!(
            apply_focus_action(&mut model, OpsFocusAction::OpenDrawer),
            vec![OpsEvent::OpenDrawer]
        );

        let evs = apply_focus_action(&mut model, OpsFocusAction::ToggleView);
        assert_eq!(model.focus_sector(), None);
        assert_eq!(evs, vec![OpsEvent::FocusSector(None)]);
    }

    #[test]
    fn focused_scaling_and_tactical_connector_geometry() {
        assert!((goal_marker_scale(true, true, false, false) - 1.65).abs() < 1e-6);
        assert!((goal_marker_scale(true, false, false, false) - 0.7).abs() < 1e-6);
        assert!((goal_marker_scale(false, false, true, false) - 1.35).abs() < 1e-6);

        let pts = tactical_connector_points(420.0, 300.0, 24.0, 1112.0, 92.0)
            .expect("connector when card is right of reticle");
        assert!((f32::from(pts[0].x) - 448.0).abs() < 1e-4);
        assert!((f32::from(pts[0].y) - 300.0).abs() < 1e-4);
        assert!((f32::from(pts[3].x) - 1112.0).abs() < 1e-4);
        assert!((f32::from(pts[3].y) - 92.0).abs() < 1e-4);

        assert!(tactical_connector_points(1100.0, 300.0, 24.0, 1112.0, 92.0).is_none());
    }

    #[test]
    fn zoom_controls_stay_in_corner_below_docked_card() {
        assert_eq!(zoom_controls_right_px(false), PANEL_MARGIN_PX);
        assert_eq!(zoom_controls_right_px(true), PANEL_MARGIN_PX);
        // Zoom row (bottom 16 px + ~26 px tall) fits inside the reserve kept under the card.
        assert!(FOCUS_CARD_BOTTOM_RESERVE_PX >= 16.0 + 26.0 + 8.0);
    }

    fn quick_chat_model() -> OpsModel {
        let mut model = OpsModel::default();
        model.apply(OpsCommand::SetData {
            bodies: vec![
                CosmicBody {
                    id: "goal-1".into(),
                    title: "Goal 1".into(),
                    sector: "Relie".into(),
                    moons: vec![
                        crate::ops_model::CosmicMoon { id: "sess-a".into(), ..Default::default() },
                        crate::ops_model::CosmicMoon { id: "sess-b".into(), running: true, ..Default::default() },
                    ],
                    ..Default::default()
                },
                CosmicBody {
                    id: "goal-2".into(),
                    title: "Goal 2".into(),
                    sector: "Relie".into(),
                    ..Default::default()
                },
            ],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: true,
        });
        model.apply(OpsCommand::Resize { width: 1400.0, height: 860.0 });
        model
    }

    #[test]
    fn n_key_opens_quick_chat_on_best_session_or_goal() {
        assert!(ops_command_for_key("n", false, false).is_none());
        assert!(ops_command_for_key("n", true, true).is_none());
        assert!(matches!(ops_command_for_key("N", false, true), Some(OpsCommand::QuickChat)));

        let mut model = quick_chat_model();
        apply_focus_action(&mut model, OpsFocusAction::FocusSector("Relie".into()));
        assert_eq!(model.selected_body_id(), Some("goal-1"));
        // Running session beats an idle one.
        assert_eq!(model.apply(OpsCommand::QuickChat), vec![OpsEvent::QuickChat("sess-b".into())]);
        // A goal without sessions opens a new chat on the goal itself.
        apply_focus_action(&mut model, OpsFocusAction::Step(1));
        assert_eq!(model.apply(OpsCommand::QuickChat), vec![OpsEvent::QuickChat("goal-2".into())]);

        assert_eq!(
            apply_focus_action(&mut model, OpsFocusAction::QuickChat("sess-a".into())),
            vec![OpsEvent::QuickChat("sess-a".into())]
        );
        assert!(apply_focus_action(&mut model, OpsFocusAction::QuickChat(String::new())).is_empty());
    }

    #[test]
    fn s_key_opens_last_session_or_falls_back_to_goal() {
        let mut model = quick_chat_model();
        apply_focus_action(&mut model, OpsFocusAction::FocusSector("Relie".into()));
        assert_eq!(model.selected_body_id(), Some("goal-1"));
        // Goal with sessions opens the preferred/last session directly.
        assert_eq!(
            model.apply(OpsCommand::OpenLastSession),
            vec![OpsEvent::OpenSession("sess-b".into())]
        );
        // Goal without sessions falls back to opening the goal itself.
        apply_focus_action(&mut model, OpsFocusAction::Step(1));
        assert_eq!(
            model.apply(OpsCommand::OpenLastSession),
            vec![OpsEvent::SelectGoal("goal-2".into())]
        );
    }

    #[test]
    fn quick_chat_ids_round_trip_console_targets() {
        assert_eq!(quick_chat_ops_id(&ConsoleTarget::Session("sess-1".into())), Some("sess-1".into()));
        assert_eq!(quick_chat_ops_id(&ConsoleTarget::Goal(66)), Some("goal-66".into()));
        assert_eq!(quick_chat_ops_id(&ConsoleTarget::Setup), None);
    }

    #[test]
    fn quick_chat_column_is_wider_and_runs_to_the_zoom_reserve() {
        let mut model = quick_chat_model();
        assert!(focus_column_layout(&model, true).is_none());
        apply_focus_action(&mut model, OpsFocusAction::FocusSector("Relie".into()));
        // Settle camera glide so the wheel sits in its compact left-side position.
        for _ in 0..400 {
            if !model.tick_glide(0.016) {
                break;
            }
        }
        let card = focus_column_layout(&model, false).unwrap();
        assert!(
            card.width >= OPS_FOCUS_CARD_MIN_WIDTH && card.width <= OPS_FOCUS_CARD_MAX_WIDTH,
            "responsive panel width out of range: {}",
            card.width
        );
        assert!(
            card.width >= 600.0,
            "right panel should get generous width on 1400px viewport, got {}",
            card.width
        );
        assert!(card.height.is_none());

        let chat = focus_column_layout(&model, true).unwrap();
        assert_eq!(chat.width, card.width);
        let h = chat.height.unwrap();
        assert!(h >= OPS_QUICK_CHAT_MIN_HEIGHT + 200.0);
        // Inside the viewport, below the top sector HUD pill and above the zoom controls.
        assert!(chat.top >= FOCUS_CARD_TOP_RESERVE_PX - 0.5);
        assert!(chat.top + h <= 860.0 - FOCUS_CARD_BOTTOM_RESERVE_PX + 0.5);
        assert!(chat.left + chat.width <= 1400.0);
        assert_eq!(focus_card_origin(&model, true), Some((chat.left, chat.top)));
    }

    #[test]
    fn goal_running_size_boost_scales_with_running_sessions_and_caps() {
        assert!((goal_running_size_boost(0) - 1.0).abs() < 1e-6);
        assert!(goal_running_size_boost(1) > goal_running_size_boost(0));
        assert!(goal_running_size_boost(2) > goal_running_size_boost(1));
        assert_eq!(goal_running_size_boost(4), goal_running_size_boost(10));
    }

    #[test]
    fn focus_column_layout_is_stable_during_glide_and_fits_compact_viewport() {
        let mut model = quick_chat_model();
        model.apply(OpsCommand::Resize {
            width: 1280.0,
            height: 720.0,
        });
        apply_focus_action(&mut model, OpsFocusAction::FocusSector("Relie".into()));
        // Capture layout immediately on entry (mid-glide) and after settling.
        let initial = focus_column_layout(&model, false).unwrap();
        for _ in 0..400 {
            if !model.tick_glide(0.016) {
                break;
            }
            let mid = focus_column_layout(&model, false).unwrap();
            assert_eq!(mid, initial, "focus card must not jitter or resize while gliding");
        }
        let settled = focus_column_layout(&model, false).unwrap();
        assert_eq!(settled, initial);
        assert!(settled.top >= FOCUS_CARD_TOP_RESERVE_PX - 0.5);
        assert!(
            settled.top + settled.max_height <= 720.0 - FOCUS_CARD_BOTTOM_RESERVE_PX + 0.5,
            "card max_height overflows bottom reserve: {} + {} > {}",
            settled.top,
            settled.max_height,
            720.0 - FOCUS_CARD_BOTTOM_RESERVE_PX
        );
    }
}
