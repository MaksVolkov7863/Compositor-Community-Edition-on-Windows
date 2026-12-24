//! Fast O(N) Guided Image Filter (He et al.) for alpha matte edge refinement.
//! Snaps rough segmentation masks tightly onto RGB edges (hair, silhouettes, product edges),
//! matching upstream `GuidedMatte.swift`.

use crate::VisionError;

/// Computes an inclusive 2D summed-area table (`(w + 1) * (h + 1)`) for fast O(1) box sums.
fn integral_image(data: &[f64], w: usize, h: usize) -> Vec<f64> {
    let stride = w + 1;
    let mut sat = vec![0.0f64; stride * (h + 1)];
    for y in 0..h {
        let mut row_sum = 0.0f64;
        for x in 0..w {
            row_sum += data[y * w + x];
            sat[(y + 1) * stride + (x + 1)] = sat[y * stride + (x + 1)] + row_sum;
        }
    }
    sat
}

fn box_mean(data: &[f64], w: usize, h: usize, radius: usize) -> Vec<f64> {
    let sat = integral_image(data, w, h);
    let stride = w + 1;
    let mut out = vec![0.0f64; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(w - 1);
            let sum = sat[(y1 + 1) * stride + (x1 + 1)]
                - sat[y0 * stride + (x1 + 1)]
                - sat[(y1 + 1) * stride + x0]
                + sat[y0 * stride + x0];
            let area = ((x1 - x0 + 1) * (y1 - y0 + 1)) as f64;
            out[y * w + x] = sum / area;
        }
    }
    out
}

/// Refines a single-channel 8-bit matte `mask` using the RGB image `rgba` as a luminance guide.
/// - `radius`: filter window radius in pixels (typical: 4..=16)
/// - `eps`: regularization variance floor (typical: `1e-4`..=`1e-2`)
pub fn refine_guided_matte(
    rgba: &[u8],
    mask: &[u8],
    width: u32,
    height: u32,
    radius: usize,
    eps: f32,
) -> Result<Vec<u8>, VisionError> {
    let w = width as usize;
    let h = height as usize;
    let n = w.saturating_mul(h);
    if w == 0 || h == 0 || rgba.len() < n * 4 || mask.len() < n {
        return Err(VisionError::InvalidInput);
    }

    let r = radius.clamp(1, 64);
    let eps = (eps as f64).clamp(1e-6, 1.0);

    let mut guide = vec![0.0f64; n];
    let mut p = vec![0.0f64; n];
    let mut ii = vec![0.0f64; n];
    let mut ip = vec![0.0f64; n];

    for i in 0..n {
        let o = i * 4;
        let g = (0.299 * f64::from(rgba[o])
            + 0.587 * f64::from(rgba[o + 1])
            + 0.114 * f64::from(rgba[o + 2]))
            / 255.0;
        let pv = f64::from(mask[i]) / 255.0;
        guide[i] = g;
        p[i] = pv;
        ii[i] = g * g;
        ip[i] = g * pv;
    }

    let mean_i = box_mean(&guide, w, h, r);
    let mean_p = box_mean(&p, w, h, r);
    let mean_ii = box_mean(&ii, w, h, r);
    let mean_ip = box_mean(&ip, w, h, r);

    let mut a = vec![0.0f64; n];
    let mut b = vec![0.0f64; n];
    for i in 0..n {
        let var_i = (mean_ii[i] - mean_i[i] * mean_i[i]).max(0.0);
        let cov_ip = mean_ip[i] - mean_i[i] * mean_p[i];
        a[i] = cov_ip / (var_i + eps);
        b[i] = mean_p[i] - a[i] * mean_i[i];
    }

    let mean_a = box_mean(&a, w, h, r);
    let mean_b = box_mean(&b, w, h, r);

    let mut out = vec![0u8; n];
    for i in 0..n {
        let q = (mean_a[i] * guide[i] + mean_b[i]).clamp(0.0, 1.0);
        out[i] = (q * 255.0).round() as u8;
    }
    Ok(out)
}
