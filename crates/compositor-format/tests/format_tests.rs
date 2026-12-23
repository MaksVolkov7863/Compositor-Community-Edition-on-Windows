use compositor_format::comp::{
    CompDimensions, CompDocument, CompGuide, CompLayerRecord, CompLayerTransform, CompManifest,
    CompPackage, COMP_FORMAT_ID,
};
use compositor_format::psd::{decode_psd_composite, read_psd};
use compositor_format::raster::{decode_image_bytes, encode_png, encode_tiff, encode_webp};
use std::collections::HashMap;

#[test]
fn test_comp_roundtrip_with_png_asset() {
    let png = encode_png(
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
        2,
        2,
    )
    .expect("encode png");

    let layer_id = "11111111-1111-4111-8111-111111111111".to_string();
    let manifest = CompManifest {
        format: COMP_FORMAT_ID.to_string(),
        version: 11,
        color_space: "sRGB".to_string(),
        uuid: "00000000-0000-4000-8000-000000000001".to_string(),
        dimensions: Some(CompDimensions {
            width: 2,
            height: 2,
        }),
        width: None,
        height: None,
        resolution: 144.0,
        active_layer_uuid: Some(layer_id.clone()),
        guides: Some(vec![CompGuide {
            id: Some("g1".into()),
            axis: "horizontal".into(),
            position: 1.0,
        }]),
        layers: vec![CompLayerRecord {
            uuid: layer_id.clone(),
            name: "Background".into(),
            visible: true,
            opacity: 1.0,
            blend_mode: "Normal".into(),
            transform: Some(CompLayerTransform {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0,
                rotation: 0.0,
                flip_x: false,
                flip_y: false,
                ..Default::default()
            }),
            image_file: Some(format!("{layer_id}.png")),
            ..Default::default()
        }],
        ..Default::default()
    };

    let mut assets = HashMap::new();
    assets.insert(format!("{layer_id}.png"), png.clone());
    let doc = CompDocument { manifest, assets };

    let zip_bytes = CompPackage::save_to_bytes(&doc).expect("save .comp");
    let loaded = CompPackage::load_from_bytes(&zip_bytes).expect("load .comp");

    assert_eq!(loaded.manifest.version, 11);
    assert_eq!(loaded.manifest.canvas_dimensions(), Some((2, 2)));
    assert_eq!(loaded.manifest.layers.len(), 1);
    assert_eq!(loaded.assets.get(&format!("{layer_id}.png")), Some(&png));

    // Verify canonical macOS Swift keys are written in manifest.json
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip_bytes)).unwrap();
    let mut manifest_json = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("manifest.json").unwrap(),
        &mut manifest_json,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&manifest_json).unwrap();
    assert_eq!(v["documentID"], "00000000-0000-4000-8000-000000000001");
    assert_eq!(v["width"], 2);
    assert_eq!(v["height"], 2);
    assert_eq!(v["activeLayerID"], layer_id);
    assert_eq!(v["layers"][0]["id"], layer_id);
    assert_eq!(v["layers"][0]["isVisible"], true);
    assert_eq!(
        v["layers"][0]["transform"]["origin"],
        serde_json::json!([0.0, 0.0])
    );
    assert_eq!(
        v["layers"][0]["transform"]["size"],
        serde_json::json!([2.0, 2.0])
    );
}

#[test]
fn test_comp_rejects_path_traversal_and_bad_version() {
    let mut bad = CompManifest {
        format: COMP_FORMAT_ID.to_string(),
        version: 99,
        color_space: "sRGB".to_string(),
        uuid: "doc".into(),
        dimensions: Some(CompDimensions {
            width: 10,
            height: 10,
        }),
        width: None,
        height: None,
        resolution: 72.0,
        active_layer_uuid: None,
        guides: None,
        layers: vec![],
        ..Default::default()
    };
    assert!(bad.validate().is_err());

    bad.version = 26;
    assert!(bad.validate().is_err());

    bad.version = 25;
    assert!(bad.validate().is_ok());

    bad.version = 27;
    assert!(bad.validate().is_ok());

    bad.version = 9;
    bad.layers.push(CompLayerRecord {
        uuid: "l1".into(),
        name: "Evil".into(),
        visible: true,
        opacity: 1.0,
        blend_mode: "Normal".into(),
        image_file: Some("../secret.png".into()),
        ..Default::default()
    });
    assert!(bad.validate().is_err());
}

