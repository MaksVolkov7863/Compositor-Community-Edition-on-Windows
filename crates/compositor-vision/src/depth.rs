//! Monocular depth map estimation for Volumetric Light Depth Fog (`DepthModel.swift` parity).
//! Uses an optional installed `depth-anything-v2-small.onnx` model when compiled with `--features onnx`,
//! with a fast deterministic multi-cue CPU fallback (foreground saliency + focus gradient + perspective prior).

use crate::guided_matte::refine_guided_matte;
use crate::{SaliencyBackend, SegmentationBackend, VisionError, VisionSettings};

/// Estimates an 8-bit normalized depth map (`0 = far background`, `255 = near foreground`)
/// of length `width * height`. Returns `(depth_map, provider_label)`.
pub fn estimate_depth_map(
    rgba: &[u8],
    width: u32,
    height: u32,
    _preferred_model: Option<&str>,
) -> Result<(Vec<u8>, String), VisionError> {
    let w = width as usize;
    let h = height as usize;
    let n = w.saturating_mul(h);
    if w == 0 || h == 0 || rgba.len() < n * 4 {
        return Err(VisionError::InvalidInput);
    }

    #[cfg(feature = "onnx")]
    {
        if let Some((spec, path)) = crate::models::resolve_installed_depth_model(None) {
            if let Ok((map, provider)) = run_onnx_depth(&path, spec.input_size, rgba, width, height)
            {
                return Ok((map, provider));
            }
        }
    }

    // Fast deterministic CPU multi-cue depth prior:
    // 1) Foreground saliency (nearer subject)
    // 2) Local sharpness/gradient energy (in-focus regions are typically nearer)
    // 3) Ground-plane vertical perspective prior (lower frame slightly nearer than sky)
    let saliency = SaliencyBackend
        .detect_raw_mask(rgba, width, height, &VisionSettings::default())
        .unwrap_or_else(|_| vec![128u8; n]);

    let mut lum = vec![0.0f32; n];
    for (slot, px) in lum.iter_mut().zip(rgba.as_chunks::<4>().0.iter()) {
        *slot = (0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2]))
            / 255.0;
    }

    let mut raw = vec![0.0f32; n];
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    let h_denom = (h.saturating_sub(1)).max(1) as f32;

    for y in 0..h {
        let y_prior = (y as f32 / h_denom) * 0.25;
        let y_prev = y.saturating_sub(1);
        let y_next = (y + 1).min(h - 1);
        for x in 0..w {
            let i = y * w + x;
            let x_prev = x.saturating_sub(1);
            let x_next = (x + 1).min(w - 1);
            let gx = (lum[y * w + x_next] - lum[y * w + x_prev]).abs();
            let gy = (lum[y_next * w + x] - lum[y_prev * w + x]).abs();
            let edge_focus = (gx + gy).min(1.0);
            let sal = f32::from(saliency[i]) / 255.0;

            let v = sal * 0.60 + edge_focus * 0.15 + y_prior;
            raw[i] = v;
            if v < min_v {
                min_v = v;
            }
            if v > max_v {
                max_v = v;
            }
        }
    }

    let span = (max_v - min_v).max(1e-4);
    let mut coarse = vec![0u8; n];
    for (slot, &v) in coarse.iter_mut().zip(raw.iter()) {
        *slot = (((v - min_v) / span).clamp(0.0, 1.0) * 255.0).round() as u8;
    }

    let refined = refine_guided_matte(rgba, &coarse, width, height, 6, 0.01)?;
    Ok((refined, "CPU depth prior + GuidedMatte".to_string()))
}

#[cfg(feature = "onnx")]
fn run_onnx_depth(
    model_path: &std::path::Path,
    input_size: u32,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u8>, String), VisionError> {
    use ort::session::Session;
    use ort::value::Tensor;

    static DEPTH_ENV: std::sync::OnceLock<Option<ort::environment::Environment>> =
        std::sync::OnceLock::new();
    let env = DEPTH_ENV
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
        .ok_or_else(|| VisionError::ModelError("ONNX Runtime environment unavailable".into()))?;

    let builder = Session::builder(env).map_err(|e| VisionError::ModelError(e.to_string()))?;
    #[cfg(all(windows, feature = "directml"))]
    let (mut builder, provider) = (
        builder
            .with_parallel_execution(false)
            .map_err(|e| VisionError::ModelError(e.to_string()))?
            .with_memory_pattern(false)
            .map_err(|e| VisionError::ModelError(e.to_string()))?
            .with_execution_providers([ort::ep::DirectML::default()
                .with_performance_preference(
                    ort::ep::directml::PerformancePreference::HighPerformance,
                )
                .build()
                .error_on_failure()])
            .map_err(|e| VisionError::ModelError(e.to_string()))?,
        "DirectML session (Depth Anything V2)".to_string(),
    );
    #[cfg(not(all(windows, feature = "directml")))]
    let (mut builder, provider) = (builder, "ONNX CPU (Depth Anything V2)".to_string());

    let mut session = builder
        .commit_from_file(model_path)
        .map_err(|e| VisionError::ModelError(e.to_string()))?;

    let s = input_size as usize;
    let w = width as usize;
    let h = height as usize;
    let mut nchw = vec![0.0f32; 3 * s * s];
    let mean = [0.485f32, 0.456, 0.406];
    let std_v = [0.229f32, 0.224, 0.225];
    for y in 0..s {
        let sy = ((y as f32 + 0.5) * h as f32 / s as f32).floor() as usize;
        let sy = sy.min(h - 1);
        for x in 0..s {
            let sx = ((x as f32 + 0.5) * w as f32 / s as f32).floor() as usize;
            let sx = sx.min(w - 1);
            let o = (sy * w + sx) * 4;
            for c in 0..3 {
                let v = f32::from(rgba[o + c]) / 255.0;
                nchw[c * s * s + y * s + x] = (v - mean[c]) / std_v[c];
            }
        }
    }

    let tensor = Tensor::from_array(([1usize, 3, s, s], nchw))
        .map_err(|e| VisionError::ModelError(e.to_string()))?;
    let outputs = session
        .run(ort::inputs![tensor])
        .map_err(|e| VisionError::ModelError(e.to_string()))?;
    let (_, out_slice) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| VisionError::ModelError(e.to_string()))?;
    if out_slice.len() < s * s {
        return Err(VisionError::ModelError(
            "Unexpected depth tensor size".into(),
        ));
    }
    let slice = &out_slice[..s * s];
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for &v in slice {
        if v.is_finite() {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    let span = (max_v - min_v).max(1e-5);
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        let fy = (y as f32 + 0.5) * s as f32 / h as f32 - 0.5;
        let y0 = (fy.floor() as isize).clamp(0, s as isize - 1) as usize;
        let y1 = (y0 + 1).min(s - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        for x in 0..w {
            let fx = (x as f32 + 0.5) * s as f32 / w as f32 - 0.5;
            let x0 = (fx.floor() as isize).clamp(0, s as isize - 1) as usize;
            let x1 = (x0 + 1).min(s - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);
            let v00 = slice[y0 * s + x0];
            let v10 = slice[y0 * s + x1];
            let v01 = slice[y1 * s + x0];
            let v11 = slice[y1 * s + x1];
            let v = (v00 * (1.0 - wx) + v10 * wx) * (1.0 - wy) + (v01 * (1.0 - wx) + v11 * wx) * wy;
            out[y * w + x] = (((v - min_v) / span).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    Ok((out, provider))
}
