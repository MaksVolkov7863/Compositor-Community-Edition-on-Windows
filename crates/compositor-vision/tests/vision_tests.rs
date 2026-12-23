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
