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
pub const GIF_BUILD_COMP_VERSION: u32 = 27;
pub const DEFAULT_SAVE_VERSION: u32 = 9;
pub const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LAYERS: usize = 10_000;

/// Returns true for every manifest version accepted by macOS Compositor (1–25 and 27).
pub fn is_supported_version(version: u32) -> bool {
    (MIN_COMP_VERSION..=MAX_COMP_VERSION).contains(&version) || version == GIF_BUILD_COMP_VERSION
}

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CompLayerTransform {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 2]>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampling: Option<String>,
}

impl CompLayerTransform {
    /// Returns `[x, y]` from canonical macOS `origin` or legacy `x`/`y`.
    pub fn resolved_origin(&self) -> [f64; 2] {
        self.origin.unwrap_or([self.x, self.y])
    }

    /// Returns `[width, height]` from canonical macOS `size` or legacy `width`/`height`.
    pub fn resolved_size(&self) -> [f64; 2] {
        self.size.unwrap_or([self.width, self.height])
    }

    /// Returns a copy with canonical macOS `origin`/`size`/`sampling` synchronized with `x`/`y`/`width`/`height`.
    pub fn canonicalized(&self) -> Self {
        let origin = self.resolved_origin();
        let size = self.resolved_size();
        Self {
            origin: Some(origin),
            size: Some(size),
            x: origin[0],
            y: origin[1],
            width: size[0],
            height: size[1],
            rotation: self.rotation,
            flip_x: self.flip_x,
            flip_y: self.flip_y,
            sampling: Some(
                self.sampling
                    .clone()
                    .unwrap_or_else(|| "High quality".to_string()),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CompLayerRecord {
    #[serde(rename = "id", alias = "uuid")]
    pub uuid: String,
    pub name: String,
    #[serde(rename = "isVisible", alias = "visible", default = "default_true")]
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
    /// Preserves any unrecognized macOS/future fields across load -> save round-trips.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, Value>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CompManifest {
    pub format: String,
    pub version: u32,
    #[serde(rename = "colorSpace", default = "default_color_space")]
    pub color_space: String,
    #[serde(rename = "documentID", alias = "uuid", default)]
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
        rename = "activeLayerID",
        alias = "activeLayerUUID",
        skip_serializing_if = "Option::is_none"
    )]
    pub active_layer_uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guides: Option<Vec<CompGuide>>,
    #[serde(default)]
    pub layers: Vec<CompLayerRecord>,
    /// Preserves unrecognized top-level manifest keys so round-trips never silently drop metadata.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, Value>,
}

/// Reads a manifest, accepting files that carry a field under both its macOS name and its old
/// Windows alias (earlier Windows builds wrote both). The macOS name wins; serde alone would
/// refuse the pair as a duplicate field.
fn parse_manifest(content: &str) -> Result<CompManifest, FormatError> {
    fn drop_aliases(object: &mut Value, pairs: &[(&str, &str)]) {
        if let Some(map) = object.as_object_mut() {
            for (name, alias) in pairs {
                if map.contains_key(*name) {
                    map.remove(*alias);
                }
            }
        }
    }
    let mut value: Value = serde_json::from_str(content)?;
    drop_aliases(
        &mut value,
        &[("documentID", "uuid"), ("activeLayerID", "activeLayerUUID")],
    );
    if let Some(layers) = value.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in layers {
            drop_aliases(
                layer,
                &[
                    ("id", "uuid"),
                    ("isVisible", "visible"),
                    ("parentID", "parentId"),
                    ("maskSourceID", "maskSourceId"),
                ],
            );
        }
    }
    Ok(serde_json::from_value(value)?)
}

impl CompManifest {
    pub fn canvas_dimensions(&self) -> Option<(u32, u32)> {
        if let (Some(w), Some(h)) = (self.width, self.height) {
            Some((w, h))
        } else {
            self.dimensions.as_ref().map(|d| (d.width, d.height))
        }
    }

