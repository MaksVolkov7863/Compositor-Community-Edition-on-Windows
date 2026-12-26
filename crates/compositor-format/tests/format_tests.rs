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

#[test]
fn test_cmyk_soft_proof_gamut_export_and_cmyk_psd() {
    use compositor_format::{
        apply_soft_proof_rgba, build_proof_lookups, builtin_generic_cmyk_profile_bytes,
        decode_psd_layers, encode_jpeg_cmyk, encode_pdf_cmyk, encode_tiff_cmyk, list_cmyk_profiles,
        rgba_to_cmyk, BUILTIN_CMYK_PROFILE_NAME, PROOF_LUT_DIMENSION,
    };

    // 1. Profile enumeration always includes built-in Generic CMYK Profile
    let profiles = list_cmyk_profiles();
    assert!(profiles.iter().any(|p| p.name == BUILTIN_CMYK_PROFILE_NAME));
    let icc = builtin_generic_cmyk_profile_bytes();

    // 2. Soft proof + gamut warning 3D LUT (matches upstream CMYKTests.proofDullsWhatInkCantPrint)
    let lookups = build_proof_lookups(icc).expect("build proof lookups");
    let n = PROOF_LUT_DIMENSION;
    let entry = |data: &[f32], r: usize, g: usize, b: usize| -> [f32; 3] {
        let i = ((b * n + g) * n + r) * 4;
        [data[i], data[i + 1], data[i + 2]]
    };

    let gray = entry(&lookups.proof, 16, 16, 16);
    assert!(
        gray.iter().all(|&c| (c - 0.5).abs() < 0.04),
        "mid gray prints neutrally: {gray:?}"
    );
    let blue = entry(&lookups.proof, 0, 0, n - 1);
    assert!(
        blue[2] < 0.95 || blue[0] > 0.05,
        "saturated blue must dull in CMYK print gamut: {blue:?}"
    );
    assert_eq!(entry(&lookups.warning, 0, 0, n - 1), [0.5, 0.5, 0.5]);
    assert_eq!(entry(&lookups.warning, 16, 16, 16), gray);
    assert_eq!(entry(&lookups.marked, 0, 0, n - 1), [0.5, 0.5, 0.5]);
    assert_eq!(entry(&lookups.marked, n - 1, n - 1, n - 1), [1.0, 1.0, 1.0]);

    // Soft proof in-place on RGBA buffer preserves alpha & dulls saturated blue
    let mut swatch = vec![0u8, 0, 255, 255, 128, 128, 128, 200];
    apply_soft_proof_rgba(&mut swatch, icc, true, false).expect("soft proof rgba");
    assert!(
        swatch[2] < 240,
        "saturated blue dulled: {:?}",
        &swatch[0..4]
    );
    assert_eq!(swatch[3], 255);
    assert!((swatch[4] as i32 - 128).abs() <= 10 && swatch[7] == 200);

    // 3. Export test raster (half saturated blue, half mid gray) to CMYK TIFF, JPEG, PDF
    let (w, h) = (8u32, 4u32);
    let mut raster = Vec::with_capacity((w * h * 4) as usize);
    for _y in 0..h {
        for x in 0..w {
            if x < 4 {
                raster.extend_from_slice(&[0, 0, 255, 255]);
            } else {
                raster.extend_from_slice(&[128, 128, 128, 255]);
            }
        }
    }

    // 3a. TIFF CMYK: PhotometricInterpretation == 5 (CMYK) + ICCProfile tag 34675
    let tiff_bytes = encode_tiff_cmyk(&raster, w, h, 300, icc).expect("encode CMYK TIFF");
    let mut dec =
        tiff::decoder::Decoder::new(std::io::Cursor::new(&tiff_bytes)).expect("open TIFF");
    assert_eq!(
        dec.get_tag_u32(tiff::tags::Tag::PhotometricInterpretation)
            .expect("PhotometricInterpretation"),
        5
    );
    let embedded_icc = dec
        .get_tag_u8_vec(tiff::tags::Tag::IccProfile)
        .expect("ICCProfile tag 34675");
    assert_eq!(embedded_icc, icc);

    // 3b. JPEG CMYK: 4-component SOF0/SOF2 + APP2 ICC_PROFILE marker
    let jpeg_bytes = encode_jpeg_cmyk(&raster, w, h, 92, icc).expect("encode CMYK JPEG");
    assert_eq!(&jpeg_bytes[0..2], &[0xFF, 0xD8]);
    assert!(
        jpeg_bytes.windows(12).any(|w| w == b"ICC_PROFILE\0"),
        "JPEG must embed APP2 ICC_PROFILE"
    );
    // Verify Adobe APP14 marker ("Adobe") is present for CMYK JPEG
    assert!(
        jpeg_bytes.windows(5).any(|w| w == b"Adobe"),
        "CMYK JPEG must contain Adobe APP14 marker"
    );

    // 3c. PDF CMYK: single page with /ICCBased, /N 4, /Alternate /DeviceCMYK
    let pdf_bytes = encode_pdf_cmyk(&raster, w, h, 300, icc).expect("encode CMYK PDF");
    let pdf_text = String::from_utf8_lossy(&pdf_bytes);
    assert!(pdf_text.starts_with("%PDF-1.4"));
    assert!(pdf_text.contains("/N 4"));
    assert!(pdf_text.contains("/DeviceCMYK"));
    assert!(pdf_text.contains("/ICCBased"));

    // 4. Layered CMYK PSD (color_mode = 4, Image Resource 0x040F ICC profile) opens as sRGB
    let red_cmyk = rgba_to_cmyk(&[255, 0, 0, 255], [255, 255, 255], icc).unwrap();
    let gray_cmyk = rgba_to_cmyk(&[128, 128, 128, 255], [255, 255, 255], icc).unwrap();

    // Build Image Resources block containing 0x040F ICC profile
    let mut resources = Vec::new();
    resources.extend_from_slice(b"8BIM");
    resources.extend_from_slice(&0x040Fu16.to_be_bytes());
    resources.extend_from_slice(&0u16.to_be_bytes()); // empty Pascal name padded even
    resources.extend_from_slice(&(icc.len() as u32).to_be_bytes());
    resources.extend_from_slice(icc);
    if !icc.len().is_multiple_of(2) {
        resources.push(0);
    }

    // Build 2 CMYK layers ("Red" and "Gray"), 1x1 each, channels 0..=3 inverted (255 - ink)
    let mut records = Vec::new();
    let mut chan_data = Vec::new();
    for (name, cmyk) in [("Red", &red_cmyk), ("Gray", &gray_cmyk)] {
        records.extend_from_slice(&0i32.to_be_bytes());
        records.extend_from_slice(&0i32.to_be_bytes());
        records.extend_from_slice(&1i32.to_be_bytes());
        records.extend_from_slice(&1i32.to_be_bytes());
        records.extend_from_slice(&4u16.to_be_bytes());
        for cid in 0i16..4 {
            records.extend_from_slice(&cid.to_be_bytes());
            records.extend_from_slice(&3u32.to_be_bytes()); // 2-byte raw header + 1 pixel
        }
        records.extend_from_slice(b"8BIMnorm");
        records.extend_from_slice(&[255, 0, 0, 0]);
        let mut extra = Vec::new();
        extra.extend_from_slice(&0u32.to_be_bytes());
        extra.extend_from_slice(&0u32.to_be_bytes());
        let nb = name.as_bytes();
        extra.push(nb.len() as u8);
        extra.extend_from_slice(nb);
        let pad4 = (4 - ((1 + nb.len()) % 4)) % 4;
        extra.extend(std::iter::repeat_n(0u8, pad4));
        records.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        records.extend_from_slice(&extra);

        for &ink in cmyk.iter().take(4) {
            chan_data.extend_from_slice(&0u16.to_be_bytes());
            chan_data.push(255 - ink); // Photoshop inverted CMYK channel
        }
    }
    let mut layer_info = Vec::new();
    layer_info.extend_from_slice(&2i16.to_be_bytes());
    layer_info.extend_from_slice(&records);
    layer_info.extend_from_slice(&chan_data);
    if !layer_info.len().is_multiple_of(2) {
        layer_info.push(0);
    }
    let mut layer_section = Vec::new();
    layer_section.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
    layer_section.extend_from_slice(&layer_info);

    let mut cmyk_psd = Vec::new();
    cmyk_psd.extend_from_slice(b"8BPS");
    cmyk_psd.extend_from_slice(&1u16.to_be_bytes());
    cmyk_psd.extend_from_slice(&[0u8; 6]);
    cmyk_psd.extend_from_slice(&4u16.to_be_bytes()); // 4 CMYK channels
    cmyk_psd.extend_from_slice(&1u32.to_be_bytes());
    cmyk_psd.extend_from_slice(&1u32.to_be_bytes());
    cmyk_psd.extend_from_slice(&8u16.to_be_bytes());
    cmyk_psd.extend_from_slice(&4u16.to_be_bytes()); // ColorMode 4 = CMYK
    cmyk_psd.extend_from_slice(&0u32.to_be_bytes());
    cmyk_psd.extend_from_slice(&(resources.len() as u32).to_be_bytes());
    cmyk_psd.extend_from_slice(&resources);
    cmyk_psd.extend_from_slice(&(layer_section.len() as u32).to_be_bytes());
    cmyk_psd.extend_from_slice(&layer_section);

    let decoded_cmyk = decode_psd_layers(&cmyk_psd).expect("decode CMYK PSD layers");
    assert_eq!(
        decoded_cmyk.doc.cmyk_profile_name.as_deref(),
        Some(BUILTIN_CMYK_PROFILE_NAME)
    );
    assert_eq!(decoded_cmyk.layers.len(), 2);
    let red_px = &decoded_cmyk.layers[0].rgba;
    assert!(
        red_px[0] < 250 || red_px[1] > 5,
        "CMYK red prints duller than pure screen red: {red_px:?}"
    );
    let gray_px = &decoded_cmyk.layers[1].rgba;
    assert!(
        gray_px[0..3].iter().all(|&c| (c as i32 - 128).abs() <= 6) && gray_px[3] == 255,
        "CMYK mid gray stays neutral: {gray_px:?}"
    );
}