#[test]
fn test_comp_preserves_unknown_fields_and_loads_macos_directory_package() {
    let png = encode_png(&[10, 20, 30, 255], 1, 1).expect("encode png");
    let raw_manifest = serde_json::json!({
        "format": COMP_FORMAT_ID,
        "version": 27,
        "colorSpace": "sRGB",
        "documentID": "0C5E7A91-3B2D-4F6A-8E1C-9D0B7A6F5E4D",
        "width": 1,
        "height": 1,
        "resolution": 72,
        "activeLayerID": "6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F",
        "futureMacFlag": { "enabled": true },
        "layers": [{
            "id": "6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F",
            "name": "Hidden Layer",
            "isVisible": false,
            "opacity": 0.5,
            "blendMode": "Normal",
            "imageFile": "6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F.png",
            "futureLayerTag": "keep-me",
            "transform": {
                "origin": [5.0, 6.0],
                "size": [1.0, 1.0],
                "rotation": 0.0,
                "flipX": false,
                "flipY": false,
                "sampling": "Nearest"
            }
        }]
    });

    let dir =
        std::env::temp_dir().join(format!("compositor-macos-pkg-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("images")).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&raw_manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("images")
            .join("6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F.png"),
        &png,
    )
    .unwrap();

    let loaded = CompPackage::load(&dir).expect("load macOS directory package");
    assert_eq!(loaded.manifest.version, 27);
    assert!(loaded.manifest.has_unknown_metadata());
    assert!(!loaded.manifest.layers[0].visible);
    assert_eq!(
        loaded.manifest.layers[0]
            .transform
            .as_ref()
            .unwrap()
            .resolved_origin(),
        [5.0, 6.0]
    );

    // Save to ZIP file twice to verify atomic overwrite + unknown field preservation
    let zip_path = std::env::temp_dir().join(format!(
        "compositor-atomic-overwrite-{}.comp",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&zip_path);
    CompPackage::save(&zip_path, &loaded).expect("first atomic save");
    CompPackage::save(&zip_path, &loaded).expect("second atomic overwrite");
    let reloaded = CompPackage::load(&zip_path).expect("reload saved zip");
    assert!(reloaded.manifest.has_unknown_metadata());
    assert_eq!(
        reloaded.manifest.extra.get("futureMacFlag"),
        Some(&serde_json::json!({ "enabled": true }))
    );
    assert_eq!(
        reloaded.manifest.layers[0].extra.get("futureLayerTag"),
        Some(&serde_json::json!("keep-me"))
    );

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&zip_path);
}

#[test]
fn test_tiff_roundtrip_and_psd_raw_composite() {
    let rgba = vec![
        255, 10, 20, 255, 30, 200, 40, 128, 50, 60, 240, 255, 0, 0, 0, 0,
    ];
    let tiff = encode_tiff(&rgba, 2, 2).expect("encode tiff");
    let decoded = decode_image_bytes(&tiff, "tiff").expect("decode tiff");
    assert_eq!((decoded.width, decoded.height), (2, 2));
    assert_eq!(decoded.format, "tiff");
    assert_eq!(decoded.rgba, rgba);

    // Minimal valid 2x1 8-bit RGB raw PSD
    let mut psd = Vec::new();
    psd.extend_from_slice(b"8BPS");
    psd.extend_from_slice(&1u16.to_be_bytes()); // PSD v1
    psd.extend_from_slice(&[0u8; 6]); // reserved
    psd.extend_from_slice(&3u16.to_be_bytes()); // 3 channels (RGB)
    psd.extend_from_slice(&1u32.to_be_bytes()); // height = 1
    psd.extend_from_slice(&2u32.to_be_bytes()); // width = 2
    psd.extend_from_slice(&8u16.to_be_bytes()); // 8-bit
    psd.extend_from_slice(&3u16.to_be_bytes()); // RGB
    psd.extend_from_slice(&0u32.to_be_bytes()); // color mode len
    psd.extend_from_slice(&0u32.to_be_bytes()); // image resources len
    psd.extend_from_slice(&0u32.to_be_bytes()); // layer/mask len
    psd.extend_from_slice(&0u16.to_be_bytes()); // compression = 0 (raw)
                                                // Planar R, G, B for 2 pixels: (10,20,30) and (40,50,60)
    psd.extend_from_slice(&[10, 40, 20, 50, 30, 60]);

    let doc = read_psd(&psd).expect("read psd");
    assert_eq!((doc.width, doc.height, doc.channels), (2, 1, 3));
    let comp = decode_psd_composite(&psd).expect("decode psd composite");
    assert_eq!(comp.rgba, vec![10, 20, 30, 255, 40, 50, 60, 255]);
}

#[test]
fn test_psd_per_layer_decoding() {
    use compositor_format::decode_psd_layers;

    // Build a valid 2x1 8-bit RGB PSD with 1 RGBA layer ("Hero")
    let mut layer_record = Vec::new();
    layer_record.extend_from_slice(&0i32.to_be_bytes()); // top = 0
    layer_record.extend_from_slice(&0i32.to_be_bytes()); // left = 0
    layer_record.extend_from_slice(&1i32.to_be_bytes()); // bottom = 1
    layer_record.extend_from_slice(&2i32.to_be_bytes()); // right = 2
    layer_record.extend_from_slice(&4u16.to_be_bytes()); // 4 channels: R, G, B, A
    for chan_id in [0i16, 1, 2, -1] {
        layer_record.extend_from_slice(&chan_id.to_be_bytes());
        layer_record.extend_from_slice(&4u32.to_be_bytes()); // 2-byte comp + 2 bytes data
    }
    layer_record.extend_from_slice(b"8BIM");
    layer_record.extend_from_slice(b"mul "); // Multiply
    layer_record.push(255); // opacity
    layer_record.push(0); // clipping
    layer_record.push(0); // flags (visible)
    layer_record.push(0); // filler

    // Extra data: mask len (0), blend range len (0), Pascal name "Hero" (len 4 + 4 bytes + 3 pad = 8? 1+4=5 -> pad 3 to 8)
    let mut extra = Vec::new();
    extra.extend_from_slice(&0u32.to_be_bytes()); // mask len
    extra.extend_from_slice(&0u32.to_be_bytes()); // blend range len
    extra.push(4);
    extra.extend_from_slice(b"Hero");
    extra.extend_from_slice(&[0u8; 3]); // pad to multiple of 4
    layer_record.extend_from_slice(&(extra.len() as u32).to_be_bytes());
    layer_record.extend_from_slice(&extra);

    // Channel pixel data (raw compression = 0): pixels (200,100,50,255) and (10,20,30,128)
    let mut chan_data = Vec::new();
    for plane in [[200u8, 10], [100, 20], [50, 30], [255, 128]] {
        chan_data.extend_from_slice(&0u16.to_be_bytes());
        chan_data.extend_from_slice(&plane);
    }

    let mut layer_info = Vec::new();
    layer_info.extend_from_slice(&1i16.to_be_bytes()); // 1 layer
    layer_info.extend_from_slice(&layer_record);
    layer_info.extend_from_slice(&chan_data);

    let mut layer_section = Vec::new();
    layer_section.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
    layer_section.extend_from_slice(&layer_info);

    let mut psd = Vec::new();
    psd.extend_from_slice(b"8BPS");
    psd.extend_from_slice(&1u16.to_be_bytes());
    psd.extend_from_slice(&[0u8; 6]);
    psd.extend_from_slice(&3u16.to_be_bytes());
    psd.extend_from_slice(&1u32.to_be_bytes()); // height
    psd.extend_from_slice(&2u32.to_be_bytes()); // width
    psd.extend_from_slice(&8u16.to_be_bytes());
    psd.extend_from_slice(&3u16.to_be_bytes());
    psd.extend_from_slice(&0u32.to_be_bytes()); // color mode
    psd.extend_from_slice(&0u32.to_be_bytes()); // resources
    psd.extend_from_slice(&(layer_section.len() as u32).to_be_bytes());
    psd.extend_from_slice(&layer_section);

    let decoded = decode_psd_layers(&psd).expect("decode psd layers");
    assert_eq!(decoded.layers.len(), 1);
    assert_eq!(decoded.layers[0].meta.name, "Hero");
    assert_eq!(decoded.layers[0].meta.blend_mode, "Multiply");
    assert_eq!(
        decoded.layers[0].rgba,
        vec![200, 100, 50, 255, 10, 20, 30, 128]
    );
}

#[test]
fn test_webp_roundtrip() {
    let rgba = vec![
        255, 10, 20, 255, 30, 200, 40, 128, 50, 60, 240, 255, 0, 0, 0, 0,
    ];
    let webp = encode_webp(&rgba, 2, 2).expect("encode webp");
    assert_eq!(&webp[..4], b"RIFF");
    assert_eq!(&webp[8..12], b"WEBP");
    let decoded = decode_image_bytes(&webp, "webp").expect("decode webp");
    assert_eq!((decoded.width, decoded.height), (2, 2));
    assert_eq!(decoded.format, "webp");
    assert_eq!(decoded.rgba, rgba);
}

#[test]
fn test_gif_animation_roundtrip() {
    use compositor_format::{decode_gif_frames, encode_gif_frames, GifFrame};

    let f1 = GifFrame {
        width: 4,
        height: 4,
        delay_ms: 120,
        rgba: [255, 0, 0, 255].repeat(16),
    };
    let f2 = GifFrame {
        width: 4,
        height: 4,
        delay_ms: 250,
        rgba: [0, 0, 255, 255].repeat(16),
    };
    let gif_bytes = encode_gif_frames(4, 4, &[f1, f2], 0).expect("encode gif");
    assert_eq!(&gif_bytes[..6], b"GIF89a");

    let decoded = decode_gif_frames(&gif_bytes).expect("decode gif");
    assert_eq!((decoded.width, decoded.height), (4, 4));
    assert_eq!(decoded.frames.len(), 2);
    assert_eq!(decoded.frames[0].delay_ms, 120);
    assert_eq!(decoded.frames[1].delay_ms, 250);
    assert_eq!(decoded.frames[0].rgba[0], 255);
    assert_eq!(decoded.frames[1].rgba[2], 255);
}

#[test]
fn test_movie_layer_metadata_and_export_args() {
    use compositor_format::{
        build_movie_export_args, parse_ffprobe_json, MovieCropRect, MovieExportOptions,
        MovieLayerMeta,
    };

    let sample_probe = r#"{
        "streams": [
            {
                "codec_type": "video",
                "codec_name": "h264",
                "width": 1920,
                "height": 1080,
                "avg_frame_rate": "30000/1001",
                "duration": "12.5"
            },
            { "codec_type": "audio", "codec_name": "aac" }
        ],
        "format": { "duration": "12.5" }
    }"#;
    let info = parse_ffprobe_json(sample_probe).expect("parse ffprobe json");
    assert_eq!((info.width, info.height), (1920, 1080));
    assert!((info.fps - 29.97).abs() < 0.05);
    assert!(info.has_audio);
    assert_eq!(info.codec_name, "h264");

    let mut meta = MovieLayerMeta {
        source_path: "/videos/clip.mp4".into(),
        width: info.width,
        height: info.height,
        duration_sec: info.duration_sec,
        fps: info.fps,
        current_time_sec: 1.0,
        trim_start_sec: 0.0,
        trim_end_sec: None,
        crop_rect: None,
        target_width: None,
        target_height: None,
        muted: false,
        looped: true,
    };

    meta.apply_resize(960, 540);
    meta.apply_crop(100, 50, 400, 300);
    assert_eq!(
        meta.crop_rect,
        Some(MovieCropRect {
            x: 200,
            y: 100,
            width: 800,
            height: 600,
        })
    );
    meta.set_trim_range(2.0, Some(8.5));
    assert_eq!(meta.current_time_sec, 2.0);
    assert_eq!(meta.trim_end_sec, Some(8.5));

    let args = build_movie_export_args(&MovieExportOptions {
        source_path: meta.source_path.clone(),
        output_path: "/tmp/out.mp4".into(),
        trim_start_sec: meta.trim_start_sec,
        trim_end_sec: meta.trim_end_sec,
        crop_rect: meta.crop_rect,
        resize_width: meta.target_width,
        resize_height: meta.target_height,
        muted: true,
    });
    assert!(args.contains(&"-ss".to_string()));
    assert!(args.contains(&"-t".to_string()));
    assert!(args.contains(&"crop=800:600:200:100,scale=400:300".to_string()));
    assert!(args.contains(&"-an".to_string()));
}

