//! Generates the 5-file golden exchange test pack in `dist/exchange-test-pack/`
//! for manual two-way verification on physical macOS Compositor (`56447ac`) and Adobe Photoshop:
//!   1. `01_basic_v11.comp`           — multi-layer RGB doc with guides and blend modes
//!   2. `02_detached_mask_v25.comp`   — layer with detached, rotated, disabled raster mask
//!   3. `03_animated_gif_v25.comp`    — animated GIF layer with 3 frames & custom frame order
//!   4. `04_unknown_fields_v27.comp`  — v27 manifest with unknown future fields preserved in `extra`
//!   5. `05_multilayer_export.psd`    — 4-layer PSD (Normal, Multiply 50%, Clipping, Cyrillic + Mask)

use compositor_format::{
    encode_gif_frames, encode_png, encode_psd_layers, CompDimensions, CompDocument, CompGuide,
    CompLayerRecord, CompLayerTransform, CompManifest, CompPackage, GifFrame, PsdExportDocument,
    PsdExportLayer, COMP_FORMAT_ID,
};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

fn solid_rgba(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut buf = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        buf.extend_from_slice(&rgba);
    }
    buf
}

fn base_manifest(version: u32, uuid: &str, w: u32, h: u32) -> CompManifest {
    CompManifest {
        format: COMP_FORMAT_ID.to_string(),
        version,
        color_space: "sRGB".to_string(),
        uuid: uuid.to_string(),
        dimensions: Some(CompDimensions {
            width: w,
            height: h,
        }),
        width: Some(w),
        height: Some(h),
        resolution: 72.0,
        ..Default::default()
    }
}

