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

#[test]
fn test_camera_raw_exposure_and_gradient_map() {
    use compositor_render::{
        apply_add_noise, apply_camera_raw, apply_exposure, apply_film_grain, apply_gradient_map,
        apply_motion_blur, CameraRawSettings,
    };

    let mut px = vec![100u8, 100, 100, 255];
    let raw = CameraRawSettings {
        exposure: 1.0,
        temperature: 20.0,
        ..Default::default()
    };
    apply_camera_raw(&mut px, &raw);
    assert!(px[0] > px[2], "warm temperature should boost red over blue");
    assert!(px[1] >= 195, "+1 stop exposure should roughly double green");

    let mut exp_px = vec![100u8, 100, 100, 255];
    apply_exposure(&mut exp_px, 1.0, 0.0, 1.0);
    assert_eq!(exp_px, vec![200, 200, 200, 255]);

    let mut lut = [[0u8; 3]; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = [255 - i as u8, i as u8, 128];
    }
    let mut gm = vec![255u8, 255, 255, 255];
    apply_gradient_map(&mut gm, &lut);
    assert_eq!(gm, vec![0, 255, 128, 255]);

    let mut img = vec![128u8; 8 * 8 * 4];
    apply_motion_blur(&mut img, 8, 8, 0.0, 4.0);
    apply_add_noise(&mut img, 15.0, 42);
    apply_film_grain(&mut img, 8, 8, 25.0, 1.5, 50.0);
    assert_eq!(img.len(), 8 * 8 * 4);
}

#[test]
fn test_distort_warp_and_layer_effects() {
    use compositor_render::{
        apply_color_overlay, apply_inner_glow, apply_outer_glow, ColorOverlayEffect, DistortWarp,
        GlowEffect, Homography,
    };

    let quad = DistortWarp::corners(0.0, 0.0, 10.0, 10.0, 0.0, false, false);
    assert!(DistortWarp::is_usable(quad));
    assert!(DistortWarp::is_convex(quad));

    let h = Homography::from_unit_square(quad);
    let mid = h.map_point(Point::new(0.5, 0.5));
    assert!((mid.x - 5.0).abs() < 1e-6);
    assert!((mid.y - 5.0).abs() < 1e-6);

    let src = [200u8, 100, 50, 255].repeat(16);
    let warped = DistortWarp::warp_rgba_perspective(&src, 4, 4, quad, 10, 10).expect("warp ok");
    assert_eq!(warped.len(), 10 * 10 * 4);
    assert_eq!(
        &warped[(5 * 10 + 5) * 4..(5 * 10 + 5) * 4 + 4],
        &[200, 100, 50, 255]
    );

    // Color Overlay
    let mut px = vec![0u8, 0, 0, 255];
    let overlay = ColorOverlayEffect {
        red: 1.0,
        green: 0.0,
        blue: 0.0,
        opacity: 1.0,
        enabled: true,
    };
    assert!(overlay.is_valid());
    apply_color_overlay(&mut px, &overlay);
    assert_eq!(px, vec![255, 0, 0, 255]);

    // Outer Glow & Inner Glow on a 5x5 canvas with center opaque pixel
    let mut glow_canvas = vec![0u8; 5 * 5 * 4];
    let center = (2 * 5 + 2) * 4;
    glow_canvas[center..center + 4].copy_from_slice(&[255, 255, 255, 255]);
    let glow = GlowEffect {
        size: 2.0,
        red: 0.0,
        green: 1.0,
        blue: 0.0,
        opacity: 0.8,
        enabled: true,
    };
    assert!(glow.is_valid_outer());
    assert!(glow.is_valid_inner());
    apply_outer_glow(&mut glow_canvas, 5, 5, &glow);
    // Neighbor pixel should now have non-zero green glow alpha
    let neighbor = (2 * 5 + 1) * 4;
    assert!(glow_canvas[neighbor + 3] > 0);
    assert_eq!(glow_canvas[neighbor + 1], 255);

    apply_inner_glow(&mut glow_canvas, 5, 5, &glow);
    assert_eq!(glow_canvas[center + 3], 255);
}

