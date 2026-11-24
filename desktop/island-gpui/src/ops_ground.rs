//! The 2D radar's ground, ported from `ui/components/canvas/opsGround2D.ts` for GPUI.
//!
//! Same idea as the 3D table: a land/coast map from 5-octave value noise, a tactical grid in three
//! steps (`0.25` / `1` / `5`), circuit sparkles on land while agents work (`DOT_CELLS = 7`), a
//! radial fade into space (`GROUND_FADE_START = 14`), and a 20s expanding center pulse wave.

use gpui::{
    fill, point, px, size, Bounds, Corners, PathBuilder, Pixels, Point, RenderImage, Rgba, Window,
};
use std::sync::Arc;

/// Distance where the ground starts fading into space (same as the 3D shader and `opsGround2D.ts`).
pub const GROUND_FADE_START: f32 = 14.0;
/// Noise field sample spacing (world units).
pub const STEP: f32 = 0.15;
/// Culling tile size (world units).
pub const TILE: f32 = 4.0;
/// Marching-squares contour threshold for coastlines.
pub const COAST: f32 = 0.53;
/// Circuit sparkle grid cells per world unit.
pub const DOT_CELLS: i32 = 7;
/// Circuit sparkle dot radius (world units).
pub const DOT_R: f32 = 0.017;
/// Seconds for the pulse wave to cross the ground once (`fract(t * 0.05)`).
pub const WAVE_PERIOD: f32 = 20.0;
/// Half-width of the soft pulse wave band (world units).
pub const WAVE_HALF: f32 = 2.6;

/// World-space viewport and logical pixel dimensions for ground/wave rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundView {
    pub x0: f32,
    pub y0: f32,
    pub vw: f32,
    pub vh: f32,
    /// Logical width in CSS/GPUI pixels.
    pub w: f32,
    /// Logical height in CSS/GPUI pixels.
    pub h: f32,
}

/// A line segment in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub p: [f32; 2],
    pub q: [f32; 2],
}

/// One spatial culling tile (`TILE x TILE` world units) holding coast segments and circuit dots.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub coast: Vec<Segment>,
    pub dots: Vec<[f32; 2]>,
}

impl Tile {
    pub fn has_dots(&self) -> bool {
        !self.dots.is_empty()
    }

    pub fn intersects(&self, vx0: f32, vy0: f32, vx1: f32, vy1: f32) -> bool {
        self.x1 >= vx0 && self.x0 <= vx1 && self.y1 >= vy0 && self.y0 <= vy1
    }
}

/// Baked static ground for a given world `radius`.
#[derive(Debug, Clone)]
pub struct Ground {
    pub radius: f32,
    pub l: f32,
    pub n: usize,
    /// Sampled 5-octave `fbm` scalar field (`n * n`).
    pub field: Vec<f32>,
    /// Land mask RGBA raster (`n * n * 4`), `[11, 36, 64, round(m * 165)]`.
    pub land_rgba: Vec<u8>,
    /// Pre-composited ocean + land BGRA raster with radial space fade, ready for GPUI `paint_image`.
    pub ground_bgra: Vec<u8>,
    pub tiles: Vec<Tile>,
}

impl Ground {
    /// Builds a GPUI `RenderImage` (straight BGRA) from the radially-faded ocean + land raster.
    pub fn render_image(&self) -> Option<Arc<RenderImage>> {
        let dim = u32::try_from(self.n).ok()?;
        let buffer = image::RgbaImage::from_raw(dim, dim, self.ground_bgra.clone())?;
        Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
    }
}

// ---- noise (value noise on an integer hash; matches `opsGround2D.ts`) -------------------------------------------

/// Integer 2D hash returning `[0, 1)`.
#[inline]
pub fn hash2(x: i32, y: i32) -> f32 {
    let mut h = x.wrapping_mul(374761393).wrapping_add(y.wrapping_mul(668265263));
    h = (h ^ ((h as u32 >> 13) as i32)).wrapping_mul(1274126177);
    h ^= (h as u32 >> 16) as i32;
    (h as u32) as f32 / 4294967296.0
}

