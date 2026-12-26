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

impl ShadowEffect {
    /// Where the shadow falls, y growing downward. `angle` is where the light comes from,
    /// counterclockwise from the right: 90 is above, 180 is on the left.
    fn offset(&self) -> (isize, isize) {
        let rad = self.angle.to_radians();
        (
            (-rad.cos() * self.distance).round() as isize,
            (rad.sin() * self.distance).round() as isize,
        )
    }

    fn shows(&self) -> bool {
        self.enabled && self.is_valid() && self.opacity > 0.0
    }
}

/// The alpha of `pixels` moved and softened, in the alpha of the result.
fn moved_alpha(
    pixels: &[u8],
    w: usize,
    h: usize,
    (ox, oy): (isize, isize),
    blur: f32,
    inverted: bool,
) -> Vec<u8> {
    let mut out = vec![0u8; pixels.len()];
    out.par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let sy = y as isize - oy;
            for x in 0..w {
                let sx = x as isize - ox;
                let inside = sx >= 0 && sx < w as isize && sy >= 0 && sy < h as isize;
                let a = if inside {
                    pixels[(sy as usize * w + sx as usize) * 4 + 3]
                } else {
                    0
                };
                row[x * 4 + 3] = if inverted { 255 - a } else { a };
            }
        });
    if blur > 0.05 {
        apply_gaussian_blur(&mut out, w as u32, h as u32, blur, false);
    }
    out
}

