//! Compositor 2.x Brushes (Pen with tapering/pressure, Pencil with paper texture, Smudge)
//! and Deformations (Liquify brush modes and Mesh Warp with control pins & Bezier handles).

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[inline]
fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

#[inline]
fn paper_grain(x: usize, y: usize) -> f32 {
    // Deterministic multi-octave paper tooth heightfield in 0.0..=1.0
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    let fine = (h as f32) / (u32::MAX as f32);

    let cx = (x / 2) as u32;
    let cy = (y / 2) as u32;
    let mut h2 = cx
        .wrapping_mul(2_246_822_519)
        .wrapping_add(cy.wrapping_mul(3_266_489_917));
    h2 = (h2 ^ (h2 >> 15)).wrapping_mul(668_265_263);
    h2 ^= h2 >> 13;
    let coarse = (h2 as f32) / (u32::MAX as f32);

    fine * 0.55 + coarse * 0.45
}

#[inline]
fn sample_bilinear_rgba(src: &[u8], width: usize, height: usize, x: f32, y: f32) -> [f32; 4] {
    if x < -0.5 || y < -0.5 || x > width as f32 - 0.5 || y > height as f32 - 0.5 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let cx = x.clamp(0.0, (width - 1) as f32);
    let cy = y.clamp(0.0, (height - 1) as f32);
    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;

    let i00 = (y0 * width + x0) * 4;
    let i10 = (y0 * width + x1) * 4;
    let i01 = (y1 * width + x0) * 4;
    let i11 = (y1 * width + x1) * 4;

    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = src[i00 + c] as f32 + (src[i10 + c] as f32 - src[i00 + c] as f32) * fx;
        let bot = src[i01 + c] as f32 + (src[i11 + c] as f32 - src[i01 + c] as f32) * fx;
        out[c] = top + (bot - top) * fy;
    }
    out
}

/// Far above what the tools offer: a brush grows with the original of a layer shown scaled down.
const MAX_RADIUS: f32 = 8192.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    #[serde(default = "default_pressure")]
    pub pressure: f32,
}

fn default_pressure() -> f32 {
    1.0
}

fn alpha_over_pixel(dst: &mut [u8], color: [u8; 4], alpha: f32) {
    let sa = (color[3] as f32 / 255.0) * alpha.clamp(0.0, 1.0);
    if sa <= 1e-4 {
        return;
    }
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-5 {
        return;
    }
    for c in 0..3 {
        let sc = color[c] as f32 / 255.0;
        let dc = dst[c] as f32 / 255.0;
        let out_c = (sc * sa + dc * da * (1.0 - sa)) / out_a;
        dst[c] = clamp_u8(out_c * 255.0);
    }
    dst[3] = clamp_u8(out_a * 255.0);
}

/// Pen brush: smooth ink stroke with pressure sensitivity and start/end tapering.
#[allow(clippy::too_many_arguments)]
pub fn apply_pen_stroke(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    points: &[StrokePoint],
    color: [u8; 4],
    base_radius: f32,
    taper_start: f32,
    taper_end: f32,
    hardness: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || points.is_empty() {
        return;
    }

    let r_base = base_radius.clamp(0.5, MAX_RADIUS);
    let hard = hardness.clamp(0.0, 1.0);
    let ts = taper_start.clamp(0.0, 0.45);
    let te = taper_end.clamp(0.0, 0.45);

    // Compute cumulative arc length for smooth start/end taper
    let mut cum_len = vec![0.0f32; points.len()];
    for i in 1..points.len() {
        let d = (points[i].x - points[i - 1].x).hypot(points[i].y - points[i - 1].y);
        cum_len[i] = cum_len[i - 1] + d;
    }
    let total_len = cum_len.last().copied().unwrap_or(0.0).max(1e-3);

    let mut stamp = |cx: f32, cy: f32, rad: f32| {
        let r_ceil = rad.ceil() as isize;
        let x0 = (cx.floor() as isize - r_ceil).max(0) as usize;
        let y0 = (cy.floor() as isize - r_ceil).max(0) as usize;
        let x1 = (cx.ceil() as isize + r_ceil).min((w - 1) as isize) as usize;
        let y1 = (cy.ceil() as isize + r_ceil).min((h - 1) as isize) as usize;

        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = (x as f32 - cx).hypot(y as f32 - cy);
                if d <= rad {
                    let norm = d / rad.max(0.5);
                    let falloff = if norm <= hard {
                        1.0
                    } else {
                        let t = (norm - hard) / (1.0 - hard).max(1e-4);
                        (1.0 - t * t).clamp(0.0, 1.0)
                    };
                    let idx = (y * w + x) * 4;
                    alpha_over_pixel(&mut pixels[idx..idx + 4], color, falloff);
                }
            }
        }
    };

    if points.len() == 1 {
        let p = points[0];
        stamp(p.x, p.y, (r_base * p.pressure.clamp(0.1, 1.5)).max(0.5));
        return;
    }

    for i in 1..points.len() {
        let p0 = points[i - 1];
        let p1 = points[i];
        let seg_len = (p1.x - p0.x).hypot(p1.y - p0.y);
        let steps = ((seg_len / (r_base * 0.25).max(0.5)).ceil() as usize).max(1);
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let x = p0.x + (p1.x - p0.x) * t;
            let y = p0.y + (p1.y - p0.y) * t;
            let pressure = (p0.pressure + (p1.pressure - p0.pressure) * t).clamp(0.1, 1.5);
            let arc = (cum_len[i - 1] + seg_len * t) / total_len;
            let taper_s = if ts > 1e-4 && arc < ts { arc / ts } else { 1.0 };
            let taper_e = if te > 1e-4 && arc > 1.0 - te {
                (1.0 - arc) / te
            } else {
                1.0
            };
            let rad = (r_base * pressure * taper_s.min(taper_e)).max(0.5);
            stamp(x, y, rad);
        }
    }
}

