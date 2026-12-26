//! The exported project is read the way Compositor for macOS reads it: `ProjectManifest` and
//! `ProjectStore.validate` from its source, written out here. One miss there refuses the file.

use compositor_format::comp::{CompDocument, CompManifest, CompPackage};
use compositor_format::raster::encode_png;
use compositor_format::{decode_gif_frames, mac_project, mac_project_zip};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};

const PHOTO: &str = "aaaaaaaa-1111-4111-8111-111111111111";

fn png(size: u32, value: u8) -> Vec<u8> {
    let pixels = [value, 0, 255 - value, 255].repeat((size * size) as usize);
    encode_png(&pixels, size, size).unwrap()
}

fn document(layers: Value, assets: &[(&str, Vec<u8>)]) -> CompDocument {
    let manifest: CompManifest = serde_json::from_value(json!({
        "format": "com.compositor.project", "version": 25, "colorSpace": "sRGB",
        "documentID": "tab-1", "width": 32, "height": 24, "resolution": 72,
        "activeLayerID": PHOTO, "layers": layers,
        "guides": [{ "id": "g1", "axis": "horizontal", "position": 5 }, { "axis": "vertical", "position": 5 }],
    }))
    .unwrap();
    let assets = assets
        .iter()
        .map(|(n, d)| (n.to_string(), d.clone()))
        .collect();
    CompDocument { manifest, assets }
}

fn uuid(value: &Value) -> String {
    let text = value.as_str().expect("an ID").to_string();
    let parts: Vec<usize> = text.split('-').map(str::len).collect();
    assert_eq!(parts, [8, 4, 4, 4, 12], "{text}");
    assert!(text.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()));
    // The Mac compares file names with its own, upper case, spelling
    assert_eq!(text, text.to_uppercase());
    text
}

fn within(value: &Value, key: &str, min: f64, max: f64) {
    let n = value[key]
        .as_f64()
        .unwrap_or_else(|| panic!("{key} is missing in {value}"));
    assert!((min..=max).contains(&n), "{key} = {n}");
}

fn color(value: &Value) {
    for key in ["red", "green", "blue"] {
        within(value, key, 0.0, 1.0);
    }
}

fn check_transform(value: &Value) {
    for (key, limit) in [("origin", 1e6), ("size", 300_000.0)] {
        let pair = value[key].as_array().unwrap();
        assert!(pair.len() == 2 && pair.iter().all(|v| v.as_f64().unwrap().abs() <= limit));
    }
    assert!(value["size"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v.as_f64().unwrap() >= 1.0));
    assert!(
        value["rotation"].is_number() && value["flipX"].is_boolean() && value["flipY"].is_boolean()
    );
    assert!(["Nearest", "Smooth", "High quality"].contains(&value["sampling"].as_str().unwrap()));
}

