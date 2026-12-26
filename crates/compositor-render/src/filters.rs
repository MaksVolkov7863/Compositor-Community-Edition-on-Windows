//! Image processing filters and adjustments matching `windows/src/engine/filters.js` and `engine.js`.

use compositor_core::{hsl_to_rgb, rgb_to_hsl};
use rayon::prelude::*;

pub fn invert(pixels: &mut [u8]) {
    pixels.par_chunks_exact_mut(4).for_each(|chunk| {
        chunk[0] = 255 - chunk[0];
        chunk[1] = 255 - chunk[1];
        chunk[2] = 255 - chunk[2];
    });
}

pub fn adjust_brightness_contrast(pixels: &mut [u8], brightness: f32, contrast: f32) {
    let c = contrast.clamp(-1.0, 1.0);
    let denom = (255.0 * (259.0 - c * 255.0)).max(1.0);
    let factor = (259.0 * (c * 255.0 + 255.0)) / denom;
    let b_offset = brightness * 255.0;

    pixels.par_chunks_exact_mut(4).for_each(|chunk| {
        for ch in chunk.iter_mut().take(3) {
            let val = *ch as f32 + b_offset;
            let adjusted = factor * (val - 128.0) + 128.0;
            *ch = adjusted.clamp(0.0, 255.0).round() as u8;
        }
    });
}

/// Applies Levels adjustment (black/white input, gamma, output black/white) to RGBA8 pixels.
pub fn apply_levels(
    pixels: &mut [u8],
    black_point: f32,
    gamma: f32,
    white_point: f32,
    out_black: f32,
    out_white: f32,
) {
    let gamma = gamma.max(0.01);
    let range = (white_point - black_point).max(1.0);
    let out_range = out_white - out_black;
    let inv_gamma = 1.0 / gamma;

    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let norm = ((i as f32 - black_point) / range).clamp(0.0, 1.0);
        let mapped = out_black + norm.powf(inv_gamma) * out_range;
        *slot = mapped.clamp(0.0, 255.0).round() as u8;
    }

    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        px[0] = lut[px[0] as usize];
        px[1] = lut[px[1] as usize];
        px[2] = lut[px[2] as usize];
    });
}

/// Computed input black/white clip points for Auto Levels / Auto Contrast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoLevelsResult {
    pub r_black: f32,
    pub r_white: f32,
    pub g_black: f32,
    pub g_white: f32,
    pub b_black: f32,
    pub b_white: f32,
    pub lum_black: f32,
    pub lum_white: f32,
}

fn percentile_bounds(hist: &[u32; 256], total: u32, clip_percent: f32) -> (f32, f32) {
    if total == 0 {
        return (0.0, 255.0);
    }
    let clip = ((total as f64) * (clip_percent.clamp(0.0, 49.0) as f64 / 100.0)).floor() as u32;
    let mut low = 0usize;
    let mut acc = 0u32;
    for (i, &c) in hist.iter().enumerate() {
        acc = acc.saturating_add(c);
        if acc > clip {
            low = i;
            break;
        }
    }
    let mut high = 255usize;
    let mut acc_hi = 0u32;
    for (i, &c) in hist.iter().enumerate().rev() {
        acc_hi = acc_hi.saturating_add(c);
        if acc_hi > clip {
            high = i;
            break;
        }
    }
    if high <= low {
        (0.0, 255.0)
    } else {
        (low as f32, high as f32)
    }
}