/// 2D value noise with cubic Hermite interpolation.
#[inline]
pub fn noise(px: f32, py: f32) -> f32 {
    let ix = px.floor() as i32;
    let iy = py.floor() as i32;
    let mut fx = px - ix as f32;
    let mut fy = py - iy as f32;
    fx = fx * fx * (3.0 - 2.0 * fx);
    fy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy);
    let b = hash2(ix + 1, iy);
    let c = hash2(ix, iy + 1);
    let d = hash2(ix + 1, iy + 1);
    a + (b - a) * fx + (c - a) * fy + (a - b - c + d) * fx * fy
}

/// 5-octave fractal Brownian motion.
#[inline]
pub fn fbm(mut px: f32, mut py: f32) -> f32 {
    let mut v = 0.0;
    let mut a = 0.5;
    for _ in 0..5 {
        v += a * noise(px, py);
        px *= 2.03;
        py *= 2.03;
        a *= 0.5;
    }
    v
}

/// GLSL-style smoothstep between `e0` and `e1`.
#[inline]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Radial space fade factor (`1.0` inside `min(GROUND_FADE_START, radius * 0.6)`, `0.0` at `radius`).
#[inline]
pub fn radial_fade(dist: f32, radius: f32) -> f32 {
    let r0 = GROUND_FADE_START.min(radius * 0.6);
    1.0 - smoothstep(r0, radius, dist)
}

// ---- ground baking -----------------------------------------------------------------------------------------------