/// Pencil brush: graphite stroke modulated by procedural paper tooth texture.
#[allow(clippy::too_many_arguments)]
pub fn apply_pencil_stroke(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    points: &[StrokePoint],
    color: [u8; 4],
    radius: f32,
    grain: f32,
    opacity: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || points.is_empty() {
        return;
    }

    let r_base = radius.clamp(0.5, MAX_RADIUS);
    let grain_amt = grain.clamp(0.0, 1.0);
    let op = opacity.clamp(0.01, 1.0);

    let mut stamp = |cx: f32, cy: f32, pressure: f32| {
        let rad = (r_base * (0.5 + 0.5 * pressure)).max(0.5);
        let r_ceil = rad.ceil() as isize;
        let x0 = (cx.floor() as isize - r_ceil).max(0) as usize;
        let y0 = (cy.floor() as isize - r_ceil).max(0) as usize;
        let x1 = (cx.ceil() as isize + r_ceil).min((w - 1) as isize) as usize;
        let y1 = (cy.ceil() as isize + r_ceil).min((h - 1) as isize) as usize;

        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = (x as f32 - cx).hypot(y as f32 - cy);
                if d <= rad {
                    let edge = (1.0 - (d / rad).powi(2)).clamp(0.0, 1.0);
                    let tooth = paper_grain(x, y);
                    // Graphite catches on raised paper peaks; higher pressure fills valleys
                    let tex = 1.0 - grain_amt
                        + grain_amt * ((tooth + pressure * 0.45 - 0.35) * 1.8).clamp(0.0, 1.0);
                    let a = edge * tex * op * pressure.clamp(0.15, 1.0);
                    if a > 0.01 {
                        let idx = (y * w + x) * 4;
                        alpha_over_pixel(&mut pixels[idx..idx + 4], color, a);
                    }
                }
            }
        }
    };

    if points.len() == 1 {
        stamp(points[0].x, points[0].y, points[0].pressure);
        return;
    }

    for i in 1..points.len() {
        let p0 = points[i - 1];
        let p1 = points[i];
        let seg_len = (p1.x - p0.x).hypot(p1.y - p0.y);
        let steps = ((seg_len / (r_base * 0.35).max(0.75)).ceil() as usize).max(1);
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            stamp(
                p0.x + (p1.x - p0.x) * t,
                p0.y + (p1.y - p0.y) * t,
                p0.pressure + (p1.pressure - p0.pressure) * t,
            );
        }
    }
}

