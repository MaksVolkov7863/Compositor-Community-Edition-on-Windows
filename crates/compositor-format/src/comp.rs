use compositor_core::MAX_CANVAS_SIDE;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use thiserror::Error;
use zip::write::SimpleFileOptions;

pub const COMP_FORMAT_ID: &str = "com.compositor.project";
pub const MIN_COMP_VERSION: u32 = 1;
pub const MAX_COMP_VERSION: u32 = 25;
pub const DEFAULT_SAVE_VERSION: u32 = 9;
pub const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LAYERS: usize = 10_000;

#[derive(Error, Debug)]
pub enum FormatError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ZIP error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Image codec error: {0}")]
    Image(#[from] image::ImageError),
    #[error("Invalid project format: {0}")]
    InvalidFormat(String),
    #[error("Unsupported version: {0}")]
    UnsupportedVersion(u32),
    #[error("Validation error: {0}")]
    Validation(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompDimensions {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompGuide {
    #[serde(default)]
    pub id: Option<String>,
    pub axis: String,
    pub position: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompLayerTransform {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub rotation: f64,
    #[serde(rename = "flipX", default)]
    pub flip_x: bool,
    #[serde(rename = "flipY", default)]
    pub flip_y: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompLayerRecord {
    #[serde(alias = "id")]
    pub uuid: String,
    pub name: String,
    #[serde(alias = "isVisible", default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(rename = "blendMode", default = "default_blend_mode")]
    pub blend_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform: Option<CompLayerTransform>,
    #[serde(rename = "isGroup", skip_serializing_if = "Option::is_none")]
    pub is_group: Option<bool>,
    #[serde(
        rename = "parentID",
        alias = "parentId",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_id: Option<String>,
    #[serde(
        rename = "maskSourceID",
        alias = "maskSourceId",
        skip_serializing_if = "Option::is_none"
    )]
    pub mask_source_id: Option<String>,
    #[serde(rename = "imageFile", skip_serializing_if = "Option::is_none")]
    pub image_file: Option<String>,
    #[serde(rename = "maskFile", skip_serializing_if = "Option::is_none")]
    pub mask_file: Option<String>,
    #[serde(rename = "maskEnabled", skip_serializing_if = "Option::is_none")]
    pub mask_enabled: Option<bool>,
    #[serde(rename = "maskLinked", skip_serializing_if = "Option::is_none")]
    pub mask_linked: Option<bool>,
    #[serde(rename = "maskPlacement", skip_serializing_if = "Option::is_none")]
    pub mask_placement: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adjustment: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<Value>,
    #[serde(
        rename = "filterLayerSettings",
        skip_serializing_if = "Option::is_none"
    )]
    pub filter_layer_settings: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gif: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie: Option<Value>,
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> f64 {
    1.0
}

fn default_blend_mode() -> String {
    "Normal".to_string()
}

fn default_color_space() -> String {
    "sRGB".to_string()
}

fn default_resolution() -> f64 {
    72.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompManifest {
    pub format: String,
    pub version: u32,
    #[serde(rename = "colorSpace", default = "default_color_space")]
    pub color_space: String,
    #[serde(alias = "documentID", default)]
    pub uuid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<CompDimensions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default = "default_resolution")]
    pub resolution: f64,
    #[serde(
        rename = "activeLayerUUID",
        alias = "activeLayerID",
        skip_serializing_if = "Option::is_none"
    )]
    pub active_layer_uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guides: Option<Vec<CompGuide>>,
    #[serde(default)]
    pub layers: Vec<CompLayerRecord>,
}

impl CompManifest {
    pub fn canvas_dimensions(&self) -> Option<(u32, u32)> {
        if let Some(d) = &self.dimensions {
            Some((d.width, d.height))
        } else {
            Some((self.width?, self.height?))
        }
    }

    pub fn validate(&self) -> Result<(), FormatError> {
        if self.format != COMP_FORMAT_ID {
            return Err(FormatError::InvalidFormat(self.format.clone()));
        }
        if self.version < MIN_COMP_VERSION || self.version > MAX_COMP_VERSION {
            return Err(FormatError::UnsupportedVersion(self.version));
        }
        let (w, h) = self
            .canvas_dimensions()
            .ok_or_else(|| FormatError::Validation("Missing canvas dimensions".into()))?;
        if w == 0 || h == 0 || w > MAX_CANVAS_SIDE || h > MAX_CANVAS_SIDE {
            return Err(FormatError::Validation(format!(
                "Canvas dimensions {w}x{h} out of allowed bounds 1..={MAX_CANVAS_SIDE}"
            )));
        }
        if self.layers.len() > MAX_LAYERS {
            return Err(FormatError::Validation(format!(
                "Layer count {} exceeds limit {MAX_LAYERS}",
                self.layers.len()
            )));
        }

        let mut layer_ids = HashSet::with_capacity(self.layers.len());
        let mut parent_map: HashMap<&str, &str> = HashMap::new();
        let mut clip_map: HashMap<&str, &str> = HashMap::new();

        for layer in &self.layers {
            if !layer_ids.insert(layer.uuid.as_str()) {
                return Err(FormatError::Validation(format!(
                    "Duplicate layer UUID: {}",
                    layer.uuid
                )));
            }
            if let Some(file) = &layer.image_file {
                validate_asset_filename(file)?;
            }
            if let Some(file) = &layer.mask_file {
                validate_asset_filename(file)?;
            }
            if let Some(parent) = &layer.parent_id {
                parent_map.insert(layer.uuid.as_str(), parent.as_str());
            }
            if let Some(src) = &layer.mask_source_id {
                if src == &layer.uuid {
                    return Err(FormatError::Validation(format!(
                        "Layer {} cannot clip to itself",
                        layer.uuid
                    )));
                }
                clip_map.insert(layer.uuid.as_str(), src.as_str());
            }
        }

        // Detect cycles in parent hierarchy (max depth 64 per project-format.md)
        for &id in parent_map.keys() {
            let mut cur = id;
            let mut depth = 0usize;
            while let Some(&next) = parent_map.get(cur) {
                depth += 1;
                if depth > 64 {
                    return Err(FormatError::Validation(
                        "Group nesting exceeds 64 levels or contains a cycle".into(),
                    ));
                }
                if !layer_ids.contains(next) {
                    return Err(FormatError::Validation(format!(
                        "Missing parent group: {next}"
                    )));
                }
                cur = next;
            }
        }

        // Detect cycles in clipping mask chains (max 256 per project-format.md)
        for &id in clip_map.keys() {
            let mut cur = id;
            let mut depth = 0usize;
            while let Some(&next) = clip_map.get(cur) {
                depth += 1;
                if depth > 256 {
                    return Err(FormatError::Validation(
                        "Clipping mask chain exceeds 256 nodes or contains a cycle".into(),
                    ));
                }
                if !layer_ids.contains(next) {
                    return Err(FormatError::Validation(format!(
                        "Missing clipping mask source: {next}"
                    )));
                }
                cur = next;
            }
        }

        Ok(())
    }
}

