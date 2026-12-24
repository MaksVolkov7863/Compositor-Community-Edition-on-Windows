//! Full 4-tab Camera Raw filter (Basic, Color Mixer HSL + Grading, Detail & Optics,
//! Geometry & Calibration) plus a 33³ 3D color LUT builder for fast CPU/WGSL evaluation.
//! Maintains exact backwards compatibility with Basic 13-slider `apply_camera_raw`.

use crate::filters::{apply_film_grain, apply_sharpen, apply_vignette};
use crate::filters_v2::{apply_lens_correction, apply_reduce_noise, apply_rgb_split};
use crate::warp::DistortWarp;
use compositor_core::{hsl_to_rgb, rgb_to_hsl, Point};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub const CAMERA_RAW_LUT_DIM: usize = 33;

/// Eight hue-band centers (degrees) matching Adobe/macOS Camera Raw Color Mixer:
/// Red, Orange, Yellow, Green, Aqua, Blue, Purple, Magenta.
const HSL_BAND_CENTERS: [f32; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 280.0, 325.0];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraRawSettings {
    // --- Basic (13 canonical fields, 100% backwards-compatible) ---
    #[serde(default)]
    pub temperature: f32,
    #[serde(default)]
    pub tint: f32,
    #[serde(default)]
    pub exposure: f32,
    #[serde(default)]
    pub contrast: f32,
    #[serde(default)]
    pub highlights: f32,
    #[serde(default)]
    pub shadows: f32,
    #[serde(default)]
    pub whites: f32,
    #[serde(default)]
    pub blacks: f32,
    #[serde(default)]
    pub vibrance: f32,
    #[serde(default)]
    pub saturation: f32,
    #[serde(default)]
    pub texture: f32,
    #[serde(default)]
    pub clarity: f32,
    #[serde(default)]
    pub dehaze: f32,

    // --- Color Mixer (8-band HSL: R, O, Y, G, A, B, P, M) ---
    #[serde(default)]
    pub hsl_hue: [f32; 8],
    #[serde(default)]
    pub hsl_saturation: [f32; 8],
    #[serde(default)]
    pub hsl_luminance: [f32; 8],

    // --- Color Grading (Shadows / Midtones / Highlights) ---
    #[serde(default)]
    pub grade_shadows_hue: f32,
    #[serde(default)]
    pub grade_shadows_sat: f32,
    #[serde(default)]
    pub grade_midtones_hue: f32,
    #[serde(default)]
    pub grade_midtones_sat: f32,
    #[serde(default)]
    pub grade_highlights_hue: f32,
    #[serde(default)]
    pub grade_highlights_sat: f32,

    // --- Detail & Optics ---
    #[serde(default)]
    pub sharpening_amount: f32,
    #[serde(default)]
    pub luminance_nr: f32,
    #[serde(default)]
    pub color_nr: f32,
    #[serde(default)]
    pub vignette_amount: f32,
    #[serde(default = "default_midpoint")]
    pub vignette_midpoint: f32,
    #[serde(default)]
    pub grain_amount: f32,
    #[serde(default = "default_grain_size")]
    pub grain_size: f32,
    #[serde(default)]
    pub chromatic_aberration_rb: f32,
    #[serde(default)]
    pub lens_distortion: f32,

    // --- Geometry (Upright) & Camera Calibration ---
    #[serde(default)]
    pub upright_vertical: f32,
    #[serde(default)]
    pub upright_horizontal: f32,
    #[serde(default)]
    pub upright_rotate: f32,
    #[serde(default)]
    pub upright_aspect: f32,
    #[serde(default = "default_scale")]
    pub upright_scale: f32,
    #[serde(default)]
    pub shadows_tint: f32,
    #[serde(default)]
    pub red_primary_hue: f32,
    #[serde(default)]
    pub red_primary_sat: f32,
    #[serde(default)]
    pub green_primary_hue: f32,
    #[serde(default)]
    pub green_primary_sat: f32,
    #[serde(default)]
    pub blue_primary_hue: f32,
    #[serde(default)]
    pub blue_primary_sat: f32,
}

fn default_midpoint() -> f32 {
    50.0
}
fn default_grain_size() -> f32 {
    1.5
}
fn default_scale() -> f32 {
    100.0
}