/// Computes per-channel and luminance black/white clip points for Auto Levels / Auto Contrast.
pub fn compute_auto_levels(pixels: &[u8], clip_percent: f32) -> AutoLevelsResult {
    let mut hr = [0u32; 256];
    let mut hg = [0u32; 256];
    let mut hb = [0u32; 256];
    let mut hl = [0u32; 256];
    let mut total = 0u32;
    for px in pixels.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        hr[px[0] as usize] += 1;
        hg[px[1] as usize] += 1;
        hb[px[2] as usize] += 1;
        let lum = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32)
            .round()
            .clamp(0.0, 255.0) as usize;
        hl[lum] += 1;
        total += 1;
    }
    let (r_black, r_white) = percentile_bounds(&hr, total, clip_percent);
    let (g_black, g_white) = percentile_bounds(&hg, total, clip_percent);
    let (b_black, b_white) = percentile_bounds(&hb, total, clip_percent);
    let (lum_black, lum_white) = percentile_bounds(&hl, total, clip_percent);
    AutoLevelsResult {
        r_black,
        r_white,
        g_black,
        g_white,
        b_black,
        b_white,
        lum_black,
        lum_white,
    }
}

fn build_channel_stretch_lut(black: f32, white: f32) -> [u8; 256] {
    let range = (white - black).max(1.0);
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let norm = ((i as f32 - black) / range).clamp(0.0, 1.0);
        *slot = (norm * 255.0).round() as u8;
    }
    lut
}

/// Auto Levels (Auto Tone): stretches R, G, and B channels independently using percentile clipping.
pub fn apply_auto_levels(pixels: &mut [u8], clip_percent: f32) -> AutoLevelsResult {
    let bounds = compute_auto_levels(pixels, clip_percent);
    let lut_r = build_channel_stretch_lut(bounds.r_black, bounds.r_white);
    let lut_g = build_channel_stretch_lut(bounds.g_black, bounds.g_white);
    let lut_b = build_channel_stretch_lut(bounds.b_black, bounds.b_white);
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        px[0] = lut_r[px[0] as usize];
        px[1] = lut_g[px[1] as usize];
        px[2] = lut_b[px[2] as usize];
    });
    bounds
}

/// Auto Contrast: stretches all 3 RGB channels uniformly by composite luminance bounds.
pub fn apply_auto_contrast(pixels: &mut [u8], clip_percent: f32) -> AutoLevelsResult {
    let bounds = compute_auto_levels(pixels, clip_percent);
    let lut = build_channel_stretch_lut(bounds.lum_black, bounds.lum_white);
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        px[0] = lut[px[0] as usize];
        px[1] = lut[px[1] as usize];
        px[2] = lut[px[2] as usize];
    });
    bounds
}

/// Computes a 256-bin luminance histogram over non-transparent RGBA8 pixels.
pub fn compute_histogram(pixels: &[u8]) -> [u32; 256] {
    let mut hist = [0u32; 256];
    for px in pixels.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        let lum = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32)
            .round()
            .clamp(0.0, 255.0) as usize;
        hist[lum] += 1;
    }
    hist
}

/// Applies Hue/Saturation/Lightness shift (`hue_shift`: -180..180, `sat_shift`/`light_shift`: -100..100).
pub fn apply_hue_saturation(pixels: &mut [u8], hue_shift: f32, sat_shift: f32, light_shift: f32) {
    let ds = sat_shift / 100.0;
    let dl = light_shift / 100.0;
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        let (h, s, l) = rgb_to_hsl(px[0], px[1], px[2]);
        let (r, g, b) = hsl_to_rgb(h + hue_shift, s + ds, l + dl);
        px[0] = r;
        px[1] = g;
        px[2] = b;
    });
}