fn validate_asset_filename(name: &str) -> Result<(), FormatError> {
    if name.is_empty()
        || name.contains("..")
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\\')
    {
        return Err(FormatError::Validation(format!(
            "Unsafe asset filename: {name}"
        )));
    }
    Ok(())
}

/// Complete in-memory `.comp` package with manifest and raw PNG assets (`images/<name>`).
#[derive(Debug, Clone)]
pub struct CompDocument {
    pub manifest: CompManifest,
    /// Map of asset filename (e.g. `<uuid>.png`, `<uuid>.mask.png`) to raw PNG bytes.
    pub assets: HashMap<String, Vec<u8>>,
}

pub struct CompPackage;

impl CompPackage {
    pub const CURRENT_VERSION: u32 = DEFAULT_SAVE_VERSION;

    pub fn save_to_bytes(doc: &CompDocument) -> Result<Vec<u8>, FormatError> {
        doc.manifest.validate()?;

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

            zip.start_file("manifest.json", options)?;
            let json_bytes = serde_json::to_vec_pretty(&doc.manifest)?;
            if json_bytes.len() > MAX_MANIFEST_BYTES {
                return Err(FormatError::Validation("Manifest too large".into()));
            }
            let mut remaining = 1024 * 1024 * 1024usize;
            for asset in doc.assets.values() {
                remaining = remaining
                    .checked_sub(asset.len())
                    .ok_or_else(|| FormatError::Validation("Asset budget exceeded".into()))?;
            }
            zip.write_all(&json_bytes)?;

            let mut asset_names: Vec<&String> = doc.assets.keys().collect();
            asset_names.sort();
            for name in asset_names {
                validate_asset_filename(name)?;
                let entry_path = if name.starts_with("images/") {
                    name.clone()
                } else {
                    format!("images/{name}")
                };
                zip.start_file(entry_path, options)?;
                zip.write_all(&doc.assets[name])?;
            }

            zip.finish()?;
        }

        Ok(cursor.into_inner())
    }

    pub fn save(path: impl AsRef<Path>, doc: &CompDocument) -> Result<(), FormatError> {
        let bytes = Self::save_to_bytes(doc)?;
        let path = path.as_ref();
        // Atomic write via sibling temp file when possible
        let tmp_path = path.with_extension("comp.tmp");
        {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn load_from_bytes(bytes: &[u8]) -> Result<CompDocument, FormatError> {
        let cursor = Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(cursor)?;

        let manifest: CompManifest = {
            let mut manifest_file = archive.by_name("manifest.json")?;
            if manifest_file.size() as usize > MAX_MANIFEST_BYTES {
                return Err(FormatError::Validation(
                    "manifest.json exceeds 4 MiB limit".into(),
                ));
            }
            let mut content = String::new();
            manifest_file.read_to_string(&mut content)?;
            serde_json::from_str(&content)?
        };
        manifest.validate()?;

        let mut assets = HashMap::new();
        let mut remaining = 1024 * 1024 * 1024u64;
        for i in 0..archive.len() {
            let entry = archive.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_string();
            if name == "manifest.json" {
                continue;
            }
            let key = name.strip_prefix("images/").unwrap_or(&name).to_string();
            validate_asset_filename(&key)?;
            if entry.size() > remaining || assets.contains_key(&key) {
                return Err(FormatError::Validation("Invalid asset budget or key".into()));
            }
            let mut buf = Vec::new();
            entry.take(remaining + 1).read_to_end(&mut buf)?;
            if buf.len() as u64 > remaining {
                return Err(FormatError::Validation("Asset budget exceeded".into()));
            }
            remaining -= buf.len() as u64;
            assets.insert(key, buf);
        }

        Ok(CompDocument { manifest, assets })
    }

    pub fn load(path: impl AsRef<Path>) -> Result<CompDocument, FormatError> {
        let bytes = std::fs::read(path)?;
        Self::load_from_bytes(&bytes)
    }
}
