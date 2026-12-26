//! Compositor 2.x Lens Effects (Anamorphic Flare, Starburst, Mist, Prism with prismFringe,
//! Bokeh with Round/Hexagon/Oval/Cat's Eye shapes) and Volumetric Light (god rays).
//! All filters are Rayon-parallelized over RGBA8 buffers.

use crate::filters::apply_gaussian_blur;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[inline]
fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

#[inline]
fn luminance(r: u8, g: u8, b: u8) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

#[inline]
fn sample_bilinear_rgba(src: &[u8], width: usize, height: usize, x: f32, y: f32) -> [f32; 4] {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BokehShape {
    #[default]
    Round,
    Hexagon,
    Oval,
    #[serde(alias = "cats_eye", alias = "catseye")]
    CatsEye,
}

impl BokehShape {
    pub fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "hexagon" | "hex" => Self::Hexagon,
            "oval" | "anamorphic" => Self::Oval,
            "cats-eye" | "cats_eye" | "catseye" | "cat's eye" => Self::CatsEye,
            _ => Self::Round,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LensEffectsSettings {
    /// Anamorphic horizontal streak flare intensity (0.0..=2.0)
    #[serde(default)]
    pub anamorphic_flare: f32,
    #[serde(default = "default_streak_length")]
    pub flare_length: f32,
    #[serde(default)]
    pub flare_angle: f32,
    #[serde(default = "default_threshold")]
    pub threshold: f32,
    #[serde(default = "default_flare_tint")]
    pub flare_tint: [f32; 3],

    /// Starburst diffraction spikes intensity (0.0..=2.0)
    #[serde(default)]
    pub starburst: f32,
    #[serde(default = "default_star_points")]
    pub starburst_points: u32,
    #[serde(default = "default_star_length")]
    pub starburst_length: f32,
    #[serde(default)]
    pub starburst_angle: f32,

    /// Pro-Mist / halation diffusion intensity (0.0..=1.5)
    #[serde(default)]
    pub mist: f32,
    #[serde(default = "default_mist_radius")]
    pub mist_radius: f32,

    /// Prism dispersion intensity (0.0..=1.5) and `prismFringe` spectral spread (0.0..=1.0)
    #[serde(default)]
    pub prism: f32,
    #[serde(default = "default_prism_fringe")]
    pub prism_fringe: f32,
    #[serde(default)]
    pub prism_angle: f32,

    /// Bokeh blur radius (0.0..=24.0), shape, and highlight boost
    #[serde(default)]
    pub bokeh_radius: f32,
    #[serde(default)]
    pub bokeh_shape: BokehShape,
    #[serde(default = "default_bokeh_boost")]
    pub bokeh_boost: f32,
}

fn default_streak_length() -> f32 {
    48.0
}
fn default_threshold() -> f32 {
    0.72
}
fn default_flare_tint() -> [f32; 3] {
    [0.55, 0.78, 1.0]
}
fn default_star_points() -> u32 {
    6
}
fn default_star_length() -> f32 {
    28.0
}
fn default_mist_radius() -> f32 {
    12.0
}
fn default_prism_fringe() -> f32 {
    0.6
}
fn default_bokeh_boost() -> f32 {
    0.35
}

impl Default for LensEffectsSettings {
    fn default() -> Self {
        Self {
            anamorphic_flare: 0.0,
            flare_length: default_streak_length(),
            flare_angle: 0.0,
            threshold: default_threshold(),
            flare_tint: default_flare_tint(),
            starburst: 0.0,
            starburst_points: default_star_points(),
            starburst_length: default_star_length(),
            starburst_angle: 0.0,
            mist: 0.0,
            mist_radius: default_mist_radius(),
            prism: 0.0,
            prism_fringe: default_prism_fringe(),
            prism_angle: 0.0,
            bokeh_radius: 0.0,
            bokeh_shape: BokehShape::Round,
            bokeh_boost: default_bokeh_boost(),
        }
    }
}

/// Applies all enabled Compositor 2.x Lens Effects in optical order:
/// Bokeh -> Mist -> Prism -> Anamorphic Flare -> Starburst.
pub fn apply_lens_effects(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    settings: &LensEffectsSettings,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return;
    }

    if settings.bokeh_radius >= 0.5 {
        apply_bokeh(
            pixels,
            width,
            height,
            settings.bokeh_radius,
            settings.bokeh_shape,
            settings.threshold,
            settings.bokeh_boost,
        );
    }

    if settings.mist > 0.01 {
        apply_mist(
            pixels,
            width,
            height,
            settings.mist,
            settings.mist_radius,
            settings.threshold,
        );
    }

    if settings.prism > 0.01 {
        apply_prism(
            pixels,
            width,
            height,
            settings.prism,
            settings.prism_fringe,
            settings.prism_angle,
        );
    }

    if settings.anamorphic_flare > 0.01 {
        apply_anamorphic_flare(
            pixels,
            width,
            height,
            settings.anamorphic_flare,
            settings.flare_length,
            settings.flare_angle,
            settings.threshold,
            settings.flare_tint,
        );
    }

    if settings.starburst > 0.01 {
        apply_starburst(
            pixels,
            width,
            height,
            settings.starburst,
            settings.starburst_points,
            settings.starburst_length,
            settings.starburst_angle,
            settings.threshold,
        );
    }
}

/// Shaped Bokeh convolution supporting Round, Hexagon, Oval, and Cat's Eye apertures.
pub fn apply_bokeh(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    radius: f32,
    shape: BokehShape,
    threshold: f32,
    boost: f32,
) {
    let w = width as usize;
    let h = height as usize;
    let r = radius.clamp(0.5, 1024.0);
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return;
    }

    // Build sparse aperture tap offsets (dx, dy) inside the chosen bokeh shape
    let r_i = r.ceil() as isize;
    let step = if r_i > 24 {
        (r_i as usize).div_ceil(12)
    } else if r_i > 10 {
        2
    } else {
        1
    };
    let mut taps: Vec<(isize, isize)> = Vec::new();
    for dy in (-r_i..=r_i).step_by(step) {
        for dx in (-r_i..=r_i).step_by(step) {
            let nx = dx as f32 / r;
            let ny = dy as f32 / r;
            let inside = match shape {
                BokehShape::Round => nx * nx + ny * ny <= 1.0,
                BokehShape::Oval => (nx / 0.65).powi(2) + ny * ny <= 1.0,
                BokehShape::Hexagon => {
                    let ax = nx.abs();
                    let ay = ny.abs();
                    ay <= 0.866_025_4 && (ax * 0.866_025_4 + ay * 0.5) <= 0.866_025_4
                }
                BokehShape::CatsEye => {
                    // Intersection of two shifted circles creates an almond / cat's eye aperture
                    let c1 = (nx + 0.35).powi(2) + ny * ny <= 1.0;
                    let c2 = (nx - 0.35).powi(2) + ny * ny <= 1.0;
                    c1 && c2
                }
            };
            if inside {
                taps.push((dx, dy));
            }
        }
    }
    if taps.is_empty() {
        return;
    }

    let mut src = pixels.to_vec();
    if step > 2 {
        // Taps this far apart would miss what lies between them
        apply_gaussian_blur(&mut src, width, height, step as f32, false);
    }
    let thresh = threshold.clamp(0.0, 1.0);
    let hl_boost = boost.clamp(0.0, 2.0);

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let i = x * 4;
                if src[(y * w + x) * 4 + 3] == 0 {
                    continue;
                }
                let mut sr = 0.0f32;
                let mut sg = 0.0f32;
                let mut sb = 0.0f32;
                let mut sw = 0.0f32;

                for &(dx, dy) in &taps {
                    let sx = (x as isize + dx).clamp(0, (w - 1) as isize) as usize;
                    let sy = (y as isize + dy).clamp(0, (h - 1) as isize) as usize;
                    let si = (sy * w + sx) * 4;
                    let a = src[si + 3] as f32 / 255.0;
                    if a <= 0.0 {
                        continue;
                    }
                    let lum = luminance(src[si], src[si + 1], src[si + 2]);
                    let weight = a
                        * (1.0
                            + if lum > thresh {
                                (lum - thresh) * hl_boost * 6.0
                            } else {
                                0.0
                            });
                    sr += src[si] as f32 * weight;
                    sg += src[si + 1] as f32 * weight;
                    sb += src[si + 2] as f32 * weight;
                    sw += weight;
                }

                if sw > 0.0 {
                    row[i] = clamp_u8(sr / sw);
                    row[i + 1] = clamp_u8(sg / sw);
                    row[i + 2] = clamp_u8(sb / sw);
                }
            }
        });
}

