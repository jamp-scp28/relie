//! The Relie helmet avatar for the floating island (`desktop/icons/logo.svg`): slate helmet with gold stripes
//! and ear pods, dark visor, glowing arch eyes with ring pupils and a light-tube mouth, with 7 modes, palette,
//! per-mode targets and per-field easing. Each frame [`robot_svg`] writes an
//! SVG document and [`FaceRaster`] rasterizes it with resvg (the renderer gpui itself uses) into a full-color
//! image.
//!
//! Animation is demand-driven: `FaceAnim::step` reports whether another frame is needed, and the view only
//! calls `window.request_animation_frame()` while that is true. A settled idle face only redraws its gentle
//! float at ~30 fps (cached by [`FaceRaster`]), and an unchanged SVG is never re-rasterized.

use gpui::{div, img, prelude::*, px, ObjectFit, RenderImage, Window};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Mirrors `FaceMode` in the desktop bridge (same lowercase names on the wire).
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

    /// `(glow, eye, core)` as 0xRRGGBB: the face light (eyes, mouth, halo), its hot core, and a deep accent.
    pub const fn palette(self) -> (u32, u32, u32) {
        match self {
            FaceMode::Idle => (0x38BDF8, 0xE0F2FE, 0x0EA5E9),
            FaceMode::Listening => (0x60A5FA, 0xDBEAFE, 0x3B82F6),
            FaceMode::Thinking => (0x818CF8, 0xC7D2FE, 0x6366F1),
            FaceMode::Speaking => (0x22D3EE, 0xCFFAFE, 0x06B6D4),
            FaceMode::Alert => (0xFBBF24, 0xFDE68A, 0xD97706),
            FaceMode::Happy => (0x34D399, 0xA7F3D0, 0x10B981),
            FaceMode::Worried => (0xFB923C, 0xFED7AA, 0xEA580C),
        }
    }

    /// Modes that move on their own (scan line, pulsing glow and ear lights, talking mouth) and so need
    /// frames even when eased.
    pub const fn is_animated(self) -> bool {
        matches!(self, FaceMode::Listening | FaceMode::Thinking | FaceMode::Speaking | FaceMode::Alert)
    }
}

/// Animated face parameters, all roughly in -1..1.2.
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

    /// The pose snapped to [`POSE_STEP`], what [`robot_svg`] draws. Steps are under a third of a device pixel at
    /// the island's size, so the snap is invisible, but it makes looping animations (the speaking wave, the
    /// thinking rotation) repeat exact SVGs that [`FaceRaster`] serves from its frame cache instead of
    /// re-rasterizing.
    pub fn snapped(&self) -> Targets {
        let q = |v: f32| (v / POSE_STEP).round() * POSE_STEP;
        Targets {
            eye_open: q(self.eye_open),
            gaze_x: q(self.gaze_x),
            gaze_y: q(self.gaze_y),
            mouth: q(self.mouth),
            smile: q(self.smile),
            brow: q(self.brow),
            glow: q(self.glow),
            pupil: q(self.pupil),
        }
    }

    fn fields(&self) -> [f32; 8] {
        [self.eye_open, self.gaze_x, self.gaze_y, self.mouth, self.smile, self.brow, self.glow, self.pupil]
    }

    /// Largest absolute difference between two poses.
    pub fn distance(&self, other: &Targets) -> f32 {
        self.fields().iter().zip(other.fields()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
    }
}

/// Target pose for `mode` at time `t` seconds with audio `level` (0..1) and cursor direction (-1..1).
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
            mouth: 0.12 + level * 0.65,
            smile: 0.15,
            ..base
        },
        FaceMode::Thinking => Targets {
            gaze_x: 0.65,
            gaze_y: -0.7,
            eye_open: 0.82,
            smile: 0.0,
            brow: 0.18,
            glow: 0.3 + 0.12 * (t * 2.0).sin(),
            ..base
        },
        FaceMode::Speaking => {
            let flap = if level > 0.02 {
                level
            } else {
                (0.55 * (t * 8.5).sin().abs() * (0.65 + 0.35 * (t * 2.4).sin()) + 0.06 * (t * 21.0).sin()).max(0.0)
            };
            let flap = flap.min(1.0);
            Targets {
                mouth: 0.16 + flap * 0.84,
                smile: 0.25,
                glow: 0.62 + flap * 0.38,
                pupil: 1.02 + flap * 0.20,
                ..base
            }
        }
        FaceMode::Alert => Targets {
            eye_open: 1.2,
            gaze_x: -0.8,
            gaze_y: 0.1,
            brow: 0.55,
            mouth: 0.22,
            smile: 0.0,
            glow: 0.55 + 0.35 * (t * 2.5).sin().abs(),
            ..base
        },
        FaceMode::Happy => Targets { eye_open: 0.35, smile: 0.9, mouth: 0.12, glow: 0.6, gaze_y: 0.0, ..base },
        FaceMode::Worried => Targets { brow: -0.65, smile: -0.5, eye_open: 0.92, glow: 0.4, ..base },
    }
}

/// Pose snap for drawing (see [`Targets::snapped`]).
const POSE_STEP: f32 = 1.0 / 32.0;
/// Rendered frames kept by [`FaceRaster`] (about 25 KB of atlas each at 80 x 80 device px).
const FRAME_CACHE: usize = 256;