impl Default for CameraRawSettings {
    fn default() -> Self {
        Self {
            temperature: 0.0,
            tint: 0.0,
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            texture: 0.0,
            clarity: 0.0,
            dehaze: 0.0,
            hsl_hue: [0.0; 8],
            hsl_saturation: [0.0; 8],
            hsl_luminance: [0.0; 8],
            grade_shadows_hue: 0.0,
            grade_shadows_sat: 0.0,
            grade_midtones_hue: 0.0,
            grade_midtones_sat: 0.0,
            grade_highlights_hue: 0.0,
            grade_highlights_sat: 0.0,
            sharpening_amount: 0.0,
            luminance_nr: 0.0,
            color_nr: 0.0,
            vignette_amount: 0.0,
            vignette_midpoint: default_midpoint(),
            grain_amount: 0.0,
            grain_size: default_grain_size(),
            chromatic_aberration_rb: 0.0,
            lens_distortion: 0.0,
            upright_vertical: 0.0,
            upright_horizontal: 0.0,
            upright_rotate: 0.0,
            upright_aspect: 0.0,
            upright_scale: default_scale(),
            shadows_tint: 0.0,
            red_primary_hue: 0.0,
            red_primary_sat: 0.0,
            green_primary_hue: 0.0,
            green_primary_sat: 0.0,
            blue_primary_hue: 0.0,
            blue_primary_sat: 0.0,
        }
    }
}

impl CameraRawSettings {
    pub fn has_color_mixer(&self) -> bool {
        self.hsl_hue.iter().any(|v| v.abs() > 1e-4)
            || self.hsl_saturation.iter().any(|v| v.abs() > 1e-4)
            || self.hsl_luminance.iter().any(|v| v.abs() > 1e-4)
    }

    pub fn has_color_grading(&self) -> bool {
        self.grade_shadows_sat.abs() > 1e-4
            || self.grade_midtones_sat.abs() > 1e-4
            || self.grade_highlights_sat.abs() > 1e-4
    }

    pub fn has_calibration(&self) -> bool {
        self.shadows_tint.abs() > 1e-4
            || self.red_primary_hue.abs() > 1e-4
            || self.red_primary_sat.abs() > 1e-4
            || self.green_primary_hue.abs() > 1e-4
            || self.green_primary_sat.abs() > 1e-4
            || self.blue_primary_hue.abs() > 1e-4
            || self.blue_primary_sat.abs() > 1e-4
    }

    pub fn has_geometry(&self) -> bool {
        self.upright_vertical.abs() > 1e-3
            || self.upright_horizontal.abs() > 1e-3
            || self.upright_rotate.abs() > 1e-3
            || self.upright_aspect.abs() > 1e-3
            || (self.upright_scale - 100.0).abs() > 1e-3
    }
}

#[inline]
fn hue_distance_deg(a: f32, b: f32) -> f32 {
    let mut d = (a - b).abs() % 360.0;
    if d > 180.0 {
        d = 360.0 - d;
    }
    d
}