/// Mist (halation / black pro-mist) diffusion: soft glow over bright highlights.
pub fn apply_mist(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    intensity: f32,
    radius: f32,
    threshold: f32,
) {
    let w = width as usize;
    let h = height as usize;
    let amt = intensity.clamp(0.0, 2.0);
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || amt < 1e-3 {
        return;
    }

    let thresh = threshold.clamp(0.0, 0.99);
    let mut glow = vec![0u8; pixels.len()];
    glow.par_chunks_exact_mut(4)
        .zip(pixels.par_chunks_exact(4))
        .for_each(|(g, s)| {
            if s[3] == 0 {
                return;
            }
            let lum = luminance(s[0], s[1], s[2]);
            if lum > thresh {
                let f = ((lum - thresh) / (1.0 - thresh)).clamp(0.0, 1.0);
                g[0] = clamp_u8(s[0] as f32 * f);
                g[1] = clamp_u8(s[1] as f32 * f);
                g[2] = clamp_u8(s[2] as f32 * f);
                g[3] = s[3];
            }
        });

    apply_gaussian_blur(&mut glow, width, height, radius.clamp(1.0, 8192.0), false);

    // Screen-blend the mist layer back onto the image
    pixels
        .par_chunks_exact_mut(4)
        .zip(glow.par_chunks_exact(4))
        .for_each(|(dst, g)| {
            if dst[3] == 0 {
                return;
            }
            for c in 0..3 {
                let d = dst[c] as f32 / 255.0;
                let s = (g[c] as f32 / 255.0 * amt).min(1.0);
                let out = 1.0 - (1.0 - d) * (1.0 - s);
                dst[c] = clamp_u8(out * 255.0);
            }
        });
}