fn check(manifest: &Value, images: &HashMap<String, Vec<u8>>) {
    let get = |v: &Value, key: &str| v.get(key).cloned().filter(|v| !v.is_null());
    assert_eq!(manifest["format"], "com.compositor.project");
    assert_eq!(
        (&manifest["version"], &manifest["colorSpace"]),
        (&json!(25), &json!("sRGB"))
    );
    within(manifest, "resolution", 1.0, 9600.0);
    uuid(&manifest["documentID"]);
    let layers = manifest["layers"].as_array().unwrap();
    let by_id: HashMap<String, &Value> = layers.iter().map(|l| (uuid(&l["id"]), l)).collect();
    assert_eq!(by_id.len(), layers.len());
    if let Some(active) = get(manifest, "activeLayerID") {
        assert!(by_id.contains_key(&uuid(&active)));
    }
    let mut used = HashSet::new();
    let mut file = |name: &Value, expected: String| {
        assert_eq!(name, &json!(expected));
        used.insert(expected.clone());
        images
            .get(&expected)
            .unwrap_or_else(|| panic!("no file {expected}"))
            .clone()
    };
    for layer in layers {
        let id = uuid(&layer["id"]);
        let group = layer["isGroup"] == true;
        assert!(!layer["name"].as_str().unwrap().trim().is_empty());
        assert!(layer["isVisible"].is_boolean());
        within(layer, "opacity", 0.0, 1.0);
        check_transform(&layer["transform"]);
        assert!(!group || layer["blendMode"] == "Normal");
        let picture = get(layer, "imageFile").map(|name| file(&name, format!("{id}.png")));
        let adjustment = get(layer, "adjustment");
        assert!(!group || (picture.is_none() && adjustment.is_none()));
        assert!(picture.is_none() || adjustment.is_none());
        if let Some(parent) = get(layer, "parentID") {
            assert_eq!(by_id[&uuid(&parent)]["isGroup"], true);
        }
        if let Some(source) = get(layer, "maskSourceID") {
            let source = by_id[&uuid(&source)];
            assert!(!group && source["isGroup"] != true && source.get("adjustment").is_none());
        }
        match get(layer, "maskFile") {
            Some(name) => {
                let mask = file(&name, format!("{id}.mask.png"));
                assert_eq!((mask[24], mask[25]), (8, 0), "8-bit gray without alpha");
            }
            None => {
                assert!(layer.get("maskEnabled").is_none() && layer.get("maskPlacement").is_none())
            }
        }
        if let Some(placement) = get(layer, "maskPlacement") {
            check_transform(&placement);
        }
        if let Some(text) = get(layer, "text") {
            assert!(picture.is_some() && !text["fontName"].as_str().unwrap().is_empty());
            assert!(text["content"].is_string());
            within(&text, "fontSize", 1.0, 2000.0);
            within(&text, "tracking", -100.0, 1000.0);
            within(&text, "leading", 0.0, 5000.0);
            color(&text);
            assert!(["Left", "Center", "Right"].contains(&text["alignment"].as_str().unwrap()));
        }
        if let Some(effects) = get(layer, "effects") {
            for (name, effect) in effects.as_object().unwrap() {
                within(effect, "opacity", 0.0, 1.0);
                if name != "fill" {
                    color(effect);
                }
                match name.as_str() {
                    "stroke" => {
                        assert!(effect["inside"].is_boolean() && effect["size"].is_number())
                    }
                    "outerGlow" | "innerGlow" => within(effect, "size", 0.0, 500.0),
                    "shadow" | "innerShadow" => {
                        within(effect, "angle", -360.0, 360.0);
                        within(effect, "distance", 0.0, 5000.0);
                        within(effect, "blur", 0.0, 500.0);
                    }
                    "colorOverlay" | "fill" => {}
                    other => panic!("the Mac has no effect {other}"),
                }
            }
        }
        if let Some(gif) = get(layer, "gif") {
            assert!(get(layer, "text").is_none() && get(layer, "shape").is_none());
            let source = decode_gif_frames(&file(&gif["sourceFile"], format!("{id}.gif"))).unwrap();
            let pixels = gif["framePixels"].as_array().unwrap();
            assert_eq!(source.frames.len(), pixels.len());
            assert!((gif["selectedFrameIndex"].as_u64().unwrap() as usize) < pixels.len());
            for (i, frame) in pixels.iter().enumerate() {
                assert_eq!(frame["index"], json!(i));
                let frame = file(&frame["imageFile"], format!("{id}.frame-{i}.png"));
                assert_eq!(frame[16..24], picture.as_ref().unwrap()[16..24], "one size");
                assert_eq!(frame[24], 8);
            }
            assert!(
                ["Frame delay", "Same for all"].contains(&gif["timing"]["mode"].as_str().unwrap())
            );
            within(&gif["timing"], "uniformDelay", 0.02, 655.35);
            for delay in gif["timing"]["frameDelays"].as_array().unwrap() {
                within(delay, "duration", 0.02, 655.35);
            }
        }
    }
    assert_eq!(used.len(), images.len(), "no stray files");
    let guides = manifest["guides"].as_array().unwrap();
    let ids: HashSet<String> = guides.iter().map(|g| uuid(&g["id"])).collect();
    assert_eq!(ids.len(), guides.len());
}

