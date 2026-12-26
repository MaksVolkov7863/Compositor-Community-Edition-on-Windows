//! Compositor 2.x Rayon-accelerated creative & photo filters:
//! Pixelate, RGB Split, Progressive Blur, Tonal Contrast, Reduce Noise, and Retro Print.

use crate::filters::{apply_bloom_glow, apply_gaussian_blur};
use rayon::prelude::*;

#[inline]
fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

#[inline]
fn sample_bilinear_channel(
    src: &[u8],
    width: usize,
    height: usize,
    x: f32,
    y: f32,
    ch: usize,
) -> f32 {
    let max_x = (width - 1) as f32;
    let max_y = (height - 1) as f32;
    let cx = x.clamp(0.0, max_x);
    let cy = y.clamp(0.0, max_y);
    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;

    let p00 = src[(y0 * width + x0) * 4 + ch] as f32;
    let p10 = src[(y0 * width + x1) * 4 + ch] as f32;
    let p01 = src[(y1 * width + x0) * 4 + ch] as f32;
    let p11 = src[(y1 * width + x1) * 4 + ch] as f32;

    let top = p00 + (p10 - p00) * fx;
    let bot = p01 + (p11 - p01) * fx;
    top + (bot - top) * fy
}

#[inline]
fn hash_noise(x: usize, y: usize, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(2_246_822_519));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Pixelate filter: averages RGBA pixels inside square `cell_size × cell_size` blocks.
pub fn apply_pixelate(pixels: &mut [u8], width: u32, height: u32, cell_size: f32) {
    let w = width as usize;
    let h = height as usize;
    let cell = cell_size.round().clamp(1.0, 512.0) as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || cell <= 1 {
        return;
    }

    let blocks_x = w.div_ceil(cell);
    let blocks_y = h.div_ceil(cell);
    let src = pixels.to_vec();

    let mut block_colors = vec![[0u8; 4]; blocks_x * blocks_y];
    block_colors
        .par_iter_mut()
        .enumerate()
        .for_each(|(b_idx, out)| {
            let bx = b_idx % blocks_x;
            let by = b_idx / blocks_x;
            let x0 = bx * cell;
            let y0 = by * cell;
            let x1 = (x0 + cell).min(w);
            let y1 = (y0 + cell).min(h);

            let mut sum_r = 0.0f32;
            let mut sum_g = 0.0f32;
            let mut sum_b = 0.0f32;
            let mut sum_a = 0.0f32;
            let mut count = 0.0f32;

            for y in y0..y1 {
                let row = y * w;
                for x in x0..x1 {
                    let i = (row + x) * 4;
                    let a = src[i + 3] as f32;
                    sum_r += src[i] as f32 * a;
                    sum_g += src[i + 1] as f32 * a;
                    sum_b += src[i + 2] as f32 * a;
                    sum_a += a;
                    count += 1.0;
                }
            }

            if sum_a > 0.0 && count > 0.0 {
                out[0] = clamp_u8(sum_r / sum_a);
                out[1] = clamp_u8(sum_g / sum_a);
                out[2] = clamp_u8(sum_b / sum_a);
                out[3] = clamp_u8(sum_a / count);
            } else {
                *out = [0, 0, 0, 0];
            }
        });

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let by = y / cell;
            for x in 0..w {
                let bx = x / cell;
                let c = block_colors[by * blocks_x + bx];
                let i = x * 4;
                row[i..i + 4].copy_from_slice(&c);
            }
        });
}