/// Puts the pixel `top` with alpha `ta` over `under`.
fn over(top: [f32; 3], ta: f32, under: &[u8]) -> [u8; 4] {
    let ua = under[3] as f32 / 255.0 * (1.0 - ta);
    let a = ta + ua;
    if a <= 0.0 {
        return [0; 4];
    }
    let c = |i: usize| {
        ((top[i] * ta + under[i] as f32 * ua) / a)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [
        c(0),
        c(1),
        c(2),
        (a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn rgb(red: f32, green: f32, blue: f32) -> [f32; 3] {
    [red * 255.0, green * 255.0, blue * 255.0]
}

/// Lays a flat color over `pixels`, as strong at each pixel as `coverage` of its index says.
fn lay(pixels: &mut [u8], color: [f32; 3], coverage: impl Fn(usize) -> f32 + Sync) {
    pixels
        .par_chunks_exact_mut(4)
        .enumerate()
        .for_each(|(i, px)| {
            let a = coverage(i).clamp(0.0, 1.0);
            if a > 0.0 {
                let mixed = over(color, a, px);
                px.copy_from_slice(&mixed);
            }
        });
}

/// Puts `top` over `under`, the result in `under`.
fn lay_pixels(under: &mut [u8], top: &[u8]) {
    under
        .par_chunks_exact_mut(4)
        .zip(top.par_chunks_exact(4))
        .for_each(|(px, t)| {
            if t[3] > 0 {
                let color = [t[0] as f32, t[1] as f32, t[2] as f32];
                let mixed = over(color, t[3] as f32 / 255.0, px);
                px.copy_from_slice(&mixed);
            }
        });
}

/// Renders a Drop Shadow behind the layer in-place.
pub fn apply_drop_shadow(pixels: &mut [u8], width: u32, height: u32, effect: &ShadowEffect) {
    let (w, h) = (width as usize, height as usize);
    if !effect.shows() || w == 0 || h == 0 {
        return;
    }
    let shadow = moved_alpha(pixels, w, h, effect.offset(), effect.blur, false);
    let color = rgb(effect.red, effect.green, effect.blue);
    pixels
        .par_chunks_exact_mut(4)
        .zip(shadow.par_chunks_exact(4))
        .for_each(|(px, sh)| {
            let a = sh[3] as f32 / 255.0 * effect.opacity;
            if a > 0.0 {
                let top = [px[0] as f32, px[1] as f32, px[2] as f32];
                let under = over(color, a, &[0; 4]);
                let mixed = over(top, px[3] as f32 / 255.0, &under);
                px.copy_from_slice(&mixed);
            }
        });
}

/// Renders an Inner Shadow inside the layer's alpha silhouette in-place.
pub fn apply_inner_shadow(pixels: &mut [u8], width: u32, height: u32, effect: &ShadowEffect) {
    let (w, h) = (width as usize, height as usize);
    if !effect.shows() || w == 0 || h == 0 {
        return;
    }
    let outside = moved_alpha(pixels, w, h, effect.offset(), effect.blur, true);
    let color = rgb(effect.red, effect.green, effect.blue);
    pixels
        .par_chunks_exact_mut(4)
        .zip(outside.par_chunks_exact(4))
        .for_each(|(px, sh)| {
            let f = (sh[3] as f32 / 255.0 * effect.opacity).clamp(0.0, 1.0);
            if px[3] == 0 || f <= 0.0 {
                return;
            }
            for c in 0..3 {
                px[c] = (px[c] as f32 * (1.0 - f) + color[c] * f)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        });
}

/// How strongly a stroke covers each pixel (0..=1). Pixels at least half covered are the shape;
/// the distance to its edge is round, and the last pixel within reach is blended.
fn stroke_coverage(shape: &[u8], w: usize, h: usize, size: f32, inside: bool) -> Vec<f32> {
    let limit = size.ceil() as usize + 2;
    let far = limit + 1;
    let mut across = vec![far as f32; w * h];
    across
        .par_chunks_exact_mut(w)
        .zip(shape.par_chunks_exact(w * 4))
        .for_each(|(row, px)| {
            let target = |x: usize| (px[x * 4 + 3] >= 128) != inside;
            // What is past the image's edge lies around the shape
            let mut gap = if inside { 0 } else { far };
            for (x, d) in row.iter_mut().enumerate() {
                gap = if target(x) { 0 } else { (gap + 1).min(far) };
                *d = gap as f32;
            }
            gap = if inside { 0 } else { far };
            for (x, d) in row.iter_mut().enumerate().rev() {
                gap = if target(x) { 0 } else { (gap + 1).min(far) };
                *d = d.min(gap as f32);
            }
        });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let mut nearest = vec![(far * far) as f32; w];
            for ny in y.saturating_sub(limit)..(y + limit + 1).min(h) {
                let dy = (ny as f32 - y as f32).powi(2);
                for (best, d) in nearest.iter_mut().zip(&across[ny * w..(ny + 1) * w]) {
                    *best = best.min(d * d + dy);
                }
            }
            if inside {
                let edge = (y + 1).min(h - y) as f32;
                for best in &mut nearest {
                    *best = best.min(edge * edge);
                }
            }
            for (x, out) in row.iter_mut().enumerate() {
                let a = shape[(y * w + x) * 4 + 3] as f32 / 255.0;
                let reached = (size + 1.0 - nearest[x].sqrt()).clamp(0.0, 1.0);
                *out = if inside {
                    (a - (1.0 - reached)).max(0.0)
                } else {
                    (reached - a).max(0.0)
                };
            }
        });
    out
}

/// Everything a layer draws around and on itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct EffectStack {
    pub drop_shadow: Option<ShadowEffect>,
    pub outer_glow: Option<GlowEffect>,
    pub stroke: Option<StrokeEffect>,
    pub color_overlay: Option<ColorOverlayEffect>,
    pub inner_glow: Option<GlowEffect>,
    pub inner_shadow: Option<ShadowEffect>,
    pub fill_opacity: Option<f32>,
}

/// Renders all effects of a layer in-place, in the order the Mac does. Each follows the layer's
/// own shape, not what the others added: the shadow, the glow and an outside stroke lie beneath
/// the pixels, the inner ones on them, an inside stroke on top. Fill opacity fades the pixels only.
pub fn apply_effect_stack(pixels: &mut [u8], width: u32, height: u32, fx: &EffectStack) {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return;
    }
    let shape = pixels.to_vec();
    let mut result = vec![0u8; pixels.len()];

    if let Some(e) = fx.drop_shadow.filter(ShadowEffect::shows) {
        let shadow = moved_alpha(&shape, w, h, e.offset(), e.blur, false);
        lay(&mut result, rgb(e.red, e.green, e.blue), |i| {
            shadow[i * 4 + 3] as f32 / 255.0 * e.opacity
        });
    }
    if let Some(e) = fx
        .outer_glow
        .filter(|e| e.enabled && e.is_valid_outer() && e.opacity > 0.0 && e.size > 0.0)
    {
        let glow = moved_alpha(&shape, w, h, (0, 0), e.size, false);
        lay(&mut result, rgb(e.red, e.green, e.blue), |i| {
            let around = 1.0 - shape[i * 4 + 3] as f32 / 255.0;
            glow[i * 4 + 3] as f32 / 255.0 * around * e.opacity
        });
    }
    let stroke = fx
        .stroke
        .filter(|e| e.enabled && e.is_valid() && e.opacity > 0.0 && e.size > 0.0);
    let draw_stroke = |result: &mut Vec<u8>, e: &StrokeEffect| {
        let ring = stroke_coverage(&shape, w, h, e.size, e.inside);
        lay(result, rgb(e.red, e.green, e.blue), |i| ring[i] * e.opacity);
    };
    if let Some(e) = stroke.filter(|e| !e.inside) {
        draw_stroke(&mut result, &e);
    }

    let on_pixels = |px: &mut [u8]| {
        if let Some(e) = fx.color_overlay {
            apply_color_overlay(px, &e);
        }
        if let Some(e) = fx.inner_glow {
            apply_inner_glow(px, width, height, &e);
        }
        if let Some(e) = fx.inner_shadow {
            apply_inner_shadow(px, width, height, &e);
        }
    };
    on_pixels(pixels);
    let fill = fx.fill_opacity.filter(|f| f.is_finite()).unwrap_or(1.0);
    if fill < 1.0 {
        fade_pixels(pixels, &shape, fill.max(0.0), on_pixels);
    }
    lay_pixels(&mut result, pixels);
    if let Some(e) = stroke.filter(|e| e.inside) {
        draw_stroke(&mut result, &e);
    }
    pixels.copy_from_slice(&result);
}

/// Fades the layer's own pixels to `amount`, leaving what `on_pixels` drew on them in full.
fn fade_pixels(styled: &mut [u8], shape: &[u8], amount: f32, on_pixels: impl Fn(&mut [u8])) {
    // Drawn on black the effects show their own color; how much brighter they come out on white
    // is how much of the pixels they let through
    let on = |value: u8| {
        let mut px = shape.to_vec();
        px.par_chunks_exact_mut(4).for_each(|p| p[..3].fill(value));
        on_pixels(&mut px);
        px
    };
    let (black, white) = (on(0), on(255));
    styled
        .par_chunks_exact_mut(4)
        .zip(black.par_chunks_exact(4).zip(white.par_chunks_exact(4)))
        .for_each(|(px, (black, white))| {
            let through = (0..3)
                .map(|c| white[c].saturating_sub(black[c]) as f32)
                .sum::<f32>()
                / 765.0;
            let share = (1.0 - amount) * (1.0 - through) + amount;
            if share <= 0.0 {
                px[3] = 0;
                return;
            }
            for c in 0..3 {
                let v = (1.0 - amount) * black[c] as f32 + amount * px[c] as f32;
                px[c] = (v / share).round().clamp(0.0, 255.0) as u8;
            }
            px[3] = (px[3] as f32 * share).round() as u8;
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

#[cfg(test)]
mod stack_tests {
    use super::*;

    const W: usize = 64;

    /// A gray 16x16 square in the middle of 64x64.
    fn square() -> Vec<u8> {
        let mut px = vec![0u8; W * W * 4];
        for y in 24..40 {
            for x in 24..40 {
                px[(y * W + x) * 4..][..4].copy_from_slice(&[100, 100, 100, 255]);
            }
        }
        px
    }

    fn drawn(fx: EffectStack) -> impl Fn(usize, usize) -> [u8; 4] {
        let mut px = square();
        apply_effect_stack(&mut px, W as u32, W as u32, &fx);
        move |x, y| px[(y * W + x) * 4..][..4].try_into().unwrap()
    }

    fn shadow(angle: f32, distance: f32, blur: f32) -> ShadowEffect {
        ShadowEffect {
            angle,
            distance,
            blur,
            red: 1.0,
            green: 0.0,
            blue: 0.0,
            opacity: 0.5,
            enabled: true,
        }
    }

    #[test]
    fn a_shadow_falls_away_from_the_light() {
        // Light from the left, from above, from the right, from below
        for (angle, hit, miss) in [
            (180.0, (43, 32), (20, 32)),
            (90.0, (32, 43), (32, 20)),
            (0.0, (20, 32), (43, 32)),
            (-90.0, (32, 20), (32, 43)),
        ] {
            let at = drawn(EffectStack {
                drop_shadow: Some(shadow(angle, 6.0, 0.0)),
                ..Default::default()
            });
            assert_eq!(at(hit.0, hit.1), [255, 0, 0, 128], "{angle}");
            assert_eq!(at(miss.0, miss.1), [0; 4], "{angle}");
            assert_eq!(at(32, 32), [100, 100, 100, 255]);
        }
        // Soft edges keep the color
        let at = drawn(EffectStack {
            drop_shadow: Some(shadow(90.0, 6.0, 8.0)),
            ..Default::default()
        });
        let edge = at(32, 47);
        assert!(
            edge[3] > 5 && edge[3] < 100 && edge[0] >= 250 && edge[1] <= 5,
            "{edge:?}"
        );
    }

    #[test]
    fn effects_follow_the_layer_and_not_each_other() {
        let stroke = StrokeEffect {
            size: 3.0,
            red: 0.0,
            green: 1.0,
            blue: 0.0,
            opacity: 1.0,
            inside: false,
            enabled: true,
        };
        let fx = EffectStack {
            drop_shadow: Some(shadow(90.0, 12.0, 0.0)),
            stroke: Some(stroke),
            inner_shadow: Some(ShadowEffect {
                red: 0.0,
                blue: 1.0,
                opacity: 1.0,
                ..shadow(90.0, 2.0, 0.0)
            }),
            ..Default::default()
        };
        let at = drawn(fx);
        assert_eq!(at(32, 41), [0, 255, 0, 255], "stroke over the shadow");
        assert_eq!(
            at(32, 46),
            [255, 0, 0, 128],
            "no stroke or inner shadow around the shadow"
        );
        assert_eq!(at(32, 53), [0; 4]);
        assert_eq!(at(32, 24), [0, 0, 255, 255], "inner shadow at the top");
        assert_eq!(at(32, 30), [100, 100, 100, 255]);
        assert_eq!(at(22, 22)[3], 255, "a round corner within reach");
        assert_eq!(at(21, 21)[3], 0, "and past it");

        // Fill 0% hides the pixels only
        let at = drawn(EffectStack {
            fill_opacity: Some(0.0),
            ..fx
        });
        assert_eq!(at(32, 41), [0, 255, 0, 255]);
        assert_eq!(at(32, 24), [0, 0, 255, 255]);
        assert_eq!(at(32, 30), [0; 4]);

        let at = drawn(EffectStack {
            stroke: Some(StrokeEffect {
                inside: true,
                ..stroke
            }),
            ..Default::default()
        });
        assert_eq!(
            (at(26, 32), at(27, 32), at(23, 32)),
            ([0, 255, 0, 255], [100, 100, 100, 255], [0; 4])
        );
    }
}