/// Evaluates all per-pixel color/tone stages of Camera Raw on a single RGB `[0..255]` triple.
#[inline]
pub fn evaluate_camera_raw_pixel(rgb: [f32; 3], settings: &CameraRawSettings) -> [f32; 3] {
    let temperature = settings.temperature.clamp(-100.0, 100.0);
    let tint = settings.tint.clamp(-100.0, 100.0);
    let exposure = settings.exposure.clamp(-5.0, 5.0);
    let contrast = settings.contrast.clamp(-100.0, 100.0);
    let highlights = settings.highlights.clamp(-100.0, 100.0);
    let shadows = settings.shadows.clamp(-100.0, 100.0);
    let whites = settings.whites.clamp(-100.0, 100.0);
    let blacks = settings.blacks.clamp(-100.0, 100.0);
    let vibrance = settings.vibrance.clamp(-100.0, 100.0);
    let saturation = settings.saturation.clamp(-100.0, 100.0);
    let clarity = settings.clarity.clamp(-100.0, 100.0);
    let dehaze = settings.dehaze.clamp(-100.0, 100.0);

    let temp_gain = (temperature / 100.0) * 0.35;
    let tint_gain = tint / 100.0;
    let r_gain = 1.0 + temp_gain + tint_gain * 0.15;
    let g_gain = 1.0 - tint_gain * 0.30;
    let b_gain = 1.0 - temp_gain + tint_gain * 0.15;

    let exp_mult = 2.0f32.powf(exposure);
    let contrast_factor = (100.0 + contrast) / 100.0;

    // 1. White balance
    let mut r = (rgb[0] * r_gain).clamp(0.0, 255.0);
    let mut g = (rgb[1] * g_gain).clamp(0.0, 255.0);
    let mut b = (rgb[2] * b_gain).clamp(0.0, 255.0);

    // 2. Exposure
    r = (r * exp_mult).clamp(0.0, 255.0);
    g = (g * exp_mult).clamp(0.0, 255.0);
    b = (b * exp_mult).clamp(0.0, 255.0);

    // 3. Tone controls (highlights, shadows, whites, blacks)
    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    let norm_lum = lum / 255.0;

    if shadows != 0.0 && norm_lum < 0.5 {
        let shadow_weight = 1.0 - norm_lum * 2.0;
        let shift = (shadows / 100.0) * 35.0 * shadow_weight;
        r = (r + shift).clamp(0.0, 255.0);
        g = (g + shift).clamp(0.0, 255.0);
        b = (b + shift).clamp(0.0, 255.0);
    }

    if highlights != 0.0 && norm_lum > 0.5 {
        let highlight_weight = (norm_lum - 0.5) * 2.0;
        let shift = (highlights / 100.0) * 35.0 * highlight_weight;
        r = (r + shift).clamp(0.0, 255.0);
        g = (g + shift).clamp(0.0, 255.0);
        b = (b + shift).clamp(0.0, 255.0);
    }

    if whites != 0.0 {
        let shift = (whites / 100.0) * 20.0 * norm_lum;
        r = (r + shift).clamp(0.0, 255.0);
        g = (g + shift).clamp(0.0, 255.0);
        b = (b + shift).clamp(0.0, 255.0);
    }

    if blacks != 0.0 {
        let shift = (blacks / 100.0) * 20.0 * (1.0 - norm_lum);
        r = (r + shift).clamp(0.0, 255.0);
        g = (g + shift).clamp(0.0, 255.0);
        b = (b + shift).clamp(0.0, 255.0);
    }

    // 4. Contrast
    if contrast != 0.0 {
        r = ((r - 128.0) * contrast_factor + 128.0).clamp(0.0, 255.0);
        g = ((g - 128.0) * contrast_factor + 128.0).clamp(0.0, 255.0);
        b = ((b - 128.0) * contrast_factor + 128.0).clamp(0.0, 255.0);
    }

    // 5. Vibrance & Saturation
    if vibrance != 0.0 || saturation != 0.0 {
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let current_sat = if max_c == 0.0 {
            0.0
        } else {
            (max_c - min_c) / max_c
        };
        let vib_weight = 1.0 - current_sat;
        let total_sat_shift = (saturation / 100.0) + (vibrance / 100.0) * vib_weight;
        let avg = 0.299 * r + 0.587 * g + 0.114 * b;
        let mult = 1.0 + total_sat_shift;
        r = (avg + (r - avg) * mult).clamp(0.0, 255.0);
        g = (avg + (g - avg) * mult).clamp(0.0, 255.0);
        b = (avg + (b - avg) * mult).clamp(0.0, 255.0);
    }

    // 6. Clarity & Dehaze
    if clarity != 0.0 || dehaze != 0.0 {
        let punch = ((clarity * 0.4 + dehaze * 0.6) / 100.0) * 25.0;
        let dist_from_mid = 1.0 - (norm_lum - 0.5).abs() * 2.0;
        let shift = punch * dist_from_mid;
        r = (r + shift * if r > 128.0 { 1.0 } else { -1.0 }).clamp(0.0, 255.0);
        g = (g + shift * if g > 128.0 { 1.0 } else { -1.0 }).clamp(0.0, 255.0);
        b = (b + shift * if b > 128.0 { 1.0 } else { -1.0 }).clamp(0.0, 255.0);
    }

    // 7. Camera Calibration (RGB primary hue/sat matrix + shadows tint)
    if settings.has_calibration() {
        let st = (settings.shadows_tint.clamp(-100.0, 100.0) / 100.0) * (1.0 - norm_lum) * 18.0;
        g = (g - st).clamp(0.0, 255.0);
        r = (r + st * 0.5).clamp(0.0, 255.0);
        b = (b + st * 0.5).clamp(0.0, 255.0);

        let rh = settings.red_primary_hue.clamp(-100.0, 100.0) / 100.0 * 0.25;
        let gh = settings.green_primary_hue.clamp(-100.0, 100.0) / 100.0 * 0.25;
        let bh = settings.blue_primary_hue.clamp(-100.0, 100.0) / 100.0 * 0.25;

        let rs = 1.0 + settings.red_primary_sat.clamp(-100.0, 100.0) / 100.0 * 0.35;
        let gs = 1.0 + settings.green_primary_sat.clamp(-100.0, 100.0) / 100.0 * 0.35;
        let bs = 1.0 + settings.blue_primary_sat.clamp(-100.0, 100.0) / 100.0 * 0.35;

        let nr =
            (r * rs - r * rh.abs() * 0.2 + g * (-gh).max(0.0) + b * bh.max(0.0)).clamp(0.0, 255.0);
        let ng = (g * gs + r * rh.max(0.0) + b * (-bh).max(0.0)).clamp(0.0, 255.0);
        let nb = (b * bs + r * (-rh).max(0.0) + g * gh.max(0.0)).clamp(0.0, 255.0);
        r = nr;
        g = ng;
        b = nb;
    }

    // 8. 8-Band HSL Color Mixer
    if settings.has_color_mixer() {
        let (h, s, l) = rgb_to_hsl(r.round() as u8, g.round() as u8, b.round() as u8);
        if s > 0.01 {
            let mut dh = 0.0f32;
            let mut ds = 0.0f32;
            let mut dl = 0.0f32;
            let mut w_sum = 0.0f32;
            for (band, &center) in HSL_BAND_CENTERS.iter().enumerate() {
                let d = hue_distance_deg(h, center);
                if d < 45.0 {
                    let t = 1.0 - d / 45.0;
                    let w = t * t * (3.0 - 2.0 * t); // smoothstep falloff
                    dh += settings.hsl_hue[band].clamp(-100.0, 100.0) * 0.30 * w;
                    ds += (settings.hsl_saturation[band].clamp(-100.0, 100.0) / 100.0) * w;
                    dl += (settings.hsl_luminance[band].clamp(-100.0, 100.0) / 100.0) * 0.35 * w;
                    w_sum += w;
                }
            }
            if w_sum > 1e-4 {
                let (nr, ng, nb) = hsl_to_rgb(
                    (h + dh.clamp(-45.0, 45.0)).rem_euclid(360.0),
                    (s + ds.clamp(-1.0, 1.0) * s).clamp(0.0, 1.0),
                    (l + dl.clamp(-0.5, 0.5)).clamp(0.0, 1.0),
                );
                r = f32::from(nr);
                g = f32::from(ng);
                b = f32::from(nb);
            }
        }
    }

    // 9. 3-Way Color Grading (Shadows / Midtones / Highlights)
    if settings.has_color_grading() {
        let l_cur = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
        let w_sh = (1.0 - l_cur * 2.0).clamp(0.0, 1.0);
        let w_hi = (l_cur * 2.0 - 1.0).clamp(0.0, 1.0);
        let w_mid = (1.0 - (l_cur - 0.5).abs() * 2.0).clamp(0.0, 1.0);
        let apply_tint = |hue: f32, sat: f32, weight: f32, acc: &mut [f32; 3]| {
            if sat.abs() < 1e-4 || weight <= 0.0 {
                return;
            }
            let (tr, tg, tb) = hsl_to_rgb(hue.rem_euclid(360.0), 1.0, 0.5);
            let strength = (sat.clamp(0.0, 100.0) / 100.0) * 0.25 * weight;
            acc[0] += (f32::from(tr) - 128.0) * strength;
            acc[1] += (f32::from(tg) - 128.0) * strength;
            acc[2] += (f32::from(tb) - 128.0) * strength;
        };
        let mut delta = [0.0f32; 3];
        apply_tint(
            settings.grade_shadows_hue,
            settings.grade_shadows_sat,
            w_sh,
            &mut delta,
        );
        apply_tint(
            settings.grade_midtones_hue,
            settings.grade_midtones_sat,
            w_mid,
            &mut delta,
        );
        apply_tint(
            settings.grade_highlights_hue,
            settings.grade_highlights_sat,
            w_hi,
            &mut delta,
        );
        r = (r + delta[0]).clamp(0.0, 255.0);
        g = (g + delta[1]).clamp(0.0, 255.0);
        b = (b + delta[2]).clamp(0.0, 255.0);
    }

    [r, g, b]
}