/// RGB Split (chromatic aberration) filter supporting directional and radial modes.
/// `cx`, `cy` are normalized center coordinates (0.0..=1.0), `reach` scales radial falloff.
#[allow(clippy::too_many_arguments)]
pub fn apply_rgb_split(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    distance: f32,
    angle_deg: f32,
    radial: bool,
    cx: f32,
    cy: f32,
    reach: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || distance.abs() < 0.01 {
        return;
    }

    let src = pixels.to_vec();
    let rad = angle_deg.to_radians();
    let dir_x = rad.cos() * distance;
    let dir_y = rad.sin() * distance;
    let center_x = cx.clamp(0.0, 1.0) * (w.saturating_sub(1) as f32);
    let center_y = cy.clamp(0.0, 1.0) * (h.saturating_sub(1) as f32);
    let max_dist = ((w as f32).hypot(h as f32) * 0.5).max(1.0);
    let reach_pow = reach.clamp(0.1, 4.0);

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let fy = y as f32;
            for x in 0..w {
                let i = x * 4;
                if src[(y * w + x) * 4 + 3] == 0 {
                    continue;
                }
                let fx = x as f32;
                let (ox, oy) = if radial {
                    let dx = fx - center_x;
                    let dy = fy - center_y;
                    let d = dx.hypot(dy);
                    if d > 1e-4 {
                        let norm = (d / max_dist).clamp(0.0, 1.5).powf(reach_pow);
                        let mag = distance * norm;
                        (dx / d * mag, dy / d * mag)
                    } else {
                        (0.0, 0.0)
                    }
                } else {
                    (dir_x, dir_y)
                };

                let r = sample_bilinear_channel(&src, w, h, fx + ox, fy + oy, 0);
                let g = src[(y * w + x) * 4 + 1] as f32;
                let b = sample_bilinear_channel(&src, w, h, fx - ox, fy - oy, 2);
                row[i] = clamp_u8(r);
                row[i + 1] = clamp_u8(g);
                row[i + 2] = clamp_u8(b);
            }
        });
}

/// Progressive Blur: smoothly varies Gaussian blur radius from `from_radius` to `to_radius`
/// along a linear or radial gradient defined by normalized coordinates `(start_x, start_y)` -> `(end_x, end_y)`.
#[allow(clippy::too_many_arguments)]
pub fn apply_progressive_blur(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    from_radius: f32,
    to_radius: f32,
    start_x: f32,
    start_y: f32,
    end_x: f32,
    end_y: f32,
    radial: bool,
    inverted: bool,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return;
    }

    let r0 = from_radius.clamp(0.0, 8192.0);
    let r1 = to_radius.clamp(0.0, 8192.0);
    let max_r = r0.max(r1);
    if max_r < 0.05 {
        return;
    }
    if (r0 - r1).abs() < 0.05 {
        apply_gaussian_blur(pixels, width, height, r0, false);
        return;
    }

    // Build a 5-level blur pyramid from min_r to max_r
    const LEVELS: usize = 5;
    let min_r = r0.min(r1);
    let mut stack: Vec<Vec<u8>> = Vec::with_capacity(LEVELS);
    for lv in 0..LEVELS {
        let frac = lv as f32 / (LEVELS - 1) as f32;
        let radius = min_r + (max_r - min_r) * frac;
        let mut buf = pixels.to_vec();
        if radius >= 0.1 {
            apply_gaussian_blur(&mut buf, width, height, radius, false);
        }
        stack.push(buf);
    }

    let sx = start_x * w as f32;
    let sy = start_y * h as f32;
    let ex = end_x * w as f32;
    let ey = end_y * h as f32;
    let vx = ex - sx;
    let vy = ey - sy;
    let v_len_sq = (vx * vx + vy * vy).max(1e-4);
    let v_len = v_len_sq.sqrt();
    let ascending = r1 >= r0;

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let fy = y as f32;
            for x in 0..w {
                let fx = x as f32;
                let mut t = if radial {
                    ((fx - sx).hypot(fy - sy) / v_len).clamp(0.0, 1.0)
                } else {
                    (((fx - sx) * vx + (fy - sy) * vy) / v_len_sq).clamp(0.0, 1.0)
                };
                if inverted {
                    t = 1.0 - t;
                }
                // Smoothstep for natural optical transition
                let smooth_t = t * t * (3.0 - 2.0 * t);
                let level_t = if ascending { smooth_t } else { 1.0 - smooth_t };

                let scaled = level_t * (LEVELS - 1) as f32;
                let lo = (scaled.floor() as usize).min(LEVELS - 1);
                let hi = (lo + 1).min(LEVELS - 1);
                let f = scaled - lo as f32;

                let idx = (y * w + x) * 4;
                let i = x * 4;
                for c in 0..4 {
                    let a = stack[lo][idx + c] as f32;
                    let b = stack[hi][idx + c] as f32;
                    row[i + c] = clamp_u8(a + (b - a) * f);
                }
            }
        });
}

