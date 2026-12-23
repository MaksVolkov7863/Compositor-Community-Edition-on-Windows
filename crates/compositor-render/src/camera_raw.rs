//! Camera Raw filter matching `applyCameraRaw` in `windows/src/engine.js`.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraRawSettings {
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
}

/// Applies Camera Raw adjustments in-place to an RGBA8 pixel buffer using Rayon.
pub fn apply_camera_raw(pixels: &mut [u8], settings: &CameraRawSettings) {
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

    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }

        // 1. White balance
        let mut r = (px[0] as f32 * r_gain).clamp(0.0, 255.0);
        let mut g = (px[1] as f32 * g_gain).clamp(0.0, 255.0);
        let mut b = (px[2] as f32 * b_gain).clamp(0.0, 255.0);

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

        px[0] = r.round() as u8;
        px[1] = g.round() as u8;
        px[2] = b.round() as u8;
    });
}
