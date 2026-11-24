//! Native GPUI 2D operations radar view (`OpsView`), ported from `ui/components/canvas/OpsRadar2D.tsx`.
//!
//! Renders the full [`ops_ground`] background (ocean/land raster, coastlines, circuit sparkles,
//! 3-step tactical grid, radial fade, and 20s expanding center pulse wave), sector scopes (outer
//! bezel with 5°/10°/30° ticks, dashed working ring, range rings, crosshair with open center and
//! cardinal/diagonal notches, rotating radar sweep), goal markers with halos, ripples, and
//! spinning hexagonal beam emitters, `>_` session markers with curved dotted links, and the intake
//! pad + sector/hub HUD overlays.

use crate::ops_ground::{self, paint_ground, paint_wave, wave_radius, Ground, GroundView};
use crate::ops_model::{
    ago, status_color, status_of, zone_tint, CosmicBody, OpsCommand, OpsEvent, OpsModel,
    PlacedSession, Side, Status, Zone, DONE_GREEN, NEED_AMBER, OPEN_SLATE, RUN_BLUE,
    SCOPE_R_IDLE, SCOPE_R_NOW, SCOPE_R_RUN, WAVE_DONE, WAVE_RUN,
};
use crate::win32;
use async_channel::{Receiver, Sender};
use gpui::{
    canvas, div, fill, point, prelude::*, px, rgb, Bounds, ClickEvent, Context, FocusHandle,
    FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, RenderImage, Rgba, ScrollWheelEvent, SharedString, Task, Window,
};
use std::f32::consts::{PI, SQRT_2};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BEZEL: f32 = 0.075;
const SWEEP_R: f32 = SCOPE_R_IDLE as f32 + 0.04;
const BEAM_BASE: f32 = 0.075;
const OPS_FRAME: Duration = Duration::from_millis(33);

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

