//! The Relie mecha-drone avatar for the floating island: apex crown with 3 beacon dots, articulated
//! wings, central chassis, and an expressive glowing eye assembly, with 7 modes, palette, per-mode targets
//! and per-field easing. Each frame [`robot_svg`] writes an SVG document and [`FaceRaster`] rasterizes it
//! with resvg (the renderer gpui itself uses) into a full-color image.
//!
//! Animation is demand-driven: `FaceAnim::step` reports whether another frame is needed, and the view only
//! calls `window.request_animation_frame()` while that is true. A settled idle face only redraws its gentle
//! float at ~10 fps (as the TSX does), and an unchanged SVG is never re-rasterized.

use gpui::{div, img, prelude::*, px, ObjectFit, RenderImage, Window};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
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

    /// The pose snapped to [`POSE_STEP`], what [`robot_svg`] draws. Steps are under a third of a device pixel at
    /// the island's size, so the snap is invisible, but it makes looping animations (the speaking flap, the
    /// thinking glow) repeat exact SVGs that [`FaceRaster`] serves from its frame cache instead of re-rasterizing.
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

/// Pose snap for drawing (see [`Targets::snapped`]): the largest use is the 28-unit eye height, 0.9 SVG units
/// or about 0.27 device px at 64 px and 125% scaling.
const POSE_STEP: f32 = 1.0 / 32.0;
/// Thinking-dot opacity snap.
const DOT_STEP: f32 = 0.125;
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

    /// `(float_y, breathe)` of the head at the last step: `sin(t*1.3)*3.2` and `1 + sin(t*1.3+1)*0.01`,
    /// snapped to [`FLOAT_STEP`] / [`BREATHE_STEP`]. At the island's 64 px the whole float is about one device
    /// pixel, so unsnapped values made every 100 ms tick a new SVG and a full resvg re-raster (~10% of a core
    /// for an invisible sub-pixel change); snapped, the idle SVG only changes a few times per float cycle.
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

/// Static `<defs>` for the mecha-drone character. `{GLOW}`, `{EYE}`, and `{CORE}` are replaced with the mode's palette.
const SVG_DEFS: &str = r##"<defs><radialGradient id="halo"><stop offset="45%" stop-color="{GLOW}" stop-opacity="0.4"/><stop offset="100%" stop-color="{GLOW}" stop-opacity="0"/></radialGradient><linearGradient id="metalLight" x1="0%" y1="0%" x2="100%" y2="100%"><stop offset="0%" stop-color="#8b949e"/><stop offset="50%" stop-color="#586069"/><stop offset="100%" stop-color="#373e47"/></linearGradient><linearGradient id="metalMid" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#6e7681"/><stop offset="100%" stop-color="#30363d"/></linearGradient><linearGradient id="metalDark" x1="0%" y1="0%" x2="100%" y2="100%"><stop offset="0%" stop-color="#444c56"/><stop offset="100%" stop-color="#22272e"/></linearGradient><linearGradient id="chassisCore" x1="50%" y1="0%" x2="50%" y2="100%"><stop offset="0%" stop-color="#484f58"/><stop offset="60%" stop-color="#2d333b"/><stop offset="100%" stop-color="#1c2128"/></linearGradient><radialGradient id="eyeSocket" cx="50%" cy="50%" r="50%"><stop offset="65%" stop-color="#0d1117"/><stop offset="92%" stop-color="#161b22"/><stop offset="100%" stop-color="#090c10"/></radialGradient><radialGradient id="irisGlow" cx="45%" cy="42%" r="55%"><stop offset="0%" stop-color="{EYE}"/><stop offset="45%" stop-color="{GLOW}"/><stop offset="85%" stop-color="{CORE}"/><stop offset="100%" stop-color="#082f49"/></radialGradient><radialGradient id="pupilGrad" cx="40%" cy="35%" r="60%"><stop offset="0%" stop-color="#1e3a5f"/><stop offset="100%" stop-color="#08121e"/></radialGradient><clipPath id="eyeClip"><circle cx="256" cy="256" r="60"/></clipPath><filter id="cyanGlow" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="4" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter><filter id="softGlow" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation="6" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>"##;

