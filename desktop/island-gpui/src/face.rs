//! Native port of `ui/components/bars/RobotFace.tsx`: the same 7 modes, palette and per-mode targets,
//! eased every frame (`cur += (target - cur) * k`) so nothing snaps. Drawn with GPUI quads (no SVG).
//!
//! Animation is demand-driven: `FaceAnim::step` reports whether another frame is needed, and the view only
//! calls `window.request_animation_frame()` while that is true, so an idle, settled face costs no GPU time.

use gpui::{div, prelude::*, px, rgb, Hsla, Pixels};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Mirrors `FaceMode` in RobotFace.tsx (same lowercase names on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FaceMode {
    #[default]
    Idle,
    Listening,
    Thinking,
    Speaking,
    Alert,
    Happy,
    Worried,
}

impl FaceMode {
    pub const ALL: [FaceMode; 7] = [
        FaceMode::Idle,
        FaceMode::Listening,
        FaceMode::Thinking,
        FaceMode::Speaking,
        FaceMode::Alert,
        FaceMode::Happy,
        FaceMode::Worried,
    ];

    /// `(glow, eye, core)` as 0xRRGGBB, the PALETTE table of RobotFace.tsx.
    pub const fn palette(self) -> (u32, u32, u32) {
        match self {
            FaceMode::Idle => (0x38BDF8, 0xBAE6FD, 0x0EA5E9),
            FaceMode::Listening => (0x60A5FA, 0xDBEAFE, 0x3B82F6),
            FaceMode::Thinking => (0x818CF8, 0xC7D2FE, 0x6366F1),
            FaceMode::Speaking => (0x22D3EE, 0xCFFAFE, 0x06B6D4),
            FaceMode::Alert => (0xFBBF24, 0xFDE68A, 0xD97706),
            FaceMode::Happy => (0x34D399, 0xA7F3D0, 0x10B981),
            FaceMode::Worried => (0xFB923C, 0xFED7AA, 0xEA580C),
        }
    }

    /// Modes that move on their own (pulsing glow, mouth flap) and so need frames even when eased.
    pub const fn is_animated(self) -> bool {
        matches!(self, FaceMode::Listening | FaceMode::Thinking | FaceMode::Speaking | FaceMode::Alert)
    }
}

/// Animated face parameters, all roughly in -1..1.2 like the TSX `Targets`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Targets {
    pub eye_open: f32,
    pub gaze_x: f32,
    pub gaze_y: f32,
    pub mouth: f32,
    pub smile: f32,
    pub brow: f32,
    pub glow: f32,
    pub pupil: f32,
}

impl Targets {
    pub const REST: Targets =
        Targets { eye_open: 1.0, gaze_x: 0.0, gaze_y: 0.0, mouth: 0.04, smile: 0.25, brow: 0.0, glow: 0.25, pupil: 1.0 };

    fn fields(&self) -> [f32; 8] {
        [self.eye_open, self.gaze_x, self.gaze_y, self.mouth, self.smile, self.brow, self.glow, self.pupil]
    }

    fn fields_mut(&mut self) -> [&mut f32; 8] {
        [
            &mut self.eye_open,
            &mut self.gaze_x,
            &mut self.gaze_y,
            &mut self.mouth,
            &mut self.smile,
            &mut self.brow,
            &mut self.glow,
            &mut self.pupil,
        ]
    }