#[test]
fn test_pdf_multipage_import_300dpi_rotation_and_fit() {
    use compositor_format::{decode_pdf_pages, DEFAULT_PDF_IMPORT_DPI};

    // Build a valid 2-page PDF matching upstream `PDFImportTests.fixture()`:
    //  - Page 1: 200x100 pt with a red 50x50 square at top-left (PDF coords x=0, y=50..100).
    //  - Page 2: 100x50 pt with `/Rotate 90`, standing upright 50x100 pt.
    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets: Vec<usize> = vec![0];
    let push_obj = |pdf: &mut Vec<u8>, offsets: &mut Vec<usize>, id: usize, body: &str| {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };
    push_obj(
        &mut pdf,
        &mut offsets,
        1,
        "<< /Type /Catalog /Pages 2 0 R >>",
    );
    push_obj(
        &mut pdf,
        &mut offsets,
        2,
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>",
    );
    push_obj(
        &mut pdf,
        &mut offsets,
        3,
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>",
    );
    let p1_stream = "1 0 0 rg 0 50 50 50 re f\n";
    push_obj(
        &mut pdf,
        &mut offsets,
        4,
        &format!(
            "<< /Length {} >>\nstream\n{}endstream",
            p1_stream.len(),
            p1_stream
        ),
    );
    push_obj(
        &mut pdf,
        &mut offsets,
        5,
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Rotate 90 /Contents 6 0 R >>",
    );
    push_obj(
        &mut pdf,
        &mut offsets,
        6,
        "<< /Length 0 >>\nstream\nendstream",
    );
    let xref_off = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for &off in &offsets[1..] {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );

    // 1. New canvas at 300 DPI
    let decoded = decode_pdf_pages(&pdf, DEFAULT_PDF_IMPORT_DPI, None).expect("decode 2-page PDF");
    assert_eq!(decoded.dpi, 300.0);
    assert_eq!(decoded.pages.len(), 2);
    let p1 = &decoded.pages[0];
    let p2 = &decoded.pages[1];
    assert_eq!((p1.width, p1.height), (833, 417));
    assert_eq!((p2.width, p2.height), (208, 417));

    // Red square top-left (40, 40) is opaque red; empty page area (600, 300) is transparent
    let idx_sq = (40 * p1.width as usize + 40) * 4;
    assert_eq!(p1.rgba[idx_sq + 3], 255);
    assert!(p1.rgba[idx_sq] > 240 && p1.rgba[idx_sq + 1] < 10);
    let idx_bg = (300 * p1.width as usize + 600) * 4;
    assert_eq!(p1.rgba[idx_bg + 3], 0);

    // 2. Fit into an existing 1000x1000 canvas
    let fitted = decode_pdf_pages(&pdf, DEFAULT_PDF_IMPORT_DPI, Some((1000, 1000)))
        .expect("decode PDF fitted into 1000x1000");
    assert_eq!((fitted.pages[0].width, fitted.pages[0].height), (1000, 500));
    assert_eq!((fitted.pages[1].width, fitted.pages[1].height), (500, 1000));
    let f_sq = (50 * 1000 + 50) * 4;
    let f_bg = (50 * 1000 + 300) * 4;
    assert_eq!(fitted.pages[0].rgba[f_sq + 3], 255);
    assert_eq!(fitted.pages[0].rgba[f_bg + 3], 0);

    // 3. Damaged / non-PDF fails cleanly
    assert!(decode_pdf_pages(b"not a pdf", DEFAULT_PDF_IMPORT_DPI, None).is_err());
}