#[test]
fn test_multilayer_psd_export_roundtrip() {
    use compositor_format::{
        decode_psd_composite, decode_psd_layers, encode_psd_layers, PsdExportDocument,
        PsdExportLayer,
    };

    let bg_rgba = [20u8, 40, 80, 255].repeat(16); // 4x4 opaque dark blue
    let fg_rgba = [240u8, 120, 30, 200].repeat(4); // 2x2 orange offset at (1, 1)
    let mask_alpha = vec![255, 128, 64, 0];

    let doc = PsdExportDocument {
        width: 4,
        height: 4,
        resolution: 300,
        layers: vec![
            PsdExportLayer {
                name: "Background".into(),
                x: 0,
                y: 0,
                width: 4,
                height: 4,
                opacity: 1.0,
                blend_mode: "Normal".into(),
                visible: true,
                clipping: false,
                rgba: bg_rgba.clone(),
                mask_alpha: None,
            },
            PsdExportLayer {
                name: "Accent Layer".into(),
                x: 1,
                y: 1,
                width: 2,
                height: 2,
                opacity: 0.5,
                blend_mode: "Multiply".into(),
                visible: false,
                clipping: true,
                rgba: fg_rgba.clone(),
                mask_alpha: Some(mask_alpha),
            },
        ],
        composite_rgba: bg_rgba.clone(),
    };

    let psd_bytes = encode_psd_layers(&doc).expect("encode multi-layer PSD");
    assert_eq!(&psd_bytes[0..4], b"8BPS");

    let decoded = decode_psd_layers(&psd_bytes).expect("decode exported PSD");
    assert_eq!((decoded.doc.width, decoded.doc.height), (4, 4));
    assert_eq!(decoded.doc.resolution, 300);
    assert_eq!(decoded.layers.len(), 2);

    assert_eq!(decoded.layers[0].meta.name, "Background");
    assert_eq!(decoded.layers[0].meta.blend_mode, "Normal");
    assert!(decoded.layers[0].meta.is_visible);
    assert_eq!(decoded.layers[0].rgba, bg_rgba);

    assert_eq!(decoded.layers[1].meta.name, "Accent Layer");
    assert_eq!(decoded.layers[1].meta.blend_mode, "Multiply");
    assert!(!decoded.layers[1].meta.is_visible);
    assert!(decoded.layers[1].meta.clipping);
    assert_eq!(decoded.layers[1].meta.bounds.x, 1);
    assert_eq!(decoded.layers[1].meta.bounds.y, 1);
    assert_eq!(decoded.layers[1].rgba, fg_rgba);

    let comp = decode_psd_composite(&psd_bytes).expect("decode composite");
    assert_eq!(comp.rgba, bg_rgba);
}