fn stroke_circle(window: &mut Window, cx: f32, cy: f32, r: f32, width_px: f32, color: Rgba) {
    if r <= 0.0 || color.a <= 0.002 {
        return;
    }
    let mut pb = PathBuilder::stroke(px(width_px.max(0.5)));
    append_circle(&mut pb, cx, cy, r);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn fill_circle(window: &mut Window, cx: f32, cy: f32, r: f32, color: Rgba) {
    if r <= 0.0 || color.a <= 0.002 {
        return;
    }
    let mut pb = PathBuilder::fill();
    append_circle(&mut pb, cx, cy, r);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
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
                    if view.visible || gliding {
                        cx.notify();
                    }
                })
                .is_ok();
            if !ok {
                break;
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
            _tasks: vec![command_loop, ticker],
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
                window.remove_window();
                if self.quit_app_on_close {
                    cx.quit();
                }
                return;
            }
            other => {
                let evs = self.model.apply(other);
                self.emit_all(evs);
                let needed_r = self.model.ground_r() as f32;
                if (needed_r - self.ground.radius).abs() > 0.5 && needed_r > self.ground.radius {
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

    fn paint_scene(&self, window: &mut Window, bounds: Bounds<Pixels>) {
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

        // 2. 20s expanding center pulse wave.
        let r = wave_radius(elapsed, self.ground.radius);
        let strength = if self.model.any_running() { 1.0 } else { 0.45 };
        paint_wave(window, bounds, &view, r, self.ground.radius, strength);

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

        // 6. Goal markers (halo, ripples, core/ring, spinning beam emitter, lock frame).
        let positions = self.model.body_positions();
        let hover_body = self.model.hover_body_id();
        for z in self.model.zones() {
            let dim = self.model.is_dim(&z.name);
            for b in &z.bodies {
                let Some(&[bx, _, bz]) = positions.get(&b.id) else {
                    continue;
                };
                let hovered = hover_body.is_some_and(|id| id == b.id);
                self.paint_goal_marker(
                    window,
                    origin,
                    &view,
                    ppu,
                    b,
                    bx as f32,
                    bz as f32,
                    hovered,
                    dim,
                    elapsed,
                );
            }
        }

        // 7. Focused session `>_` markers + curved dotted links.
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

        // Crosshair with open center + cardinal/diagonal notches.
        let cross_c = rgba_u32(ring_hex, op(0.13, 0.28));
        let mut cross_pb = PathBuilder::stroke(px(1.0));
        let mut notch_pb = PathBuilder::stroke(px(1.0));
        let seg = |pb: &mut PathBuilder, a: f32, r0: f32, r1: f32| {
            let (ca, sa) = (a.cos(), a.sin());
            pb.move_to(point(px(cx + ca * r0 * ppu), px(cy + sa * r0 * ppu)));
            pb.line_to(point(px(cx + ca * r1 * ppu), px(cy + sa * r1 * ppu)));
        };
        for q in 0..4 {
            let a = (q as f32) * (PI * 0.5);
            seg(&mut cross_pb, a, 0.07, r_now - 0.07);
            seg(&mut cross_pb, a, r_now + 0.05, r_idle + BEZEL);
            seg(&mut notch_pb, a, r_now - 0.055, r_now + 0.035);
            let d = a + PI * 0.25;
            seg(&mut notch_pb, d, r_run - 0.045, r_run + 0.045);
            seg(&mut notch_pb, d, r_idle - 0.06, r_idle);
        }
        if let Ok(path) = cross_pb.build() {
            window.paint_path(path, cross_c);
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

        // Outer bezel ring + 72 radial ticks (every 5°, major at 30°, medium at 10°).
        stroke_circle(
            window,
            cx,
            cy,
            (r_idle + BEZEL) * ppu,
            1.0,
            rgba_u32(ring_hex, op(0.12, 0.3)),
        );
        let mut tick_pb = PathBuilder::stroke(px(1.0));
        for deg in (0..360).step_by(5) {
            let a = (deg as f32).to_radians();
            let r0 = if deg % 30 == 0 {
                r_idle
            } else if deg % 10 == 0 {
                r_idle + BEZEL * 0.45
            } else {
                r_idle + BEZEL * 0.7
            };
            seg(&mut tick_pb, a, r0, r_idle + BEZEL);
        }
        if let Ok(path) = tick_pb.build() {
            window.paint_path(path, rgba_u32(ring_hex, op(0.2, 0.45)));
        }

        // Rotating radar sweep.
        if !dim && !quiet {
            let speed = if zone.working > 0 { 1.4_f32 } else { 0.5_f32 };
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

        // Focused outer highlight ring.
        if focused {
            stroke_circle(
                window,
                cx,
                cy,
                (r_idle + 0.19) * ppu,
                (0.02 * ppu).max(1.2),
                rgba_u32(lighten_rgb(RUN_BLUE, 1.8), 0.85),
            );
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
        let center = world_to_screen(0.0, self.model.intake_y() as f32, view, origin, ppu);
        let cx = f32::from(center.x);
        let cy = f32::from(center.y);
        let color = if has {
            lighten_rgb(NEED_AMBER, 1.6)
        } else {
            OPEN_SLATE
        };

        if has {
            paint_ripple(window, cx, cy, 0.16 * ppu, 2.2, 3.0, 0.0, elapsed, NEED_AMBER);
        }
        stroke_circle(
            window,
            cx,
            cy,
            0.17 * ppu,
            (0.02 * ppu).max(1.0),
            rgba_u32(color, if has { 0.9 } else { 0.4 }),
        );
        let half = (0.266 * SQRT_2 * 0.5) * ppu;
        let mut rect_pb = PathBuilder::stroke(px((0.012 * ppu).max(0.8)));
        rect_pb.move_to(point(px(cx - half), px(cy - half)));
        rect_pb.line_to(point(px(cx + half), px(cy - half)));
        rect_pb.line_to(point(px(cx + half), px(cy + half)));
        rect_pb.line_to(point(px(cx - half), px(cy + half)));
        rect_pb.close();
        if let Ok(path) = rect_pb.build() {
            window.paint_path(path, rgba_u32(color, if has { 0.6 } else { 0.25 }));
        }
    }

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
        dim: bool,
        elapsed: f32,
    ) {
        let status = status_of(body);
        let color = status_color(status, body.wave);
        let run_color = if body.wave { WAVE_RUN } else { RUN_BLUE };
        let done_color = if body.wave { WAVE_DONE } else { DONE_GREEN };
        let s = match status {
            Status::Now => 0.055_f32,
            Status::Open => 0.045_f32,
            _ => 0.05_f32,
        };
        let hot = hover || body.locked;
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
                let p = 0.5 + 0.5 * (elapsed * 2.2).sin();
                base_strength * (0.5 + 0.5 * p)
            } else {
                base_strength
            };
            paint_halo(window, cx, cy, halo_r * ppu, color, strength);

            if body.running {
                paint_ripple(window, cx, cy, BEAM_BASE * ppu, 2.6, 2.2, 0.0, elapsed, run_color);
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
                let delay = if body.running { 1.1 } else { 0.0 };
                paint_ripple(window, cx, cy, s * 1.6 * ppu, 3.4, 2.6, delay, elapsed, NEED_AMBER);
            }
            if status == Status::Done {
                paint_ripple(window, cx, cy, s * 1.5 * ppu, 2.4, 2.6, 0.0, elapsed, done_color);
            }
        }

        // Core marker + outer ring.
        let scale = if hot { 1.35_f32 } else { 1.0_f32 };
        let r_px = s * scale * ppu;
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

        // Locked square frame.
        if body.locked {
            let half = s * 2.32 * ppu;
            let mut pb = PathBuilder::stroke(px((s * 0.15 * ppu).max(1.0)));
            pb.move_to(point(px(cx - half), px(cy - half)));
            pb.line_to(point(px(cx + half), px(cy - half)));
            pb.line_to(point(px(cx + half), px(cy + half)));
            pb.line_to(point(px(cx - half), px(cy + half)));
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgba_u32(0xFFFFFF, 0.92));
            }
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
        let pulse = 0.5 + 0.5 * (elapsed * (PI * 2.0 / 1.25)).sin();
        paint_halo(window, cx, cy, b * 3.2, hex_color, 0.45 + 0.45 * pulse);

        // Spinning hexagon + outer arc (7.85s period).
        let rot = elapsed * (PI * 2.0 / 7.85);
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
            1.0 + 0.06 * (elapsed * (PI * 2.0 / 1.8)).sin()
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

        let blink_on = !m.running || ((elapsed * 1.8).fract() < 0.6);
        if blink_on {
            let mut cur_pb = PathBuilder::stroke(px(stroke_w));
            cur_pb.move_to(point(px(cx + 0.004 * s), px(cy + 0.024 * s)));
            cur_pb.line_to(point(px(cx + 0.038 * s), px(cy + 0.024 * s)));
            if let Ok(path) = cur_pb.build() {
                window.paint_path(path, rgba_u32(core_c, 0.95));
            }
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if (ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt && ev.keystroke.key.eq_ignore_ascii_case("b"))
            || (!ev.keystroke.modifiers.control
                && !ev.keystroke.modifiers.alt
                && !ev.keystroke.modifiers.platform
                && ev.keystroke.key.eq_ignore_ascii_case("b"))
        {
            self.emit(OpsEvent::OpenDrawer);
            return;
        }
        match ev.keystroke.key.as_str() {
            "+" | "=" => {
                let evs = self.model.apply(OpsCommand::ZoomIn);
                self.emit_all(evs);
                cx.notify();
            }
            "-" | "_" => {
                let evs = self.model.apply(OpsCommand::ZoomOut);
                self.emit_all(evs);
                cx.notify();
            }
            "0" => {
                let evs = self.model.apply(OpsCommand::ResetView);
                self.emit_all(evs);
                cx.notify();
            }
            "escape" => {
                if self.model.focus_sector().is_some() {
                    let evs = self.model.apply(OpsCommand::ResetView);
                    self.emit_all(evs);
                    cx.notify();
                } else {
                    self.set_visible(false, window, cx);
                }
            }
            _ => {}
        }
    }

    fn zone_pills(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement> {
        let mut out = Vec::new();
        let focus = self.model.focus_sector();
        let hover = self.model.hover_sector();
        let parked = self.model.parked();
        for z in self.model.zones() {
            let (sx, sy) = self.model.world_to_screen(z.cx, z.cz + SCOPE_R_IDLE + 0.28);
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
                            .when(!parked, |d| d.cursor_pointer())
                            .child(div().size(px(6.0)).rounded_full().bg(rgb(tint)))
                            .child(z.name.clone())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _: &ClickEvent, _w, cx| {
                                if view.model.parked() {
                                    return;
                                }
                                let next = if focused { None } else { Some(name.clone()) };
                                let evs = view.model.apply(OpsCommand::SetFocusSector(next.clone()));
                                view.emit_all(evs);
                                view.emit(OpsEvent::FocusSector(next));
                                cx.notify();
                            })),
                    ),
            );
        }
        out
    }

    fn side_hubs(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement> {
        let mut out = Vec::new();
        let Some(_fz) = self.model.focused_zone() else {
            return out;
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let hub = self.model.side_hub();
        let hover_id = self.model.hover_body_id();
        let parked = self.model.parked();

        for (side, list) in [(Side::Left, &hub.left), (Side::Right, &hub.right)] {
            if list.is_empty() {
                continue;
            }
            let mut col = div()
                .absolute()
                .top(px(72.0))
                .when(side == Side::Left, |d| d.left(px(18.0)).items_start())
                .when(side == Side::Right, |d| d.right(px(18.0)).items_end())
                .flex()
                .flex_col()
                .gap(px(5.0))
                .max_w(px(230.0));
            for b in list {
                let st = status_of(b);
                let col_hex = status_color(st, b.wave);
                let hot = hover_id.is_some_and(|id| id == b.id) || b.locked;
                let id = b.id.clone();
                let mut row = div()
                    .id(SharedString::from(format!("hub-{}", b.id)))
                    .max_w(px(220.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(rgba_u32(col_hex, if hot { 0.85 } else { 0.45 }))
                    .bg(rgba_u32(0x020617, if hot { 0.92 } else { 0.78 }))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .text_color(rgb(0xF1F5F9))
                    .when(!parked, |d| d.cursor_pointer())
                    .child(
                        div()
                            .size(px(6.0))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(col_hex)),
                    )
                    .child(div().truncate().child(b.title.clone()));
                if st == Status::Done {
                    if let Some(done_at) = b.done_at {
                        row = row.child(
                            div()
                                .flex_none()
                                .text_size(px(9.0))
                                .font_family("Cascadia Mono")
                                .text_color(rgba_u32(col_hex, 0.85))
                                .child(ago(done_at, now_ms)),
                        );
                    }
                }
                col = col.child(
                    row.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _: &ClickEvent, _w, cx| {
                            if !view.model.parked() {
                                view.emit(OpsEvent::SelectGoal(id.clone()));
                                cx.notify();
                            }
                        })),
                );
            }
            out.push(col);
        }
        out
    }
}

