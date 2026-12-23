//! High-performance rendering pipeline, Rayon blending, COW tiles, curves, filters, and selection masks.

pub mod blend;
pub mod curves;
pub mod filters;
pub mod selection;
pub mod tile;

pub use blend::{blend_pixels, blend_pixels_simd};
pub use curves::{CurvePoint, CurvesSettings};
pub use filters::{
    adjust_brightness_contrast, apply_bloom_glow, apply_dither, apply_gaussian_blur,
    apply_hue_saturation, apply_levels, apply_scanlines, apply_sharpen, apply_vignette,
    compute_histogram, invert, DitherMethod, DitherPalette,
};
pub use selection::{
    feather_mask, grow_mask, invert_mask, mask_bounds, rasterize_polygon, MaskBounds,
};
pub use tile::{Tile, TileCoord, TileMap, TILE_BYTES, TILE_SIZE};
