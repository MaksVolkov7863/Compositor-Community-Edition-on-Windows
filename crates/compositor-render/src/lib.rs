//! High-performance rendering pipeline, Rayon blending, COW tiles, curves, filters,
//! Camera Raw, perspective warp, layer effects, tools, and selection masks.

pub mod blend;
pub mod brushes_warp;
pub mod camera_raw;
pub mod curves;
pub mod effects;
pub mod filters;
pub mod filters_v2;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod lens;
pub mod paint;
pub mod raster;
pub mod selection;
pub mod tile;
pub mod tools;
pub mod warp;

pub use blend::{blend_pixels, blend_pixels_simd};
pub use brushes_warp::{
    apply_liquify_dab, apply_mesh_warp, apply_pen_stroke, apply_pencil_stroke, apply_smudge_stroke,
    LiquifyMode, MeshWarpGrid, StrokePoint,
};
pub use camera_raw::{
    apply_camera_raw, apply_camera_raw_full, apply_camera_raw_lut, build_camera_raw_lut,
    evaluate_camera_raw_pixel, CameraRawSettings, CAMERA_RAW_LUT_DIM,
};
pub use curves::{CurvePoint, CurvesSettings};
pub use effects::{
    apply_color_overlay, apply_drop_shadow, apply_fill_opacity, apply_inner_glow,
    apply_inner_shadow, apply_outer_glow, apply_stroke, ColorOverlayEffect, FillEffect, GlowEffect,
    ShadowEffect, StrokeEffect,
};
pub use filters::{
    adjust_brightness_contrast, apply_add_noise, apply_auto_contrast, apply_auto_levels,
    apply_bloom_glow, apply_dither, apply_exposure, apply_film_grain, apply_gaussian_blur,
    apply_gradient_map, apply_hue_saturation, apply_levels, apply_motion_blur, apply_scanlines,
    apply_sharpen, apply_vignette, compute_auto_levels, compute_histogram, invert,
    AutoLevelsResult, DitherMethod, DitherPalette,
};
pub use filters_v2::{
    apply_black_and_white, apply_color_balance, apply_lens_correction, apply_pixelate,
    apply_progressive_blur, apply_reduce_noise, apply_retro_print, apply_rgb_split,
    apply_rim_light, apply_rim_light_scaled, apply_tonal_contrast,
};
pub use lens::{
    apply_anamorphic_flare, apply_bokeh, apply_lens_effects, apply_mist, apply_prism,
    apply_starburst, apply_volumetric_light, apply_volumetric_light_with_depth, BokehShape,
    LensEffectsSettings, VolumetricLightSettings,
};
pub use selection::{
    feather_mask, grow_mask, invert_mask, mask_bounds, rasterize_polygon, select_color_range,
    MaskBounds,
};
pub use tile::{Tile, TileCoord, TileMap, TILE_BYTES, TILE_SIZE};
pub use tools::{
    apply_blur_brush, apply_blur_brush_reaching, apply_clone_stamp, apply_content_aware_fill,
    apply_spot_healing, blend_with_selection_mask, calculate_trim_rect, magic_wand_select,
    resize_rgba_bilinear,
};
pub use warp::{DistortWarp, Homography};
