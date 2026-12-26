//! Interactive editing tools & geometry utilities:
//! Selection-masked filter compositing, Magic Wand, Blur Brush, Spot Healing,
//! Content-Aware Fill, Trim Rect, and Bilinear Resize.

use crate::selection::MaskBounds;
use rayon::prelude::*;
use std::collections::VecDeque;

/// Blends `filtered` pixels over `original` pixels weighted by a 0..255 `mask` (one byte per pixel).
pub fn blend_with_selection_mask(original: &[u8], filtered: &mut [u8], mask: &[u8]) {
    let pixel_count = (original.len() / 4).min(filtered.len() / 4).min(mask.len());
    filtered[..pixel_count * 4]
        .par_chunks_exact_mut(4)
        .zip(original[..pixel_count * 4].par_chunks_exact(4))
        .zip(mask[..pixel_count].par_iter())
        .for_each(|((dst, orig), &m)| {
            if m == 255 {
                return;
            }
            if m == 0 {
                dst.copy_from_slice(orig);
                return;
            }
            let t = m as f32 / 255.0;
            let inv = 1.0 - t;
            for c in 0..4 {
                dst[c] = (orig[c] as f32 * inv + dst[c] as f32 * t)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        });
}

/// Magic Wand selection producing a 0/255 mask of size `width * height`.
pub fn magic_wand_select(
    pixels: &[u8],
    width: u32,
    height: u32,
    start_x: u32,
    start_y: u32,
    tolerance: u8,
    contiguous: bool,
) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut mask = vec![0u8; w * h];
    let sx = start_x as usize;
    let sy = start_y as usize;
    if sx >= w || sy >= h || pixels.len() < w * h * 4 {
        return mask;
    }

    let seed_idx = (sy * w + sx) * 4;
    let seed = [
        pixels[seed_idx] as i32,
        pixels[seed_idx + 1] as i32,
        pixels[seed_idx + 2] as i32,
        pixels[seed_idx + 3] as i32,
    ];
    let tol = tolerance as i32;

    let matches = |idx: usize| -> bool {
        let p = idx * 4;
        (pixels[p] as i32 - seed[0]).abs() <= tol
            && (pixels[p + 1] as i32 - seed[1]).abs() <= tol
            && (pixels[p + 2] as i32 - seed[2]).abs() <= tol
            && (pixels[p + 3] as i32 - seed[3]).abs() <= tol
    };

    if !contiguous {
        mask.par_iter_mut().enumerate().for_each(|(i, slot)| {
            if matches(i) {
                *slot = 255;
            }
        });
        return mask;
    }

    let mut visited = vec![false; w * h];
    let mut queue = VecDeque::new();
    let start = sy * w + sx;
    visited[start] = true;
    queue.push_back((sx, sy));

    while let Some((x, y)) = queue.pop_front() {
        let idx = y * w + x;
        if !matches(idx) {
            continue;
        }
        mask[idx] = 255;

        let neighbors = [
            (x.wrapping_sub(1), y, x > 0),
            (x + 1, y, x + 1 < w),
            (x, y.wrapping_sub(1), y > 0),
            (x, y + 1, y + 1 < h),
        ];
        for (nx, ny, ok) in neighbors {
            if ok {
                let n_idx = ny * w + nx;
                if !visited[n_idx] {
                    visited[n_idx] = true;
                    queue.push_back((nx, ny));
                }
            }
        }
    }

    mask
}

/// Circular falloff 3x3 Blur Brush matching `applyBlurBrush` in `windows/src/engine/filters.js`.
#[allow(clippy::too_many_arguments)]
pub fn apply_blur_brush(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    strength: f32,
) {
    apply_blur_brush_reaching(pixels, width, height, cx, cy, radius, strength, 1);
}

