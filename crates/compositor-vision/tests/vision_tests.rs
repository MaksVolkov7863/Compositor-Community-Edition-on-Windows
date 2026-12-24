use compositor_vision::{remove_background, select_subject, VisionError, VisionSettings};

#[test]
fn test_select_subject_and_remove_background() {
    let w = 16u32;
    let h = 16u32;
    // White background with a bright red square in the center
    let mut rgba = vec![255u8; (w * h * 4) as usize];
    for y in 5..11 {
        for x in 5..11 {
            let i = ((y * w + x) * 4) as usize;
            rgba[i] = 220;
            rgba[i + 1] = 20;
            rgba[i + 2] = 20;
            rgba[i + 3] = 255;
        }
    }

    let settings = VisionSettings::default();
    let mask = select_subject(&rgba, w, h, &settings).expect("detect subject");
    // Corner should be background (0), center should be foreground (255)
    assert_eq!(mask[0], 0);
    assert_eq!(mask[(8 * w + 8) as usize], 255);

    remove_background(&mut rgba, w, h, &settings).expect("remove bg");
    assert_eq!(rgba[3], 0, "background corner alpha should become 0");
    assert_eq!(
        rgba[((8 * w + 8) * 4 + 3) as usize],
        255,
        "subject center stays opaque"
    );
}

#[test]
fn test_uniform_image_returns_no_subject() {
    let rgba = [128u8, 128, 128, 255].repeat(64);
    let err = select_subject(&rgba, 8, 8, &VisionSettings::default()).unwrap_err();
    assert!(matches!(err, VisionError::NoSubject));
}

#[test]
fn test_vision_model_catalog_and_resolution() {
    use compositor_vision::{
        delete_vision_model, list_vision_models, resolve_installed_model, VISION_MODEL_CATALOG,
    };

    assert!(VISION_MODEL_CATALOG.len() >= 3);
    let tmp = std::env::temp_dir().join("compositor_vision_models_test");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let empty = list_vision_models(Some(&tmp));
    assert!(empty.iter().all(|m| !m.installed));
    assert!(resolve_installed_model(None, Some(&tmp)).is_none());

    // Simulate installed u2netp.onnx (>1024 bytes)
    std::fs::write(tmp.join("u2netp.onnx"), vec![0u8; 2048]).unwrap();
    let after = list_vision_models(Some(&tmp));
    let u2 = after.iter().find(|m| m.id == "u2netp").unwrap();
    assert!(u2.installed);
    assert_eq!(u2.size_bytes, 2048);

    let (spec, path) = resolve_installed_model(None, Some(&tmp)).expect("resolve u2netp");
    assert_eq!(spec.id, "u2netp");
    assert!(path.ends_with("u2netp.onnx"));

    // Explicit saliency bypasses ONNX model
    assert!(resolve_installed_model(Some("saliency"), Some(&tmp)).is_none());

    delete_vision_model("u2netp", Some(&tmp)).expect("delete model");
    assert!(resolve_installed_model(None, Some(&tmp)).is_none());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_guided_matte_object_select_and_depth_estimation() {
    use compositor_vision::{
        estimate_depth_map, refine_guided_matte, select_object_at, ObjectSelectOptions,
    };

    let (w, h) = (32u32, 32u32);
    // Dark background with a crisp bright red square in [10..22, 10..22]
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let o = ((y * w + x) * 4) as usize;
            let fg = (10..22).contains(&x) && (10..22).contains(&y);
            rgba[o] = if fg { 235 } else { 20 };
            rgba[o + 1] = if fg { 40 } else { 25 };
            rgba[o + 2] = if fg { 40 } else { 30 };
            rgba[o + 3] = 255;
        }
    }

    // 1. Guided matte aligns rough oversized mask onto RGB edge
    let mut rough_mask = vec![0u8; (w * h) as usize];
    for y in 8..24 {
        for x in 8..24 {
            rough_mask[(y * w + x) as usize] = 255;
        }
    }
    let refined = refine_guided_matte(&rgba, &rough_mask, w, h, 3, 0.001).expect("guided matte");
    assert!(refined[(16 * w + 16) as usize] > 220);
    assert!(refined[(2 * w + 2) as usize] < 10);
    // Overshoot outside bright square should be pulled down by RGB guide
    assert!(refined[(9 * w + 9) as usize] < refined[(16 * w + 16) as usize]);

    // 2. Click-to-select object isolates foreground square without bleeding into background
    let (obj_mask, provider) =
        select_object_at(&rgba, w, h, 16, 16, &ObjectSelectOptions::default(), None)
            .expect("object select");
    assert!(!provider.is_empty());
    assert!(obj_mask[(16 * w + 16) as usize] > 200);
    assert!(obj_mask[0] < 15);

    // 3. Depth estimation returns normalized map with foreground nearer than top corners
    let (depth, depth_provider) = estimate_depth_map(&rgba, w, h, None).expect("depth map");
    assert_eq!(depth.len(), (w * h) as usize);
    assert!(!depth_provider.is_empty());
    assert!(
        depth[(16 * w + 16) as usize] > depth[0],
        "foreground object should be estimated nearer than background corner"
    );
}

#[test]
fn test_directml_live_inference_or_clean_saliency_fallback() {
    use compositor_vision::{select_subject_auto, VisionSettings};

    let (w, h) = (32u32, 32u32);
    let mut rgba = vec![240u8; (w * h * 4) as usize];
    for y in 8..24 {
        for x in 8..24 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 20;
            rgba[o + 1] = 80;
            rgba[o + 2] = 200;
            rgba[o + 3] = 255;
        }
    }

    // Even when DirectML DLLs or ONNX models are absent, select_subject_auto falls back cleanly to CPU saliency.
    let mask = select_subject_auto(&rgba, w, h, &VisionSettings::default(), None)
        .expect("select_subject_auto should succeed via DirectML or CPU saliency fallback");
    assert_eq!(mask.len(), (w * h) as usize);
    assert!(mask[(16 * w + 16) as usize] > 180);
    assert!(mask[0] < 30);
}
