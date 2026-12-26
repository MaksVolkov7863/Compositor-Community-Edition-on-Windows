//! Projects in the exact form Compositor for macOS opens.
//!
//! The Mac's project is a folder (a "package") and its loader refuses the whole project over any
//! detail it doesn't expect: layer IDs must be UUIDs, files must be named after them in upper
//! case, enum names must match to the letter. The folder is packed in a ZIP, because Windows can't
//! mark a folder as a package and a single file is easier to send; double-clicking it on a Mac
//! unpacks a ready `Name.comp`.
//!
//! Anything the Mac wouldn't accept is left out and named in the warnings. Nothing visible is
//! lost silently.

use crate::comp::{CompDocument, CompLayerRecord, FormatError, COMP_FORMAT_ID, MAX_MANIFEST_BYTES};
use crate::gif_anim::{encode_gif_frames, GifFrame};
use crate::raster::{decode_image_bytes, mask_to_gray_png};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

const VERSION: u32 = 25;
const MAX_SIDE: u32 = 30_000;

const BLEND_MODES: [&str; 24] = [
    "Normal",
    "Darken",
    "Multiply",
    "Color Burn",
    "Linear Burn",
    "Lighten",
    "Screen",
    "Color Dodge",
    "Linear Dodge (Add)",
    "Overlay",
    "Soft Light",
    "Hard Light",
    "Vivid Light",
    "Linear Light",
    "Pin Light",
    "Hard Mix",
    "Difference",
    "Exclusion",
    "Subtract",
    "Divide",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
];
const ADJUSTMENTS: [&str; 20] = [
    "Hue/Saturation",
    "Levels",
    "Curves",
    "Exposure",
    "Gradient Map",
    "Grain",
    "Add Noise",
    "Gaussian Blur",
    "Motion Blur",
    "Invert",
    "Black & White",
    "Color Balance",
    "Progressive Blur",
    "Bloom / Glow",
    "RGB Split",
    "Vignette",
    "Lens Effects",
    "Tonal Contrast",
    "Sharpen",
    "Reduce Noise",
];

pub struct MacProject {
    pub manifest: Value,
    /// Files of the package's `images` folder.
    pub images: HashMap<String, Vec<u8>>,
    /// What the Mac will not show as it is here.
    pub warnings: Vec<String>,
}