/// Prism optical dispersion with `prismFringe` spectral fringing.
pub fn apply_prism(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    intensity: f32,
    prism_fringe: f32,
    angle_deg: f32,
) {
    let w = width as usize;
    let h = height as usize;
    let amt = intensity.clamp(0.0, 2.0);
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || amt < 1e-3 {
        return;
    }

    let src = pixels.to_vec();
    let rad = angle_deg.to_radians();
    let dx = rad.cos();
    let dy = rad.sin();
    let fringe = prism_fringe.clamp(0.0, 2.0);
    let max_shift = amt * 18.0 * (0.4 + fringe);
    let cx = (w as f32) * 0.5;
    let cy = (h as f32) * 0.5;
    let max_r = cx.hypot(cy).max(1.0);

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
                let edge_factor = ((fx - cx).hypot(fy - cy) / max_r).powf(1.2);
                let shift = max_shift * (0.25 + 0.75 * edge_factor);

                // 5-tap spectral dispersion (R, Y, G, C, B)
                let p_r = sample_bilinear_rgba(&src, w, h, fx + dx * shift, fy + dy * shift);
                let p_y =
                    sample_bilinear_rgba(&src, w, h, fx + dx * shift * 0.5, fy + dy * shift * 0.5);
                let p_g = sample_bilinear_rgba(&src, w, h, fx, fy);
                let p_c =
                    sample_bilinear_rgba(&src, w, h, fx - dx * shift * 0.5, fy - dy * shift * 0.5);
                let p_b = sample_bilinear_rgba(&src, w, h, fx - dx * shift, fy - dy * shift);

                let mix = (amt * 0.65).clamp(0.0, 1.0);
                let disp_r = p_r[0] * 0.65 + p_y[0] * 0.35;
                let disp_g = p_y[1] * 0.25 + p_g[1] * 0.5 + p_c[1] * 0.25;
                let disp_b = p_c[2] * 0.35 + p_b[2] * 0.65;

                row[i] = clamp_u8(p_g[0] + (disp_r - p_g[0]) * mix);
                row[i + 1] = clamp_u8(p_g[1] + (disp_g - p_g[1]) * mix);
                row[i + 2] = clamp_u8(p_g[2] + (disp_b - p_g[2]) * mix);
            }
        });
}

