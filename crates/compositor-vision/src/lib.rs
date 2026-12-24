//! Local subject segmentation and matte refinement (`Select Subject` / `Remove Background`).
//! Provides a fast Rayon saliency backend by default and a `SegmentationBackend` trait
//! ready for ONNX Runtime / DirectML neural backends (BiRefNet, MODNet).

pub mod depth;
pub mod guided_matte;
pub mod models;
pub mod object_select;

use compositor_render::{feather_mask, grow_mask};
pub use depth::estimate_depth_map;
pub use guided_matte::refine_guided_matte;
pub use models::{
    default_models_dir, delete_vision_model, download_vision_model, find_model_spec,
    is_onnx_compiled, list_vision_models, resolve_installed_depth_model, resolve_installed_model,
    VisionModelSpec, VisionModelStatus, VISION_MODEL_CATALOG,
};
pub use object_select::{select_object_at, ObjectSelectOptions};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum VisionError {
    #[error("No foreground subject was detected in this layer.")]
    NoSubject,
    #[error("Invalid image buffer or dimensions")]
    InvalidInput,
    #[error("Vision model error: {0}")]
    ModelError(String),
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

/// Neural ONNX Runtime / DirectML segmentation backend (enabled with `--features onnx`).
/// Accepts standard RGB NCHW `[1, 3, size, size]` matting models (e.g. MODNet / BiRefNet).
#[cfg(feature = "onnx")]
pub struct OnnxBackend {
    model_path: std::path::PathBuf,
    input_size: u32,
}

#[cfg(feature = "onnx")]
impl OnnxBackend {
    pub fn new(model_path: impl Into<std::path::PathBuf>, input_size: u32) -> Self {
        Self {
            model_path: model_path.into(),
            input_size: input_size.max(64),
        }
    }
}

#[cfg(feature = "onnx")]
impl SegmentationBackend for OnnxBackend {
    fn detect_raw_mask(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
        _settings: &VisionSettings,
    ) -> Result<Vec<u8>, VisionError> {
        use compositor_render::resize_rgba_bilinear;

        let s = self.input_size as usize;
        let resized = resize_rgba_bilinear(rgba, width, height, self.input_size, self.input_size);

        // Build NCHW float32 tensor normalized with ImageNet mean/std
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        let plane = s * s;
        let mut tensor = vec![0.0f32; 3 * plane];
        for i in 0..plane {
            let p = i * 4;
            tensor[i] = (resized[p] as f32 / 255.0 - MEAN[0]) / STD[0];
            tensor[plane + i] = (resized[p + 1] as f32 / 255.0 - MEAN[1]) / STD[1];
            tensor[2 * plane + i] = (resized[p + 2] as f32 / 255.0 - MEAN[2]) / STD[2];
        }

        // ONNX Runtime allows a single environment per process. Missing runtime
        // files must return a recoverable error before any lazy API lookup.
        static ENV: std::sync::OnceLock<Option<ort::environment::Environment>> =
            std::sync::OnceLock::new();
        let env = ENV
            .get_or_init(|| {
                #[cfg(windows)]
                let init = ort::init_from(
                    std::env::current_exe()
                        .ok()?
                        .with_file_name("onnxruntime.dll"),
                )
                .ok()?;
                #[cfg(not(windows))]
                let init = ort::init();
                init.build().ok()
            })
            .as_ref()
            .ok_or(VisionError::InvalidInput)?;
        let builder = ort::session::Session::builder(env).map_err(|_| VisionError::InvalidInput)?;
        #[cfg(all(windows, feature = "directml"))]
        let builder = builder
            .with_parallel_execution(false)
            .map_err(|_| VisionError::InvalidInput)?
            .with_memory_pattern(false)
            .map_err(|_| VisionError::InvalidInput)?
            .with_execution_providers([ort::ep::DirectML::default()
                .with_performance_preference(
                    ort::ep::directml::PerformancePreference::HighPerformance,
                )
                .build()
                .error_on_failure()])
            .map_err(|_| VisionError::InvalidInput)?;
        let mut builder = builder;
        let mut session = builder
            .commit_from_file(&self.model_path)
            .map_err(|_| VisionError::InvalidInput)?;

        let input_val = ort::value::Tensor::from_array(([1usize, 3, s, s], tensor))
            .map_err(|_| VisionError::InvalidInput)?;
        let outputs = session
            .run(ort::inputs![input_val])
            .map_err(|_| VisionError::NoSubject)?;

        if outputs.len() == 0 {
            return Err(VisionError::NoSubject);
        }
        let (_, raw_out) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|_| VisionError::NoSubject)?;

        // Convert predicted matte to RGBA scratch buffer and resize back to (width, height)
        let mut matte_rgba = vec![0u8; plane * 4];
        if raw_out.len() != plane || raw_out.iter().any(|v| !v.is_finite()) {
            return Err(VisionError::InvalidInput);
        }
        for (dst, &val) in matte_rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(raw_out.iter().take(plane))
        {
            let v = (val.clamp(0.0, 1.0) * 255.0).round() as u8;
            *dst = [v, v, v, 255];
        }
        let full_rgba =
            resize_rgba_bilinear(&matte_rgba, self.input_size, self.input_size, width, height);
        Ok(full_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| px[0])
            .collect())
    }
}