/// The Blur Brush averaging `reach` pixels to every side, for pixels finer than they are shown.
#[allow(clippy::too_many_arguments)]
pub fn apply_blur_brush_reaching(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    strength: f32,
    reach: usize,
) {
    let w = width as usize;
    let h = height as usize;
    let r = radius.round().max(1.0) as isize;
    let lx = cx.round() as isize;
    let ly = cy.round() as isize;

    let x0 = (lx - r).max(0) as usize;
    let y0 = (ly - r).max(0) as usize;
    let x1 = (lx + r).min(w as isize) as usize;
    let y1 = (ly + r).min(h as isize) as usize;
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return;
    }

    // Sums of everything above and to the left, so an average costs the same at any reach
    let reach = reach.clamp(1, 512);
    let left = x0.saturating_sub(reach);
    let top = y0.saturating_sub(reach);
    let columns = (x1 + reach).min(w) - left;
    let rows = (y1 + reach).min(h) - top;
    let stride = columns + 1;
    let mut sums = vec![[0u64; 4]; stride * (rows + 1)];
    for y in 0..rows {
        let mut line = [0u64; 4];
        for x in 0..columns {
            let idx = ((top + y) * w + left + x) * 4;
            for c in 0..4 {
                line[c] += pixels[idx + c] as u64;
                sums[(y + 1) * stride + x + 1][c] = sums[y * stride + x + 1][c] + line[c];
            }
        }
    }

    let r_f = r as f32;
    let r_sq = r * r;

    for y in (y0 + 1)..(y1 - 1) {
        let above = (y.saturating_sub(reach).max(top) - top) * stride;
        let below = ((y + reach + 1).min(top + rows) - top) * stride;
        for x in (x0 + 1)..(x1 - 1) {
            let dx = x as isize - lx;
            let dy = y as isize - ly;
            let dist_sq = dx * dx + dy * dy;
            if dist_sq > r_sq {
                continue;
            }
            let falloff = (1.0 - (dist_sq as f32).sqrt() / r_f) * strength;
            let before = x.saturating_sub(reach).max(left) - left;
            let after = (x + reach + 1).min(left + columns) - left;
            let count = ((below - above) / stride * (after - before)) as f32;
            let idx = (y * w + x) * 4;
            for c in 0..4 {
                let sum = sums[below + after][c] + sums[above + before][c]
                    - sums[above + after][c]
                    - sums[below + before][c];
                let avg = sum as f32 / count;
                pixels[idx + c] = (pixels[idx + c] as f32 * (1.0 - falloff) + avg * falloff)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Spot Healing Brush: heals a circular patch by smoothly blending perimeter colors inward.
pub fn apply_spot_healing(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    radius: f32,
) {
    let w = width as usize;
    let h = height as usize;
    let r = radius.round().max(2.0) as isize;
    let lx = cx.round() as isize;
    let ly = cy.round() as isize;

    // Sample perimeter ring at distance r + 1
    let mut ring_r = 0.0f32;
    let mut ring_g = 0.0f32;
    let mut ring_b = 0.0f32;
    let mut ring_count = 0.0f32;
    let ring_dist = (r + 1) as f32;
    for step in 0..32 {
        let ang = (step as f32 / 32.0) * std::f32::consts::TAU;
        let sx = (lx as f32 + ang.cos() * ring_dist).round() as isize;
        let sy = (ly as f32 + ang.sin() * ring_dist).round() as isize;
        if sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize {
            let idx = (sy as usize * w + sx as usize) * 4;
            if pixels[idx + 3] > 0 {
                ring_r += pixels[idx] as f32;
                ring_g += pixels[idx + 1] as f32;
                ring_b += pixels[idx + 2] as f32;
                ring_count += 1.0;
            }
        }
    }
    if ring_count <= 0.0 {
        return;
    }
    let avg_r = ring_r / ring_count;
    let avg_g = ring_g / ring_count;
    let avg_b = ring_b / ring_count;

    let x0 = (lx - r).max(0) as usize;
    let y0 = (ly - r).max(0) as usize;
    let x1 = (lx + r).min(w as isize - 1) as usize;
    let y1 = (ly + r).min(h as isize - 1) as usize;
    let r_f = r as f32;

    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 - lx as f32;
            let dy = y as f32 - ly as f32;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > r_f {
                continue;
            }
            let t = (1.0 - dist / r_f).clamp(0.0, 1.0);
            let smooth = t * t * (3.0 - 2.0 * t);
            let idx = (y * w + x) * 4;
            pixels[idx] = (pixels[idx] as f32 * (1.0 - smooth) + avg_r * smooth)
                .round()
                .clamp(0.0, 255.0) as u8;
            pixels[idx + 1] = (pixels[idx + 1] as f32 * (1.0 - smooth) + avg_g * smooth)
                .round()
                .clamp(0.0, 255.0) as u8;
            pixels[idx + 2] = (pixels[idx + 2] as f32 * (1.0 - smooth) + avg_b * smooth)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
}

/// Content-Aware Fill: fills masked pixels (`mask[i] > 0`) by iterative boundary diffusion.
pub fn apply_content_aware_fill(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    mask: &[u8],
    iterations: usize,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || mask.len() < w * h {
        return;
    }

    // Initialize hole pixels with average of unmasked perimeter pixels
    let mut sum = [0.0f64; 3];
    let mut count = 0.0f64;
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if mask[i] == 0 && pixels[i * 4 + 3] > 0 {
                sum[0] += pixels[i * 4] as f64;
                sum[1] += pixels[i * 4 + 1] as f64;
                sum[2] += pixels[i * 4 + 2] as f64;
                count += 1.0;
            }
        }
    }
    if count == 0.0 {
        return;
    }
    let avg = [
        (sum[0] / count).round() as u8,
        (sum[1] / count).round() as u8,
        (sum[2] / count).round() as u8,
    ];
    for (i, &m) in mask.iter().take(w * h).enumerate() {
        if m > 0 {
            let p = i * 4;
            pixels[p] = avg[0];
            pixels[p + 1] = avg[1];
            pixels[p + 2] = avg[2];
            pixels[p + 3] = 255;
        }
    }

    let iters = iterations.clamp(1, 64);
    let mut scratch = pixels.to_vec();
    for _ in 0..iters {
        scratch.copy_from_slice(pixels);
        pixels
            .par_chunks_exact_mut(w * 4)
            .enumerate()
            .for_each(|(y, row)| {
                for x in 0..w {
                    let i = y * w + x;
                    if mask[i] == 0 {
                        continue;
                    }
                    let mut acc = [0u32; 3];
                    let mut n = 0u32;
                    for (nx, ny) in [
                        (x.wrapping_sub(1), y),
                        (x + 1, y),
                        (x, y.wrapping_sub(1)),
                        (x, y + 1),
                    ] {
                        if nx < w && ny < h {
                            let ni = (ny * w + nx) * 4;
                            acc[0] += scratch[ni] as u32;
                            acc[1] += scratch[ni + 1] as u32;
                            acc[2] += scratch[ni + 2] as u32;
                            n += 1;
                        }
                    }
                    if let (Some(r), Some(g), Some(b)) = (
                        acc[0].checked_div(n),
                        acc[1].checked_div(n),
                        acc[2].checked_div(n),
                    ) {
                        let o = x * 4;
                        row[o] = r as u8;
                        row[o + 1] = g as u8;
                        row[o + 2] = b as u8;
                    }
                }
            });
    }
}

/// Calculates the tight bounding box of non-transparent pixels (tolerance 0..=255).
pub fn calculate_trim_rect(
    pixels: &[u8],
    width: u32,
    height: u32,
    tolerance: u8,
) -> Option<MaskBounds> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return None;
    }

    let mut min_x = w;
    let mut min_y = h;
    let mut max_x: Option<usize> = None;
    let mut max_y: Option<usize> = None;

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let a = pixels[(row + x) * 4 + 3];
            if a > tolerance {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = Some(max_x.map_or(x, |m| m.max(x)));
                max_y = Some(max_y.map_or(y, |m| m.max(y)));
            }
        }
    }

    let (mx, my) = (max_x?, max_y?);
    Some(MaskBounds {
        x: min_x as u32,
        y: min_y as u32,
        width: (mx - min_x + 1) as u32,
        height: (my - min_y + 1) as u32,
    })
}