/// Below this the pose counts as settled and frames stop.
const SETTLE_EPS: f32 = 0.004;
const BLINK: Duration = Duration::from_millis(140);
const DOUBLE_BLINK: Duration = Duration::from_millis(120);
/// A settled idle face still floats and breathes; 30 fps keeps idle motion smooth while [`FaceRaster`] caches frames.
const IDLE_FRAME: Duration = Duration::from_millis(33);
/// Float snap in SVG units (viewBox 256): half a device pixel at the island's 64 px and 125% scaling.
const FLOAT_STEP: f32 = 1.6;
/// Breathing scale snap: the ±1% breath is under half a device pixel at 64 px.
const BREATHE_STEP: f32 = 0.01;

/// Per-window face animation state (cur pose, blink, float, and time bookkeeping).
#[derive(Debug, Clone)]
pub struct FaceAnim {
    pub cur: Targets,
    started: Instant,
    last: Option<Instant>,
    /// Seconds since start at the last step; drives float/breathe and the thinking scan line.
    t: f32,
    blink_until: Option<Instant>,
    double_blink_at: Option<Instant>,
    next_blink: Instant,
    blinks: u32,
    /// `prefers-reduced-motion`: no float, breathing, scan line, or head tilt.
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
        let steps = self.last.map_or(1.0, |l| (now.saturating_duration_since(l).as_secs_f32() * 60.0).clamp(0.25, 6.0));
        self.last = Some(now);
        self.t = now.saturating_duration_since(self.started).as_secs_f32();
        let mut tg = targets_for(mode, level, self.t, cursor);

