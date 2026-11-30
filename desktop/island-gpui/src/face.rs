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
                (0.45 * (t * 8.5).sin().abs() * (0.6 + 0.4 * (t * 2.4).sin()) + 0.04 * (t * 21.0).sin()).max(0.0)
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
            glow: 0.55 + 0.35 * (t * 2.5).sin().abs(),
            ..base
        },
        FaceMode::Happy => Targets { eye_open: 0.35, smile: 0.9, mouth: 0.12, glow: 0.6, gaze_y: 0.0, ..base },
        FaceMode::Worried => Targets { brow: -0.65, smile: -0.5, eye_open: 0.92, glow: 0.4, ..base },
    }
}

/// Pose snap for drawing (see [`Targets::snapped`]).
const POSE_STEP: f32 = 1.0 / 32.0;
/// Quantization step for the voice-wave amplitude so speaking reuses cached layer frames.
const WAVE_AMP_STEP: f32 = 1.0 / 8.0;
/// Quantization step in degrees for the right-eye rotation (15° = 4 frames per 60° hexagon symmetry).
const EYE_ROT_STEP_DEG: f32 = 15.0;
/// Number of discrete traveling-wave phases for the voice-wave mouth.
const WAVE_PHASES: u32 = 6;
/// Rendered frames kept by [`FaceRaster`] (about 25 KB of atlas each at 80 x 80 device px).
const FRAME_CACHE: usize = 96;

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
            wake = wake.min(self.last.unwrap_or(now) + IDLE_FRAME);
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
/// replaced with the mode's HUD palette (preserving `relie.svg`'s signature cyan in Idle).
const SVG_DEFS: &str = r##"<defs><radialGradient id="halo"><stop offset="45%" stop-color="{GLOW}" stop-opacity="0.34"/><stop offset="100%" stop-color="{GLOW}" stop-opacity="0"/></radialGradient><clipPath id="visor-clip"><rect x="122" y="72" width="268" height="364" rx="134"/></clipPath><radialGradient id="visor-bg" cx="50%" cy="44%" r="60%"><stop offset="0%" stop-color="#1e2a34"/><stop offset="68%" stop-color="#141d24"/><stop offset="100%" stop-color="#0e151b"/></radialGradient><radialGradient id="left-eye-aura" cx="50%" cy="50%" r="50%"><stop offset="0%" stop-color="#ff8c38" stop-opacity="0.45"/><stop offset="55%" stop-color="#e86a17" stop-opacity="0.16"/><stop offset="100%" stop-color="#e86a17" stop-opacity="0"/></radialGradient><radialGradient id="left-pupil" cx="44%" cy="42%" r="54%"><stop offset="0%" stop-color="#ffd9a8"/><stop offset="55%" stop-color="#ff943d"/><stop offset="100%" stop-color="#d95814"/></radialGradient><radialGradient id="right-eye-aura" cx="50%" cy="50%" r="50%"><stop offset="0%" stop-color="#ff9d47" stop-opacity="0.42"/><stop offset="58%" stop-color="#e87424" stop-opacity="0.18"/><stop offset="100%" stop-color="#e87424" stop-opacity="0"/></radialGradient><radialGradient id="right-core" cx="45%" cy="45%" r="55%"><stop offset="0%" stop-color="#ffe0b3"/><stop offset="62%" stop-color="#ffac63"/><stop offset="100%" stop-color="#f28436"/></radialGradient><linearGradient id="cyan-arc-grad" x1="336" y1="180" x2="328" y2="380" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="{ACCENT_HI}" stop-opacity="0.95"/><stop offset="55%" stop-color="{ACCENT}" stop-opacity="0.95"/><stop offset="100%" stop-color="{ACCENT_LO}" stop-opacity="0.35"/></linearGradient><filter id="hud-glow" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="3" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>"##;

