use compositor_render::raster::{Layer, MutationSummary, Revision, Timeline};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::State;

#[derive(Default)]
pub struct Documents(Arc<Mutex<HashMap<u64, Timeline>>>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSceneRequest {
    pub doc: u64,
    pub base_id: u64,
    pub new_id: u64,
    pub scene: Option<Vec<Layer>>,
    pub retain: Vec<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutatePlaneHeader {
    pub doc: u64,
    pub base_id: u64,
    pub new_id: u64,
    pub plane_index: usize,
    pub retain: Vec<u64>,
    pub next_tile_id: u64,
    pub spec: serde_json::Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterMemoryStats {
    pub resident_bytes: u64,
    pub revision_count: usize,
}

#[tauri::command]
pub async fn raster_commit(
    request: Request<'_>,
    documents: State<'_, Documents>,
) -> Result<(), String> {
    let InvokeBody::Raw(body) = request.body() else {
        return Err("Expected binary revision".into());
    };
    let size =
        u32::from_le_bytes(body.get(..4).ok_or("Missing revision")?.try_into().unwrap()) as usize;
    if size > 16 * 1024 * 1024 || size > body.len() - 4 {
        return Err("Invalid revision header".into());
    }
    let (doc, rev): (u64, Revision) =
        serde_json::from_slice(&body[4..4 + size]).map_err(|e| e.to_string())?;
    let pixels = body[4 + size..].to_vec();
    let docs = documents.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut map = docs.lock().map_err(|_| "History unavailable")?;
        map.entry(doc)
            .or_default()
            .commit(rev, &pixels)
            .map_err(str::to_owned)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn raster_update_scene(
    req: UpdateSceneRequest,
    documents: State<'_, Documents>,
) -> Result<(), String> {
    let docs = documents.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut map = docs.lock().map_err(|_| "History unavailable")?;
        map.get_mut(&req.doc)
            .ok_or("Closed document")?
            .update_scene(req.base_id, req.new_id, req.scene, req.retain)
            .map_err(str::to_owned)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Applies any native Rust pixel operation (brush, gradient, filter) directly onto
/// a Rust-owned revision plane with COW dirty-tile tracking and optional trailing mask bytes.
#[tauri::command]
pub async fn raster_mutate(
    request: Request<'_>,
    documents: State<'_, Documents>,
) -> Result<MutationSummary, String> {
    let InvokeBody::Raw(body) = request.body() else {
        return Err("Expected binary mutation payload".into());
    };
    let size =
        u32::from_le_bytes(body.get(..4).ok_or("Missing header")?.try_into().unwrap()) as usize;
    if size > 4 * 1024 * 1024 || size > body.len().saturating_sub(4) {
        return Err("Invalid mutation header".into());
    }
    let header: MutatePlaneHeader =
        serde_json::from_slice(&body[4..4 + size]).map_err(|e| e.to_string())?;
    let trailing_mask = body[4 + size..].to_vec();
    let docs = documents.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut map = docs.lock().map_err(|_| "History unavailable")?;
        let timeline = map
            .get_mut(&header.doc)
            .ok_or_else(|| "Closed document".to_string())?;
        timeline.mutate_plane(
            header.base_id,
            header.new_id,
            header.plane_index,
            header.retain,
            header.next_tile_id,
            |rgba, w, h| {
                let mut spec = header.spec;
                if let Some(obj) = spec.as_object_mut() {
                    obj.insert("width".into(), serde_json::json!(w));
                    obj.insert("height".into(), serde_json::json!(h));
                    if !trailing_mask.is_empty() {
                        obj.insert("maskLen".into(), serde_json::json!(trailing_mask.len()));
                    }
                }
                let mut input = Vec::with_capacity(rgba.len() + trailing_mask.len());
                input.extend_from_slice(rgba);
                input.extend_from_slice(&trailing_mask);
                let out = crate::run_pixel_operation_bytes(spec, input)?;
                if out.len() != rgba.len() {
                    return Err("Pixel mutation changed buffer dimensions".into());
                }
                rgba.copy_from_slice(&out);
                Ok(())
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn raster_read(
    doc: u64,
    id: u64,
    composite: bool,
    documents: State<'_, Documents>,
) -> Result<Response, String> {
    let frame = documents
        .inner()
        .0
        .lock()
        .map_err(|_| "History unavailable")?
        .get(&doc)
        .ok_or("Closed document")?
        .get(id)?;
    tauri::async_runtime::spawn_blocking(move || {
        if composite {
            let (mut pixels, gpu) = frame.composite(true).ok_or("Unsupported composition")?;
            pixels.push(u8::from(gpu));
            Ok(Response::new(pixels))
        } else {
            Ok(Response::new(frame.restore()))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn raster_read_region(
    doc: u64,
    id: u64,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    documents: State<'_, Documents>,
) -> Result<Response, String> {
    let frame = documents
        .inner()
        .0
        .lock()
        .map_err(|_| "History unavailable")?
        .get(&doc)
        .ok_or("Closed document")?
        .get(id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (mut pixels, gpu) = frame
            .composite_region(x, y, width, height, true)
            .ok_or("Unsupported composition")?;
        pixels.push(u8::from(gpu));
        Ok(Response::new(pixels))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn raster_memory_stats(
    doc: u64,
    documents: State<'_, Documents>,
) -> Result<RasterMemoryStats, String> {
    let map = documents
        .inner()
        .0
        .lock()
        .map_err(|_| "History unavailable")?;
    let t = map.get(&doc).ok_or("Closed document")?;
    Ok(RasterMemoryStats {
        resident_bytes: t.memory_bytes(),
        revision_count: t.revision_ids().len(),
    })
}

#[tauri::command]
pub fn raster_close(doc: u64, documents: State<'_, Documents>) -> Result<(), String> {
    documents
        .inner()
        .0
        .lock()
        .map_err(|_| "History unavailable")?
        .remove(&doc);
    Ok(())
}
