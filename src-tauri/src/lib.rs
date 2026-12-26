mod fonts;
mod raster_ipc;
mod recovery;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use compositor_core::{BlendMode, Point};
use compositor_format::{
    apply_soft_proof_rgba, decode_gif_frames, decode_image_file, decode_pdf_pages,
    decode_psd_layers, decode_raw_file, encode_gif_frames, encode_jpeg, encode_jpeg_cmyk,
    encode_pdf_cmyk, encode_png, encode_png16, encode_psd_layers, encode_tiff, encode_tiff16,
    encode_tiff_cmyk, encode_webp, export_movie_processed, extract_movie_frame, list_cmyk_profiles,
    probe_movie, probe_raw_file, read_psd, resolve_cmyk_profile_bytes, CmykProfileInfo,
    CompDocument, CompManifest, CompPackage, GifFrame, MovieCropRect, MovieExportOptions,
    PsdExportDocument, PsdExportLayer, RawDevelopSettings, RawPrepareQueue, RawProbeInfo,
    DEFAULT_PDF_IMPORT_DPI,
};
use compositor_render::{
    apply_add_noise, apply_auto_contrast, apply_auto_levels, apply_bloom_glow, apply_blur_brush,
    apply_camera_raw, apply_camera_raw_full, apply_clone_stamp, apply_color_overlay,
    apply_content_aware_fill, apply_dither, apply_drop_shadow, apply_exposure, apply_fill_opacity,
    apply_film_grain, apply_gaussian_blur, apply_gradient_map, apply_hue_saturation,
    apply_inner_glow, apply_inner_shadow, apply_lens_effects, apply_levels, apply_liquify_dab,
    apply_mesh_warp, apply_motion_blur, apply_outer_glow, apply_pen_stroke, apply_pencil_stroke,
    apply_pixelate, apply_progressive_blur, apply_reduce_noise, apply_retro_print, apply_rgb_split,
    apply_scanlines, apply_sharpen, apply_smudge_stroke, apply_spot_healing, apply_stroke,
    apply_tonal_contrast, apply_vignette, apply_volumetric_light,
    apply_volumetric_light_with_depth, blend_pixels, blend_with_selection_mask,
    calculate_trim_rect, invert, magic_wand_select, resize_rgba_bilinear, CameraRawSettings,
    ColorOverlayEffect, CurvesSettings, DistortWarp, DitherMethod, DitherPalette, GlowEffect,
    LensEffectsSettings, LiquifyMode, MaskBounds, MeshWarpGrid, ShadowEffect, StrokeEffect,
    StrokePoint, VolumetricLightSettings,
};
use compositor_vision::{
    delete_vision_model, download_vision_model, estimate_depth_map, list_vision_models,
    refine_guided_matte, remove_background_auto, select_object_at, select_subject_auto,
    ObjectSelectOptions, VisionModelStatus, VisionSettings,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

struct ProjectWatcherState {
    watcher: Mutex<Option<RecommendedWatcher>>,
    watched_path: Mutex<Option<PathBuf>>,
    internal_save: Arc<AtomicBool>,
}

impl Default for ProjectWatcherState {
    fn default() -> Self {
        Self {
            watcher: Mutex::new(None),
            watched_path: Mutex::new(None),
            internal_save: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// Holds the window open while the page asks about unsaved documents.
#[derive(Default)]
struct CloseGuardState {
    /// The page is listening for `close-requested`.
    active: AtomicBool,
    /// Requests made / requests the page has picked up.
    requested: std::sync::atomic::AtomicU64,
    seen: std::sync::atomic::AtomicU64,
}

impl CloseGuardState {
    /// Passes a close request to the page. Returns false when nobody is there to answer.
    fn hold(&self, window: &WebviewWindow) -> bool {
        if !self.active.load(Ordering::SeqCst) || window.emit("close-requested", ()).is_err() {
            return false;
        }
        let request = self.requested.fetch_add(1, Ordering::SeqCst) + 1;
        // A page that hangs must not make the window impossible to close
        let window = window.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            let state = window.state::<CloseGuardState>();
            if state.seen.load(Ordering::SeqCst) >= request
                || state.requested.load(Ordering::SeqCst) != request
            {
                return;
            }
            let answer = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("Compositor")
                .set_description(
                    "Compositor is not responding. Close it anyway? Unsaved changes will be lost.",
                )
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if answer == rfd::MessageDialogResult::Yes {
                let _ = window.destroy();
            }
        });
        true
    }
}

#[tauri::command]
fn window_guard_close(guard: State<'_, CloseGuardState>) {
    guard.active.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn window_close_seen(guard: State<'_, CloseGuardState>) {
    guard
        .seen
        .store(guard.requested.load(Ordering::SeqCst), Ordering::SeqCst);
}

#[tauri::command]
fn window_close_confirmed(window: WebviewWindow) -> Result<(), String> {
    // Everything was saved or knowingly discarded
    recovery::remove_own();
    window.destroy().map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn recovery_save(
    id: String,
    title: String,
    manifest: CompManifest,
    assets: HashMap<String, String>,
    file_path: Option<String>,
    written_here: Option<bool>,
) -> FsWriteResult {
    // Only a file the user chose may be offered for saving again after a crash
    let origin = recovery::Origin {
        file: file_path.filter(|p| picked(p)).map(PathBuf::from),
        written_here: written_here.unwrap_or(false),
    };
    let result = decode_assets(assets).and_then(|assets| {
        recovery::save(&id, &title, &origin, &CompDocument { manifest, assets })
    });
    FsWriteResult {
        success: result.is_ok(),
        path: None,
        error: result.err(),
    }
}

fn decode_assets(assets: HashMap<String, String>) -> Result<HashMap<String, Vec<u8>>, String> {
    assets
        .into_iter()
        .map(|(name, b64)| {
            let bytes = BASE64.decode(&b64);
            bytes
                .map(|b| (name.clone(), b))
                .map_err(|e| format!("Invalid base64 for asset {name}: {e}"))
        })
        .collect()
}

#[derive(Debug, Serialize)]
struct MacExportResult {
    success: bool,
    warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Writes the project as a ZIP with the folder the Mac version opens.
#[tauri::command(async)]
fn export_mac_project(
    file_path: String,
    name: String,
    manifest: CompManifest,
    assets: HashMap<String, String>,
) -> MacExportResult {
    let write = || -> Result<Vec<String>, String> {
        if !picked(&file_path) || !file_path.to_ascii_lowercase().ends_with(".zip") {
            return Err("Select this file in the application first".into());
        }
        let assets = decode_assets(assets)?;
        let doc = CompDocument { manifest, assets };
        let (bytes, warnings) =
            compositor_format::mac_project_zip(&doc, &name).map_err(|e| e.to_string())?;
        // Whole or not at all: an older export stays until the new one is complete
        let part = format!("{file_path}.{}.part", std::process::id());
        let done = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &file_path));
        if let Err(error) = done {
            let _ = std::fs::remove_file(&part);
            return Err(error.to_string());
        }
        Ok(warnings)
    };
    match write() {
        Ok(warnings) => MacExportResult {
            success: true,
            warnings,
            error: None,
        },
        Err(error) => MacExportResult {
            success: false,
            warnings: Vec::new(),
            error: Some(error),
        },
    }
}

#[tauri::command(async)]
fn recovery_list() -> Vec<recovery::Item> {
    recovery::list()
}

#[tauri::command(async)]
fn recovery_load(session: String, id: String) -> CompLoadResult {
    let loaded = recovery::load(&session, &id);
    if loaded.is_ok() {
        if let Some(file) = recovery::file_of(&session, &id) {
            remember_file(file);
        }
    }
    load_result(loaded)
}

#[tauri::command(async)]
fn recovery_discard(session: Option<String>, id: String) -> Result<(), String> {
    recovery::discard(session.as_deref(), &id)
}

struct MenuCheckItems {
    items: Mutex<HashMap<String, CheckMenuItem<tauri::Wry>>>,
}

impl Default for MenuCheckItems {
    fn default() -> Self {
        Self {
            items: Mutex::new(HashMap::new()),
        }
    }
}

#[derive(Default)]
struct VisionModelState {
    active_model_id: Mutex<Option<String>>,
}

#[derive(Default)]
struct RawQueueState(Arc<Mutex<RawPrepareQueue>>);

#[derive(Debug, Deserialize)]
pub struct FileFilterOption {
    pub name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct OpenDialogOptions {
    pub title: Option<String>,
    pub filters: Option<Vec<FileFilterOption>>,
    /// Choose a folder instead of a file.
    #[serde(default)]
    directory: bool,
}

#[derive(Debug, Serialize)]
pub struct OpenDialogResult {
    pub canceled: bool,
    #[serde(rename = "filePaths")]
    pub file_paths: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct SaveDialogOptions {
    pub title: Option<String>,
    #[serde(rename = "defaultPath")]
    pub default_path: Option<String>,
    pub filters: Option<Vec<FileFilterOption>>,
}

#[derive(Debug, Serialize)]
pub struct SaveDialogResult {
    pub canceled: bool,
    #[serde(rename = "filePath")]
    pub file_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FsReadResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FsWriteResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DecodedImageResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ExportTiffOptions {
    pub width: u32,
    pub height: u32,
    pub rgba_base64: String,
    #[serde(rename = "defaultPath")]
    pub default_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ExportTiffResult {
    pub success: bool,
    #[serde(default)]
    pub canceled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
pub struct MenuActionPayload {
    pub action: String,
    pub data: Option<serde_json::Value>,
}

#[tauri::command]
fn window_minimize(window: WebviewWindow) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn window_maximize(window: WebviewWindow) -> Result<(), String> {
    if window.is_maximized().unwrap_or(false) {
        window.unmaximize().map_err(|e| e.to_string())
    } else {
        window.maximize().map_err(|e| e.to_string())
    }
}

#[tauri::command]
fn window_close(window: WebviewWindow) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

static PICKED: std::sync::LazyLock<Mutex<std::collections::HashSet<PathBuf>>> =
    std::sync::LazyLock::new(Mutex::default);

fn remember_file(path: PathBuf) -> String {
    if let Ok(mut files) = PICKED.lock() {
        files.insert(path.clone());
    }
    path.to_string_lossy().to_string()
}

fn picked(path: &str) -> bool {
    PICKED
        .lock()
        .is_ok_and(|files| files.contains(std::path::Path::new(path)))
}

#[tauri::command]
fn dialog_open_file(options: Option<OpenDialogOptions>) -> OpenDialogResult {
    let mut dlg = rfd::FileDialog::new();
    let directory = options.as_ref().is_some_and(|o| o.directory);
    if let Some(opts) = options {
        if let Some(title) = opts.title {
            dlg = dlg.set_title(title);
        }
        if let Some(filters) = opts.filters {
            for f in filters {
                let ext_refs: Vec<&str> = f.extensions.iter().map(String::as_str).collect();
                dlg = dlg.add_filter(f.name, &ext_refs);
            }
        }
    } else {
        dlg = dlg
            .set_title("Open File")
            .add_filter(
                "All Supported Files",
                &[
                    "comp", "png", "jpg", "jpeg", "webp", "tif", "tiff", "heic", "heif", "psd",
                    "psb", "pdf", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "bmp",
                    "zip", "json",
                ],
            )
            // A project from a Mac is a folder; Windows lets you pick the manifest.json inside it
            .add_filter(
                "Compositor Projects (*.comp, zipped *.comp, manifest.json)",
                &["comp", "zip", "json"],
            )
            .add_filter(
                "Images & Documents (PNG, JPEG, WebP, TIFF, PSD, PDF, RAW)",
                &[
                    "png", "jpg", "jpeg", "webp", "tif", "tiff", "psd", "psb", "pdf", "dng", "cr2",
                    "cr3", "nef", "arw", "raf", "orf", "rw2", "bmp",
                ],
            );
    }

    let picked = if directory {
        dlg.pick_folder()
    } else {
        dlg.pick_file()
    };
    match picked {
        Some(path) => OpenDialogResult {
            canceled: false,
            file_paths: vec![remember_file(path)],
        },
        None => OpenDialogResult {
            canceled: true,
            file_paths: Vec::new(),
        },
    }
}

#[tauri::command]
fn dialog_save_file(options: Option<SaveDialogOptions>) -> SaveDialogResult {
    let mut dlg = rfd::FileDialog::new();
    if let Some(opts) = options {
        if let Some(title) = opts.title {
            dlg = dlg.set_title(title);
        }
        if let Some(default_path) = opts.default_path {
            dlg = dlg.set_file_name(default_path);
        }
        if let Some(filters) = opts.filters {
            for f in filters {
                let ext_refs: Vec<&str> = f.extensions.iter().map(String::as_str).collect();
                dlg = dlg.add_filter(f.name, &ext_refs);
            }
        }
    } else {
        dlg = dlg
            .set_title("Save File")
            .set_file_name("Untitled.comp")
            .add_filter("Compositor Project (*.comp)", &["comp"])
            .add_filter("PNG Image (*.png)", &["png"])
            .add_filter("JPEG Image (*.jpg)", &["jpg", "jpeg"]);
    }

    match dlg.save_file() {
        Some(path) => SaveDialogResult {
            canceled: false,
            file_path: Some(remember_file(path)),
        },
        None => SaveDialogResult {
            canceled: true,
            file_path: None,
        },
    }
}

#[tauri::command]
fn fs_read_file(file_path: String) -> FsReadResult {
    if !picked(&file_path) {
        return FsReadResult {
            success: false,
            data: None,
            path: None,
            error: Some("Select this file in the application first".into()),
        };
    }
    match std::fs::read(&file_path) {
        Ok(bytes) => FsReadResult {
            success: true,
            data: Some(BASE64.encode(&bytes)),
            path: Some(file_path),
            error: None,
        },
        Err(e) => FsReadResult {
            success: false,
            data: None,
            path: None,
            error: Some(e.to_string()),
        },
    }
}

/// Native Rust image decoding (TIFF, PSD, PSB, PNG, JPEG, WebP, BMP) via `compositor-format`.
#[tauri::command]
fn image_decode(file_path: String) -> DecodedImageResult {
    let path = PathBuf::from(&file_path);
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Image")
        .to_string();

    match decode_image_file(&path) {
        Ok(img) => DecodedImageResult {
            success: true,
            width: Some(img.width),
            height: Some(img.height),
            name: Some(name),
            format: Some(img.format),
            data: Some(BASE64.encode(&img.rgba)),
            error: None,
        },
        Err(e) => DecodedImageResult {
            success: false,
            width: None,
            height: None,
            name: None,
            format: None,
            data: None,
            error: Some(e.to_string()),
        },
    }
}

/// Native Rust TIFF export via `compositor-format`.
#[tauri::command]
fn image_export_tiff(options: ExportTiffOptions) -> ExportTiffResult {
    let default_name = options
        .default_path
        .unwrap_or_else(|| "Compositor_Export.tif".to_string());

    let Some(target_path) = rfd::FileDialog::new()
        .set_title("Export TIFF")
        .set_file_name(&default_name)
        .add_filter("TIFF Image (*.tif, *.tiff)", &["tif", "tiff"])
        .save_file()
    else {
        return ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        };
    };

    let rgba = match BASE64.decode(&options.rgba_base64) {
        Ok(b) => b,
        Err(e) => {
            return ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(format!("Invalid RGBA base64: {e}")),
            };
        }
    };

    match encode_tiff(&rgba, options.width, options.height) {
        Ok(tiff_bytes) => match std::fs::write(&target_path, tiff_bytes) {
            Ok(()) => ExportTiffResult {
                success: true,
                canceled: false,
                path: Some(target_path.to_string_lossy().to_string()),
                error: None,
            },
            Err(e) => ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(e.to_string()),
            },
        },
        Err(e) => ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        },
    }
}

/// Native Rust WebP export via `compositor-format`.
#[tauri::command]
fn image_export_webp(options: ExportTiffOptions) -> ExportTiffResult {
    let default_name = options
        .default_path
        .unwrap_or_else(|| "Compositor_Export.webp".to_string());

    let Some(target_path) = rfd::FileDialog::new()
        .set_title("Export WebP")
        .set_file_name(&default_name)
        .add_filter("WebP Image (*.webp)", &["webp"])
        .save_file()
    else {
        return ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        };
    };

    let rgba = match BASE64.decode(&options.rgba_base64) {
        Ok(b) => b,
        Err(e) => {
            return ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(format!("Invalid RGBA base64: {e}")),
            };
        }
    };

    match encode_webp(&rgba, options.width, options.height) {
        Ok(webp_bytes) => match std::fs::write(&target_path, webp_bytes) {
            Ok(()) => ExportTiffResult {
                success: true,
                canceled: false,
                path: Some(target_path.to_string_lossy().to_string()),
                error: None,
            },
            Err(e) => ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(e.to_string()),
            },
        },
        Err(e) => ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        },
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GifFramePayload {
    pub width: u32,
    pub height: u32,
    pub delay_ms: u32,
    pub rgba_base64: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GifDecodeResult {
    pub success: bool,
    pub width: u32,
    pub height: u32,
    pub loop_count: u16,
    pub frames: Vec<GifFramePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Decodes an animated GIF file into RGBA8 frames with per-frame delays.
#[tauri::command]
fn gif_decode_frames(file_path: String) -> GifDecodeResult {
    let bytes = match std::fs::read(&file_path) {
        Ok(b) => b,
        Err(e) => {
            return GifDecodeResult {
                success: false,
                width: 0,
                height: 0,
                loop_count: 0,
                frames: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };
    match decode_gif_frames(&bytes) {
        Ok(decoded) => GifDecodeResult {
            success: true,
            width: decoded.width,
            height: decoded.height,
            loop_count: decoded.loop_count,
            frames: decoded
                .frames
                .into_iter()
                .map(|f| GifFramePayload {
                    width: f.width,
                    height: f.height,
                    delay_ms: f.delay_ms,
                    rgba_base64: BASE64.encode(&f.rgba),
                })
                .collect(),
            error: None,
        },
        Err(e) => GifDecodeResult {
            success: false,
            width: 0,
            height: 0,
            loop_count: 0,
            frames: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GifExportFrameInput {
    pub delay_ms: u32,
    pub rgba_base64: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GifExportOptions {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub loop_count: u16,
    pub frames: Vec<GifExportFrameInput>,
    pub default_path: Option<String>,
}

/// Exports an animated GIF from RGBA8 frames via `compositor-format`.
#[tauri::command]
fn gif_export_frames(options: GifExportOptions) -> ExportTiffResult {
    let default_name = options
        .default_path
        .unwrap_or_else(|| "Compositor_Animation.gif".to_string());

    let Some(target_path) = rfd::FileDialog::new()
        .set_title("Export Animated GIF")
        .set_file_name(&default_name)
        .add_filter("Animated GIF (*.gif)", &["gif"])
        .save_file()
    else {
        return ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        };
    };

    let mut gif_frames = Vec::with_capacity(options.frames.len());
    for (idx, f) in options.frames.iter().enumerate() {
        match BASE64.decode(&f.rgba_base64) {
            Ok(rgba) => gif_frames.push(GifFrame {
                width: options.width,
                height: options.height,
                delay_ms: f.delay_ms,
                rgba,
            }),
            Err(e) => {
                return ExportTiffResult {
                    success: false,
                    canceled: false,
                    path: None,
                    error: Some(format!("Invalid RGBA base64 in frame {idx}: {e}")),
                };
            }
        }
    }

    match encode_gif_frames(
        options.width,
        options.height,
        &gif_frames,
        options.loop_count,
    ) {
        Ok(bytes) => match std::fs::write(&target_path, bytes) {
            Ok(()) => ExportTiffResult {
                success: true,
                canceled: false,
                path: Some(target_path.to_string_lossy().to_string()),
                error: None,
            },
            Err(e) => ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(e.to_string()),
            },
        },
        Err(e) => ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        },
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieProbeResult {
    pub success: bool,
    pub width: u32,
    pub height: u32,
    pub duration_sec: f64,
    pub fps: f64,
    pub codec_name: String,
    pub has_audio: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Probes video metadata (resolution, duration, fps, codec) via `ffprobe`.
#[tauri::command]
fn movie_probe(file_path: String) -> MovieProbeResult {
    match probe_movie(&file_path) {
        Ok(info) => MovieProbeResult {
            success: true,
            width: info.width,
            height: info.height,
            duration_sec: info.duration_sec,
            fps: info.fps,
            codec_name: info.codec_name,
            has_audio: info.has_audio,
            error: None,
        },
        Err(e) => MovieProbeResult {
            success: false,
            width: 0,
            height: 0,
            duration_sec: 0.0,
            fps: 0.0,
            codec_name: String::new(),
            has_audio: false,
            error: Some(e.to_string()),
        },
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieFrameResult {
    pub success: bool,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rgba_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Extracts a single video frame at `time_sec` into RGBA8 via `ffmpeg`.
#[tauri::command]
fn movie_extract_frame(
    file_path: String,
    time_sec: f64,
    target_width: Option<u32>,
    target_height: Option<u32>,
) -> MovieFrameResult {
    match extract_movie_frame(&file_path, time_sec, target_width, target_height) {
        Ok(frame) => MovieFrameResult {
            success: true,
            width: frame.width,
            height: frame.height,
            rgba_base64: Some(BASE64.encode(&frame.rgba)),
            error: None,
        },
        Err(e) => MovieFrameResult {
            success: false,
            width: 0,
            height: 0,
            rgba_base64: None,
            error: Some(e.to_string()),
        },
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieExportDialogOptions {
    pub source_path: String,
    #[serde(default)]
    pub trim_start_sec: f64,
    #[serde(default)]
    pub trim_end_sec: Option<f64>,
    #[serde(default)]
    pub crop_rect: Option<MovieCropRect>,
    #[serde(default)]
    pub resize_width: Option<u32>,
    #[serde(default)]
    pub resize_height: Option<u32>,
    #[serde(default)]
    pub muted: bool,
    pub default_path: Option<String>,
}

/// Exports a Movie layer with Crop/Resize/Trim applied via `ffmpeg`.
#[tauri::command]
fn movie_export_processed(options: MovieExportDialogOptions) -> ExportTiffResult {
    let default_name = options
        .default_path
        .unwrap_or_else(|| "Compositor_Movie.mp4".to_string());

    let Some(target_path) = rfd::FileDialog::new()
        .set_title("Export Movie Layer")
        .set_file_name(&default_name)
        .add_filter("MP4 Video (*.mp4)", &["mp4"])
        .add_filter("WebM Video (*.webm)", &["webm"])
        .save_file()
    else {
        return ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        };
    };

    let export_opts = MovieExportOptions {
        source_path: options.source_path,
        output_path: target_path.to_string_lossy().to_string(),
        trim_start_sec: options.trim_start_sec,
        trim_end_sec: options.trim_end_sec,
        crop_rect: options.crop_rect,
        resize_width: options.resize_width,
        resize_height: options.resize_height,
        muted: options.muted,
    };

    match export_movie_processed(&export_opts) {
        Ok(()) => ExportTiffResult {
            success: true,
            canceled: false,
            path: Some(target_path.to_string_lossy().to_string()),
            error: None,
        },
        Err(e) => ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        },
    }
}

#[tauri::command]
fn project_watch(
    app: AppHandle,
    file_path: Option<String>,
    watcher_state: State<'_, ProjectWatcherState>,
) -> Result<(), String> {
    if let Ok(mut guard) = watcher_state.watcher.lock() {
        *guard = None;
    }
    if let Ok(mut path_guard) = watcher_state.watched_path.lock() {
        *path_guard = None;
    }

    let Some(path_str) = file_path else {
        return Ok(());
    };
    let path = PathBuf::from(&path_str);
    if !path.exists() {
        return Ok(());
    }

    let internal_flag = Arc::clone(&watcher_state.internal_save);
    let emitted_path = path_str.clone();
    let app_handle = app.clone();

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            if matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_))
                && !internal_flag.load(Ordering::SeqCst)
            {
                let _ = app_handle.emit("project-changed", &emitted_path);
            }
        }
    })
    .map_err(|e| e.to_string())?;

    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;

    if let Ok(mut guard) = watcher_state.watcher.lock() {
        *guard = Some(watcher);
    }
    if let Ok(mut path_guard) = watcher_state.watched_path.lock() {
        *path_guard = Some(path);
    }

    Ok(())
}

#[tauri::command]
fn set_menu_state(
    state: HashMap<String, bool>,
    menu_items: State<'_, MenuCheckItems>,
) -> Result<(), String> {
    if let Ok(guard) = menu_items.items.lock() {
        for (id, checked) in state {
            if let Some(item) = guard.get(&id) {
                let _ = item.set_checked(checked);
            }
        }
    }
    Ok(())
}

/// Validates and inspects a `.comp` project file using native `compositor-format`.
#[tauri::command]
fn comp_inspect(file_path: String) -> Result<serde_json::Value, String> {
    let doc = CompPackage::load(&file_path).map_err(|e| e.to_string())?;
    serde_json::to_value(&doc.manifest).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
pub struct CompLoadResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<CompManifest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assets: Option<HashMap<String, String>>,
    /// The project's name if it is a Mac's folder, plain or in a ZIP. It can't be saved back there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac_folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Loads and validates a `.comp` v1–v11 package natively in Rust without JSZip.
#[tauri::command]
fn comp_load(file_path: String) -> CompLoadResult {
    if !picked(&file_path) {
        return CompLoadResult {
            success: false,
            manifest: None,
            assets: None,
            mac_folder: None,
            error: Some("Select this file in the application first".into()),
        };
    }
    let mut mac_folder = None;
    let result = load_project(std::path::Path::new(&file_path)).map(|(doc, name)| {
        mac_folder = name;
        doc
    });
    CompLoadResult {
        mac_folder,
        ..load_result(result)
    }
}

fn load_project(path: &std::path::Path) -> Result<(CompDocument, Option<String>), String> {
    let name_of = |p: &std::path::Path| {
        p.file_name()
            .map_or_else(|| "Project".into(), |n| n.to_string_lossy().into_owned())
    };
    let is = |ext: &str| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    };
    let folder = if path.is_dir() {
        Some(path)
    } else if is("json") {
        // The part of such a folder that a file dialog can choose
        if !name_of(path).eq_ignore_ascii_case("manifest.json") {
            return Err("This file is not a Compositor project".into());
        }
        path.parent()
    } else {
        None
    };
    let result = if let Some(folder) = folder {
        CompPackage::load(folder).map(|doc| (doc, Some(name_of(folder))))
    } else if is("zip") {
        std::fs::read(path)
            .map_err(Into::into)
            .and_then(|bytes| CompPackage::load_packed_folder(&bytes))
            .map(|(doc, name)| (doc, name.or_else(|| Some(name_of(path)))))
    } else {
        CompPackage::load(path).map(|doc| (doc, None))
    };
    result.map_err(|e| e.to_string())
}

fn load_result(result: Result<CompDocument, String>) -> CompLoadResult {
    match result {
        Ok(doc) => {
            let assets = doc
                .assets
                .into_iter()
                .map(|(k, v)| (k, BASE64.encode(&v)))
                .collect();
            CompLoadResult {
                success: true,
                manifest: Some(doc.manifest),
                assets: Some(assets),
                mac_folder: None,
                error: None,
            }
        }
        Err(e) => CompLoadResult {
            success: false,
            manifest: None,
            assets: None,
            mac_folder: None,
            error: Some(e),
        },
    }
}

/// Atomically saves a `.comp` package natively in Rust without JSZip.
#[tauri::command]
fn comp_save(
    file_path: String,
    manifest: CompManifest,
    assets: HashMap<String, String>,
    watcher_state: State<'_, ProjectWatcherState>,
) -> FsWriteResult {
    if !picked(&file_path) || !file_path.to_ascii_lowercase().ends_with(".comp") {
        return FsWriteResult {
            success: false,
            path: None,
            error: Some("Select this file in the application first".into()),
        };
    }
    if std::path::Path::new(&file_path).is_dir() {
        return FsWriteResult {
            success: false,
            path: None,
            error: Some(
                "There is a project folder from a Mac with this name. Choose another name".into(),
            ),
        };
    }
    let is_watched = watcher_state
        .watched_path
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(|p| p == std::path::Path::new(&file_path))
        .unwrap_or(false);

    if is_watched {
        watcher_state.internal_save.store(true, Ordering::SeqCst);
    }

    let mut raw_assets = HashMap::with_capacity(assets.len());
    for (name, b64) in assets {
        match BASE64.decode(&b64) {
            Ok(bytes) => {
                raw_assets.insert(name, bytes);
            }
            Err(e) => {
                if is_watched {
                    watcher_state.internal_save.store(false, Ordering::SeqCst);
                }
                return FsWriteResult {
                    success: false,
                    path: None,
                    error: Some(format!("Invalid base64 for asset {name}: {e}")),
                };
            }
        }
    }

    let doc = CompDocument {
        manifest,
        assets: raw_assets,
    };

    let res = match CompPackage::save(&file_path, &doc) {
        Ok(()) => FsWriteResult {
            success: true,
            path: Some(file_path),
            error: None,
        },
        Err(e) => FsWriteResult {
            success: false,
            path: None,
            error: Some(e.to_string()),
        },
    };

    if is_watched {
        watcher_state.internal_save.store(false, Ordering::SeqCst);
    }

    res
}

/// Native Rust Rayon-accelerated Gaussian Blur (binary IPC via `tauri::ipc::Response`).
#[tauri::command]
fn rust_apply_gaussian_blur(
    rgba_base64: String,
    width: u32,
    height: u32,
    radius: f32,
    preserve_transparency: bool,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_gaussian_blur(&mut pixels, width, height, radius, preserve_transparency);
    Ok(tauri::ipc::Response::new(pixels))
}

/// Native Rust Rayon-accelerated Curves (binary IPC via `tauri::ipc::Response`).
#[tauri::command]
fn rust_apply_curves(
    rgba_base64: String,
    settings: CurvesSettings,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    settings.apply_to_rgba(&mut pixels);
    Ok(tauri::ipc::Response::new(pixels))
}

/// Native Rust Rayon-accelerated Levels adjustment.
#[tauri::command]
fn rust_apply_levels(
    rgba_base64: String,
    black_point: f32,
    gamma: f32,
    white_point: f32,
    out_black: f32,
    out_white: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_levels(
        &mut pixels,
        black_point,
        gamma,
        white_point,
        out_black,
        out_white,
    );
    Ok(tauri::ipc::Response::new(pixels))
}

/// Native Rust Dither filter.
#[tauri::command]
fn rust_apply_dither(
    rgba_base64: String,
    width: u32,
    height: u32,
    method: String,
    palette: String,
    spread: f32,
    chunky: usize,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    let m = match method.as_str() {
        "bayer2" => DitherMethod::Bayer2,
        "bayer8" => DitherMethod::Bayer8,
        "floyd-steinberg" => DitherMethod::FloydSteinberg,
        "atkinson" => DitherMethod::Atkinson,
        _ => DitherMethod::Bayer4,
    };
    let p = match palette.as_str() {
        "gray2" => DitherPalette::Gray2,
        "color4" => DitherPalette::Color4,
        _ => DitherPalette::Mono,
    };
    apply_dither(&mut pixels, width, height, m, p, spread, chunky);
    Ok(tauri::ipc::Response::new(pixels))
}

/// Native Rust Rayon-accelerated Porter-Duff/Photoshop blending.
#[tauri::command]
fn rust_blend_pixels(
    dest_base64: String,
    src_base64: String,
    opacity: f32,
    mode: String,
) -> Result<tauri::ipc::Response, String> {
    let mut dest = BASE64
        .decode(&dest_base64)
        .map_err(|e| format!("Invalid dest base64: {e}"))?;
    let src = BASE64
        .decode(&src_base64)
        .map_err(|e| format!("Invalid src base64: {e}"))?;
    if dest.len() != src.len() {
        return Err("dest and src buffers must have identical byte length".into());
    }
    blend_pixels(&mut dest, &src, opacity, BlendMode::from_name(&mode));
    Ok(tauri::ipc::Response::new(dest))
}

#[tauri::command]
fn rust_apply_camera_raw(
    rgba_base64: String,
    settings: CameraRawSettings,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_camera_raw(&mut pixels, &settings);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_motion_blur(
    rgba_base64: String,
    width: u32,
    height: u32,
    angle: f32,
    distance: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_motion_blur(&mut pixels, width, height, angle, distance);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_add_noise(
    rgba_base64: String,
    amount: f32,
    seed: Option<u64>,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_add_noise(&mut pixels, amount, seed.unwrap_or(0x1234_5678));
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_film_grain(
    rgba_base64: String,
    width: u32,
    height: u32,
    amount: f32,
    size: f32,
    roughness: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_film_grain(&mut pixels, width, height, amount, size, roughness);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_exposure(
    rgba_base64: String,
    exposure: f32,
    offset: f32,
    gamma: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_exposure(&mut pixels, exposure, offset, gamma);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_gradient_map(
    rgba_base64: String,
    gradient_lut: Vec<[u8; 3]>,
) -> Result<tauri::ipc::Response, String> {
    let lut: [[u8; 3]; 256] = gradient_lut
        .try_into()
        .map_err(|_| "gradient_lut must have exactly 256 [r, g, b] entries".to_string())?;
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_gradient_map(&mut pixels, &lut);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_hue_saturation(
    rgba_base64: String,
    hue_shift: f32,
    sat_shift: f32,
    light_shift: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_hue_saturation(&mut pixels, hue_shift, sat_shift, light_shift);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_invert(rgba_base64: String) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    invert(&mut pixels);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_sharpen(
    rgba_base64: String,
    width: u32,
    height: u32,
    amount: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_sharpen(&mut pixels, width, height, amount);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_vignette(
    rgba_base64: String,
    width: u32,
    height: u32,
    amount: f32,
    radius: f32,
    roundness: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_vignette(&mut pixels, width, height, amount, radius, roundness);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_bloom_glow(
    rgba_base64: String,
    threshold: f32,
    intensity: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_bloom_glow(&mut pixels, threshold, intensity);
    Ok(tauri::ipc::Response::new(pixels))
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
fn rust_apply_scanlines(
    rgba_base64: String,
    width: u32,
    height: u32,
    spacing: usize,
    line_width: usize,
    intensity: f32,
    horizontal: bool,
    glow: f32,
    black_level: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_scanlines(
        &mut pixels,
        width,
        height,
        spacing,
        line_width,
        intensity,
        horizontal,
        glow,
        black_level,
    );
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_color_overlay(
    rgba_base64: String,
    effect: ColorOverlayEffect,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_color_overlay(&mut pixels, &effect);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_outer_glow(
    rgba_base64: String,
    width: u32,
    height: u32,
    effect: GlowEffect,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_outer_glow(&mut pixels, width, height, &effect);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_inner_glow(
    rgba_base64: String,
    width: u32,
    height: u32,
    effect: GlowEffect,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_inner_glow(&mut pixels, width, height, &effect);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_warp_perspective(
    rgba_base64: String,
    src_width: u32,
    src_height: u32,
    corners: [Point; 4],
    out_width: u32,
    out_height: u32,
) -> Result<tauri::ipc::Response, String> {
    let src = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    let warped = DistortWarp::warp_rgba_perspective(
        &src, src_width, src_height, corners, out_width, out_height,
    )
    .ok_or_else(|| "Invalid or non-convex distortion quad".to_string())?;
    Ok(tauri::ipc::Response::new(warped))
}

#[tauri::command]
fn rust_apply_stroke(
    rgba_base64: String,
    width: u32,
    height: u32,
    effect: StrokeEffect,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_stroke(&mut pixels, width, height, &effect);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_drop_shadow(
    rgba_base64: String,
    width: u32,
    height: u32,
    effect: ShadowEffect,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_drop_shadow(&mut pixels, width, height, &effect);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_inner_shadow(
    rgba_base64: String,
    width: u32,
    height: u32,
    effect: ShadowEffect,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_inner_shadow(&mut pixels, width, height, &effect);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_magic_wand(
    rgba_base64: String,
    width: u32,
    height: u32,
    start_x: u32,
    start_y: u32,
    tolerance: u8,
    contiguous: bool,
) -> Result<tauri::ipc::Response, String> {
    let pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    let mask = magic_wand_select(
        &pixels, width, height, start_x, start_y, tolerance, contiguous,
    );
    Ok(tauri::ipc::Response::new(mask))
}

#[tauri::command]
fn rust_apply_blur_brush(
    rgba_base64: String,
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    strength: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_blur_brush(&mut pixels, width, height, cx, cy, radius, strength);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_spot_healing(
    rgba_base64: String,
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    radius: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_spot_healing(&mut pixels, width, height, cx, cy, radius);
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_apply_content_aware_fill(
    rgba_base64: String,
    mask_base64: String,
    width: u32,
    height: u32,
    iterations: Option<usize>,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    let mask = BASE64
        .decode(&mask_base64)
        .map_err(|e| format!("Invalid mask base64: {e}"))?;
    apply_content_aware_fill(&mut pixels, width, height, &mask, iterations.unwrap_or(24));
    Ok(tauri::ipc::Response::new(pixels))
}

#[tauri::command]
fn rust_calculate_trim_rect(
    rgba_base64: String,
    width: u32,
    height: u32,
    tolerance: u8,
) -> Result<Option<MaskBounds>, String> {
    let pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    Ok(calculate_trim_rect(&pixels, width, height, tolerance))
}

#[tauri::command]
fn rust_resize_bilinear(
    rgba_base64: String,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Result<tauri::ipc::Response, String> {
    let pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    if u64::from(src_w) * u64::from(src_h) != (pixels.len() / 4) as u64
        || !pixels.len().is_multiple_of(4)
        || u64::from(dst_w) * u64::from(dst_h) > 100_000_000
    {
        return Err("Invalid resize dimensions".into());
    }
    let resized = resize_rgba_bilinear(&pixels, src_w, src_h, dst_w, dst_h);
    Ok(tauri::ipc::Response::new(resized))
}

#[derive(Deserialize)]
struct SubjectRequest {
    width: u32,
    height: u32,
    settings: Option<VisionSettings>,
}

// Raw RGBA in, one provider byte followed by width * height mask bytes out.
#[tauri::command]
async fn rust_subject_raw(
    request: tauri::ipc::Request<'_>,
    vision_state: State<'_, VisionModelState>,
) -> Result<tauri::ipc::Response, String> {
    let spec: SubjectRequest = serde_json::from_str(
        request
            .headers()
            .get("x-compositor-op")
            .and_then(|v| v.to_str().ok())
            .ok_or("Missing subject settings")?,
    )
    .map_err(|e| e.to_string())?;
    let tauri::ipc::InvokeBody::Raw(raw) = request.body() else {
        return Err("Expected raw RGBA".into());
    };
    let area = u64::from(spec.width) * u64::from(spec.height);
    if !(1..=100_000_000).contains(&area) || raw.len() as u64 != area * 4 {
        return Err("Invalid subject image dimensions".into());
    }
    let pixels = raw.clone();
    let active = vision_state
        .active_model_id
        .lock()
        .map_err(|_| "Model state unavailable")?
        .clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (mask, provider) = compositor_vision::select_subject_report(
            &pixels,
            spec.width,
            spec.height,
            &spec.settings.unwrap_or_default(),
            active.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        let mut output = Vec::with_capacity(mask.len() + 1);
        output.push(provider as u8);
        output.extend_from_slice(&mask);
        Ok(tauri::ipc::Response::new(output))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn rust_select_subject(
    rgba_base64: String,
    width: u32,
    height: u32,
    settings: Option<VisionSettings>,
    vision_state: State<'_, VisionModelState>,
) -> Result<tauri::ipc::Response, String> {
    let pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    let active_id = vision_state
        .active_model_id
        .lock()
        .ok()
        .and_then(|g| g.clone());
    let mask = select_subject_auto(
        &pixels,
        width,
        height,
        &settings.unwrap_or_default(),
        active_id.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(mask))
}

#[tauri::command]
fn rust_remove_background(
    rgba_base64: String,
    width: u32,
    height: u32,
    settings: Option<VisionSettings>,
    vision_state: State<'_, VisionModelState>,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    let active_id = vision_state
        .active_model_id
        .lock()
        .ok()
        .and_then(|g| g.clone());
    remove_background_auto(
        &mut pixels,
        width,
        height,
        &settings.unwrap_or_default(),
        active_id.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(pixels))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionModelsResponse {
    pub directml_compiled: bool,
    pub active_model_id: Option<String>,
    pub models: Vec<VisionModelStatus>,
}

#[tauri::command]
fn vision_list_models(vision_state: State<'_, VisionModelState>) -> VisionModelsResponse {
    let active_model_id = vision_state
        .active_model_id
        .lock()
        .ok()
        .and_then(|g| g.clone());
    VisionModelsResponse {
        directml_compiled: cfg!(all(windows, feature = "directml")),
        active_model_id,
        models: list_vision_models(None),
    }
}

#[tauri::command]
async fn vision_download_model(model_id: String) -> Result<VisionModelStatus, String> {
    tauri::async_runtime::spawn_blocking(move || download_vision_model(&model_id, None))
        .await
        .map_err(|e| format!("Download task failed: {e}"))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn vision_delete_model(model_id: String) -> Result<(), String> {
    delete_vision_model(&model_id, None).map_err(|e| e.to_string())
}

#[tauri::command]
fn vision_set_active_model(
    model_id: Option<String>,
    vision_state: State<'_, VisionModelState>,
) -> Result<Option<String>, String> {
    if let Ok(mut guard) = vision_state.active_model_id.lock() {
        *guard = model_id.clone();
    }
    Ok(model_id)
}

/// Inspects a PSD/PSB file natively in Rust and returns full document & layer metadata.
#[tauri::command]
fn psd_inspect(file_path: String) -> Result<serde_json::Value, String> {
    let bytes = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    let doc = read_psd(&bytes).map_err(|e| e.to_string())?;
    serde_json::to_value(&doc).map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
pub struct PsdDecodedLayerPayload {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub opacity: f64,
    #[serde(rename = "blendMode")]
    pub blend_mode: String,
    pub visible: bool,
    pub clipping: bool,
    #[serde(rename = "rgbaBase64")]
    pub rgba_base64: String,
}

#[derive(Debug, Serialize)]
pub struct PsdDecodedResult {
    pub success: bool,
    pub width: u32,
    pub height: u32,
    pub resolution: u16,
    pub layers: Vec<PsdDecodedLayerPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Decodes a PSD/PSB file into editable individual RGBA8 layers natively in Rust.
#[tauri::command]
fn psd_decode_layers(file_path: String) -> PsdDecodedResult {
    let bytes = match std::fs::read(&file_path) {
        Ok(b) => b,
        Err(e) => {
            return PsdDecodedResult {
                success: false,
                width: 0,
                height: 0,
                resolution: 72,
                layers: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };
    match decode_psd_layers(&bytes) {
        Ok(decoded) => {
            let layers = decoded
                .layers
                .into_iter()
                .map(|l| PsdDecodedLayerPayload {
                    name: l.meta.name,
                    x: l.meta.bounds.x,
                    y: l.meta.bounds.y,
                    width: l.meta.bounds.width,
                    height: l.meta.bounds.height,
                    opacity: l.meta.opacity,
                    blend_mode: l.meta.blend_mode,
                    visible: l.meta.is_visible,
                    clipping: l.meta.clipping,
                    rgba_base64: BASE64.encode(&l.rgba),
                })
                .collect();
            PsdDecodedResult {
                success: true,
                width: decoded.doc.width,
                height: decoded.doc.height,
                resolution: decoded.doc.resolution,
                layers,
                error: None,
            }
        }
        Err(e) => PsdDecodedResult {
            success: false,
            width: 0,
            height: 0,
            resolution: 72,
            layers: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
fn rust_apply_clone_stamp(
    rgba_base64: String,
    width: u32,
    height: u32,
    src_x: f32,
    src_y: f32,
    dst_x: f32,
    dst_y: f32,
    radius: f32,
    hardness: f32,
    opacity: f32,
) -> Result<tauri::ipc::Response, String> {
    let mut pixels = BASE64
        .decode(&rgba_base64)
        .map_err(|e| format!("Invalid RGBA base64: {e}"))?;
    apply_clone_stamp(
        &mut pixels,
        width,
        height,
        src_x,
        src_y,
        dst_x,
        dst_y,
        radius,
        hardness,
        opacity,
    );
    Ok(tauri::ipc::Response::new(pixels))
}

// A length-prefixed descriptor avoids WebView header limits for long strokes.
// The separate header remains readable for older frontends.
#[tauri::command]
async fn rust_apply_filter_raw(
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let tauri::ipc::InvokeBody::Raw(body) = request.body() else {
        return Err("Missing binary data".into());
    };
    let (meta, data) = if let Some(header) = request.headers().get("x-compositor-op") {
        (header.as_bytes(), body.as_slice())
    } else {
        let n = u32::from_le_bytes(
            body.get(..4)
                .ok_or("Missing operation")?
                .try_into()
                .unwrap(),
        ) as usize;
        if n > 16 * 1024 * 1024 || n > body.len() - 4 {
            return Err("Invalid operation header".into());
        }
        body[4..].split_at(n)
    };
    let spec: serde_json::Value = serde_json::from_slice(meta).map_err(|e| e.to_string())?;
    let raw = data.to_vec();
    tauri::async_runtime::spawn_blocking(move || run_pixel_operation(spec, raw))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) fn run_pixel_operation_bytes(
    spec: serde_json::Value,
    raw: Vec<u8>,
) -> Result<Vec<u8>, String> {
    use tauri::ipc::IpcResponse;
    let resp = run_pixel_operation(spec, raw)?;
    match resp.body().map_err(|e| e.to_string())? {
        tauri::ipc::InvokeResponseBody::Raw(bytes) => Ok(bytes),
        tauri::ipc::InvokeResponseBody::Json(s) => Ok(s.into_bytes()),
    }
}

fn run_pixel_operation(
    spec: serde_json::Value,
    mut raw: Vec<u8>,
) -> Result<tauri::ipc::Response, String> {
    let op = spec["op"]
        .as_str()
        .ok_or_else(|| "Missing 'op' field in x-compositor-op".to_string())?;
    let width = spec["width"].as_u64().unwrap_or(0) as u32;
    let height = spec["height"].as_u64().unwrap_or(0) as u32;
    let mask_len = spec["maskLen"].as_u64().unwrap_or(0) as usize;

    let area = u64::from(width) * u64::from(height);
    if area > 100_000_000 {
        return Err("Image too large".into());
    }
    if let Some(operation) = op.strip_prefix("selection_") {
        if area == 0 || raw.len() as u64 != area {
            return Err("Selection dimensions mismatch".into());
        }
        let radius = spec["radius"]
            .as_f64()
            .unwrap_or(1.0)
            .clamp(-2048.0, 2048.0);
        let mask = match operation {
            "invert" => compositor_render::invert_mask(&raw),
            "grow" => compositor_render::grow_mask(&raw, width, height, radius),
            "feather" => compositor_render::feather_mask(&raw, width, height, radius.max(1.0)),
            _ => return Err("Unknown selection operation".into()),
        };
        return Ok(tauri::ipc::Response::new(mask));
    }
    if op == "blend" {
        if !raw.len().is_multiple_of(8) {
            return Err("Unequal blend inputs".into());
        }
        let half = raw.len() / 2;
        let (dest, src) = raw.split_at_mut(half);
        blend_pixels(
            dest,
            src,
            spec["opacity"].as_f64().unwrap_or(1.0) as f32,
            BlendMode::from_name(spec["mode"].as_str().unwrap_or("Normal")),
        );
        raw.truncate(half);
        return Ok(tauri::ipc::Response::new(raw));
    }
    let pixel_len = raw
        .len()
        .checked_sub(mask_len)
        .ok_or_else(|| "maskLen exceeds raw payload length".to_string())?;
    if !pixel_len.is_multiple_of(4) || (mask_len != 0 && mask_len != pixel_len / 4) {
        return Err("Invalid pixel or mask length".into());
    }
    if (width != 0 || height != 0) && area != (pixel_len / 4) as u64 {
        return Err("RGBA size mismatch".into());
    }
    let mask = raw.split_off(pixel_len);
    let mut pixels = raw;
    let original = if mask_len != 0 && op != "content_fill" {
        Some(pixels.clone())
    } else {
        None
    };
    let number = |key: &str| spec[key].as_f64().unwrap_or(0.0) as f32;
    let radius = number("radius").clamp(0.5, 4096.0);
    let parse_error = |e: serde_json::Error| e.to_string();
    match op {
        "brush" => {
            let brush: compositor_render::paint::Brush =
                serde_json::from_value(spec["brush"].clone()).map_err(parse_error)?;
            brush.paint(&mut pixels, width, height)?;
        }
        "gradient" => {
            let gradient: compositor_render::paint::Gradient =
                serde_json::from_value(spec["gradient"].clone()).map_err(parse_error)?;
            gradient.paint(&mut pixels, width);
        }
        "gradient_map" => {
            let table: Vec<[u8; 3]> =
                serde_json::from_value(spec["lut"].clone()).map_err(parse_error)?;
            let lut: [[u8; 3]; 256] = table
                .try_into()
                .map_err(|_| "Expected 256 gradient entries")?;
            apply_gradient_map(&mut pixels, &lut);
        }
        "wand" => {
            return Ok(tauri::ipc::Response::new(magic_wand_select(
                &pixels,
                width,
                height,
                number("startX") as u32,
                number("startY") as u32,
                number("tolerance") as u8,
                spec["contiguous"].as_bool().unwrap_or(true),
            )))
        }
        "color_range" => {
            let target: [u8; 3] =
                serde_json::from_value(spec["target"].clone()).map_err(parse_error)?;
            return Ok(tauri::ipc::Response::new(
                compositor_render::select_color_range(
                    &pixels,
                    width,
                    height,
                    target,
                    number("fuzziness").clamp(1.0, 255.0),
                ),
            ));
        }
        "clone_stamp" => apply_clone_stamp(
            &mut pixels,
            width,
            height,
            number("srcX"),
            number("srcY"),
            number("dstX"),
            number("dstY"),
            radius,
            number("hardness"),
            number("opacity"),
        ),
        "blur_brush" | "healing" => {
            let x = number("cx");
            let y = number("cy");
            if x >= 0.0 && y >= 0.0 && x < width as f32 && y < height as f32 {
                if op == "healing" {
                    apply_spot_healing(&mut pixels, width, height, x, y, radius);
                } else {
                    compositor_render::apply_blur_brush_reaching(
                        &mut pixels,
                        width,
                        height,
                        x,
                        y,
                        radius,
                        number("strength"),
                        number("reach").max(1.0) as usize,
                    );
                }
            }
        }
        "content_fill" => {
            if mask.is_empty() {
                return Err("Missing fill selection".into());
            }
            apply_content_aware_fill(
                &mut pixels,
                width,
                height,
                &mask,
                spec["iterations"].as_u64().unwrap_or(24).min(256) as usize,
            );
        }
        "resize" | "perspective" => {
            let w = number("dstW") as u32;
            let h = number("dstH") as u32;
            if area == 0
                || !(1..=100_000_000).contains(&(u64::from(w) * u64::from(h)))
                || !mask.is_empty()
            {
                return Err("Invalid transform".into());
            }
            pixels = if op == "resize" {
                resize_rgba_bilinear(&pixels, width, height, w, h)
            } else {
                let corners: [Point; 4] =
                    serde_json::from_value(spec["corners"].clone()).map_err(parse_error)?;
                DistortWarp::warp_rgba_perspective(&pixels, width, height, corners, w, h)
                    .ok_or("Invalid perspective")?
            };
        }
        "inner_glow" => apply_inner_glow(
            &mut pixels,
            width,
            height,
            &serde_json::from_value(spec["effect"].clone()).map_err(parse_error)?,
        ),
        "outer_glow" => apply_outer_glow(
            &mut pixels,
            width,
            height,
            &serde_json::from_value(spec["effect"].clone()).map_err(parse_error)?,
        ),
        "color_overlay" => apply_color_overlay(
            &mut pixels,
            &serde_json::from_value(spec["effect"].clone()).map_err(parse_error)?,
        ),
        "stroke" => apply_stroke(
            &mut pixels,
            width,
            height,
            &serde_json::from_value(spec["effect"].clone()).map_err(parse_error)?,
        ),
        "inner_shadow" => apply_inner_shadow(
            &mut pixels,
            width,
            height,
            &serde_json::from_value(spec["effect"].clone()).map_err(parse_error)?,
        ),
        "drop_shadow" => apply_drop_shadow(
            &mut pixels,
            width,
            height,
            &serde_json::from_value(spec["effect"].clone()).map_err(parse_error)?,
        ),
        "levels" => {
            let black = spec["blackPoint"].as_f64().unwrap_or(0.0) as f32;
            let gamma = spec["gamma"].as_f64().unwrap_or(1.0) as f32;
            let white = spec["whitePoint"].as_f64().unwrap_or(255.0) as f32;
            let out_black = spec["outBlack"].as_f64().unwrap_or(0.0) as f32;
            let out_white = spec["outWhite"].as_f64().unwrap_or(255.0) as f32;
            let mut done = false;
            if width.saturating_mul(height) >= 262_144 {
                if let Some(out) = compositor_render::gpu::gpu_apply_levels(
                    &pixels, width, height, black, gamma, white, out_black, out_white,
                ) {
                    pixels = out;
                    done = true;
                }
            }
            if !done {
                apply_levels(&mut pixels, black, gamma, white, out_black, out_white);
            }
        }
        "auto_levels" => {
            let clip = spec["clipPercent"].as_f64().unwrap_or(0.1) as f32;
            let _ = apply_auto_levels(&mut pixels, clip);
        }
        "auto_contrast" => {
            let clip = spec["clipPercent"].as_f64().unwrap_or(0.1) as f32;
            let _ = apply_auto_contrast(&mut pixels, clip);
        }
        "curves" => {
            let settings: CurvesSettings = serde_json::from_value(spec["settings"].clone())
                .map_err(|e| format!("Invalid curves settings: {e}"))?;
            settings.apply_to_rgba(&mut pixels);
        }
        "camera_raw" => {
            let settings: CameraRawSettings =
                serde_json::from_value(spec["settings"].clone()).unwrap_or_default();
            let simple_color_only = !settings.has_geometry()
                && settings.lens_distortion.abs() <= 1e-3
                && settings.chromatic_aberration_rb.abs() <= 1e-3
                && settings.luminance_nr <= 0.5
                && settings.color_nr <= 0.5
                && settings.sharpening_amount <= 0.5
                && settings.vignette_amount.abs() <= 0.5
                && settings.grain_amount <= 0.5;
            if width > 0 && height > 0 {
                let mut done = false;
                if simple_color_only && width.saturating_mul(height) >= 262_144 {
                    if let Some(out) = compositor_render::gpu::gpu_apply_camera_raw_lut(
                        &pixels, width, height, &settings,
                    ) {
                        pixels = out;
                        done = true;
                    }
                }
                if !done {
                    apply_camera_raw_full(&mut pixels, width, height, &settings);
                }
            } else {
                apply_camera_raw(&mut pixels, &settings);
            }
        }
        "gaussian_blur" => apply_gaussian_blur(
            &mut pixels,
            width,
            height,
            spec["radius"].as_f64().unwrap_or(5.0) as f32,
            spec["preserveTransparency"].as_bool().unwrap_or(true),
        ),
        "motion_blur" => apply_motion_blur(
            &mut pixels,
            width,
            height,
            spec["angle"].as_f64().unwrap_or(0.0) as f32,
            spec["distance"].as_f64().unwrap_or(10.0) as f32,
        ),
        "film_grain" => apply_film_grain(
            &mut pixels,
            width,
            height,
            spec["amount"].as_f64().unwrap_or(25.0) as f32,
            spec["size"].as_f64().unwrap_or(1.5) as f32,
            spec["roughness"].as_f64().unwrap_or(50.0) as f32,
        ),
        "add_noise" => apply_add_noise(
            &mut pixels,
            spec["amount"].as_f64().unwrap_or(20.0) as f32,
            spec["seed"].as_u64().unwrap_or(0x1234_5678),
        ),
        "exposure" => apply_exposure(
            &mut pixels,
            spec["exposure"].as_f64().unwrap_or(0.0) as f32,
            spec["offset"].as_f64().unwrap_or(0.0) as f32,
            spec["gamma"].as_f64().unwrap_or(1.0) as f32,
        ),
        "hue_saturation" => apply_hue_saturation(
            &mut pixels,
            spec["hueShift"].as_f64().unwrap_or(0.0) as f32,
            spec["satShift"].as_f64().unwrap_or(0.0) as f32,
            spec["lightShift"].as_f64().unwrap_or(0.0) as f32,
        ),
        "invert" => invert(&mut pixels),
        "sharpen" => apply_sharpen(
            &mut pixels,
            width,
            height,
            spec["amount"].as_f64().unwrap_or(0.5) as f32,
        ),
        "vignette" => apply_vignette(
            &mut pixels,
            width,
            height,
            spec["amount"].as_f64().unwrap_or(0.5) as f32,
            spec["radius"].as_f64().unwrap_or(0.8) as f32,
            spec["roundness"].as_f64().unwrap_or(1.0) as f32,
        ),
        "bloom_glow" => apply_bloom_glow(
            &mut pixels,
            spec["threshold"].as_f64().unwrap_or(180.0) as f32,
            spec["intensity"].as_f64().unwrap_or(0.6) as f32,
        ),
        "scanlines" => apply_scanlines(
            &mut pixels,
            width,
            height,
            spec["spacing"].as_u64().unwrap_or(4) as usize,
            spec["lineWidth"].as_u64().unwrap_or(1) as usize,
            spec["intensity"].as_f64().unwrap_or(0.5) as f32,
            spec["horizontal"].as_bool().unwrap_or(true),
            spec["glow"].as_f64().unwrap_or(0.0) as f32,
            spec["blackLevel"].as_f64().unwrap_or(0.0) as f32,
        ),
        "dither" => {
            let m = match spec["method"].as_str().unwrap_or("bayer4") {
                "bayer2" => DitherMethod::Bayer2,
                "bayer8" => DitherMethod::Bayer8,
                "floyd-steinberg" => DitherMethod::FloydSteinberg,
                "atkinson" => DitherMethod::Atkinson,
                _ => DitherMethod::Bayer4,
            };
            let p = match spec["palette"].as_str().unwrap_or("mono") {
                "gray2" => DitherPalette::Gray2,
                "color4" => DitherPalette::Color4,
                _ => DitherPalette::Mono,
            };
            apply_dither(
                &mut pixels,
                width,
                height,
                m,
                p,
                spec["spread"].as_f64().unwrap_or(64.0) as f32,
                spec["chunky"].as_u64().unwrap_or(1) as usize,
            );
        }
        "pixelate" => apply_pixelate(
            &mut pixels,
            width,
            height,
            spec["cellSize"].as_f64().unwrap_or(8.0) as f32,
        ),
        "rgb_split" => apply_rgb_split(
            &mut pixels,
            width,
            height,
            spec["distance"].as_f64().unwrap_or(8.0) as f32,
            spec["angle"].as_f64().unwrap_or(0.0) as f32,
            spec["radial"].as_bool().unwrap_or(false),
            spec["cx"].as_f64().unwrap_or(0.5) as f32,
            spec["cy"].as_f64().unwrap_or(0.5) as f32,
            spec["reach"].as_f64().unwrap_or(1.0) as f32,
        ),
        "progressive_blur" => apply_progressive_blur(
            &mut pixels,
            width,
            height,
            spec["fromRadius"].as_f64().unwrap_or(0.0) as f32,
            spec["toRadius"].as_f64().unwrap_or(16.0) as f32,
            spec["startX"].as_f64().unwrap_or(0.5) as f32,
            spec["startY"].as_f64().unwrap_or(0.0) as f32,
            spec["endX"].as_f64().unwrap_or(0.5) as f32,
            spec["endY"].as_f64().unwrap_or(1.0) as f32,
            spec["radial"].as_bool().unwrap_or(false),
            spec["inverted"].as_bool().unwrap_or(false),
        ),
        "tonal_contrast" => apply_tonal_contrast(
            &mut pixels,
            width,
            height,
            spec["amount"].as_f64().unwrap_or(0.5) as f32,
            spec["radius"].as_f64().unwrap_or(8.0) as f32,
            spec["shadows"].as_f64().unwrap_or(1.0) as f32,
            spec["midtones"].as_f64().unwrap_or(1.0) as f32,
            spec["highlights"].as_f64().unwrap_or(1.0) as f32,
        ),
        "reduce_noise" => apply_reduce_noise(
            &mut pixels,
            width,
            height,
            spec["strength"].as_f64().unwrap_or(0.5) as f32,
            spec["details"].as_f64().unwrap_or(0.3) as f32,
            spec["color"].as_f64().unwrap_or(0.5) as f32,
        ),
        "retro_print" => apply_retro_print(
            &mut pixels,
            width,
            height,
            spec["dotSize"].as_f64().unwrap_or(6.0) as f32,
            spec["inkWear"].as_f64().unwrap_or(0.2) as f32,
            spec["grain"].as_f64().unwrap_or(0.15) as f32,
            spec["glow"].as_f64().unwrap_or(0.1) as f32,
        ),
        "fill_opacity" => {
            apply_fill_opacity(&mut pixels, spec["opacity"].as_f64().unwrap_or(1.0) as f32)
        }
        "lens_effects" => {
            let settings: LensEffectsSettings =
                serde_json::from_value(spec["settings"].clone()).unwrap_or_default();
            apply_lens_effects(&mut pixels, width, height, &settings);
        }
        "volumetric_light" => {
            let settings: VolumetricLightSettings =
                serde_json::from_value(spec["settings"].clone()).unwrap_or_default();
            if settings.depth_fog > 0.0 {
                let depth_map = estimate_depth_map(&pixels, width, height, None)
                    .ok()
                    .map(|(m, _)| m);
                apply_volumetric_light_with_depth(
                    &mut pixels,
                    width,
                    height,
                    &settings,
                    depth_map.as_deref(),
                );
            } else {
                apply_volumetric_light(&mut pixels, width, height, &settings);
            }
        }
        "pen_stroke" => {
            let points: Vec<StrokePoint> =
                serde_json::from_value(spec["points"].clone()).unwrap_or_default();
            let color: [u8; 4] =
                serde_json::from_value(spec["color"].clone()).unwrap_or([0, 0, 0, 255]);
            apply_pen_stroke(
                &mut pixels,
                width,
                height,
                &points,
                color,
                spec["radius"].as_f64().unwrap_or(4.0) as f32,
                spec["taperStart"].as_f64().unwrap_or(0.2) as f32,
                spec["taperEnd"].as_f64().unwrap_or(0.2) as f32,
                spec["hardness"].as_f64().unwrap_or(0.85) as f32,
            );
        }
        "pencil_stroke" => {
            let points: Vec<StrokePoint> =
                serde_json::from_value(spec["points"].clone()).unwrap_or_default();
            let color: [u8; 4] =
                serde_json::from_value(spec["color"].clone()).unwrap_or([30, 30, 30, 255]);
            apply_pencil_stroke(
                &mut pixels,
                width,
                height,
                &points,
                color,
                spec["radius"].as_f64().unwrap_or(3.0) as f32,
                spec["grain"].as_f64().unwrap_or(0.65) as f32,
                spec["opacity"].as_f64().unwrap_or(0.85) as f32,
            );
        }
        "smudge_stroke" => {
            let points: Vec<StrokePoint> =
                serde_json::from_value(spec["points"].clone()).unwrap_or_default();
            apply_smudge_stroke(
                &mut pixels,
                width,
                height,
                &points,
                spec["radius"].as_f64().unwrap_or(14.0) as f32,
                spec["strength"].as_f64().unwrap_or(0.6) as f32,
            );
        }
        "liquify_dab" => {
            let mode = LiquifyMode::from_name(spec["mode"].as_str().unwrap_or("push"));
            apply_liquify_dab(
                &mut pixels,
                width,
                height,
                spec["cx"].as_f64().unwrap_or(0.0) as f32,
                spec["cy"].as_f64().unwrap_or(0.0) as f32,
                spec["dx"].as_f64().unwrap_or(0.0) as f32,
                spec["dy"].as_f64().unwrap_or(0.0) as f32,
                spec["radius"].as_f64().unwrap_or(40.0) as f32,
                spec["strength"].as_f64().unwrap_or(0.5) as f32,
                mode,
            );
        }
        "mesh_warp" => {
            let grid: MeshWarpGrid = serde_json::from_value(spec["grid"].clone())
                .map_err(|e| format!("Invalid mesh_warp grid: {e}"))?;
            apply_mesh_warp(&mut pixels, width, height, &grid);
        }
        "rim_light" => {
            let color: [u8; 3] =
                serde_json::from_value(spec["color"].clone()).unwrap_or([255, 240, 220]);
            compositor_render::apply_rim_light_scaled(
                &mut pixels,
                width,
                height,
                spec["angleDeg"].as_f64().unwrap_or(0.0) as f32,
                spec["widthPx"].as_f64().unwrap_or(8.0) as f32,
                spec["intensity"].as_f64().unwrap_or(65.0) as f32,
                color,
                spec["scale"].as_f64().unwrap_or(1.0) as f32,
            );
        }
        "lens_correction" => {
            compositor_render::apply_lens_correction(
                &mut pixels,
                width,
                height,
                spec["distortion"].as_f64().unwrap_or(0.0) as f32,
                spec["chromatic"].as_f64().unwrap_or(0.0) as f32,
                spec["vignette"].as_f64().unwrap_or(0.0) as f32,
            );
        }
        "black_and_white" => {
            compositor_render::apply_black_and_white(
                &mut pixels,
                spec["reds"].as_f64().unwrap_or(40.0) as f32,
                spec["yellows"].as_f64().unwrap_or(60.0) as f32,
                spec["greens"].as_f64().unwrap_or(40.0) as f32,
                spec["cyans"].as_f64().unwrap_or(60.0) as f32,
                spec["blues"].as_f64().unwrap_or(20.0) as f32,
                spec["magentas"].as_f64().unwrap_or(80.0) as f32,
            );
        }
        "color_balance" => {
            let shadows: [f32; 3] =
                serde_json::from_value(spec["shadows"].clone()).unwrap_or([0.0; 3]);
            let midtones: [f32; 3] =
                serde_json::from_value(spec["midtones"].clone()).unwrap_or([0.0; 3]);
            let highlights: [f32; 3] =
                serde_json::from_value(spec["highlights"].clone()).unwrap_or([0.0; 3]);
            let preserve = spec["preserveLuminosity"].as_bool().unwrap_or(true);
            compositor_render::apply_color_balance(
                &mut pixels,
                shadows,
                midtones,
                highlights,
                preserve,
            );
        }
        other => return Err(format!("Unknown raw filter op: {other}")),
    }

    if let Some(orig) = original {
        blend_with_selection_mask(&orig, &mut pixels, &mask);
    }

    Ok(tauri::ipc::Response::new(pixels))
}

fn build_app_menu(
    app: &AppHandle,
    check_registry: &MenuCheckItems,
) -> tauri::Result<Menu<tauri::Wry>> {
    let item =
        |id: &str, label: &str, accel: Option<&str>| MenuItem::with_id(app, id, label, true, accel);

    let file_menu = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &item("new-canvas", "New Canvas…", Some("CmdOrCtrl+N"))?,
            &item("open-file", "Open…", Some("CmdOrCtrl+O"))?,
            &item("open-mac-folder", "Open Mac Project Folder…", None)?,
            &item("import-image", "Import Image…", None)?,
            &item("import-movie", "Import Movie…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("save-project", "Save", Some("CmdOrCtrl+S"))?,
            &item("save-as-project", "Save As…", Some("CmdOrCtrl+Shift+S"))?,
            &PredefinedMenuItem::separator(app)?,
            &item("export-png", "Export PNG…", Some("CmdOrCtrl+Shift+E"))?,
            &item("export-jpeg", "Export JPEG…", Some("CmdOrCtrl+Alt+Shift+S"))?,
            &item("export-webp", "Export WebP…", None)?,
            &item("export-gif", "Export Animated GIF…", None)?,
            &item("export-tiff", "Export TIFF…", None)?,
            &item("export-pdf-cmyk", "Export PDF (CMYK)…", None)?,
            &item("export-psd", "Export PSD (Multi-Layer)…", None)?,
            &item("export-mac", "Export for Mac…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("close-tab", "Close Tab", Some("CmdOrCtrl+W"))?,
            &PredefinedMenuItem::quit(app, Some("Exit"))?,
        ],
    )?;

    let edit_menu = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &item("undo", "Undo", Some("CmdOrCtrl+Z"))?,
            &item("redo", "Redo", Some("CmdOrCtrl+Shift+Z"))?,
            &PredefinedMenuItem::separator(app)?,
            &item("cut", "Cut", Some("CmdOrCtrl+X"))?,
            &item("copy", "Copy", Some("CmdOrCtrl+C"))?,
            &item("copy-merged", "Copy Merged", Some("CmdOrCtrl+Shift+C"))?,
            &item("paste", "Paste", Some("CmdOrCtrl+V"))?,
            &PredefinedMenuItem::separator(app)?,
            &item("free-transform", "Free Transform", Some("CmdOrCtrl+T"))?,
            &item(
                "fill-foreground",
                "Fill Foreground Color",
                Some("Alt+Backspace"),
            )?,
            &item(
                "fill-background",
                "Fill Background Color",
                Some("CmdOrCtrl+Backspace"),
            )?,
            &item(
                "content-aware-fill",
                "Content-Aware Fill…",
                Some("Shift+F5"),
            )?,
            &PredefinedMenuItem::separator(app)?,
            &item("command-palette", "Command Palette…", Some("CmdOrCtrl+K"))?,
            &item("keyboard-shortcuts", "Keyboard Shortcuts…", None)?,
        ],
    )?;

    let image_menu = Submenu::with_items(
        app,
        "Image",
        true,
        &[
            &item("filter-levels", "Levels…", Some("CmdOrCtrl+L"))?,
            &item("filter-curves", "Curves…", Some("CmdOrCtrl+M"))?,
            &item("filter-huesat", "Hue/Saturation…", Some("CmdOrCtrl+U"))?,
            &item("filter-invert", "Invert", Some("CmdOrCtrl+I"))?,
            &PredefinedMenuItem::separator(app)?,
            &item("canvas-size", "Canvas Size…", Some("CmdOrCtrl+Alt+C"))?,
            &item("image-size", "Image Size…", Some("CmdOrCtrl+Alt+I"))?,
            &item("image-trim", "Trim…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("flip-canvas-h", "Flip Canvas Horizontal", None)?,
            &item("flip-canvas-v", "Flip Canvas Vertical", None)?,
            &item("rotate-canvas-cw", "Rotate Canvas 90° Clockwise", None)?,
            &item(
                "rotate-canvas-ccw",
                "Rotate Canvas 90° Counter-Clockwise",
                None,
            )?,
            &PredefinedMenuItem::separator(app)?,
            &item("convert-layer-depth", "Convert Layer 8 ↔ 16 bit", None)?,
        ],
    )?;

    let layer_menu = Submenu::with_items(
        app,
        "Layer",
        true,
        &[
            &item("new-layer", "New Blank Layer", Some("CmdOrCtrl+Shift+N"))?,
            &item("new-filter-layer", "New Filter Layer…", None)?,
            &item(
                "duplicate-layer",
                "Duplicate Layer / Via Copy",
                Some("CmdOrCtrl+J"),
            )?,
            &item("delete-layer", "Delete Layer", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item(
                "toggle-clipping-mask",
                "Create Clipping Mask",
                Some("CmdOrCtrl+Alt+G"),
            )?,
            &item("add-layer-mask", "Add Layer Mask", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("group-layers", "Group Layers", Some("CmdOrCtrl+G"))?,
            &item(
                "ungroup-layers",
                "Ungroup Layers",
                Some("CmdOrCtrl+Shift+G"),
            )?,
            &item("extract-from-group", "Extract From Group", None)?,
            &item("layer-bring-forward", "Bring Forward", Some("CmdOrCtrl+]"))?,
            &item("layer-send-backward", "Send Backward", Some("CmdOrCtrl+["))?,
            &PredefinedMenuItem::separator(app)?,
            &item("align-left", "Align Left Edges", None)?,
            &item("align-center", "Align Horizontal Centers", None)?,
            &item("align-right", "Align Right Edges", None)?,
            &item("align-top", "Align Top Edges", None)?,
            &item("align-middle", "Align Vertical Centers", None)?,
            &item("align-bottom", "Align Bottom Edges", None)?,
            &item("distribute-horizontal", "Distribute Horizontally", None)?,
            &item("distribute-vertical", "Distribute Vertically", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("merge-layers", "Merge Layers", Some("CmdOrCtrl+E"))?,
            &item("flatten-image", "Flatten Image", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("layer-effects", "Layer Effects…", None)?,
            &item("layer-fill-opacity", "Fill Opacity…", None)?,
            &item("layer-gif-frames", "GIF Frames…", None)?,
            &item("layer-movie-controls", "Movie Layer…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("flip-layer-h", "Flip Layer Horizontal", None)?,
            &item("flip-layer-v", "Flip Layer Vertical", None)?,
        ],
    )?;

    let select_menu = Submenu::with_items(
        app,
        "Select",
        true,
        &[
            &item("select-all", "All", Some("CmdOrCtrl+A"))?,
            &item("deselect", "Deselect", Some("CmdOrCtrl+D"))?,
            &item(
                "invert-selection",
                "Inverse Selection",
                Some("CmdOrCtrl+Shift+I"),
            )?,
            &item("select-subject", "Subject", None)?,
            &item("select-color-range", "Color Range…", None)?,
            &item("select-layer-pixels", "Layer's Pixels", None)?,
            &item("select-mask-black", "Mask's Black Areas", None)?,
            &item("remove-background", "Remove Background", None)?,
            &item("vision-models", "Vision AI Models…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("select-feather", "Feather…", None)?,
            &item("select-expand", "Expand…", None)?,
            &item("select-contract", "Contract…", None)?,
        ],
    )?;

    let filter_menu = Submenu::with_items(
        app,
        "Filter",
        true,
        &[
            &item("filter-last", "Last Filter", Some("CmdOrCtrl+Alt+F"))?,
            &PredefinedMenuItem::separator(app)?,
            &item(
                "filter-camera-raw",
                "Camera Raw Filter…",
                Some("CmdOrCtrl+Shift+A"),
            )?,
            &PredefinedMenuItem::separator(app)?,
            &item("filter-gaussian-blur", "Gaussian Blur…", None)?,
            &item("filter-motion-blur", "Motion Blur…", None)?,
            &item("filter-progressive-blur", "Progressive Blur…", None)?,
            &item("filter-sharpen", "Sharpen…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("filter-tonal-contrast", "Tonal Contrast…", None)?,
            &item("filter-reduce-noise", "Reduce Noise…", None)?,
            &item("filter-add-noise", "Add Noise…", None)?,
            &item("filter-film-grain", "Film Grain…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("filter-exposure", "Exposure…", None)?,
            &item("filter-black-white", "Black & White…", None)?,
            &item("filter-color-balance", "Color Balance…", None)?,
            &item("filter-gradient-map", "Gradient Map…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("filter-vignette", "Vignette…", None)?,
            &item("filter-bloom-glow", "Bloom / Glow…", None)?,
            &item("filter-rim-light", "Rim Light…", None)?,
            &item("filter-lens-correction", "Lens Correction…", None)?,
            &item("filter-lens-effects", "Lens Effects…", None)?,
            &item("filter-volumetric-light", "Volumetric Light…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("filter-pixelate", "Pixelate…", None)?,
            &item("filter-rgb-split", "RGB Split…", None)?,
            &item("filter-dither", "Dither…", None)?,
            &item("filter-scanlines", "Scanlines…", None)?,
            &item("filter-retro-print", "Retro Print…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("filter-liquify", "Liquify…", None)?,
            &item("filter-mesh-warp", "Mesh Warp…", None)?,
        ],
    )?;

    let rulers_chk =
        CheckMenuItem::with_id(app, "rulers", "Rulers", true, true, Some("CmdOrCtrl+R"))?;
    let guides_chk =
        CheckMenuItem::with_id(app, "guides", "Guides", true, true, Some("CmdOrCtrl+;"))?;
    let grid_chk =
        CheckMenuItem::with_id(app, "grid", "Show Grid", true, false, Some("CmdOrCtrl+'"))?;
    let snap_chk =
        CheckMenuItem::with_id(app, "snap", "Snap", true, true, Some("CmdOrCtrl+Shift+;"))?;
    let snap_grid_chk =
        CheckMenuItem::with_id(app, "snapGrid", "Snap To Grid", true, false, None::<&str>)?;

    if let Ok(mut map) = check_registry.items.lock() {
        map.insert("rulers".into(), rulers_chk.clone());
        map.insert("guides".into(), guides_chk.clone());
        map.insert("grid".into(), grid_chk.clone());
        map.insert("snap".into(), snap_chk.clone());
        map.insert("snapGrid".into(), snap_grid_chk.clone());
    }

    let view_menu = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &item("zoom-fit", "Fit Canvas", Some("CmdOrCtrl+0"))?,
            &item("zoom-100", "Actual Pixels (100%)", Some("CmdOrCtrl+1"))?,
            &item("zoom-in", "Zoom In", Some("CmdOrCtrl+="))?,
            &item("zoom-out", "Zoom Out", Some("CmdOrCtrl+-"))?,
            &PredefinedMenuItem::separator(app)?,
            &rulers_chk,
            &guides_chk,
            &grid_chk,
            &item("grid-settings", "Grid Settings…", None)?,
            &PredefinedMenuItem::separator(app)?,
            &snap_chk,
            &snap_grid_chk,
            &PredefinedMenuItem::separator(app)?,
            &item("toggle-navigator", "Navigator", None)?,
            &item("clear-guides", "Clear Guides", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("toggle-cmyk-proof", "CMYK Soft Proof", None)?,
            &item("toggle-gamut-warning", "Gamut Warning", None)?,
            &item("cmyk-proof-profile", "Proof Profile…", None)?,
        ],
    )?;

    let help_menu = Submenu::with_items(
        app,
        "Help",
        true,
        &[&item("about", "About Compositor", None)?],
    )?;

    Menu::with_items(
        app,
        &[
            &file_menu,
            &edit_menu,
            &image_menu,
            &layer_menu,
            &select_menu,
            &filter_menu,
            &view_menu,
            &help_menu,
        ],
    )
}

fn pack_binary_response<T: Serialize>(
    meta: &T,
    payload: &[u8],
) -> Result<tauri::ipc::Response, String> {
    let header = serde_json::to_vec(meta).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(4 + header.len() + payload.len());
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(payload);
    Ok(tauri::ipc::Response::new(out))
}

fn unpack_binary_request<'a, T: serde::de::DeserializeOwned>(
    request: &'a tauri::ipc::Request<'_>,
) -> Result<(T, &'a [u8]), String> {
    let tauri::ipc::InvokeBody::Raw(body) = request.body() else {
        return Err("Expected raw binary IPC payload".into());
    };
    let len_bytes: [u8; 4] = body
        .get(..4)
        .ok_or("Missing binary header length")?
        .try_into()
        .unwrap();
    let header_len = u32::from_le_bytes(len_bytes) as usize;
    if header_len > 16 * 1024 * 1024 || header_len > body.len().saturating_sub(4) {
        return Err("Invalid binary header length".into());
    }
    let meta: T = serde_json::from_slice(&body[4..4 + header_len]).map_err(|e| e.to_string())?;
    Ok((meta, &body[4 + header_len..]))
}

#[tauri::command]
fn image_decode_raw(file_path: String) -> Result<tauri::ipc::Response, String> {
    let path = PathBuf::from(&file_path);
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Image")
        .to_string();
    match decode_image_file(&path) {
        Ok(img) => pack_binary_response(
            &serde_json::json!({
                "success": true,
                "width": img.width,
                "height": img.height,
                "name": name,
                "format": img.format
            }),
            &img.rgba,
        ),
        Err(e) => pack_binary_response(
            &serde_json::json!({
                "success": false,
                "error": e.to_string()
            }),
            &[],
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawImageExportHeader {
    format: String,
    width: u32,
    height: u32,
    #[serde(default)]
    quality: Option<u8>,
    #[serde(default)]
    bit_depth: Option<u8>,
    default_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateCheckResult {
    current_version: String,
    latest_version: Option<String>,
    update_available: bool,
    release_url: String,
    notes: Option<String>,
    error: Option<String>,
}

fn parse_semver_tuple(v: &str) -> (u32, u32, u32) {
    let clean = v
        .trim()
        .trim_start_matches('v')
        .split('-')
        .next()
        .unwrap_or("");
    let mut parts = clean.split('.').filter_map(|p| p.parse::<u32>().ok());
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn is_newer_version(current: &str, latest: &str) -> bool {
    parse_semver_tuple(latest) > parse_semver_tuple(current)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct SavedWindowState {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

impl Default for SavedWindowState {
    fn default() -> Self {
        Self {
            x: 100,
            y: 100,
            width: 1280,
            height: 820,
            maximized: true,
        }
    }
}

fn window_state_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        if !local_app_data.trim().is_empty() {
            return PathBuf::from(local_app_data)
                .join("Compositor")
                .join("window-state.json");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg)
                .join("compositor")
                .join("window-state.json");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join(".config")
                .join("compositor")
                .join("window-state.json");
        }
    }
    std::env::temp_dir().join("compositor-window-state.json")
}

fn load_window_state() -> Option<SavedWindowState> {
    let bytes = std::fs::read(window_state_path()).ok()?;
    let st: SavedWindowState = serde_json::from_slice(&bytes).ok()?;
    if st.width < 320 || st.height < 240 || st.width > 16384 || st.height > 16384 {
        return None;
    }
    Some(st)
}

fn save_window_state(state: &SavedWindowState) {
    let path = window_state_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_vec_pretty(state) {
        let _ = std::fs::write(path, json);
    }
}

#[tauri::command]
fn check_for_updates() -> UpdateCheckResult {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let repo_releases =
        "https://github.com/MaksVolkov7863/Compositor-Community-Edition-on-Windows/releases";
    let api_url = "https://api.github.com/repos/MaksVolkov7863/Compositor-Community-Edition-on-Windows/releases/latest";
    let curl = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };
    let output = std::process::Command::new(curl)
        .args([
            "-fsSL",
            "--max-time",
            "8",
            "-H",
            "User-Agent: Compositor-Windows-Updater",
            "-H",
            "Accept: application/vnd.github+json",
            api_url,
        ])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                let tag = json["tag_name"].as_str().map(|s| s.to_string());
                let html_url = json["html_url"]
                    .as_str()
                    .unwrap_or(repo_releases)
                    .to_string();
                let notes = json["name"]
                    .as_str()
                    .or_else(|| json["body"].as_str())
                    .map(|s| s.chars().take(240).collect());
                let update_available = tag
                    .as_deref()
                    .map(|t| is_newer_version(&current, t))
                    .unwrap_or(false);
                return UpdateCheckResult {
                    current_version: current,
                    latest_version: tag,
                    update_available,
                    release_url: html_url,
                    notes,
                    error: None,
                };
            }
            UpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: repo_releases.to_string(),
                notes: None,
                error: Some("Could not parse GitHub release metadata".into()),
            }
        }
        Ok(out) => UpdateCheckResult {
            current_version: current,
            latest_version: None,
            update_available: false,
            release_url: repo_releases.to_string(),
            notes: None,
            error: Some(format!(
                "No published GitHub release found or network unavailable (HTTP status {})",
                out.status
            )),
        },
        Err(e) => UpdateCheckResult {
            current_version: current,
            latest_version: None,
            update_available: false,
            release_url: repo_releases.to_string(),
            notes: None,
            error: Some(e.to_string()),
        },
    }
}

#[tauri::command]
fn check_paths_exist(paths: Vec<String>) -> Vec<bool> {
    paths
        .into_iter()
        .map(|p| !p.trim().is_empty() && PathBuf::from(p).exists())
        .collect()
}

#[tauri::command]
fn image_export_raw(request: tauri::ipc::Request<'_>) -> Result<ExportTiffResult, String> {
    let (hdr, rgba): (RawImageExportHeader, &[u8]) = unpack_binary_request(&request)?;
    let fmt = hdr.format.to_ascii_lowercase();
    let (title, default_name, filter_label, exts): (&str, String, &str, &[&str]) =
        match fmt.as_str() {
            "png" => (
                "Export PNG",
                hdr.default_path
                    .unwrap_or_else(|| "Compositor_Export.png".to_string()),
                "PNG Image (*.png)",
                &["png"],
            ),
            "png16" => (
                "Export 16-bit PNG",
                hdr.default_path
                    .unwrap_or_else(|| "Compositor_Export_16bit.png".to_string()),
                "16-bit PNG Image (*.png)",
                &["png"],
            ),
            "jpeg" | "jpg" => (
                "Export JPEG",
                hdr.default_path
                    .unwrap_or_else(|| "Compositor_Export.jpg".to_string()),
                "JPEG Image (*.jpg, *.jpeg)",
                &["jpg", "jpeg"],
            ),
            "webp" => (
                "Export WebP",
                hdr.default_path
                    .unwrap_or_else(|| "Compositor_Export.webp".to_string()),
                "WebP Image (*.webp)",
                &["webp"],
            ),
            "tiff16" => (
                "Export 16-bit TIFF",
                hdr.default_path
                    .unwrap_or_else(|| "Compositor_Export_16bit.tif".to_string()),
                "16-bit TIFF Image (*.tif, *.tiff)",
                &["tif", "tiff"],
            ),
            _ => (
                "Export TIFF",
                hdr.default_path
                    .unwrap_or_else(|| "Compositor_Export.tif".to_string()),
                "TIFF Image (*.tif, *.tiff)",
                &["tif", "tiff"],
            ),
        };
    let Some(target_path) = rfd::FileDialog::new()
        .set_title(title)
        .set_file_name(&default_name)
        .add_filter(filter_label, exts)
        .save_file()
    else {
        return Ok(ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        });
    };
    let promote_rgba16 = || -> Vec<u16> {
        let expected16 = (hdr.width as usize)
            .saturating_mul(hdr.height as usize)
            .saturating_mul(8);
        if hdr.bit_depth == Some(16) && rgba.len() == expected16 {
            let (chunks, _) = rgba.as_chunks::<2>();
            chunks.iter().map(|c| u16::from_le_bytes(*c)).collect()
        } else {
            rgba.iter().map(|&v| u16::from(v) * 257).collect()
        }
    };
    let encoded = match fmt.as_str() {
        "png" => encode_png(rgba, hdr.width, hdr.height),
        "png16" => encode_png16(&promote_rgba16(), hdr.width, hdr.height),
        "jpeg" | "jpg" => {
            // Composite over white background for opaque JPEG
            let mut rgb_on_white = rgba.to_vec();
            let (pxs, _) = rgb_on_white.as_chunks_mut::<4>();
            for px in pxs {
                let a = f32::from(px[3]) / 255.0;
                let inv = 1.0 - a;
                px[0] = (f32::from(px[0]) * a + 255.0 * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                px[1] = (f32::from(px[1]) * a + 255.0 * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                px[2] = (f32::from(px[2]) * a + 255.0 * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                px[3] = 255;
            }
            encode_jpeg(
                &rgb_on_white,
                hdr.width,
                hdr.height,
                hdr.quality.unwrap_or(92),
            )
        }
        "webp" => encode_webp(rgba, hdr.width, hdr.height),
        "tiff16" => encode_tiff16(&promote_rgba16(), hdr.width, hdr.height),
        _ => encode_tiff(rgba, hdr.width, hdr.height),
    };
    match encoded {
        Ok(bytes) => match std::fs::write(&target_path, bytes) {
            Ok(()) => Ok(ExportTiffResult {
                success: true,
                canceled: false,
                path: Some(target_path.to_string_lossy().to_string()),
                error: None,
            }),
            Err(e) => Ok(ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(e.to_string()),
            }),
        },
        Err(e) => Ok(ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        }),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PerspectiveCropRawHeader {
    width: u32,
    height: u32,
    corners: [[f64; 2]; 4],
    #[serde(default)]
    out_width: Option<u32>,
    #[serde(default)]
    out_height: Option<u32>,
}

#[tauri::command]
fn perspective_crop_raw(request: tauri::ipc::Request<'_>) -> Result<tauri::ipc::Response, String> {
    let (hdr, rgba): (PerspectiveCropRawHeader, &[u8]) = unpack_binary_request(&request)?;
    let pts = [
        Point::new(hdr.corners[0][0], hdr.corners[0][1]),
        Point::new(hdr.corners[1][0], hdr.corners[1][1]),
        Point::new(hdr.corners[2][0], hdr.corners[2][1]),
        Point::new(hdr.corners[3][0], hdr.corners[3][1]),
    ];
    let (auto_w, auto_h) = DistortWarp::perspective_crop_output_size(pts);
    let out_w = hdr.out_width.unwrap_or(auto_w).clamp(1, 16384);
    let out_h = hdr.out_height.unwrap_or(auto_h).clamp(1, 16384);
    let out = if out_w.saturating_mul(out_h) >= 262_144 {
        compositor_render::gpu::gpu_perspective_crop_rgba(
            rgba, hdr.width, hdr.height, pts, out_w, out_h,
        )
        .unwrap_or_else(|| {
            DistortWarp::perspective_crop_rgba(rgba, hdr.width, hdr.height, pts, out_w, out_h)
        })
    } else {
        DistortWarp::perspective_crop_rgba(rgba, hdr.width, hdr.height, pts, out_w, out_h)
    };
    pack_binary_response(
        &serde_json::json!({ "success": true, "width": out_w, "height": out_h }),
        &out,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObjectSelectRawHeader {
    width: u32,
    height: u32,
    seed_x: u32,
    seed_y: u32,
    #[serde(default)]
    options: ObjectSelectOptions,
}

#[tauri::command]
fn vision_object_select_raw(
    request: tauri::ipc::Request<'_>,
    state: State<'_, VisionModelState>,
) -> Result<tauri::ipc::Response, String> {
    let (hdr, rgba): (ObjectSelectRawHeader, &[u8]) = unpack_binary_request(&request)?;
    let preferred = state.active_model_id.lock().ok().and_then(|g| g.clone());
    match select_object_at(
        rgba,
        hdr.width,
        hdr.height,
        hdr.seed_x,
        hdr.seed_y,
        &hdr.options,
        preferred.as_deref(),
    ) {
        Ok((mask, provider)) => pack_binary_response(
            &serde_json::json!({ "success": true, "width": hdr.width, "height": hdr.height, "provider": provider }),
            &mask,
        ),
        Err(e) => pack_binary_response(
            &serde_json::json!({ "success": false, "error": e.to_string() }),
            &[],
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuidedMatteRawHeader {
    width: u32,
    height: u32,
    #[serde(default = "default_guided_r")]
    radius: usize,
    #[serde(default = "default_guided_eps")]
    eps: f32,
    mask_len: usize,
}

fn default_guided_r() -> usize {
    6
}
fn default_guided_eps() -> f32 {
    0.002
}

#[tauri::command]
fn vision_guided_matte_raw(
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let (hdr, body): (GuidedMatteRawHeader, &[u8]) = unpack_binary_request(&request)?;
    let rgba_len = (hdr.width as usize)
        .saturating_mul(hdr.height as usize)
        .saturating_mul(4);
    if body.len() < rgba_len + hdr.mask_len {
        return Err("Truncated guided matte payload".into());
    }
    let rgba = &body[..rgba_len];
    let mask = &body[rgba_len..rgba_len + hdr.mask_len];
    match refine_guided_matte(rgba, mask, hdr.width, hdr.height, hdr.radius, hdr.eps) {
        Ok(refined) => pack_binary_response(
            &serde_json::json!({ "success": true, "width": hdr.width, "height": hdr.height }),
            &refined,
        ),
        Err(e) => pack_binary_response(
            &serde_json::json!({ "success": false, "error": e.to_string() }),
            &[],
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DepthEstimateRawHeader {
    width: u32,
    height: u32,
}

#[tauri::command]
fn vision_estimate_depth_raw(
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let (hdr, rgba): (DepthEstimateRawHeader, &[u8]) = unpack_binary_request(&request)?;
    match estimate_depth_map(rgba, hdr.width, hdr.height, None) {
        Ok((depth, provider)) => pack_binary_response(
            &serde_json::json!({ "success": true, "width": hdr.width, "height": hdr.height, "provider": provider }),
            &depth,
        ),
        Err(e) => pack_binary_response(
            &serde_json::json!({ "success": false, "error": e.to_string() }),
            &[],
        ),
    }
}

#[tauri::command]
fn psd_decode_layers_raw(file_path: String) -> Result<tauri::ipc::Response, String> {
    let bytes = match std::fs::read(&file_path) {
        Ok(b) => b,
        Err(e) => {
            return pack_binary_response(
                &serde_json::json!({ "success": false, "error": e.to_string() }),
                &[],
            );
        }
    };
    match decode_psd_layers(&bytes) {
        Ok(decoded) => {
            let mut layers_meta = Vec::with_capacity(decoded.layers.len());
            let mut payload = Vec::new();
            for l in decoded.layers {
                let byte_len = l.rgba.len();
                payload.extend_from_slice(&l.rgba);
                layers_meta.push(serde_json::json!({
                    "name": l.meta.name,
                    "x": l.meta.bounds.x,
                    "y": l.meta.bounds.y,
                    "width": l.meta.bounds.width,
                    "height": l.meta.bounds.height,
                    "opacity": l.meta.opacity,
                    "blendMode": l.meta.blend_mode,
                    "visible": l.meta.is_visible,
                    "clipping": l.meta.clipping,
                    "isGroup": l.meta.is_group,
                    "sectionDivider": l.meta.section_divider,
                    "parentGroupIndex": l.meta.parent_group_index,
                    "artboardRect": l.meta.artboard_rect,
                    "fillOpacity": l.meta.fill_opacity,
                    "effects": l.meta.effects,
                    "text": l.meta.text,
                    "vectorMask": l.meta.vector_mask,
                    "fillLayer": l.meta.fill_layer,
                    "conversionNotes": l.meta.conversion_notes,
                    "byteLen": byte_len
                }));
            }
            let artboards_meta: Vec<serde_json::Value> = decoded
                .artboards
                .iter()
                .map(|b| {
                    serde_json::json!({
                        "name": b.name,
                        "bounds": {
                            "x": b.bounds.x,
                            "y": b.bounds.y,
                            "width": b.bounds.width,
                            "height": b.bounds.height
                        },
                        "layerIndices": b.layer_indices
                    })
                })
                .collect();
            pack_binary_response(
                &serde_json::json!({
                    "success": true,
                    "width": decoded.doc.width,
                    "height": decoded.doc.height,
                    "resolution": decoded.doc.resolution,
                    "colorMode": decoded.doc.color_mode,
                    "cmykProfileName": decoded.doc.cmyk_profile_name,
                    "layers": layers_meta,
                    "artboards": artboards_meta
                }),
                &payload,
            )
        }
        Err(e) => pack_binary_response(
            &serde_json::json!({ "success": false, "error": e.to_string() }),
            &[],
        ),
    }
}

#[tauri::command]
fn gif_decode_frames_raw(file_path: String) -> Result<tauri::ipc::Response, String> {
    let bytes = match std::fs::read(&file_path) {
        Ok(b) => b,
        Err(e) => {
            return pack_binary_response(
                &serde_json::json!({ "success": false, "error": e.to_string() }),
                &[],
            );
        }
    };
    match decode_gif_frames(&bytes) {
        Ok(decoded) => {
            let mut frames_meta = Vec::with_capacity(decoded.frames.len());
            let mut payload = Vec::new();
            for f in decoded.frames {
                let byte_len = f.rgba.len();
                payload.extend_from_slice(&f.rgba);
                frames_meta.push(serde_json::json!({
                    "width": f.width,
                    "height": f.height,
                    "delayMs": f.delay_ms,
                    "byteLen": byte_len
                }));
            }
            pack_binary_response(
                &serde_json::json!({
                    "success": true,
                    "width": decoded.width,
                    "height": decoded.height,
                    "loopCount": decoded.loop_count,
                    "frames": frames_meta
                }),
                &payload,
            )
        }
        Err(e) => pack_binary_response(
            &serde_json::json!({ "success": false, "error": e.to_string() }),
            &[],
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawGifExportHeader {
    width: u32,
    height: u32,
    #[serde(default)]
    loop_count: u16,
    delays_ms: Vec<u32>,
    default_path: Option<String>,
}

#[tauri::command]
fn gif_export_raw(request: tauri::ipc::Request<'_>) -> Result<ExportTiffResult, String> {
    let (hdr, raw): (RawGifExportHeader, &[u8]) = unpack_binary_request(&request)?;
    let frame_bytes = (hdr.width as usize)
        .checked_mul(hdr.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("GIF dimensions overflow")?;
    if frame_bytes * hdr.delays_ms.len() != raw.len() {
        return Err("GIF binary frame payload length mismatch".into());
    }
    let default_name = hdr
        .default_path
        .unwrap_or_else(|| "Compositor_Animation.gif".to_string());
    let Some(target_path) = rfd::FileDialog::new()
        .set_title("Export Animated GIF")
        .set_file_name(&default_name)
        .add_filter("Animated GIF (*.gif)", &["gif"])
        .save_file()
    else {
        return Ok(ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        });
    };
    let mut frames = Vec::with_capacity(hdr.delays_ms.len());
    for (idx, &delay_ms) in hdr.delays_ms.iter().enumerate() {
        let start = idx * frame_bytes;
        frames.push(GifFrame {
            width: hdr.width,
            height: hdr.height,
            delay_ms,
            rgba: raw[start..start + frame_bytes].to_vec(),
        });
    }
    match encode_gif_frames(hdr.width, hdr.height, &frames, hdr.loop_count) {
        Ok(bytes) => match std::fs::write(&target_path, bytes) {
            Ok(()) => Ok(ExportTiffResult {
                success: true,
                canceled: false,
                path: Some(target_path.to_string_lossy().to_string()),
                error: None,
            }),
            Err(e) => Ok(ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(e.to_string()),
            }),
        },
        Err(e) => Ok(ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        }),
    }
}

#[tauri::command]
fn movie_extract_frame_raw(
    file_path: String,
    time_sec: f64,
    target_width: Option<u32>,
    target_height: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    match extract_movie_frame(&file_path, time_sec, target_width, target_height) {
        Ok(frame) => pack_binary_response(
            &serde_json::json!({
                "success": true,
                "width": frame.width,
                "height": frame.height
            }),
            &frame.rgba,
        ),
        Err(e) => pack_binary_response(
            &serde_json::json!({ "success": false, "error": e.to_string() }),
            &[],
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTrimRectHeader {
    width: u32,
    height: u32,
    #[serde(default)]
    tolerance: u8,
}

#[tauri::command]
fn rust_calculate_trim_rect_raw(
    request: tauri::ipc::Request<'_>,
) -> Result<Option<MaskBounds>, String> {
    let (hdr, pixels): (RawTrimRectHeader, &[u8]) = unpack_binary_request(&request)?;
    let expected = u64::from(hdr.width) * u64::from(hdr.height) * 4;
    if expected == 0 || pixels.len() as u64 != expected {
        return Err("Trim dimensions mismatch".into());
    }
    Ok(calculate_trim_rect(
        pixels,
        hdr.width,
        hdr.height,
        hdr.tolerance,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRemoveBgHeader {
    width: u32,
    height: u32,
    settings: Option<VisionSettings>,
}

#[tauri::command]
async fn rust_remove_background_raw(
    request: tauri::ipc::Request<'_>,
    vision_state: State<'_, VisionModelState>,
) -> Result<tauri::ipc::Response, String> {
    let (hdr, raw): (RawRemoveBgHeader, &[u8]) = unpack_binary_request(&request)?;
    let area = u64::from(hdr.width) * u64::from(hdr.height);
    if !(1..=100_000_000).contains(&area) || raw.len() as u64 != area * 4 {
        return Err("Invalid remove_background dimensions".into());
    }
    let mut pixels = raw.to_vec();
    let active_id = vision_state
        .active_model_id
        .lock()
        .ok()
        .and_then(|g| g.clone());
    tauri::async_runtime::spawn_blocking(move || {
        remove_background_auto(
            &mut pixels,
            hdr.width,
            hdr.height,
            &hdr.settings.unwrap_or_default(),
            active_id.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        Ok(tauri::ipc::Response::new(pixels))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPsdExportLayerMeta {
    name: String,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    opacity: f64,
    blend_mode: String,
    visible: bool,
    clipping: bool,
    byte_len: usize,
    #[serde(default)]
    mask_byte_len: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPsdExportHeader {
    width: u32,
    height: u32,
    #[serde(default = "default_psd_resolution")]
    resolution: u16,
    composite_byte_len: usize,
    layers: Vec<RawPsdExportLayerMeta>,
    default_path: Option<String>,
}

fn default_psd_resolution() -> u16 {
    72
}

#[tauri::command]
fn psd_export_raw(request: tauri::ipc::Request<'_>) -> Result<ExportTiffResult, String> {
    let (hdr, raw): (RawPsdExportHeader, &[u8]) = unpack_binary_request(&request)?;
    let default_name = hdr
        .default_path
        .unwrap_or_else(|| "Compositor_Export.psd".to_string());
    let Some(target_path) = rfd::FileDialog::new()
        .set_title("Export Multi-Layer PSD")
        .set_file_name(&default_name)
        .add_filter("Photoshop Document (*.psd)", &["psd"])
        .save_file()
    else {
        return Ok(ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        });
    };

    let mut off = 0usize;
    let comp_end = off.saturating_add(hdr.composite_byte_len);
    let composite_rgba = raw
        .get(off..comp_end)
        .ok_or("Truncated PSD composite payload")?
        .to_vec();
    off = comp_end;

    let mut layers = Vec::with_capacity(hdr.layers.len());
    for l in hdr.layers {
        let end = off.saturating_add(l.byte_len);
        let rgba = raw
            .get(off..end)
            .ok_or("Truncated PSD layer RGBA payload")?
            .to_vec();
        off = end;
        let mask_alpha = if l.mask_byte_len > 0 {
            let mend = off.saturating_add(l.mask_byte_len);
            let m = raw
                .get(off..mend)
                .ok_or("Truncated PSD layer mask payload")?
                .to_vec();
            off = mend;
            Some(m)
        } else {
            None
        };
        layers.push(PsdExportLayer {
            name: l.name,
            x: l.x,
            y: l.y,
            width: l.width,
            height: l.height,
            opacity: l.opacity,
            blend_mode: l.blend_mode,
            visible: l.visible,
            clipping: l.clipping,
            rgba,
            mask_alpha,
        });
    }

    let doc = PsdExportDocument {
        width: hdr.width,
        height: hdr.height,
        resolution: hdr.resolution,
        layers,
        composite_rgba,
    };
    match encode_psd_layers(&doc) {
        Ok(bytes) => match std::fs::write(&target_path, bytes) {
            Ok(()) => Ok(ExportTiffResult {
                success: true,
                canceled: false,
                path: Some(target_path.to_string_lossy().to_string()),
                error: None,
            }),
            Err(e) => Ok(ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(e.to_string()),
            }),
        },
        Err(e) => Ok(ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        }),
    }
}

const DEFAULT_RAW_MEMORY_BUDGET_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[tauri::command]
async fn raw_probe(file_path: String) -> Result<RawProbeInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        probe_raw_file(&file_path, DEFAULT_RAW_MEMORY_BUDGET_BYTES).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn raw_prepare(
    file_path: String,
    settings: Option<RawDevelopSettings>,
    raw_state: State<'_, RawQueueState>,
) -> Result<(), String> {
    let queue = raw_state.inner().0.clone();
    let cfg = settings.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(mut guard) = queue.lock() {
            guard.prepare(&file_path, cfg, DEFAULT_RAW_MEMORY_BUDGET_BYTES);
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn raw_develop_raw(
    file_path: String,
    settings: Option<RawDevelopSettings>,
    preview_limit: Option<u32>,
    include_deep_16: Option<bool>,
    raw_state: State<'_, RawQueueState>,
) -> Result<tauri::ipc::Response, String> {
    let queue = raw_state.inner().0.clone();
    let cfg = settings.unwrap_or_default();
    let want_deep = include_deep_16.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let decoded = if preview_limit.is_some() {
            decode_raw_file(&file_path, &cfg, preview_limit)
        } else if let Ok(mut guard) = queue.lock() {
            guard.take_or_decode(&file_path, &cfg)
        } else {
            decode_raw_file(&file_path, &cfg, None)
        };
        match decoded {
            Ok(img) => {
                let rgba8_len = img.rgba8.len();
                let mut payload = Vec::with_capacity(
                    rgba8_len + if want_deep { img.rgba16.len() * 2 } else { 0 },
                );
                payload.extend_from_slice(&img.rgba8);
                let mut rgba16_byte_len = 0usize;
                if want_deep {
                    rgba16_byte_len = img.rgba16.len() * 2;
                    for &v in &img.rgba16 {
                        payload.extend_from_slice(&v.to_le_bytes());
                    }
                }
                pack_binary_response(
                    &serde_json::json!({
                        "success": true,
                        "width": img.width,
                        "height": img.height,
                        "cameraModel": img.camera_model,
                        "asShotWb": img.as_shot_wb,
                        "rgba8Len": rgba8_len,
                        "rgba16ByteLen": rgba16_byte_len
                    }),
                    &payload,
                )
            }
            Err(e) => pack_binary_response(
                &serde_json::json!({ "success": false, "error": e.to_string() }),
                &[],
            ),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn raw_release(file_path: String, raw_state: State<'_, RawQueueState>) -> Result<(), String> {
    if let Ok(mut guard) = raw_state.inner().0.lock() {
        guard.release(&file_path);
    }
    Ok(())
}

#[tauri::command]
async fn pdf_decode_pages_raw(
    file_path: String,
    dpi: Option<f32>,
    fit_width: Option<u32>,
    fit_height: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    let eff_dpi = dpi.unwrap_or(DEFAULT_PDF_IMPORT_DPI);
    let fit_canvas = match (fit_width, fit_height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
        _ => None,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = match std::fs::read(&file_path) {
            Ok(b) => b,
            Err(e) => {
                return pack_binary_response(
                    &serde_json::json!({ "success": false, "error": e.to_string() }),
                    &[],
                );
            }
        };
        match decode_pdf_pages(&bytes, eff_dpi, fit_canvas) {
            Ok(decoded) => {
                let mut pages_meta = Vec::with_capacity(decoded.pages.len());
                let mut payload = Vec::new();
                for page in decoded.pages {
                    let byte_len = page.rgba.len();
                    payload.extend_from_slice(&page.rgba);
                    pages_meta.push(serde_json::json!({
                        "pageNumber": page.page_number,
                        "width": page.width,
                        "height": page.height,
                        "byteLen": byte_len
                    }));
                }
                pack_binary_response(
                    &serde_json::json!({
                        "success": true,
                        "dpi": decoded.dpi,
                        "pages": pages_meta
                    }),
                    &payload,
                )
            }
            Err(e) => pack_binary_response(
                &serde_json::json!({ "success": false, "error": e.to_string() }),
                &[],
            ),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cmyk_list_profiles() -> Vec<CmykProfileInfo> {
    list_cmyk_profiles()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCmykProofHeader {
    width: u32,
    height: u32,
    profile_id: Option<String>,
    #[serde(default = "default_true_flag")]
    proof_colors: bool,
    #[serde(default)]
    gamut_warning: bool,
}

fn default_true_flag() -> bool {
    true
}

#[tauri::command]
async fn cmyk_soft_proof_raw(
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let (hdr, raw): (RawCmykProofHeader, &[u8]) = unpack_binary_request(&request)?;
    let expected = u64::from(hdr.width) * u64::from(hdr.height) * 4;
    if expected == 0 || raw.len() as u64 != expected {
        return Err("Invalid CMYK soft proof buffer dimensions".into());
    }
    let mut pixels = raw.to_vec();
    tauri::async_runtime::spawn_blocking(move || {
        let (_, profile_bytes) =
            resolve_cmyk_profile_bytes(hdr.profile_id.as_deref()).map_err(|e| e.to_string())?;
        apply_soft_proof_rgba(
            &mut pixels,
            &profile_bytes,
            hdr.proof_colors,
            hdr.gamut_warning,
        )
        .map_err(|e| e.to_string())?;
        Ok(tauri::ipc::Response::new(pixels))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCmykExportHeader {
    format: String,
    width: u32,
    height: u32,
    #[serde(default = "default_cmyk_dpi")]
    dpi: u16,
    #[serde(default = "default_cmyk_quality")]
    quality: u8,
    profile_id: Option<String>,
    default_path: Option<String>,
}

fn default_cmyk_dpi() -> u16 {
    300
}

fn default_cmyk_quality() -> u8 {
    92
}

#[tauri::command]
fn cmyk_export_raw(request: tauri::ipc::Request<'_>) -> Result<ExportTiffResult, String> {
    let (hdr, pixels): (RawCmykExportHeader, &[u8]) = unpack_binary_request(&request)?;
    let fmt = hdr.format.to_ascii_lowercase();
    let (title, fallback_name, filter_name, exts): (&str, &str, &str, &[&str]) = match fmt.as_str()
    {
        "tiff" | "tif" => (
            "Export CMYK TIFF",
            "Compositor_CMYK.tif",
            "CMYK TIFF Image (*.tif, *.tiff)",
            &["tif", "tiff"],
        ),
        "jpeg" | "jpg" => (
            "Export CMYK JPEG",
            "Compositor_CMYK.jpg",
            "CMYK JPEG Image (*.jpg, *.jpeg)",
            &["jpg", "jpeg"],
        ),
        "pdf" => (
            "Export CMYK PDF",
            "Compositor_CMYK.pdf",
            "CMYK PDF Document (*.pdf)",
            &["pdf"],
        ),
        _ => return Err(format!("Unsupported CMYK export format: {}", hdr.format)),
    };
    let default_name = hdr
        .default_path
        .unwrap_or_else(|| fallback_name.to_string());
    let Some(target_path) = rfd::FileDialog::new()
        .set_title(title)
        .set_file_name(&default_name)
        .add_filter(filter_name, exts)
        .save_file()
    else {
        return Ok(ExportTiffResult {
            success: false,
            canceled: true,
            path: None,
            error: None,
        });
    };

    let (_, profile_bytes) =
        resolve_cmyk_profile_bytes(hdr.profile_id.as_deref()).map_err(|e| e.to_string())?;
    let encoded = match fmt.as_str() {
        "tiff" | "tif" => encode_tiff_cmyk(pixels, hdr.width, hdr.height, hdr.dpi, &profile_bytes),
        "jpeg" | "jpg" => {
            encode_jpeg_cmyk(pixels, hdr.width, hdr.height, hdr.quality, &profile_bytes)
        }
        _ => encode_pdf_cmyk(pixels, hdr.width, hdr.height, hdr.dpi, &profile_bytes),
    };
    match encoded {
        Ok(bytes) => match std::fs::write(&target_path, bytes) {
            Ok(()) => Ok(ExportTiffResult {
                success: true,
                canceled: false,
                path: Some(target_path.to_string_lossy().to_string()),
                error: None,
            }),
            Err(e) => Ok(ExportTiffResult {
                success: false,
                canceled: false,
                path: None,
                error: Some(e.to_string()),
            }),
        },
        Err(e) => Ok(ExportTiffResult {
            success: false,
            canceled: false,
            path: None,
            error: Some(e.to_string()),
        }),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(ProjectWatcherState::default())
        .manage(CloseGuardState::default())
        .manage(MenuCheckItems::default())
        .manage(VisionModelState::default())
        .manage(RawQueueState::default())
        .manage(raster_ipc::Documents::default())
        .setup(|app| {
            let check_registry = app.state::<MenuCheckItems>();
            let menu = build_app_menu(app.handle(), &check_registry)?;
            app.set_menu(menu)?;

            if let Some(win) = app.get_webview_window("main") {
                let initial = load_window_state().unwrap_or_default();
                let restored_state = Arc::new(Mutex::new(initial.clone()));
                if initial.maximized {
                    let _ = win.maximize();
                } else {
                    let _ = win.unmaximize();
                    if initial.width >= 960 && initial.height >= 640 {
                        let _ = win.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
                            initial.width,
                            initial.height,
                        )));
                        if initial.x > -8000
                            && initial.x < 16000
                            && initial.y > -8000
                            && initial.y < 16000
                        {
                            let _ = win.set_position(tauri::Position::Physical(
                                tauri::PhysicalPosition::new(initial.x, initial.y),
                            ));
                        }
                    }
                }

                let win_clone = win.clone();
                let state_clone = Arc::clone(&restored_state);
                win.on_window_event(move |event| match event {
                    tauri::WindowEvent::Moved(pos) => {
                        if win_clone.is_minimized().unwrap_or(false) {
                            return;
                        }
                        if let Ok(is_max) = win_clone.is_maximized() {
                            if let Ok(mut st) = state_clone.lock() {
                                st.maximized = is_max;
                                if !is_max && pos.x > -8000 && pos.y > -8000 {
                                    st.x = pos.x;
                                    st.y = pos.y;
                                }
                            }
                        }
                    }
                    tauri::WindowEvent::Resized(size) => {
                        if win_clone.is_minimized().unwrap_or(false) {
                            return;
                        }
                        if let Ok(is_max) = win_clone.is_maximized() {
                            if let Ok(mut st) = state_clone.lock() {
                                st.maximized = is_max;
                                if !is_max && size.width >= 320 && size.height >= 240 {
                                    st.width = size.width;
                                    st.height = size.height;
                                }
                            }
                        }
                    }
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        if let Ok(mut st) = state_clone.lock() {
                            if !win_clone.is_minimized().unwrap_or(false) {
                                if let Ok(is_max) = win_clone.is_maximized() {
                                    st.maximized = is_max;
                                }
                                if !st.maximized {
                                    if let Ok(pos) = win_clone.outer_position() {
                                        if pos.x > -8000 && pos.y > -8000 {
                                            st.x = pos.x;
                                            st.y = pos.y;
                                        }
                                    }
                                    if let Ok(size) = win_clone.inner_size() {
                                        if size.width >= 320 && size.height >= 240 {
                                            st.width = size.width;
                                            st.height = size.height;
                                        }
                                    }
                                }
                            }
                            save_window_state(&st);
                        }
                        if win_clone.state::<CloseGuardState>().hold(&win_clone) {
                            api.prevent_close();
                        }
                    }
                    _ => {}
                });
            }

            app.on_menu_event(|app_handle, event| {
                let id = event.id().as_ref();
                let (action, data) = match id {
                    "rulers" | "guides" | "grid" | "snap" | "snapGrid" => {
                        let checked = app_handle
                            .state::<MenuCheckItems>()
                            .items
                            .lock()
                            .ok()
                            .and_then(|m| m.get(id).and_then(|c| c.is_checked().ok()));
                        let act = match id {
                            "rulers" => "toggle-rulers",
                            "guides" => "toggle-guides",
                            "grid" => "toggle-grid",
                            "snap" => "toggle-snap",
                            _ => "toggle-snap-grid",
                        };
                        (act.to_string(), checked.map(serde_json::Value::Bool))
                    }
                    other => (other.to_string(), None),
                };
                let _ = app_handle.emit("menu-action", MenuActionPayload { action, data });
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            window_minimize,
            window_maximize,
            window_close,
            window_guard_close,
            window_close_seen,
            window_close_confirmed,
            export_mac_project,
            recovery_save,
            recovery_list,
            recovery_load,
            recovery_discard,
            dialog_open_file,
            dialog_save_file,
            check_for_updates,
            check_paths_exist,
            fs_read_file,
            image_decode,
            image_decode_raw,
            image_export_tiff,
            image_export_webp,
            image_export_raw,
            gif_decode_frames,
            gif_decode_frames_raw,
            gif_export_frames,
            gif_export_raw,
            movie_probe,
            movie_extract_frame,
            movie_extract_frame_raw,
            movie_export_processed,
            project_watch,
            set_menu_state,
            comp_inspect,
            comp_load,
            comp_save,
            rust_apply_gaussian_blur,
            rust_apply_curves,
            rust_apply_levels,
            rust_apply_dither,
            rust_blend_pixels,
            rust_apply_camera_raw,
            rust_apply_motion_blur,
            rust_apply_add_noise,
            rust_apply_film_grain,
            rust_apply_exposure,
            rust_apply_gradient_map,
            rust_apply_hue_saturation,
            rust_apply_invert,
            rust_apply_sharpen,
            rust_apply_vignette,
            rust_apply_bloom_glow,
            rust_apply_scanlines,
            rust_apply_color_overlay,
            rust_apply_outer_glow,
            rust_apply_inner_glow,
            rust_warp_perspective,
            rust_apply_stroke,
            rust_apply_drop_shadow,
            rust_apply_inner_shadow,
            rust_magic_wand,
            rust_apply_blur_brush,
            rust_apply_spot_healing,
            rust_apply_content_aware_fill,
            rust_calculate_trim_rect,
            rust_calculate_trim_rect_raw,
            rust_resize_bilinear,
            raster_ipc::raster_commit,
            raster_ipc::raster_update_scene,
            raster_ipc::raster_mutate,
            raster_ipc::raster_read,
            raster_ipc::raster_read_region,
            raster_ipc::raster_memory_stats,
            raster_ipc::raster_close,
            rust_subject_raw,
            rust_select_subject,
            rust_remove_background,
            rust_remove_background_raw,
            vision_list_models,
            vision_download_model,
            vision_delete_model,
            vision_set_active_model,
            vision_object_select_raw,
            vision_guided_matte_raw,
            vision_estimate_depth_raw,
            perspective_crop_raw,
            psd_inspect,
            psd_decode_layers,
            psd_decode_layers_raw,
            psd_export_raw,
            pdf_decode_pages_raw,
            raw_probe,
            raw_prepare,
            raw_develop_raw,
            raw_release,
            cmyk_list_profiles,
            cmyk_soft_proof_raw,
            cmyk_export_raw,
            fonts::list_system_fonts,
            rust_apply_clone_stamp,
            rust_apply_filter_raw,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Compositor Tauri application");
}

#[cfg(test)]
mod binary_op_tests {
    use super::{is_newer_version, run_pixel_operation};
    use serde_json::json;
    use tauri::ipc::IpcResponse;

    #[test]
    fn semver_update_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("1.4.0", "v1.5.0"));
        assert!(is_newer_version("1.4.0", "2.0.0"));
        assert!(!is_newer_version("1.4.0", "v1.4.0"));
        assert!(!is_newer_version("1.4.0", "v1.3.9"));
        assert!(is_newer_version("1.4.0", "v1.4.1-beta"));
    }

    fn extract_bytes(resp: tauri::ipc::Response) -> Vec<u8> {
        match resp.body().expect("response body") {
            tauri::ipc::InvokeResponseBody::Raw(b) => b,
            tauri::ipc::InvokeResponseBody::Json(s) => s.into_bytes(),
        }
    }

    #[test]
    fn binary_brush_respects_selection_mask_and_erase() {
        // 3x1 transparent image + 3-byte selection mask (only pixel 0 selected)
        let mut raw = vec![0u8; 12];
        raw.extend_from_slice(&[255, 0, 0]);
        let spec = json!({
            "op": "brush",
            "width": 3,
            "height": 1,
            "maskLen": 3,
            "brush": {
                "color": [100, 150, 200],
                "radius": 2.0,
                "hardness": 1.0,
                "opacity": 1.0,
                "erase": false,
                "points": [[1.5, 0.5]]
            }
        });
        let out = extract_bytes(run_pixel_operation(spec, raw).expect("brush op"));
        assert_eq!(&out[0..4], &[100, 150, 200, 255]);
        assert_eq!(&out[4..12], &[0u8; 8]);
    }

    #[test]
    fn binary_gradient_and_selection_ops_roundtrip() {
        let grad_spec = json!({
            "op": "gradient",
            "width": 3,
            "height": 1,
            "maskLen": 0,
            "gradient": {
                "start": [0.5, 0.5],
                "end": [2.5, 0.5],
                "from": [0, 0, 0],
                "to": [255, 255, 255],
                "radial": false
            }
        });
        let grad = extract_bytes(run_pixel_operation(grad_spec, vec![0u8; 12]).expect("gradient"));
        assert_eq!(grad[0], 0);
        assert_eq!(grad[4], 128);
        assert_eq!(grad[8], 255);

        let inv = extract_bytes(
            run_pixel_operation(
                json!({ "op": "selection_invert", "width": 2, "height": 2 }),
                vec![255, 0, 128, 255],
            )
            .expect("invert"),
        );
        assert_eq!(inv, vec![0, 255, 127, 0]);

        // Contract with negative radius
        let contracted = extract_bytes(
            run_pixel_operation(
                json!({ "op": "selection_grow", "width": 3, "height": 3, "radius": -1.0 }),
                vec![255; 9],
            )
            .expect("contract"),
        );
        assert_eq!(contracted[4], 255);
        assert_eq!(contracted[0], 0);
    }

    #[test]
    fn binary_op_rejects_mismatched_dimensions_and_oversized_area() {
        let err = run_pixel_operation(
            json!({ "op": "invert", "width": 20000, "height": 20000 }),
            vec![0u8; 16],
        );
        assert!(err.is_err());

        let err2 = run_pixel_operation(
            json!({ "op": "selection_invert", "width": 4, "height": 4 }),
            vec![0u8; 4],
        );
        assert!(err2.is_err());
    }
}