/// Tonal Contrast: local detail enhancement separately weighted for shadows, midtones, and highlights.
/// `amount`: overall strength (0.0..=2.0), `radius`: blur radius in pixels,
/// `shadows`/`midtones`/`highlights`: per-zone weights (0.0..=2.0, 1.0 = neutral).
#[allow(clippy::too_many_arguments)]
pub fn apply_tonal_contrast(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    amount: f32,
    radius: f32,
    shadows: f32,
    midtones: f32,
    highlights: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || amount.abs() < 1e-4 {
        return;
    }

    let mut blurred = pixels.to_vec();
    apply_gaussian_blur(
        &mut blurred,
        width,
        height,
        radius.clamp(0.5, 8192.0),
        false,
    );

    let amt = amount.clamp(-2.0, 2.0);
    let sw = shadows.clamp(0.0, 2.0);
    let mw = midtones.clamp(0.0, 2.0);
    let hw = highlights.clamp(0.0, 2.0);

    pixels
        .par_chunks_exact_mut(4)
        .zip(blurred.par_chunks_exact(4))
        .for_each(|(px, bl)| {
            if px[3] == 0 {
                return;
            }
            let r = px[0] as f32 / 255.0;
            let g = px[1] as f32 / 255.0;
            let b = px[2] as f32 / 255.0;
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;

            let br = bl[0] as f32 / 255.0;
            let bg = bl[1] as f32 / 255.0;
            let bb = bl[2] as f32 / 255.0;

            let w_shadow = (1.0 - lum).powi(2);
            let w_high = lum.powi(2);
            let w_mid = (1.0 - w_shadow - w_high).max(0.0);
            let zone_gain = amt * (w_shadow * sw + w_mid * mw + w_high * hw);

            px[0] = clamp_u8((r + (r - br) * zone_gain) * 255.0);
            px[1] = clamp_u8((g + (g - bg) * zone_gain) * 255.0);
            px[2] = clamp_u8((b + (b - bb) * zone_gain) * 255.0);
        });
}

/// Reduce Noise: edge-preserving bilateral filter separating luminance (`strength`, `details`)
/// and chroma (`color`) noise reduction. All parameters in `0.0..=1.0`.
pub fn apply_reduce_noise(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    strength: f32,
    details: f32,
    color: f32,
) {
    let w = width as usize;
    let h = height as usize;
    let lum_strength = strength.clamp(0.0, 1.0);
    let color_strength = color.clamp(0.0, 1.0);
    if w == 0
        || h == 0
        || pixels.len() < w * h * 4
        || (lum_strength < 1e-3 && color_strength < 1e-3)
    {
        return;
    }

    let detail_keep = details.clamp(0.0, 1.0);
    let radius: isize = if lum_strength.max(color_strength) > 0.55 {
        3
    } else {
        2
    };
    let sigma_s = (radius as f32 * 0.85).max(1.0);
    let inv_2s2 = 1.0 / (2.0 * sigma_s * sigma_s);

    // Higher `details` tightens the luminance range sigma so edges stay crisp
    let sigma_l = (0.04 + lum_strength * 0.22) * (1.0 - detail_keep * 0.65);
    let inv_2l2 = 1.0 / (2.0 * sigma_l * sigma_l).max(1e-5);

    let sigma_c = 0.06 + color_strength * 0.30;
    let inv_2c2 = 1.0 / (2.0 * sigma_c * sigma_c).max(1e-5);

    // Precompute YCbCr normalized planes
    let count = w * h;
    let mut y_plane = vec![0.0f32; count];
    let mut cb_plane = vec![0.0f32; count];
    let mut cr_plane = vec![0.0f32; count];

    for idx in 0..count {
        let p = idx * 4;
        let r = pixels[p] as f32 / 255.0;
        let g = pixels[p + 1] as f32 / 255.0;
        let b = pixels[p + 2] as f32 / 255.0;
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        y_plane[idx] = y;
        cb_plane[idx] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
        cr_plane[idx] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
    }

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(py, row)| {
            for px in 0..w {
                let i = px * 4;
                if row[i + 3] == 0 {
                    continue;
                }
                let center_idx = py * w + px;
                let cy = y_plane[center_idx];
                let ccb = cb_plane[center_idx];
                let ccr = cr_plane[center_idx];

                let mut sum_y = 0.0f32;
                let mut sum_wy = 0.0f32;
                let mut sum_cb = 0.0f32;
                let mut sum_cr = 0.0f32;
                let mut sum_wc = 0.0f32;

                for dy in -radius..=radius {
                    let ny = (py as isize + dy).clamp(0, (h - 1) as isize) as usize;
                    for dx in -radius..=radius {
                        let nx = (px as isize + dx).clamp(0, (w - 1) as isize) as usize;
                        let n_idx = ny * w + nx;
                        let d2 = (dx * dx + dy * dy) as f32;
                        let ws = (-d2 * inv_2s2).exp();

                        let dy_val = y_plane[n_idx] - cy;
                        let wy = ws * (-(dy_val * dy_val) * inv_2l2).exp();
                        sum_y += y_plane[n_idx] * wy;
                        sum_wy += wy;

                        let dcb = cb_plane[n_idx] - ccb;
                        let dcr = cr_plane[n_idx] - ccr;
                        let wc = ws * (-((dcb * dcb + dcr * dcr) * inv_2c2)).exp();
                        sum_cb += cb_plane[n_idx] * wc;
                        sum_cr += cr_plane[n_idx] * wc;
                        sum_wc += wc;
                    }
                }

                let filt_y = if sum_wy > 0.0 { sum_y / sum_wy } else { cy };
                let filt_cb = if sum_wc > 0.0 { sum_cb / sum_wc } else { ccb };
                let filt_cr = if sum_wc > 0.0 { sum_cr / sum_wc } else { ccr };

                let out_y = cy + (filt_y - cy) * lum_strength;
                let out_cb = ccb + (filt_cb - ccb) * color_strength;
                let out_cr = ccr + (filt_cr - ccr) * color_strength;

                let r = out_y + 1.402 * out_cr;
                let g = out_y - 0.344_136 * out_cb - 0.714_136 * out_cr;
                let b = out_y + 1.772 * out_cb;

                row[i] = clamp_u8(r * 255.0);
                row[i + 1] = clamp_u8(g * 255.0);
                row[i + 2] = clamp_u8(b * 255.0);
            }
        });
}

