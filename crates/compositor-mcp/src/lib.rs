//! Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio for Compositor.
//! Exposes native Rust inspection, creation, filtering, Vision background removal,
//! Animated GIF export, and Movie frame extraction to Claude, Codex, and Antigravity.

use compositor_format::{
    decode_image_file, encode_gif_frames, encode_jpeg, encode_png, encode_tiff, encode_webp,
    extract_movie_frame, probe_movie, read_psd, CompDimensions, CompDocument, CompLayerRecord,
    CompLayerTransform, CompManifest, CompPackage, GifFrame, COMP_FORMAT_ID,
};
use compositor_render::{
    apply_bloom_glow, apply_dither, apply_exposure, apply_gaussian_blur, apply_lens_effects,
    apply_levels, apply_pixelate, apply_progressive_blur, apply_reduce_noise, apply_retro_print,
    apply_rgb_split, apply_scanlines, apply_sharpen, apply_tonal_contrast, apply_vignette,
    apply_volumetric_light, invert, DitherMethod, DitherPalette, LensEffectsSettings,
    VolumetricLightSettings,
};
use compositor_vision::{remove_background, VisionSettings};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
pub const SERVER_NAME: &str = "compositor-mcp";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Returns the MCP `tools/list` schema for all native Compositor tools.
pub fn tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "inspect_comp",
                "description": "Inspect a Compositor (.comp v1–v25) project file and return its dimensions, version, guides, and layer tree.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Path to the .comp file" }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "inspect_psd",
                "description": "Inspect a Photoshop PSD/PSB file and return dimensions, color mode, resolution, and layer metadata.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Path to the .psd or .psb file" }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "create_comp",
                "description": "Create a new .comp project with a solid RGBA background layer.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "outputPath": { "type": "string", "description": "Destination .comp file path" },
                        "width": { "type": "integer", "minimum": 1, "maximum": 16384 },
                        "height": { "type": "integer", "minimum": 1, "maximum": 16384 },
                        "backgroundColor": {
                            "type": "array",
                            "items": { "type": "integer" },
                            "description": "Optional [r, g, b, a] background color (defaults to white opaque)"
                        }
                    },
                    "required": ["outputPath", "width", "height"]
                }
            },
            {
                "name": "apply_filter",
                "description": "Apply a Rayon-accelerated Compositor Rust filter (gaussian_blur, sharpen, invert, levels, exposure, pixelate, rgb_split, progressive_blur, tonal_contrast, reduce_noise, retro_print, lens_effects, volumetric_light, vignette, dither, scanlines, bloom_glow) to an image and save to PNG/JPEG/WebP/TIFF.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "inputPath": { "type": "string" },
                        "outputPath": { "type": "string" },
                        "filter": { "type": "string" },
                        "params": { "type": "object" }
                    },
                    "required": ["inputPath", "outputPath", "filter"]
                }
            },
            {
                "name": "remove_background",
                "description": "Run Compositor's native Rust Vision segmentation to remove the background of an image and export a transparent PNG.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "inputPath": { "type": "string" },
                        "outputPath": { "type": "string" }
                    },
                    "required": ["inputPath", "outputPath"]
                }
            },
            {
                "name": "export_gif",
                "description": "Encode a sequence of same-sized images into an animated GIF with configurable frame delay (ms) and loop count.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "framePaths": { "type": "array", "items": { "type": "string" } },
                        "outputPath": { "type": "string" },
                        "delayMs": { "type": "integer", "default": 100 },
                        "loopCount": { "type": "integer", "default": 0 }
                    },
                    "required": ["framePaths", "outputPath"]
                }
            },
            {
                "name": "probe_movie",
                "description": "Probe a video file (MP4/MOV/WebM/MKV) via ffprobe and return resolution, duration, FPS, codec, and audio presence.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "extract_movie_frame",
                "description": "Extract a single video frame at timeSec via ffmpeg and save it as PNG/WebP/JPEG.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "outputPath": { "type": "string" },
                        "timeSec": { "type": "number", "default": 0.0 },
                        "width": { "type": "integer" },
                        "height": { "type": "integer" }
                    },
                    "required": ["path", "outputPath"]
                }
            }
        ]
    })
}