/// Anamorphic Flare: directional streak glow from bright highlights with optional blue/cyan tint.
#[allow(clippy::too_many_arguments)]
pub fn apply_anamorphic_flare(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    intensity: f32,
    streak_length: f32,
    angle_deg: f32,
    threshold: f32,
    tint: [f32; 3],
) {
    let w = width as usize;
    let h = height as usize;
    let amt = intensity.clamp(0.0, 2.5);
    let len = streak_length.round().clamp(4.0, 8192.0) as isize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || amt < 1e-3 {
        return;
    }

    let src = pixels.to_vec();
    let thresh = threshold.clamp(0.0, 0.99);
    let rad = angle_deg.to_radians();
    let dx = rad.cos();
    let dy = rad.sin();
    let step = (len / 24).max(1);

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
                let mut acc_r = 0.0f32;
                let mut acc_g = 0.0f32;
                let mut acc_b = 0.0f32;
                let mut w_sum = 0.0f32;

                let mut s = -len;
                while s <= len {
                    let sx = (fx + dx * s as f32).round() as isize;
                    let sy = (fy + dy * s as f32).round() as isize;
                    if sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize {
                        let si = (sy as usize * w + sx as usize) * 4;
                        let lum = luminance(src[si], src[si + 1], src[si + 2]);
                        let falloff = (1.0 - (s.abs() as f32 / (len as f32 + 1.0))).powi(2);
                        w_sum += falloff;
                        if lum > thresh {
                            let excess =
                                ((lum - thresh) / (1.0 - thresh)).clamp(0.0, 1.0) * falloff;
                            acc_r += src[si] as f32 * excess;
                            acc_g += src[si + 1] as f32 * excess;
                            acc_b += src[si + 2] as f32 * excess;
                        }
                    }
                    s += step;
                }

                if w_sum > 0.0 {
                    let norm = amt * 2.2 / w_sum;
                    row[i] = clamp_u8(src[(y * w + x) * 4] as f32 + acc_r * norm * tint[0]);
                    row[i + 1] = clamp_u8(src[(y * w + x) * 4 + 1] as f32 + acc_g * norm * tint[1]);
                    row[i + 2] = clamp_u8(src[(y * w + x) * 4 + 2] as f32 + acc_b * norm * tint[2]);
                }
            }
        });
}