    /// Returns true if the manifest or any layer carries unrecognized keys or EXR assets that
    /// this build cannot fully re-author, signalling the UI to guard against destructive overwrites.
    pub fn has_unknown_metadata(&self) -> bool {
        if !self.extra.is_empty() {
            return true;
        }
        self.layers.iter().any(|l| {
            !l.extra.is_empty()
                || l.image_file
                    .as_deref()
                    .is_some_and(|f| f.to_ascii_lowercase().ends_with(".exr"))
        })
    }

    /// Returns a normalized copy with canonical macOS Swift top-level `width`/`height`
    /// and per-layer `transform.origin`/`transform.size` populated.
    pub fn canonicalized(&self) -> Self {
        let mut out = self.clone();
        if let Some((w, h)) = self.canvas_dimensions() {
            out.width = Some(w);
            out.height = Some(h);
            out.dimensions = Some(CompDimensions {
                width: w,
                height: h,
            });
        }
        for layer in &mut out.layers {
            if let Some(t) = &layer.transform {
                layer.transform = Some(t.canonicalized());
            }
        }
        out
    }

    pub fn validate(&self) -> Result<(), FormatError> {
        if self.format != COMP_FORMAT_ID {
            return Err(FormatError::InvalidFormat(self.format.clone()));
        }
        if !is_supported_version(self.version) {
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

/// `.DS_Store` and `._name` files a Mac leaves in folders.
fn is_hidden(name: &str) -> bool {
    name.rsplit('/').next().is_some_and(|n| n.starts_with('.'))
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
        let canonical = doc.manifest.canonicalized();
        canonical.validate()?;

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

            zip.start_file("manifest.json", options)?;
            let json_bytes = serde_json::to_vec_pretty(&canonical)?;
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
                // The Mac rejects a mask that isn't plain 8-bit gray
                let gray = canonical
                    .layers
                    .iter()
                    .any(|l| l.mask_file.as_deref() == Some(name.as_str()))
                    .then(|| crate::raster::mask_to_gray_png(&doc.assets[name]).ok())
                    .flatten();
                zip.write_all(gray.as_deref().unwrap_or(&doc.assets[name]))?;
            }

            zip.finish()?;
        }

        Ok(cursor.into_inner())
    }