/// Bakes the 5-octave `fbm` field, land RGBA raster, marching-squares coast lines (`COAST = 0.53`),
/// and land circuit sparkles (`DOT_CELLS = 7`).
pub fn build_ground(radius: f32) -> Ground {
    let l = radius;
    let n = ((2.0 * l) / STEP).ceil() as usize + 1;
    let mut field = vec![0.0_f32; n * n];
    for j in 0..n {
        let wy = -l + j as f32 * STEP;
        for i in 0..n {
            let wx = -l + i as f32 * STEP;
            field[j * n + i] = fbm(wx * 0.28 + 3.1, wy * 0.28 + 3.1);
        }
    }

    // Land raster: one pixel per sample, plus pre-composited ocean+land BGRA with radial fade.
    let mut land_rgba = vec![0_u8; n * n * 4];
    let mut ground_bgra = vec![0_u8; n * n * 4];
    let ocean_a = 0.78_f32;
    for j in 0..n {
        let wy = -l + j as f32 * STEP;
        for i in 0..n {
            let wx = -l + i as f32 * STEP;
            let k = j * n + i;
            let m = smoothstep(0.5, 0.56, field[k]);
            let land_alpha_u8 = (m * 165.0).round() as u8;
            let o = k * 4;
            land_rgba[o] = 11;
            land_rgba[o + 1] = 36;
            land_rgba[o + 2] = 64;
            land_rgba[o + 3] = land_alpha_u8;

            // Source-over composite of land (11, 36, 64, land_a) onto ocean (2, 6, 13, 0.78),
            // then multiplied by radial space fade (matching canvas destination-in).
            let land_a = land_alpha_u8 as f32 / 255.0;
            let out_a = land_a + ocean_a * (1.0 - land_a);
            let fade = radial_fade(wx.hypot(wy), radius);
            let final_a = out_a * fade;
            if out_a > 1e-6 && final_a > 1e-6 {
                let r = (11.0 * land_a + 2.0 * ocean_a * (1.0 - land_a)) / out_a;
                let g = (36.0 * land_a + 6.0 * ocean_a * (1.0 - land_a)) / out_a;
                let b = (64.0 * land_a + 13.0 * ocean_a * (1.0 - land_a)) / out_a;
                ground_bgra[o] = b.round().clamp(0.0, 255.0) as u8;
                ground_bgra[o + 1] = g.round().clamp(0.0, 255.0) as u8;
                ground_bgra[o + 2] = r.round().clamp(0.0, 255.0) as u8;
                ground_bgra[o + 3] = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    let nt = ((2.0 * l) / TILE).ceil() as usize;
    let mut tiles = Vec::with_capacity(nt * nt);
    for ty in 0..nt {
        for tx in 0..nt {
            let x0 = -l + tx as f32 * TILE;
            let y0 = -l + ty as f32 * TILE;
            tiles.push(Tile {
                x0,
                y0,
                x1: x0 + TILE,
                y1: y0 + TILE,
                coast: Vec::new(),
                dots: Vec::new(),
            });
        }
    }

    let tile_index = |wx: f32, wy: f32| -> usize {
        let tx = (((wx + l) / TILE).floor() as isize).clamp(0, nt as isize - 1) as usize;
        let ty = (((wy + l) / TILE).floor() as isize).clamp(0, nt as isize - 1) as usize;
        ty * nt + tx
    };

    // Coast: marching squares on the field at COAST = 0.53, interpolated along cell edges.
    for j in 0..n.saturating_sub(1) {
        for i in 0..n.saturating_sub(1) {
            let a = field[j * n + i];
            let b = field[j * n + i + 1];
            let c = field[(j + 1) * n + i + 1];
            let d = field[(j + 1) * n + i];
            let idx = (if a > COAST { 8 } else { 0 })
                | (if b > COAST { 4 } else { 0 })
                | (if c > COAST { 2 } else { 0 })
                | (if d > COAST { 1 } else { 0 });
            if idx == 0 || idx == 15 {
                continue;
            }
            let x = -l + i as f32 * STEP;
            let y = -l + j as f32 * STEP;
            let interp = |v0: f32, v1: f32| -> f32 {
                let denom = v1 - v0;
                if denom.abs() < 1e-12 {
                    0.5
                } else {
                    (COAST - v0) / denom
                }
            };
            let top = || [x + interp(a, b) * STEP, y];
            let right = || [x + STEP, y + interp(b, c) * STEP];
            let bottom = || [x + interp(d, c) * STEP, y + STEP];
            let left = || [x, y + interp(a, d) * STEP];

            let ti = tile_index(x + STEP * 0.5, y + STEP * 0.5);
            let coast = &mut tiles[ti].coast;
            match idx {
                1 | 14 => coast.push(Segment { p: left(), q: bottom() }),
                2 | 13 => coast.push(Segment { p: bottom(), q: right() }),
                3 | 12 => coast.push(Segment { p: left(), q: right() }),
                4 | 11 => coast.push(Segment { p: top(), q: right() }),
                5 => {
                    coast.push(Segment { p: left(), q: top() });
                    coast.push(Segment { p: bottom(), q: right() });
                }
                6 | 9 => coast.push(Segment { p: top(), q: bottom() }),
                7 | 8 => coast.push(Segment { p: left(), q: top() }),
                10 => {
                    coast.push(Segment { p: top(), q: right() });
                    coast.push(Segment { p: left(), q: bottom() });
                }
                _ => {}
            }
        }
    }

    // Circuit sparkles: lit cells on land (`field >= 0.535`), out to where the fade leaves anything.
    let dl = l.min(GROUND_FADE_START + 6.0);
    let cells = (dl * DOT_CELLS as f32).floor() as i32;
    for cy in -cells..cells {
        for cx in -cells..cells {
            if hash2(cx * 7 + 11, cy * 13 + 5) < 0.82 {
                continue;
            }
            let wx = (cx as f32 + 0.5) / DOT_CELLS as f32;
            let wy = (cy as f32 + 0.5) / DOT_CELLS as f32;
            let fi = ((wx + l) / STEP).round() as isize;
            let fj = ((wy + l) / STEP).round() as isize;
            if fi < 0 || fj < 0 || fi >= n as isize || fj >= n as isize {
                continue;
            }
            if field[fj as usize * n + fi as usize] < 0.535 {
                continue;
            }
            let ti = tile_index(wx, wy);
            tiles[ti].dots.push([wx, wy]);
        }
    }

    Ground {
        radius,
        l,
        n,
        field,
        land_rgba,
        ground_bgra,
        tiles,
    }
}

// ---- 3-step crisp grid -------------------------------------------------------------------------------------------

/// Grid level definition (`step` in world units, RGB color, base alpha, and coarser-level skip).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLevel {
    pub step: f32,
    pub rgb: [u8; 3],
    pub alpha: f32,
    pub skip: i32,
}

pub const GRID_LEVELS: [GridLevel; 3] = [
    GridLevel { step: 0.25, rgb: [27, 74, 110], alpha: 0.30, skip: 4 },
    GridLevel { step: 1.0, rgb: [45, 106, 159], alpha: 0.40, skip: 5 },
    GridLevel { step: 5.0, rgb: [62, 140, 203], alpha: 0.42, skip: 0 },
];

/// A single pixel-snapped grid line in logical GPUI pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLine {
    pub vertical: bool,
    /// Snapped coordinate along the perpendicular axis (logical px).
    pub pos_px: f32,
    /// World coordinate of the line (`i * step`).
    pub world_pos: f32,
}

/// Computed grid lines for one visible `GRID_LEVELS` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct GridLevelLines {
    pub level: GridLevel,
    pub alpha: f32,
    pub line_width_px: f32,
    pub lines: Vec<GridLine>,
}