/// Retro Print: halftone CMYK dot screen + ink wear + paper grain + optional warm highlight glow.
/// `dot_size` in pixels (2.0..=24.0), `ink_wear`/`grain`/`glow` in `0.0..=1.0`.
pub fn apply_retro_print(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    dot_size: f32,
    ink_wear: f32,
    grain: f32,
    glow: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return;
    }

    let period = dot_size.clamp(2.0, 8192.0);
    let wear = ink_wear.clamp(0.0, 1.0);
    let grain_amt = grain.clamp(0.0, 1.0);
    let glow_amt = glow.clamp(0.0, 1.0);

    // Classic offset-print screen angles (degrees): C=15, M=75, Y=0, K=45
    let angles = [15.0f32, 75.0f32, 0.0f32, 45.0f32];
    let trig: [(f32, f32); 4] = angles.map(|deg| {
        let r = deg.to_radians();
        (r.cos(), r.sin())
    });

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let fy = y as f32;
            for x in 0..w {
                let i = x * 4;
                if row[i + 3] == 0 {
                    continue;
                }
                let fx = x as f32;
                let r = row[i] as f32 / 255.0;
                let g = row[i + 1] as f32 / 255.0;
                let b = row[i + 2] as f32 / 255.0;

                // Convert RGB -> CMYK
                let k = 1.0 - r.max(g).max(b);
                let inv_k = (1.0 - k).max(1e-4);
                let c = ((1.0 - r - k) / inv_k).clamp(0.0, 1.0);
                let m = ((1.0 - g - k) / inv_k).clamp(0.0, 1.0);
                let yk = ((1.0 - b - k) / inv_k).clamp(0.0, 1.0);
                let cmyk = [c, m, yk, k];

                let mut screened = [0.0f32; 4];
                for ch in 0..4 {
                    let (cos_a, sin_a) = trig[ch];
                    let u = (fx * cos_a - fy * sin_a) / period;
                    let v = (fx * sin_a + fy * cos_a) / period;
                    let du = u - u.floor() - 0.5;
                    let dv = v - v.floor() - 0.5;
                    let dist = du.hypot(dv) * std::f32::consts::SQRT_2; // 0..~1
                    let dot_radius = cmyk[ch].sqrt();
                    let edge = 0.14;
                    let t = ((dot_radius - dist) / edge + 0.5).clamp(0.0, 1.0);
                    let wear_drop = if wear > 0.0 {
                        (hash_noise(x, y, 17 + ch as u32) * 0.5 + 0.5) * wear * 0.35
                    } else {
                        0.0
                    };
                    screened[ch] = (t * (1.0 - wear_drop)).clamp(0.0, 1.0);
                }

                // Warm paper base (slight vintage tint)
                let paper_r = 0.98;
                let paper_g = 0.965;
                let paper_b = 0.935;

                let ink_k = 1.0 - screened[3] * 0.92;
                let mut out_r = paper_r * (1.0 - screened[0] * 0.85) * ink_k;
                let mut out_g = paper_g * (1.0 - screened[1] * 0.85) * ink_k;
                let mut out_b = paper_b * (1.0 - screened[2] * 0.85) * ink_k;

                if grain_amt > 0.0 {
                    let n = hash_noise(x, y, 991) * grain_amt * 0.12;
                    out_r += n;
                    out_g += n;
                    out_b += n;
                }

                row[i] = clamp_u8(out_r * 255.0);
                row[i + 1] = clamp_u8(out_g * 255.0);
                row[i + 2] = clamp_u8(out_b * 255.0);
            }
        });

    if glow_amt > 0.01 {
        apply_bloom_glow(pixels, 180.0 - glow_amt * 40.0, glow_amt * 0.75);
    }
}