fn encode_by_extension(
    rgba: &[u8],
    width: u32,
    height: u32,
    output_path: &Path,
) -> Result<Vec<u8>, String> {
    let ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => encode_jpeg(rgba, width, height, 90).map_err(|e| e.to_string()),
        "webp" => encode_webp(rgba, width, height).map_err(|e| e.to_string()),
        "tif" | "tiff" => encode_tiff(rgba, width, height).map_err(|e| e.to_string()),
        _ => encode_png(rgba, width, height).map_err(|e| e.to_string()),
    }
}

fn tool_text_ok(payload: Value) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
            }
        ],
        "isError": false
    })
}

fn tool_text_err(message: impl Into<String>) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": message.into()
            }
        ],
        "isError": true
    })
}

fn execute_tool(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "inspect_comp" => {
            let path = args["path"]
                .as_str()
                .ok_or_else(|| "Missing 'path'".to_string())?;
            let doc = CompPackage::load(path).map_err(|e| e.to_string())?;
            Ok(json!({
                "version": doc.manifest.version,
                "dimensions": doc.manifest.canvas_dimensions(),
                "resolution": doc.manifest.resolution,
                "layerCount": doc.manifest.layers.len(),
                "assetCount": doc.assets.len(),
                "manifest": doc.manifest
            }))
        }
        "inspect_psd" => {
            let path = args["path"]
                .as_str()
                .ok_or_else(|| "Missing 'path'".to_string())?;
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            let psd = read_psd(&bytes).map_err(|e| e.to_string())?;
            serde_json::to_value(&psd).map_err(|e| e.to_string())
        }
        "create_comp" => {
            let out_path = args["outputPath"]
                .as_str()
                .ok_or_else(|| "Missing 'outputPath'".to_string())?;
            let width = args["width"].as_u64().unwrap_or(0);
            let height = args["height"].as_u64().unwrap_or(0);
            if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
                return Err("Canvas dimensions must be in 1..=16384".into());
            }
            let (width, height) = (width as u32, height as u32);
            let bg: [u8; 4] = args["backgroundColor"]
                .as_array()
                .filter(|a| a.len() == 4)
                .map(|a| {
                    [
                        a[0].as_u64().unwrap_or(255) as u8,
                        a[1].as_u64().unwrap_or(255) as u8,
                        a[2].as_u64().unwrap_or(255) as u8,
                        a[3].as_u64().unwrap_or(255) as u8,
                    ]
                })
                .unwrap_or([255, 255, 255, 255]);
            let rgba = bg.repeat((width as usize) * (height as usize));
            let png = encode_png(&rgba, width, height).map_err(|e| e.to_string())?;
            let layer_id = "00000000-0000-4000-8000-000000000001".to_string();
            let image_file = format!("{layer_id}.png");

            let manifest = CompManifest {
                format: COMP_FORMAT_ID.to_string(),
                version: 25,
                color_space: "sRGB".to_string(),
                uuid: "00000000-0000-4000-8000-000000000000".to_string(),
                dimensions: Some(CompDimensions { width, height }),
                width: None,
                height: None,
                resolution: 72.0,
                active_layer_uuid: Some(layer_id.clone()),
                guides: None,
                layers: vec![CompLayerRecord {
                    uuid: layer_id,
                    name: "Background".to_string(),
                    visible: true,
                    opacity: 1.0,
                    blend_mode: "Normal".to_string(),
                    transform: Some(CompLayerTransform {
                        x: 0.0,
                        y: 0.0,
                        width: width as f64,
                        height: height as f64,
                        rotation: 0.0,
                        flip_x: false,
                        flip_y: false,
                    }),
                    is_group: None,
                    parent_id: None,
                    mask_source_id: None,
                    image_file: Some(image_file.clone()),
                    mask_file: None,
                    mask_enabled: None,
                    mask_linked: None,
                    mask_placement: None,
                    adjustment: None,
                    shape: None,
                    text: None,
                    effects: None,
                    filter_layer_settings: None,
                    gif: None,
                    movie: None,
                }],
            };

            let mut assets = HashMap::new();
            assets.insert(image_file, png);
            CompPackage::save(out_path, &CompDocument { manifest, assets })
                .map_err(|e| e.to_string())?;
            Ok(json!({ "created": out_path, "width": width, "height": height, "version": 25 }))
        }
        "apply_filter" => {
            let in_path = args["inputPath"]
                .as_str()
                .ok_or_else(|| "Missing 'inputPath'".to_string())?;
            let out_path = args["outputPath"]
                .as_str()
                .ok_or_else(|| "Missing 'outputPath'".to_string())?;
            let filter = args["filter"]
                .as_str()
                .ok_or_else(|| "Missing 'filter'".to_string())?;
            let p = &args["params"];

            let mut img = decode_image_file(in_path).map_err(|e| e.to_string())?;
            let (w, h) = (img.width, img.height);
            match filter {
                "invert" => invert(&mut img.rgba),
                "gaussian_blur" => apply_gaussian_blur(
                    &mut img.rgba,
                    w,
                    h,
                    p["radius"].as_f64().unwrap_or(5.0) as f32,
                    p["preserveTransparency"].as_bool().unwrap_or(true),
                ),
                "sharpen" => apply_sharpen(
                    &mut img.rgba,
                    w,
                    h,
                    p["amount"].as_f64().unwrap_or(0.6) as f32,
                ),
                "levels" => apply_levels(
                    &mut img.rgba,
                    p["blackPoint"].as_f64().unwrap_or(0.0) as f32,
                    p["gamma"].as_f64().unwrap_or(1.0) as f32,
                    p["whitePoint"].as_f64().unwrap_or(255.0) as f32,
                    p["outBlack"].as_f64().unwrap_or(0.0) as f32,
                    p["outWhite"].as_f64().unwrap_or(255.0) as f32,
                ),
                "exposure" => apply_exposure(
                    &mut img.rgba,
                    p["exposure"].as_f64().unwrap_or(0.0) as f32,
                    p["offset"].as_f64().unwrap_or(0.0) as f32,
                    p["gamma"].as_f64().unwrap_or(1.0) as f32,
                ),
                "pixelate" => apply_pixelate(
                    &mut img.rgba,
                    w,
                    h,
                    p["cellSize"].as_f64().unwrap_or(8.0) as f32,
                ),
                "rgb_split" => apply_rgb_split(
                    &mut img.rgba,
                    w,
                    h,
                    p["distance"].as_f64().unwrap_or(8.0) as f32,
                    p["angle"].as_f64().unwrap_or(0.0) as f32,
                    p["radial"].as_bool().unwrap_or(false),
                    p["cx"].as_f64().unwrap_or(0.5) as f32,
                    p["cy"].as_f64().unwrap_or(0.5) as f32,
                    p["reach"].as_f64().unwrap_or(1.0) as f32,
                ),
                "progressive_blur" => apply_progressive_blur(
                    &mut img.rgba,
                    w,
                    h,
                    p["fromRadius"].as_f64().unwrap_or(0.0) as f32,
                    p["toRadius"].as_f64().unwrap_or(12.0) as f32,
                    p["startX"].as_f64().unwrap_or(0.5) as f32,
                    p["startY"].as_f64().unwrap_or(0.0) as f32,
                    p["endX"].as_f64().unwrap_or(0.5) as f32,
                    p["endY"].as_f64().unwrap_or(1.0) as f32,
                    p["radial"].as_bool().unwrap_or(false),
                    p["inverted"].as_bool().unwrap_or(false),
                ),
                "tonal_contrast" => apply_tonal_contrast(
                    &mut img.rgba,
                    w,
                    h,
                    p["amount"].as_f64().unwrap_or(0.5) as f32,
                    p["radius"].as_f64().unwrap_or(8.0) as f32,
                    p["shadows"].as_f64().unwrap_or(1.0) as f32,
                    p["midtones"].as_f64().unwrap_or(1.0) as f32,
                    p["highlights"].as_f64().unwrap_or(1.0) as f32,
                ),
                "reduce_noise" => apply_reduce_noise(
                    &mut img.rgba,
                    w,
                    h,
                    p["strength"].as_f64().unwrap_or(0.5) as f32,
                    p["details"].as_f64().unwrap_or(0.3) as f32,
                    p["color"].as_f64().unwrap_or(0.5) as f32,
                ),
                "retro_print" => apply_retro_print(
                    &mut img.rgba,
                    w,
                    h,
                    p["dotSize"].as_f64().unwrap_or(6.0) as f32,
                    p["inkWear"].as_f64().unwrap_or(0.2) as f32,
                    p["grain"].as_f64().unwrap_or(0.15) as f32,
                    p["glow"].as_f64().unwrap_or(0.1) as f32,
                ),
                "lens_effects" => {
                    let settings: LensEffectsSettings =
                        serde_json::from_value(p.clone()).unwrap_or_default();
                    apply_lens_effects(&mut img.rgba, w, h, &settings);
                }
                "volumetric_light" => {
                    let settings: VolumetricLightSettings =
                        serde_json::from_value(p.clone()).unwrap_or_default();
                    apply_volumetric_light(&mut img.rgba, w, h, &settings);
                }
                "vignette" => apply_vignette(
                    &mut img.rgba,
                    w,
                    h,
                    p["amount"].as_f64().unwrap_or(0.5) as f32,
                    p["radius"].as_f64().unwrap_or(0.8) as f32,
                    p["roundness"].as_f64().unwrap_or(1.0) as f32,
                ),
                "bloom_glow" => apply_bloom_glow(
                    &mut img.rgba,
                    p["threshold"].as_f64().unwrap_or(180.0) as f32,
                    p["intensity"].as_f64().unwrap_or(0.6) as f32,
                ),
                "scanlines" => apply_scanlines(
                    &mut img.rgba,
                    w,
                    h,
                    p["spacing"].as_u64().unwrap_or(4) as usize,
                    p["lineWidth"].as_u64().unwrap_or(1) as usize,
                    p["intensity"].as_f64().unwrap_or(0.5) as f32,
                    p["horizontal"].as_bool().unwrap_or(true),
                    p["glow"].as_f64().unwrap_or(0.0) as f32,
                    p["blackLevel"].as_f64().unwrap_or(0.0) as f32,
                ),
                "dither" => apply_dither(
                    &mut img.rgba,
                    w,
                    h,
                    DitherMethod::Bayer4,
                    DitherPalette::Mono,
                    p["spread"].as_f64().unwrap_or(64.0) as f32,
                    p["chunky"].as_u64().unwrap_or(1) as usize,
                ),
                other => return Err(format!("Unsupported filter: {other}")),
            }

            let out_bytes = encode_by_extension(&img.rgba, w, h, Path::new(out_path))?;
            std::fs::write(out_path, out_bytes).map_err(|e| e.to_string())?;
            Ok(json!({ "outputPath": out_path, "width": w, "height": h, "filter": filter }))
        }
        "remove_background" => {
            let in_path = args["inputPath"]
                .as_str()
                .ok_or_else(|| "Missing 'inputPath'".to_string())?;
            let out_path = args["outputPath"]
                .as_str()
                .ok_or_else(|| "Missing 'outputPath'".to_string())?;
            let mut img = decode_image_file(in_path).map_err(|e| e.to_string())?;
            remove_background(
                &mut img.rgba,
                img.width,
                img.height,
                &VisionSettings::default(),
            )
            .map_err(|e| e.to_string())?;
            let png = encode_png(&img.rgba, img.width, img.height).map_err(|e| e.to_string())?;
            std::fs::write(out_path, png).map_err(|e| e.to_string())?;
            Ok(json!({ "outputPath": out_path, "width": img.width, "height": img.height }))
        }
        "export_gif" => {
            let frame_paths = args["framePaths"]
                .as_array()
                .ok_or_else(|| "Missing 'framePaths' array".to_string())?;
            let out_path = args["outputPath"]
                .as_str()
                .ok_or_else(|| "Missing 'outputPath'".to_string())?;
            let delay_ms = args["delayMs"].as_u64().unwrap_or(100) as u32;
            let loop_count = args["loopCount"].as_u64().unwrap_or(0) as u16;
            if frame_paths.is_empty() {
                return Err("framePaths must not be empty".into());
            }
            let mut frames = Vec::with_capacity(frame_paths.len());
            let mut dim = (0u32, 0u32);
            for (idx, v) in frame_paths.iter().enumerate() {
                let p = v
                    .as_str()
                    .ok_or_else(|| format!("framePaths[{idx}] must be a string"))?;
                let decoded = decode_image_file(p).map_err(|e| e.to_string())?;
                if idx == 0 {
                    dim = (decoded.width, decoded.height);
                } else if (decoded.width, decoded.height) != dim {
                    return Err(format!(
                        "Frame {idx} dimensions {}x{} do not match first frame {}x{}",
                        decoded.width, decoded.height, dim.0, dim.1
                    ));
                }
                frames.push(GifFrame {
                    width: decoded.width,
                    height: decoded.height,
                    delay_ms,
                    rgba: decoded.rgba,
                });
            }
            let gif_bytes =
                encode_gif_frames(dim.0, dim.1, &frames, loop_count).map_err(|e| e.to_string())?;
            std::fs::write(out_path, gif_bytes).map_err(|e| e.to_string())?;
            Ok(json!({
                "outputPath": out_path,
                "width": dim.0,
                "height": dim.1,
                "frameCount": frames.len()
            }))
        }
        "probe_movie" => {
            let path = args["path"]
                .as_str()
                .ok_or_else(|| "Missing 'path'".to_string())?;
            let info = probe_movie(path).map_err(|e| e.to_string())?;
            serde_json::to_value(&info).map_err(|e| e.to_string())
        }
        "extract_movie_frame" => {
            let path = args["path"]
                .as_str()
                .ok_or_else(|| "Missing 'path'".to_string())?;
            let out_path = args["outputPath"]
                .as_str()
                .ok_or_else(|| "Missing 'outputPath'".to_string())?;
            let time_sec = args["timeSec"].as_f64().unwrap_or(0.0);
            let w = args["width"].as_u64().map(|v| v as u32);
            let h = args["height"].as_u64().map(|v| v as u32);
            let frame = extract_movie_frame(path, time_sec, w, h).map_err(|e| e.to_string())?;
            let out_bytes =
                encode_by_extension(&frame.rgba, frame.width, frame.height, Path::new(out_path))?;
            std::fs::write(out_path, out_bytes).map_err(|e| e.to_string())?;
            Ok(json!({
                "outputPath": out_path,
                "width": frame.width,
                "height": frame.height,
                "timeSec": time_sec
            }))
        }
        other => Err(format!("Unknown tool: {other}")),
    }
}