/// Computes the 3-step pixel-snapped grid lines for `view` at `dpr`.
pub fn compute_grid_lines(view: &GroundView, dpr: f32) -> Vec<GridLevelLines> {
    if view.w <= 0.0 || view.h <= 0.0 || view.vw <= 0.0 || view.vh <= 0.0 || dpr <= 0.0 {
        return Vec::new();
    }
    let ppu = view.w / view.vw; // logical px per world unit
    let k = ppu * dpr; // device px per world unit
    let vx1 = view.x0 + view.vw;
    let vy1 = view.y0 + view.vh;
    let lw_dev = dpr.round().max(1.0);
    let off_dev = if (lw_dev as i32) % 2 != 0 { 0.5 } else { 0.0 };
    let line_width_px = lw_dev / dpr;

    let mut out = Vec::new();
    for level in GRID_LEVELS {
        let gap = level.step * ppu;
        let alpha = level.alpha * ((gap - 5.0) / 14.0).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            continue;
        }
        let mut lines = Vec::new();
        let i0 = (view.x0 / level.step).ceil() as i32;
        let i1 = (vx1 / level.step).floor() as i32;
        for i in i0..=i1 {
            if level.skip != 0 && i % level.skip == 0 {
                continue;
            }
            let world_pos = i as f32 * level.step;
            let sx_dev = ((world_pos - view.x0) * k).round() + off_dev;
            lines.push(GridLine {
                vertical: true,
                pos_px: sx_dev / dpr,
                world_pos,
            });
        }
        let j0 = (view.y0 / level.step).ceil() as i32;
        let j1 = (vy1 / level.step).floor() as i32;
        for j in j0..=j1 {
            if level.skip != 0 && j % level.skip == 0 {
                continue;
            }
            let world_pos = j as f32 * level.step;
            let sy_dev = ((world_pos - view.y0) * k).round() + off_dev;
            lines.push(GridLine {
                vertical: false,
                pos_px: sy_dev / dpr,
                world_pos,
            });
        }
        out.push(GridLevelLines {
            level,
            alpha,
            line_width_px,
            lines,
        });
    }
    out
}

// ---- 20s expanding center pulse wave -----------------------------------------------------------------------------

/// Radius of the wave at time `t` (seconds), out to 85% of the ground like the shader.
#[inline]
pub fn wave_radius(t: f32, radius: f32) -> f32 {
    (t / WAVE_PERIOD).rem_euclid(1.0) * radius * 0.85
}

/// Whether the wave band at radius `r` crosses the visible rectangle at all.
#[inline]
pub fn wave_visible(r: f32, v: &GroundView) -> bool {
    let nx = 0.0_f32.clamp(v.x0, v.x0 + v.vw);
    let ny = 0.0_f32.clamp(v.y0, v.y0 + v.vh);
    let near = nx.hypot(ny);
    let far = v
        .x0
        .hypot(v.y0)
        .max((v.x0 + v.vw).hypot(v.y0))
        .max(v.x0.hypot(v.y0 + v.vh))
        .max((v.x0 + v.vw).hypot(v.y0 + v.vh));
    r + WAVE_HALF >= near && r - WAVE_HALF <= far
}

/// Overall wave opacity at radius `r` (fades in from `0..1.2` and out toward `0.85 * radius`).
#[inline]
pub fn wave_alpha(r: f32, radius: f32, strength: f32) -> f32 {
    strength * (1.0 - smoothstep(GROUND_FADE_START * 0.8, radius * 0.85, r)) * smoothstep(0.0, 1.2, r)
}