/// Armored helmet chassis, side cyber-receiver, and chin armor (static geometry from `relie.svg`).
const SVG_CHASSIS: &str = r##"<g id="chassis"><path d="M 100 188 L 91 188 C 85 188 82 192 82 198 L 82 252 C 82 258 85 262 91 262 L 100 262 Z" fill="#758a99" stroke="#0c1218" stroke-width="3" stroke-linejoin="round"/><g id="cyber-receiver"><path d="M 402 130 L 434 130 C 438 130 441 132 443 136 L 450 156 L 410 156 Z" fill="#536675" stroke="#0c1218" stroke-width="3" stroke-linejoin="round"/><path d="M 426 130 L 436 130 L 441 142 L 429 142 Z" fill="#758a99" stroke="#0c1218" stroke-width="2" stroke-linejoin="round"/><path d="M 412 266 L 452 266 L 452 288 C 452 296 446 301 438 301 L 414 301 Z" fill="#536675" stroke="#0c1218" stroke-width="3" stroke-linejoin="round"/><path d="M 466 172 L 473 172 C 477 172 480 175 480 180 L 480 242 C 480 247 477 250 473 250 L 466 250 Z" fill="#758a99" stroke="#0c1218" stroke-width="3" stroke-linejoin="round"/><path d="M 408 156 L 458 156 C 464 156 468 160 468 166 L 468 258 C 468 264 464 268 458 268 L 412 268 Z" fill="#758a99" stroke="#0c1218" stroke-width="3" stroke-linejoin="round"/><rect x="424" y="168" width="34" height="42" rx="4" fill="#536675" stroke="#0c1218" stroke-width="2.2"/><rect x="424" y="220" width="34" height="34" rx="4" fill="#536675" stroke="#0c1218" stroke-width="2.2"/><rect x="445" y="241" width="8" height="8" rx="1.5" fill="#425361" stroke="#0c1218" stroke-width="1.6"/></g><rect x="98" y="28" width="316" height="436" rx="158" fill="#758a99" stroke="#0c1218" stroke-width="3.2"/><path d="M 158 64 L 164 72 C 170 74 176 72 182 68 C 228 42 284 42 330 68 C 336 72 342 74 348 72 L 354 64" fill="none" stroke="#0c1218" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M 98 280 C 86 282 81 288 81 300 C 84 406 160 482 256 482 C 352 482 428 406 431 300 C 431 288 426 282 414 280 C 414 386 346 462 256 462 C 166 462 98 386 98 280 Z" fill="#566978" stroke="#0c1218" stroke-width="3.2" stroke-linejoin="round"/><rect x="112" y="60" width="288" height="386" rx="144" fill="#566978" stroke="#0c1218" stroke-width="2.6"/><g id="chin-armor"><path d="M 192 404 L 192 422 C 232 436 280 436 320 422 L 320 404" fill="none" stroke="#0c1218" stroke-width="2.6" stroke-linejoin="round"/><path d="M 200 404 L 200 416 C 236 427 276 427 312 416 L 312 404 Z" fill="#24303a" stroke="#0c1218" stroke-width="2.2" stroke-linejoin="round"/><line x1="208" y1="414" x2="216" y2="416" stroke="#62788a" stroke-width="2.2" stroke-linecap="round"/><line x1="296" y1="416" x2="304" y2="414" stroke="#62788a" stroke-width="2.2" stroke-linecap="round"/><path d="M 166 431 L 166 410 C 166 408 168 407 170 407 L 179 407 C 181 407 182 408 182 410 L 182 438" fill="#445563" stroke="#0c1218" stroke-width="2.4" stroke-linejoin="round"/><path d="M 346 431 L 346 410 C 346 408 344 407 342 407 L 333 407 C 331 407 330 408 330 410 L 330 438" fill="#445563" stroke="#0c1218" stroke-width="2.4" stroke-linejoin="round"/></g></g>"##;

/// Visor background fill and HUD grid lines (drawn inside `visor-clip`).
const SVG_VISOR_BG: &str = r##"<rect x="122" y="72" width="268" height="364" fill="url(#visor-bg)"/><g id="visor-hud" fill="none"><line x1="256" y1="112" x2="256" y2="336" stroke="#4f6678" stroke-width="1" stroke-opacity="0.45"/><path d="M 148 206 A 110 110 0 0 1 364 206" stroke="#5c768a" stroke-width="1" stroke-opacity="0.4"/><path d="M 192 180 A 72 72 0 0 1 320 180" stroke="#5c768a" stroke-width="0.9" stroke-opacity="0.32"/><path d="M 176 146 A 98 98 0 0 1 200 130" stroke="#6d8ba1" stroke-width="3.5" stroke-opacity="0.32"/><path d="M 326 138 A 98 98 0 0 1 344 156" stroke="#6d8ba1" stroke-width="2" stroke-opacity="0.3"/><line x1="162" y1="112" x2="350" y2="112" stroke="#4f6678" stroke-width="0.8" stroke-opacity="0.25"/><path d="M 144 300 A 120 120 0 0 0 368 300" stroke="#5c768a" stroke-width="1.1" stroke-opacity="0.35"/></g>"##;