    /// Writes the `.comp` archive to a unique sibling temp file, fsyncs, verifies by
    /// decoding the written file back, and atomically replaces `path` without risking
    /// truncation of an existing project.
    pub fn save(path: impl AsRef<Path>, doc: &CompDocument) -> Result<(), FormatError> {
        let bytes = Self::save_to_bytes(doc)?;
        let path = path.as_ref();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project.comp");
        let tmp_path = path.with_file_name(format!(".{file_name}.{pid}.{stamp}.tmp"));

        let write_result = (|| -> Result<(), FormatError> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }

        // Verify the staged archive before touching the live project file.
        if let Err(err) = Self::load(&tmp_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }

        // Atomic replace; handle Windows where rename over an existing file returns AlreadyExists.
        match std::fs::rename(&tmp_path, path) {
            Ok(()) => Ok(()),
            Err(err) if path.exists() => {
                let bak_path = path.with_file_name(format!(".{file_name}.{pid}.{stamp}.bak"));
                if let Err(bak_err) = std::fs::rename(path, &bak_path) {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(FormatError::Io(bak_err));
                }
                match std::fs::rename(&tmp_path, path) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&bak_path);
                        Ok(())
                    }
                    Err(replace_err) => {
                        let _ = std::fs::rename(&bak_path, path);
                        let _ = std::fs::remove_file(&tmp_path);
                        Err(FormatError::Io(if replace_err.raw_os_error().is_some() {
                            replace_err
                        } else {
                            err
                        }))
                    }
                }
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                Err(FormatError::Io(err))
            }
        }
    }

    pub fn load_from_bytes(bytes: &[u8]) -> Result<CompDocument, FormatError> {
        Self::load_from_archive(bytes, "")
    }

    /// A ZIP holding the Mac's project folder, as Finder's Compress makes it. Returns its name too.
    pub fn load_packed_folder(bytes: &[u8]) -> Result<(CompDocument, Option<String>), FormatError> {
        let archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        let mut folders: Vec<String> = archive
            .file_names()
            .filter_map(|name| name.strip_suffix("manifest.json"))
            // Finder adds a copy of the tree with file attributes
            .filter(|dir| !dir.starts_with("__MACOSX/") && (dir.is_empty() || dir.ends_with('/')))
            .map(String::from)
            .collect();
        folders.sort();
        match folders.as_slice() {
            [] => Err(FormatError::Validation(
                "There is no Compositor project in this ZIP".into(),
            )),
            [folder] => {
                let name = folder.trim_end_matches('/').rsplit('/').next();
                let name = name.filter(|n| !n.is_empty()).map(String::from);
                Ok((Self::load_from_archive(bytes, folder)?, name))
            }
            _ => Err(FormatError::Validation(
                "There are several projects in this ZIP. Unpack it and open one of them".into(),
            )),
        }
    }

    fn load_from_archive(bytes: &[u8], folder: &str) -> Result<CompDocument, FormatError> {
        let cursor = Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(cursor)?;

        let manifest: CompManifest = {
            let mut manifest_file = archive.by_name(&format!("{folder}manifest.json"))?;
            if manifest_file.size() as usize > MAX_MANIFEST_BYTES {
                return Err(FormatError::Validation(
                    "manifest.json exceeds 4 MiB limit".into(),
                ));
            }
            let mut content = String::new();
            manifest_file.read_to_string(&mut content)?;
            parse_manifest(&content)?
        };
        manifest.validate()?;

        let mut assets = HashMap::new();
        let mut remaining = 1024 * 1024 * 1024u64;
        for i in 0..archive.len() {
            let entry = archive.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let Some(name) = entry.name().strip_prefix(folder).map(String::from) else {
                continue;
            };
            if name == "manifest.json" || name.starts_with("QuickLook/") || is_hidden(&name) {
                continue;
            }
            let key = name.strip_prefix("images/").unwrap_or(&name).to_string();
            validate_asset_filename(&key)?;
            if entry.size() > remaining || assets.contains_key(&key) {
                return Err(FormatError::Validation("Invalid asset".into()));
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

    /// Loads either a ZIP-archived `.comp` file or a macOS directory-package `.comp`.
    pub fn load(path: impl AsRef<Path>) -> Result<CompDocument, FormatError> {
        let path = path.as_ref();
        if path.is_dir() {
            return Self::load_from_directory(path);
        }
        let bytes = std::fs::read(path)?;
        Self::load_from_bytes(&bytes)
    }

    fn load_from_directory(dir: &Path) -> Result<CompDocument, FormatError> {
        let manifest_path = dir.join("manifest.json");
        if !manifest_path.is_file() {
            return Err(FormatError::Validation(
                "This folder is not a Compositor project".into(),
            ));
        }
        let meta = std::fs::metadata(&manifest_path)?;
        if meta.len() as usize > MAX_MANIFEST_BYTES {
            return Err(FormatError::Validation(
                "manifest.json exceeds 4 MiB limit".into(),
            ));
        }
        let content = std::fs::read_to_string(&manifest_path)?;
        let manifest = parse_manifest(&content)?;
        manifest.validate()?;

        let mut assets = HashMap::new();
        let mut remaining = 1024 * 1024 * 1024u64;
        let images_dir = dir.join("images");
        if images_dir.is_dir() {
            for entry in std::fs::read_dir(&images_dir)? {
                let entry = entry?;
                let file_type = entry.file_type()?;
                if !file_type.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_hidden(&name) {
                    continue;
                }
                validate_asset_filename(&name)?;
                let len = entry.metadata()?.len();
                if len > remaining || assets.contains_key(&name) {
                    return Err(FormatError::Validation("Invalid asset".into()));
                }
                let data = std::fs::read(entry.path())?;
                if data.len() as u64 > remaining {
                    return Err(FormatError::Validation("Asset budget exceeded".into()));
                }
                remaining -= data.len() as u64;
                assets.insert(name, data);
            }
        }
        Ok(CompDocument { manifest, assets })
    }
}
