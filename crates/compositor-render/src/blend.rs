use compositor_core::layer::BlendMode;
use rayon::prelude::*;

#[inline(always)]
fn blend_channel(base: f32, blend: f32, mode: BlendMode) -> f32 {
    match mode {
        BlendMode::Normal => blend,
        BlendMode::Multiply => base * blend,
        BlendMode::Screen => 1.0 - (1.0 - base) * (1.0 - blend),
        BlendMode::Overlay => {
            if base < 0.5 {
                2.0 * base * blend
            } else {
                1.0 - 2.0 * (1.0 - base) * (1.0 - blend)
            }
        }
        BlendMode::Darken => base.min(blend),
        BlendMode::Lighten => base.max(blend),
        BlendMode::Difference => (base - blend).abs(),
        BlendMode::Exclusion => base + blend - 2.0 * base * blend,
        BlendMode::ColorDodge => {
            if base <= 0.0 {
                0.0
            } else if blend >= 1.0 {
                1.0
            } else {
                (base / (1.0 - blend)).min(1.0)
            }
        }
        BlendMode::ColorBurn => {
            if base >= 1.0 {
                1.0
            } else if blend <= 0.0 {
                0.0
            } else {
                (1.0 - ((1.0 - base) / blend)).max(0.0)
            }
        }
        BlendMode::HardLight => {
            if blend < 0.5 {
                2.0 * base * blend
            } else {
                1.0 - 2.0 * (1.0 - base) * (1.0 - blend)
            }
        }
        BlendMode::SoftLight => {
            if blend <= 0.5 {
                base - (1.0 - 2.0 * blend) * base * (1.0 - base)
            } else {
                let d = if base <= 0.25 {
                    ((16.0 * base - 12.0) * base + 4.0) * base
                } else {
                    base.sqrt()
                };
                base + (2.0 * blend - 1.0) * (d - base)
            }
        }
        // Non-separable HSL modes are handled in blend_rgb below.
        BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => blend,
    }
}

#[inline(always)]
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

#[inline(always)]
fn clip_color(mut c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    if n < 0.0 && (l - n).abs() > 1e-6 {
        for ch in &mut c {
            *ch = l + ((*ch - l) * l) / (l - n);
        }
    }
    if x > 1.0 && (x - l).abs() > 1e-6 {
        for ch in &mut c {
            *ch = l + ((*ch - l) * (1.0 - l)) / (x - l);
        }
    }
    c
}

#[inline(always)]
fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

#[inline(always)]
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

#[inline(always)]
fn set_sat(mut c: [f32; 3], s: f32) -> [f32; 3] {
    let mut idx = [0usize, 1, 2];
    if c[idx[0]] > c[idx[1]] {
        idx.swap(0, 1);
    }
    if c[idx[1]] > c[idx[2]] {
        idx.swap(1, 2);
    }
    if c[idx[0]] > c[idx[1]] {
        idx.swap(0, 1);
    }
    let (lo, mid, hi) = (idx[0], idx[1], idx[2]);
    if c[hi] > c[lo] {
        c[mid] = ((c[mid] - c[lo]) * s) / (c[hi] - c[lo]);
        c[hi] = s;
    } else {
        c[mid] = 0.0;
        c[hi] = 0.0;
    }
    c[lo] = 0.0;
    c
}

#[inline(always)]
fn blend_rgb(base: [f32; 3], src: [f32; 3], mode: BlendMode) -> [f32; 3] {
    match mode {
        BlendMode::Hue => set_lum(set_sat(src, sat(base)), lum(base)),
        BlendMode::Saturation => set_lum(set_sat(base, sat(src)), lum(base)),
        BlendMode::Color => set_lum(src, lum(base)),
        BlendMode::Luminosity => set_lum(base, lum(src)),
        _ => [
            blend_channel(base[0], src[0], mode),
            blend_channel(base[1], src[1], mode),
            blend_channel(base[2], src[2], mode),
        ],
    }
}

#[inline(always)]
pub(crate) fn blend_pixel(dst: &mut [u8], src: &[u8], opacity: f32, mode: BlendMode) {
    let sa = (src[3] as f32 / 255.0) * opacity;
    if sa <= 0.0 {
        return;
    }

    let sr = src[0] as f32 / 255.0;
    let sg = src[1] as f32 / 255.0;
    let sb = src[2] as f32 / 255.0;

    let da = dst[3] as f32 / 255.0;
    let dr = dst[0] as f32 / 255.0;
    let dg = dst[1] as f32 / 255.0;
    let db = dst[2] as f32 / 255.0;

    // W3C Compositing & Blending Level 1 formula:
    // Cs' = (1 - ab) * Cs + ab * B(Cb, Cs)
    // Co  = (as * Cs' + ab * (1 - as) * Cb) / ao
    let [br, bg, bb] = blend_rgb([dr, dg, db], [sr, sg, sb], mode);

    let cr = (1.0 - da) * sr + da * br;
    let cg = (1.0 - da) * sg + da * bg;
    let cb = (1.0 - da) * sb + da * bb;

    let out_a = sa + da * (1.0 - sa);
    if out_a > 0.0 {
        let out_r = (cr * sa + dr * da * (1.0 - sa)) / out_a;
        let out_g = (cg * sa + dg * da * (1.0 - sa)) / out_a;
        let out_b = (cb * sa + db * da * (1.0 - sa)) / out_a;

        dst[0] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
        dst[1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
        dst[2] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
        dst[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

/// Blends `src` RGBA8 pixels over `dest` RGBA8 pixels using W3C Porter-Duff + Photoshop blend modes.
/// Uses Rayon parallel chunks automatically for large buffers.
pub fn blend_pixels(dest: &mut [u8], src: &[u8], opacity: f32, mode: BlendMode) {
    assert_eq!(dest.len(), src.len());
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }

    // Parallelize on buffers >= 16K pixels (64 KiB) to avoid thread overhead on tiny patches.
    const PARALLEL_THRESHOLD_BYTES: usize = 65_536;
    if dest.len() >= PARALLEL_THRESHOLD_BYTES {
        dest.par_chunks_exact_mut(4)
            .zip(src.par_chunks_exact(4))
            .for_each(|(d, s)| blend_pixel(d, s, opacity, mode));
    } else {
        for (d, s) in dest
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0.iter())
        {
            blend_pixel(d, s, opacity, mode);
        }
    }
}

/// Backwards-compatible alias for `blend_pixels`.
pub fn blend_pixels_simd(dest: &mut [u8], src: &[u8], opacity: f32, mode: BlendMode) {
    blend_pixels(dest, src, opacity, mode);
}