/// Static reticle rings & crosshairs of the left eye (centered at `(0, 0)` inside `translate(185, 258)`).
const SVG_LEFT_RETICLE: &str = r##"<circle r="54" fill="url(#left-eye-aura)"/><circle r="54" fill="none" stroke="#8fa8bd" stroke-width="1.8" stroke-dasharray="1.5 5.2" stroke-opacity="0.8"/><circle r="47" fill="none" stroke="#6c8499" stroke-width="3" stroke-dasharray="1.2 2.4" stroke-opacity="0.65"/><circle r="47" fill="none" stroke="#9bb5c9" stroke-width="1.2" stroke-dasharray="32 41.8" stroke-dashoffset="16" stroke-opacity="0.85"/><circle r="41" fill="none" stroke="#96b0c4" stroke-width="1.5" stroke-opacity="0.9"/><circle r="35" fill="none" stroke="#0d141a" stroke-width="6.5"/><circle r="37.5" fill="none" stroke="#d9823b" stroke-width="0.9" stroke-opacity="0.65"/><circle r="27" fill="none" stroke="#8fa8bd" stroke-width="2.4" stroke-dasharray="1 2.2" stroke-opacity="0.85"/><circle r="23.5" fill="none" stroke="#627b8f" stroke-width="1" stroke-opacity="0.8"/><circle r="19" fill="none" stroke="#eb8938" stroke-width="1.6" stroke-opacity="0.9"/><g stroke="#b2cadc" stroke-width="1.4" stroke-linecap="round" stroke-opacity="0.85"><line x1="0" y1="-63" x2="0" y2="-52"/><line x1="0" y1="52" x2="0" y2="63"/><line x1="-63" y1="0" x2="-52" y2="0"/><line x1="52" y1="0" x2="63" y2="0"/><line x1="-35" y1="-35" x2="-30" y2="-30"/><line x1="35" y1="-35" x2="30" y2="-30"/><line x1="-35" y1="35" x2="-30" y2="30"/><line x1="35" y1="35" x2="30" y2="30"/></g>"##;

/// Base voice-wave equalizer bars from `relie.svg`: `(x, base_half_height, stroke_width)`.
const WAVE_BARS: [(i32, f32, f32); 23] = [
    (-68, 2.0, 2.0),
    (-62, 3.5, 2.0),
    (-56, 5.5, 2.0),
    (-50, 8.0, 2.0),
    (-44, 12.0, 2.2),
    (-38, 16.0, 2.2),
    (-32, 11.0, 2.2),
    (-26, 7.0, 2.2),
    (-20, 13.0, 2.2),
    (-14, 19.0, 2.2),
    (-8, 27.0, 2.4),
    (-2, 35.0, 2.5),
    (4, 25.0, 2.4),
    (10, 17.0, 2.2),
    (16, 11.0, 2.2),
    (22, 7.0, 2.2),
    (28, 10.0, 2.2),
    (34, 16.0, 2.2),
    (40, 12.0, 2.2),
    (46, 8.0, 2.0),
    (52, 5.5, 2.0),
    (58, 3.5, 2.0),
    (64, 2.0, 2.0),
];

