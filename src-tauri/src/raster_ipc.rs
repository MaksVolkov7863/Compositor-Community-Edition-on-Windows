use compositor_render::raster::{Revision, Timeline};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::State;

#[derive(Default)]
pub struct Documents(Arc<Mutex<HashMap<u64, Timeline>>>);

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
pub fn raster_close(doc: u64, documents: State<'_, Documents>) -> Result<(), String> {
    documents
        .inner()
        .0
        .lock()
        .map_err(|_| "History unavailable")?
        .remove(&doc);
    Ok(())
}