/// Builds a 33×33×33 normalized `[0..1]` RGB 3D lookup table capturing all per-pixel
/// Camera Raw color/tone/HSL/grading/calibration transforms (shared by fast CPU & WGSL GPU).
pub fn build_camera_raw_lut(settings: &CameraRawSettings) -> Vec<[f32; 3]> {
    let n = CAMERA_RAW_LUT_DIM;
    let denom = (n - 1) as f32;
    let mut lut = vec![[0.0f32; 3]; n * n * n];
    for bi in 0..n {
        let bf = (bi as f32 / denom) * 255.0;
        for gi in 0..n {
            let gf = (gi as f32 / denom) * 255.0;
            for ri in 0..n {
                let rf = (ri as f32 / denom) * 255.0;
                let out = evaluate_camera_raw_pixel([rf, gf, bf], settings);
                lut[(bi * n + gi) * n + ri] = [out[0] / 255.0, out[1] / 255.0, out[2] / 255.0];
            }
        }
    }
    lut
}

/// Applies a precomputed 33³ RGB LUT in-place using trilinear interpolation.
pub fn apply_camera_raw_lut(pixels: &mut [u8], lut: &[[f32; 3]]) {
    let n = CAMERA_RAW_LUT_DIM;
    if lut.len() < n * n * n {
        return;
    }
    let scale = (n - 1) as f32 / 255.0;
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        let rx = f32::from(px[0]) * scale;
        let gy = f32::from(px[1]) * scale;
        let bz = f32::from(px[2]) * scale;

        let r0 = (rx.floor() as usize).min(n - 1);
        let g0 = (gy.floor() as usize).min(n - 1);
        let b0 = (bz.floor() as usize).min(n - 1);
        let r1 = (r0 + 1).min(n - 1);
        let g1 = (g0 + 1).min(n - 1);
        let b1 = (b0 + 1).min(n - 1);
        let fr = rx - r0 as f32;
        let fg = gy - g0 as f32;
        let fb = bz - b0 as f32;

        let idx = |ri: usize, gi: usize, bi: usize| lut[(bi * n + gi) * n + ri];
        let c000 = idx(r0, g0, b0);
        let c100 = idx(r1, g0, b0);
        let c010 = idx(r0, g1, b0);
        let c110 = idx(r1, g1, b0);
        let c001 = idx(r0, g0, b1);
        let c101 = idx(r1, g0, b1);
        let c011 = idx(r0, g1, b1);
        let c111 = idx(r1, g1, b1);

        for c in 0..3 {
            let c00 = c000[c] * (1.0 - fr) + c100[c] * fr;
            let c10 = c010[c] * (1.0 - fr) + c110[c] * fr;
            let c01 = c001[c] * (1.0 - fr) + c101[c] * fr;
            let c11 = c011[c] * (1.0 - fr) + c111[c] * fr;
            let c0 = c00 * (1.0 - fg) + c10 * fg;
            let c1 = c01 * (1.0 - fg) + c11 * fg;
            let val = c0 * (1.0 - fb) + c1 * fb;
            px[c] = (val.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    });
}