/// Starburst: multi-ray diffraction spikes from bright highlights.
#[allow(clippy::too_many_arguments)]
pub fn apply_starburst(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    intensity: f32,
    points: u32,
    length: f32,
    angle_deg: f32,
    threshold: f32,
) {
    let w = width as usize;
    let h = height as usize;
    let amt = intensity.clamp(0.0, 2.5);
    let ray_pairs = (points / 2).clamp(2, 6);
    let len = length.round().clamp(4.0, 8192.0) as isize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || amt < 1e-3 {
        return;
    }

    let src = pixels.to_vec();
    let thresh = threshold.clamp(0.0, 0.99);
    let step = (len / 16).max(1);
    let dirs: Vec<(f32, f32)> = (0..ray_pairs)
        .map(|k| {
            let deg = angle_deg + (180.0 / ray_pairs as f32) * k as f32;
            let r = deg.to_radians();
            (r.cos(), r.sin())
        })
        .collect();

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
                let mut acc_r = 0.0f32;
                let mut acc_g = 0.0f32;
                let mut acc_b = 0.0f32;
                let mut w_sum = 0.0f32;

                for &(dx, dy) in &dirs {
                    let mut s = -len;
                    while s <= len {
                        let sx = (fx + dx * s as f32).round() as isize;
                        let sy = (fy + dy * s as f32).round() as isize;
                        if sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize {
                            let si = (sy as usize * w + sx as usize) * 4;
                            let lum = luminance(src[si], src[si + 1], src[si + 2]);
                            let falloff = (1.0 - (s.abs() as f32 / (len as f32 + 1.0))).powi(2);
                            w_sum += falloff;
                            if lum > thresh {
                                let excess =
                                    ((lum - thresh) / (1.0 - thresh)).clamp(0.0, 1.0) * falloff;
                                acc_r += src[si] as f32 * excess;
                                acc_g += src[si + 1] as f32 * excess;
                                acc_b += src[si + 2] as f32 * excess;
                            }
                        }
                        s += step;
                    }
                }

                if w_sum > 0.0 {
                    let norm = amt * 2.5 / w_sum;
                    row[i] = clamp_u8(src[(y * w + x) * 4] as f32 + acc_r * norm);
                    row[i + 1] = clamp_u8(src[(y * w + x) * 4 + 1] as f32 + acc_g * norm);
                    row[i + 2] = clamp_u8(src[(y * w + x) * 4 + 2] as f32 + acc_b * norm);
                }
            }
        });
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumetricLightSettings {
    /// Normalized light source X (0.0..=1.0)
    #[serde(default = "default_half")]
    pub light_x: f32,
    /// Normalized light source Y (0.0..=1.0)
    #[serde(default = "default_light_y")]
    pub light_y: f32,
    /// Ray march step density (0.1..=1.5)
    #[serde(default = "default_density")]
    pub density: f32,
    /// Per-step illumination decay (0.8..=0.995)
    #[serde(default = "default_decay")]
    pub decay: f32,
    /// Overall intensity / exposure (0.0..=2.5)
    #[serde(default = "default_exposure")]
    pub exposure: f32,
    /// Luminance threshold for light shafts (0.0..=0.95)
    #[serde(default = "default_vol_threshold")]
    pub threshold: f32,
    /// Number of radial ray-march samples (8..=96)
    #[serde(default = "default_samples")]
    pub samples: u32,
    /// Warm/cool RGB tint multiplier
    #[serde(default = "default_vol_tint")]
    pub tint: [f32; 3],
    /// Optional depth-based fog attenuation (0.0 = off, 1.0 = full foreground occlusion).
    #[serde(default)]
    pub depth_fog: f32,
}

fn default_half() -> f32 {
    0.5
}
fn default_light_y() -> f32 {
    0.2
}
fn default_density() -> f32 {
    0.85
}
fn default_decay() -> f32 {
    0.95
}
fn default_exposure() -> f32 {
    0.75
}
fn default_vol_threshold() -> f32 {
    0.55
}
fn default_samples() -> u32 {
    40
}
fn default_vol_tint() -> [f32; 3] {
    [1.0, 0.94, 0.82]
}