        if self.blink_until.is_none() && now >= self.next_blink && mode != FaceMode::Happy {
            self.blink_until = Some(now + BLINK);
            self.blinks += 1;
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

    /// When a settled face next needs a frame: the next blink, or the next idle float step.
    pub fn next_wake(&self, now: Instant) -> Instant {
        let mut wake = self.next_blink;
        if let Some(d) = self.double_blink_at {
            wake = wake.min(d);
        }
        if !self.reduced_motion {
            let next_idle = self.last.map_or(now + IDLE_FRAME, |l| {
                let due = l + IDLE_FRAME;
                if due > now { due } else { now + IDLE_FRAME }
            });
            wake = wake.min(next_idle);
        }
        wake
    }

    /// `(float_y, breathe)` of the head at the last step, snapped to [`FLOAT_STEP`] / [`BREATHE_STEP`].
    fn float(&self) -> (f32, f32) {
        if self.reduced_motion {
            (0.0, 1.0)
        } else {
            let y = (self.t * 0.85).sin() * 3.2;
            let b = (self.t * 0.85 + 1.0).sin() * 0.01;
            ((y / FLOAT_STEP).round() * FLOAT_STEP, 1.0 + (b / BREATHE_STEP).round() * BREATHE_STEP)
        }
    }
}

/// Maps the helmet's design coordinates (`logo.svg`: the helmet spans x 84..428, y 62..360 around (256, 211))
/// onto the 512 canvas, leaving room for the halo and the float.
const FIT: &str = "translate(256 256) scale(1.3) translate(-256 -211)";

/// `<defs>` for every layer. `{GLOW}` / `{CORE}` are the mode's light color and its hot core (Idle keeps
/// `logo.svg`'s #38BDF8 / #E0F2FE). `blue-glow` uses a fixed user-space region: an objectBoundingBox region
/// would collapse to zero height on the flat mouth line and clip it.
const SVG_DEFS: &str = r##"<defs><radialGradient id="halo"><stop offset="45%" stop-color="{GLOW}" stop-opacity="{HALO_OP}"/><stop offset="100%" stop-color="{GLOW}" stop-opacity="0"/></radialGradient>{HELMET_DEFS}<filter id="blue-glow" filterUnits="userSpaceOnUse" x="60" y="40" width="392" height="340"><feGaussianBlur in="SourceGraphic" stdDeviation="9" result="blur-wide"/><feGaussianBlur in="SourceGraphic" stdDeviation="3" result="blur-tight"/><feMerge><feMergeNode in="blur-wide"/><feMergeNode in="blur-tight"/><feMergeNode in="SourceGraphic"/></feMerge></filter><clipPath id="visor-clip"><path d="{VISOR}"/></clipPath><linearGradient id="scan" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="{GLOW}" stop-opacity="0"/><stop offset="75%" stop-color="{GLOW}" stop-opacity="0.22"/><stop offset="100%" stop-color="{GLOW}" stop-opacity="0.5"/></linearGradient></defs>"##;

/// Gradients and helmet clip from `logo.svg`.
const SVG_HELMET_DEFS: &str = r##"<linearGradient id="helmet-base" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#7998B8" /><stop offset="45%" stop-color="#537294" /><stop offset="100%" stop-color="#364E68" /></linearGradient><linearGradient id="helmet-side" x1="0%" y1="0%" x2="100%" y2="100%"><stop offset="0%" stop-color="#4B6887" /><stop offset="100%" stop-color="#2D4259" /></linearGradient><linearGradient id="ear-grad" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#5E7FA1" /><stop offset="100%" stop-color="#2F455E" /></linearGradient><linearGradient id="gold-stripe" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#FDE047" /><stop offset="55%" stop-color="#F5C542" /><stop offset="100%" stop-color="#D9A126" /></linearGradient><radialGradient id="visor-bg" cx="50%" cy="42%" r="60%"><stop offset="0%" stop-color="#232D3B" /><stop offset="70%" stop-color="#171E28" /><stop offset="100%" stop-color="#10151D" /></radialGradient><linearGradient id="visor-sheen" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.09" /><stop offset="100%" stop-color="#FFFFFF" stop-opacity="0" /></linearGradient><clipPath id="helmet-clip"><path d="M 256 66 C 336 66, 396 120, 396 194 C 396 232, 392 264, 380 290 C 366 320, 346 336, 326 344 C 304 353, 280 356, 256 356 C 232 356, 208 353, 186 344 C 166 336, 146 320, 132 290 C 120 264, 116 232, 116 194 C 116 120, 176 66, 256 66 Z" /></clipPath>"##;

const SVG_HELMET: &str = r##"<g id="ear-pods" stroke="#233042" stroke-width="7" stroke-linejoin="round" stroke-linecap="round"><path d="M 122 184 C 102 186, 86 200, 88 224 L 94 268 C 96 286, 110 298, 132 298 L 138 184 Z" fill="url(#ear-grad)" /><path d="M 110 196 C 101 206, 99 220, 101 238 L 106 270 C 108 281, 115 289, 124 291" fill="none" stroke="#233042" stroke-width="4" /><path d="M 114 202 C 107 212, 106 226, 108 242 L 112 268" fill="none" stroke="#85A5C7" stroke-width="2.5" opacity="0.7" /><path d="M 390 184 C 410 186, 426 200, 424 224 L 418 268 C 416 286, 402 298, 380 298 L 374 184 Z" fill="url(#ear-grad)" /><path d="M 402 196 C 411 206, 413 220, 411 238 L 406 270 C 404 281, 397 289, 388 291" fill="none" stroke="#233042" stroke-width="4" /><path d="M 398 202 C 405 212, 406 226, 404 242 L 400 268" fill="none" stroke="#85A5C7" stroke-width="2.5" opacity="0.7" /></g><g id="helmet-interior" clip-path="url(#helmet-clip)"><rect x="110" y="60" width="292" height="304" fill="url(#helmet-base)" /><path d="M 112 190 L 142 204 L 154 274 L 182 320 L 188 358 L 110 358 Z" fill="url(#helmet-side)" opacity="0.65" /><path d="M 400 190 L 370 204 L 358 274 L 330 320 L 324 358 L 402 358 Z" fill="url(#helmet-side)" opacity="0.65" /><ellipse cx="256" cy="108" rx="92" ry="34" fill="#9BB8D6" opacity="0.28" /><g fill="none" stroke="#233042" stroke-width="3.5" stroke-linecap="round"><path d="M 140 112 Q 148 144, 162 170" /><path d="M 372 112 Q 364 144, 350 170" /></g><g fill="none" stroke-linecap="round"><path d="M 181 74 Q 186 126, 200 172" stroke="#233042" stroke-width="10" /><path d="M 331 74 Q 326 126, 312 172" stroke="#233042" stroke-width="10" /><path d="M 181 74 Q 186 126, 200 172" stroke="url(#gold-stripe)" stroke-width="5.5" /><path d="M 331 74 Q 326 126, 312 172" stroke="url(#gold-stripe)" stroke-width="5.5" /></g><g><rect x="225" y="62" width="10" height="114" fill="url(#gold-stripe)" /><rect x="277" y="62" width="10" height="114" fill="url(#gold-stripe)" /></g><path d="M 225 176 L 235 162 L 277 162 L 287 176 Z" fill="#466280" stroke="#233042" stroke-width="3.5" stroke-linejoin="round" /><g fill="none" stroke-linejoin="round" stroke-linecap="round"><path d="M 114 192 L 132 208 L 139 270 L 164 316 L 170 350" stroke="#233042" stroke-width="8.5" /><path d="M 114 192 L 132 208 L 139 270 L 164 316 L 170 350" stroke="url(#gold-stripe)" stroke-width="4.5" /><path d="M 398 192 L 380 208 L 373 270 L 348 316 L 342 350" stroke="#233042" stroke-width="8.5" /><path d="M 398 192 L 380 208 L 373 270 L 348 316 L 342 350" stroke="url(#gold-stripe)" stroke-width="4.5" /></g><g fill="none" stroke-linecap="round"><path d="M 197 322 L 201 356" stroke="#233042" stroke-width="9" /><path d="M 197 322 L 201 356" stroke="url(#gold-stripe)" stroke-width="5" /><path d="M 315 322 L 311 356" stroke="#233042" stroke-width="9" /><path d="M 315 322 L 311 356" stroke="url(#gold-stripe)" stroke-width="5" /></g><path d="M 222 358 L 231 324 L 281 324 L 290 358 Z" fill="#435E7A" stroke="#233042" stroke-width="4" stroke-linejoin="round" /><path d="M 234 328 L 278 328" stroke="#7A9ABB" stroke-width="2" opacity="0.6" /></g><path id="helmet-outline" d="M 256 66 C 336 66, 396 120, 396 194 C 396 232, 392 264, 380 290 C 366 320, 346 336, 326 344 C 304 353, 280 356, 256 356 C 232 356, 208 353, 186 344 C 166 336, 146 320, 132 290 C 120 264, 116 232, 116 194 C 116 120, 176 66, 256 66 Z" fill="none" stroke="#233042" stroke-width="7.5" stroke-linejoin="round" /><g id="visor-screen"><path d="M 232 174 L 280 174 L 292 166 Q 318 164, 344 168 C 362 172, 374 184, 374 200 C 374 228, 372 248, 366 266 C 358 290, 344 304, 328 312 Q 310 318, 292 320 L 282 315 L 230 315 L 220 320 Q 202 318, 184 312 C 168 304, 154 290, 146 266 C 140 248, 138 228, 138 200 C 138 184, 150 172, 168 168 Q 194 164, 220 166 Z" fill="url(#visor-bg)" stroke="#233042" stroke-width="6.5" stroke-linejoin="round" /><path d="M 152 198 C 156 176, 178 172, 218 173 L 232 180 L 280 180 L 294 173 C 334 172, 356 176, 360 198 C 310 210, 202 210, 152 198 Z" fill="url(#visor-sheen)" /></g>"##;

const VISOR_PATH: &str = "M 232 174 L 280 174 L 292 166 Q 318 164, 344 168 C 362 172, 374 184, 374 200 C 374 228, 372 248, 366 266 C 358 290, 344 304, 328 312 Q 310 318, 292 320 L 282 315 L 230 315 L 220 320 Q 202 318, 184 312 C 168 304, 154 290, 146 266 C 140 248, 138 228, 138 200 C 138 184, 150 172, 168 168 Q 194 164, 220 166 Z";

/// Discrete positions of the thinking scan line per sweep (each is a cached frame).
const SCAN_STEPS: f32 = 24.0;
/// Sweeps per second of the thinking scan line.
const SCAN_SPEED: f32 = 0.7;

/// The character split into independently cached layers, back to front:
/// 0. Ambient halo
/// 1. Helmet: ear pods, shell with gold stripes, outline, visor glass (breathes)
/// 2. Effects: ear-pod lights (listening / speaking / alert) and the thinking scan line across the visor
/// 3. Arch eyes with ring pupils (blink, gaze, pupil pulse, lift, sad tilt, happy arcs)
/// 4. Mouth (smile / frown curve, opens while speaking, "o" on alert)
///
/// Keeping what moves together in one layer and apart from the rest keeps frame-cache keys from multiplying
/// across fields, so every mode stays inside [`FRAME_CACHE`].
pub struct FaceLayers {
    /// `<defs>` (gradients, clipPaths and filters) in the mode's palette; every layer document includes them.
    defs: String,
    /// Layer markup in viewBox units, without the float.
    parts: [String; 5],
    /// Vertical offset of each layer in viewBox units.
    pub offsets: [f32; 5],
}

impl FaceLayers {
    /// Layer `i` as a standalone SVG document (viewBox 0 0 512 512).
    pub fn doc(&self, i: usize) -> String {
        let mut s = String::with_capacity(self.defs.len() + self.parts[i].len() + 120);
        s.push_str(SVG_OPEN);
        s.push_str(&self.defs);
        s.push_str(&self.parts[i]);
        s.push_str("</svg>");
        s
    }

