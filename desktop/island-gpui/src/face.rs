//! The Relie cyber-visor avatar for the floating island: armored helmet chassis with side cyber-receiver,
//! HUD visor with left targeting-reticle eye, right rotating hexagonal-core eye, and animated voice-wave
//! mouth, with 7 modes, palette, per-mode targets and per-field easing. Each frame [`robot_svg`] writes an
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

    /// `(glow, eye, core)` as 0xRRGGBB for each mode's ambient halo & HUD accent palette.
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

    /// Modes that move on their own (rotating right eye, pulsing glow, animated voice wave) and so need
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
/// Quantization step for the voice-wave amplitude so speaking/listening stay well within [`FRAME_CACHE`].
const WAVE_AMP_STEP: f32 = 1.0 / 4.0;
/// Quantization step in degrees for the right-eye rotation. 3° (20 frames per 60° symmetry) moves the
/// eye's edge by about a third of a device pixel per step at the island's size, so rotation reads as smooth
/// while keeping the rotating-rings layer to 20 cached frames per palette.
const EYE_ROT_STEP_DEG: f32 = 3.0;
/// Number of discrete traveling-wave phases for the voice-wave mouth (12 phases per cycle: smooth glide
/// while keeping `WAVE_AMP_STEP` × `WAVE_PHASES` compact inside [`FRAME_CACHE`]).
const WAVE_PHASES: u32 = 12;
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
    /// Seconds since start at the last step; drives float/breathe, right-eye rotation, and voice wave.
    t: f32,
    blink_until: Option<Instant>,
    double_blink_at: Option<Instant>,
    next_blink: Instant,
    blinks: u32,
    /// `prefers-reduced-motion`: no float, breathing, rotation, or head tilt.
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

/// Static `<defs>` for the cyber-visor avatar. `{GLOW}`, `{ACCENT}`, `{ACCENT_HI}`, and `{ACCENT_LO}` are
/// replaced with the mode's HUD palette (preserving `logo.svg`'s signature cyan in Idle), and `{EYE_*}`
/// switch the cyber-eyes from warm amber to luminous electric blue while speaking.
const SVG_DEFS: &str = r##"<defs><radialGradient id="halo"><stop offset="45%" stop-color="{GLOW}" stop-opacity="{HALO_OP}"/><stop offset="100%" stop-color="{GLOW}" stop-opacity="0"/></radialGradient><clipPath id="visor-clip"><rect x="94" y="124" width="300" height="278" rx="116"/></clipPath><linearGradient id="chassis-main" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#8da4b5"/><stop offset="48%" stop-color="#6e8494"/><stop offset="100%" stop-color="#4c6070"/></linearGradient><linearGradient id="chassis-dark" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#5d7282"/><stop offset="100%" stop-color="#3a4b59"/></linearGradient><linearGradient id="brow-plate" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#9cb3c4"/><stop offset="100%" stop-color="#667c8c"/></linearGradient><radialGradient id="visor-bg" cx="50%" cy="46%" r="62%"><stop offset="0%" stop-color="#1d2a35"/><stop offset="68%" stop-color="#121b23"/><stop offset="100%" stop-color="#0b1117"/></radialGradient><radialGradient id="eye-aura" cx="50%" cy="50%" r="50%"><stop offset="0%" stop-color="{EYE_AURA_HI}" stop-opacity="{EYE_AURA_OP_HI}"/><stop offset="55%" stop-color="{EYE_AURA_LO}" stop-opacity="{EYE_AURA_OP_LO}"/><stop offset="100%" stop-color="{EYE_AURA_LO}" stop-opacity="0"/></radialGradient><radialGradient id="left-pupil" cx="42%" cy="40%" r="56%"><stop offset="0%" stop-color="{EYE_CORE_HI}"/><stop offset="48%" stop-color="{EYE_CORE_MID}"/><stop offset="100%" stop-color="{EYE_CORE_LO}"/></radialGradient><radialGradient id="right-core" cx="44%" cy="42%" r="56%"><stop offset="0%" stop-color="{EYE_CORE_HI}"/><stop offset="52%" stop-color="{EYE_CORE_MID}"/><stop offset="100%" stop-color="{EYE_CORE_LO}"/></radialGradient><linearGradient id="cyan-arc-grad" x1="340" y1="168" x2="326" y2="352" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="{ACCENT_HI}" stop-opacity="0.98"/><stop offset="58%" stop-color="{ACCENT}" stop-opacity="0.92"/><stop offset="100%" stop-color="{ACCENT_LO}" stop-opacity="0.25"/></linearGradient><filter id="hud-glow" x="-35%" y="-35%" width="170%" height="170%"><feGaussianBlur stdDeviation="4" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>"##;