/// Two-pass separable Gaussian blur with Rayon row/column parallelism.
pub fn apply_gaussian_blur(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    radius: f32,
    preserve_transparency: bool,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || radius <= 0.05 {
        return;
    }
    if radius >= 96.0 {
        wide_gaussian_blur(pixels, w, h, radius / 2.0, preserve_transparency);
        return;
    }

    let sigma = (radius / 2.0).max(0.5);
    let k_radius = (sigma * 3.0).ceil() as isize;
    let mut kernel = Vec::with_capacity((2 * k_radius + 1) as usize);
    let mut sum = 0.0f32;
    for k in -k_radius..=k_radius {
        let weight = (-(k * k) as f32 / (2.0 * sigma * sigma)).exp();
        kernel.push(weight);
        sum += weight;
    }
    for w_k in &mut kernel {
        *w_k /= sum;
    }

    let src = pixels.to_vec();
    let mut temp = vec![0u8; src.len()];

    // Horizontal pass
    temp.par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row_out)| {
            let row_base = y * w;
            for x in 0..w {
                let mut acc = [0.0f32; 4];
                for (ki, &weight) in kernel.iter().enumerate() {
                    let sx =
                        (x as isize + ki as isize - k_radius).clamp(0, w as isize - 1) as usize;
                    let idx = (row_base + sx) * 4;
                    for c in 0..4 {
                        acc[c] += src[idx + c] as f32 * weight;
                    }
                }
                let out_idx = x * 4;
                for c in 0..4 {
                    row_out[out_idx + c] = acc[c].clamp(0.0, 255.0).round() as u8;
                }
            }
        });

    // Vertical pass
    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row_out)| {
            for x in 0..w {
                let mut acc = [0.0f32; 4];
                for (ki, &weight) in kernel.iter().enumerate() {
                    let sy =
                        (y as isize + ki as isize - k_radius).clamp(0, h as isize - 1) as usize;
                    let idx = (sy * w + x) * 4;
                    for c in 0..4 {
                        acc[c] += temp[idx + c] as f32 * weight;
                    }
                }
                let out_idx = x * 4;
                row_out[out_idx] = acc[0].clamp(0.0, 255.0).round() as u8;
                row_out[out_idx + 1] = acc[1].clamp(0.0, 255.0).round() as u8;
                row_out[out_idx + 2] = acc[2].clamp(0.0, 255.0).round() as u8;
                if !preserve_transparency {
                    row_out[out_idx + 3] = acc[3].clamp(0.0, 255.0).round() as u8;
                }
            }
        });
}

/// A blur this wide leaves no fine detail, so it is made on a reduced copy and enlarged again.
/// That keeps its cost the same however wide it is.
fn wide_gaussian_blur(
    pixels: &mut [u8],
    w: usize,
    h: usize,
    sigma: f32,
    preserve_transparency: bool,
) {
    let factor = (sigma / 12.0).floor().max(1.0) as usize;
    let sw = w.div_ceil(factor);
    let sh = h.div_ceil(factor);

    let mut small = vec![[0.0f32; 4]; sw * sh];
    small
        .par_chunks_exact_mut(sw)
        .enumerate()
        .for_each(|(sy, row)| {
            let (y0, y1) = (sy * h / sh, (sy + 1) * h / sh);
            for (sx, out) in row.iter_mut().enumerate() {
                let (x0, x1) = (sx * w / sw, (sx + 1) * w / sw);
                for y in y0..y1 {
                    for px in pixels[(y * w + x0) * 4..(y * w + x1) * 4]
                        .as_chunks::<4>()
                        .0
                    {
                        for c in 0..4 {
                            out[c] += px[c] as f32;
                        }
                    }
                }
                let count = ((y1 - y0) * (x1 - x0)) as f32;
                out.iter_mut().for_each(|v| *v /= count);
            }
        });

    let kernel = |sigma: f32| -> Vec<f32> {
        let reach = (sigma * 3.0).ceil() as isize;
        let weights: Vec<f32> = (-reach..=reach)
            .map(|k| (-((k * k) as f32) / (2.0 * sigma * sigma)).exp())
            .collect();
        let sum: f32 = weights.iter().sum();
        weights.iter().map(|v| v / sum).collect()
    };
    let blur = |src: &[[f32; 4]], kernel: &[f32], vertical: bool| -> Vec<[f32; 4]> {
        let reach = (kernel.len() / 2) as isize;
        let mut out = vec![[0.0f32; 4]; src.len()];
        out.par_chunks_exact_mut(sw)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, px) in row.iter_mut().enumerate() {
                    for (k, weight) in kernel.iter().enumerate() {
                        let shift = k as isize - reach;
                        let from = if vertical {
                            (y as isize + shift).clamp(0, sh as isize - 1) as usize * sw + x
                        } else {
                            y * sw + (x as isize + shift).clamp(0, sw as isize - 1) as usize
                        };
                        for c in 0..4 {
                            px[c] += src[from][c] * weight;
                        }
                    }
                }
            });
        out
    };
    let across = blur(&small, &kernel(sigma * sw as f32 / w as f32), false);
    let small = blur(&across, &kernel(sigma * sh as f32 / h as f32), true);

    let place = |v: usize, size: usize, reduced: usize| {
        let at = ((v as f32 + 0.5) * reduced as f32 / size as f32 - 0.5)
            .clamp(0.0, (reduced - 1) as f32);
        let low = at as usize;
        (low, (low + 1).min(reduced - 1), at - low as f32)
    };
    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let (y0, y1, ty) = place(y, h, sh);
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x0, x1, tx) = place(x, w, sw);
                let (a, b) = (small[y0 * sw + x0], small[y0 * sw + x1]);
                let (c, d) = (small[y1 * sw + x0], small[y1 * sw + x1]);
                for i in 0..if preserve_transparency { 3 } else { 4 } {
                    let top = a[i] + (b[i] - a[i]) * tx;
                    let bottom = c[i] + (d[i] - c[i]) * tx;
                    px[i] = (top + (bottom - top) * ty).round().clamp(0.0, 255.0) as u8;
                }
            }
        });
}