#[test]
fn test_16bit_rgba16_png_tiff_and_gradient_precision() {
    use compositor_core::Rgba16Buffer;
    use compositor_format::{decode_png16, encode_png16, encode_tiff16};

    // Smooth 16-bit gradient spanning just 4 8-bit steps (values 1000..1512 out of 65535)
    let w = 16u32;
    let h = 4u32;
    let mut data16 = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let v = 1000u16 + (x as u16) * 32 + (y as u16) * 4;
            data16.extend_from_slice(&[v, v, v, 65535]);
        }
    }

    // 16-bit PNG must preserve exact 16-bit values losslessly
    let png16 = encode_png16(&data16, w, h).expect("encode 16-bit PNG");
    let (dw, dh, decoded16) = decode_png16(&png16).expect("decode 16-bit PNG");
    assert_eq!((dw, dh), (w, h));
    assert_eq!(decoded16, data16);

    // 16-bit TIFF encodes cleanly
    let tiff16 = encode_tiff16(&data16, w, h).expect("encode 16-bit TIFF");
    assert!(tiff16.len() > 64);

    // 16-bit exposure headroom: shifting down by -2 stops and back +2 stops preserves precision
    // far better than 8-bit quantization.
    let mut buf16 = Rgba16Buffer {
        width: w,
        height: h,
        data: data16.clone(),
    };
    buf16.apply_exposure(-2.0);
    buf16.apply_exposure(2.0);
    for (orig, after) in data16.iter().zip(&buf16.data) {
        assert!(
            orig.abs_diff(*after) <= 4,
            "16-bit exposure round-trip lost precision"
        );
    }

    // Bayer dithered 16->8 downconversion stays bounded and smooth
    let dithered = buf16.to_rgba8_dithered();
    assert_eq!(dithered.len(), (w * h * 4) as usize);
    assert_eq!(dithered[3], 255);
}