/// Left and right articulated wing blades (static per mode color).
const SVG_WINGS: &str = r##"<g id="wing-left"><path d="M 152 172 Q 157 166 161 174 L 174 252 Q 175 260 169 266 L 106 322 Q 97 328 91 320 Q 87 314 91 306 L 146 180 Z" fill="url(#metalLight)" stroke="#f8fafc" stroke-width="3.5" stroke-linejoin="round"/><path d="M 157 184 L 166 248 L 114 296 L 104 291 L 148 192 Z" fill="url(#metalDark)" stroke="#1f242c" stroke-width="1.5"/><line x1="154" y1="175" x2="96" y2="308" stroke="#adbac7" stroke-width="1.2" opacity="0.5"/><path d="M 164 274 L 194 328 L 228 342 Q 234 345 234 353 L 234 365 Q 234 371 227 371 L 96 371 Q 86 371 84 361 Q 82 352 90 345 L 156 277 Q 160 272 164 274 Z" fill="url(#metalMid)" stroke="#f8fafc" stroke-width="3.5" stroke-linejoin="round"/><path d="M 163 292 L 188 335 L 226 351 L 226 365 L 94 365 Q 89 365 92 358 Z" fill="url(#metalDark)" opacity="0.85"/><polyline points="103,355 158,300 165,305" stroke="{ACCENT}" stroke-width="1.8" stroke-linecap="round" fill="none" filter="url(#cyanGlow)"/></g><g id="wing-right"><path d="M 360 172 Q 355 166 351 174 L 338 252 Q 337 260 343 266 L 406 322 Q 415 328 421 320 Q 425 314 421 306 L 366 180 Z" fill="url(#metalLight)" stroke="#f8fafc" stroke-width="3.5" stroke-linejoin="round"/><path d="M 355 184 L 346 248 L 398 296 L 408 291 L 364 192 Z" fill="url(#metalDark)" stroke="#1f242c" stroke-width="1.5"/><line x1="358" y1="175" x2="416" y2="308" stroke="#adbac7" stroke-width="1.2" opacity="0.5"/><path d="M 348 274 L 318 328 L 284 342 Q 278 345 278 353 L 278 365 Q 278 371 285 371 L 416 371 Q 426 371 428 361 Q 430 352 422 345 L 356 277 Q 352 272 348 274 Z" fill="url(#metalMid)" stroke="#f8fafc" stroke-width="3.5" stroke-linejoin="round"/><path d="M 349 292 L 324 335 L 286 351 L 286 365 L 418 365 Q 423 365 420 358 Z" fill="url(#metalDark)" opacity="0.85"/><polyline points="409,355 354,300 347,305" stroke="{ACCENT}" stroke-width="1.8" stroke-linecap="round" fill="none" filter="url(#cyanGlow)"/></g>"##;

/// Central hexagonal chassis and apex crown shell (beacon dots and eye assembly are in the dynamic layer).
const SVG_CHASSIS: &str = r##"<g id="apex-head"><path d="M 250 38 Q 256 30 262 38 L 304 106 Q 308 113 301 116 L 256 96 L 211 116 Q 204 113 208 106 Z" fill="url(#metalLight)" stroke="#f8fafc" stroke-width="3.5" stroke-linejoin="round"/><path d="M 256 33 Q 259 33 262 38 L 304 106 Q 308 113 301 116 L 256 96 Z" fill="url(#metalMid)"/><path d="M 211 116 L 256 96 L 301 116 Q 298 120 292 120 L 220 120 Q 214 120 211 116 Z" fill="url(#metalDark)" stroke="#f8fafc" stroke-width="3.0" stroke-linejoin="round"/><line x1="256" y1="35" x2="256" y2="96" stroke="#9ea7b3" stroke-width="1.2" opacity="0.5"/></g><g id="central-body"><path d="M 214 138 L 298 138 Q 308 138 313 147 L 368 252 Q 373 262 367 272 L 318 356 Q 312 365 301 365 L 211 365 Q 200 365 194 356 L 145 272 Q 139 262 144 252 L 199 147 Q 204 138 214 138 Z" fill="url(#metalDark)" stroke="#f8fafc" stroke-width="3.5" stroke-linejoin="round"/><path d="M 220 152 L 292 152 Q 299 152 303 159 L 352 253 Q 356 261 351 269 L 308 343 Q 304 350 295 350 L 217 350 Q 208 350 204 343 L 161 269 Q 156 261 160 253 L 209 159 Q 213 152 220 152 Z" fill="url(#chassisCore)" stroke="#1b2028" stroke-width="2"/><line x1="256" y1="153" x2="256" y2="349" stroke="#161b22" stroke-width="2.5"/><line x1="257.5" y1="153" x2="257.5" y2="349" stroke="#6e7681" stroke-width="0.8" opacity="0.35"/><path d="M 236 138 L 276 138 L 272 146 L 240 146 Z" fill="url(#metalLight)" stroke="#161b22" stroke-width="1.8"/><g stroke="{ACCENT}" stroke-width="1.6" stroke-linecap="round" fill="none" opacity="0.85" filter="url(#cyanGlow)"><polyline points="234,143 209,143 182,193 173,193"/><line x1="186" y1="186" x2="180" y2="186"/><polyline points="278,143 303,143 330,193 339,193"/><line x1="326" y1="186" x2="332" y2="186"/><line x1="234" y1="358" x2="278" y2="358"/></g></g><circle cx="256" cy="256" r="76" fill="#1c2128" stroke="#11151b" stroke-width="3"/><circle cx="256" cy="256" r="72" fill="url(#eyeSocket)" stroke="#444c56" stroke-width="1.5"/>"##;