/// Applies sharpening 3x3 kernel matching `applySharpen` in `windows/src/engine/filters.js`.
pub fn apply_sharpen(pixels: &mut [u8], width: u32, height: u32, amount: f32) {
    let w = width as usize;
    let h = height as usize;
    if w < 3 || h < 3 {
        return;
    }
    let src = pixels.to_vec();
    let strength = amount.max(0.1);
    let center = 1.0 + 4.0 * strength;
    let edge = -strength;

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row_out)| {
            if y == 0 || y == h - 1 {
                return;
            }
            for x in 1..w - 1 {
                let i = (y * w + x) * 4;
                if src[i + 3] == 0 {
                    continue;
                }
                let out_i = x * 4;
                for c in 0..3 {
                    let top = src[((y - 1) * w + x) * 4 + c] as f32;
                    let bottom = src[((y + 1) * w + x) * 4 + c] as f32;
                    let left = src[(y * w + (x - 1)) * 4 + c] as f32;
                    let right = src[(y * w + (x + 1)) * 4 + c] as f32;
                    let mid = src[i + c] as f32;
                    let val = mid * center + (top + bottom + left + right) * edge;
                    row_out[out_i + c] = val.round().clamp(0.0, 255.0) as u8;
                }
            }
        });
}

/// Applies Vignette matching `applyVignette` in `windows/src/engine/filters.js`.
pub fn apply_vignette(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    amount: f32,
    radius: f32,
    roundness: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let max_dist = (cx * cx + cy * cy).sqrt() * radius;
    let half_max = max_dist * 0.5;
    let x_scale = if (roundness - 1.0).abs() < f32::EPSILON {
        1.0
    } else {
        w as f32 / h as f32
    };

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let dy = y as f32 - cy;
            for x in 0..w {
                let i = x * 4;
                if row[i + 3] == 0 {
                    continue;
                }
                let dx = (x as f32 - cx) * x_scale;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > half_max && half_max > 0.0 {
                    let vig = ((dist - half_max) / half_max).min(1.0);
                    let darken = (1.0 - vig * amount).max(0.0);
                    row[i] = (row[i] as f32 * darken).round().clamp(0.0, 255.0) as u8;
                    row[i + 1] = (row[i + 1] as f32 * darken).round().clamp(0.0, 255.0) as u8;
                    row[i + 2] = (row[i + 2] as f32 * darken).round().clamp(0.0, 255.0) as u8;
                }
            }
        });
}