/// Processes a single MCP JSON-RPC 2.0 request line and returns an optional response
/// (`None` for JSON-RPC notifications that carry no `id`).
pub fn handle_jsonrpc_line(line: &str) -> Option<JsonRpcResponse> {
    let req: JsonRpcRequest = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                -32700,
                format!("Parse error: {e}"),
            ));
        }
    };

    let id = req.id?;

    match req.method.as_str() {
        "initialize" => Some(JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false }
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                }
            }),
        )),
        "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
        "tools/list" => Some(JsonRpcResponse::ok(id, tool_definitions())),
        "resources/list" => Some(JsonRpcResponse::ok(
            id,
            json!({
                "resources": [
                    {
                        "uri": "compositor://capabilities",
                        "name": "Compositor Engine Capabilities",
                        "mimeType": "application/json"
                    }
                ]
            }),
        )),
        "resources/read" => {
            let uri = req
                .params
                .as_ref()
                .and_then(|p| p["uri"].as_str())
                .unwrap_or("");
            if uri == "compositor://capabilities" {
                let cap = json!({
                    "compVersions": "v1-v25",
                    "formats": ["comp", "psd", "psb", "png", "jpeg", "webp", "tiff", "gif", "heic", "mp4", "webm"],
                    "filters": [
                        "gaussian_blur", "sharpen", "invert", "levels", "exposure",
                        "pixelate", "rgb_split", "progressive_blur", "tonal_contrast",
                        "reduce_noise", "retro_print", "lens_effects", "volumetric_light",
                        "vignette", "dither", "scanlines", "bloom_glow"
                    ]
                });
                Some(JsonRpcResponse::ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": cap.to_string()
                        }]
                    }),
                ))
            } else {
                Some(JsonRpcResponse::err(
                    id,
                    -32602,
                    format!("Unknown resource URI: {uri}"),
                ))
            }
        }
        "tools/call" => {
            let params = req.params.unwrap_or_else(|| json!({}));
            let tool_name = params["name"].as_str().unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let payload = match execute_tool(tool_name, &args) {
                Ok(val) => tool_text_ok(val),
                Err(msg) => tool_text_err(msg),
            };
            Some(JsonRpcResponse::ok(id, payload))
        }
        other => Some(JsonRpcResponse::err(
            id,
            -32601,
            format!("Method not found: {other}"),
        )),
    }
}