/// Compact armored helmet chassis, sculpted brow plate, side cyber-receiver, and chin armor.
const SVG_CHASSIS: &str = r##"<g id="chassis"><path d="M 68 200 L 50 200 C 42 200 38 205 38 213 L 38 273 C 38 281 42 286 50 286 L 68 286 Z" fill="url(#chassis-main)" stroke="#0c1218" stroke-width="5.5" stroke-linejoin="round"/><g id="cyber-receiver"><path d="M 414 152 L 444 152 C 449 152 453 155 455 160 L 461 178 L 418 178 Z" fill="url(#chassis-dark)" stroke="#0c1218" stroke-width="5" stroke-linejoin="round"/><path d="M 418 286 L 458 286 L 458 308 C 458 317 451 323 442 323 L 416 323 Z" fill="url(#chassis-dark)" stroke="#0c1218" stroke-width="5" stroke-linejoin="round"/><path d="M 464 196 L 472 196 C 477 196 480 200 480 205 L 480 263 C 480 268 477 272 472 272 L 464 272 Z" fill="url(#chassis-main)" stroke="#0c1218" stroke-width="5" stroke-linejoin="round"/><path d="M 416 176 L 458 176 C 464 176 468 181 468 187 L 468 277 C 468 283 464 288 458 288 L 416 288 Z" fill="url(#chassis-main)" stroke="#0c1218" stroke-width="5.5" stroke-linejoin="round"/><rect x="428" y="191" width="28" height="36" rx="5" fill="#465969" stroke="#0c1218" stroke-width="3.5"/><rect x="428" y="238" width="28" height="34" rx="5" fill="#465969" stroke="#0c1218" stroke-width="3.5"/><circle cx="442" cy="255" r="4" fill="{ACCENT}"/></g><rect x="64" y="64" width="360" height="380" rx="154" fill="url(#chassis-main)" stroke="#0c1218" stroke-width="6"/><path d="M 64 272 C 51 275 46 283 47 296 C 53 392 135 456 244 456 C 353 456 435 392 441 296 C 442 283 437 275 424 272 C 420 366 348 432 244 432 C 140 432 68 366 64 272 Z" fill="url(#chassis-dark)" stroke="#0c1218" stroke-width="5.5" stroke-linejoin="round"/><rect x="82" y="108" width="324" height="308" rx="128" fill="#445666" stroke="#0c1218" stroke-width="5"/><path d="M 134 94 C 166 72 204 66 244 66 C 284 66 322 72 354 94 L 344 126 C 314 114 280 110 244 110 C 208 110 174 114 144 126 Z" fill="url(#brow-plate)" stroke="#0c1218" stroke-width="4.5" stroke-linejoin="round"/><path d="M 192 94 L 296 94" stroke="#b8d0e0" stroke-width="3.5" stroke-linecap="round" stroke-opacity="0.65"/><g id="chin-armor"><path d="M 184 398 L 184 416 C 222 429 266 429 304 416 L 304 398 Z" fill="#1e2a34" stroke="#0c1218" stroke-width="4" stroke-linejoin="round"/><line x1="208" y1="412" x2="280" y2="412" stroke="#62788a" stroke-width="3.5" stroke-linecap="round"/></g></g>"##;

/// Visor background fill, subtle glass sheen, and minimal HUD centerline (drawn inside `visor-clip`).
const SVG_VISOR_BG: &str = r##"<rect x="94" y="124" width="300" height="278" fill="url(#visor-bg)"/><path d="M 134 156 A 140 72 0 0 1 354 156" fill="none" stroke="#8fb4cc" stroke-width="3" stroke-opacity="0.18" stroke-linecap="round"/><g id="visor-hud" fill="none"><line x1="244" y1="146" x2="244" y2="294" stroke="#4f6678" stroke-width="1.8" stroke-opacity="0.35"/><path d="M 122 284 A 132 108 0 0 0 366 284" stroke="#5c768a" stroke-width="1.8" stroke-opacity="0.28"/></g>"##;