/// Rim Light filter: adds directional luminous highlight along silhouette/luminance edges.
pub fn apply_rim_light(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    angle_deg: f32,
    width_px: f32,
    intensity: f32,
    color: [u8; 3],
) {
    apply_rim_light_scaled(
        pixels, width, height, angle_deg, width_px, intensity, color, 1.0,
    );
}

/// Rim Light on pixels `scale` times finer than the ones it is seen at; `width_px` is in the finer ones.
#[allow(clippy::too_many_arguments)]
pub fn apply_rim_light_scaled(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    angle_deg: f32,
    width_px: f32,
    intensity: f32,
    color: [u8; 3],
    scale: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || intensity <= 0.0 {
        return;
    }
    let rad = angle_deg.to_radians();
    let dir_x = rad.cos();
    let dir_y = rad.sin();
    let scale = scale.clamp(1.0, 128.0);
    let reach = width_px.clamp(scale, 64.0 * scale);
    let offset = reach.min(8.0 * scale);
    let strength = (intensity / 100.0).clamp(0.0, 2.0);
    let src = pixels.to_vec();

    // Build directional edge map (alpha boundary + strong luminance contrast facing the light)
    let mut edge_rgba = vec![0u8; w * h * 4];
    edge_rgba
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let fy = y as f32;
            for x in 0..w {
                let i = (y * w + x) * 4;
                let a = src[i + 3] as f32 / 255.0;
                if a <= 0.01 {
                    continue;
                }
                let sx = x as f32 + dir_x * offset;
                let sy = fy + dir_y * offset;
                let sample_a = if sx < 0.0 || sy < 0.0 || sx >= w as f32 || sy >= h as f32 {
                    0.0
                } else {
                    sample_bilinear_channel(&src, w, h, sx, sy, 3) / 255.0
                };
                let cur_lum =
                    (0.299 * src[i] as f32 + 0.587 * src[i + 1] as f32 + 0.114 * src[i + 2] as f32)
                        / 255.0;
                let sample_lum = if sx < 0.0 || sy < 0.0 || sx >= w as f32 || sy >= h as f32 {
                    0.0
                } else {
                    let sr = sample_bilinear_channel(&src, w, h, sx, sy, 0);
                    let sg = sample_bilinear_channel(&src, w, h, sx, sy, 1);
                    let sb = sample_bilinear_channel(&src, w, h, sx, sy, 2);
                    (0.299 * sr + 0.587 * sg + 0.114 * sb) / 255.0
                };
                let alpha_edge = (a - sample_a).max(0.0);
                let lum_edge = (cur_lum - sample_lum).max(0.0) * 0.55;
                let rim = (alpha_edge + lum_edge).clamp(0.0, 1.0);
                let out_i = x * 4;
                row[out_i] = clamp_u8(rim * color[0] as f32);
                row[out_i + 1] = clamp_u8(rim * color[1] as f32);
                row[out_i + 2] = clamp_u8(rim * color[2] as f32);
                row[out_i + 3] = 255;
            }
        });

    if reach > 1.5 * scale {
        apply_gaussian_blur(
            &mut edge_rgba,
            width,
            height,
            (reach * 0.35).clamp(scale, 16.0 * scale),
            false,
        );
    }

    pixels
        .par_chunks_exact_mut(4)
        .zip(edge_rgba.par_chunks_exact(4))
        .for_each(|(dst, rim)| {
            if dst[3] == 0 {
                return;
            }
            for ch in 0..3 {
                // Screen-like additive rim blend
                let base = dst[ch] as f32 / 255.0;
                let glow = (rim[ch] as f32 / 255.0) * strength;
                let blended = 1.0 - (1.0 - base) * (1.0 - glow.clamp(0.0, 1.0));
                dst[ch] = clamp_u8(blended * 255.0);
            }
        });
}

