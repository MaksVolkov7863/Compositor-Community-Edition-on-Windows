//! Core data types and document primitives for Compositor.

pub mod color;
pub mod document;
pub mod geometry;
pub mod layer;
pub mod units;

pub use color::{hsl_to_rgb, rgb_to_hsl, Color, PixelDepth, Rgba16, Rgba16Buffer, Rgba8, RgbaF32};
pub use document::{Document, Guide, GuideAxis, HistoryEntry, HistoryStack};
pub use geometry::{normalize_rotation, snapped_resize, Point, Rect, Size, Transform2D};
pub use layer::{BlendMode, Layer, LayerEffects, LayerId, LayerKind, TextColorRun, TextFontRun};
pub use units::{DocumentUnits, UnitConverter, MAX_CANVAS_SIDE};
