use compositor_vision::{select_subject_report, VisionError, VisionProvider, VisionSettings};

#[test]
fn validates_input_and_reports_the_builtin_backend() {
    let settings = VisionSettings::default();
    assert!(matches!(
        select_subject_report(&[0; 4], 4, 4, &settings, None),
        Err(VisionError::InvalidInput)
    ));
    let mut pixels = vec![255; 32 * 32 * 4];
    for y in 8..24 {
        for x in 8..24 {
            let i = (32 * y + x) * 4;
            pixels[i..i + 3].fill(0);
        }
    }
    let (mask, provider) =
        select_subject_report(&pixels, 32, 32, &settings, Some("saliency")).unwrap();
    assert_eq!(provider, VisionProvider::Saliency);
    assert_eq!(mask.len(), 32 * 32);
    assert!(mask[16 * 32 + 16] > mask[0]);
}
