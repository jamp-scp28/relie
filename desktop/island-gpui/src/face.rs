//! Native port of `ui/components/bars/RobotFace.tsx`: the same Relie robot SVG (helmet, visor, ear pods,
//! shoulder bust, red brain chest emblem), the same 7 modes, palette, per-mode targets and per-field easing.
//! Each frame [`robot_svg`] writes the same SVG document the TSX writes into the DOM, and [`FaceRaster`]
//! rasterizes it with resvg (the renderer gpui itself uses) into a full-color image. A test checks the
//! static geometry against RobotFace.tsx so the two robots can't drift apart.
//!
//! Animation is demand-driven: `FaceAnim::step` reports whether another frame is needed, and the view only
//! calls `window.request_animation_frame()` while that is true. A settled idle face only redraws its gentle
//! float at ~10 fps (as the TSX does), and an unchanged SVG is never re-rasterized.

use gpui::{div, img, prelude::*, px, ObjectFit, RenderImage, Window};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::sync::Arc;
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
    pub const REST: Targets = Targets {
        eye_open: 1.0,
        gaze_x: 0.0,
        gaze_y: 0.0,
        mouth: 0.04,
        smile: 0.25,
        brow: 0.0,
        glow: 0.25,
        pupil: 1.0,
    };

    fn fields(&self) -> [f32; 8] {
        [self.eye_open, self.gaze_x, self.gaze_y, self.mouth, self.smile, self.brow, self.glow, self.pupil]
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
const BLINK: Duration = Duration::from_millis(140);
const DOUBLE_BLINK: Duration = Duration::from_millis(120);
/// A settled idle face still floats and breathes; the TSX redraws it every 100 ms, so do we.
const IDLE_FRAME: Duration = Duration::from_millis(100);

/// Per-window face animation state (the `cur`, blink and float bookkeeping of RobotFace.tsx's frame loop).
#[derive(Debug, Clone)]
pub struct FaceAnim {
    pub cur: Targets,
    started: Instant,
    last: Option<Instant>,
    /// Seconds since start at the last step; drives the float/breathe sines and thinking dots.
    t: f32,
    blink_until: Option<Instant>,
    double_blink_at: Option<Instant>,
    next_blink: Instant,
    blinks: u32,
    /// `prefers-reduced-motion`: no float, breathing or head tilt.
    pub reduced_motion: bool,
}

impl FaceAnim {
    pub fn new(now: Instant) -> Self {
        Self {
            cur: Targets::REST,
            started: now,
            last: None,
            t: 0.0,
            blink_until: None,
            double_blink_at: None,
            next_blink: now + Duration::from_millis(2500),
            blinks: 0,
            reduced_motion: false,
        }
    }

    /// Advances one frame. Returns true while another frame is needed right away (still easing, animated
    /// mode, blinking). The slow idle float is paced separately by [`FaceAnim::next_wake`].
    pub fn step(&mut self, mode: FaceMode, level: f32, cursor: (f32, f32), now: Instant) -> bool {
        // Same frame-rate independence as the TSX: `steps` = elapsed time in 60 fps frames.
        let steps = self.last.map_or(1.0, |l| (now.saturating_duration_since(l).as_secs_f32() * 60.0).clamp(0.25, 6.0));
        self.last = Some(now);
        self.t = now.saturating_duration_since(self.started).as_secs_f32();
        let mut tg = targets_for(mode, level, self.t, cursor);

        if self.blink_until.is_none() && now >= self.next_blink && mode != FaceMode::Happy {
            self.blink_until = Some(now + BLINK);
            self.blinks += 1;
            // The TSX picks 2-6 s at random with a 20% double blink; a fixed irregular sequence keeps it testable.
            const GAPS_MS: [u64; 5] = [3400, 2200, 5100, 2800, 4300];
            self.next_blink = now + Duration::from_millis(GAPS_MS[self.blinks as usize % GAPS_MS.len()]);
            if self.blinks.is_multiple_of(5) {
                self.double_blink_at = Some(now + Duration::from_millis(300));
            }
        }
        if self.double_blink_at.is_some_and(|d| now >= d) {
            self.blink_until = Some(now + DOUBLE_BLINK);
            self.double_blink_at = None;
        }
        if self.blink_until.is_some_and(|b| now >= b) {
            self.blink_until = None;
        }
        let blinking = self.blink_until.is_some();
        if blinking {
            tg.eye_open = 0.06;
        }

        // Per-field rates from the TSX loop.
        let ease = |cur: &mut f32, target: f32, f: f32| *cur += (target - *cur) * (1.0 - (1.0 - f).powf(steps));
        let c = &mut self.cur;
        ease(&mut c.eye_open, tg.eye_open, if blinking { 0.55 } else { 0.22 });
        ease(&mut c.gaze_x, tg.gaze_x, 0.12);
        ease(&mut c.gaze_y, tg.gaze_y, 0.12);
        ease(&mut c.mouth, tg.mouth, if mode == FaceMode::Speaking { 0.45 } else { 0.15 });
        ease(&mut c.smile, tg.smile, 0.12);
        ease(&mut c.brow, tg.brow, 0.15);
        ease(&mut c.glow, tg.glow, 0.1);
        ease(&mut c.pupil, tg.pupil, 0.2);

        mode.is_animated() || blinking || self.double_blink_at.is_some() || self.cur.distance(&tg) > SETTLE_EPS
    }

    pub fn is_blinking(&self) -> bool {
        self.blink_until.is_some()
    }

    /// When the next idle blink is due.
    pub fn next_blink(&self) -> Instant {
        self.next_blink
    }

    /// When a settled face next needs a frame: the next blink, or the next ~10 fps float step.
    pub fn next_wake(&self, now: Instant) -> Instant {
        let mut wake = self.next_blink;
        if let Some(d) = self.double_blink_at {
            wake = wake.min(d);
        }
        if !self.reduced_motion {
            wake = wake.min(self.last.unwrap_or(now) + IDLE_FRAME);
        }
        wake
    }

    /// `(float_y, breathe)` of the head at the last step: `sin(t*1.3)*3.2` and `1 + sin(t*1.3+1)*0.01`.
    fn float(&self) -> (f32, f32) {
        if self.reduced_motion {
            (0.0, 1.0)
        } else {
            ((self.t * 1.3).sin() * 3.2, 1.0 + (self.t * 1.3 + 1.0).sin() * 0.01)
        }
    }
}

/// Static `<defs>` of RobotFace.tsx (gradients and filters). `{GLOW}` is replaced with the mode's glow color.
const SVG_DEFS: &str = r##"<defs><radialGradient id="halo"><stop offset="45%" stop-color="{GLOW}" stop-opacity="0.4"/><stop offset="100%" stop-color="{GLOW}" stop-opacity="0"/></radialGradient><linearGradient id="shell" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#E2E8F0"/><stop offset="45%" stop-color="#A8B8CE"/><stop offset="85%" stop-color="#6E82A0"/><stop offset="100%" stop-color="#4B5D78"/></linearGradient><linearGradient id="rim" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.75"/><stop offset="100%" stop-color="#94A3B8" stop-opacity="0.2"/></linearGradient><radialGradient id="visor" cx="50%" cy="35%" r="65%"><stop offset="0%" stop-color="#1B2B48"/><stop offset="68%" stop-color="#0E172A"/><stop offset="100%" stop-color="#070D19"/></radialGradient><linearGradient id="glass" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#7DD3FC" stop-opacity="0.22"/><stop offset="100%" stop-color="#7DD3FC" stop-opacity="0"/></linearGradient><linearGradient id="logo" gradientUnits="userSpaceOnUse" x1="10" y1="10" x2="90" y2="90"><stop offset="0%" stop-color="#FF5A5F"/><stop offset="100%" stop-color="#C8102E"/></linearGradient><filter id="glow" x="-25%" y="-25%" width="150%" height="150%"><feGaussianBlur stdDeviation="2.2" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter><filter id="shadow" x="-15%" y="-15%" width="130%" height="130%"><feDropShadow dx="0" dy="5" stdDeviation="5" flood-color="#020617" flood-opacity="0.55"/></filter></defs>"##;

/// Neck, armored shoulders, collar bevel and the Relie red brain chest emblem (static).
const SVG_BODY: &str = r##"<rect x="102" y="154" width="52" height="20" rx="8" fill="#475569" stroke="#334155" stroke-width="2.5"/><path d="M 52 222 C 52 192, 74 172, 102 170 L 154 170 C 182 172, 204 192, 204 222 C 204 228, 198 232, 190 232 L 66 232 C 58 232, 52 228, 52 222 Z" fill="url(#shell)" stroke="#334155" stroke-width="3"/><path d="M 78 178 Q 128 188 178 178" fill="none" stroke="#CBD5E1" stroke-width="1.8" stroke-linecap="round" opacity="0.65"/><g transform="translate(128, 205)"><polygon points="0,-20 18,-10 18,10 0,20 -18,10 -18,-10" fill="#0E172A" stroke="#334155" stroke-width="2.4"/><g transform="scale(0.34) translate(-50, -49)" stroke="url(#logo)" stroke-width="7.5" stroke-linecap="round" stroke-linejoin="round" fill="none"><path d="M50 15 C42 9 29 12 28 23 C17 24 12 37 18 45 C10 54 15 70 27 71 C29 83 43 88 50 81 C57 88 71 83 73 71 C85 70 90 54 82 45 C88 37 83 24 72 23 C71 12 58 9 50 15 Z"/><path d="M50 15 V62"/><path d="M18 45 C26 45 31 41 32 35"/><path d="M27 71 C29 64 35 60 41 61"/><path d="M28 23 C29 28 33 31 38 31"/><path d="M50 29 H61 A9.5 9.5 0 0 1 61 48 H50"/><path d="M58 48 L73 71"/></g></g>"##;

/// Helmet shell, rim, visor bezel, visor glass and reflection (static).
const SVG_HELMET: &str = r##"<rect x="36" y="32" width="184" height="134" rx="52" fill="url(#shell)" stroke="#334155" stroke-width="3.2"/><rect x="40" y="35" width="176" height="128" rx="49" fill="none" stroke="url(#rim)" stroke-width="2.2"/><rect x="50" y="46" width="156" height="106" rx="40" fill="#24344F" stroke="#53688F" stroke-width="2.2"/><rect x="55" y="51" width="146" height="96" rx="35" fill="url(#visor)"/><path d="M 76 56 L 180 56 C 190 56, 194 64, 191 72 C 166 80, 90 80, 65 72 C 62 64, 66 56, 76 56 Z" fill="url(#glass)"/>"##;

/// The Relie robot as a standalone SVG document (viewBox 0 0 256 256) in the pose `anim` is in: the markup
/// RobotFace.tsx renders plus the attributes its frame loop writes. Keep the two in sync; the
/// `svg_geometry_matches_robotface_tsx` test fails if the static geometry here drifts from the TSX.
pub fn robot_svg(anim: &FaceAnim, mode: FaceMode) -> String {
    let p = anim.cur;
    let (glow, eye, _core) = mode.palette();
    let (float_y, breathe) = anim.float();
    let tilt = if anim.reduced_motion { 0.0 } else { p.gaze_x * 3.5 };
    let happy = mode == FaceMode::Happy;
    let glow_c = format!("#{glow:06X}");
    let eye_c = format!("#{eye:06X}");

    let mut s = String::with_capacity(7000);
    s.push_str(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">"#);
    s.push_str(&SVG_DEFS.replace("{GLOW}", &glow_c));
    // Ambient halo
    let _ = write!(
        s,
        r#"<circle cx="128" cy="126" r="{:.2}" fill="url(#halo)" opacity="{:.3}"/>"#,
        112.0 + p.glow * 8.0,
        0.12 + p.glow * 0.28
    );
    // Shoulder bust (bobs at a third of the head's float)
    let _ = write!(s, r#"<g transform="translate(0 {:.2})" filter="url(#shadow)">"#, float_y * 0.35);
    s.push_str(SVG_BODY);
    s.push_str("</g>");

    // Head: float, gaze tilt and breathing around (128, 100)
    let _ = write!(
        s,
        r#"<g transform="translate(128 {:.2}) rotate({tilt:.2}) scale({breathe:.4}) translate(-128 -100)" filter="url(#shadow)">"#,
        100.0 + float_y
    );
    // Ear pods with glowing bars
    let ear_op = 0.55 + p.glow * 0.45;
    for x in [20, 216] {
        let bar = x + 8;
        let _ = write!(
            s,
            r##"<rect x="{x}" y="76" width="20" height="50" rx="9" fill="url(#shell)" stroke="#334155" stroke-width="2.5"/><line x1="{bar}" y1="88" x2="{bar}" y2="114" stroke="#0F172A" stroke-width="5.5" stroke-linecap="round"/><line x1="{bar}" y1="89" x2="{bar}" y2="113" stroke="{glow_c}" stroke-width="3" stroke-linecap="round" filter="url(#glow)" opacity="{ear_op:.3}"/>"##
        );
    }
    s.push_str(SVG_HELMET);

    // Brows, visor eyes and pupils (the per-frame block of the TSX loop)
    let eye_h = (28.0 * p.eye_open).max(2.5);
    let brow_op = if happy { 0.0 } else { (p.brow.abs() * 1.5).min(0.9) };
    let mut eyes = String::new();
    for (i, cx) in [96.0f32, 160.0].into_iter().enumerate() {
        let lift = p.brow * 7.0;
        let inner = if p.brow < 0.0 { -p.brow * 7.0 } else { 0.0 };
        let (x1, x2) = if i == 0 { (cx - 13.0, cx + 11.0) } else { (cx - 11.0, cx + 13.0) };
        let (y1, y2) = if i == 0 { (78.0 - lift, 78.0 - lift - inner) } else { (78.0 - lift - inner, 78.0 - lift) };
        let _ = write!(
            s,
            r#"<line x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}" stroke="{eye_c}" stroke-width="4" stroke-linecap="round" opacity="{brow_op:.3}"/>"#
        );
        let pupil_x = cx + p.gaze_x * 7.0;
        let pupil_y = 100.0 + p.gaze_y * (eye_h / 3.0).min(7.0);
        let r = (eye_h / 2.0 - 1.0).min(6.2 * p.pupil).max(0.0);
        let _ = write!(
            eyes,
            r##"<rect x="{}" y="{:.2}" width="26" height="{eye_h:.2}" rx="{:.2}" fill="{eye_c}" filter="url(#glow)"/><circle cx="{pupil_x:.2}" cy="{pupil_y:.2}" r="{r:.2}" fill="#060B16"/>"##,
            cx - 13.0,
            100.0 - eye_h / 2.0,
            (eye_h / 2.0).min(11.0)
        );
    }
    let _ = write!(s, r#"<g opacity="{}">{eyes}</g>"#, if happy { 0 } else { 1 });
    // Happy chevron eyes
    let _ = write!(
        s,
        r#"<g opacity="{}" fill="none" stroke="{eye_c}" stroke-width="6.5" stroke-linecap="round" stroke-linejoin="round" filter="url(#glow)"><polyline points="84,92 104,101 84,110"/><polyline points="172,92 152,101 172,110"/></g>"#,
        if happy { 1 } else { 0 }
    );

    // Mouth: visor arc that opens when speaking
    let w = 18.0;
    let top = 132.0 - p.smile * 4.0;
    let corner = 132.0 - p.smile * 7.0;
    let open = p.mouth * 16.0;
    let _ = write!(
        s,
        r#"<path d="M {:.2} {corner:.2} Q 128 {:.2} {:.2} {corner:.2} Q 128 {:.2} {:.2} {corner:.2} Z" fill="{eye_c}" opacity="0.92"/>"#,
        128.0 - w,
        top + p.smile * 8.0,
        128.0 + w,
        top + p.smile * 8.0 + open + 2.8,
        128.0 - w
    );

    // Thinking dots
    if mode == FaceMode::Thinking {
        s.push_str("<g>");
        for (i, cx) in [114, 128, 142].into_iter().enumerate() {
            let op = 0.25 + 0.75 * (anim.t * 6.0 - i as f32 * 0.9).sin().max(0.0);
            let _ = write!(s, r#"<circle cx="{cx}" cy="138" r="3" fill="{eye_c}" opacity="{op:.3}"/>"#);
        }
        s.push_str("</g>");
    }
    s.push_str("</g></svg>");
    s
}

/// Rasterizes [`robot_svg`] into a gpui image. Re-renders only when the SVG text changes, and evicts the
/// previous frame from the sprite atlas so a running animation doesn't pile up GPU textures.
#[derive(Default)]
pub struct FaceRaster {
    svg: String,
    px: u32,
    image: Option<Arc<RenderImage>>,
}

impl FaceRaster {
    /// Image of `svg` at `px` x `px` device pixels.
    pub fn update(&mut self, svg: String, px: u32, window: &mut Window) -> Option<Arc<RenderImage>> {
        if self.image.is_some() && self.px == px && self.svg == svg {
            return self.image.clone();
        }
        if let Some(fresh) = rasterize(&svg, px).map(Arc::new) {
            if let Some(old) = self.image.replace(fresh) {
                let _ = window.drop_image(old);
            }
            self.svg = svg;
            self.px = px;
        }
        self.image.clone()
    }
}

/// Rasterizes SVG text at `px` x `px` into raw premultiplied RGBA bytes.
fn rasterize_rgba(svg: &str, px: u32) -> Option<(u32, u32, Vec<u8>)> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px.max(1), px.max(1))?;
    let scale = px.max(1) as f32 / tree.size().width();
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some((pixmap.width(), pixmap.height(), pixmap.take()))
}

/// Premultiplied RGBA to straight BGRA in place; a copy of gpui's crate-private `swap_rgba_pa_to_bgra`.
fn swap_rgba_pa_to_bgra(color: &mut [u8; 4]) {
    color.swap(0, 2);
    if color[3] > 0 {
        let a = color[3] as f32 / 255.;
        color[0] = (color[0] as f32 / a) as u8;
        color[1] = (color[1] as f32 / a) as u8;
        color[2] = (color[2] as f32 / a) as u8;
    }
}

/// SVG text to a BGRA `RenderImage`, the pixel format gpui's own SVG image loader produces.
pub fn rasterize(svg: &str, px: u32) -> Option<RenderImage> {
    let (w, h, mut data) = rasterize_rgba(svg, px)?;
    for pixel in data.as_chunks_mut::<4>().0 {
        swap_rgba_pa_to_bgra(pixel);
    }
    let buffer = image::RgbaImage::from_raw(w, h, data)?;
    Some(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// The robot at `size` logical pixels, rasterized at the window's device scale so it stays crisp.
pub fn render_face(
    anim: &FaceAnim,
    mode: FaceMode,
    size: f32,
    raster: &mut FaceRaster,
    window: &mut Window,
) -> impl IntoElement {
    let device_px = (size * window.scale_factor()).round() as u32;
    let el = div().size(px(size)).flex_none();
    match raster.update(robot_svg(anim, mode), device_px, window) {
        Some(image) => el.child(img(image).size(px(size)).object_fit(ObjectFit::Contain)),
        None => el,
    }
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

    /// Every static shape, path and color of the native robot must appear verbatim in RobotFace.tsx,
    /// so the island draws the very robot the web UI draws.
    #[test]
    fn svg_geometry_matches_robotface_tsx() {
        let tsx_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/components/bars/RobotFace.tsx");
        let tsx = std::fs::read_to_string(tsx_path).expect("RobotFace.tsx next to the crate");
        let svg = robot_svg(&FaceAnim::new(Instant::now()), FaceMode::Happy);
        let attr = |name: &str| -> Vec<String> {
            let key = format!(" {name}=\"");
            svg.split(&key).skip(1).filter_map(|rest| rest.split('"').next()).map(str::to_owned).collect()
        };
        let mut checked = 0;
        for d in attr("d") {
            if d.starts_with("M 110.00 ") {
                continue; // the animated mouth, computed per frame
            }
            assert!(tsx.contains(&format!("d=\"{d}\"")), "path not in RobotFace.tsx: {d}");
            checked += 1;
        }
        for pts in attr("points") {
            assert!(tsx.contains(&format!("points=\"{pts}\"")), "points not in RobotFace.tsx: {pts}");
            checked += 1;
        }
        let (glow, eye, _) = FaceMode::Happy.palette();
        let mode_colors = [format!("#{glow:06X}"), format!("#{eye:06X}")];
        for c in attr("stop-color").into_iter().chain(attr("fill")).chain(attr("stroke")) {
            if c.starts_with('#') && !mode_colors.contains(&c) {
                assert!(tsx.contains(&format!("\"{c}\"")), "color not in RobotFace.tsx: {c}");
            }
        }
        for rect in [
            r#"x="36" y="32" width="184" height="134" rx="52""#,
            r#"x="55" y="51" width="146" height="96" rx="35""#,
            r#"x="102" y="154" width="52" height="20" rx="8""#,
        ] {
            assert!(svg.contains(rect) && tsx.contains(rect), "helmet/neck rect differs: {rect}");
        }
        assert!(checked >= 12, "expected the bust, emblem, helmet and chevron paths, checked {checked}");
    }

    #[test]
    fn every_mode_rasterizes_with_the_red_brain_emblem() {
        let t0 = Instant::now();
        for mode in FaceMode::ALL {
            let mut anim = FaceAnim::new(t0);
            for i in 1..20 {
                anim.step(mode, 0.5, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
            }
            let (w, h, rgba) = rasterize_rgba(&robot_svg(&anim, mode), 128).expect("svg renders");
            assert_eq!((w, h), (128, 128));
            let px = |x: u32, y: u32| {
                let i = ((y * w + x) * 4) as usize;
                (rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3])
            };
            // Chest emblem (viewBox ~128,205): some strongly red pixel from the #FF5A5F→#C8102E logo stroke.
            let red = (55..75).flat_map(|x| (95..110).map(move |y| (x, y))).any(|(x, y)| {
                let (r, g, b, a) = px(x, y);
                a > 200 && r > 150 && g < 110 && b < 120
            });
            assert!(red, "{mode:?}: red brain emblem missing");
            // Visor center (viewBox 128,118, between eyes and mouth) is dark navy glass.
            let (r, g, b, a) = px(64, 59);
            assert!(a > 200 && r < 60 && g < 70 && b < 110, "{mode:?}: visor not dark navy: {:?}", (r, g, b, a));
        }
        assert!(rasterize(&robot_svg(&FaceAnim::new(t0), FaceMode::Idle), 64).is_some());
        if let Ok(dir) = std::env::var("FACE_DUMP") {
            for mode in FaceMode::ALL {
                let mut anim = FaceAnim::new(t0);
                for i in 1..40 {
                    anim.step(mode, 0.5, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
                }
                let (w, h, rgba) = rasterize_rgba(&robot_svg(&anim, mode), 192).unwrap();
                image::RgbaImage::from_raw(w, h, rgba).unwrap().save(format!("{dir}/{mode:?}.png")).unwrap();
            }
        }
    }

    #[test]
    fn idle_float_wakes_at_ten_fps_unless_reduced_motion() {
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0);
        assert_eq!(anim.next_wake(t0), t0 + IDLE_FRAME);
        anim.reduced_motion = true;
        assert_eq!(anim.next_wake(t0), anim.next_blink());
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