/// The character split into independently cached layers, back to front: halo, wings, central chassis + crown,
/// and dynamic features (beacon dots, eye halo, iris/pupil/gaze, happy/speaking overlays). [`render_face`]
/// stacks them as separate images and applies the float as each layer's vertical offset.
pub struct FaceLayers {
    /// `<defs>` (gradients and filters) in the mode's palette; every layer document includes them.
    defs: String,
    /// Layer markup in viewBox units, without the float.
    parts: [String; 4],
    /// Vertical offset of each layer in viewBox units (the float: half of it for the wings).
    pub offsets: [f32; 4],
}

impl FaceLayers {
    /// Layer `i` as a standalone SVG document (viewBox 32 -23 448 448).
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

const VIEWBOX_SIZE: f32 = 448.0;
const SVG_OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="32 -23 448 448" width="448" height="448" fill="none">"#;

/// The character in the pose `anim` is in, as [`FaceLayers`]: the static markup plus the per-frame attributes.
pub fn face_layers(anim: &FaceAnim, mode: FaceMode) -> FaceLayers {
    let p = anim.cur.snapped();
    let (glow, eye, core) = mode.palette();
    let (float_y, breathe) = anim.float();
    let float_y = float_y * (VIEWBOX_SIZE / 256.0);
    let tilt = if anim.reduced_motion { 0.0 } else { p.gaze_x * 3.0 };
    let happy = mode == FaceMode::Happy;
    let glow_c = format!("#{glow:06X}");
    let eye_c = format!("#{eye:06X}");
    let core_c = format!("#{core:06X}");
    let accent_c = if mode == FaceMode::Idle { "#5eead4" } else { &glow_c };
    let defs = SVG_DEFS
        .replace("{GLOW}", &glow_c)
        .replace("{EYE}", &eye_c)
        .replace("{CORE}", &core_c);

    // Layer 0: Ambient halo behind the character
    let halo = format!(
        r#"<circle cx="256" cy="212" r="{:.2}" fill="url(#halo)" opacity="{:.3}"/>"#,
        192.0 + p.glow * 14.0,
        0.12 + p.glow * 0.28
    );

    // Layer 1: Articulated wings (slight tilt & breathing)
    let wings = format!(
        r#"<g transform="translate(256 230) rotate({tilt:.2}) scale({breathe:.4}) translate(-256 -230)">{}</g>"#,
        SVG_WINGS.replace("{ACCENT}", accent_c)
    );

    // Layer 2: Central body + apex crown + outer eye socket
    let chassis = format!(
        r#"<g transform="translate(256 230) rotate({tilt:.2}) scale({breathe:.4}) translate(-256 -230)">{}</g>"#,
        SVG_CHASSIS.replace("{ACCENT}", accent_c)
    );

    // Layer 3: Dynamic beacon dots + eye halo + gaze/pupil/blink
    let mut f = String::with_capacity(2400);
    let _ = write!(f, r#"<g transform="translate(256 230) rotate({tilt:.2}) translate(-256 -230)">"#);

    // 3 crown beacon dots (sequential pulse in Thinking mode)
    f.push_str(r#"<g id="beacon-dots" filter="url(#cyanGlow)">"#);
    let dots = [(240, 83, 6.0, 0), (256, 64, 5.5, 1), (272, 83, 6.0, 2)];
    for (cx, cy, r, idx) in dots {
        let op = if mode == FaceMode::Thinking {
            let v = 0.25 + 0.75 * (anim.t * 3.0 - idx as f32 * 0.9).sin().max(0.0);
            (v / DOT_STEP).round() * DOT_STEP
        } else {
            ((0.65 + p.glow * 0.35) / DOT_STEP).round() * DOT_STEP
        };
        let fill = if idx == 1 { &eye_c } else { &glow_c };
        let _ = write!(f, r#"<circle cx="{cx}" cy="{cy}" r="{r}" fill="{fill}" opacity="{op:.3}"/>"#);
    }
    f.push_str("</g>");

    // Eye halo ring (pulses with speaking mouth/glow)
    let halo_w = 3.2 + p.glow * 1.4 + if mode == FaceMode::Speaking { p.mouth * 2.2 } else { 0.0 };
    let halo_op = (0.75 + p.glow * 0.25).min(1.0);
    let _ = write!(
        f,
        r##"<circle id="eye-halo" cx="256" cy="256" r="61" stroke="{glow_c}" stroke-width="{halo_w:.2}" fill="none" opacity="{halo_op:.3}" filter="url(#softGlow)"/><circle cx="256" cy="256" r="61" stroke="{eye_c}" stroke-width="1.2" fill="none" opacity="0.85"/>"##
    );

    // Clipped eye interior
    f.push_str(r#"<g clip-path="url(#eyeClip)">"#);
    if happy {
        let _ = write!(
            f,
            r#"<path d="M 218 264 Q 256 226 294 264" stroke="{eye_c}" stroke-width="8" stroke-linecap="round" fill="none" filter="url(#softGlow)"/>"#
        );
    } else {
        let gx = p.gaze_x * 16.0;
        let gy = p.gaze_y * 14.0;
        let open_y = p.eye_open.clamp(0.06, 1.15);
        let pupil_r = (23.0 * p.pupil).clamp(11.0, 32.0);
        let _ = write!(
            f,
            r##"<g id="eye-gaze" transform="translate(256 256) scale(1 {open_y:.4}) translate(-256 -256) translate({gx:.2} {gy:.2})"><circle cx="256" cy="256" r="49" fill="url(#irisGlow)"/><circle cx="256" cy="256" r="39" stroke="{eye_c}" stroke-width="1" fill="none" opacity="0.35"/><circle id="eye-pupil" cx="256" cy="256" r="{pupil_r:.2}" fill="url(#pupilGrad)"/><circle cx="271" cy="241" r="9.5" fill="#ffffff" opacity="0.92"/><circle cx="236" cy="233" r="4" fill="#e0f2fe" opacity="0.75"/><circle cx="229" cy="241" r="2" fill="#e0f2fe" opacity="0.55"/><circle cx="279" cy="274" r="3.2" fill="#bae6fd" opacity="0.65"/><circle cx="273" cy="280" r="1.8" fill="#bae6fd" opacity="0.5"/></g>"##
        );
        if mode == FaceMode::Speaking {
            let voice_r = 47.0 + p.mouth * 9.0;
            let voice_op = 0.25 + p.mouth * 0.55;
            let _ = write!(
                f,
                r#"<circle cx="256" cy="256" r="{voice_r:.2}" stroke="{eye_c}" stroke-width="2.2" fill="none" opacity="{voice_op:.3}"/>"#
            );
        }
        if p.brow < -0.1 {
            // Subtle worried upper eyelid shutter
            let drop = (-p.brow) * 26.0;
            let _ = write!(
                f,
                r##"<path d="M 192 192 L 320 192 L 320 {:.2} L 256 {:.2} L 192 {:.2} Z" fill="#0d1117" opacity="0.88"/>"##,
                210.0 + drop,
                222.0 + drop * 0.7,
                210.0 + drop
            );
        }
    }
    f.push_str("</g></g>");

    FaceLayers { defs, parts: [halo, wings, chassis, f], offsets: [0.0, float_y * 0.55, float_y, float_y] }
}

/// The whole robot as one SVG document (the layers of [`face_layers`] stacked with their offsets), for tests
/// and `FACE_DUMP` snapshots. The island itself draws the layers separately.
pub fn robot_svg(anim: &FaceAnim, mode: FaceMode) -> String {
    let l = face_layers(anim, mode);
    let mut s = String::with_capacity(8000);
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
    fn every_mode_rasterizes_with_eye_and_chassis() {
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
            // Eye region (viewBox ~256,256 -> ~64,80 at 128px): opaque rendered pixels.
            let eye_opaque = (56..72).flat_map(|x| (72..88).map(move |y| (x, y))).any(|(x, y)| px(x, y).3 > 200);
            assert!(eye_opaque, "{mode:?}: eye assembly missing");
            // Outer corner should be transparent (no full-canvas fill).
            assert!(px(2, 2).3 < 80, "{mode:?}: corner not transparent: {:?}", px(2, 2));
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
        // 10 s of settled idle at the 10 fps float tick: count distinct consecutive SVGs (= re-rasters).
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