#[test]
fn test_psd_artboards_and_group_hierarchy() {
    use compositor_format::{decode_psd_layers, parse_artboard_block, read_psd, PsdBounds};

    fn build_artb_block(left: f64, top: f64, right: f64, bottom: f64) -> Vec<u8> {
        let mut d = Vec::new();
        let push_key = |buf: &mut Vec<u8>, k: &str| {
            let len: u32 = if k.len() == 4 { 0 } else { k.len() as u32 };
            buf.extend_from_slice(&len.to_be_bytes());
            buf.extend_from_slice(k.as_bytes());
        };
        d.extend_from_slice(&16u32.to_be_bytes()); // descriptor version 16
        d.extend_from_slice(&0u32.to_be_bytes()); // empty unicode class name
        push_key(&mut d, "null");
        d.extend_from_slice(&1u32.to_be_bytes()); // 1 item
        push_key(&mut d, "artboardRect");
        d.extend_from_slice(b"Objc");
        d.extend_from_slice(&0u32.to_be_bytes()); // empty unicode class name
        push_key(&mut d, "classFloatRect");
        d.extend_from_slice(&4u32.to_be_bytes());
        for (name, val) in [
            ("Top ", top),
            ("Left", left),
            ("Btom", bottom),
            ("Rght", right),
        ] {
            push_key(&mut d, name);
            d.extend_from_slice(b"doub");
            d.extend_from_slice(&val.to_be_bytes());
        }
        d
    }

    assert_eq!(
        parse_artboard_block(&build_artb_block(120.0, 0.0, 180.0, 50.0)),
        Some(PsdBounds {
            x: 120,
            y: 0,
            width: 60,
            height: 50,
        })
    );

    // Helper to build a PSD layer record + channel data with optional lsct/artb extra blocks.
    struct LayerSpec<'a> {
        name: &'a str,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        rgb: [u8; 3],
        lsct: Option<u32>,
        artb: Option<Vec<u8>>,
    }

    let specs = [
        // Bottom-to-top PSD order matching PSDArtboardTests.swift:
        // Loose layer outside artboards, then Phone artboard (divider=3, Red, header=1),
        // then Tablet artboard (divider=3, Blue, header=1).
        LayerSpec {
            name: "Loose",
            x: 0,
            y: 90,
            w: 2,
            h: 2,
            rgb: [0, 255, 0],
            lsct: None,
            artb: None,
        },
        LayerSpec {
            name: "</Layer group>",
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            rgb: [0, 0, 0],
            lsct: Some(3),
            artb: None,
        },
        LayerSpec {
            name: "Red",
            x: 10,
            y: 20,
            w: 2,
            h: 2,
            rgb: [255, 0, 0],
            lsct: None,
            artb: None,
        },
        LayerSpec {
            name: "Phone",
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            rgb: [0, 0, 0],
            lsct: Some(1),
            artb: Some(build_artb_block(0.0, 0.0, 80.0, 60.0)),
        },
        LayerSpec {
            name: "</Layer group>",
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            rgb: [0, 0, 0],
            lsct: Some(3),
            artb: None,
        },
        LayerSpec {
            name: "Blue",
            x: 130,
            y: 10,
            w: 2,
            h: 2,
            rgb: [0, 0, 255],
            lsct: None,
            artb: None,
        },
        LayerSpec {
            name: "Tablet",
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            rgb: [0, 0, 0],
            lsct: Some(1),
            artb: Some(build_artb_block(120.0, 0.0, 180.0, 50.0)),
        },
    ];

    let mut records = Vec::new();
    let mut chans_data = Vec::new();
    for s in &specs {
        let px_count = (s.w * s.h) as usize;
        let chan_len = (2 + px_count) as u32;
        records.extend_from_slice(&s.y.to_be_bytes());
        records.extend_from_slice(&s.x.to_be_bytes());
        records.extend_from_slice(&(s.y + s.h as i32).to_be_bytes());
        records.extend_from_slice(&(s.x + s.w as i32).to_be_bytes());
        records.extend_from_slice(&4u16.to_be_bytes());
        for cid in [0i16, 1, 2, -1] {
            records.extend_from_slice(&cid.to_be_bytes());
            records.extend_from_slice(&chan_len.to_be_bytes());
        }
        records.extend_from_slice(b"8BIMnorm");
        records.extend_from_slice(&[255, 0, 0, 0]);

        let mut extra = Vec::new();
        extra.extend_from_slice(&0u32.to_be_bytes()); // mask
        extra.extend_from_slice(&0u32.to_be_bytes()); // blend ranges
        let nb = s.name.as_bytes();
        extra.push(nb.len() as u8);
        extra.extend_from_slice(nb);
        let pad4 = (4 - ((1 + nb.len()) % 4)) % 4;
        extra.extend(std::iter::repeat_n(0u8, pad4));
        if let Some(div) = s.lsct {
            extra.extend_from_slice(b"8BIMlsct");
            extra.extend_from_slice(&4u32.to_be_bytes());
            extra.extend_from_slice(&div.to_be_bytes());
        }
        if let Some(ref ab) = s.artb {
            extra.extend_from_slice(b"8BIMartb");
            extra.extend_from_slice(&(ab.len() as u32).to_be_bytes());
            extra.extend_from_slice(ab);
            if !ab.len().is_multiple_of(2) {
                extra.push(0);
            }
        }
        records.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        records.extend_from_slice(&extra);

        for val in [s.rgb[0], s.rgb[1], s.rgb[2], 255u8] {
            chans_data.extend_from_slice(&0u16.to_be_bytes());
            chans_data.extend(std::iter::repeat_n(val, px_count));
        }
    }

    let mut layer_info = Vec::new();
    layer_info.extend_from_slice(&(specs.len() as i16).to_be_bytes());
    layer_info.extend_from_slice(&records);
    layer_info.extend_from_slice(&chans_data);
    if !layer_info.len().is_multiple_of(2) {
        layer_info.push(0);
    }
    let mut section = Vec::new();
    section.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
    section.extend_from_slice(&layer_info);

    let mut psd = Vec::new();
    psd.extend_from_slice(b"8BPS");
    psd.extend_from_slice(&1u16.to_be_bytes());
    psd.extend_from_slice(&[0u8; 6]);
    psd.extend_from_slice(&3u16.to_be_bytes());
    psd.extend_from_slice(&100u32.to_be_bytes());
    psd.extend_from_slice(&200u32.to_be_bytes());
    psd.extend_from_slice(&8u16.to_be_bytes());
    psd.extend_from_slice(&3u16.to_be_bytes());
    psd.extend_from_slice(&0u32.to_be_bytes());
    psd.extend_from_slice(&0u32.to_be_bytes());
    psd.extend_from_slice(&(section.len() as u32).to_be_bytes());
    psd.extend_from_slice(&section);

    let doc = read_psd(&psd).expect("read artboard PSD");
    let boards = doc.artboards().expect("must detect artboards");
    let names: Vec<&str> = boards.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, vec!["Phone", "Tablet"]);
    assert_eq!(
        boards[0].bounds,
        PsdBounds {
            x: 0,
            y: 0,
            width: 80,
            height: 60
        }
    );
    assert_eq!(
        boards[1].bounds,
        PsdBounds {
            x: 120,
            y: 0,
            width: 60,
            height: 50
        }
    );

    let decoded = decode_psd_layers(&psd).expect("decode artboard PSD layers");
    assert_eq!(decoded.artboards.len(), 2);
    // Phone contains only "Red" at (10, 20) relative to (0, 0)
    assert_eq!(decoded.artboards[0].layer_indices.len(), 1);
    let red = &decoded.layers[decoded.artboards[0].layer_indices[0]];
    assert_eq!(red.meta.name, "Red");
    assert_eq!(
        (
            red.meta.bounds.x - decoded.artboards[0].bounds.x,
            red.meta.bounds.y - decoded.artboards[0].bounds.y
        ),
        (10, 20)
    );
    assert_eq!(&red.rgba[0..4], &[255, 0, 0, 255]);

    // Tablet contains only "Blue" translated from (130, 10) -> (10, 10) relative to (120, 0)
    assert_eq!(decoded.artboards[1].layer_indices.len(), 1);
    let blue = &decoded.layers[decoded.artboards[1].layer_indices[0]];
    assert_eq!(blue.meta.name, "Blue");
    assert_eq!(
        (
            blue.meta.bounds.x - decoded.artboards[1].bounds.x,
            blue.meta.bounds.y - decoded.artboards[1].bounds.y
        ),
        (10, 10)
    );
    assert_eq!(&blue.rgba[0..4], &[0, 0, 255, 255]);
}