/// Lens Correction filter: radial barrel/pincushion distortion, chromatic aberration, and vignette compensation.
pub fn apply_lens_correction(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    distortion: f32,
    chromatic: f32,
    vignette: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return;
    }
    let k = (distortion.clamp(-100.0, 100.0)) / 100.0 * 0.45;
    let ca = (chromatic.clamp(-100.0, 100.0)) / 100.0 * 0.025;
    let vig = (vignette.clamp(-100.0, 100.0)) / 100.0;
    let src = pixels.to_vec();
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let inv_r = 1.0 / (cx * cx + cy * cy).sqrt().max(1.0);

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let ny = (y as f32 - cy) * inv_r;
            for x in 0..w {
                let nx = (x as f32 - cx) * inv_r;
                let r2 = nx * nx + ny * ny;
                let warp_r = 1.0 + (k + ca) * r2;
                let warp_g = 1.0 + k * r2;
                let warp_b = 1.0 + (k - ca) * r2;

                let sx_r = cx + (x as f32 - cx) * warp_r;
                let sy_r = cy + (y as f32 - cy) * warp_r;
                let sx_g = cx + (x as f32 - cx) * warp_g;
                let sy_g = cy + (y as f32 - cy) * warp_g;
                let sx_b = cx + (x as f32 - cx) * warp_b;
                let sy_b = cy + (y as f32 - cy) * warp_b;

                let i = x * 4;
                if sx_g < 0.0 || sy_g < 0.0 || sx_g > (w - 1) as f32 || sy_g > (h - 1) as f32 {
                    row[i..i + 4].fill(0);
                    continue;
                }
                let gain = (1.0 + vig * r2 * 0.85).clamp(0.1, 2.5);
                let r = sample_bilinear_channel(&src, w, h, sx_r, sy_r, 0) * gain;
                let g = sample_bilinear_channel(&src, w, h, sx_g, sy_g, 1) * gain;
                let b = sample_bilinear_channel(&src, w, h, sx_b, sy_b, 2) * gain;
                let a = sample_bilinear_channel(&src, w, h, sx_g, sy_g, 3);
                row[i] = clamp_u8(r);
                row[i + 1] = clamp_u8(g);
                row[i + 2] = clamp_u8(b);
                row[i + 3] = clamp_u8(a);
            }
        });
}

/// Black & White 6-channel hue-weighted monochrome mixer (weights in -200..300%, default ~40/60/40/60/20/80).
pub fn apply_black_and_white(
    pixels: &mut [u8],
    reds: f32,
    yellows: f32,
    greens: f32,
    cyans: f32,
    blues: f32,
    magentas: f32,
) {
    let w_r = reds.clamp(-200.0, 300.0) / 100.0;
    let w_y = yellows.clamp(-200.0, 300.0) / 100.0;
    let w_g = greens.clamp(-200.0, 300.0) / 100.0;
    let w_c = cyans.clamp(-200.0, 300.0) / 100.0;
    let w_b = blues.clamp(-200.0, 300.0) / 100.0;
    let w_m = magentas.clamp(-200.0, 300.0) / 100.0;

    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let delta = max_c - min_c;

        // Photoshop-style gray + chroma contribution weighted by primary/secondary sector
        let gray = if delta <= 1e-6 {
            min_c
        } else {
            let (mid_c, primary_w, secondary_w) = if r >= g && g >= b {
                (g, w_r, w_y)
            } else if g >= r && r >= b {
                (r, w_g, w_y)
            } else if g >= b && b >= r {
                (b, w_g, w_c)
            } else if b >= g && g >= r {
                (g, w_b, w_c)
            } else if b >= r && r >= g {
                (r, w_b, w_m)
            } else {
                (b, w_r, w_m)
            };
            min_c + (max_c - mid_c) * primary_w + (mid_c - min_c) * secondary_w
        };
        let out = clamp_u8(gray * 255.0);
        px[0] = out;
        px[1] = out;
        px[2] = out;
    });
}