/// Auto-dispatches to ONNX Runtime when compiled with `--features onnx` and `model_path` exists,
/// falling back seamlessly to `SaliencyBackend` otherwise.
pub fn select_subject_with_model(
    rgba: &[u8],
    width: u32,
    height: u32,
    settings: &VisionSettings,
    model_path: Option<&std::path::Path>,
) -> Result<Vec<u8>, VisionError> {
    #[cfg(feature = "onnx")]
    if let Some(path) = model_path {
        if path.exists() {
            if let Ok(raw) =
                OnnxBackend::new(path, 512).detect_raw_mask(rgba, width, height, settings)
            {
                return Ok(refine_matte(&raw, width, height, settings));
            }
        }
    }
    let _ = model_path;
    select_subject(rgba, width, height, settings)
}

/// Selects the foreground subject using the preferred (or best installed) ONNX model when
/// compiled with `--features onnx`, otherwise falling back transparently to `SaliencyBackend`.
pub fn select_subject_auto(
    rgba: &[u8],
    width: u32,
    height: u32,
    settings: &VisionSettings,
    preferred_model_id: Option<&str>,
) -> Result<Vec<u8>, VisionError> {
    select_subject_report(rgba, width, height, settings, preferred_model_id).map(|(mask, _)| mask)
}

/// The provider describes session registration, not per-operator placement.
#[derive(Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VisionProvider {
    Saliency = 0,
    Onnx = 1,
    DirectMl = 2,
    SaliencyFallback = 3,
}

pub fn select_subject_report(
    rgba: &[u8],
    width: u32,
    height: u32,
    settings: &VisionSettings,
    preferred_model_id: Option<&str>,
) -> Result<(Vec<u8>, VisionProvider), VisionError> {
    let area = u64::from(width) * u64::from(height);
    if !(1..=100_000_000).contains(&area) || rgba.len() as u64 != area * 4 {
        return Err(VisionError::InvalidInput);
    }
    let installed = resolve_installed_model(preferred_model_id, None);
    #[cfg(feature = "onnx")]
    if let Some((spec, path)) = &installed {
        if let Ok(raw) =
            OnnxBackend::new(path, spec.input_size).detect_raw_mask(rgba, width, height, settings)
        {
            let provider = if cfg!(all(windows, feature = "directml")) {
                VisionProvider::DirectMl
            } else {
                VisionProvider::Onnx
            };
            return Ok((refine_matte(&raw, width, height, settings), provider));
        }
    }
    let fallback = installed.is_some()
        || !matches!(
            preferred_model_id,
            None | Some("saliency" | "builtin" | "auto")
        );
    let provider = if fallback {
        VisionProvider::SaliencyFallback
    } else {
        VisionProvider::Saliency
    };
    Ok((select_subject(rgba, width, height, settings)?, provider))
}

/// Removes the background in-place using the preferred (or best installed) ONNX model,
/// falling back to `SaliencyBackend`.
pub fn remove_background_auto(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    settings: &VisionSettings,
    preferred_model_id: Option<&str>,
) -> Result<Vec<u8>, VisionError> {
    let matte = select_subject_auto(rgba, width, height, settings, preferred_model_id)?;
    rgba.par_chunks_exact_mut(4)
        .zip(matte.par_iter())
        .for_each(|(px, &m)| {
            px[3] = ((px[3] as u32 * m as u32) / 255) as u8;
        });
    Ok(matte)
}