/// Static reticle rings & crosshairs of the left eye (centered at `(0, 0)` inside `translate(174, 238)`).
const SVG_LEFT_RETICLE: &str = r##"<circle r="46" fill="none" stroke="#8fb0c7" stroke-width="3.5" stroke-dasharray="22 10 8 10" stroke-opacity="0.88"/><g stroke="#b8d4e6" stroke-width="3.5" stroke-linecap="round" stroke-opacity="0.9"><line x1="0" y1="-55" x2="0" y2="-42"/><line x1="0" y1="42" x2="0" y2="55"/><line x1="-55" y1="0" x2="-42" y2="0"/><line x1="42" y1="0" x2="55" y2="0"/></g><circle r="34" fill="#0c141c" stroke="#1e2d3a" stroke-width="2.5"/><circle r="30" fill="none" stroke="{EYE_RING}" stroke-width="5" stroke-opacity="0.95"/>"##;

/// Bold pill voice-wave equalizer bars from `logo.svg`: `(x, base_half_height, stroke_width)`.
const WAVE_BARS: [(i32, f32, f32); 9] = [
    (-64, 7.0, 8.5),
    (-48, 13.0, 8.5),
    (-32, 20.0, 8.5),
    (-16, 15.0, 8.5),
    (0, 27.0, 9.5),
    (16, 16.0, 8.5),
    (32, 21.0, 8.5),
    (48, 12.0, 8.5),
    (64, 7.0, 8.5),
];

/// The character split into independently cached layers, back to front:
/// 0. Ambient halo
/// 1. Chassis + visor background/HUD + left reticle eye + right eye aura/core + orbital HUD arc
/// 2. Right rotating hexagonal-core rings (outer hexagon + counter-rotating inner dashed ring, zero filters)
/// 3. Animated voice-wave mouth
///
/// Isolating the rotating rings (layer 2) from blink/gaze/glow/blur and keeping the voice wave (layer 3)
/// separate prevents frame-cache keys from multiplying across modes, so every mode stays inside [`FRAME_CACHE`].
pub struct FaceLayers {
    /// `<defs>` (gradients, clipPath, and filters) in the mode's palette; every layer document includes them.
    defs: String,
    /// Layer markup in viewBox units, without the float.
    parts: [String; 4],
    /// Vertical offset of each layer in viewBox units.
    pub offsets: [f32; 4],
}

const SVG_CLIP_DEFS: &str =
    r##"<defs><clipPath id="visor-clip"><rect x="94" y="124" width="300" height="278" rx="116"/></clipPath></defs>"##;