    /// Hash of everything [`render_face`] draws: all layer markup and offsets.
    pub fn key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.defs.hash(&mut h);
        for (part, off) in self.parts.iter().zip(self.offsets) {
            part.hash(&mut h);
            off.to_bits().hash(&mut h);
        }
        h.finish()
    }
}

const VIEWBOX_SIZE: f32 = 512.0;
const SVG_OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512" fill="none">"#;

/// Y of the thinking scan line in design units, or `None` when no scan is drawn.
fn scan_y(mode: FaceMode, t: f32, reduced_motion: bool) -> Option<f32> {
    if mode != FaceMode::Thinking || reduced_motion {
        return None;
    }
    let frac = ((t * SCAN_SPEED).fract() * SCAN_STEPS).floor() / SCAN_STEPS;
    Some(176.0 + frac * 150.0)
}

/// The character in the pose `anim` is in, as [`FaceLayers`]: the static markup plus the per-frame attributes.
pub fn face_layers(anim: &FaceAnim, mode: FaceMode) -> FaceLayers {
    let p = anim.cur.snapped();
    let (glow, core, _) = mode.palette();
    let (float_y, breathe) = anim.float();
    let float_y = float_y * (VIEWBOX_SIZE / 256.0);
    let tilt = if anim.reduced_motion { 0.0 } else { p.gaze_x * 2.5 };
    let happy = mode == FaceMode::Happy;
    let speaking = mode == FaceMode::Speaking;
    let blue = format!("#{glow:06X}");
    let core = format!("#{core:06X}");
    let defs = SVG_DEFS
        .replace("{HELMET_DEFS}", SVG_HELMET_DEFS)
        .replace("{VISOR}", VISOR_PATH)
        .replace("{GLOW}", &blue)
        .replace("{HALO_OP}", if speaking { "0.52" } else { "0.34" });

    // The helmet breathes; the face only tilts (breathing it too would multiply eye/mouth frames for an
    // under-half-pixel difference).
    let head = format!("translate(256 256) rotate({tilt:.2}) scale({breathe:.4}) translate(-256 -256) {FIT}");
    let face = format!("translate(256 256) rotate({tilt:.2}) translate(-256 -256) {FIT}");

    // Layer 0: ambient halo (pulses brighter while speaking).
    let halo_glow = if speaking { (p.glow / 0.125).round() * 0.125 } else { p.glow };
    let halo = format!(
        r#"<circle cx="256" cy="256" r="{:.2}" fill="url(#halo)" opacity="{:.3}"/>"#,
        220.0 + halo_glow * if speaking { 24.0 } else { 16.0 },
        if speaking { 0.22 + halo_glow * 0.36 } else { 0.10 + halo_glow * 0.24 }
    );

    // Layer 1: the helmet.
    let helmet = format!(r#"<g transform="{head}">{SVG_HELMET}</g>"#);

    // Layer 2: ear-pod lights and the thinking scan line.
    let mut fx = String::new();
    let ear = match mode {
        FaceMode::Listening => ((p.glow - 0.3) * 1.6).clamp(0.25, 1.0),
        FaceMode::Speaking => ((p.glow - 0.5) * 2.0).clamp(0.2, 1.0),
        FaceMode::Alert => p.glow.clamp(0.0, 1.0),
        _ => 0.0,
    };
    let ear = (ear / 0.125).round() * 0.125;
    if ear > 0.0 {
        let _ = write!(
            fx,
            r#"<g transform="{face}" opacity="{ear:.3}" filter="url(#blue-glow)" fill="none" stroke-linecap="round"><g stroke="{blue}" stroke-width="7"><path d="M 114 202 C 107 212, 106 226, 108 242 L 112 268"/><path d="M 398 202 C 405 212, 406 226, 404 242 L 400 268"/></g><g stroke="{core}" stroke-width="2.5"><path d="M 114 202 C 107 212, 106 226, 108 242 L 112 268"/><path d="M 398 202 C 405 212, 406 226, 404 242 L 400 268"/></g></g>"#
        );
    }
    if let Some(y) = scan_y(mode, anim.t, anim.reduced_motion) {
        let _ = write!(
            fx,
            r#"<g transform="{face}"><g clip-path="url(#visor-clip)"><rect x="136" y="{:.1}" width="240" height="30" fill="url(#scan)"/><line x1="136" y1="{y:.1}" x2="376" y2="{y:.1}" stroke="{core}" stroke-width="2.5" stroke-opacity="0.75"/></g></g>"#,
            y - 30.0
        );
    }

    // Layer 3: the eyes. Arch + ring pupil per eye; the arch squashes to blink, the pupil follows the gaze
    // inside it, the pair lifts with `brow` and tilts sad below zero. Happy shows closed "^" arcs.
    let open_y = if happy { 1.0 } else { p.eye_open.clamp(0.12, 1.15) };
    let gx = p.gaze_x * 9.0;
    let gy = p.gaze_y * 7.5;
    let lift = p.brow.max(0.0) * -6.0;
    let sad = p.brow.min(0.0) * 14.0;
    let pupil = if speaking { (p.pupil / 0.1).round() * 0.1 } else { (p.pupil / 0.05).round() * 0.05 }.clamp(0.8, 1.4);
    let mut eyes = String::with_capacity(1400);
    let _ = write!(eyes, r#"<g transform="{face}" filter="url(#blue-glow)" fill="none" stroke-linecap="round">"#);
    for (cx, rot) in [(196.0f32, sad), (316.0, -sad)] {
        let _ = write!(
            eyes,
            r#"<g transform="translate({:.2} {:.2}) rotate({rot:.1}) scale(1 {open_y:.4})">"#,
            cx + gx * 0.4,
            240.0 + gy * 0.4 + lift
        );
        if happy {
            let _ = write!(
                eyes,
                r#"<path d="M -22 6 A 22 22 0 0 1 22 6" stroke="{blue}" stroke-width="13"/><path d="M -22 6 A 22 22 0 0 1 22 6" stroke="{core}" stroke-width="5" stroke-opacity="0.85"/>"#
            );
        } else {
            let _ = write!(
                eyes,
                r#"<path d="M -22 6 L -22 -6 A 22 22 0 0 1 22 -6 L 22 6" stroke="{blue}" stroke-width="13"/><path d="M -22 6 L -22 -6 A 22 22 0 0 1 22 -6 L 22 6" stroke="{core}" stroke-width="5" stroke-opacity="0.85"/><g transform="translate({:.2} {:.2}) scale({pupil:.2})"><circle r="8.5" stroke="{blue}" stroke-width="4"/><circle r="8.5" stroke="{core}" stroke-width="1.6" stroke-opacity="0.9"/></g>"#,
                gx * 0.55,
                gy * 0.5
            );
        }
        eyes.push_str("</g>");
    }
    eyes.push_str("</g>");

    // Layer 4: the mouth. A light tube that curves with `smile` (flat at rest, as in `logo.svg`) and opens into
    // a lit pill while speaking (an "o" on alert).
    let mouth_q = (p.mouth * 8.0).round() / 8.0;
    let open = match mode {
        FaceMode::Speaking => (mouth_q - 0.1).max(0.0) * 26.0,
        FaceMode::Alert => 7.0,
        _ => 0.0,
    };
    let curve = ((p.smile - 0.25) * 30.0).round();
    let hw = if happy { 31.0 } else { 29.0 - open * 0.25 };
    let (d, fill) = if open < 0.5 {
        (format!("M {:.1} 0 Q 0 {curve:.1} {hw:.1} 0", -hw), "none")
    } else {
        let h = open / 2.0;
        (
            format!(
                "M {:.1} {:.1} Q 0 {:.1} {hw:.1} {:.1} L {hw:.1} {h:.1} Q 0 {:.1} {:.1} {h:.1} Z",
                -hw,
                -h,
                curve - h,
                -h,
                curve + h + open * 0.3,
                -hw
            ),
            blue.as_str(),
        )
    };
    let mouth = format!(
        r#"<g transform="{face}" filter="url(#blue-glow)" stroke-linecap="round" stroke-linejoin="round"><g transform="translate(256 281)"><path d="{d}" fill="{fill}" fill-opacity="0.3" stroke="{blue}" stroke-width="12"/><path d="{d}" fill="none" stroke="{core}" stroke-width="4.5" stroke-opacity="0.85"/></g></g>"#
    );

    FaceLayers {
        defs,
        parts: [halo, helmet, fx, eyes, mouth],
        offsets: [0.0, float_y, float_y, float_y, float_y],
    }
}

/// The whole robot as one SVG document (the layers of [`face_layers`] stacked with their offsets), for tests
/// and `FACE_DUMP` snapshots. The island itself draws the layers separately.
pub fn robot_svg(anim: &FaceAnim, mode: FaceMode) -> String {
    let l = face_layers(anim, mode);
    let mut s = String::with_capacity(12000);
    s.push_str(SVG_OPEN);
    s.push_str(&l.defs);
    for (part, off) in l.parts.iter().zip(l.offsets) {
        let _ = write!(s, r#"<g transform="translate(0 {off:.2})">{part}</g>"#);
    }
    s.push_str("</svg>");
    s
}

/// Rasterized face layers, cached by SVG text: an LRU of [`FRAME_CACHE`] images shared by all layers. A hit
/// re-uses the image already in gpui's sprite atlas (no raster, no upload); an evicted frame is dropped from
/// the atlas so a long animation doesn't pile up GPU textures.
#[derive(Default)]
pub struct FaceRaster {
    px: u32,
    /// Least recently used first: (hash of the SVG, SVG, image).
    frames: std::collections::VecDeque<(u64, String, Arc<RenderImage>)>,
    /// [`FaceLayers::key`] of the last face [`render_face`] drew.
    pub last_key: Option<u64>,
    /// Rasterizations so far (cache misses), for tests and diagnostics.
    pub rasters: u64,
}

impl FaceRaster {
    /// Image of `svg` at `px` x `px` device pixels.
    pub fn get(&mut self, svg: String, px: u32, window: &mut Window) -> Option<Arc<RenderImage>> {
        if px != self.px {
            for (_, _, old) in self.frames.drain(..) {
                let _ = window.drop_image(old);
            }
            self.px = px;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        svg.hash(&mut h);
        let hash = h.finish();
        if let Some(i) = self.frames.iter().position(|(k, s, _)| *k == hash && *s == svg) {
            let hit = self.frames.remove(i)?;
            let image = hit.2.clone();
            self.frames.push_back(hit);
            return Some(image);
        }
        let image = Arc::new(rasterize(&svg, px)?);
        self.rasters += 1;
        self.frames.push_back((hash, svg, image.clone()));
        while self.frames.len() > FRAME_CACHE {
            if let Some((_, _, old)) = self.frames.pop_front() {
                let _ = window.drop_image(old);
            }
        }
        Some(image)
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

/// The robot at `size` logical pixels: its layers rasterized at the window's device scale (crisp) and stacked,
/// each shifted by its float offset.
pub fn render_face(
    anim: &FaceAnim,
    mode: FaceMode,
    size: f32,
    raster: &mut FaceRaster,
    window: &mut Window,
) -> impl IntoElement {
    let device_px = (size * window.scale_factor()).round() as u32;
    let unit = size / VIEWBOX_SIZE;
    let layers = face_layers(anim, mode);
    raster.last_key = Some(layers.key());
    let mut el = div().relative().size(px(size)).flex_none();
    for (i, off) in layers.offsets.into_iter().enumerate() {
        if let Some(image) = raster.get(layers.doc(i), device_px, window) {
            el = el.child(
                img(image).absolute().left(px(0.0)).top(px(off * unit)).size(px(size)).object_fit(ObjectFit::Contain),
            );
        }
    }
    el
}

/// Whether a render at `now` would draw a different face than the last one [`render_face`] drew. Steps a copy
/// of `anim`, so the idle ticker can skip re-rendering the window when the snapped pose didn't move.
pub fn face_changed(anim: &FaceAnim, mode: FaceMode, level: f32, raster: &FaceRaster, now: Instant) -> bool {
    let mut probe = anim.clone();
    let animating = probe.step(mode, level, (0.0, 0.0), now);
    animating || raster.last_key != Some(face_layers(&probe, mode).key())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_has_distinct_modes() {
        assert_eq!(FaceMode::Idle.palette(), (0x38BDF8, 0xE0F2FE, 0x0EA5E9));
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
        assert!(loud.glow > quiet.glow && loud.pupil > quiet.pupil && loud.brow > quiet.brow && loud.mouth > quiet.mouth);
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
    fn thinking_scan_sweeps_the_visor_and_respects_reduced_motion() {
        let ys: std::collections::BTreeSet<i32> =
            (0..60).filter_map(|i| scan_y(FaceMode::Thinking, i as f32 / 30.0, false)).map(|y| y as i32).collect();
        assert!(ys.len() >= 15, "scan should move smoothly: {ys:?}");
        assert!(ys.iter().all(|y| (176..=326).contains(y)), "scan must stay on the visor: {ys:?}");
        assert_eq!(scan_y(FaceMode::Thinking, 0.5, true), None);
        for mode in FaceMode::ALL.into_iter().filter(|m| *m != FaceMode::Thinking) {
            assert_eq!(scan_y(mode, 0.5, false), None, "{mode:?}");
        }
    }

    #[test]
    fn speaking_mouth_animates_over_time() {
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        let mut mouths = std::collections::HashSet::new();
        for i in 1..90 {
            anim.step(FaceMode::Speaking, 0.0, (0.0, 0.0), t0 + Duration::from_millis(33 * i));
            mouths.insert(face_layers(&anim, FaceMode::Speaking).doc(4));
        }
        assert!(mouths.len() >= 4, "speaking mouth should visibly open and close: {} shapes", mouths.len());
    }

    #[test]
    fn modes_light_up_differently() {
        let t0 = Instant::now();
        let settled = |mode: FaceMode, level: f32| {
            let mut anim = FaceAnim::new(t0);
            anim.next_blink = t0 + Duration::from_secs(3600);
            for i in 1..60 {
                anim.step(mode, level, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
            }
            face_layers(&anim, mode)
        };
        let idle = settled(FaceMode::Idle, 0.0);
        let speak = settled(FaceMode::Speaking, 0.8);
        let listen = settled(FaceMode::Listening, 0.9);
        let happy = settled(FaceMode::Happy, 0.0);
        let worried = settled(FaceMode::Worried, 0.0);
        // Idle is the logo: cyan light, flat closed mouth, no effects.
        assert!(idle.doc(3).contains("#38BDF8") && idle.doc(3).contains("#E0F2FE"));
        assert!(idle.parts[2].is_empty(), "idle draws no ear lights or scan");
        assert!(idle.parts[4].contains(r#"fill="none""#) && idle.parts[4].contains("Q 0 0.0 29.0 0"));
        // Speaking opens the mouth and lights the ears; listening lights the ears.
        assert!(speak.parts[4].contains(" Z") && speak.parts[2].contains("M 114 202"));
        assert!(listen.parts[2].contains("M 114 202"));
        // Happy closes the eyes into arcs and smiles; worried tilts the eyes and frowns.
        assert!(!happy.parts[3].contains("<circle") && happy.parts[4].contains("Q 0 20"));
        assert!(worried.parts[3].contains("rotate(-9") && worried.parts[4].contains("Q 0 -2"));
    }

    #[test]
    fn every_mode_rasterizes_with_eyes_mouth_and_helmet() {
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
            // A lit pixel: opaque and bright in some channel (the visor behind is near black).
            let lit = |xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| {
                xs.flat_map(|x| ys.clone().map(move |y| (x, y))).any(|(x, y)| {
                    let (r, g, b, a) = px(x, y);
                    a > 200 && r.max(g).max(b) > 200
                })
            };
            // Design (196,240) / (316,240) / (256,281) -> canvas (178,294) / (334,294) / (256,347) -> /4 at 128 px.
            assert!(lit(38..52, 64..80), "{mode:?}: left eye missing");
            assert!(lit(77..91, 64..80), "{mode:?}: right eye missing");
            assert!(lit(54..74, 82..93), "{mode:?}: mouth missing");
            // Helmet shell above the visor, and transparent corners (no full-canvas fill).
            assert!(px(64, 30).3 > 250, "{mode:?}: helmet missing");
            assert!(px(2, 2).3 < 80, "{mode:?}: corner not transparent: {:?}", px(2, 2));
        }
        assert!(rasterize(&robot_svg(&FaceAnim::new(t0), FaceMode::Idle), 64).is_some());
        if let Ok(dir) = std::env::var("FACE_DUMP") {
            let _ = std::fs::create_dir_all(&dir);
            for mode in FaceMode::ALL {
                let mut anim = FaceAnim::new(t0);
                for i in 1..40 {
                    anim.step(mode, 0.5, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
                }
                let (w, h, mut rgba) = rasterize_rgba(&robot_svg(&anim, mode), 192).unwrap();
                for chunk in rgba.chunks_exact_mut(4) {
                    let a = chunk[3];
                    if a > 0 && a < 255 {
                        let af = a as f32 / 255.0;
                        chunk[0] = ((chunk[0] as f32 / af).round()).min(255.0) as u8;
                        chunk[1] = ((chunk[1] as f32 / af).round()).min(255.0) as u8;
                        chunk[2] = ((chunk[2] as f32 / af).round()).min(255.0) as u8;
                    }
                }
                image::RgbaImage::from_raw(w, h, rgba).unwrap().save(format!("{dir}/{mode:?}.png")).unwrap();
            }
        }
    }

    /// The island stacks the layers as separate images; stacked, they must draw the same robot as the single
    /// document (premultiplied source-over, offsets zero with reduced motion).
    #[test]
    fn stacked_layers_match_the_single_document() {
        let t0 = Instant::now();
        for mode in FaceMode::ALL {
            let mut anim = FaceAnim::new(t0);
            anim.reduced_motion = true;
            for i in 1..30 {
                anim.step(mode, 0.5, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
            }
            let layers = face_layers(&anim, mode);
            assert_eq!(layers.offsets, [0.0; 5]);
            let mut stack = vec![0u8; 96 * 96 * 4];
            for i in 0..5 {
                let (_, _, src) = rasterize_rgba(&layers.doc(i), 96).unwrap();
                for (d, s) in stack.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
                    let inv = 255 - s[3] as u32;
                    for c in 0..4 {
                        d[c] = (s[c] as u32 + (d[c] as u32 * inv + 127) / 255).min(255) as u8;
                    }
                }
            }
            let (_, _, whole) = rasterize_rgba(&robot_svg(&anim, mode), 96).unwrap();
            let off = stack.iter().zip(&whole).filter(|(a, b)| a.abs_diff(**b) > 6).count();
            assert!(off * 200 < whole.len(), "{mode:?}: {off} of {} channels differ", whole.len());
        }
    }

    #[test]
    fn speaking_rerasters_only_the_moving_layers() {
        // 10 s of speaking at 30 fps: every layer stays compact and total distinct layer docs fit
        // well inside FRAME_CACHE so the LRU never thrashes during speech.
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        let mut seen: [std::collections::HashSet<String>; 5] = Default::default();
        for i in 0..300u32 {
            anim.step(FaceMode::Speaking, 0.0, (0.0, 0.0), t0 + Duration::from_millis(33) * i);
            let layers = face_layers(&anim, FaceMode::Speaking);
            for (d, set) in seen.iter_mut().enumerate() {
                set.insert(layers.doc(d));
            }
        }
        let counts = seen.each_ref().map(|s| s.len());
        let total: usize = counts.iter().sum();
        assert!(counts[0] + counts[1] <= 48, "static layers re-rastered too often: {counts:?}");
        assert!(counts[3] <= 24, "eyes should only pulse in a few steps: {counts:?}");
        assert!(counts[2] >= 2 && counts[4] >= 4, "ear lights and mouth should move: {counts:?}");
        assert!(
            total <= FRAME_CACHE / 2,
            "speaking needs {total} distinct layer frames ({counts:?}), risking LRU thrash (cache holds {FRAME_CACHE})"
        );
    }

    #[test]
    fn every_mode_fits_in_frame_cache_without_thrashing() {
        let t0 = Instant::now();
        for mode in FaceMode::ALL {
            let mut anim = FaceAnim::new(t0);
            let mut seen = std::collections::HashSet::new();
            for i in 0..300u32 {
                let level = if mode == FaceMode::Listening || mode == FaceMode::Speaking {
                    ((i % 15) as f32) / 14.0
                } else {
                    0.0
                };
                anim.step(mode, level, (0.0, 0.0), t0 + Duration::from_millis(33) * i);
                let layers = face_layers(&anim, mode);
                for d in 0..5 {
                    seen.insert(layers.doc(d));
                }
            }
            assert!(
                seen.len() <= FRAME_CACHE,
                "{mode:?} generated {} distinct layer frames (> FRAME_CACHE={FRAME_CACHE})",
                seen.len()
            );
        }
    }

    #[test]
    fn next_wake_advances_past_stale_last() {
        // If `last` is already older than IDLE_FRAME (e.g. an unchanged tick skipped render),
        // `next_wake(now)` must return `now + IDLE_FRAME` rather than a past instant that causes a 16ms busy-spin.
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0);
        let later = t0 + Duration::from_millis(100);
        assert_eq!(anim.next_wake(later), later + IDLE_FRAME);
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
    fn idle_drifts_gently_without_hotkeys() {
        // 10 s of settled idle at the idle tick: the helmet keeps floating and breathing (no mode change
        // needed), while the eye and mouth layers hold one cached frame between blinks, and the face
        // re-renders well below the tick rate.
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        anim.next_blink = t0 + Duration::from_secs(3600);
        for i in 0..60 {
            anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
        }
        let mut prev = String::new();
        let mut renders = 0;
        let (mut floats, mut helmets) = (std::collections::BTreeSet::new(), std::collections::HashSet::new());
        let (mut eyes, mut mouths) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for i in 0..300u64 {
            anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0 + Duration::from_secs(1) + IDLE_FRAME * i as u32);
            let layers = face_layers(&anim, FaceMode::Idle);
            floats.insert(layers.offsets[1].to_bits());
            helmets.insert(layers.doc(1));
            eyes.insert(layers.doc(3));
            mouths.insert(layers.doc(4));
            let svg = robot_svg(&anim, FaceMode::Idle);
            if svg != prev {
                renders += 1;
                prev = svg;
            }
        }
        assert!(floats.len() >= 3, "idle helmet should float: {} offsets", floats.len());
        assert!(helmets.len() >= 2, "idle helmet should breathe: {} frames", helmets.len());
        assert!(eyes.len() <= 2 && mouths.len() <= 2, "settled idle face should be cached: {} / {}", eyes.len(), mouths.len());
        assert!(renders <= 200, "idle face re-rendered {renders} of 300 ticks in 10 s");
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
