//! Layer Effects validation and Rayon-accelerated rendering (Color Overlay, Outer/Inner Glow).
//! Matches `windows/src/engine/layer-effects.js`.

use crate::filters::apply_gaussian_blur;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorOverlayEffect {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub opacity: f32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GlowEffect {
    pub size: f32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub opacity: f32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl ColorOverlayEffect {
    pub fn is_valid(&self) -> bool {
        (0.0..=1.0).contains(&self.opacity)
            && (0.0..=1.0).contains(&self.red)
            && (0.0..=1.0).contains(&self.green)
            && (0.0..=1.0).contains(&self.blue)
    }
}

impl GlowEffect {
    pub fn is_valid_outer(&self) -> bool {
        self.size.is_finite()
            && self.size >= 0.0
            && (0.0..=1.0).contains(&self.opacity)
            && (0.0..=1.0).contains(&self.red)
            && (0.0..=1.0).contains(&self.green)
            && (0.0..=1.0).contains(&self.blue)
    }

    pub fn is_valid_inner(&self) -> bool {
        self.is_valid_outer() && self.size <= 500.0
    }
}

/// Applies Color Overlay in-place preserving pixel alpha.
pub fn apply_color_overlay(pixels: &mut [u8], effect: &ColorOverlayEffect) {
    if !effect.enabled || !effect.is_valid() || effect.opacity <= 0.0 {
        return;
    }
    let tr = effect.red * 255.0;
    let tg = effect.green * 255.0;
    let tb = effect.blue * 255.0;
    let op = effect.opacity;
    let inv = 1.0 - op;

    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] == 0 {
            return;
        }
        px[0] = (px[0] as f32 * inv + tr * op).round().clamp(0.0, 255.0) as u8;
        px[1] = (px[1] as f32 * inv + tg * op).round().clamp(0.0, 255.0) as u8;
        px[2] = (px[2] as f32 * inv + tb * op).round().clamp(0.0, 255.0) as u8;
    });
}

/// Renders an Outer Glow behind non-transparent pixels in-place.
pub fn apply_outer_glow(pixels: &mut [u8], width: u32, height: u32, effect: &GlowEffect) {
    if !effect.enabled || !effect.is_valid_outer() || effect.opacity <= 0.0 || effect.size <= 0.0 {
        return;
    }

    let gr = (effect.red * 255.0).round().clamp(0.0, 255.0) as u8;
    let gg = (effect.green * 255.0).round().clamp(0.0, 255.0) as u8;
    let gb = (effect.blue * 255.0).round().clamp(0.0, 255.0) as u8;

    let mut glow_buf = vec![0u8; pixels.len()];
    glow_buf
        .par_chunks_exact_mut(4)
        .zip(pixels.par_chunks_exact(4))
        .for_each(|(g, s)| {
            g[0] = gr;
            g[1] = gg;
            g[2] = gb;
            g[3] = s[3];
        });

    apply_gaussian_blur(&mut glow_buf, width, height, effect.size, false);

    // Composite original layer OVER blurred glow buffer
    let op = effect.opacity;
    pixels
        .par_chunks_exact_mut(4)
        .zip(glow_buf.par_chunks_exact(4))
        .for_each(|(dst, g)| {
            let ga = (g[3] as f32 / 255.0) * op;
            if ga <= 0.0 {
                return;
            }
            let sa = dst[3] as f32 / 255.0;
            let out_a = sa + ga * (1.0 - sa);
            if out_a > 0.0 {
                let sr = dst[0] as f32 / 255.0;
                let sg = dst[1] as f32 / 255.0;
                let sb = dst[2] as f32 / 255.0;
                let br = g[0] as f32 / 255.0;
                let bg = g[1] as f32 / 255.0;
                let bb = g[2] as f32 / 255.0;

                dst[0] = (((sr * sa + br * ga * (1.0 - sa)) / out_a).clamp(0.0, 1.0) * 255.0)
                    .round() as u8;
                dst[1] = (((sg * sa + bg * ga * (1.0 - sa)) / out_a).clamp(0.0, 1.0) * 255.0)
                    .round() as u8;
                dst[2] = (((sb * sa + bb * ga * (1.0 - sa)) / out_a).clamp(0.0, 1.0) * 255.0)
                    .round() as u8;
                dst[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        });
}

/// Renders an Inner Glow inside non-transparent edges in-place.
pub fn apply_inner_glow(pixels: &mut [u8], width: u32, height: u32, effect: &GlowEffect) {
    if !effect.enabled || !effect.is_valid_inner() || effect.opacity <= 0.0 || effect.size <= 0.0 {
        return;
    }

    let mut inv_alpha = vec![0u8; pixels.len()];
    inv_alpha
        .par_chunks_exact_mut(4)
        .zip(pixels.par_chunks_exact(4))
        .for_each(|(dst, src)| {
            dst[3] = 255 - src[3];
        });

    apply_gaussian_blur(&mut inv_alpha, width, height, effect.size, false);

    let gr = effect.red * 255.0;
    let gg = effect.green * 255.0;
    let gb = effect.blue * 255.0;
    let op = effect.opacity;

    pixels
        .par_chunks_exact_mut(4)
        .zip(inv_alpha.par_chunks_exact(4))
        .for_each(|(px, blur)| {
            if px[3] == 0 {
                return;
            }
            let factor = ((blur[3] as f32 / 255.0) * op).clamp(0.0, 1.0);
            if factor <= 0.0 {
                return;
            }
            let inv = 1.0 - factor;
            px[0] = (px[0] as f32 * inv + gr * factor).round().clamp(0.0, 255.0) as u8;
            px[1] = (px[1] as f32 * inv + gg * factor).round().clamp(0.0, 255.0) as u8;
            px[2] = (px[2] as f32 * inv + gb * factor).round().clamp(0.0, 255.0) as u8;
        });
}
