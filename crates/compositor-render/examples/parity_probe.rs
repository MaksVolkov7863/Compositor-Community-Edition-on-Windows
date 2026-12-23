//! Cross-language parity probe binary for `scripts/rust-parity-check.js`.
//! Reads a JSON batch of test cases from stdin, executes the native Rust crates
//! (`compositor-core` + `compositor-render`), and writes JSON results to stdout.

use compositor_core::{DocumentUnits, Point, UnitConverter};
use compositor_render::{
    apply_bloom_glow, apply_camera_raw, apply_dither, apply_exposure, apply_film_grain,
    apply_gradient_map, apply_levels, apply_motion_blur, apply_scanlines, apply_sharpen,
    apply_vignette, feather_mask, grow_mask, invert_mask, mask_bounds, rasterize_polygon,
    CameraRawSettings, CurvesSettings, DistortWarp, DitherMethod, DitherPalette, Homography,
};
use serde_json::{json, Value};
use std::io::Read;

fn main() {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .expect("read stdin");
    let req: Value = serde_json::from_str(&input).expect("valid JSON input");

    // 1. Curves
    let curves_settings: CurvesSettings =
        serde_json::from_value(req["curves"]["settings"].clone()).expect("curves settings");
    let mut curves_px: Vec<u8> =
        serde_json::from_value(req["curves"]["pixels"].clone()).expect("curves pixels");
    curves_settings.apply_to_rgba(&mut curves_px);

    // 2. Selection masks
    let poly_pts: Vec<Point> =
        serde_json::from_value(req["selection"]["points"].clone()).expect("poly points");
    let sw = req["selection"]["width"].as_u64().unwrap() as u32;
    let sh = req["selection"]["height"].as_u64().unwrap() as u32;
    let poly_mask = rasterize_polygon(&poly_pts, sw, sh);
    let poly_bounds = mask_bounds(&poly_mask, sw, sh, 1);
    let grown_mask = grow_mask(&poly_mask, sw, sh, 1.0);
    let shrunk_mask = grow_mask(&poly_mask, sw, sh, -1.0);
    let feathered_mask = feather_mask(&poly_mask, sw, sh, 3.0);
    let inverted_mask = invert_mask(&poly_mask);

    // 3. Units
    let conv = UnitConverter::new(300.0);
    let units_out = json!({
        "in_px": conv.parse_to_pixels("2.5", DocumentUnits::Inches),
        "mm_px": conv.parse_to_pixels("25.4", DocumentUnits::Millimeters),
        "cm_px": conv.parse_to_pixels("2.54", DocumentUnits::Centimeters),
        "bad_px": conv.parse_to_pixels("10.5", DocumentUnits::Pixels),
        "fmt_in": conv.format_pixels(450.0, DocumentUnits::Inches),
        "fmt_mm": conv.format_pixels(300.0, DocumentUnits::Millimeters),
    });

    // 4. DistortWarp
    let quad_arr: [Point; 4] =
        serde_json::from_value(req["warp"]["corners"].clone()).expect("warp corners");
    let hom = Homography::from_unit_square(quad_arr);
    let mapped = hom.map_point(Point::new(0.25, 0.75));
    let rect_corners = DistortWarp::corners(10.0, 20.0, 100.0, 50.0, 90.0, false, false);
    let warp_out = json!({
        "isUsable": DistortWarp::is_usable(quad_arr),
        "isConvex": DistortWarp::is_convex(quad_arr),
        "mapped": mapped,
        "corners": rect_corners,
    });

    // 5. Levels
    let mut levels_px: Vec<u8> =
        serde_json::from_value(req["pixels"].clone()).expect("base pixels");
    apply_levels(&mut levels_px, 16.0, 1.2, 235.0, 5.0, 250.0);

    // 6. Exposure & Gradient Map
    let mut exp_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_exposure(&mut exp_px, 0.5, 10.0, 1.1);

    let gm_lut_vec: Vec<[u8; 3]> =
        serde_json::from_value(req["gradientLut"].clone()).expect("gradient lut");
    let gm_lut: [[u8; 3]; 256] = gm_lut_vec.try_into().expect("256 lut entries");
    let mut gm_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_gradient_map(&mut gm_px, &gm_lut);

    // 7. Camera Raw
    let raw_settings: CameraRawSettings =
        serde_json::from_value(req["cameraRaw"].clone()).expect("cameraRaw settings");
    let mut raw_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_camera_raw(&mut raw_px, &raw_settings);

    // 8. Film Grain & Motion Blur
    let w = req["width"].as_u64().unwrap() as u32;
    let h = req["height"].as_u64().unwrap() as u32;
    let mut grain_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_film_grain(&mut grain_px, w, h, 30.0, 1.5, 50.0);

    let mut motion_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_motion_blur(&mut motion_px, w, h, 0.0, 4.0);

    // 9. Finishing Filters
    let mut dither_bayer: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_dither(
        &mut dither_bayer,
        w,
        h,
        DitherMethod::Bayer4,
        DitherPalette::Mono,
        64.0,
        1,
    );

    let mut dither_atk: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_dither(
        &mut dither_atk,
        w,
        h,
        DitherMethod::Atkinson,
        DitherPalette::Mono,
        64.0,
        1,
    );

    let mut sharpen_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_sharpen(&mut sharpen_px, w, h, 0.5);

    let mut vignette_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_vignette(&mut vignette_px, w, h, 0.5, 0.8, 1.0);

    let mut bloom_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_bloom_glow(&mut bloom_px, 180.0, 0.6);

    let mut scanlines_px: Vec<u8> = serde_json::from_value(req["pixels"].clone()).unwrap();
    apply_scanlines(&mut scanlines_px, w, h, 4, 1, 0.5, true, 0.0, 0.0);

    let out = json!({
        "curves": curves_px,
        "selection": {
            "mask": poly_mask,
            "bounds": poly_bounds,
            "grown": grown_mask,
            "shrunk": shrunk_mask,
            "feathered": feathered_mask,
            "inverted": inverted_mask,
        },
        "units": units_out,
        "warp": warp_out,
        "levels": levels_px,
        "exposure": exp_px,
        "gradientMap": gm_px,
        "cameraRaw": raw_px,
        "filmGrain": grain_px,
        "motionBlur": motion_px,
        "ditherBayer4": dither_bayer,
        "ditherAtkinson": dither_atk,
        "sharpen": sharpen_px,
        "vignette": vignette_px,
        "bloom": bloom_px,
        "scanlines": scanlines_px,
    });

    println!("{}", serde_json::to_string(&out).unwrap());
}