    /// Largest absolute difference between two poses.
    pub fn distance(&self, other: &Targets) -> f32 {
        self.fields().iter().zip(other.fields()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
    }
}

/// Target pose for `mode` at time `t` seconds with audio `level` (0..1) and cursor direction (-1..1),
/// a line-by-line port of `targetsFor` in RobotFace.tsx. The TSX random mouth jitter is replaced by a
/// fast detuned sine so the output is deterministic (and testable).
pub fn targets_for(mode: FaceMode, level: f32, t: f32, cursor: (f32, f32)) -> Targets {
    let level = level.clamp(0.0, 1.0);
    let base = Targets { gaze_x: cursor.0 * 0.8, gaze_y: cursor.1 * 0.6, ..Targets::REST };
    match mode {
        FaceMode::Idle => base,
        FaceMode::Listening => Targets {
            eye_open: 1.12,
            brow: 0.3 + level * 0.55,
            pupil: 1.0 + level * 0.35,
            glow: 0.45 + level * 0.45,
            smile: 0.15,
            ..base
        },
        FaceMode::Thinking => Targets {
            gaze_x: 0.65,
            gaze_y: -0.7,
            eye_open: 0.82,
            smile: 0.0,
            brow: 0.18,
            glow: 0.3 + 0.12 * (t * 4.0).sin(),
            ..base
        },
        FaceMode::Speaking => {
            let flap = if level > 0.02 {
                level
            } else {
                (0.45 * (t * 13.0).sin().abs() * (0.6 + 0.4 * (t * 3.7).sin()) + 0.04 * (t * 37.0).sin()).max(0.0)
            };
            Targets { mouth: 0.14 + flap.min(1.0) * 0.86, smile: 0.2, glow: 0.4 + flap * 0.35, ..base }
        }
        FaceMode::Alert => Targets {
            eye_open: 1.2,
            gaze_x: -0.8,
            gaze_y: 0.1,
            brow: 0.55,
            mouth: 0.22,
            smile: 0.0,
            glow: 0.55 + 0.35 * (t * 6.0).sin().abs(),
            ..base
        },
        FaceMode::Happy => Targets { eye_open: 0.35, smile: 0.9, mouth: 0.12, glow: 0.6, gaze_y: 0.0, ..base },
        FaceMode::Worried => Targets { brow: -0.65, smile: -0.5, eye_open: 0.92, glow: 0.4, ..base },
    }
}

/// Below this the pose counts as settled and frames stop.
const SETTLE_EPS: f32 = 0.004;
/// Easing rate per second (frame-rate independent version of the TSX per-frame `k`).
const EASE_RATE: f32 = 12.0;
const BLINK: Duration = Duration::from_millis(140);
const BLINK_EVERY: Duration = Duration::from_millis(4200);

/// Per-window face animation state.
#[derive(Debug, Clone)]
pub struct FaceAnim {
    pub cur: Targets,
    started: Instant,
    last: Option<Instant>,
    blink_until: Option<Instant>,
    next_blink: Instant,
    blinks: u32,
}

impl FaceAnim {
    pub fn new(now: Instant) -> Self {
        Self { cur: Targets::REST, started: now, last: None, blink_until: None, next_blink: now + BLINK_EVERY, blinks: 0 }
    }

    /// Advances one frame. Returns true while another frame is needed (still easing, animated mode, blinking).
    pub fn step(&mut self, mode: FaceMode, level: f32, cursor: (f32, f32), now: Instant) -> bool {
        let dt = self.last.map_or(1.0 / 60.0, |l| now.saturating_duration_since(l).as_secs_f32()).min(0.1);
        self.last = Some(now);
        let t = now.saturating_duration_since(self.started).as_secs_f32();
        let target = targets_for(mode, level, t, cursor);
        let k = 1.0 - (-EASE_RATE * dt).exp();
        for (c, tv) in self.cur.fields_mut().into_iter().zip(target.fields()) {
            *c += (tv - *c) * k;
        }
        if self.blink_until.is_none() && now >= self.next_blink && mode != FaceMode::Happy {
            self.blink_until = Some(now + BLINK);
            self.blinks += 1;
            // Irregular cadence (every 4th blink comes sooner) so it doesn't look mechanical.
            let jitter = if self.blinks.is_multiple_of(4) { Duration::from_millis(1500) } else { Duration::ZERO };
            self.next_blink = now + BLINK_EVERY - jitter;
        }
        if self.blink_until.is_some_and(|b| now >= b) {
            self.blink_until = None;
        }
        mode.is_animated() || self.blink_until.is_some() || self.cur.distance(&target) > SETTLE_EPS
    }

