//! Model catalog, local cache management, and atomic auto-download for neural
//! ONNX background removal models (`U²-Net Lite`, `U²-Net Full`, `BRIA RMBG-1.4`).

use crate::VisionError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisionModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub filename: &'static str,
    pub download_url: &'static str,
    pub approx_mb: u32,
    pub input_size: u32,
}

/// Built-in catalog of supported ONNX matting/segmentation models.
pub const VISION_MODEL_CATALOG: &[VisionModelSpec] = &[
    VisionModelSpec {
        id: "u2netp",
        name: "U²-Net Lite",
        description: "Fast lightweight neural cutout model (~4.7 MB)",
        filename: "u2netp.onnx",
        download_url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx",
        approx_mb: 5,
        input_size: 320,
    },
    VisionModelSpec {
        id: "rmbg-1.4",
        name: "BRIA RMBG-1.4",
        description: "Studio-grade foreground & hair matting model (~176 MB)",
        filename: "rmbg-1.4.onnx",
        download_url: "https://huggingface.co/briaai/RMBG-1.4/resolve/main/onnx/model.onnx",
        approx_mb: 176,
        input_size: 1024,
    },
    VisionModelSpec {
        id: "u2net",
        name: "U²-Net Full",
        description: "High-accuracy general subject segmentation (~176 MB)",
        filename: "u2net.onnx",
        download_url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2net.onnx",
        approx_mb: 176,
        input_size: 320,
    },
    VisionModelSpec {
        id: "depth-anything-v2-small",
        name: "Depth Anything V2 Small",
        description: "Monocular depth estimation for Volumetric Light depth fog (~98 MB, Apache-2.0)",
        filename: "depth-anything-v2-small.onnx",
        download_url: "https://huggingface.co/onnx-community/depth-anything-v2-small/resolve/main/onnx/model.onnx",
        approx_mb: 98,
        input_size: 518,
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionModelStatus {
    pub id: String,
    pub name: String,
    pub description: String,
    pub filename: String,
    pub download_url: String,
    pub approx_mb: u32,
    pub input_size: u32,
    pub installed: bool,
    pub size_bytes: u64,
    pub local_path: String,
    pub onnx_runtime_compiled: bool,
}

/// Returns whether this build includes the optional ONNX Runtime backend (`--features onnx`).
pub const fn is_onnx_compiled() -> bool {
    cfg!(feature = "onnx")
}

/// Resolves the local directory where downloaded ONNX vision models are cached.
pub fn default_models_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("COMPOSITOR_MODELS_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    #[cfg(target_os = "windows")]
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        if !local_app_data.trim().is_empty() {
            return PathBuf::from(local_app_data)
                .join("Compositor")
                .join("models");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("compositor").join("models");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("compositor")
                .join("models");
        }
    }
    std::env::temp_dir().join("compositor-models")
}

pub fn find_model_spec(model_id: &str) -> Option<&'static VisionModelSpec> {
    VISION_MODEL_CATALOG.iter().find(|m| m.id == model_id)
}

fn status_for_spec(spec: &VisionModelSpec, dir: &Path) -> VisionModelStatus {
    let path = dir.join(spec.filename);
    let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let installed = path.is_file() && size_bytes > 1024;
    VisionModelStatus {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        description: spec.description.to_string(),
        filename: spec.filename.to_string(),
        download_url: spec.download_url.to_string(),
        approx_mb: spec.approx_mb,
        input_size: spec.input_size,
        installed,
        size_bytes,
        local_path: path.to_string_lossy().to_string(),
        onnx_runtime_compiled: is_onnx_compiled(),
    }
}

/// Lists all cataloged neural Vision models along with their local install status.
pub fn list_vision_models(base_dir: Option<&Path>) -> Vec<VisionModelStatus> {
    let dir = base_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_models_dir);
    VISION_MODEL_CATALOG
        .iter()
        .map(|spec| status_for_spec(spec, &dir))
        .collect()
}

/// Resolves the best available installed ONNX model matching `preferred_id` (or auto-selects
/// the highest-quality installed model: `rmbg-1.4` -> `u2net` -> `u2netp`).
pub fn resolve_installed_model(
    preferred_id: Option<&str>,
    base_dir: Option<&Path>,
) -> Option<(&'static VisionModelSpec, PathBuf)> {
    let dir = base_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_models_dir);

    if let Some(id) = preferred_id {
        if id == "saliency" || id == "builtin" {
            return None;
        }
        if let Some(spec) = find_model_spec(id) {
            let path = dir.join(spec.filename);
            if path.is_file() && std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 1024 {
                return Some((spec, path));
            }
        }
    }

    for id in ["rmbg-1.4", "u2net", "u2netp"] {
        if let Some(spec) = find_model_spec(id) {
            let path = dir.join(spec.filename);
            if path.is_file() && std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 1024 {
                return Some((spec, path));
            }
        }
    }
    None
}

/// Resolves an installed monocular depth model (`depth-anything-v2-small`) if present.
pub fn resolve_installed_depth_model(
    base_dir: Option<&Path>,
) -> Option<(&'static VisionModelSpec, PathBuf)> {
    let dir = base_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_models_dir);
    let spec = find_model_spec("depth-anything-v2-small")?;
    let path = dir.join(spec.filename);
    if path.is_file() && std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 1024 {
        Some((spec, path))
    } else {
        None
    }
}

/// Atomically downloads a model from the catalog into `base_dir` (or `default_models_dir()`)
/// using the OS-provided `curl` binary (built into Windows 10/11 and Linux).
pub fn download_vision_model(
    model_id: &str,
    base_dir: Option<&Path>,
) -> Result<VisionModelStatus, VisionError> {
    let spec = find_model_spec(model_id)
        .ok_or_else(|| VisionError::ModelError(format!("Unknown Vision model: {model_id}")))?;
    let dir = base_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_models_dir);
    std::fs::create_dir_all(&dir)
        .map_err(|e| VisionError::ModelError(format!("Cannot create models directory: {e}")))?;

    let final_path = dir.join(spec.filename);
    let part_path = dir.join(format!("{}.part", spec.filename));

    let curl_cmd = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };

    let output = Command::new(curl_cmd)
        .args(["-fL", "--retry", "2", "--silent", "--show-error", "-o"])
        .arg(&part_path)
        .arg(spec.download_url)
        .output()
        .map_err(|e| {
            VisionError::ModelError(format!(
                "Failed to launch {curl_cmd} to download model: {e}"
            ))
        })?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&part_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(VisionError::ModelError(format!(
            "Model download failed: {}",
            stderr.trim()
        )));
    }

    let size = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    if size <= 1024 {
        let _ = std::fs::remove_file(&part_path);
        return Err(VisionError::ModelError(
            "Downloaded model file is unexpectedly small or empty".into(),
        ));
    }

    std::fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        VisionError::ModelError(format!("Failed to finalize model file: {e}"))
    })?;

    Ok(status_for_spec(spec, &dir))
}

/// Deletes a locally cached model file if present.
pub fn delete_vision_model(model_id: &str, base_dir: Option<&Path>) -> Result<(), VisionError> {
    let spec = find_model_spec(model_id)
        .ok_or_else(|| VisionError::ModelError(format!("Unknown Vision model: {model_id}")))?;
    let dir = base_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_models_dir);
    let path = dir.join(spec.filename);
    if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|e| VisionError::ModelError(format!("Failed to delete model file: {e}")))?;
    }
    Ok(())
}