/// Color Balance filter: Cyan/Red, Magenta/Green, Yellow/Blue shifts across Shadows, Midtones, Highlights (-100..100).
pub fn apply_color_balance(
    pixels: &mut [u8],
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
    preserve_luminosity: bool,
) {
    let s = [
        shadows[0].clamp(-100.0, 100.0) / 100.0,
        shadows[1].clamp(-100.0, 100.0) / 100.0,
        shadows[2].clamp(-100.0, 100.0) / 100.0,
    ];
    let m = [
        midtones[0].clamp(-100.0, 100.0) / 100.0,
        midtones[1].clamp(-100.0, 100.0) / 100.0,
        midtones[2].clamp(-100.0, 100.0) / 100.0,
    ];
    let h = [
        highlights[0].clamp(-100.0, 100.0) / 100.0,
        highlights[1].clamp(-100.0, 100.0) / 100.0,
        highlights[2].clamp(-100.0, 100.0) / 100.0,
    ];

    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        let r0 = px[0] as f32 / 255.0;
        let g0 = px[1] as f32 / 255.0;
        let b0 = px[2] as f32 / 255.0;
        let lum0 = 0.299 * r0 + 0.587 * g0 + 0.114 * b0;

        let w_shadow = (1.0 - lum0 * 1.5).clamp(0.0, 1.0);
        let w_high = ((lum0 - 0.33) * 1.5).clamp(0.0, 1.0);
        let w_mid = (1.0 - (lum0 - 0.5).abs() * 2.0).clamp(0.0, 1.0);

        let mut r = (r0 + (s[0] * w_shadow + m[0] * w_mid + h[0] * w_high) * 0.5).clamp(0.0, 1.0);
        let mut g = (g0 + (s[1] * w_shadow + m[1] * w_mid + h[1] * w_high) * 0.5).clamp(0.0, 1.0);
        let mut b = (b0 + (s[2] * w_shadow + m[2] * w_mid + h[2] * w_high) * 0.5).clamp(0.0, 1.0);

        if preserve_luminosity {
            let lum1 = 0.299 * r + 0.587 * g + 0.114 * b;
            let diff = lum0 - lum1;
            r = (r + diff).clamp(0.0, 1.0);
            g = (g + diff).clamp(0.0, 1.0);
            b = (b + diff).clamp(0.0, 1.0);
        }

        px[0] = clamp_u8(r * 255.0);
        px[1] = clamp_u8(g * 255.0);
        px[2] = clamp_u8(b * 255.0);
    });
}

#[cfg(test)]
mod p2_filter_tests {
    use super::*;

    #[test]
    fn rim_light_brightens_silhouette_edge() {
        let mut px = vec![0u8; 8 * 8 * 4];
        for y in 2..6 {
            for x in 2..6 {
                let i = (y * 8 + x) * 4;
                px[i..i + 4].copy_from_slice(&[40, 40, 40, 255]);
            }
        }
        apply_rim_light(&mut px, 8, 8, 0.0, 3.0, 100.0, [255, 220, 180]);
        let right_edge = (4 * 8 + 5) * 4;
        assert!(
            px[right_edge] > 80,
            "Right edge facing 0° light must brighten"
        );
    }

    #[test]
    fn lens_correction_black_white_and_color_balance_operate_cleanly() {
        let mut bw = vec![255, 0, 0, 255, 0, 0, 255, 255];
        apply_black_and_white(&mut bw, 100.0, 60.0, 40.0, 60.0, 0.0, 80.0);
        assert_eq!(bw[0], 255);
        assert_eq!(bw[0], bw[1]);
        assert_eq!(bw[4], 0);

        let mut cb = vec![128, 128, 128, 255];
        apply_color_balance(&mut cb, [0.0; 3], [80.0, 0.0, -40.0], [0.0; 3], true);
        assert!(
            cb[0] > cb[2],
            "Positive red / negative blue shifts gray warmer"
        );

        let mut lc: Vec<u8> = (0..8 * 8).flat_map(|_| [128u8, 128, 128, 255]).collect();
        apply_lens_correction(&mut lc, 8, 8, 25.0, 10.0, 20.0);
        assert_eq!(lc[(4 * 8 + 4) * 4 + 3], 255);
    }
}