#[test]
fn a_project_made_on_windows_meets_the_macs_rules() {
    let place = json!({ "x": 1, "y": 2, "width": 4, "height": 4, "rotation": 0, "sampling": "high quality" });
    let doc = document(
        json!([
            { "id": "group", "name": " ", "isVisible": true, "opacity": 1, "blendMode": "Multiply", "isGroup": true },
            { "id": PHOTO, "name": "Photo", "isVisible": true, "opacity": 0.5, "blendMode": "linear dodge (add)",
              "transform": place, "parentID": "group", "imageFile": "photo.png", "maskFile": "photo.mask.png",
              "maskEnabled": true, "maskLinked": false,
              "effects": { "dropShadow": { "enabled": true, "color": "#ff8000", "distance": 9000 },
                           "stroke": { "size": 3 }, "outerGlow": { "size": 3 }, "fill": { "opacity": 0.4 } } },
            { "id": "layer_text", "name": "Text", "isVisible": false, "opacity": 1, "blendMode": "Dissolve",
              "transform": place, "imageFile": "text.png", "maskSourceID": PHOTO,
              "text": { "content": "Hi", "fontName": "Segoe UI", "fontSize": 48, "red": 1, "green": 0, "blue": 0,
                        "alignment": "center", "boxSize": null, "colorRuns": [{ "location": 1, "length": 5 }] } },
            { "id": "old", "name": "Old", "isVisible": true, "opacity": 1, "blendMode": "Normal", "transform": place,
              "imageFile": "text.png", "adjustment": { "kind": "Levels" }, "maskSourceID": "group",
              "shape": { "kind": "rounded", "cornerRadius": 4 }, "maskEnabled": true },
        ]),
        &[
            ("photo.png", png(4, 9)),
            ("photo.mask.png", png(4, 200)),
            ("text.png", png(4, 1)),
        ],
    );
    let project = mac_project(&doc).unwrap();
    check(&project.manifest, &project.images);

    let layers = &project.manifest["layers"];
    assert_eq!(layers[1]["blendMode"], "Linear Dodge (Add)");
    assert_eq!(layers[1]["maskLinked"], false);
    assert_eq!(layers[1]["parentID"], layers[0]["id"]);
    assert_eq!(layers[1]["effects"]["shadow"]["distance"], 5000.0);
    assert_eq!(layers[1]["effects"]["shadow"]["green"], 128.0 / 255.0);
    assert_eq!(layers[1]["effects"]["fill"]["opacity"], 0.4);
    assert_eq!(layers[2]["maskSourceID"], PHOTO.to_uppercase());
    assert_eq!(layers[2]["text"]["alignment"], "Center");
    assert_eq!(layers[2]["text"]["red"], 1.0);
    assert!(
        layers[2]["text"].get("colorRuns").is_none(),
        "runs past the text"
    );
    for what in [
        "Folder: the folder's blend",
        "\"Dissolve\"",
        "Old: the clipping",
        "Old: the adjustment",
    ] {
        assert!(
            project.warnings.iter().any(|w| w.contains(what)),
            "{what}: {:?}",
            project.warnings
        );
    }
}

#[test]
fn animations_get_a_gif_of_their_frames() {
    let gif = json!({
        "sourceFile": "x.gif", "selectedFrameIndex": 1,
        "framePixels": [{ "index": 0, "imageFile": "f0.png" }, { "index": 1, "imageFile": "f1.png" }],
        "timing": { "mode": "Frame delay", "uniformDelay": 0.1,
                    "frameDelays": [{ "index": 0, "duration": 0 }, { "index": 1, "duration": 0.5 }] },
    });
    let layer = json!({ "id": PHOTO, "name": "Moving", "isVisible": true, "opacity": 1, "blendMode": "Normal",
        "transform": { "x": 0, "y": 0, "width": 2, "height": 2 }, "imageFile": "a.png", "gif": gif });
    let files = [
        ("a.png", png(8, 50)),
        ("f0.png", png(8, 1)),
        ("f1.png", png(8, 250)),
    ];
    let project = mac_project(&document(json!([layer]), &files)).unwrap();
    check(&project.manifest, &project.images);
    let record = &project.manifest["layers"][0]["gif"];
    assert_eq!(record["timing"]["frameDelays"][0]["duration"], 0.02);
    assert_eq!(record["timing"]["frameDelays"][1]["duration"], 0.5);
    let picture = &project.images[&format!("{}.png", PHOTO.to_uppercase())];
    assert_eq!(picture, &files[2].1, "the chosen frame");

    // Frames of different sizes can't be one animation there
    let files = [files[0].clone(), files[1].clone(), ("f1.png", png(6, 250))];
    let project = mac_project(&document(json!([layer]), &files)).unwrap();
    check(&project.manifest, &project.images);
    assert!(project.manifest["layers"][0].get("gif").is_none());
    assert!(project.warnings[0].contains("still picture"));
}