impl FaceLayers {
    /// Layer `i` as a standalone SVG document (viewBox 0 0 512 512).
    pub fn doc(&self, i: usize) -> String {
        // Layer 2 (rotating right-eye rings) only needs the static visor clipPath — omitting mode-specific
        // gradients and filters lets all non-speaking modes share the same 20 cached ring frames.
        let defs = if i == 2 { SVG_CLIP_DEFS } else { &self.defs };
        let mut s = String::with_capacity(defs.len() + self.parts[i].len() + 120);
        s.push_str(SVG_OPEN);
        s.push_str(defs);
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

/// Quantized `(outer_hex_deg, inner_ring_deg)` rotation angles for the right-side eye.
/// Both the 6-sided outer hexagon and the 6-dash inner ring (`stroke-dasharray="22.72 9.74"` on `r=31`)
/// have exact 60° rotational symmetry, so wrapping at 60° is seamless and counter-rotating at `-a` keeps
/// the entire rotation loop to 20 unique frames per palette.
fn right_eye_rotation(mode: FaceMode, t: f32, reduced_motion: bool) -> (f32, f32) {
    if reduced_motion {
        return (0.0, 0.0);
    }
    let quant = |deg: f32| {
        let wrapped = deg.rem_euclid(60.0);
        ((wrapped / EYE_ROT_STEP_DEG).round() * EYE_ROT_STEP_DEG).rem_euclid(60.0)
    };
    match mode {
        // Idle keeps a calm, even ambient drift (5 steps/s, one 60° sector every 4 s).
        FaceMode::Idle => {
            let a = quant(t * 15.0);
            (a, -a)
        }
        // Active modes rotate the outer hexagon clockwise and counter-rotate the inner ring.
        FaceMode::Listening => {
            let a = quant(t * 30.0);
            (a, -a)
        }
        FaceMode::Thinking => {
            let a = quant(t * 60.0);
            (a, -a)
        }
        FaceMode::Speaking => {
            let a = quant(t * 36.0);
            (a, -a)
        }
        FaceMode::Alert => {
            let a = quant(t * 75.0);
            (a, -a)
        }
        FaceMode::Happy => (quant(t * 18.0), 0.0),
        FaceMode::Worried => {
            let sway = ((t * 2.0).sin() * 15.0 / EYE_ROT_STEP_DEG).round() * EYE_ROT_STEP_DEG;
            (sway, -sway)
        }
    }
}

/// The character in the pose `anim` is in, as [`FaceLayers`]: the static markup plus the per-frame attributes.
pub fn face_layers(anim: &FaceAnim, mode: FaceMode) -> FaceLayers {
    let p = anim.cur.snapped();
    let (glow, eye, core) = mode.palette();
    let (float_y, breathe) = anim.float();
    let float_y = float_y * (VIEWBOX_SIZE / 256.0);
    let tilt = if anim.reduced_motion { 0.0 } else { p.gaze_x * 2.5 };
    let happy = mode == FaceMode::Happy;
    let speaking = mode == FaceMode::Speaking;
    let glow_c = format!("#{glow:06X}");
    let (accent_c, accent_hi_c, accent_lo_c) = if mode == FaceMode::Idle {
        ("#63cde0".to_string(), "#7ce3f5".to_string(), "#4bb3c9".to_string())
    } else {
        (glow_c.clone(), format!("#{eye:06X}"), format!("#{core:06X}"))
    };
    let (
        halo_op,
        eye_aura_hi,
        eye_aura_lo,
        eye_aura_op_hi,
        eye_aura_op_lo,
        eye_core_hi,
        eye_core_mid,
        eye_core_lo,
        eye_ring,
        eye_hex,
        eye_inner_ring,
        eye_core_stroke,
        spec_fill,
    ) = if speaking {
        (
            "0.52",
            "#38BDF8",
            "#0284C7",
            "0.78",
            "0.30",
            "#F0F9FF",
            "#38BDF8",
            "#0284C7",
            "#38BDF8",
            "#60A5FA",
            "#7DD3FC",
            "#E0F2FE",
            "#F0F9FF",
        )
    } else {
        (
            "0.34",
            "#ff943d",
            "#e86a17",
            "0.48",
            "0.16",
            "#fff4d6",
            "#ff9c47",
            "#d9530f",
            "#f28c38",
            "#f59442",
            "#ffad66",
            "#ffe8c4",
            "#fff7e6",
        )
    };
    let defs = SVG_DEFS
        .replace("{GLOW}", &glow_c)
        .replace("{HALO_OP}", halo_op)
        .replace("{ACCENT}", &accent_c)
        .replace("{ACCENT_HI}", &accent_hi_c)
        .replace("{ACCENT_LO}", &accent_lo_c)
        .replace("{EYE_AURA_HI}", eye_aura_hi)
        .replace("{EYE_AURA_LO}", eye_aura_lo)
        .replace("{EYE_AURA_OP_HI}", eye_aura_op_hi)
        .replace("{EYE_AURA_OP_LO}", eye_aura_op_lo)
        .replace("{EYE_CORE_HI}", eye_core_hi)
        .replace("{EYE_CORE_MID}", eye_core_mid)
        .replace("{EYE_CORE_LO}", eye_core_lo);

    let head_xform = format!("translate(256 256) rotate({tilt:.2}) scale({breathe:.4}) translate(-256 -256)");
    let dynamic_xform = format!("translate(256 256) rotate({tilt:.2}) translate(-256 -256)");
    let open_y = p.eye_open.clamp(0.06, 1.15);
    let gx = p.gaze_x * 9.0;
    let gy = p.gaze_y * 7.5;
    let aura_op = if speaking {
        (((0.62 + p.glow * 0.38).min(1.0)) / 0.125).round() * 0.125
    } else {
        ((0.75 + p.glow * 0.25).min(1.0) / 0.125).round() * 0.125
    };

    // Layer 0: Ambient halo behind the helmet (pulses brighter while speaking).
    let halo_glow_q = if speaking { (p.glow / 0.125).round() * 0.125 } else { p.glow };
    let halo = format!(
        r#"<circle cx="256" cy="256" r="{:.2}" fill="url(#halo)" opacity="{:.3}"/>"#,
        220.0 + halo_glow_q * if speaking { 24.0 } else { 16.0 },
        if speaking { 0.22 + halo_glow_q * 0.36 } else { 0.10 + halo_glow_q * 0.24 }
    );

    // Layer 1: Helmet chassis + clipped visor background, HUD grid, left reticle eye,
    // right eye aura/static ring/blinking core, and orbital HUD arc.
    let chassis = SVG_CHASSIS.replace("{ACCENT}", &accent_c);
    let left_reticle = SVG_LEFT_RETICLE.replace("{EYE_RING}", eye_ring);
    let core_scale = (0.92
        + p.pupil * 0.08
        + if mode == FaceMode::Alert { p.glow * 0.08 } else if speaking { p.glow * 0.14 } else { 0.0 })
    .clamp(0.85, 1.24);
    let core_scale_q = if speaking {
        (core_scale / 0.10).round() * 0.10
    } else {
        (core_scale / 0.05).round() * 0.05
    };
    let rgx = gx * 0.45;
    let rgy = gy * 0.45;

    let mut base = String::with_capacity(5600);
    let _ = write!(base, r#"<g transform="{head_xform}">{chassis}<g clip-path="url(#visor-clip)">{SVG_VISOR_BG}"#);
    let _ = write!(
        base,
        r##"<g id="eye-left" transform="translate(174, 238)"><circle r="{:.1}" fill="url(#eye-aura)" opacity="{aura_op:.3}"/>{left_reticle}"##,
        if speaking { 62.0 } else { 56.0 }
    );
    if happy {
        base.push_str(
            r##"<path d="M -18 5 Q 0 -17 18 5" stroke="#fff4d6" stroke-width="6.5" stroke-linecap="round" fill="none" filter="url(#hud-glow)"/>"##,
        );
    } else {
        let raw_pupil_r = (18.0 * p.pupil).clamp(12.0, 23.0);
        let pupil_r = if speaking { (raw_pupil_r / 2.0).round() * 2.0 } else { raw_pupil_r };
        let spec_r = (pupil_r * 0.30).clamp(3.8, 7.0);
        let spec_off = -pupil_r * 0.28;
        let _ = write!(
            base,
            r##"<g transform="scale(1 {open_y:.4}) translate({gx:.2} {gy:.2})"><circle r="{pupil_r:.2}" fill="url(#left-pupil)" filter="url(#hud-glow)"/><circle cx="{spec_off:.1}" cy="{spec_off:.1}" r="{spec_r:.2}" fill="{spec_fill}" fill-opacity="0.92"/></g>"##
        );
        if p.brow < -0.1 {
            let drop = (-p.brow) * 18.0;
            let _ = write!(
                base,
                r##"<path d="M -56 -56 L 56 -56 L 56 {:.2} L -56 {:.2} Z" fill="#101820" opacity="0.88"/>"##,
                -26.0 + drop,
                -38.0 + drop
            );
        }
    }
    base.push_str("</g>");

    // Right eye aura, static outer HUD ring, blinking octagonal core, and orbital arc.
    let _ = write!(
        base,
        r##"<g id="eye-right-base" transform="translate(314, 238)"><circle r="{:.1}" fill="url(#eye-aura)" opacity="{aura_op:.3}"/><circle r="54" fill="none" stroke="{accent_c}" stroke-width="3.5" stroke-opacity="0.9"/>"##,
        if speaking { 66.0 } else { 60.0 }
    );
    if happy {
        base.push_str(
            r##"<path d="M -20 5 Q 0 -17 20 5" stroke="#fff4d6" stroke-width="6.5" stroke-linecap="round" fill="none" filter="url(#hud-glow)"/>"##,
        );
    } else {
        let _ = write!(
            base,
            r##"<g transform="scale(1 {open_y:.4}) translate({rgx:.2} {rgy:.2}) scale({core_scale_q:.2})"><polygon points="-9,-20 9,-20 20,-9 20,9 9,20 -9,20 -20,9 -20,-9" fill="url(#right-core)" stroke="{eye_core_stroke}" stroke-width="2" filter="url(#hud-glow)"/><circle cx="-4" cy="-4" r="5.5" fill="{spec_fill}" fill-opacity="0.92"/></g>"##
        );
        if p.brow < -0.1 {
            let drop = (-p.brow) * 18.0;
            let _ = write!(
                base,
                r##"<path d="M -60 -60 L 60 -60 L 60 {:.2} L -60 {:.2} Z" fill="#101820" opacity="0.88"/>"##,
                -38.0 + drop,
                -26.0 + drop
            );
        }
    }
    base.push_str(
        r##"</g><path id="orbital-arc" d="M 332 168 C 384 206 382 288 326 350" fill="none" stroke="url(#cyan-arc-grad)" stroke-width="4" stroke-linecap="round" filter="url(#hud-glow)"/></g></g>"##,
    );

    // Layer 2: Right rotating hexagonal-core rings only (no filters, no blink/glow/gaze coupling).
    // Circumference at r=31 is 2*pi*31 = 194.779; 6 dashes of (22.72 + 9.743) = 194.779 -> exact 60° symmetry.
    let (hex_rot, ring_rot) = right_eye_rotation(mode, anim.t, anim.reduced_motion);
    let mut right_eye = String::with_capacity(640);
    let _ = write!(
        right_eye,
        r##"<g transform="{dynamic_xform}"><g clip-path="url(#visor-clip)"><g id="eye-right-rings" transform="translate(314, 238)"><g transform="rotate({hex_rot:.1})"><polygon points="-23,-40 23,-40 46,0 23,40 -23,40 -46,0" fill="none" stroke="{eye_hex}" stroke-width="4" stroke-linejoin="round" stroke-opacity="0.95"/></g><g transform="rotate({ring_rot:.1})"><circle r="31" fill="none" stroke="{eye_inner_ring}" stroke-width="5" stroke-dasharray="22.72 9.74" stroke-opacity="0.9"/></g></g></g></g>"##
    );

    // Layer 3: Animated bold pill voice-wave mouth (clipped to visor).
    let mouth_q = (p.mouth / WAVE_AMP_STEP).round() * WAVE_AMP_STEP;
    let phase_idx: u32 = if anim.reduced_motion {
        0
    } else {
        match mode {
            // Phases per second; WAVE_PHASES (12) phases make one full wave cycle.
            FaceMode::Speaking => ((anim.t * 20.0) as u32) % WAVE_PHASES,
            FaceMode::Listening => ((anim.t * 10.0) as u32) % WAVE_PHASES,
            FaceMode::Thinking => ((anim.t * 12.0) as u32) % WAVE_PHASES,
            FaceMode::Alert => ((anim.t * 16.0) as u32) % WAVE_PHASES,
            // Slow ambient ripple (one cycle every 3 s idle, 2 s happy).
            FaceMode::Idle => ((anim.t * 4.0) as u32) % WAVE_PHASES,
            FaceMode::Happy => ((anim.t * 6.0) as u32) % WAVE_PHASES,
            FaceMode::Worried => 0,
        }
    };
    let phase_rad = (phase_idx as f32 / WAVE_PHASES as f32) * std::f32::consts::TAU;

    let mut wave = String::with_capacity(1800);
    let _ = write!(
        wave,
        r##"<g transform="{dynamic_xform}"><g clip-path="url(#visor-clip)"><g id="voice-wave" transform="translate(244, 342)" stroke-linecap="round"><circle cx="-82" cy="0" r="4.5" fill="{accent_c}"/>"##
    );

    // Compute per-bar half-heights based on mode, quantized mouth amplitude, and quantized wave phase.
    let mut heights = [0.0f32; 9];
    for (idx, &(_x, base_h, _w)) in WAVE_BARS.iter().enumerate() {
        let h = match mode {
            // Calm, compact resting equalizer in Idle so active speech stands out unmistakably.
            FaceMode::Idle => {
                let ripple = 0.8 + 0.2 * (phase_rad + idx as f32 * 0.7).sin();
                (base_h * 0.45 * ripple).clamp(3.5, 13.0)
            }
            FaceMode::Happy => {
                let ripple = 0.85 + 0.15 * (phase_rad + idx as f32 * 0.7).sin();
                (base_h * 0.72 * ripple).clamp(4.0, 22.0)
            }
            FaceMode::Worried => (base_h * 0.35).clamp(3.0, 11.0),
            FaceMode::Thinking => {
                let pos = (idx as f32 / 8.0) * std::f32::consts::TAU;
                let scan = 0.45 + 0.55 * (0.5 + 0.5 * (pos - phase_rad).cos()).powi(2);
                (base_h * scan).clamp(4.0, 28.0)
            }
            FaceMode::Listening => {
                let env = 0.52 + mouth_q * 0.78;
                let ripple = 0.72 + 0.28 * (phase_rad + idx as f32 * 0.85).sin();
                (base_h * env * ripple).clamp(4.0, 32.0)
            }
            FaceMode::Speaking => {
                // Energetic traveling multi-harmonic equalizer wave sweeping across all 9 bars.
                let env = 0.48 + mouth_q * 0.88;
                let norm = (idx as f32 - 4.0) / 4.0;
                let window = 1.0 - 0.35 * norm * norm;
                let w1 = 0.5 + 0.5 * (phase_rad + idx as f32 * 1.15).sin();
                let w2 = 0.5 + 0.5 * (phase_rad * 2.0 - idx as f32 * 0.9).cos();
                let peak = 6.0 + 28.0 * window * (0.62 * w1 + 0.38 * w2);
                (peak * env).clamp(4.0, 36.0)
            }
            FaceMode::Alert => {
                let pulse = 0.75 + 0.32 * (phase_rad + idx as f32 * 0.65).sin().abs();
                (base_h * pulse).clamp(4.0, 32.0)
            }
        };
        heights[idx] = (h * 2.0).round() * 0.5;
    }

    let (bar_edge, bar_mid, bar_inner, bar_center_side, bar_center) = if speaking {
        ("#0284C7", "#0EA5E9", "#38BDF8", "#7DD3FC", "#E0F2FE")
    } else {
        ("#f28c38", "#f59b4c", "#ffa857", "#ffad66", "#ffd299")
    };

    // Outer bars (indices 0..3 and 6..9)
    for (idx, &(x, _base_h, w)) in WAVE_BARS.iter().enumerate() {
        if (3..=5).contains(&idx) {
            continue;
        }
        let h = heights[idx];
        let color = if idx == 0 || idx == 8 {
            bar_edge
        } else if idx == 2 || idx == 6 {
            bar_inner
        } else {
            bar_mid
        };
        let _ = write!(wave, r##"<line x1="{x}" y1="-{h:.1}" x2="{x}" y2="{h:.1}" stroke="{color}" stroke-width="{w}"/>"##);
    }

    // Draw the 3 central bars (x = -16, 0, 16) inside a single glowing <g> so resvg's objectBoundingBox
    // filter has non-zero width and never clips vertical lines.
    wave.push_str(r#"<g filter="url(#hud-glow)">"#);
    for (idx, color) in [(3usize, bar_center_side), (4, bar_center), (5, bar_center_side)] {
        let (x, _base_h, w) = WAVE_BARS[idx];
        let h = heights[idx];
        let _ = write!(wave, r##"<line x1="{x}" y1="-{h:.1}" x2="{x}" y2="{h:.1}" stroke="{color}" stroke-width="{w}"/>"##);
    }
    wave.push_str("</g>");

    // Right outer cyan dot
    let _ = write!(wave, r##"<circle cx="82" cy="0" r="4.5" fill="{accent_c}"/></g></g></g>"##);

    FaceLayers { defs, parts: [halo, base, right_eye, wave], offsets: [0.0, float_y, float_y, float_y] }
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
    fn right_eye_rotates_in_active_modes_and_respects_reduced_motion() {
        let (h0, r0) = right_eye_rotation(FaceMode::Thinking, 0.0, false);
        let (h1, r1) = right_eye_rotation(FaceMode::Thinking, 0.1, false);
        assert_ne!(h0, h1, "thinking mode should rotate outer right-eye hexagon");
        assert_ne!(r0, r1, "thinking mode should counter-rotate inner right-eye rings");
        assert_eq!(right_eye_rotation(FaceMode::Thinking, 0.5, true), (0.0, 0.0));
        // Thinking advances at least every 1/20 s (no multi-hundred-ms stalls between steps).
        let steps = (0..30).map(|i| right_eye_rotation(FaceMode::Thinking, i as f32 / 30.0, false)).collect::<Vec<_>>();
        assert!(steps.windows(2).filter(|w| w[0] != w[1]).count() >= 15, "{steps:?}");
        assert_ne!(right_eye_rotation(FaceMode::Idle, 0.0, false), right_eye_rotation(FaceMode::Idle, 2.0, false));
    }

    #[test]
    fn speaking_wave_mouth_animates_over_time() {
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        anim.step(FaceMode::Speaking, 0.6, (0.0, 0.0), t0 + Duration::from_millis(100));
        let wave_a = face_layers(&anim, FaceMode::Speaking).doc(3);
        anim.step(FaceMode::Speaking, 0.6, (0.0, 0.0), t0 + Duration::from_millis(350));
        let wave_b = face_layers(&anim, FaceMode::Speaking).doc(3);
        assert_ne!(wave_a, wave_b, "speaking voice-wave mouth should visibly modulate over time");
    }

    #[test]
    fn speaking_uses_blue_pulsing_eyes_and_distinct_wave_from_idle() {
        let t0 = Instant::now();
        let mut idle_anim = FaceAnim::new(t0);
        idle_anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0 + Duration::from_millis(100));
        let idle_svg = robot_svg(&idle_anim, FaceMode::Idle);

        let mut speak_anim = FaceAnim::new(t0);
        speak_anim.step(FaceMode::Speaking, 0.8, (0.0, 0.0), t0 + Duration::from_millis(100));
        let speak_svg = robot_svg(&speak_anim, FaceMode::Speaking);

        assert!(idle_svg.contains("#ff9c47") && !idle_svg.contains("#0284C7"), "idle eyes should stay warm amber");
        assert!(speak_svg.contains("#38BDF8") && speak_svg.contains("#0284C7"), "speaking eyes and wave should glow blue");
        assert_ne!(
            face_layers(&idle_anim, FaceMode::Idle).doc(3),
            face_layers(&speak_anim, FaceMode::Speaking).doc(3),
            "speaking voice wave should differ clearly from idle"
        );
    }

    #[test]
    fn every_mode_rasterizes_with_eyes_wave_and_chassis() {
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
            // Left eye region (~174,238 in 512 -> ~43,59 at 128px) and right eye region (~314,238 -> ~78,59).
            let left_eye = (36..50).flat_map(|x| (52..66).map(move |y| (x, y))).any(|(x, y)| px(x, y).3 > 200);
            let right_eye = (72..86).flat_map(|x| (52..66).map(move |y| (x, y))).any(|(x, y)| px(x, y).3 > 200);
            let wave_mouth = (52..70).flat_map(|x| (80..92).map(move |y| (x, y))).any(|(x, y)| px(x, y).3 > 200);
            assert!(left_eye, "{mode:?}: left eye assembly missing");
            assert!(right_eye, "{mode:?}: right eye assembly missing");
            assert!(wave_mouth, "{mode:?}: voice-wave mouth missing");
            // Outer corner should be transparent (no full-canvas fill).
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
            assert_eq!(layers.offsets, [0.0; 4]);
            let mut stack = vec![0u8; 96 * 96 * 4];
            for i in 0..4 {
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
        let mut seen: [std::collections::HashSet<String>; 4] = Default::default();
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
        assert!(counts[2] <= 20, "rotating rings should stay within 20 frames (60 deg / 3 deg): {counts:?}");
        assert!(counts[2] >= 10 && counts[3] >= 10, "eye and wave should move smoothly: {counts:?}");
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
                // Layer 2 (rotating rings) must never carry software Gaussian blur filters.
                assert!(!layers.doc(2).contains("feGaussianBlur"), "{mode:?}: layer 2 should not contain blur filters");
                for d in 0..4 {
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
    fn inner_ring_wraps_seamlessly_at_60_deg_and_next_wake_advances_past_stale_last() {
        // 6 dashes of (22.72 + 9.74) around r=31 (circumference 2*pi*31 = 194.779) = exact 60° symmetry.
        let circ = std::f32::consts::TAU * 31.0;
        let six_periods = 6.0 * (22.72 + 9.74);
        assert!((circ - six_periods).abs() < 0.05, "circumference {circ} vs 6 dashes {six_periods}");

        // Rotation wraps cleanly inside [0, 60) and (-60, 0] with no 180° seam mismatch.
        for mode in FaceMode::ALL {
            for i in 0..200 {
                let (h, r) = right_eye_rotation(mode, i as f32 * 0.05, false);
                assert!(h > -60.0 && h < 60.0, "{mode:?}: hex_rot out of range: {h}");
                assert!(r > -60.0 && r < 60.0, "{mode:?}: ring_rot out of range: {r}");
            }
        }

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
        // 10 s of settled idle at the idle tick: the face keeps an ambient drift (no mode change needed) but
        // re-renders well below the tick rate, and the chassis layer is only re-rastered by the float.
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        anim.next_blink = t0 + Duration::from_secs(3600);
        for i in 0..60 {
            anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
        }
        let mut prev = String::new();
        let mut renders = 0;
        let (mut eye, mut wave) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for i in 0..300u64 {
            anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0 + Duration::from_secs(1) + IDLE_FRAME * i as u32);
            let layers = face_layers(&anim, FaceMode::Idle);
            eye.insert(layers.doc(2));
            wave.insert(layers.doc(3));
            let svg = robot_svg(&anim, FaceMode::Idle);
            if svg != prev {
                renders += 1;
                prev = svg;
            }
        }
        assert!(eye.len() >= 10, "idle right eye should drift: {} frames", eye.len());
        assert!(wave.len() >= 10, "idle voice wave should ripple: {} frames", wave.len());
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
