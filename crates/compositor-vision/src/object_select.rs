//! Interactive click-to-select Object Selection tool (`ObjectSelection.swift` parity).
//! Combines seeded edge-aware region growing (or connected-component extraction from an
//! installed ONNX segmentation model) with Guided Matte edge refinement.

use crate::guided_matte::refine_guided_matte;
use crate::{select_subject_auto, VisionError, VisionSettings};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectSelectOptions {
    /// Color distance tolerance in RGB space (default 42.0, range 5.0..=180.0).
    #[serde(default = "default_tolerance")]
    pub tolerance: f32,
    /// Apply Guided Matte edge refinement around the selected object (default true).
    #[serde(default = "default_true")]
    pub refine_edges: bool,
    /// Guided filter radius (default 4).
    #[serde(default = "default_radius")]
    pub guided_radius: usize,
}

fn default_tolerance() -> f32 {
    42.0
}
fn default_true() -> bool {
    true
}
fn default_radius() -> usize {
    4
}

impl Default for ObjectSelectOptions {
    fn default() -> Self {
        Self {
            tolerance: default_tolerance(),
            refine_edges: true,
            guided_radius: default_radius(),
        }
    }
}

/// Extracts the 4-connected component of `binary_mask` (`>= 128`) containing `(seed_x, seed_y)`.
fn extract_connected_component(
    mask: &[u8],
    w: usize,
    h: usize,
    seed_x: usize,
    seed_y: usize,
) -> Option<Vec<u8>> {
    let seed_idx = seed_y * w + seed_x;
    if mask[seed_idx] < 128 {
        return None;
    }
    let mut visited = vec![0u8; w * h];
    let mut queue = VecDeque::new();
    visited[seed_idx] = mask[seed_idx];
    queue.push_back((seed_x, seed_y));
    while let Some((x, y)) = queue.pop_front() {
        let neighbors = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in neighbors {
            if nx < w && ny < h {
                let ni = ny * w + nx;
                if visited[ni] == 0 && mask[ni] >= 128 {
                    visited[ni] = mask[ni];
                    queue.push_back((nx, ny));
                }
            }
        }
    }
    Some(visited)
}

/// Selects the object clicked at `(seed_x, seed_y)` in an RGBA8 buffer.
/// Returns `(mask, provider_label)`.
pub fn select_object_at(
    rgba: &[u8],
    width: u32,
    height: u32,
    seed_x: u32,
    seed_y: u32,
    options: &ObjectSelectOptions,
    preferred_model: Option<&str>,
) -> Result<(Vec<u8>, String), VisionError> {
    let w = width as usize;
    let h = height as usize;
    let n = w.saturating_mul(h);
    if w == 0 || h == 0 || rgba.len() < n * 4 {
        return Err(VisionError::InvalidInput);
    }
    let sx = (seed_x as usize).min(w - 1);
    let sy = (seed_y as usize).min(h - 1);
    if rgba[(sy * w + sx) * 4 + 3] == 0 {
        return Err(VisionError::NoSubject);
    }

    // 1. If a neural ONNX matting model is installed and covers the clicked point, isolate its connected instance.
    if crate::is_onnx_compiled() {
        if let Some((spec, _)) = crate::resolve_installed_model(preferred_model, None) {
            if let Ok(nn_mask) = select_subject_auto(
                rgba,
                width,
                height,
                &VisionSettings::default(),
                preferred_model,
            ) {
                if let Some(comp) = extract_connected_component(&nn_mask, w, h, sx, sy) {
                    let final_mask = if options.refine_edges {
                        refine_guided_matte(
                            rgba,
                            &comp,
                            width,
                            height,
                            options.guided_radius,
                            0.002,
                        )?
                    } else {
                        comp
                    };
                    return Ok((final_mask, format!("ONNX {} (object instance)", spec.name)));
                }
            }
        }
    }

    // 2. Seeded edge-aware region growing from a 3x3 mean color around (sx, sy).
    let (mut sr, mut sg, mut sb, mut scount) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for dy in -1isize..=1 {
        for dx in -1isize..=1 {
            let nx = (sx as isize + dx).clamp(0, w as isize - 1) as usize;
            let ny = (sy as isize + dy).clamp(0, h as isize - 1) as usize;
            let o = (ny * w + nx) * 4;
            if rgba[o + 3] > 0 {
                sr += f32::from(rgba[o]);
                sg += f32::from(rgba[o + 1]);
                sb += f32::from(rgba[o + 2]);
                scount += 1.0;
            }
        }
    }
    if scount == 0.0 {
        return Err(VisionError::NoSubject);
    }
    sr /= scount;
    sg /= scount;
    sb /= scount;

    let tol = options.tolerance.clamp(5.0, 180.0);
    let tol_sq = tol * tol * 3.0;
    let edge_tol_sq = (tol * 0.72) * (tol * 0.72) * 3.0;

    let mut mask = vec![0u8; n];
    let mut visited = vec![false; n];
    let mut queue = VecDeque::new();
    let start = sy * w + sx;
    visited[start] = true;
    mask[start] = 255;
    queue.push_back((sx, sy));

    while let Some((x, y)) = queue.pop_front() {
        let cur_o = (y * w + x) * 4;
        let cr = f32::from(rgba[cur_o]);
        let cg = f32::from(rgba[cur_o + 1]);
        let cb = f32::from(rgba[cur_o + 2]);

        let neighbors = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in neighbors {
            if nx >= w || ny >= h {
                continue;
            }
            let ni = ny * w + nx;
            if visited[ni] {
                continue;
            }
            visited[ni] = true;
            let no = ni * 4;
            if rgba[no + 3] == 0 {
                continue;
            }
            let nr = f32::from(rgba[no]);
            let ng = f32::from(rgba[no + 1]);
            let nb = f32::from(rgba[no + 2]);

            let d_seed = (nr - sr) * (nr - sr) + (ng - sg) * (ng - sg) + (nb - sb) * (nb - sb);
            let d_step = (nr - cr) * (nr - cr) + (ng - cg) * (ng - cg) + (nb - cb) * (nb - cb);
            if d_seed <= tol_sq && d_step <= edge_tol_sq {
                mask[ni] = 255;
                queue.push_back((nx, ny));
            }
        }
    }

    let final_mask = if options.refine_edges {
        refine_guided_matte(rgba, &mask, width, height, options.guided_radius, 0.002)?
    } else {
        mask
    };

    Ok((
        final_mask,
        "Edge-aware Object Select + GuidedMatte".to_string(),
    ))
}