/// Parallel bilinear RGBA8 image resampling for `resizeImage`.
pub fn resize_rgba_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return Vec::new();
    }

    let mut out = vec![0u8; dw * dh * 4];
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;

    out.par_chunks_exact_mut(dw * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let sy = ((y as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let fy = sy - y0 as f32;

            for x in 0..dw {
                let sx = ((x as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let fx = sx - x0 as f32;

                let i00 = (y0 * sw + x0) * 4;
                let i10 = (y0 * sw + x1) * 4;
                let i01 = (y1 * sw + x0) * 4;
                let i11 = (y1 * sw + x1) * 4;
                let o = x * 4;

                for c in 0..4 {
                    let top = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                    let bot = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                    row[o + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                }
            }
        });

    out
}

/// Clone Stamp dab: copies a soft circular patch from `(src_x, src_y)` to `(dst_x, dst_y)`.
#[allow(clippy::too_many_arguments)]
pub fn apply_clone_stamp(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    src_x: f32,
    src_y: f32,
    dst_x: f32,
    dst_y: f32,
    radius: f32,
    hardness: f32,
    opacity: f32,
) {
    let w = width as isize;
    let h = height as isize;
    if w <= 0 || h <= 0 || radius <= 0.0 || opacity <= 0.0 {
        return;
    }

    let r = radius.ceil() as isize;
    let r_f = radius.max(1.0);
    let hard = hardness.clamp(0.0, 1.0);
    let op = opacity.clamp(0.0, 1.0);
    let dx_off = (src_x - dst_x).round() as isize;
    let dy_off = (src_y - dst_y).round() as isize;
    let cx = dst_x.round() as isize;
    let cy = dst_y.round() as isize;

    let copy = pixels.to_vec();
    let y0 = (cy - r).max(0);
    let y1 = (cy + r).min(h - 1);
    let x0 = (cx - r).max(0);
    let x1 = (cx + r).min(w - 1);

    for y in y0..=y1 {
        let sy = y + dy_off;
        if sy < 0 || sy >= h {
            continue;
        }
        for x in x0..=x1 {
            let sx = x + dx_off;
            if sx < 0 || sx >= w {
                continue;
            }
            let d = (((x - cx) * (x - cx) + (y - cy) * (y - cy)) as f32).sqrt();
            if d > r_f {
                continue;
            }
            let norm = d / r_f;
            let falloff = if norm <= hard {
                1.0
            } else {
                let t = (norm - hard) / (1.0 - hard).max(1e-4);
                (1.0 - t).clamp(0.0, 1.0)
            };
            let alpha = falloff * op;
            if alpha <= 0.0 {
                continue;
            }
            let s_idx = (sy as usize * w as usize + sx as usize) * 4;
            let d_idx = (y as usize * w as usize + x as usize) * 4;
            let inv = 1.0 - alpha;
            for c in 0..4 {
                pixels[d_idx + c] = (copy[d_idx + c] as f32 * inv + copy[s_idx + c] as f32 * alpha)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
}