/// Applies per-pixel Camera Raw adjustments (Basic + Color Mixer + Grading + Calibration) in-place.
pub fn apply_camera_raw(pixels: &mut [u8], settings: &CameraRawSettings) {
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        let out = evaluate_camera_raw_pixel(
            [f32::from(px[0]), f32::from(px[1]), f32::from(px[2])],
            settings,
        );
        px[0] = out[0].round() as u8;
        px[1] = out[1].round() as u8;
        px[2] = out[2].round() as u8;
    });
}

/// Applies the complete 4-tab Camera Raw pipeline (Geometry/Upright + Optics + Per-Pixel Color/Tone + Detail + Grain/Vignette).
pub fn apply_camera_raw_full(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    settings: &CameraRawSettings,
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        apply_camera_raw(pixels, settings);
        return;
    }

    // 1. Geometry (Upright vertical/horizontal keystone, rotate, aspect, scale)
    if settings.has_geometry() {
        let wf = width as f64;
        let hf = height as f64;
        let v_tilt = (settings.upright_vertical.clamp(-100.0, 100.0) as f64 / 100.0) * 0.18;
        let h_tilt = (settings.upright_horizontal.clamp(-100.0, 100.0) as f64 / 100.0) * 0.18;
        let rot = (settings.upright_rotate.clamp(-45.0, 45.0) as f64).to_radians();
        let aspect = 1.0 + (settings.upright_aspect.clamp(-100.0, 100.0) as f64 / 100.0) * 0.35;
        let scale = (settings.upright_scale.clamp(50.0, 200.0) as f64 / 100.0).max(0.1);
        let (sin, cos) = rot.sin_cos();

        let base_pts = [
            (-0.5 + v_tilt, -0.5 + h_tilt),
            (0.5 - v_tilt, -0.5 - h_tilt),
            (0.5 + v_tilt, 0.5 + h_tilt),
            (-0.5 - v_tilt, 0.5 - h_tilt),
        ];
        let mut corners = [Point::new(0.0, 0.0); 4];
        for (i, (nx, ny)) in base_pts.iter().enumerate() {
            let sx = (*nx * aspect) / scale;
            let sy = *ny / scale;
            let rx = sx * cos - sy * sin;
            let ry = sx * sin + sy * cos;
            corners[i] = Point::new((rx + 0.5) * wf, (ry + 0.5) * hf);
        }
        if DistortWarp::is_convex(corners) {
            let warped =
                DistortWarp::perspective_crop_rgba(pixels, width, height, corners, width, height);
            pixels[..w * h * 4].copy_from_slice(&warped);
        }
    }

    // 2. Optics: Lens Distortion & Chromatic Aberration
    if settings.lens_distortion.abs() > 1e-3 {
        apply_lens_correction(
            pixels,
            width,
            height,
            settings.lens_distortion.clamp(-100.0, 100.0) / 100.0,
            0.0,
            0.0,
        );
    }
    if settings.chromatic_aberration_rb.abs() > 1e-3 {
        apply_rgb_split(
            pixels,
            width,
            height,
            settings.chromatic_aberration_rb.clamp(-100.0, 100.0) * 0.12,
            0.0,
            true,
            0.5,
            0.5,
            1.0,
        );
    }

    // 3. Per-pixel tone, white balance, HSL Color Mixer, Color Grading, Calibration
    apply_camera_raw(pixels, settings);

    // 4. Detail: Noise Reduction & Sharpening
    if settings.luminance_nr > 0.5 || settings.color_nr > 0.5 {
        let strength = settings.luminance_nr.clamp(0.0, 100.0) / 100.0;
        let color = settings.color_nr.clamp(0.0, 100.0) / 100.0;
        apply_reduce_noise(pixels, width, height, strength, 1.0 - strength * 0.5, color);
    }
    if settings.sharpening_amount > 0.5 {
        apply_sharpen(
            pixels,
            width,
            height,
            settings.sharpening_amount.clamp(0.0, 150.0) / 50.0,
        );
    }

    // 5. Effects: Vignette & Grain
    if settings.vignette_amount.abs() > 0.5 {
        let radius = (settings.vignette_midpoint.clamp(0.0, 100.0) / 100.0).max(0.15);
        apply_vignette(
            pixels,
            width,
            height,
            -settings.vignette_amount.clamp(-100.0, 100.0) / 100.0,
            radius,
            0.5,
        );
    }
    if settings.grain_amount > 0.5 {
        apply_film_grain(
            pixels,
            width,
            height,
            settings.grain_amount.clamp(0.0, 100.0),
            settings.grain_size.clamp(0.5, 5.0),
            50.0,
        );
    }
}