#[test]
fn test_stroke_shadows_and_tools() {
    use compositor_render::{
        apply_blur_brush, apply_content_aware_fill, apply_drop_shadow, apply_inner_shadow,
        apply_spot_healing, apply_stroke, blend_with_selection_mask, calculate_trim_rect,
        magic_wand_select, resize_rgba_bilinear, ShadowEffect, StrokeEffect,
    };

    // Stroke (outside) around a center pixel
    let mut canvas = vec![0u8; 5 * 5 * 4];
    let c = (2 * 5 + 2) * 4;
    canvas[c..c + 4].copy_from_slice(&[255, 255, 255, 255]);
    apply_stroke(
        &mut canvas,
        5,
        5,
        &StrokeEffect {
            size: 1.0,
            red: 1.0,
            green: 0.0,
            blue: 0.0,
            opacity: 1.0,
            inside: false,
            enabled: true,
        },
    );
    let left = (2 * 5 + 1) * 4;
    assert_eq!(&canvas[left..left + 4], &[255, 0, 0, 255]);

    // Drop Shadow & Inner Shadow
    let shadow = ShadowEffect {
        angle: 0.0,
        distance: 1.0,
        blur: 1.0,
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        opacity: 0.5,
        enabled: true,
    };
    apply_drop_shadow(&mut canvas, 5, 5, &shadow);
    apply_inner_shadow(&mut canvas, 5, 5, &shadow);
    assert_eq!(canvas[c + 3], 255);

    // Selection-mask blending
    let orig = [10u8, 10, 10, 255, 10, 10, 10, 255];
    let mut filt = [210u8, 210, 210, 255, 210, 210, 210, 255];
    blend_with_selection_mask(&orig, &mut filt, &[0, 255]);
    assert_eq!(&filt[0..4], &[10, 10, 10, 255]);
    assert_eq!(&filt[4..8], &[210, 210, 210, 255]);

    // Magic Wand
    let mut wand_img = vec![0u8; 4 * 4 * 4];
    for y in 0..4 {
        for x in 0..4 {
            let i = (y * 4 + x) * 4;
            let v = if x < 2 { 50 } else { 200 };
            wand_img[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let wand_mask = magic_wand_select(&wand_img, 4, 4, 0, 0, 10, true);
    assert_eq!(wand_mask[0], 255);
    assert_eq!(wand_mask[3], 0);

    // Trim Rect
    let mut trim_img = vec![0u8; 6 * 6 * 4];
    let ti = (2 * 6 + 3) * 4;
    trim_img[ti..ti + 4].copy_from_slice(&[255, 0, 0, 255]);
    let trim = calculate_trim_rect(&trim_img, 6, 6, 0).expect("trim rect");
    assert_eq!((trim.x, trim.y, trim.width, trim.height), (3, 2, 1, 1));

    // Blur Brush, Spot Healing, Content-Aware Fill, Resize Bilinear
    let mut work = [120u8, 140, 160, 255].repeat(64);
    apply_blur_brush(&mut work, 8, 8, 4.0, 4.0, 3.0, 0.8);
    apply_spot_healing(&mut work, 8, 8, 4.0, 4.0, 2.0);
    let fill_mask = vec![0u8; 64];
    apply_content_aware_fill(&mut work, 8, 8, &fill_mask, 8);
    let resized = resize_rgba_bilinear(&work, 8, 8, 4, 4);
    assert_eq!(resized.len(), 4 * 4 * 4);
}

#[test]
fn test_compositor_v2_filters_and_fill_opacity() {
    use compositor_render::{
        apply_fill_opacity, apply_pixelate, apply_progressive_blur, apply_reduce_noise,
        apply_retro_print, apply_rgb_split, apply_tonal_contrast,
    };

    // 1. Pixelate: 4x4 image with 2x2 quadrants
    let mut pix = vec![0u8; 4 * 4 * 4];
    for y in 0..4usize {
        for x in 0..4usize {
            let i = (y * 4 + x) * 4;
            let v = if (x + y).is_multiple_of(2) { 200 } else { 100 };
            pix[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    apply_pixelate(&mut pix, 4, 4, 2.0);
    // Each 2x2 block averages two 200s and two 100s -> 150
    assert_eq!(&pix[0..4], &[150, 150, 150, 255]);
    assert_eq!(&pix[4..8], &[150, 150, 150, 255]);

    // 2. RGB Split: vertical white stripe on black background separates R and B channels
    let mut rgb = vec![0u8; 16 * 8 * 4];
    for y in 0..8 {
        for x in 0..16 {
            let i = (y * 16 + x) * 4;
            let v = if x == 8 { 255 } else { 0 };
            rgb[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    apply_rgb_split(&mut rgb, 16, 8, 2.0, 0.0, false, 0.5, 0.5, 1.0);
    // At x=6, sampling R from x+2=8 should yield 255 while B is 0
    let left_idx = (4 * 16 + 6) * 4;
    let right_idx = (4 * 16 + 10) * 4;
    assert_eq!(rgb[left_idx], 255);
    assert_eq!(rgb[left_idx + 2], 0);
    assert_eq!(rgb[right_idx], 0);
    assert_eq!(rgb[right_idx + 2], 255);

    // 3. Progressive Blur: sharp on left (r=0), blurred on right (r=4)
    let mut pblur = vec![0u8; 16 * 8 * 4];
    for y in 0..8 {
        for x in 0..16 {
            let i = (y * 16 + x) * 4;
            let v = if y == 4 { 255 } else { 0 };
            pblur[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    apply_progressive_blur(
        &mut pblur, 16, 8, 0.0, 4.0, 0.0, 0.5, 1.0, 0.5, false, false,
    );
    // Left side stays sharper (higher peak on y=4) than right side
    assert!(pblur[(4 * 16 + 1) * 4] > pblur[(4 * 16 + 14) * 4]);

    // 4. Tonal Contrast: increases local contrast around a bright pixel
    let mut tc = [100u8, 100, 100, 255].repeat(8 * 8);
    let center = (4 * 8 + 4) * 4;
    tc[center..center + 3].copy_from_slice(&[180, 180, 180]);
    apply_tonal_contrast(&mut tc, 8, 8, 1.0, 2.0, 1.0, 1.0, 1.0);
    assert!(tc[center] > 180);

    // 5. Reduce Noise: damps single-pixel salt noise
    let mut noisy = [120u8, 120, 120, 255].repeat(8 * 8);
    noisy[center..center + 3].copy_from_slice(&[200, 200, 200]);
    apply_reduce_noise(&mut noisy, 8, 8, 0.9, 0.1, 0.5);
    assert!(noisy[center] < 200);

    // 6. Retro Print: produces valid halftone output without panicking
    let mut retro = [200u8, 120, 60, 255].repeat(16 * 16);
    apply_retro_print(&mut retro, 16, 16, 4.0, 0.2, 0.1, 0.2);
    assert_eq!(retro.len(), 16 * 16 * 4);
    assert!(retro.iter().any(|&v| v != 200));

    // 7. Fill Opacity: halves alpha while preserving RGB
    let mut fill = vec![200, 100, 50, 200, 10, 20, 30, 0];
    apply_fill_opacity(&mut fill, 0.5);
    assert_eq!(fill, vec![200, 100, 50, 100, 10, 20, 30, 0]);
}

#[test]
fn test_stage2_lens_volumetric_brushes_and_warp() {
    use compositor_render::{
        apply_lens_effects, apply_liquify_dab, apply_mesh_warp, apply_pen_stroke,
        apply_pencil_stroke, apply_smudge_stroke, apply_volumetric_light, BokehShape,
        LensEffectsSettings, LiquifyMode, MeshWarpGrid, StrokePoint, VolumetricLightSettings,
    };

    // 1. Lens Effects (Anamorphic Flare + Starburst + Mist + Prism + Bokeh)
    let mut scene = vec![0u8; 24 * 24 * 4];
    for y in 0..24 {
        for x in 0..24 {
            let i = (y * 24 + x) * 4;
            let bright = (10..=13).contains(&x) && (10..=13).contains(&y);
            let v = if bright { 255 } else { 20 };
            scene[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let lens_cfg = LensEffectsSettings {
        anamorphic_flare: 1.0,
        flare_length: 10.0,
        starburst: 0.8,
        starburst_points: 6,
        starburst_length: 8.0,
        mist: 0.5,
        mist_radius: 3.0,
        prism: 0.5,
        prism_fringe: 0.8,
        bokeh_radius: 2.0,
        bokeh_shape: BokehShape::Hexagon,
        ..Default::default()
    };
    let mut lens_out = scene.clone();
    apply_lens_effects(&mut lens_out, 24, 24, &lens_cfg);
    // Horizontal flare should brighten pixel to the left of the highlight
    assert!(lens_out[(12 * 24 + 8) * 4 + 2] > 20);

    // 2. Volumetric Light
    let mut vol_out = scene.clone();
    let vol_cfg = VolumetricLightSettings {
        light_x: 0.5,
        light_y: 0.5,
        exposure: 1.0,
        samples: 16,
        ..Default::default()
    };
    apply_volumetric_light(&mut vol_out, 24, 24, &vol_cfg);
    assert!(vol_out[(15 * 24 + 15) * 4] > 20);

    // 3. Pen & Pencil strokes
    let mut canvas = vec![0u8; 32 * 32 * 4];
    let stroke = vec![
        StrokePoint {
            x: 4.0,
            y: 16.0,
            pressure: 0.4,
        },
        StrokePoint {
            x: 16.0,
            y: 16.0,
            pressure: 1.0,
        },
        StrokePoint {
            x: 28.0,
            y: 16.0,
            pressure: 0.4,
        },
    ];
    apply_pen_stroke(
        &mut canvas,
        32,
        32,
        &stroke,
        [255, 0, 0, 255],
        3.0,
        0.2,
        0.2,
        0.8,
    );
    assert!(canvas[(16 * 32 + 16) * 4] > 200);
    assert_eq!(canvas[(16 * 32 + 16) * 4 + 3], 255);

    apply_pencil_stroke(
        &mut canvas,
        32,
        32,
        &stroke,
        [0, 255, 0, 255],
        2.5,
        0.6,
        0.8,
    );
    assert!(canvas[(16 * 32 + 16) * 4 + 1] > 0);

    // 4. Smudge stroke carries red into transparent/black region
    let mut smudge = vec![0u8; 24 * 24 * 4];
    for y in 0..24 {
        for x in 0..12 {
            let i = (y * 24 + x) * 4;
            smudge[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
    }
    let smudge_pts = vec![
        StrokePoint {
            x: 8.0,
            y: 12.0,
            pressure: 1.0,
        },
        StrokePoint {
            x: 16.0,
            y: 12.0,
            pressure: 1.0,
        },
    ];
    apply_smudge_stroke(&mut smudge, 24, 24, &smudge_pts, 4.0, 0.8);
    assert!(smudge[(12 * 24 + 14) * 4] > 20);

    // 5. Liquify Push
    let mut liq = smudge.clone();
    apply_liquify_dab(
        &mut liq,
        24,
        24,
        12.0,
        12.0,
        4.0,
        0.0,
        6.0,
        0.9,
        LiquifyMode::Push,
    );
    assert!(liq[(12 * 24 + 13) * 4] > 0);

    // 6. Mesh Warp identity preserves pixels; shifted pin displaces pixels
    let mut mesh_id = scene.clone();
    let mut grid = MeshWarpGrid::identity(3, 3);
    apply_mesh_warp(&mut mesh_id, 24, 24, &grid);
    assert_eq!(mesh_id[(12 * 24 + 12) * 4], 255);

    // Shift center pin right by +0.15
    grid.points[4][0] += 0.15;
    let mut mesh_warped = scene;
    apply_mesh_warp(&mut mesh_warped, 24, 24, &grid);
    assert_ne!(mesh_warped, mesh_id);
}

#[test]
fn auto_levels_contrast_perspective_crop_and_depth_fog() {
    use compositor_render::{
        apply_auto_contrast, apply_auto_levels, apply_volumetric_light,
        apply_volumetric_light_with_depth, DistortWarp, VolumetricLightSettings,
    };
    // 1. Auto Levels & Auto Contrast stretch narrow tonal range to [0, 255]
    let mut low_contrast = vec![
        60, 80, 100, 255, // dark
        120, 140, 160, 255, // mid
        180, 200, 220, 255, // light
        0, 0, 0, 0, // transparent (ignored)
    ];
    let mut auto_c = low_contrast.clone();
    let res = apply_auto_levels(&mut low_contrast, 0.0);
    assert_eq!(res.r_black, 60.0);
    assert_eq!(res.r_white, 180.0);
    assert_eq!(low_contrast[0], 0);
    assert_eq!(low_contrast[8], 255);
    assert_eq!(low_contrast[15], 0);

    apply_auto_contrast(&mut auto_c, 0.0);
    assert!(auto_c[8] > 215 && auto_c[9] == 255);
    assert!(auto_c[0] == 0 && auto_c[1] < 20);

    // 2. Perspective Crop rectifies a colored sub-quad cleanly
    let (sw, sh) = (32u32, 32u32);
    let mut src = vec![0u8; (sw * sh * 4) as usize];
    for y in 0..sh {
        for x in 0..sw {
            let o = ((y * sw + x) * 4) as usize;
            let inside = (8..24).contains(&x) && (8..24).contains(&y);
            src[o] = if inside { 220 } else { 20 };
            src[o + 1] = if inside { 100 } else { 20 };
            src[o + 2] = if inside { 50 } else { 20 };
            src[o + 3] = 255;
        }
    }
    let quad = [
        Point::new(8.0, 8.0),
        Point::new(24.0, 8.0),
        Point::new(24.0, 24.0),
        Point::new(8.0, 24.0),
    ];
    let (ow, oh) = DistortWarp::perspective_crop_output_size(quad);
    assert_eq!((ow, oh), (16, 16));
    let cropped = DistortWarp::perspective_crop_rgba(&src, sw, sh, quad, ow, oh);
    let mid = ((8 * ow + 8) * 4) as usize;
    assert_eq!(cropped[mid], 220);
    assert_eq!(cropped[mid + 1], 100);

    // 3. Volumetric Light with depth map attenuates foreground rays
    let mut base = vec![20u8; 32 * 32 * 4];
    for y in 0..32 {
        for x in 0..32 {
            let o = (y * 32 + x) * 4;
            base[o + 3] = 255;
            if x < 6 && y < 6 {
                base[o] = 255;
                base[o + 1] = 255;
                base[o + 2] = 255;
            }
        }
    }
    let mut no_depth = base.clone();
    let mut with_depth = base;
    let settings = VolumetricLightSettings {
        light_x: 0.1,
        light_y: 0.1,
        exposure: 1.5,
        threshold: 0.5,
        depth_fog: 1.0,
        ..Default::default()
    };
    let near_depth = vec![255u8; 32 * 32];
    apply_volumetric_light(&mut no_depth, 32, 32, &settings);
    apply_volumetric_light_with_depth(&mut with_depth, 32, 32, &settings, Some(&near_depth));
    let sample_idx = (16 * 32 + 16) * 4;
    assert!(
        with_depth[sample_idx] <= no_depth[sample_idx],
        "foreground depth should attenuate volumetric shafts"
    );
}

#[test]
fn camera_raw_full_tabs_hsl_grading_calibration_optics_geometry_and_lut() {
    use compositor_render::{
        apply_camera_raw, apply_camera_raw_full, apply_camera_raw_lut, build_camera_raw_lut,
        CameraRawSettings, CAMERA_RAW_LUT_DIM,
    };

    // 1. 8-band HSL Color Mixer shifts pure red without shifting pure blue
    let mut px = vec![
        220, 30, 30, 255, // red
        30, 40, 220, 255, // blue
    ];
    let mut s = CameraRawSettings::default();
    s.hsl_saturation[0] = -100.0; // desaturate Red band only
    apply_camera_raw(&mut px, &s);
    assert!(
        (px[0] as i32 - px[1] as i32).abs() < 40,
        "red pixel should be desaturated: {:?}",
        &px[0..4]
    );
    assert!(
        px[6] > 200 && px[4] < 60,
        "blue pixel should stay saturated"
    );

    // 2. 33^3 3D LUT matches direct evaluation closely across diverse colors
    let mut rich = CameraRawSettings {
        exposure: 0.4,
        contrast: 15.0,
        temperature: 20.0,
        vibrance: 25.0,
        grade_shadows_hue: 210.0,
        grade_shadows_sat: 35.0,
        red_primary_hue: 15.0,
        ..Default::default()
    };
    rich.hsl_luminance[3] = 20.0;
    let lut = build_camera_raw_lut(&rich);
    assert_eq!(lut.len(), CAMERA_RAW_LUT_DIM.pow(3));

    let mut direct = vec![40, 120, 200, 255, 210, 80, 45, 255, 128, 128, 128, 255];
    let mut via_lut = direct.clone();
    apply_camera_raw(&mut direct, &rich);
    apply_camera_raw_lut(&mut via_lut, &lut);
    let max_diff = direct
        .iter()
        .zip(via_lut.iter())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap();
    assert!(
        max_diff <= 4,
        "33^3 Camera Raw LUT should match direct evaluation within 4 LSB (got {max_diff})"
    );

    // 3. Full pipeline with Geometry + Optics + Vignette + Sharpen runs cleanly on 32x32 frame
    let mut frame = vec![140u8; 32 * 32 * 4];
    for p in frame.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    let full_s = CameraRawSettings {
        upright_vertical: 25.0,
        lens_distortion: 20.0,
        chromatic_aberration_rb: 15.0,
        vignette_amount: 40.0,
        sharpening_amount: 30.0,
        luminance_nr: 20.0,
        ..Default::default()
    };
    let before = frame.clone();
    apply_camera_raw_full(&mut frame, 32, 32, &full_s);
    assert_ne!(frame, before);
}