/// Applies Bloom Glow matching `applyBloomGlow` in `windows/src/engine/filters.js`.
pub fn apply_bloom_glow(pixels: &mut [u8], threshold: f32, intensity: f32) {
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        let lum = 0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32;
        if lum > threshold {
            let boost = (lum - threshold) * intensity;
            px[0] = (px[0] as f32 + boost).clamp(0.0, 255.0) as u8;
            px[1] = (px[1] as f32 + boost).clamp(0.0, 255.0) as u8;
            px[2] = (px[2] as f32 + boost).clamp(0.0, 255.0) as u8;
        }
    });
}

/// Applies Scanlines matching `applyScanlines` in `windows/src/engine/filters.js`.
#[allow(clippy::too_many_arguments)]
pub fn apply_scanlines(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    spacing: usize,
    line_width: usize,
    intensity: f32,
    horizontal: bool,
    glow: f32,
    black_level: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let spacing = spacing.max(2);
    let line_width = line_width.max(1);
    let factor = (1.0 - intensity * (1.0 - glow * 0.005)).max(0.0);

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let i = x * 4;
                if row[i + 3] == 0 {
                    continue;
                }
                let pos = if horizontal { y } else { x };
                let is_line = (pos % spacing) < line_width;
                if !is_line {
                    let r_val = (row[i] as f32 * factor + black_level)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    let g_val = (row[i + 1] as f32 * factor + black_level)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    let b_val = (row[i + 2] as f32 * factor + black_level)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    row[i] = r_val;
                    row[i + 1] = g_val;
                    row[i + 2] = b_val;
                } else if black_level > 0.0 {
                    row[i] = (row[i] as f32 + black_level).min(255.0) as u8;
                    row[i + 1] = (row[i + 1] as f32 + black_level).min(255.0) as u8;
                    row[i + 2] = (row[i + 2] as f32 + black_level).min(255.0) as u8;
                }
            }
        });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DitherMethod {
    Bayer2,
    Bayer4,
    Bayer8,
    FloydSteinberg,
    Atkinson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DitherPalette {
    Mono,
    Gray2,
    Color4,
}

/// Applies ordered (Bayer 2/4/8) or error-diffusion (Floyd-Steinberg / Atkinson) dithering.
pub fn apply_dither(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    method: DitherMethod,
    palette: DitherPalette,
    spread: f32,
    chunky: usize,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }

    let chunky = chunky.max(1);
    if chunky > 1 {
        for y in (0..h).step_by(chunky) {
            for x in (0..w).step_by(chunky) {
                let i = (y * w + x) * 4;
                let px = [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]];
                for cy in 0..chunky {
                    if y + cy >= h {
                        break;
                    }
                    for cx in 0..chunky {
                        if x + cx >= w {
                            break;
                        }
                        let idx = ((y + cy) * w + (x + cx)) * 4;
                        pixels[idx..idx + 4].copy_from_slice(&px);
                    }
                }
            }
        }
    }

    match method {
        DitherMethod::Bayer2 | DitherMethod::Bayer4 | DitherMethod::Bayer8 => {
            const B2: [[f32; 2]; 2] = [[0.0, 2.0], [3.0, 1.0]];
            const B4: [[f32; 4]; 4] = [
                [0.0, 8.0, 2.0, 10.0],
                [12.0, 4.0, 14.0, 6.0],
                [3.0, 11.0, 1.0, 9.0],
                [15.0, 7.0, 13.0, 5.0],
            ];
            const B8: [[f32; 8]; 8] = [
                [0.0, 32.0, 8.0, 40.0, 2.0, 34.0, 10.0, 42.0],
                [48.0, 16.0, 56.0, 24.0, 50.0, 18.0, 58.0, 26.0],
                [12.0, 44.0, 4.0, 36.0, 14.0, 46.0, 6.0, 38.0],
                [60.0, 28.0, 52.0, 20.0, 62.0, 30.0, 54.0, 22.0],
                [3.0, 35.0, 11.0, 43.0, 1.0, 33.0, 9.0, 41.0],
                [51.0, 19.0, 59.0, 27.0, 49.0, 17.0, 57.0, 25.0],
                [15.0, 47.0, 7.0, 39.0, 13.0, 45.0, 5.0, 37.0],
                [63.0, 31.0, 55.0, 23.0, 61.0, 29.0, 53.0, 21.0],
            ];

            pixels
                .par_chunks_exact_mut(w * 4)
                .enumerate()
                .for_each(|(y, row)| {
                    for x in 0..w {
                        let i = x * 4;
                        if row[i + 3] == 0 {
                            continue;
                        }
                        let m = match method {
                            DitherMethod::Bayer2 => B2[y % 2][x % 2] / 4.0 - 0.5,
                            DitherMethod::Bayer4 => B4[y % 4][x % 4] / 16.0 - 0.5,
                            DitherMethod::Bayer8 => B8[y % 8][x % 8] / 64.0 - 0.5,
                            _ => 0.0,
                        };
                        let threshold = m * spread;
                        for ch in row[i..i + 3].iter_mut() {
                            let val = *ch as f32 + threshold;
                            let quant = match palette {
                                DitherPalette::Mono => {
                                    if val >= 128.0 {
                                        255.0
                                    } else {
                                        0.0
                                    }
                                }
                                DitherPalette::Gray2 => (val / 85.0).round() * 85.0,
                                DitherPalette::Color4 => (val / 64.0).round() * 64.0,
                            };
                            *ch = quant.clamp(0.0, 255.0) as u8;
                        }
                    }
                });
        }
        DitherMethod::FloydSteinberg | DitherMethod::Atkinson => {
            let is_atkinson = method == DitherMethod::Atkinson;
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    if pixels[i + 3] == 0 {
                        continue;
                    }
                    for c in 0..3 {
                        let old_val = pixels[i + c] as i32;
                        let new_val = if old_val >= 128 { 255i32 } else { 0i32 };
                        pixels[i + c] = new_val as u8;
                        let err = old_val - new_val;

                        if is_atkinson {
                            let delta = err >> 3;
                            for (dx, dy) in
                                [(1isize, 0isize), (2, 0), (-1, 1), (0, 1), (1, 1), (0, 2)]
                            {
                                let nx = x as isize + dx;
                                let ny = y as isize + dy;
                                if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                                    let ni = (ny as usize * w + nx as usize) * 4 + c;
                                    pixels[ni] = (pixels[ni] as i32 + delta).clamp(0, 255) as u8;
                                }
                            }
                        } else {
                            for (dx, dy, factor) in
                                [(1isize, 0isize, 7), (-1, 1, 3), (0, 1, 5), (1, 1, 1)]
                            {
                                let nx = x as isize + dx;
                                let ny = y as isize + dy;
                                if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                                    let ni = (ny as usize * w + nx as usize) * 4 + c;
                                    let updated = pixels[ni] as f32 + (err * factor) as f32 / 16.0;
                                    pixels[ni] = updated.clamp(0.0, 255.0) as u8;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Directional Motion Blur matching `applyMotionBlur` in `windows/src/engine.js`.
pub fn apply_motion_blur(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    angle_deg: f32,
    distance: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || distance <= 0.0 {
        return;
    }

    let rad = angle_deg.to_radians();
    let dx = rad.cos();
    let dy = -rad.sin();
    let steps = distance.round().max(1.0) as i32;
    let half = steps / 2;
    let src = pixels.to_vec();

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row_out)| {
            for x in 0..w {
                let (mut r, mut g, mut b, mut a, mut count) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for s in -half..=half {
                    let sx = (x as f32 + s as f32 * dx).round() as isize;
                    let sy = (y as f32 + s as f32 * dy).round() as isize;
                    if sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize {
                        let idx = (sy as usize * w + sx as usize) * 4;
                        r += src[idx] as u32;
                        g += src[idx + 1] as u32;
                        b += src[idx + 2] as u32;
                        a += src[idx + 3] as u32;
                        count += 1;
                    }
                }
                if count > 0 {
                    let out = x * 4;
                    row_out[out] = ((r as f32 / count as f32).round()) as u8;
                    row_out[out + 1] = ((g as f32 / count as f32).round()) as u8;
                    row_out[out + 2] = ((b as f32 / count as f32).round()) as u8;
                    row_out[out + 3] = ((a as f32 / count as f32).round()) as u8;
                }
            }
        });
}

/// Deterministic monochromatic Add Noise matching `applyAddNoise` in `windows/src/engine.js`.
pub fn apply_add_noise(pixels: &mut [u8], amount: f32, seed: u64) {
    let factor = (amount / 100.0) * 255.0;
    pixels
        .par_chunks_exact_mut(4)
        .enumerate()
        .for_each(|(idx, px)| {
            if px[3] == 0 {
                return;
            }
            // SplitMix64 hash per pixel for fast parallel deterministic noise
            let mut z = (idx as u64)
                .wrapping_add(seed)
                .wrapping_add(0x9e3779b97f4a7c15);
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^= z >> 31;
            let unit = (z as f64 / u64::MAX as f64) as f32 - 0.5;
            let noise = unit * factor;
            px[0] = (px[0] as f32 + noise).clamp(0.0, 255.0).round() as u8;
            px[1] = (px[1] as f32 + noise).clamp(0.0, 255.0).round() as u8;
            px[2] = (px[2] as f32 + noise).clamp(0.0, 255.0).round() as u8;
        });
}

/// Organic multi-scale Film Grain matching `applyFilmGrain` in `windows/src/engine.js`.
pub fn apply_film_grain(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    amount: f32,
    size: f32,
    roughness: f32,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }

    let size = size.max(0.1);
    let detail_size = (size * 0.35).max(0.5);
    let strength = (if amount > 100.0 { 1.0 } else { amount / 100.0 }) * 0.35 * 255.0;
    let rough = (roughness / 100.0).clamp(0.0, 1.0);

    #[inline(always)]
    fn lattice(ix: i32, iy: i32, s: u32) -> f32 {
        let mut h =
            ((ix as u32) ^ (iy as u32).wrapping_mul(0x85eb_ca6b)).wrapping_mul(0x9e37_79b9) ^ s;
        h ^= h >> 16;
        h = h.wrapping_mul(0x85eb_ca6b);
        h ^= h >> 13;
        ((h & 0xffff) as f32 / 65535.0) + (((h >> 16) & 0xffff) as f32 / 65535.0) - 1.0
    }

    #[inline(always)]
    fn grain_field(u: f32, v: f32, scale: f32, s: u32) -> f32 {
        let cell_x = (u / scale).floor() as i32;
        let cell_y = (v / scale).floor() as i32;
        let mut tx = u / scale - cell_x as f32;
        let mut ty = v / scale - cell_y as f32;
        tx = tx * tx * (3.0 - 2.0 * tx);
        ty = ty * ty * (3.0 - 2.0 * ty);
        let n00 = lattice(cell_x, cell_y, s);
        let n10 = lattice(cell_x + 1, cell_y, s);
        let n01 = lattice(cell_x, cell_y + 1, s);
        let n11 = lattice(cell_x + 1, cell_y + 1, s);
        let top = n00 + (n10 - n00) * tx;
        let bottom = n01 + (n11 - n01) * tx;
        (top + (bottom - top) * ty) * 1.6
    }

    const SEED: u32 = 0x4d5a_6b7c;
    const FINE_SEED: u32 = SEED ^ 0xa511_e9b3;

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let fy = y as f32 + 0.5;
            for x in 0..w {
                let i = x * 4;
                if row[i + 3] == 0 {
                    continue;
                }
                let fx = x as f32 + 0.5;
                let smooth = grain_field(fx, fy, size, SEED);
                let fine = grain_field(fx, fy, detail_size, FINE_SEED);
                let noise = (smooth + (fine - smooth) * rough) * strength;
                row[i] = (row[i] as f32 + noise).clamp(0.0, 255.0).round() as u8;
                row[i + 1] = (row[i + 1] as f32 + noise).clamp(0.0, 255.0).round() as u8;
                row[i + 2] = (row[i + 2] as f32 + noise).clamp(0.0, 255.0).round() as u8;
            }
        });
}