    pub fn is_blinking(&self) -> bool {
        self.blink_until.is_some()
    }

    /// When the next idle blink is due: the view sleeps until then instead of rendering every frame.
    pub fn next_blink(&self) -> Instant {
        self.next_blink
    }
}

fn color(hex: u32, alpha: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = alpha.clamp(0.0, 1.0);
    c
}

/// Draws the face at `size` logical pixels from the current animated pose.
/// Geometry is laid out on a 100x100 grid and scaled, like the SVG viewBox of the TSX version.
pub fn render_face(anim: &FaceAnim, mode: FaceMode, size: f32) -> impl IntoElement {
    let u = |v: f32| -> Pixels { px(v * size / 100.0) };
    let p = anim.cur;
    let (glow, eye, core) = mode.palette();
    let blink = if anim.is_blinking() { 0.08 } else { 1.0 };
    let happy = mode == FaceMode::Happy;

    let eye_w = 11.0 * p.pupil.clamp(0.7, 1.5);
    let eye_h = if happy { 3.5 } else { (13.0 * p.eye_open * blink).max(1.5) };
    let eye_cy = 45.0 + p.gaze_y * 4.0;
    let gx = p.gaze_x * 5.0;
    let brow_y = 31.0 - p.brow * 4.0;
    let mouth_w = (16.0 + p.smile * 8.0).max(8.0);
    let mouth_h = 2.5 + p.mouth * 11.0;
    // A frown sits a little higher, a smile a little lower.
    let mouth_y = 68.0 + p.smile * 2.0 - mouth_h / 2.0;

    let eye_el = |cx: f32| {
        div()
            .absolute()
            .left(u(cx + gx - eye_w / 2.0))
            .top(u(eye_cy - eye_h / 2.0))
            .w(u(eye_w))
            .h(u(eye_h))
            .rounded(u(eye_w.min(eye_h) / 2.0))
            .bg(color(eye, 1.0))
    };
    let brow_el = |cx: f32, tilt: f32| {
        div()
            .absolute()
            .left(u(cx + gx * 0.5 - 6.0))
            .top(u(brow_y + tilt))
            .w(u(12.0))
            .h(u(2.4))
            .rounded(u(1.2))
            .bg(color(eye, 0.75))
    };
    // Worried brows slant (inner ends up); approximated by offsetting each brow vertically.
    let slant = (-p.brow).max(0.0) * 2.0;

    div()
        .relative()
        .size(u(100.0))
        // Halo
        .child(div().absolute().left(u(2.0)).top(u(4.0)).size(u(96.0)).rounded_full().bg(color(glow, p.glow * 0.35)))
        // Antenna
        .child(div().absolute().left(u(48.5)).top(u(6.0)).w(u(3.0)).h(u(9.0)).bg(color(0x334155, 1.0)))
        .child(div().absolute().left(u(45.0)).top(u(2.0)).size(u(10.0)).rounded_full().bg(color(core, 0.6 + p.glow * 0.4)))
        // Head
        .child(
            div()
                .absolute()
                .left(u(10.0))
                .top(u(14.0))
                .w(u(80.0))
                .h(u(72.0))
                .rounded(u(26.0))
                .bg(color(0x0F172A, 0.96))
                .border(u(2.0))
                .border_color(color(glow, 0.35 + p.glow * 0.6)),
        )
        // Visor
        .child(div().absolute().left(u(18.0)).top(u(28.0)).w(u(64.0)).h(u(32.0)).rounded(u(14.0)).bg(color(0x020617, 1.0)))
        .child(brow_el(36.0, slant))
        .child(brow_el(64.0, slant))
        .child(eye_el(36.0))
        .child(eye_el(64.0))
        // Mouth
        .child(
            div()
                .absolute()
                .left(u(50.0 - mouth_w / 2.0))
                .top(u(mouth_y))
                .w(u(mouth_w))
                .h(u(mouth_h))
                .rounded(u(mouth_h.min(mouth_w) / 2.0))
                .bg(color(core, 0.9)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_matches_robotface_tsx() {
        assert_eq!(FaceMode::Idle.palette(), (0x38BDF8, 0xBAE6FD, 0x0EA5E9));
        assert_eq!(FaceMode::Worried.palette(), (0xFB923C, 0xFED7AA, 0xEA580C));
        // All 7 modes have distinct glow colors.
        let mut glows: Vec<u32> = FaceMode::ALL.iter().map(|m| m.palette().0).collect();
        glows.dedup();
        assert_eq!(glows.len(), 7);
    }

    #[test]
    fn modes_use_tsx_wire_names() {
        assert_eq!(serde_json::to_string(&FaceMode::Listening).unwrap(), "\"listening\"");
        assert_eq!(serde_json::from_str::<FaceMode>("\"worried\"").unwrap(), FaceMode::Worried);
    }

    #[test]
    fn idle_follows_cursor_with_rest_pose() {
        let t = targets_for(FaceMode::Idle, 0.9, 1.0, (1.0, -1.0));
        assert_eq!((t.gaze_x, t.gaze_y), (0.8, -0.6));
        assert_eq!(t.mouth, Targets::REST.mouth);
    }

    #[test]
    fn listening_reacts_to_level() {
        let quiet = targets_for(FaceMode::Listening, 0.0, 0.0, (0.0, 0.0));
        let loud = targets_for(FaceMode::Listening, 1.0, 0.0, (0.0, 0.0));
        assert!(loud.glow > quiet.glow && loud.pupil > quiet.pupil && loud.brow > quiet.brow);
        // Level is clamped.
        assert_eq!(targets_for(FaceMode::Listening, 5.0, 0.0, (0.0, 0.0)), loud);
    }

    #[test]
    fn speaking_flaps_without_level_and_stays_in_range() {
        let mouths: Vec<f32> =
            (0..200).map(|i| targets_for(FaceMode::Speaking, 0.0, i as f32 * 0.013, (0.0, 0.0)).mouth).collect();
        let (lo, hi) = mouths.iter().fold((f32::MAX, f32::MIN), |(a, b), &m| (a.min(m), b.max(m)));
        assert!(lo >= 0.14 - 1e-6 && hi <= 1.0 + 1e-6, "{lo}..{hi}");
        assert!(hi - lo > 0.2, "mouth should visibly move");
    }

    #[test]
    fn happy_and_worried_poses() {
        let h = targets_for(FaceMode::Happy, 0.0, 0.0, (0.0, 0.0));
        let w = targets_for(FaceMode::Worried, 0.0, 0.0, (0.0, 0.0));
        assert!(h.smile > 0.8 && h.eye_open < 0.5);
        assert!(w.smile < 0.0 && w.brow < 0.0);
    }

    #[test]
    fn easing_converges_and_idle_stops_requesting_frames() {
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        let mut now = t0;
        // Jump to happy, then come back to idle; within ~2s idle must settle (before the first blink).
        for _ in 0..30 {
            now += Duration::from_millis(16);
            anim.step(FaceMode::Happy, 0.0, (0.0, 0.0), now);
        }
        assert!(anim.cur.smile > 0.5);
        let mut needs_frame = true;
        for _ in 0..120 {
            now += Duration::from_millis(16);
            needs_frame = anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), now);
        }
        assert!(!needs_frame, "settled idle face must not keep the GPU busy");
        assert!(anim.cur.distance(&Targets::REST) < 0.01);
    }

    #[test]
    fn animated_modes_always_request_frames() {
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        assert!(anim.step(FaceMode::Thinking, 0.0, (0.0, 0.0), t0 + Duration::from_secs(10)));
    }

    #[test]
    fn idle_blinks_periodically() {
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        let due = anim.next_blink();
        assert!(anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), due), "blink needs frames");
        assert!(anim.is_blinking());
        anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), due + BLINK + Duration::from_millis(1));
        assert!(!anim.is_blinking());
        assert!(anim.next_blink() > due);
    }
}