#[test]
fn test_raw_memory_guard_rejection_and_develop_pipeline() {
    use compositor_format::{
        can_prepare_raw, decode_raw_file, develop_linear_rgb_to_rgba16_and_rgba8, is_raw_extension,
        RawDevelopSettings, RawPrepareQueue,
    };

    // 1. Memory guard matching upstream RawImportTests.onlyWhatFitsEasilyInMemoryIsPrepared
    assert!(can_prepare_raw(20_000_000, 8u64 << 30));
    assert!(!can_prepare_raw(100_000_000, 8u64 << 30));
    assert!(can_prepare_raw(100_000_000, 64u64 << 30));

    for ext in ["dng", "CR2", "cr3", "NEF", "arw", "raf", "orf", "rw2"] {
        assert!(is_raw_extension(ext), "expected {ext} to be recognized RAW");
    }
    assert!(!is_raw_extension("png"));

    // 2. Non-RAW fake .dng fails cleanly without producing a layer
    let fake_path =
        std::env::temp_dir().join(format!("compositor-fake-raw-{}.dng", std::process::id()));
    std::fs::write(&fake_path, b"not a RAW").expect("write fake dng");
    let mut queue = RawPrepareQueue::default();
    queue.prepare(&fake_path, RawDevelopSettings::default(), 16u64 << 30);
    assert!(queue
        .take_or_decode(&fake_path, &RawDevelopSettings::default())
        .is_err());
    assert!(decode_raw_file(&fake_path, &RawDevelopSettings::default(), None).is_err());
    let _ = std::fs::remove_file(&fake_path);

    // 3. 16-bit linear develop math: exposure +1 stop brightens output, warm temp boosts red
    let linear = vec![0.18f32, 0.18, 0.18, 0.25, 0.25, 0.25];
    let base_cfg = RawDevelopSettings::default();
    let (base16, base8) =
        develop_linear_rgb_to_rgba16_and_rgba8(&linear, 2, 1, &base_cfg).expect("base develop");
    assert_eq!(base16.len(), 8);
    assert_eq!(base8.len(), 8);
    assert_eq!(base16[3], 65535);

    let mut bright_cfg = base_cfg.clone();
    bright_cfg.exposure = 1.0;
    let (bright16, _) =
        develop_linear_rgb_to_rgba16_and_rgba8(&linear, 2, 1, &bright_cfg).expect("bright develop");
    assert!(
        bright16[0] > base16[0] + 5000,
        "exposure +1 must brighten 16-bit output: {} vs {}",
        bright16[0],
        base16[0]
    );

    let mut warm_cfg = base_cfg.clone();
    warm_cfg.temperature = 7500.0;
    let (warm16, _) =
        develop_linear_rgb_to_rgba16_and_rgba8(&linear, 2, 1, &warm_cfg).expect("warm develop");
    assert!(
        warm16[0] > warm16[2],
        "warmer Kelvin must boost red over blue: R={} B={}",
        warm16[0],
        warm16[2]
    );

    // 4. Optional live camera RAW verification when RAW_FILE env var is set
    if let Ok(raw_path) = std::env::var("RAW_FILE") {
        let shot = RawDevelopSettings::default();
        let plain = decode_raw_file(&raw_path, &shot, None).expect("decode real RAW");
        let mut q = RawPrepareQueue::default();
        q.prepare(&raw_path, shot.clone(), 64u64 << 30);
        let prepared = q
            .take_or_decode(&raw_path, &shot)
            .expect("prepared real RAW");
        assert_eq!(prepared.rgba16, plain.rgba16);
        assert_eq!(prepared.rgba8, plain.rgba8);

        let mut brighter = shot.clone();
        brighter.exposure = 1.0;
        let changed = q
            .take_or_decode(&raw_path, &brighter)
            .expect("brighter real RAW");
        assert_ne!(changed.rgba16, plain.rgba16);
    }
}