/// Exposure adjustment (stops, offset, gamma) matching `applyExposure` in `windows/src/engine.js`.
pub fn apply_exposure(pixels: &mut [u8], exposure: f32, offset: f32, gamma: f32) {
    let scale = 2.0f32.powf(exposure);
    let inv_gamma = 1.0 / gamma.max(0.01);
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let v = ((i as f32 / 255.0) * scale + (offset / 255.0)).clamp(0.0, 1.0);
        *slot = (v.powf(inv_gamma) * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        px[0] = lut[px[0] as usize];
        px[1] = lut[px[1] as usize];
        px[2] = lut[px[2] as usize];
    });
}

/// Gradient Map matching `applyGradientMap` in `windows/src/engine.js` and `AdjustPixels.c`.
pub fn apply_gradient_map(pixels: &mut [u8], gradient_lut: &[[u8; 3]; 256]) {
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        let level =
            ((2126u32 * px[0] as u32 + 7152u32 * px[1] as u32 + 722u32 * px[2] as u32 + 5000)
                / 10_000)
                .min(255) as usize;
        let rgb = gradient_lut[level];
        px[0] = rgb[0];
        px[1] = rgb[1];
        px[2] = rgb[2];
    });
}

#[cfg(test)]
mod wide_blur_tests {
    use super::*;

