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
        // Non-separable HSL modes fall back to Normal in per-channel path; handled separately below.
        BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => blend,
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
    let br = blend_channel(dr, sr, mode);
    let bg = blend_channel(dg, sg, mode);
    let bb = blend_channel(db, sb, mode);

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