impl Default for VolumetricLightSettings {
    fn default() -> Self {
        Self {
            light_x: default_half(),
            light_y: default_light_y(),
            density: default_density(),
            decay: default_decay(),
            exposure: default_exposure(),
            threshold: default_vol_threshold(),
            samples: default_samples(),
            tint: default_vol_tint(),
            depth_fog: 0.0,
        }
    }
}

/// Volumetric Light (crepuscular / god rays) via radial ray marching toward `(light_x, light_y)`.
pub fn apply_volumetric_light(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    settings: &VolumetricLightSettings,
) {
    apply_volumetric_light_with_depth(pixels, width, height, settings, None);
}

/// Volumetric Light with optional 8-bit `depth_map` (`0 = far`, `255 = near foreground`),
/// modulating ray occlusion and atmospheric depth fog (matching upstream `DepthModel` integration).
pub fn apply_volumetric_light_with_depth(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    settings: &VolumetricLightSettings,
    depth_map: Option<&[u8]>,
) {
    let w = width as usize;
    let h = height as usize;
    let exp = settings.exposure.clamp(0.0, 3.0);
    if w == 0 || h == 0 || pixels.len() < w * h * 4 || exp < 1e-3 {
        return;
    }

    let valid_depth = depth_map.filter(|d| d.len() >= w * h);
    let depth_fog = settings.depth_fog.clamp(0.0, 1.0);

    let src = pixels.to_vec();
    let lx = settings.light_x * (w - 1) as f32;
    let ly = settings.light_y * (h - 1) as f32;
    let samples = settings.samples.clamp(8, 96);
    let density = settings.density.clamp(0.1, 1.5);
    let decay = settings.decay.clamp(0.8, 0.995);
    let thresh = settings.threshold.clamp(0.0, 0.98);
    let tint = settings.tint;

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
                let mut sx = x as f32;
                let mut sy = fy;
                let step_x = (sx - lx) * density / samples as f32;
                let step_y = (sy - ly) * density / samples as f32;

                let mut illum_decay = 1.0f32;
                let mut acc_r = 0.0f32;
                let mut acc_g = 0.0f32;
                let mut acc_b = 0.0f32;
                let px_depth = valid_depth
                    .map(|d| f32::from(d[y * w + x]) / 255.0)
                    .unwrap_or(0.0);

                for _ in 0..samples {
                    sx -= step_x;
                    sy -= step_y;
                    let sample = sample_bilinear_rgba(&src, w, h, sx, sy);
                    let lum =
                        (0.2126 * sample[0] + 0.7152 * sample[1] + 0.0722 * sample[2]) / 255.0;
                    if lum > thresh {
                        let mut excess =
                            ((lum - thresh) / (1.0 - thresh)).clamp(0.0, 1.0) * illum_decay;
                        if let Some(dmap) = valid_depth {
                            if depth_fog > 0.0 {
                                let ix = (sx.round() as isize).clamp(0, w as isize - 1) as usize;
                                let iy = (sy.round() as isize).clamp(0, h as isize - 1) as usize;
                                let sd = f32::from(dmap[iy * w + ix]) / 255.0;
                                excess *= (1.0 - depth_fog * sd * 0.75).clamp(0.1, 1.0);
                            }
                        }
                        acc_r += sample[0] * excess;
                        acc_g += sample[1] * excess;
                        acc_b += sample[2] * excess;
                    }
                    illum_decay *= decay;
                }

                let fog_scale = if valid_depth.is_some() && depth_fog > 0.0 {
                    1.0 - depth_fog * px_depth * 0.55
                } else {
                    1.0
                };
                let scale = (exp / (samples as f32 * 0.35)) * fog_scale;
                let base_i = (y * w + x) * 4;
                row[i] = clamp_u8(src[base_i] as f32 + acc_r * scale * tint[0]);
                row[i + 1] = clamp_u8(src[base_i + 1] as f32 + acc_g * scale * tint[1]);
                row[i + 2] = clamp_u8(src[base_i + 2] as f32 + acc_b * scale * tint[2]);
            }
        });
}