/// The character split into independently cached layers, back to front:
/// 0. Ambient halo
/// 1. Chassis + visor background/HUD + left reticle eye
/// 2. Right rotating hexagonal-core eye + orbital HUD arc
/// 3. Animated voice-wave mouth
///
/// Keeping the rotating right eye and the animated voice-wave mouth on separate layers prevents their
/// frame-cache keys from multiplying during speech/thinking animations.
pub struct FaceLayers {
    /// `<defs>` (gradients, clipPath, and filters) in the mode's palette; every layer document includes them.
    defs: String,
    /// Layer markup in viewBox units, without the float.
    parts: [String; 4],
    /// Vertical offset of each layer in viewBox units.
    pub offsets: [f32; 4],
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

/// Quantized `(outer_hex_deg, inner_ring_deg)` rotation angles for the right-side eye.
fn right_eye_rotation(mode: FaceMode, t: f32, reduced_motion: bool) -> (f32, f32) {
    if reduced_motion {
        return (0.0, 0.0);
    }
    let quant = |deg: f32, period: f32| {
        let wrapped = deg.rem_euclid(period);
        ((wrapped / EYE_ROT_STEP_DEG).round() * EYE_ROT_STEP_DEG).rem_euclid(period)
    };
    match mode {
        // Idle stays calm (gentle drift every few seconds) so settled idle rarely re-rasters.
        FaceMode::Idle => (0.0, 0.0),
        // Active modes rotate outer hexagons clockwise and inner mechanical rings counter-clockwise.
        FaceMode::Listening => (quant(t * 30.0, 60.0), -quant(t * 45.0, 180.0)),
        FaceMode::Thinking => (quant(t * 60.0, 60.0), -quant(t * 90.0, 180.0)),
        FaceMode::Speaking => (quant(t * 36.0, 60.0), -quant(t * 36.0, 60.0)),
        FaceMode::Alert => (quant(t * 75.0, 60.0), -quant(t * 75.0, 180.0)),
        FaceMode::Happy => (quant(t * 18.0, 60.0), 0.0),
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
    let glow_c = format!("#{glow:06X}");
    let (accent_c, accent_hi_c, accent_lo_c) = if mode == FaceMode::Idle {
        ("#63cde0".to_string(), "#7ce3f5".to_string(), "#4bb3c9".to_string())
    } else {
        (glow_c.clone(), format!("#{eye:06X}"), format!("#{core:06X}"))
    };
    let defs = SVG_DEFS
        .replace("{GLOW}", &glow_c)
        .replace("{ACCENT}", &accent_c)
        .replace("{ACCENT_HI}", &accent_hi_c)
        .replace("{ACCENT_LO}", &accent_lo_c);

    let head_xform = format!("translate(256 256) rotate({tilt:.2}) scale({breathe:.4}) translate(-256 -256)");
    let dynamic_xform = format!("translate(256 256) rotate({tilt:.2}) translate(-256 -256)");
    let open_y = p.eye_open.clamp(0.06, 1.15);
    let gx = p.gaze_x * 9.0;
    let gy = p.gaze_y * 7.5;

    // Layer 0: Ambient halo behind the helmet.
    let halo = format!(
        r#"<circle cx="256" cy="256" r="{:.2}" fill="url(#halo)" opacity="{:.3}"/>"#,
        220.0 + p.glow * 16.0,
        0.10 + p.glow * 0.24
    );

    // Layer 1: Helmet chassis + clipped visor background, HUD grid, and left targeting-reticle eye.
    let mut base = String::with_capacity(5200);
    let _ = write!(base, r#"<g transform="{head_xform}">{SVG_CHASSIS}<g clip-path="url(#visor-clip)">{SVG_VISOR_BG}"#);
    let _ = write!(base, r#"<g id="eye-left" transform="translate(185, 258)">{SVG_LEFT_RETICLE}"#);
    if happy {
        base.push_str(
            r##"<path d="M -18 4 Q 0 -16 18 4" stroke="#ffd9a8" stroke-width="5.5" stroke-linecap="round" fill="none" filter="url(#hud-glow)"/>"##,
        );
    } else {
        let pupil_r = (14.0 * p.pupil).clamp(9.0, 18.0);
        let inner_r = (pupil_r * 0.43).clamp(4.0, 8.0);
        let _ = write!(
            base,
            r##"<g transform="scale(1 {open_y:.4}) translate({gx:.2} {gy:.2})"><circle r="{pupil_r:.2}" fill="url(#left-pupil)" filter="url(#hud-glow)"/><circle r="{inner_r:.2}" fill="#ffcf96" fill-opacity="0.85"/></g>"##
        );
        if p.brow < -0.1 {
            let drop = (-p.brow) * 18.0;
            let _ = write!(
                base,
                r##"<path d="M -56 -56 L 56 -56 L 56 {:.2} L -56 {:.2} Z" fill="#111920" opacity="0.85"/>"##,
                -30.0 + drop,
                -42.0 + drop
            );
        }
    }
    base.push_str("</g></g></g>");

    // Layer 2: Right rotating hexagonal-core eye + cyan orbital arc (clipped to visor).
    let (hex_rot, ring_rot) = right_eye_rotation(mode, anim.t, anim.reduced_motion);
    let core_scale = (0.92 + p.pupil * 0.08 + if mode == FaceMode::Alert { p.glow * 0.08 } else { 0.0 }).clamp(0.85, 1.18);
    let core_scale_q = (core_scale / 0.05).round() * 0.05;
    let aura_op = ((0.75 + p.glow * 0.25).min(1.0) / 0.125).round() * 0.125;
    let rgx = gx * 0.45;
    let rgy = gy * 0.45;

    let mut right_eye = String::with_capacity(2200);
    let _ = write!(
        right_eye,
        r##"<g transform="{dynamic_xform}"><g clip-path="url(#visor-clip)"><g id="eye-right" transform="translate(328, 258)"><circle r="68" fill="url(#right-eye-aura)" opacity="{aura_op:.3}"/><circle r="66" fill="none" stroke="{accent_c}" stroke-width="1.8" stroke-opacity="0.9"/>"##
    );
    // Outer rotating hexagonal assembly + tick marks
    let _ = write!(
        right_eye,
        r##"<g transform="rotate({hex_rot:.1})"><polygon points="-28,-54 28,-54 58,0 28,54 -28,54 -58,0" fill="none" stroke="#f29446" stroke-width="1.8" stroke-linejoin="round" stroke-opacity="0.9"/><polygon points="-25,-48 25,-48 52,0 25,48 -25,48 -52,0" fill="none" stroke="#ffba7a" stroke-width="1.1" stroke-dasharray="28 6 12 6" stroke-linejoin="round" stroke-opacity="0.8"/><g stroke="#ffad66" stroke-width="1.4" stroke-linecap="round" stroke-opacity="0.85"><line x1="-4.5" y1="-61" x2="-4.5" y2="-57"/><line x1="-1.5" y1="-61" x2="-1.5" y2="-57"/><line x1="1.5" y1="-61" x2="1.5" y2="-57"/><line x1="4.5" y1="-61" x2="4.5" y2="-57"/><line x1="-4.5" y1="57" x2="-4.5" y2="61"/><line x1="-1.5" y1="57" x2="-1.5" y2="61"/><line x1="1.5" y1="57" x2="1.5" y2="61"/><line x1="4.5" y1="57" x2="4.5" y2="61"/></g></g>"##
    );
    // Counter-rotating inner mechanical rings
    let _ = write!(
        right_eye,
        r##"<g transform="rotate({ring_rot:.1})"><circle r="39" fill="none" stroke="#e88738" stroke-width="5.5" stroke-dasharray="18 4 6 3 14 5" stroke-opacity="0.8"/><circle r="34" fill="none" stroke="#ffba7a" stroke-width="2" stroke-dasharray="1.4 2.6" stroke-opacity="0.85"/><circle r="30.5" fill="none" stroke="#f79b4d" stroke-width="1.6" stroke-opacity="0.95"/></g>"##
    );
    // Octagonal glowing core (blinks with open_y, subtle gaze shift & core pulse)
    if happy {
        right_eye.push_str(
            r##"<path d="M -22 6 Q 0 -18 22 6" stroke="#ffe0b3" stroke-width="6" stroke-linecap="round" fill="none" filter="url(#hud-glow)"/>"##,
        );
    } else {
        let _ = write!(
            right_eye,
            r##"<g transform="scale(1 {open_y:.4}) translate({rgx:.2} {rgy:.2}) scale({core_scale_q:.2})"><polygon points="-10,-23 10,-23 23,-10 23,10 10,23 -10,23 -23,10 -23,-10" fill="url(#right-core)" stroke="#ffe2ba" stroke-width="1.2" filter="url(#hud-glow)"/></g>"##
        );
        if p.brow < -0.1 {
            let drop = (-p.brow) * 20.0;
            let _ = write!(
                right_eye,
                r##"<path d="M -68 -68 L 68 -68 L 68 {:.2} L -68 {:.2} Z" fill="#111920" opacity="0.85"/>"##,
                -44.0 + drop,
                -30.0 + drop
            );
        }
    }
    right_eye.push_str(
        r##"</g><path id="orbital-arc" d="M 338 184 C 392 224 388 308 326 382" fill="none" stroke="url(#cyan-arc-grad)" stroke-width="2.2" stroke-linecap="round" filter="url(#hud-glow)"/></g></g>"##,
    );

    // Layer 3: Animated voice-wave mouth (clipped to visor).
    let mouth_q = (p.mouth / WAVE_AMP_STEP).round() * WAVE_AMP_STEP;
    let phase_idx: u32 = if anim.reduced_motion {
        0
    } else {
        match mode {
            FaceMode::Speaking => ((anim.t * 10.0) as u32) % WAVE_PHASES,
            FaceMode::Listening => ((anim.t * 5.0) as u32) % WAVE_PHASES,
            FaceMode::Thinking => ((anim.t * 6.0) as u32) % WAVE_PHASES,
            FaceMode::Alert => ((anim.t * 8.0) as u32) % WAVE_PHASES,
            FaceMode::Idle | FaceMode::Happy | FaceMode::Worried => 0,
        }
    };
    let phase_rad = (phase_idx as f32 / WAVE_PHASES as f32) * std::f32::consts::TAU;

    let mut wave = String::with_capacity(2800);
    let _ = write!(
        wave,
        r##"<g transform="{dynamic_xform}"><g clip-path="url(#visor-clip)"><g id="voice-wave" transform="translate(256, 354)" stroke-linecap="round">"##
    );
    // Outer dots
    let _ = write!(
        wave,
        r##"<circle cx="-92" cy="0" r="1.2" fill="{accent_c}"/><circle cx="-86" cy="0" r="1.2" fill="#f59b4c"/><circle cx="-80" cy="0" r="1.3" fill="#f59b4c"/><circle cx="-74" cy="0" r="1.4" fill="#f59b4c"/>"##
    );

    // Compute per-bar half-heights based on mode, quantized mouth amplitude, and quantized wave phase.
    let mut heights = [0.0f32; 23];
    for (idx, &(_x, base_h, _w)) in WAVE_BARS.iter().enumerate() {
        let h = match mode {
            FaceMode::Idle => base_h,
            FaceMode::Happy => (base_h * 0.92).clamp(1.5, 36.0),
            FaceMode::Worried => (base_h * 0.35).clamp(1.5, 16.0),
            FaceMode::Thinking => {
                // Smooth sonar scan sweeping across the bars.
                let pos = (idx as f32 / 22.0) * std::f32::consts::TAU;
                let scan = 0.42 + 0.52 * (0.5 + 0.5 * (pos - phase_rad).cos()).powi(2);
                (base_h * scan).clamp(1.8, 34.0)
            }
            FaceMode::Listening => {
                let env = 0.48 + mouth_q * 0.85;
                let ripple = 0.72 + 0.28 * (phase_rad + idx as f32 * 0.55).sin();
                (base_h * env * ripple).clamp(1.8, 38.0)
            }
            FaceMode::Speaking => {
                let env = 0.30 + mouth_q * 1.05;
                let m1 = (phase_rad + idx as f32 * 0.72).sin();
                let m2 = (phase_rad * 2.0 - idx as f32 * 0.45).cos();
                let mod_factor = (0.62 + 0.38 * (0.65 * m1 + 0.35 * m2)).clamp(0.2, 1.15);
                (base_h * env * mod_factor).clamp(2.0, 40.0)
            }
            FaceMode::Alert => {
                let pulse = 0.75 + 0.35 * (phase_rad + idx as f32 * 0.35).sin().abs();
                (base_h * pulse).clamp(2.0, 38.0)
            }
        };
        // Snap half-height to 0.5 SVG units for clean SVG output.
        heights[idx] = (h * 2.0).round() * 0.5;
    }

    // Draw non-glowing bars (indices 0..10 and 13..23) + their cyan accent tips.
    for (idx, &(x, _base_h, w)) in WAVE_BARS.iter().enumerate() {
        if (10..=12).contains(&idx) {
            continue;
        }
        let h = heights[idx];
        let _ = write!(wave, r##"<line x1="{x}" y1="-{h:.1}" x2="{x}" y2="{h:.1}" stroke="#f59b4c" stroke-width="{w}"/>"##);
        if x == -38 {
            let tip_start = (h - 1.0).max(1.0);
            let tip_end = h + 6.0;
            let _ = write!(
                wave,
                r##"<line x1="-38" y1="{tip_start:.1}" x2="-38" y2="{tip_end:.1}" stroke="{accent_c}" stroke-width="2.2"/>"##
            );
        } else if x == -32 {
            let tip_start = h + 1.0;
            let tip_end = h + 5.0;
            let _ = write!(
                wave,
                r##"<line x1="-32" y1="-{tip_end:.1}" x2="-32" y2="-{tip_start:.1}" stroke="{accent_c}" stroke-width="2.2"/>"##
            );
        } else if x == 34 {
            let tip_end = h + 5.0;
            let _ = write!(
                wave,
                r##"<line x1="34" y1="-{tip_end:.1}" x2="34" y2="-{h:.1}" stroke="{accent_c}" stroke-width="2.2"/><line x1="34" y1="{h:.1}" x2="34" y2="{tip_end:.1}" stroke="{accent_c}" stroke-width="2.2"/>"##
            );
        }
    }

    // Draw the 3 central peak bars (x = -8, -2, 4) inside a single glowing <g> so resvg's objectBoundingBox
    // filter has non-zero width and never clips vertical lines.
    wave.push_str(r#"<g filter="url(#hud-glow)">"#);
    for (idx, color) in [(10usize, "#ffad66"), (11, "#ffbe80"), (12, "#ffad66")] {
        let (x, _base_h, w) = WAVE_BARS[idx];
        let h = heights[idx];
        let _ = write!(wave, r##"<line x1="{x}" y1="-{h:.1}" x2="{x}" y2="{h:.1}" stroke="{color}" stroke-width="{w}"/>"##);
    }
    wave.push_str("</g>");

    // Right outer dots
    let _ = write!(
        wave,
        r##"<circle cx="70" cy="0" r="1.4" fill="#f59b4c"/><circle cx="76" cy="0" r="1.3" fill="#f59b4c"/><circle cx="82" cy="0" r="1.2" fill="#f59b4c"/><circle cx="88" cy="0" r="1.2" fill="{accent_c}"/></g></g></g>"##
    );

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
        let (h1, r1) = right_eye_rotation(FaceMode::Thinking, 0.5, false);
        assert_ne!(h0, h1, "thinking mode should rotate outer right-eye hexagon");
        assert_ne!(r0, r1, "thinking mode should counter-rotate inner right-eye rings");
        assert_eq!(right_eye_rotation(FaceMode::Thinking, 0.5, true), (0.0, 0.0));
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
            // Left eye region (~185,258 in 512 -> ~46,64 at 128px) and right eye region (~328,258 -> ~82,64).
            let left_eye = (40..54).flat_map(|x| (58..72).map(move |y| (x, y))).any(|(x, y)| px(x, y).3 > 200);
            let right_eye = (74..90).flat_map(|x| (58..72).map(move |y| (x, y))).any(|(x, y)| px(x, y).3 > 200);
            let wave_mouth = (56..72).flat_map(|x| (84..94).map(move |y| (x, y))).any(|(x, y)| px(x, y).3 > 200);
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
    fn speaking_reuses_a_small_set_of_frames() {
        // 10 s of speaking at 30 fps: distinct layer documents (= rasters with an unbounded cache).
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        let mut seen = std::collections::HashSet::new();
        for i in 0..300u32 {
            anim.step(FaceMode::Speaking, 0.0, (0.0, 0.0), t0 + Duration::from_millis(33) * i);
            let layers = face_layers(&anim, FaceMode::Speaking);
            for d in 0..4 {
                seen.insert(layers.doc(d));
            }
        }
        assert!(seen.len() <= FRAME_CACHE, "speaking needs {} distinct layer frames (cache holds {FRAME_CACHE})", seen.len());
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
    fn idle_float_rarely_changes_the_svg() {
        // 10 s of settled idle at the idle float tick: count distinct consecutive SVGs (= re-rasters).
        let t0 = Instant::now();
        let mut anim = FaceAnim::new(t0);
        anim.next_blink = t0 + Duration::from_secs(3600);
        for i in 0..60 {
            anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0 + Duration::from_millis(16 * i));
        }
        let mut prev = String::new();
        let mut rasters = 0;
        for i in 0..100u64 {
            anim.step(FaceMode::Idle, 0.0, (0.0, 0.0), t0 + Duration::from_secs(1) + IDLE_FRAME * i as u32);
            let svg = robot_svg(&anim, FaceMode::Idle);
            if svg != prev {
                rasters += 1;
                prev = svg;
            }
        }
        assert!(rasters <= 35, "idle face re-rastered {rasters} times in 10 s (every tick, 100, before snapping)");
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