    // The plain blur, one weight for every pixel in reach, on one row
    fn exact(row: &[f32], sigma: f32) -> Vec<f32> {
        let reach = (sigma * 3.0).ceil() as isize;
        let weight = |k: isize| (-((k * k) as f32) / (2.0 * sigma * sigma)).exp();
        let sum: f32 = (-reach..=reach).map(weight).sum();
        (0..row.len() as isize)
            .map(|x| {
                (-reach..=reach)
                    .map(|k| row[(x + k).clamp(0, row.len() as isize - 1) as usize] * weight(k))
                    .sum::<f32>()
                    / sum
            })
            .collect()
    }

    #[test]
    fn wide_blur_matches_the_plain_one() {
        let (w, h) = (701usize, 40usize);
        // Fine stripes, but not at the ends: beyond them the plain blur repeats the last pixel,
        // the wide one the mean of the last few
        let row: Vec<f32> = (0..w)
            .map(|x| match x {
                200..=429 => 255.0,
                20..=680 => (x % 2) as f32 * 60.0,
                _ => 30.0,
            })
            .collect();
        let source: Vec<u8> = (0..h)
            .flat_map(|_| row.iter().flat_map(|&v| [v as u8, 0, v as u8, 255]))
            .collect();
        for radius in [96.0f32, 150.0, 400.0] {
            let mut px = source.clone();
            apply_gaussian_blur(&mut px, w as u32, h as u32, radius, true);
            let want = exact(&row, radius / 2.0);
            for x in 0..w {
                let got = px[(20 * w + x) * 4] as f32;
                assert!(
                    (got - want[x]).abs() <= 2.5,
                    "radius {radius}, x {x}: {got} against {}",
                    want[x]
                );
            }
            assert!(px.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        }
    }
}