/// Evaluates the wave's RGBA color (`[r, g, b, a]` in `0..1`) at world distance `dist` from center.
pub fn wave_color_at(dist: f32, r: f32, a: f32) -> [f32; 4] {
    let inner = (r - WAVE_HALF).max(0.0);
    let outer = r + WAVE_HALF * 0.35;
    if dist <= inner || dist >= outer || outer <= inner {
        return [46.0 / 255.0, 123.0 / 255.0, 191.0 / 255.0, 0.0];
    }
    let stops: [(f32, [f32; 4]); 6] = [
        (inner, [46.0 / 255.0, 123.0 / 255.0, 191.0 / 255.0, 0.0]),
        (r - WAVE_HALF * 0.55, [46.0 / 255.0, 123.0 / 255.0, 191.0 / 255.0, 0.05 * a]),
        (r - 0.12, [70.0 / 255.0, 160.0 / 255.0, 230.0 / 255.0, 0.20 * a]),
        (r, [150.0 / 255.0, 210.0 / 255.0, 255.0 / 255.0, 0.34 * a]),
        (r + 0.10, [70.0 / 255.0, 160.0 / 255.0, 230.0 / 255.0, 0.10 * a]),
        (outer, [46.0 / 255.0, 123.0 / 255.0, 191.0 / 255.0, 0.0]),
    ];
    for w in stops.windows(2) {
        let (d0, c0) = w[0];
        let (d1, c1) = w[1];
        if dist <= d1 {
            let t = if d1 > d0 { ((dist - d0) / (d1 - d0)).clamp(0.0, 1.0) } else { 1.0 };
            return [
                c0[0] + (c1[0] - c0[0]) * t,
                c0[1] + (c1[1] - c0[1]) * t,
                c0[2] + (c1[2] - c0[2]) * t,
                c0[3] + (c1[3] - c0[3]) * t,
            ];
        }
    }
    stops[5].1
}

// ---- GPUI painting -----------------------------------------------------------------------------------------------

#[inline]
fn rgba_f32(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a.clamp(0.0, 1.0),
    }
}

#[inline]
fn world_to_screen(wx: f32, wy: f32, view: &GroundView, origin: Point<Pixels>, ppu: f32) -> Point<Pixels> {
    point(
        origin.x + px((wx - view.x0) * ppu),
        origin.y + px((wy - view.y0) * ppu),
    )
}

fn append_circle(builder: &mut PathBuilder, cx: f32, cy: f32, r: f32) {
    let right = point(px(cx + r), px(cy));
    let left = point(px(cx - r), px(cy));
    let radii = point(px(r), px(r));
    builder.move_to(right);
    builder.arc_to(radii, px(0.0), false, true, left);
    builder.arc_to(radii, px(0.0), false, true, right);
    builder.close();
}