/// Smudge brush: drags and blends existing pixel colors along the stroke path.
pub fn apply_smudge_stroke(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    points: &[StrokePoint],
    radius: f32,
    strength: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || points.len() < 2 {
        return;
    }

    let rad = radius.clamp(1.0, MAX_RADIUS);
    let r_i = rad.ceil() as isize;
    let diam = (r_i * 2 + 1) as usize;
    let str_amt = strength.clamp(0.05, 0.98);

    // Pickup buffer initialized from the first stroke point
    let mut carry = vec![0.0f32; diam * diam * 4];
    let p_start = points[0];
    for dy in -r_i..=r_i {
        for dx in -r_i..=r_i {
            let sx = (p_start.x.round() as isize + dx).clamp(0, (w - 1) as isize) as usize;
            let sy = (p_start.y.round() as isize + dy).clamp(0, (h - 1) as isize) as usize;
            let si = (sy * w + sx) * 4;
            let ci = ((dy + r_i) as usize * diam + (dx + r_i) as usize) * 4;
            for c in 0..4 {
                carry[ci + c] = pixels[si + c] as f32;
            }
        }
    }

    for i in 1..points.len() {
        let p0 = points[i - 1];
        let p1 = points[i];
        let seg_len = (p1.x - p0.x).hypot(p1.y - p0.y);
        let steps = ((seg_len / (rad * 0.25).max(1.0)).ceil() as usize).max(1);
        for s in 1..=steps {
            let t = s as f32 / steps as f32;
            let cx = (p0.x + (p1.x - p0.x) * t).round() as isize;
            let cy = (p0.y + (p1.y - p0.y) * t).round() as isize;

            for dy in -r_i..=r_i {
                let py = cy + dy;
                if py < 0 || py >= h as isize {
                    continue;
                }
                for dx in -r_i..=r_i {
                    let px = cx + dx;
                    if px < 0 || px >= w as isize {
                        continue;
                    }
                    let dist = (dx as f32).hypot(dy as f32);
                    if dist > rad {
                        continue;
                    }
                    let falloff = (1.0 - dist / rad).powi(2) * str_amt;
                    let pi = (py as usize * w + px as usize) * 4;
                    let ci = ((dy + r_i) as usize * diam + (dx + r_i) as usize) * 4;

                    for c in 0..4 {
                        let dst_v = pixels[pi + c] as f32;
                        let carry_v = carry[ci + c];
                        let blended = dst_v + (carry_v - dst_v) * falloff;
                        pixels[pi + c] = clamp_u8(blended);
                        carry[ci + c] = carry_v * str_amt + dst_v * (1.0 - str_amt);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LiquifyMode {
    #[default]
    Push,
    Bloat,
    Pinch,
    TwirlCw,
    TwirlCcw,
}

impl LiquifyMode {
    pub fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "bloat" => Self::Bloat,
            "pinch" => Self::Pinch,
            "twirl-cw" | "twirl_cw" | "twirl" => Self::TwirlCw,
            "twirl-ccw" | "twirl_ccw" => Self::TwirlCcw,
            _ => Self::Push,
        }
    }
}

/// Applies a single Liquify brush dab (Push, Bloat, Pinch, Twirl CW/CCW) with smooth falloff.
#[allow(clippy::too_many_arguments)]
pub fn apply_liquify_dab(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    dx: f32,
    dy: f32,
    radius: f32,
    strength: f32,
    mode: LiquifyMode,
) {
    let w = width as usize;
    let h = height as usize;
    let rad = radius.clamp(2.0, MAX_RADIUS);
    let str_amt = strength.clamp(0.01, 1.0);
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return;
    }

    let r_i = rad.ceil() as isize;
    let x0 = (cx.floor() as isize - r_i).max(0) as usize;
    let y0 = (cy.floor() as isize - r_i).max(0) as usize;
    let x1 = (cx.ceil() as isize + r_i).min((w - 1) as isize) as usize;
    let y1 = (cy.ceil() as isize + r_i).min((h - 1) as isize) as usize;
    if x0 > x1 || y0 > y1 {
        return;
    }

    let src = pixels.to_vec();
    let rad_sq = rad * rad;

    for y in y0..=y1 {
        let ry = y as f32 - cy;
        for x in x0..=x1 {
            let rx = x as f32 - cx;
            let dist_sq = rx * rx + ry * ry;
            if dist_sq >= rad_sq {
                continue;
            }
            let norm = (dist_sq / rad_sq).sqrt();
            let falloff = (1.0 - norm * norm).powi(2) * str_amt;

            let (sx, sy) = match mode {
                LiquifyMode::Push => (x as f32 - dx * falloff, y as f32 - dy * falloff),
                LiquifyMode::Bloat => {
                    let scale = 1.0 - 0.55 * falloff;
                    (cx + rx * scale, cy + ry * scale)
                }
                LiquifyMode::Pinch => {
                    let scale = 1.0 + 0.75 * falloff;
                    (cx + rx * scale, cy + ry * scale)
                }
                LiquifyMode::TwirlCw | LiquifyMode::TwirlCcw => {
                    let sign = if matches!(mode, LiquifyMode::TwirlCw) {
                        1.0
                    } else {
                        -1.0
                    };
                    let theta = sign * falloff * 1.25;
                    let cos_t = theta.cos();
                    let sin_t = theta.sin();
                    (cx + rx * cos_t - ry * sin_t, cy + rx * sin_t + ry * cos_t)
                }
            };

            let sample = sample_bilinear_rgba(&src, w, h, sx, sy);
            let idx = (y * w + x) * 4;
            for c in 0..4 {
                pixels[idx + c] = clamp_u8(sample[c]);
            }
        }
    }
}

/// Control grid for Mesh Warp with pins and optional Bezier tangent handles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshWarpGrid {
    /// Number of columns of control pins (>= 2)
    pub cols: usize,
    /// Number of rows of control pins (>= 2)
    pub rows: usize,
    /// Normalized `(x, y)` positions in `0.0..=1.0` for each pin (`rows * cols` entries, row-major)
    pub points: Vec<[f32; 2]>,
    /// Optional Bezier tangent tension (0.0 = bilinear, 0.5 = smooth bicubic Catmull-Rom/Bezier)
    #[serde(default = "default_tension")]
    pub tension: f32,
}

fn default_tension() -> f32 {
    0.5
}

impl MeshWarpGrid {
    pub fn identity(cols: usize, rows: usize) -> Self {
        let c = cols.max(2);
        let r = rows.max(2);
        let mut points = Vec::with_capacity(c * r);
        for row in 0..r {
            let v = row as f32 / (r - 1) as f32;
            for col in 0..c {
                let u = col as f32 / (c - 1) as f32;
                points.push([u, v]);
            }
        }
        Self {
            cols: c,
            rows: r,
            points,
            tension: 0.5,
        }
    }

    fn pin(&self, col: isize, row: isize) -> [f32; 2] {
        let c = col.clamp(0, (self.cols - 1) as isize) as usize;
        let r = row.clamp(0, (self.rows - 1) as isize) as usize;
        self.points[r * self.cols + c]
    }

    /// Evaluates the bicubic Bezier / Catmull-Rom patch displacement at normalized `(u, v)`.
    fn eval_displacement(&self, u: f32, v: f32) -> [f32; 2] {
        let fu = u.clamp(0.0, 1.0) * (self.cols - 1) as f32;
        let fv = v.clamp(0.0, 1.0) * (self.rows - 1) as f32;
        let c0 = (fu.floor() as isize).min((self.cols - 2) as isize);
        let r0 = (fv.floor() as isize).min((self.rows - 2) as isize);
        let tu = fu - c0 as f32;
        let tv = fv - r0 as f32;

        let s = self.tension.clamp(0.0, 1.0);
        let cubic = |p0: f32, p1: f32, p2: f32, p3: f32, t: f32| -> f32 {
            // Cubic Hermite / Bezier interpolation with tension `s`
            let m1 = s * (p2 - p0);
            let m2 = s * (p3 - p1);
            let t2 = t * t;
            let t3 = t2 * t;
            (2.0 * t3 - 3.0 * t2 + 1.0) * p1
                + (t3 - 2.0 * t2 + t) * m1
                + (-2.0 * t3 + 3.0 * t2) * p2
                + (t3 - t2) * m2
        };

        let mut row_x = [0.0f32; 4];
        let mut row_y = [0.0f32; 4];
        for (idx, dr) in (-1isize..=2).enumerate() {
            let r = r0 + dr;
            let p0 = self.pin(c0 - 1, r);
            let p1 = self.pin(c0, r);
            let p2 = self.pin(c0 + 1, r);
            let p3 = self.pin(c0 + 2, r);
            row_x[idx] = cubic(p0[0], p1[0], p2[0], p3[0], tu);
            row_y[idx] = cubic(p0[1], p1[1], p2[1], p3[1], tu);
        }

        let target_x = cubic(row_x[0], row_x[1], row_x[2], row_x[3], tv);
        let target_y = cubic(row_y[0], row_y[1], row_y[2], row_y[3], tv);
        [target_x - u, target_y - v]
    }
}

/// Applies Mesh Warp to `pixels` in-place using Rayon-parallel bicubic inverse displacement sampling.
pub fn apply_mesh_warp(pixels: &mut [u8], width: u32, height: u32, grid: &MeshWarpGrid) {
    let w = width as usize;
    let h = height as usize;
    if w == 0
        || h == 0
        || pixels.len() < w * h * 4
        || grid.cols < 2
        || grid.rows < 2
        || grid.points.len() != grid.cols * grid.rows
    {
        return;
    }

    let src = pixels.to_vec();
    let max_x = (w - 1).max(1) as f32;
    let max_y = (h - 1).max(1) as f32;

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let v = y as f32 / max_y;
            for x in 0..w {
                let u = x as f32 / max_x;
                // 3-step fixed-point inversion of the forward bicubic mesh mapping
                let mut su = u;
                let mut sv = v;
                for _ in 0..3 {
                    let disp = grid.eval_displacement(su, sv);
                    su = u - disp[0];
                    sv = v - disp[1];
                }
                let sample = sample_bilinear_rgba(&src, w, h, su * max_x, sv * max_y);
                let i = x * 4;
                for c in 0..4 {
                    row[i + c] = clamp_u8(sample[c]);
                }
            }
        });
}