#[test]
fn the_zip_unpacks_to_a_project_folder() {
    let layer = json!({ "id": PHOTO, "name": "Photo", "isVisible": true, "opacity": 1, "blendMode": "Normal",
        "transform": { "x": 0, "y": 0, "width": 4, "height": 4 }, "imageFile": "a.png" });
    let doc = document(json!([layer]), &[("a.png", png(4, 9))]);
    let (bytes, warnings) = mac_project_zip(&doc, "../Плакат: A/B").unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let names: Vec<String> = zip.file_names().map(String::from).collect();
    let folder = "-Плакат- A-B.comp";
    assert!(
        names.iter().all(|n| n.starts_with(&format!("{folder}/"))),
        "{names:?}"
    );
    let mut text = String::new();
    zip.by_name(&format!("{folder}/manifest.json"))
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let manifest: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(manifest["width"], 32);
    zip.by_name(&format!("{folder}/images/{}.png", PHOTO.to_uppercase()))
        .unwrap();

    let missing = document(json!([layer]), &[]);
    assert!(
        mac_project_zip(&missing, "x").is_err(),
        "never a project without its pictures"
    );
}

#[test]
fn a_macs_folder_opens_plain_and_zipped() {
    let layer = json!({ "id": PHOTO, "name": "Photo", "isVisible": true, "opacity": 1, "blendMode": "Normal",
        "transform": { "x": 0, "y": 0, "width": 4, "height": 4 }, "imageFile": "a.png",
        "effects": { "shadow": { "angle": 0, "distance": 5, "blur": 2, "red": 0, "green": 0, "blue": 0, "opacity": 0.5 } } });
    let doc = document(json!([layer]), &[("a.png", png(4, 9))]);
    let (bytes, _) = mac_project_zip(&doc, "Poster").unwrap();
    let image = format!("{}.png", PHOTO.to_uppercase());
    let check = |opened: &CompDocument| {
        assert_eq!(opened.assets.keys().collect::<Vec<_>>(), [&image]);
        assert_eq!(opened.assets[&image], png(4, 9));
        assert_eq!(
            opened.manifest.layers[0].effects.as_ref().unwrap()["shadow"]["distance"],
            5.0
        );
    };

    let (opened, name) = CompPackage::load_packed_folder(&bytes).unwrap();
    assert_eq!(name.as_deref(), Some("Poster.comp"));
    check(&opened);

    // With what Finder leaves around
    let mut zip = zip::ZipWriter::new_append(Cursor::new(bytes.clone())).unwrap();
    let options = zip::write::SimpleFileOptions::default();
    for extra in [
        "__MACOSX/Poster.comp/._manifest.json",
        "__MACOSX/Poster.comp/manifest.json",
        "Poster.comp/.DS_Store",
        "Poster.comp/images/._a.png",
        "notes.txt",
    ] {
        zip.start_file(extra, options).unwrap();
        zip.write_all(b"x").unwrap();
    }
    check(
        &CompPackage::load_packed_folder(&zip.finish().unwrap().into_inner())
            .unwrap()
            .0,
    );

    let dir = std::env::temp_dir().join(format!("comp-mac-folder-{}", std::process::id()));
    zip::ZipArchive::new(Cursor::new(bytes))
        .unwrap()
        .extract(&dir)
        .unwrap();
    std::fs::write(dir.join("Poster.comp/images/.DS_Store"), "x").unwrap();
    let folder = CompPackage::load(dir.join("Poster.comp"));
    let other = CompPackage::load(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    check(&folder.unwrap());
    assert!(other
        .unwrap_err()
        .to_string()
        .contains("not a Compositor project"));
}