/// Paints the static ground (ocean + land raster, coast lines, circuit sparkles, 3-step grid, radial fade)
/// into `bounds` using GPUI primitives.
pub fn paint_ground(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ground: &Ground,
    land_image: Option<&Arc<RenderImage>>,
    view: &GroundView,
    active: bool,
) {
    if view.w <= 0.0 || view.h <= 0.0 || view.vw <= 0.0 || view.vh <= 0.0 {
        return;
    }
    let ppu = view.w / view.vw;
    let origin = bounds.origin;
    let vx1 = view.x0 + view.vw;
    let vy1 = view.y0 + view.vh;

    // 1. Ocean + land RGBA raster (with baked radial fade).
    if let Some(img) = land_image {
        let img_origin = world_to_screen(-ground.l - STEP * 0.5, -ground.l - STEP * 0.5, view, origin, ppu);
        let world_span = ground.n as f32 * STEP * ppu;
        let img_bounds = Bounds::new(img_origin, size(px(world_span), px(world_span)));
        let _ = window.paint_image(img_bounds, Corners::default(), Arc::clone(img), 0, false);
    } else {
        window.paint_quad(fill(bounds, rgba_f32(2, 6, 13, 0.78)));
    }

    // 2. Visible tiles: coast lines and land circuit sparkles.
    let coast_alpha = if ppu > 30.0 { 0.36 } else { 0.25 };
    let dot_alpha = ((ppu - 28.0) / 60.0 + 0.2).min(0.55);
    let dot_px = DOT_R * ppu;
    let dpr = window.scale_factor();

    for tile in ground.tiles.iter().filter(|t| t.intersects(view.x0, view.y0, vx1, vy1)) {
        let t_cx = (tile.x0 + tile.x1) * 0.5;
        let t_cy = (tile.y0 + tile.y1) * 0.5;
        let fade = radial_fade((t_cx.hypot(t_cy) - TILE * 0.5).max(0.0), ground.radius);
        if fade <= 0.005 {
            continue;
        }
        if !tile.coast.is_empty() {
            let mut pb = PathBuilder::stroke(px(1.15));
            for seg in &tile.coast {
                pb.move_to(world_to_screen(seg.p[0], seg.p[1], view, origin, ppu));
                pb.line_to(world_to_screen(seg.q[0], seg.q[1], view, origin, ppu));
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgba_f32(72, 168, 240, coast_alpha * fade));
            }
        }
        if active && ppu > 28.0 && tile.has_dots() {
            let mut pb = PathBuilder::fill();
            for &[wx, wy] in &tile.dots {
                let p = world_to_screen(wx, wy, view, origin, ppu);
                append_circle(&mut pb, f32::from(p.x), f32::from(p.y), dot_px);
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgba_f32(90, 175, 245, dot_alpha * fade));
            }
        }
    }

    // 3. Screen-space 3-step crisp grid, chunked along each line so radial fade applies smoothly.
    let ox = f32::from(origin.x);
    let oy = f32::from(origin.y);
    let chunk_world = 2.0_f32;
    for lvl_lines in compute_grid_lines(view, dpr) {
        let [r, g, b] = lvl_lines.level.rgb;
        for line in &lvl_lines.lines {
            if line.vertical {
                let mut wy0 = view.y0.max(-ground.radius);
                let wy_end = vy1.min(ground.radius);
                while wy0 < wy_end {
                    let wy1 = (wy0 + chunk_world).min(wy_end);
                    let fade = radial_fade(line.world_pos.hypot((wy0 + wy1) * 0.5), ground.radius);
                    if fade > 0.01 {
                        let mut pb = PathBuilder::stroke(px(lvl_lines.line_width_px));
                        pb.move_to(point(px(ox + line.pos_px), px(oy + (wy0 - view.y0) * ppu)));
                        pb.line_to(point(px(ox + line.pos_px), px(oy + (wy1 - view.y0) * ppu)));
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, rgba_f32(r, g, b, lvl_lines.alpha * fade));
                        }
                    }
                    wy0 = wy1;
                }
            } else {
                let mut wx0 = view.x0.max(-ground.radius);
                let wx_end = vx1.min(ground.radius);
                while wx0 < wx_end {
                    let wx1 = (wx0 + chunk_world).min(wx_end);
                    let fade = radial_fade(((wx0 + wx1) * 0.5).hypot(line.world_pos), ground.radius);
                    if fade > 0.01 {
                        let mut pb = PathBuilder::stroke(px(lvl_lines.line_width_px));
                        pb.move_to(point(px(ox + (wx0 - view.x0) * ppu), px(oy + line.pos_px)));
                        pb.line_to(point(px(ox + (wx1 - view.x0) * ppu), px(oy + line.pos_px)));
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, rgba_f32(r, g, b, lvl_lines.alpha * fade));
                        }
                    }
                    wx0 = wx1;
                }
            }
        }
    }
}

