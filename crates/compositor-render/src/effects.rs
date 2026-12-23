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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokeEffect {
    pub size: f32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub opacity: f32,
    #[serde(default)]
    pub inside: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl StrokeEffect {
    pub fn is_valid(&self) -> bool {
        self.size.is_finite()
            && (0.0..=500.0).contains(&self.size)
            && (0.0..=1.0).contains(&self.opacity)
            && (0.0..=1.0).contains(&self.red)
            && (0.0..=1.0).contains(&self.green)
            && (0.0..=1.0).contains(&self.blue)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShadowEffect {
    pub angle: f32,
    pub distance: f32,
    pub blur: f32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub opacity: f32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl ShadowEffect {
    pub fn is_valid(&self) -> bool {
        self.angle.is_finite()
            && self.distance.is_finite()
            && self.distance >= 0.0
            && self.blur.is_finite()
            && self.blur >= 0.0
            && (0.0..=1.0).contains(&self.opacity)
            && (0.0..=1.0).contains(&self.red)
            && (0.0..=1.0).contains(&self.green)
            && (0.0..=1.0).contains(&self.blue)
    }
}

/// Renders an outside or inside Stroke around non-transparent pixels in-place.
pub fn apply_stroke(pixels: &mut [u8], width: u32, height: u32, effect: &StrokeEffect) {
    if !effect.enabled || !effect.is_valid() || effect.opacity <= 0.0 || effect.size <= 0.0 {
        return;
    }
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let r = effect.size.ceil() as isize;
    let r_sq = (effect.size * effect.size) as f64;
    let src = pixels.to_vec();

    let sr = (effect.red * 255.0).round().clamp(0.0, 255.0) as u8;
    let sg = (effect.green * 255.0).round().clamp(0.0, 255.0) as u8;
    let sb = (effect.blue * 255.0).round().clamp(0.0, 255.0) as u8;
    let op = effect.opacity;

    pixels
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let a = src[i + 3];
                let out_i = x * 4;

                let mut hit = false;
                if effect.inside {
                    if a > 0 {
                        'outer_in: for dy in -r..=r {
                            let ny = y as isize + dy;
                            for dx in -r..=r {
                                if (dx * dx + dy * dy) as f64 > r_sq {
                                    continue;
                                }
                                let nx = x as isize + dx;
                                if nx < 0
                                    || nx >= w as isize
                                    || ny < 0
                                    || ny >= h as isize
                                    || src[(ny as usize * w + nx as usize) * 4 + 3] == 0
                                {
                                    hit = true;
                                    break 'outer_in;
                                }
                            }
                        }
                    }
                } else if a == 0 {
                    'outer_out: for dy in -r..=r {
                        let ny = y as isize + dy;
                        if ny < 0 || ny >= h as isize {
                            continue;
                        }
                        for dx in -r..=r {
                            if (dx * dx + dy * dy) as f64 > r_sq {
                                continue;
                            }
                            let nx = x as isize + dx;
                            if nx >= 0
                                && nx < w as isize
                                && src[(ny as usize * w + nx as usize) * 4 + 3] > 0
                            {
                                hit = true;
                                break 'outer_out;
                            }
                        }
                    }
                }

                if hit {
                    if effect.inside {
                        let inv = 1.0 - op;
                        row[out_i] = (src[i] as f32 * inv + sr as f32 * op).round() as u8;
                        row[out_i + 1] = (src[i + 1] as f32 * inv + sg as f32 * op).round() as u8;
                        row[out_i + 2] = (src[i + 2] as f32 * inv + sb as f32 * op).round() as u8;
                    } else {
                        row[out_i] = sr;
                        row[out_i + 1] = sg;
                        row[out_i + 2] = sb;
                        row[out_i + 3] = (op * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        });
}

/// Renders a Drop Shadow behind the layer in-place.
pub fn apply_drop_shadow(pixels: &mut [u8], width: u32, height: u32, effect: &ShadowEffect) {
    if !effect.enabled || !effect.is_valid() || effect.opacity <= 0.0 {
        return;
    }
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let rad = effect.angle.to_radians();
    let ox = (rad.cos() * effect.distance).round() as isize;
    let oy = (rad.sin() * effect.distance).round() as isize;

    let sr = (effect.red * 255.0).round().clamp(0.0, 255.0) as u8;
    let sg = (effect.green * 255.0).round().clamp(0.0, 255.0) as u8;
    let sb = (effect.blue * 255.0).round().clamp(0.0, 255.0) as u8;

    let mut shadow = vec![0u8; pixels.len()];
    shadow
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let sy = y as isize - oy;
            if sy < 0 || sy >= h as isize {
                return;
            }
            for x in 0..w {
                let sx = x as isize - ox;
                if sx < 0 || sx >= w as isize {
                    continue;
                }
                let src_a = pixels[(sy as usize * w + sx as usize) * 4 + 3];
                if src_a > 0 {
                    let o = x * 4;
                    row[o] = sr;
                    row[o + 1] = sg;
                    row[o + 2] = sb;
                    row[o + 3] = src_a;
                }
            }
        });

    if effect.blur > 0.05 {
        apply_gaussian_blur(&mut shadow, width, height, effect.blur, false);
    }

    let op = effect.opacity;
    pixels
        .par_chunks_exact_mut(4)
        .zip(shadow.par_chunks_exact(4))
        .for_each(|(dst, sh)| {
            let ba = (sh[3] as f32 / 255.0) * op;
            if ba <= 0.0 {
                return;
            }
            let sa = dst[3] as f32 / 255.0;
            let out_a = sa + ba * (1.0 - sa);
            if out_a > 0.0 {
                let inv_sa = 1.0 - sa;
                for c in 0..3 {
                    let v = (dst[c] as f32 * sa + sh[c] as f32 * ba * inv_sa) / out_a;
                    dst[c] = v.round().clamp(0.0, 255.0) as u8;
                }
                dst[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        });
}

/// Renders an Inner Shadow inside the layer's alpha silhouette in-place.
pub fn apply_inner_shadow(pixels: &mut [u8], width: u32, height: u32, effect: &ShadowEffect) {
    if !effect.enabled || !effect.is_valid() || effect.opacity <= 0.0 {
        return;
    }
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let rad = effect.angle.to_radians();
    let ox = (rad.cos() * effect.distance).round() as isize;
    let oy = (rad.sin() * effect.distance).round() as isize;

    let mut inv_alpha = vec![0u8; pixels.len()];
    inv_alpha
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let sx = x as isize - ox;
                let sy = y as isize - oy;
                let sample_a = if sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize {
                    pixels[(sy as usize * w + sx as usize) * 4 + 3]
                } else {
                    0
                };
                row[x * 4 + 3] = 255 - sample_a;
            }
        });

    if effect.blur > 0.05 {
        apply_gaussian_blur(&mut inv_alpha, width, height, effect.blur, false);
    }

    let sr = effect.red * 255.0;
    let sg = effect.green * 255.0;
    let sb = effect.blue * 255.0;
    let op = effect.opacity;

    pixels
        .par_chunks_exact_mut(4)
        .zip(inv_alpha.par_chunks_exact(4))
        .for_each(|(px, sh)| {
            if px[3] == 0 {
                return;
            }
            let f = ((sh[3] as f32 / 255.0) * op).clamp(0.0, 1.0);
            if f <= 0.0 {
                return;
            }
            let inv = 1.0 - f;
            px[0] = (px[0] as f32 * inv + sr * f).round().clamp(0.0, 255.0) as u8;
            px[1] = (px[1] as f32 * inv + sg * f).round().clamp(0.0, 255.0) as u8;
            px[2] = (px[2] as f32 * inv + sb * f).round().clamp(0.0, 255.0) as u8;
        });
}

/// Fill opacity effect (Compositor v24): scales layer fill alpha independently from layer effects.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FillEffect {
    pub opacity: f32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl FillEffect {
    pub fn is_valid(&self) -> bool {
        self.opacity.is_finite() && (0.0..=1.0).contains(&self.opacity)
    }
}

/// Scales the alpha channel of `pixels` in-place by `opacity` (0.0..=1.0).
pub fn apply_fill_opacity(pixels: &mut [u8], opacity: f32) {
    if !opacity.is_finite() {
        return;
    }
    let factor = opacity.clamp(0.0, 1.0);
    if (factor - 1.0).abs() < 1e-6 {
        return;
    }
    pixels.par_chunks_exact_mut(4).for_each(|px| {
        if px[3] > 0 {
            px[3] = (px[3] as f32 * factor).round().clamp(0.0, 255.0) as u8;
        }
    });
}