fn main() {
    let out_dir = PathBuf::from("dist").join("exchange-test-pack");
    std::fs::create_dir_all(&out_dir).expect("create exchange-test-pack dir");

    let red_png = encode_png(&solid_rgba(128, 128, [220, 40, 40, 255]), 128, 128).unwrap();
    let blue_png = encode_png(&solid_rgba(64, 64, [40, 100, 235, 255]), 64, 64).unwrap();
    let mask_png = encode_png(&solid_rgba(64, 64, [255, 255, 255, 180]), 64, 64).unwrap();

    // 1. Basic v11 .comp
    let mut m1 = base_manifest(11, "exchange-pack-v11", 256, 256);
    m1.active_layer_uuid = Some("layer-mul".into());
    m1.guides = Some(vec![CompGuide {
        id: Some("guide-v1".into()),
        axis: "vertical".into(),
        position: 128.0,
    }]);
    m1.layers = vec![
        CompLayerRecord {
            uuid: "layer-bg".into(),
            name: "Background".into(),
            visible: true,
            opacity: 1.0,
            blend_mode: "Normal".into(),
            image_file: Some("layers/bg.png".into()),
            transform: Some(CompLayerTransform {
                x: 0.0,
                y: 0.0,
                width: 128.0,
                height: 128.0,
                ..Default::default()
            }),
            ..Default::default()
        },
        CompLayerRecord {
            uuid: "layer-mul".into(),
            name: "Multiply Accent".into(),
            visible: true,
            opacity: 0.65,
            blend_mode: "Multiply".into(),
            image_file: Some("layers/accent.png".into()),
            transform: Some(CompLayerTransform {
                x: 64.0,
                y: 64.0,
                width: 64.0,
                height: 64.0,
                ..Default::default()
            }),
            ..Default::default()
        },
    ];
    let mut a1 = HashMap::new();
    a1.insert("layers/bg.png".into(), red_png.clone());
    a1.insert("layers/accent.png".into(), blue_png.clone());
    CompPackage::save(
        out_dir.join("01_basic_v11.comp"),
        &CompDocument {
            manifest: m1,
            assets: a1,
        },
    )
    .unwrap();

    // 2. Detached rotated disabled mask v25 .comp
    let mut m2 = base_manifest(25, "exchange-pack-mask-v25", 256, 256);
    m2.layers = vec![CompLayerRecord {
        uuid: "layer-masked".into(),
        name: "Detached Mask Layer".into(),
        visible: true,
        opacity: 1.0,
        blend_mode: "Normal".into(),
        image_file: Some("layers/base.png".into()),
        mask_file: Some("masks/detached.png".into()),
        mask_enabled: Some(false),
        mask_linked: Some(false),
        mask_placement: Some(json!({
            "origin": [10.0, 15.0],
            "size": [64.0, 64.0],
            "rotation": 0.25,
            "flipX": false,
            "flipY": false
        })),
        transform: Some(CompLayerTransform {
            x: 32.0,
            y: 32.0,
            width: 128.0,
            height: 128.0,
            ..Default::default()
        }),
        ..Default::default()
    }];
    let mut a2 = HashMap::new();
    a2.insert("layers/base.png".into(), red_png.clone());
    a2.insert("masks/detached.png".into(), mask_png);
    CompPackage::save(
        out_dir.join("02_detached_mask_v25.comp"),
        &CompDocument {
            manifest: m2,
            assets: a2,
        },
    )
    .unwrap();

    // 3. Animated GIF v25 .comp
    let gif_bytes = encode_gif_frames(
        64,
        64,
        &[
            GifFrame {
                width: 64,
                height: 64,
                delay_ms: 100,
                rgba: solid_rgba(64, 64, [240, 40, 40, 255]),
            },
            GifFrame {
                width: 64,
                height: 64,
                delay_ms: 200,
                rgba: solid_rgba(64, 64, [40, 220, 60, 255]),
            },
            GifFrame {
                width: 64,
                height: 64,
                delay_ms: 150,
                rgba: solid_rgba(64, 64, [40, 80, 240, 255]),
            },
        ],
        0,
    )
    .unwrap();
    let mut m3 = base_manifest(25, "exchange-pack-gif-v25", 128, 128);
    m3.layers = vec![CompLayerRecord {
        uuid: "layer-gif".into(),
        name: "Animated GIF".into(),
        visible: true,
        opacity: 1.0,
        blend_mode: "Normal".into(),
        image_file: Some("layers/frame0.png".into()),
        gif: Some(json!({
            "sourceFile": "media/anim.gif",
            "frameOrder": [0, 2, 1],
            "selectedFrameIndex": 1
        })),
        ..Default::default()
    }];
    let mut a3 = HashMap::new();
    a3.insert("layers/frame0.png".into(), blue_png);
    a3.insert("media/anim.gif".into(), gif_bytes);
    CompPackage::save(
        out_dir.join("03_animated_gif_v25.comp"),
        &CompDocument {
            manifest: m3,
            assets: a3,
        },
    )
    .unwrap();

    // 4. Future v27 .comp with unknown fields preserved in `extra`
    let mut m4 = base_manifest(27, "exchange-pack-v27", 128, 128);
    m4.extra.insert(
        "futureFeatureFlag".into(),
        json!({ "enabled": true, "rev": 27 }),
    );
    m4.layers = vec![CompLayerRecord {
        uuid: "layer-future".into(),
        name: "Future Layer".into(),
        visible: true,
        opacity: 1.0,
        blend_mode: "Normal".into(),
        image_file: Some("layers/f.png".into()),
        ..Default::default()
    }];
    let mut a4 = HashMap::new();
    a4.insert("layers/f.png".into(), red_png);
    CompPackage::save(
        out_dir.join("04_unknown_fields_v27.comp"),
        &CompDocument {
            manifest: m4,
            assets: a4,
        },
    )
    .unwrap();

    // 5. Multi-layer PSD with Normal, Multiply 50%, Clipping, and Cyrillic name + Mask
    let psd_bytes = encode_psd_layers(&PsdExportDocument {
        width: 128,
        height: 128,
        resolution: 72,
        composite_rgba: solid_rgba(128, 128, [180, 120, 160, 255]),
        layers: vec![
            PsdExportLayer {
                name: "Base Layer".into(),
                x: 0,
                y: 0,
                width: 128,
                height: 128,
                opacity: 1.0,
                blend_mode: "Normal".into(),
                visible: true,
                clipping: false,
                rgba: solid_rgba(128, 128, [220, 220, 220, 255]),
                mask_alpha: None,
            },
            PsdExportLayer {
                name: "Multiply 50%".into(),
                x: 16,
                y: 16,
                width: 96,
                height: 96,
                opacity: 0.5,
                blend_mode: "Multiply".into(),
                visible: true,
                clipping: false,
                rgba: solid_rgba(96, 96, [200, 60, 60, 255]),
                mask_alpha: None,
            },
            PsdExportLayer {
                name: "Clipped Accent".into(),
                x: 32,
                y: 32,
                width: 64,
                height: 64,
                opacity: 1.0,
                blend_mode: "Normal".into(),
                visible: true,
                clipping: true,
                rgba: solid_rgba(64, 64, [40, 180, 240, 255]),
                mask_alpha: None,
            },
            PsdExportLayer {
                name: "Слой с маской".into(),
                x: 8,
                y: 8,
                width: 64,
                height: 64,
                opacity: 0.9,
                blend_mode: "Screen".into(),
                visible: true,
                clipping: false,
                rgba: solid_rgba(64, 64, [255, 220, 60, 255]),
                mask_alpha: Some(vec![200u8; 64 * 64]),
            },
        ],
    })
    .unwrap();
    std::fs::write(out_dir.join("05_multilayer_export.psd"), psd_bytes).unwrap();
    println!("Generated 5-file exchange pack in {}", out_dir.display());
}