/// Paints the 20s expanding center pulse wave into `bounds`. Returns `false` if nothing was drawn.
pub fn paint_wave(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    view: &GroundView,
    r: f32,
    radius: f32,
    strength: f32,
) -> bool {
    if view.w <= 0.0 || view.h <= 0.0 || view.vw <= 0.0 || view.vh <= 0.0 {
        return false;
    }
    let a = wave_alpha(r, radius, strength);
    if a <= 0.004 || !wave_visible(r, view) {
        return false;
    }
    let ppu = view.w / view.vw;
    let center = world_to_screen(0.0, 0.0, view, bounds.origin, ppu);
    let cx = f32::from(center.x);
    let cy = f32::from(center.y);

    let inner = (r - WAVE_HALF).max(0.0);
    let outer = r + WAVE_HALF * 0.35;
    let bands = 18_usize;
    let dr = (outer - inner) / bands as f32;
    if dr <= 0.0 {
        return false;
    }
    let stroke_w = dr * ppu + 0.5;
    for i in 0..bands {
        let mid_r = inner + (i as f32 + 0.5) * dr;
        let c = wave_color_at(mid_r, r, a);
        if c[3] <= 0.002 {
            continue;
        }
        let mut pb = PathBuilder::stroke(px(stroke_w));
        append_circle(&mut pb, cx, cy, mid_r * ppu);
        if let Ok(path) = pb.build() {
            window.paint_path(
                path,
                Rgba {
                    r: c[0],
                    g: c[1],
                    b: c[2],
                    a: c[3],
                },
            );
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fbm_5_octaves_and_hash2_bounds() {
        for y in -10..10 {
            for x in -10..10 {
                let h = hash2(x, y);
                assert!((0.0..1.0).contains(&h), "hash2 out of [0,1): {h}");
                let n = noise(x as f32 * 0.37, y as f32 * 0.41);
                assert!((0.0..=1.0).contains(&n), "noise out of [0,1]: {n}");
                let f = fbm(x as f32 * 0.28 + 3.1, y as f32 * 0.28 + 3.1);
                assert!((0.0..=1.0).contains(&f), "fbm out of [0,1]: {f}");
            }
        }
        // Deterministic across calls.
        assert_eq!(fbm(1.23, -4.56), fbm(1.23, -4.56));
    }

    #[test]
    fn land_rgba_raster_dimensions_and_colors() {
        let g = build_ground(18.0);
        let expected_n = ((2.0 * 18.0) / STEP).ceil() as usize + 1;
        assert_eq!(g.n, expected_n);
        assert_eq!(g.field.len(), g.n * g.n);
        assert_eq!(g.land_rgba.len(), g.n * g.n * 4);
        assert_eq!(g.ground_bgra.len(), g.n * g.n * 4);

        let mut any_zero = false;
        let mut any_land = false;
        for px in g.land_rgba.chunks_exact(4) {
            assert_eq!(px[0], 11);
            assert_eq!(px[1], 36);
            assert_eq!(px[2], 64);
            assert!(px[3] <= 165);
            if px[3] == 0 {
                any_zero = true;
            }
            if px[3] > 0 {
                any_land = true;
            }
        }
        assert!(any_zero && any_land, "expected both ocean and land pixels");
        assert!(g.render_image().is_some(), "expected valid GPUI RenderImage");
    }

    #[test]
    fn marching_squares_coast_at_053() {
        let g = build_ground(18.0);
        let total_segments: usize = g.tiles.iter().map(|t| t.coast.len()).sum();
        assert!(total_segments > 0, "expected coast segments at COAST={COAST}");
        for tile in &g.tiles {
            for seg in &tile.coast {
                assert!(seg.p[0].is_finite() && seg.p[1].is_finite());
                assert!(seg.q[0].is_finite() && seg.q[1].is_finite());
                assert!(seg.p[0] >= -g.l - STEP && seg.p[0] <= g.l + STEP);
                assert!(seg.p[1] >= -g.l - STEP && seg.p[1] <= g.l + STEP);
            }
        }
    }

    #[test]
    fn circuit_sparkles_dot_cells_7() {
        let g = build_ground(24.0);
        let total_dots: usize = g.tiles.iter().map(|t| t.dots.len()).sum();
        assert!(total_dots > 0, "expected land circuit sparkles");
        for tile in &g.tiles {
            for &[wx, wy] in &tile.dots {
                // Must be centered in a 1/DOT_CELLS cell.
                let cx = (wx * DOT_CELLS as f32 - 0.5).round() as i32;
                let cy = (wy * DOT_CELLS as f32 - 0.5).round() as i32;
                assert!((wx - (cx as f32 + 0.5) / DOT_CELLS as f32).abs() < 1e-5);
                assert!((wy - (cy as f32 + 0.5) / DOT_CELLS as f32).abs() < 1e-5);
                // Must lie on land (>= 0.535).
                let fi = ((wx + g.l) / STEP).round() as usize;
                let fj = ((wy + g.l) / STEP).round() as usize;
                assert!(g.field[fj * g.n + fi] >= 0.535);
            }
        }
    }

    #[test]
    fn grid_3_step_levels_and_skip() {
        // Zoomed in: ppu = 100 -> all 3 levels visible (0.25, 1, 5).
        let view = GroundView {
            x0: -2.0,
            y0: -2.0,
            vw: 4.0,
            vh: 4.0,
            w: 400.0,
            h: 400.0,
        };
        let levels = compute_grid_lines(&view, 2.0);
        assert_eq!(levels.len(), 3);
        assert_eq!(levels[0].level.step, 0.25);
        assert_eq!(levels[1].level.step, 1.0);
        assert_eq!(levels[2].level.step, 5.0);
        assert_eq!(levels[0].line_width_px, 1.0);

        // Coarser level suppresses overlapping lines in finer levels (e.g. x=0.0 is in 5.0, not 0.25 or 1.0).
        assert!(!levels[0].lines.iter().any(|l| l.vertical && l.world_pos == 0.0));
        assert!(!levels[1].lines.iter().any(|l| l.vertical && l.world_pos == 0.0));
        assert!(levels[2].lines.iter().any(|l| l.vertical && l.world_pos == 0.0));

        // Zoomed way out: ppu = 10 -> 0.25 step gap=2.5 (hidden), 1 step gap=10 (visible), 5 step gap=50 (visible).
        let far_view = GroundView {
            x0: -20.0,
            y0: -20.0,
            vw: 40.0,
            vh: 40.0,
            w: 400.0,
            h: 400.0,
        };
        let far_levels = compute_grid_lines(&far_view, 1.0);
        assert_eq!(far_levels.len(), 2);
        assert_eq!(far_levels[0].level.step, 1.0);
        assert_eq!(far_levels[1].level.step, 5.0);
    }

    #[test]
    fn radial_space_fade_from_ground_fade_start() {
        let radius = 24.0;
        assert_eq!(radial_fade(0.0, radius), 1.0);
        assert_eq!(radial_fade(GROUND_FADE_START, radius), 1.0);
        let mid = (GROUND_FADE_START + radius) * 0.5;
        assert!((radial_fade(mid, radius) - 0.5).abs() < 1e-5);
        assert_eq!(radial_fade(radius, radius), 0.0);
        assert_eq!(radial_fade(radius + 5.0, radius), 0.0);

        // Small radius clamps start to radius * 0.6.
        assert_eq!(radial_fade(6.0, 10.0), 1.0);
        assert!(radial_fade(8.0, 10.0) > 0.0 && radial_fade(8.0, 10.0) < 1.0);
        assert_eq!(radial_fade(10.0, 10.0), 0.0);
    }

    #[test]
    fn wave_20s_period_visibility_and_gradient() {
        let radius = 20.0;
        assert_eq!(wave_radius(0.0, radius), 0.0);
        assert!((wave_radius(10.0, radius) - 0.5 * radius * 0.85).abs() < 1e-5);
        assert_eq!(wave_radius(WAVE_PERIOD, radius), 0.0);

        let view = GroundView {
            x0: -5.0,
            y0: -5.0,
            vw: 10.0,
            vh: 10.0,
            w: 400.0,
            h: 400.0,
        };
        assert!(wave_visible(2.0, &view));
        assert!(!wave_visible(15.0, &view));

        assert_eq!(wave_alpha(0.0, radius, 1.0), 0.0);
        assert!(wave_alpha(5.0, radius, 1.0) > 0.9);
        assert_eq!(wave_alpha(radius * 0.85, radius, 1.0), 0.0);

        let peak = wave_color_at(5.0, 5.0, 1.0);
        let edge = wave_color_at(5.0 - WAVE_HALF, 5.0, 1.0);
        assert!((peak[3] - 0.34).abs() < 1e-5);
        assert_eq!(edge[3], 0.0);
    }
}
