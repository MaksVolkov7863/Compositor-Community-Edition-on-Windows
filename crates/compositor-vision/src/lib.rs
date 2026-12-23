//! Local subject segmentation and matte refinement (`Select Subject` / `Remove Background`).
//! Provides a fast Rayon saliency backend by default and a `SegmentationBackend` trait
//! ready for ONNX Runtime / DirectML neural backends (BiRefNet, MODNet).

use compositor_render::{feather_mask, grow_mask};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum VisionError {
    #[error("No foreground subject was detected in this layer.")]
    NoSubject,
    #[error("Invalid image buffer or dimensions")]
    InvalidInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VisionSettings {
    /// Edge contrast multiplier (default 1.0, range 0.5..=3.0).
    #[serde(default = "default_one")]
    pub contrast: f32,
    /// Feather radius in pixels (default 0.0).
    #[serde(default)]
    pub feather: f32,
    /// Shift edge inward (<0) or outward (>0) in pixels (default 0.0).
    #[serde(default)]
    pub shift_edge: f32,
    /// Color distance threshold from perimeter background (default 35.0).
    #[serde(default = "default_threshold")]
    pub threshold: f32,
}

fn default_one() -> f32 {
    1.0
}

fn default_threshold() -> f32 {
    35.0
}

impl Default for VisionSettings {
    fn default() -> Self {
        Self {
            contrast: 1.0,
            feather: 0.0,
            shift_edge: 0.0,
            threshold: 35.0,
        }
    }
}

/// Pluggable backend interface for saliency or ONNX/DirectML segmentation models.
pub trait SegmentationBackend: Send + Sync {
    fn detect_raw_mask(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
        settings: &VisionSettings,
    ) -> Result<Vec<u8>, VisionError>;
}

/// Fast CPU/Rayon perimeter-contrast saliency backend matching `VisionSegmentation.detectSubject`.
pub struct SaliencyBackend;

impl SegmentationBackend for SaliencyBackend {
    fn detect_raw_mask(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
        settings: &VisionSettings,
    ) -> Result<Vec<u8>, VisionError> {
        let w = width as usize;
        let h = height as usize;
        if w == 0 || h == 0 || rgba.len() < w * h * 4 {
            return Err(VisionError::InvalidInput);
        }

        // 1. Sample perimeter pixels to estimate background color
        let step = (w.min(h) / 40).max(1);
        let (mut bg_r, mut bg_g, mut bg_b, mut bg_count) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);

        for x in (0..w).step_by(step) {
            for y in [0, h - 1] {
                let i = (y * w + x) * 4;
                if rgba[i + 3] > 0 {
                    bg_r += rgba[i] as f64;
                    bg_g += rgba[i + 1] as f64;
                    bg_b += rgba[i + 2] as f64;
                    bg_count += 1.0;
                }
            }
        }
        for y in (0..h).step_by(step) {
            for x in [0, w - 1] {
                let i = (y * w + x) * 4;
                if rgba[i + 3] > 0 {
                    bg_r += rgba[i] as f64;
                    bg_g += rgba[i + 1] as f64;
                    bg_b += rgba[i + 2] as f64;
                    bg_count += 1.0;
                }
            }
        }

        if bg_count == 0.0 {
            return Err(VisionError::NoSubject);
        }
        let br = (bg_r / bg_count) as f32;
        let bg = (bg_g / bg_count) as f32;
        let bb = (bg_b / bg_count) as f32;
        let thresh = settings.threshold.max(1.0);
        let soft_span = thresh * 0.6;

        let mut mask = vec![0u8; w * h];
        mask.par_iter_mut().enumerate().for_each(|(idx, slot)| {
            let p = idx * 4;
            if rgba[p + 3] == 0 {
                *slot = 0;
                return;
            }
            let dr = rgba[p] as f32 - br;
            let dg = rgba[p + 1] as f32 - bg;
            let db = rgba[p + 2] as f32 - bb;
            let dist = (dr * dr + dg * dg + db * db).sqrt();
            if dist >= thresh {
                let norm = ((dist - thresh) / soft_span + 0.5).clamp(0.0, 1.0);
                *slot = (norm * 255.0).round() as u8;
            }
        });

        let fg_count = mask.iter().filter(|&&v| v >= 128).count();
        if fg_count == 0 {
            return Err(VisionError::NoSubject);
        }

        Ok(mask)
    }
}

/// Refines a 0..255 subject matte (edge shift, feathering, and contrast tightening).
pub fn refine_matte(mask: &[u8], width: u32, height: u32, settings: &VisionSettings) -> Vec<u8> {
    let mut out = mask.to_vec();

    if settings.shift_edge.abs() >= 0.5 {
        out = grow_mask(&out, width, height, settings.shift_edge as f64);
    }

    if settings.feather >= 0.5 {
        out = feather_mask(&out, width, height, settings.feather as f64);
    }

    let contrast = settings.contrast.clamp(0.5, 3.0);
    if (contrast - 1.0).abs() > 1e-3 {
        out.par_iter_mut().for_each(|v| {
            let n = *v as f32 / 255.0;
            let adjusted = ((n - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
            *v = (adjusted * 255.0).round() as u8;
        });
    }

    out
}

/// Detects the foreground subject and returns a refined 0..255 alpha matte.
pub fn select_subject(
    rgba: &[u8],
    width: u32,
    height: u32,
    settings: &VisionSettings,
) -> Result<Vec<u8>, VisionError> {
    let raw = SaliencyBackend.detect_raw_mask(rgba, width, height, settings)?;
    Ok(refine_matte(&raw, width, height, settings))
}

/// Removes the background in-place by multiplying pixel alpha by the detected subject matte.
pub fn remove_background(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    settings: &VisionSettings,
) -> Result<Vec<u8>, VisionError> {
    let matte = select_subject(rgba, width, height, settings)?;
    rgba.par_chunks_exact_mut(4)
        .zip(matte.par_iter())
        .for_each(|(px, &m)| {
            px[3] = ((px[3] as u32 * m as u32) / 255) as u8;
        });
    Ok(matte)
}