fn invalid(message: String) -> FormatError {
    FormatError::Validation(message)
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The ID in the Mac's spelling. Others get a UUID made from them, the same one every time.
fn uuid_for(id: &str) -> String {
    if is_uuid(id) {
        return id.to_ascii_uppercase();
    }
    let hash = |seed: u64| {
        id.bytes().fold(0xcbf2_9ce4_8422_2325 ^ seed, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    let bits = (u128::from(hash(0)) << 64) | u128::from(hash(0x9e37_79b9_7f4a_7c15));
    let bits = (bits & !(0xf << 76) & !(0x3 << 62)) | (0x4 << 76) | (0x2 << 62);
    let hex = format!("{bits:032X}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The first of `names` that is `text` but for case.
fn spelled<'a>(names: &[&'a str], text: &str) -> Option<&'a str> {
    names
        .iter()
        .find(|n| n.eq_ignore_ascii_case(text.trim()))
        .copied()
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64().filter(|v| v.is_finite())
}

fn limited(value: &Value, key: &str, default: f64, min: f64, max: f64) -> f64 {
    number(value, key).unwrap_or(default).clamp(min, max)
}

/// `red`/`green`/`blue` fractions, or a `#rrggbb` in `color`.
fn color_of(value: &Value) -> [f64; 3] {
    if let Some(hex) = value["color"].as_str().and_then(|c| c.strip_prefix('#')) {
        let long: String = if hex.len() == 3 {
            hex.chars().flat_map(|c| [c, c]).collect()
        } else {
            hex.to_string()
        };
        if let Some(rgb) = long.get(..6).and_then(|h| u32::from_str_radix(h, 16).ok()) {
            return [rgb >> 16, rgb >> 8, rgb].map(|v| f64::from(v & 255) / 255.0);
        }
    }
    ["red", "green", "blue"].map(|key| limited(value, key, 0.0, 0.0, 1.0))
}

fn with_color(mut value: Value, from: &Value) -> Value {
    let [red, green, blue] = color_of(from);
    value["red"] = json!(red);
    value["green"] = json!(green);
    value["blue"] = json!(blue);
    value
}

fn transform(origin: [f64; 2], size: [f64; 2], from: &Value) -> Value {
    let flag = |key: &str| from[key].as_bool().unwrap_or(false);
    let sampling = from["sampling"].as_str().unwrap_or_default();
    json!({
        "origin": origin.map(|v| if v.is_finite() { v.clamp(-1e6, 1e6) } else { 0.0 }),
        "size": size.map(|v| if v.is_finite() { v.clamp(1.0, 300_000.0) } else { 1.0 }),
        "rotation": number(from, "rotation").unwrap_or(0.0),
        "flipX": flag("flipX"),
        "flipY": flag("flipY"),
        "sampling": spelled(&["Nearest", "Smooth", "High quality"], sampling).unwrap_or("High quality"),
    })
}

fn placement(value: &Value) -> Option<Value> {
    let pair = |key: &str, x: &str, y: &str| -> Option<[f64; 2]> {
        match value.get(key).and_then(Value::as_array) {
            Some(list) => Some([list.first()?.as_f64()?, list.get(1)?.as_f64()?]),
            None => Some([number(value, x)?, number(value, y)?]),
        }
    };
    Some(transform(
        pair("origin", "x", "y")?,
        pair("size", "width", "height")?,
        value,
    ))
}

fn text(value: &Value) -> Option<Value> {
    let content = value["content"].as_str()?;
    let units = content.encode_utf16().count();
    if units > 100_000 {
        return None;
    }
    let alignment = value["alignment"].as_str().unwrap_or_default();
    let mut out = with_color(
        json!({
            "content": content,
            "fontName": value["fontName"].as_str().filter(|n| !n.is_empty()).unwrap_or("Helvetica"),
            "fontSize": limited(value, "fontSize", 48.0, 1.0, 2000.0),
            "alignment": spelled(&["Left", "Center", "Right"], alignment).unwrap_or("Left"),
            "tracking": limited(value, "tracking", 0.0, -100.0, 1000.0),
            "leading": limited(value, "leading", 0.0, 0.0, 5000.0),
        }),
        value,
    );
    let size = &value["boxSize"];
    let sides = match size.as_array() {
        Some(list) => list
            .first()
            .and_then(Value::as_f64)
            .zip(list.get(1).and_then(Value::as_f64)),
        None => number(size, "width").zip(number(size, "height")),
    };
    if let Some((w, h)) = sides {
        let side = 16.0..=f64::from(MAX_SIDE);
        if side.contains(&w) && side.contains(&h) && w * h <= 2e8 {
            out["boxSize"] = json!([w, h]);
        }
    }
    // Runs must be in order, apart and inside the text
    for key in ["colorRuns", "fontRuns"] {
        let mut end = 0;
        let runs: Option<Vec<Value>> = value[key].as_array().and_then(|runs| {
            runs.iter()
                .map(|run| {
                    let location = run["location"].as_u64()?;
                    let length = run["length"].as_u64().filter(|l| *l > 0)?;
                    if location < end || location + length > units as u64 {
                        return None;
                    }
                    end = location + length;
                    let kept = json!({ "location": location, "length": length });
                    if key == "colorRuns" {
                        return Some(with_color(kept, run));
                    }
                    let mut kept = kept;
                    kept["fontName"] = json!(run["fontName"].as_str().filter(|n| {
                        !n.is_empty() && n.chars().count() <= 200 && !n.contains(['\n', '\r'])
                    })?);
                    Some(kept)
                })
                .collect()
        });
        if let Some(runs) = runs.filter(|r| !r.is_empty()) {
            out[key] = json!(runs);
        }
    }
    Some(out)
}

/// Only shapes that came from a Mac hold all it needs to draw them again. The others stay pictures.
fn shape(value: &Value) -> Option<Value> {
    let kind = spelled(&["Rectangle", "Ellipse", "Line"], value["kind"].as_str()?)?;
    let mut out = json!({ "kind": kind, "cornerRadius": number(value, "cornerRadius")? });
    for key in ["red", "green", "blue"] {
        out[key] = json!(number(value, key)?);
    }
    if let Some(smoothing) = value["smoothing"].as_bool() {
        out["smoothing"] = json!(smoothing);
    }
    if kind == "Line" {
        out["lineWidth"] = json!(number(value, "lineWidth")?);
        for key in ["start", "end"] {
            let point = value[key].as_array()?;
            out[key] = json!([point.first()?.as_f64()?, point.get(1)?.as_f64()?]);
        }
        for (key, names) in [
            ("lineStyle", &["Solid", "Dotted", "Dashed", "Long Dash"][..]),
            ("lineCap", &["Square", "Round"][..]),
        ] {
            if let Some(name) = value[key].as_str().and_then(|v| spelled(names, v)) {
                out[key] = json!(name);
            }
        }
    } else if let Some(width) = number(value, "strokeWidth").filter(|w| *w > 0.0 && *w <= 5000.0) {
        let color = ["strokeRed", "strokeGreen", "strokeBlue"].map(|key| number(value, key));
        if let [Some(r), Some(g), Some(b)] = color.map(|c| c.filter(|v| (0.0..=1.0).contains(v))) {
            out["strokeWidth"] = json!(width);
            out["strokeRed"] = json!(r);
            out["strokeGreen"] = json!(g);
            out["strokeBlue"] = json!(b);
        }
    }
    Some(out)
}

fn effects(value: &Value, fill_opacity: Option<f64>) -> Option<Value> {
    let mut out = Map::new();
    let mut add = |name: &str, from: &Value, fields: Value| {
        let mut effect = with_color(fields, from);
        effect["enabled"] = json!(from["enabled"].as_bool().unwrap_or(true));
        out.insert(name.to_string(), effect);
    };
    let opacity = |e: &Value, default: f64| limited(e, "opacity", default, 0.0, 1.0);
    if let e @ Value::Object(_) = &value["stroke"] {
        add(
            "stroke",
            e,
            json!({
                "size": limited(e, "size", 4.0, 0.0, 500.0), "opacity": opacity(e, 1.0),
                "inside": e["inside"].as_bool().unwrap_or(false),
            }),
        );
    }
    // Here it is called dropShadow; files from a Mac keep its own name
    for (name, from) in [
        (
            "shadow",
            if value["dropShadow"].is_object() {
                "dropShadow"
            } else {
                "shadow"
            },
        ),
        ("innerShadow", "innerShadow"),
    ] {
        if let e @ Value::Object(_) = &value[from] {
            add(
                name,
                e,
                json!({
                    "angle": limited(e, "angle", 90.0, -360.0, 360.0),
                    "distance": limited(e, "distance", 10.0, 0.0, 5000.0),
                    "blur": limited(e, "blur", 10.0, 0.0, 500.0), "opacity": opacity(e, 0.5),
                }),
            );
        }
    }
    for name in ["outerGlow", "innerGlow"] {
        if let e @ Value::Object(_) = &value[name] {
            add(
                name,
                e,
                json!({
                    "size": limited(e, "size", 10.0, 0.0, 500.0), "opacity": opacity(e, 0.75),
                }),
            );
        }
    }
    if let e @ Value::Object(_) = &value["colorOverlay"] {
        add("colorOverlay", e, json!({ "opacity": opacity(e, 1.0) }));
    }
    let fill = number(&value["fill"], "opacity")
        .filter(|_| value["fill"]["enabled"].as_bool().unwrap_or(true))
        .or(fill_opacity)
        .filter(|v| v.is_finite() && *v < 1.0);
    if let Some(opacity) = fill {
        out.insert(
            "fill".into(),
            json!({ "enabled": true, "opacity": opacity.max(0.0) }),
        );
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// The Mac needs every one of these fields, so only its own adjustments can go back to it.
fn adjustment(value: &Value) -> Option<Value> {
    let kind = value["kind"].as_str()?;
    let whole = ["hue", "saturation", "lightness"]
        .iter()
        .all(|k| number(value, k).is_some())
        && value["colorize"].is_boolean()
        && value["levels"]["channel"].is_string()
        && value["levels"]["ranges"]
            .as_array()
            .is_some_and(|r| r.len() == 4)
        && value["curves"]["channel"].is_string()
        && value["curves"]["channels"]
            .as_array()
            .is_some_and(|c| c.len() == 4);
    (ADJUSTMENTS.contains(&kind) && whole).then(|| value.clone())
}

struct Export<'a> {
    doc: &'a CompDocument,
    images: HashMap<String, Vec<u8>>,
    warnings: Vec<String>,
}

impl Export<'_> {
    fn asset(&self, name: &str) -> Result<&Vec<u8>, FormatError> {
        self.doc
            .assets
            .get(name)
            .or_else(|| self.doc.assets.get(&format!("images/{name}")))
            .ok_or_else(|| invalid(format!("Missing image {name}")))
    }

    fn check_size(name: &str, data: &[u8]) -> Result<(), FormatError> {
        // Width and height of a PNG are in its header
        let side = |at: usize| {
            data.get(at..at + 4)
                .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        };
        let fits = |v: Option<u32>| v.is_some_and(|v| (1..=MAX_SIDE).contains(&v));
        if !data.starts_with(b"\x89PNG") || !fits(side(16)) || !fits(side(20)) {
            return Err(invalid(format!(
                "The Mac can't read the picture of \"{name}\""
            )));
        }
        Ok(())
    }

    /// The animation as a GIF of its frames, each with its exact pixels beside it.
    fn gif(&mut self, id: &str, gif: &Value) -> Result<Option<Value>, FormatError> {
        let mut frames = Vec::new();
        for record in gif["framePixels"].as_array().into_iter().flatten() {
            let index = record["index"].as_u64().unwrap_or(0) as usize;
            let Some(file) = record["imageFile"].as_str() else {
                continue;
            };
            let png = self.asset(file)?.clone();
            let picture = decode_image_bytes(&png, "png")?;
            let delay = gif["timing"]["frameDelays"]
                .as_array()
                .and_then(|d| d.iter().find(|d| d["index"].as_u64() == Some(index as u64)))
                .and_then(|d| number(d, "duration"))
                .or_else(|| gif["delaysMs"][index].as_f64().map(|ms| ms / 1000.0))
                .or_else(|| number(&gif["timing"], "uniformDelay"))
                .unwrap_or(0.1)
                .clamp(0.02, 655.35);
            frames.push((png, picture, delay));
        }
        let Some(size) = frames.first().map(|(_, p, _)| (p.width, p.height)) else {
            return Ok(None);
        };
        let selected = gif["selectedFrameIndex"].as_u64().unwrap_or(0) as usize;
        if frames.len() < 2
            || selected >= frames.len()
            || frames.iter().any(|(_, p, _)| (p.width, p.height) != size)
        {
            return Ok(None);
        }
        let loops = gif["loopCount"]
            .as_u64()
            .unwrap_or(0)
            .min(u64::from(u16::MAX)) as u16;
        let pictures: Vec<GifFrame> = frames
            .iter_mut()
            .map(|(_, p, delay)| GifFrame {
                width: size.0,
                height: size.1,
                delay_ms: (*delay * 1000.0).round() as u32,
                rgba: std::mem::take(&mut p.rgba),
            })
            .collect();
        let Ok(encoded) = encode_gif_frames(size.0, size.1, &pictures, loops) else {
            return Ok(None);
        };
        let source = format!("{id}.gif");
        self.images.insert(source.clone(), encoded);
        let mut pixels = Vec::new();
        let mut delays = Vec::new();
        for (index, (png, _, delay)) in frames.into_iter().enumerate() {
            let file = format!("{id}.frame-{index}.png");
            // The layer's own picture has the size of the frames
            if index == selected {
                self.images.insert(format!("{id}.png"), png.clone());
            }
            self.images.insert(file.clone(), png);
            pixels.push(json!({ "index": index, "imageFile": file }));
            delays.push(json!({ "index": index, "duration": delay }));
        }
        let uniform = number(&gif["timing"], "uniformDelay")
            .unwrap_or(0.1)
            .clamp(0.02, 655.35);
        let mode = gif["timing"]["mode"].as_str().unwrap_or_default();
        Ok(Some(json!({
            "sourceFile": source,
            "selectedFrameIndex": selected,
            "framePixels": pixels,
            "deletedFrameIndices": [],
            "timing": {
                "mode": spelled(&["Frame delay", "Same for all"], mode).unwrap_or("Frame delay"),
                "uniformDelay": uniform,
                "frameDelays": delays,
            },
        })))
    }

    fn layer(
        &mut self,
        layer: &CompLayerRecord,
        clip: Option<String>,
    ) -> Result<Value, FormatError> {
        let id = uuid_for(&layer.uuid);
        let group = layer.is_group == Some(true);
        let mut name = layer.name.trim().to_string();
        if name.is_empty() {
            name = if group { "Folder" } else { "Layer" }.into();
        }
        while name.len() > 16_384 {
            name.pop();
        }
        let mut warn = |what: &str| self.warnings.push(format!("{name}: {what}"));

        let placed = layer.transform.clone().unwrap_or_default();
        let place = serde_json::to_value(&placed)?;
        let mut out = json!({
            "id": id,
            "name": name,
            "isVisible": layer.visible,
            "opacity": if layer.opacity.is_finite() { layer.opacity.clamp(0.0, 1.0) } else { 1.0 },
            "transform": transform(placed.resolved_origin(), placed.resolved_size(), &place),
        });
        if let Some(parent) = &layer.parent_id {
            out["parentID"] = json!(uuid_for(parent));
        }
        if let Some(source) = clip {
            out["maskSourceID"] = json!(source);
        } else if layer.mask_source_id.is_some() {
            warn("the clipping mask is left out");
        }

        let mode = match layer.blend_mode.as_str() {
            "Linear Dodge" | "Add" => Some("Linear Dodge (Add)"),
            other => spelled(&BLEND_MODES, other),
        };
        if group {
            out["isGroup"] = json!(true);
            // Folders are pass-through on the Mac
            if !matches!(mode, Some("Normal")) && layer.blend_mode != "Pass Through" {
                warn("the folder's blend mode becomes Normal");
            }
            out["blendMode"] = json!("Normal");
        } else {
            if mode.is_none() {
                warn(&format!(
                    "blend mode \"{}\" becomes Normal",
                    layer.blend_mode
                ));
            }
            out["blendMode"] = json!(mode.unwrap_or("Normal"));
        }

        let kept = layer
            .adjustment
            .as_ref()
            .filter(|_| !group)
            .and_then(adjustment);
        if layer.adjustment.is_some() && kept.is_none() && !group {
            warn("the adjustment is left out");
        }
        if layer.movie.is_some() {
            warn("the video becomes a still picture");
        }

        if let Some(value) = kept {
            out["adjustment"] = value;
        } else if let Some(file) = layer.image_file.as_ref().filter(|_| !group) {
            let data = self.asset(file)?.clone();
            let deep = file.to_ascii_lowercase().ends_with(".exr");
            let stored = format!("{id}.{}", if deep { "exr" } else { "png" });
            if !deep {
                Self::check_size(&name, &data)?;
            }
            self.images.insert(stored.clone(), data);
            out["imageFile"] = json!(stored);

            let mut moving = false;
            if let Some(gif) = layer.gif.as_ref().filter(|_| !deep) {
                match self.gif(&id, gif)? {
                    Some(record) => {
                        out["gif"] = record;
                        moving = true;
                    }
                    None => self
                        .warnings
                        .push(format!("{name}: the animation becomes a still picture")),
                }
            }
            if !moving {
                if let Some(value) = layer.text.as_ref().and_then(text) {
                    out["text"] = value;
                }
                if let Some(value) = layer.shape.as_ref().and_then(shape) {
                    out["shape"] = value;
                }
            }
        }

        let empty = Value::Null;
        let fill = layer.extra.get("fillOpacity").and_then(Value::as_f64);
        if let Some(value) = effects(layer.effects.as_ref().unwrap_or(&empty), fill) {
            out["effects"] = value;
        }

        if let Some(file) = &layer.mask_file {
            let gray = mask_to_gray_png(self.asset(file)?)?;
            Self::check_size(&name, &gray)?;
            let stored = format!("{id}.mask.png");
            self.images.insert(stored.clone(), gray);
            out["maskFile"] = json!(stored);
            out["maskEnabled"] = json!(layer.mask_enabled.unwrap_or(true));
            out["maskLinked"] = json!(layer.mask_linked.unwrap_or(true));
            if let Some(value) = layer.mask_placement.as_ref().and_then(placement) {
                out["maskPlacement"] = value;
            }
        }
        Ok(out)
    }
}

/// Rewrites a project for the Mac.
pub fn mac_project(doc: &CompDocument) -> Result<MacProject, FormatError> {
    let manifest = &doc.manifest;
    manifest.validate()?;
    let (width, height) = manifest
        .canvas_dimensions()
        .filter(|(w, h)| *w <= MAX_SIDE && *h <= MAX_SIDE)
        .ok_or_else(|| {
            invalid(format!(
                "The Mac opens canvases up to {MAX_SIDE} pixels a side"
            ))
        })?;

    let mut ids = HashSet::new();
    let mut folders = HashSet::new();
    let mut bases = HashSet::new();
    for layer in &manifest.layers {
        let id = uuid_for(&layer.uuid);
        if !ids.insert(id.clone()) {
            return Err(invalid(format!("Two layers share the ID {id}")));
        }
        if layer.is_group == Some(true) {
            folders.insert(id);
        } else if layer.adjustment.as_ref().and_then(adjustment).is_none() {
            bases.insert(id);
        }
    }

    let mut export = Export {
        doc,
        images: HashMap::new(),
        warnings: Vec::new(),
    };
    let mut layers = Vec::with_capacity(manifest.layers.len());
    for layer in &manifest.layers {
        let clip = layer
            .mask_source_id
            .as_deref()
            .map(uuid_for)
            .filter(|source| layer.is_group != Some(true) && bases.contains(source));
        if layer
            .parent_id
            .as_deref()
            .is_some_and(|p| !folders.contains(&uuid_for(p)))
        {
            return Err(invalid(format!(
                "\"{}\" is inside a layer that is no folder",
                layer.name
            )));
        }
        layers.push(export.layer(layer, clip)?);
    }

    let guides: Vec<Value> = manifest
        .guides
        .iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, guide)| {
            let axis = spelled(&["horizontal", "vertical"], &guide.axis)?;
            let id = guide.id.clone().unwrap_or_default();
            // Its place in the list keeps made-up IDs apart
            let id = if is_uuid(&id) {
                uuid_for(&id)
            } else {
                uuid_for(&format!("guide {i} {id}"))
            };
            (guide.position.is_finite() && guide.position.abs() <= 1e6)
                .then(|| json!({ "id": id, "axis": axis, "position": guide.position }))
        })
        .take(1000)
        .collect();

    let mut out = json!({
        "format": COMP_FORMAT_ID,
        "version": VERSION,
        "colorSpace": "sRGB",
        "resolution": if manifest.resolution.is_finite() { manifest.resolution.clamp(1.0, 9600.0) } else { 72.0 },
        "documentID": uuid_for(&manifest.uuid),
        "width": width,
        "height": height,
        "layers": layers,
        "guides": guides,
    });
    if let Some(active) = manifest.active_layer_uuid.as_deref().map(uuid_for) {
        if ids.contains(&active) {
            out["activeLayerID"] = json!(active);
        }
    }
    Ok(MacProject {
        manifest: out,
        images: export.images,
        warnings: export.warnings,
    })
}

/// A ZIP holding the project folder `<name>.comp`, and what the Mac will show differently.
pub fn mac_project_zip(
    doc: &CompDocument,
    name: &str,
) -> Result<(Vec<u8>, Vec<String>), FormatError> {
    let project = mac_project(doc)?;
    let folder: String = name
        .trim()
        .trim_start_matches('.')
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let folder = if folder.is_empty() {
        "Untitled".to_string()
    } else {
        folder
    };

    let manifest = serde_json::to_vec_pretty(&project.manifest)?;
    if manifest.len() > MAX_MANIFEST_BYTES {
        return Err(invalid(
            "The project's description is too large for the Mac".into(),
        ));
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let packed = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    // PNG and GIF files are compressed already
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file(format!("{folder}.comp/manifest.json"), packed)?;
    zip.write_all(&manifest)?;
    zip.add_directory(format!("{folder}.comp/images"), stored)?;
    let mut names: Vec<_> = project.images.keys().collect();
    names.sort();
    for name in names {
        zip.start_file(format!("{folder}.comp/images/{name}"), stored)?;
        zip.write_all(&project.images[name])?;
    }
    Ok((zip.finish()?.into_inner(), project.warnings))
}