#[test]
fn test_psd_deep_lfx2_tysh_vmsk_and_fill_layers() {
    use compositor_format::psd_effects::parse_lfx2_block;
    use compositor_format::psd_text::parse_tysh_block;
    use compositor_format::psd_vector::{
        parse_gdfl_block, parse_soco_block, parse_vmsk_block, PsdFillLayer,
    };

    fn push_unicode(out: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        out.extend_from_slice(&(units.len() as u32).to_be_bytes());
        for u in units {
            out.extend_from_slice(&u.to_be_bytes());
        }
    }
    fn push_key(out: &mut Vec<u8>, key: &str) {
        if key.len() == 4 {
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(key.as_bytes());
        } else {
            out.extend_from_slice(&(key.len() as u32).to_be_bytes());
            out.extend_from_slice(key.as_bytes());
        }
    }
    fn push_bool(out: &mut Vec<u8>, key: &str, v: bool) {
        push_key(out, key);
        out.extend_from_slice(b"bool");
        out.push(u8::from(v));
    }
    fn push_doub(out: &mut Vec<u8>, key: &str, v: f64) {
        push_key(out, key);
        out.extend_from_slice(b"doub");
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn push_untf(out: &mut Vec<u8>, key: &str, unit: &[u8; 4], v: f64) {
        push_key(out, key);
        out.extend_from_slice(b"UntF");
        out.extend_from_slice(unit);
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn push_enum(out: &mut Vec<u8>, key: &str, ty: &str, val: &str) {
        push_key(out, key);
        out.extend_from_slice(b"enum");
        push_key(out, ty);
        push_key(out, val);
    }
    fn push_rgb_obj(out: &mut Vec<u8>, key: &str, r: f64, g: f64, b: f64) {
        push_key(out, key);
        out.extend_from_slice(b"Objc");
        push_unicode(out, "");
        push_key(out, "RGBC");
        out.extend_from_slice(&3u32.to_be_bytes());
        push_doub(out, "Rd  ", r);
        push_doub(out, "Grn ", g);
        push_doub(out, "Bl  ", b);
    }

    // 1. Build lfx2 with Drop Shadow + Outer Glow + Stroke + Color Overlay + Bevel warning
    let mut lfx = Vec::new();
    lfx.extend_from_slice(&0u32.to_be_bytes()); // obj version
    lfx.extend_from_slice(&16u32.to_be_bytes()); // desc version
    push_unicode(&mut lfx, "");
    push_key(&mut lfx, "Lefx");
    lfx.extend_from_slice(&6u32.to_be_bytes());
    push_bool(&mut lfx, "masterFXSwitch", true);

    // DrSh
    push_key(&mut lfx, "DrSh");
    lfx.extend_from_slice(b"Objc");
    push_unicode(&mut lfx, "");
    push_key(&mut lfx, "DrSh");
    lfx.extend_from_slice(&6u32.to_be_bytes());
    push_bool(&mut lfx, "enab", true);
    push_rgb_obj(&mut lfx, "Clr ", 10.0, 20.0, 30.0);
    push_untf(&mut lfx, "Opct", b"#Prc", 80.0);
    push_untf(&mut lfx, "lagl", b"#Ang", 135.0);
    push_untf(&mut lfx, "Dstn", b"#Pxl", 9.0);
    push_untf(&mut lfx, "blur", b"#Pxl", 12.0);

    // OrGl
    push_key(&mut lfx, "OrGl");
    lfx.extend_from_slice(b"Objc");
    push_unicode(&mut lfx, "");
    push_key(&mut lfx, "OrGl");
    lfx.extend_from_slice(&4u32.to_be_bytes());
    push_bool(&mut lfx, "enab", true);
    push_rgb_obj(&mut lfx, "Clr ", 255.0, 255.0, 0.0);
    push_untf(&mut lfx, "Opct", b"#Prc", 60.0);
    push_untf(&mut lfx, "blur", b"#Pxl", 15.0);

    // FrFX (Stroke)
    push_key(&mut lfx, "FrFX");
    lfx.extend_from_slice(b"Objc");
    push_unicode(&mut lfx, "");
    push_key(&mut lfx, "FrFX");
    lfx.extend_from_slice(&5u32.to_be_bytes());
    push_bool(&mut lfx, "enab", true);
    push_rgb_obj(&mut lfx, "Clr ", 255.0, 0.0, 0.0);
    push_untf(&mut lfx, "Opct", b"#Prc", 100.0);
    push_untf(&mut lfx, "Sz  ", b"#Pxl", 4.0);
    push_enum(&mut lfx, "Styl", "FStl", "InsF");

    // SoFi (Color Overlay)
    push_key(&mut lfx, "SoFi");
    lfx.extend_from_slice(b"Objc");
    push_unicode(&mut lfx, "");
    push_key(&mut lfx, "SoFi");
    lfx.extend_from_slice(&3u32.to_be_bytes());
    push_bool(&mut lfx, "enab", true);
    push_rgb_obj(&mut lfx, "Clr ", 0.0, 128.0, 255.0);
    push_untf(&mut lfx, "Opct", b"#Prc", 50.0);

    // ebbl (unsupported -> conversion note)
    push_key(&mut lfx, "ebbl");
    lfx.extend_from_slice(b"Objc");
    push_unicode(&mut lfx, "");
    push_key(&mut lfx, "ebbl");
    lfx.extend_from_slice(&1u32.to_be_bytes());
    push_bool(&mut lfx, "enab", true);

    let (fx_opt, notes) = parse_lfx2_block(&lfx);
    let fx = fx_opt.expect("parsed lfx2");
    assert_eq!(fx.drop_shadow.as_ref().unwrap().distance, 9.0);
    assert_eq!(fx.drop_shadow.as_ref().unwrap().blur, 12.0);
    assert_eq!(fx.outer_glow.as_ref().unwrap().size, 15.0);
    assert_eq!(fx.stroke.as_ref().unwrap().position, "inside");
    assert!((fx.color_overlay.as_ref().unwrap().opacity - 0.5).abs() < 1e-6);
    assert!(notes.iter().any(|n| n.contains("Bevel & Emboss")));

    // 2. Build TySh with UTF-16BE text + EngineData font/size/color/alignment
    let mut tysh = Vec::new();
    tysh.extend_from_slice(&1u16.to_be_bytes()); // TySh version
    for v in [1.0f64, 0.0, 0.0, 1.0, 120.0, 240.0] {
        tysh.extend_from_slice(&v.to_be_bytes());
    }
    tysh.extend_from_slice(&50u16.to_be_bytes()); // text version
    tysh.extend_from_slice(&16u32.to_be_bytes()); // desc version
    push_unicode(&mut tysh, "");
    push_key(&mut tysh, "TxLr");
    tysh.extend_from_slice(&2u32.to_be_bytes());
    push_key(&mut tysh, "Txt ");
    tysh.extend_from_slice(b"TEXT");
    push_unicode(&mut tysh, "Привет\rМир");
    let engine_data = b"<< /FontSet [ << /Name (Helvetica-Bold) >> ] /StyleSheetData << /FontSize 36.0 /Tracking 15 /FillColor << /Values [ 1.0 1.0 0.5 0.0 ] >> >> /ParagraphSheet << /Properties << /Justification 2 >> >> >>";
    push_key(&mut tysh, "EngineData");
    tysh.extend_from_slice(b"tdta");
    tysh.extend_from_slice(&(engine_data.len() as u32).to_be_bytes());
    tysh.extend_from_slice(engine_data);

    let (text_opt, text_notes) = parse_tysh_block(&tysh);
    let txt = text_opt.expect("parsed TySh");
    assert_eq!(txt.text, "Привет\nМир");
    assert_eq!(txt.font_name, "Helvetica-Bold");
    assert_eq!(txt.font_size, 36.0);
    assert_eq!(txt.color, "#FF8000");
    assert_eq!(txt.alignment, "center");
    assert!(!txt.warped);
    assert!(text_notes.is_empty());

    // 3. Build vmsk with 1 closed subpath and 2 fixed-point 8.24 knots
    let mut vmsk = Vec::new();
    vmsk.extend_from_slice(&3u32.to_be_bytes()); // version 3
    vmsk.extend_from_slice(&0u32.to_be_bytes()); // flags
    let mut rec_sub = [0u8; 26];
    rec_sub[0..2].copy_from_slice(&0u16.to_be_bytes()); // closed subpath
    rec_sub[2..4].copy_from_slice(&2u16.to_be_bytes()); // 2 knots
    vmsk.extend_from_slice(&rec_sub);
    let push_knot = |out: &mut Vec<u8>, x_norm: f64, y_norm: f64| {
        let mut rec = [0u8; 26];
        rec[0..2].copy_from_slice(&2u16.to_be_bytes());
        let fx = (x_norm * 16_777_216.0).round() as i32;
        let fy = (y_norm * 16_777_216.0).round() as i32;
        for pair in [2usize, 10, 18] {
            rec[pair..pair + 4].copy_from_slice(&fy.to_be_bytes());
            rec[pair + 4..pair + 8].copy_from_slice(&fx.to_be_bytes());
        }
        out.extend_from_slice(&rec);
    };
    push_knot(&mut vmsk, 0.25, 0.5);
    push_knot(&mut vmsk, 0.75, 0.5);
    let vm = parse_vmsk_block(&vmsk, 400, 200).expect("parsed vmsk");
    assert_eq!(vm.subpaths.len(), 1);
    assert!(vm.subpaths[0].closed);
    assert!((vm.subpaths[0].knots[0].anchor_x - 100.0).abs() < 0.01);
    assert!((vm.subpaths[0].knots[0].anchor_y - 100.0).abs() < 0.01);
    assert!((vm.subpaths[0].knots[1].anchor_x - 300.0).abs() < 0.01);

    // 4. Build SoCo and GdFl fill layer blocks
    let mut soco = Vec::new();
    soco.extend_from_slice(&16u32.to_be_bytes());
    push_unicode(&mut soco, "");
    push_key(&mut soco, "null");
    soco.extend_from_slice(&1u32.to_be_bytes());
    push_rgb_obj(&mut soco, "Clr ", 0.0, 255.0, 128.0);
    match parse_soco_block(&soco).expect("parsed SoCo") {
        PsdFillLayer::SolidColor { hex, .. } => assert_eq!(hex, "#00FF80"),
        other => panic!("expected SolidColor, got {other:?}"),
    }

    let mut gdfl = Vec::new();
    gdfl.extend_from_slice(&16u32.to_be_bytes());
    push_unicode(&mut gdfl, "");
    push_key(&mut gdfl, "null");
    gdfl.extend_from_slice(&2u32.to_be_bytes());
    push_untf(&mut gdfl, "Angl", b"#Ang", 45.0);
    push_enum(&mut gdfl, "Type", "GrdT", "Rdl ");
    match parse_gdfl_block(&gdfl).expect("parsed GdFl") {
        PsdFillLayer::Gradient { angle, style } => {
            assert_eq!(angle, 45.0);
            assert_eq!(style, "radial");
        }
        other => panic!("expected Gradient, got {other:?}"),
    }
}

#[test]
fn test_live_ffmpeg_movie_probe_frame_extract_and_export() {
    use compositor_format::{
        export_movie_processed, extract_movie_frame, probe_movie, MovieCropRect, MovieExportOptions,
    };
    use std::process::Command;

    let has_ffmpeg = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let has_ffprobe = Command::new("ffprobe")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_ffmpeg || !has_ffprobe {
        eprintln!("[MoviePlaybackTests] ffmpeg/ffprobe not in PATH; skipping live runtime check.");
        return;
    }

    let tmp_dir = std::env::temp_dir().join("compositor_live_ffmpeg_test");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let sample_mp4 = tmp_dir.join("sample_red_blue.mp4");
    let exported_mp4 = tmp_dir.join("exported_trimmed.mp4");

    // Generate a deterministic 1.0s 320x240 10fps MP4: 0.0-0.5s solid red, 0.5-1.0s solid blue
    let gen = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=320x240:r=10:d=0.5",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=320x240:r=10:d=0.5",
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0[outv]",
            "-map",
            "[outv]",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&sample_mp4)
        .output()
        .expect("run ffmpeg generator");
    assert!(
        gen.status.success(),
        "ffmpeg sample generation failed: {}",
        String::from_utf8_lossy(&gen.stderr)
    );

    let probe = probe_movie(&sample_mp4).expect("live ffprobe movie");
    assert_eq!(probe.width, 320);
    assert_eq!(probe.height, 240);
    assert!(
        probe.duration_sec >= 0.85,
        "duration={}",
        probe.duration_sec
    );
    assert!(probe.fps >= 9.0, "fps={}", probe.fps);

    let f_red = extract_movie_frame(&sample_mp4, 0.1, None, None).expect("extract red frame");
    assert_eq!(f_red.width, 320);
    assert_eq!(f_red.height, 240);
    let mid = (120 * 320 + 160) * 4;
    assert!(
        f_red.rgba[mid] > 180 && f_red.rgba[mid + 2] < 60,
        "expected red frame at t=0.1s, got {:?}",
        &f_red.rgba[mid..mid + 4]
    );

    let f_blue = extract_movie_frame(&sample_mp4, 0.75, None, None).expect("extract blue frame");
    assert!(
        f_blue.rgba[mid + 2] > 180 && f_blue.rgba[mid] < 60,
        "expected blue frame at t=0.75s, got {:?}",
        &f_blue.rgba[mid..mid + 4]
    );

    // Export cropped + trimmed movie
    export_movie_processed(&MovieExportOptions {
        source_path: sample_mp4.to_string_lossy().to_string(),
        output_path: exported_mp4.to_string_lossy().to_string(),
        trim_start_sec: 0.1,
        trim_end_sec: Some(0.5),
        crop_rect: Some(MovieCropRect {
            x: 20,
            y: 20,
            width: 160,
            height: 120,
        }),
        resize_width: Some(160),
        resize_height: Some(120),
        muted: true,
    })
    .expect("live ffmpeg export_movie_processed");
    let exp_probe = probe_movie(&exported_mp4).expect("probe exported movie");
    assert_eq!(exp_probe.width, 160);
    assert_eq!(exp_probe.height, 120);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_reads_manifest_written_by_the_page() {
    // windows/tests/data-safety.test.js checks that the page writes exactly this file.
    let json = include_str!("fixtures/windows-manifest.json");
    // `comp_save` receives it through plain serde, which refuses a field given twice.
    let manifest: CompManifest = serde_json::from_str(json).expect("page manifest");
    assert_eq!(manifest.uuid, "11111111-2222-4333-8444-555555555555");
    assert_eq!(manifest.active_layer_uuid.as_deref(), Some("layer_a"));
    assert_eq!(manifest.layers[1].uuid, "layer_a");
    assert!(!manifest.layers[1].visible);
    assert_eq!(manifest.layers[1].parent_id.as_deref(), Some("group"));
}

#[test]
fn test_loads_files_carrying_both_names_of_a_field() {
    let dir = std::env::temp_dir().join(format!("comp-aliases-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        r#"{"format":"com.compositor.project","version":9,"width":4,"height":4,
            "documentID":"doc","uuid":"old","activeLayerID":"a","activeLayerUUID":"old",
            "layers":[{"id":"a","uuid":"old","name":"L","isVisible":false,"visible":true}]}"#,
    )
    .unwrap();
    let loaded = CompPackage::load(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    let manifest = loaded.expect("both names").manifest;
    assert_eq!(manifest.uuid, "doc");
    assert_eq!(manifest.layers[0].uuid, "a");
    assert!(!manifest.layers[0].visible);
    assert!(!manifest.has_unknown_metadata());
}

#[test]
fn test_masks_are_saved_as_plain_gray() {
    use compositor_format::raster::mask_to_gray_png;
    use compositor_format::{decode_image_bytes, encode_png};
    // Opaque gray, and the older Windows form with the coverage in alpha
    for rgba in [
        [0, 0, 0, 255, 128, 128, 128, 255],
        [255, 255, 255, 0, 255, 255, 255, 128],
    ] {
        let png = mask_to_gray_png(&encode_png(&rgba, 2, 1).unwrap()).unwrap();
        assert_eq!(
            (png[24], png[25]),
            (8, 0),
            "8 bits, grayscale without alpha"
        );
        let decoded = decode_image_bytes(&png, "png").unwrap();
        assert_eq!(decoded.rgba, [0, 0, 0, 255, 128, 128, 128, 255]);
        assert_eq!(mask_to_gray_png(&png).unwrap(), png, "left alone");
    }
}