impl Render for OpsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view_entity = cx.entity().clone();
        let canvas_el = canvas(
            move |bounds, window, cx| {
                let w = f32::from(bounds.size.width) as f64;
                let h = f32::from(bounds.size.height) as f64;
                view_entity.update(cx, |v, _| {
                    let (cur_w, cur_h) = v.model.viewport();
                    if (cur_w - w).abs() > 0.5 || (cur_h - h).abs() > 0.5 {
                        v.model.apply(OpsCommand::Resize { width: w, height: h });
                        window.on_next_frame(|window, _| window.refresh());
                    }
                });
            },
            {
                let view_entity = cx.entity().clone();
                move |bounds, _, window, cx| {
                    view_entity.read(cx).paint_scene(window, bounds);
                }
            },
        )
        .absolute()
        .size_full();

        let (intake_x, intake_y) = self.model.world_to_screen(0.0, self.model.intake_y() + 0.32);
        let unsorted = self.model.unsorted_count();
        let focus_hud = self.model.focus_sector().map(|s| s.to_string());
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
                    view.focus.focus(window);
                    view.model
                        .pointer_down(f32::from(ev.position.x) as f64, f32::from(ev.position.y) as f64);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|view, ev: &MouseMoveEvent, _w, cx| {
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
                    let evs = view
                        .model
                        .pointer_up(f32::from(ev.position.x) as f64, f32::from(ev.position.y) as f64);
                    view.emit_all(evs);
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(|view, ev: &ScrollWheelEvent, _w, cx| {
                let delta = ev.delta.pixel_delta(px(1.0));
                let dy = f32::from(delta.y) as f64;
                if dy.abs() > 0.01 {
                    let evs = view.model.wheel(
                        -dy,
                        f32::from(ev.position.x) as f64,
                        f32::from(ev.position.y) as f64,
                    );
                    view.emit_all(evs);
                    cx.notify();
                }
            }))
            .child(canvas_el)
            .children(self.zone_pills(cx))
            .children(self.side_hubs(cx))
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
                            .when(unsorted > 0 && !self.model.parked(), |d| d.cursor_pointer())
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
                    .right(px(16.0))
                    .bottom(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(Self::zoom_btn("zoom-in", "+", cx, |_| OpsCommand::ZoomIn))
                    .child(Self::zoom_btn("zoom-out", "−", cx, |_| OpsCommand::ZoomOut))
                    .child(Self::zoom_btn("zoom-reset", "⌖", cx, |_| OpsCommand::ResetView)),
            )
    }
}

impl OpsView {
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
}
