use compositor_core::layer::BlendMode;
use compositor_core::Point;
use compositor_render::blend::blend_pixels;
use compositor_render::curves::{CurvePoint, CurvesSettings};
use compositor_render::filters::{
    apply_dither, apply_gaussian_blur, apply_levels, apply_sharpen, compute_histogram, invert,
    DitherMethod, DitherPalette,
};
use compositor_render::selection::{
    feather_mask, grow_mask, invert_mask, mask_bounds, rasterize_polygon,
};
use compositor_render::tile::{TileCoord, TileMap};

#[test]
fn test_blend_normal_and_multiply_over_opaque_and_transparent() {
    let mut dest = vec![100u8, 100, 100, 255];
    let src = vec![200u8, 200, 200, 255];
    blend_pixels(&mut dest, &src, 1.0, BlendMode::Normal);
    assert_eq!(dest, vec![200, 200, 200, 255]);

    let mut white = vec![255u8, 255, 255, 255];
    let gray = vec![128u8, 128, 128, 255];
    blend_pixels(&mut white, &gray, 1.0, BlendMode::Multiply);
    assert_eq!(white, vec![128, 128, 128, 255]);

    // Multiply over fully transparent background must keep source RGB, NOT turn black!
    let mut transparent = vec![0u8, 0, 0, 0];
    let red = vec![220u8, 40, 20, 255];
    blend_pixels(&mut transparent, &red, 1.0, BlendMode::Multiply);
    assert_eq!(transparent, red);
}

#[test]
fn test_tilemap_sparse_allocation_and_cow_clone() {
    let mut map = TileMap::new(1024, 1024);
    assert_eq!(map.active_tile_count(), 0);

    map.set_pixel(5, 7, [255, 10, 20, 255]);
    assert_eq!(map.active_tile_count(), 1);
    assert_eq!(map.get_pixel(5, 7), [255, 10, 20, 255]);
    assert!(map.get_tile(TileCoord::new(0, 0)).is_some());

    // COW snapshot preserves prior pixels independently
    let snapshot = map.clone();
    map.set_pixel(5, 7, [0, 0, 0, 255]);
    assert_eq!(snapshot.get_pixel(5, 7), [255, 10, 20, 255]);
    assert_eq!(map.get_pixel(5, 7), [0, 0, 0, 255]);
}

#[test]
fn test_curves_identity_and_lift() {
    let id = CurvesSettings::default();
    assert!(id.is_valid());
    assert!(id.is_identity());

    let mut lifted = CurvesSettings::default();
    lifted.channels[0] = vec![
        CurvePoint::new(0.0, 0.0),
        CurvePoint::new(128.0, 192.0),
        CurvePoint::new(255.0, 255.0),
    ];
    assert!(lifted.is_valid());
    assert!(!lifted.is_identity());

    let mut px = vec![128u8, 128, 128, 200];
    lifted.apply_to_rgba(&mut px);
    assert_eq!(px, vec![192, 192, 192, 200]);
}

#[test]
fn test_filters_and_selection_masks() {
    let mut px = vec![10u8, 20, 30, 255, 240, 240, 240, 255];
    let hist = compute_histogram(&px);
    assert_eq!(hist[240], 1);

    invert(&mut px);
    assert_eq!(&px[0..4], &[245, 235, 225, 255]);

    apply_levels(&mut px, 0.0, 1.0, 255.0, 0.0, 255.0);
    assert_eq!(&px[0..4], &[245, 235, 225, 255]);

    let mut img = vec![128u8; 8 * 8 * 4];
    apply_gaussian_blur(&mut img, 8, 8, 2.0, true);
    apply_sharpen(&mut img, 8, 8, 0.5);
    apply_dither(
        &mut img,
        8,
        8,
        DitherMethod::Bayer4,
        DitherPalette::Mono,
        64.0,
        1,
    );
    assert!(img
        .as_chunks::<4>()
        .0
        .iter()
        .all(|c| c[0] == 0 || c[0] == 255));

    // Polygon rasterization, bounds, grow, feather, invert
    let poly = vec![
        Point::new(2.0, 2.0),
        Point::new(6.0, 2.0),
        Point::new(6.0, 6.0),
        Point::new(2.0, 6.0),
    ];
    let mask = rasterize_polygon(&poly, 10, 10);
    let bounds = mask_bounds(&mask, 10, 10, 1).expect("non-empty bounds");
    assert_eq!(
        (bounds.x, bounds.y, bounds.width, bounds.height),
        (2, 2, 4, 4)
    );

    let grown = grow_mask(&mask, 10, 10, 1.0);
    let g_bounds = mask_bounds(&grown, 10, 10, 1).unwrap();
    assert_eq!(
        (g_bounds.x, g_bounds.y, g_bounds.width, g_bounds.height),
        (1, 1, 6, 6)
    );

    let feathered = feather_mask(&mask, 10, 10, 3.0);
    assert!(feathered.iter().any(|&v| v > 0 && v < 255));

    let inv = invert_mask(&mask);
    assert_eq!(inv[0], 255);
    assert_eq!(inv[3 * 10 + 3], 0);
}
