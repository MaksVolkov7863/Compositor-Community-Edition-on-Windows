//! Project package (.comp v1–v11), PSD/PSB, and raster image serialization.

pub mod comp;
pub mod psd;
pub mod raster;

pub use comp::{
    CompDimensions, CompDocument, CompGuide, CompLayerRecord, CompLayerTransform, CompManifest,
    CompPackage, FormatError, COMP_FORMAT_ID,
};
pub use psd::{decode_psd_composite, read_psd, PsdAdjustment, PsdComposite, PsdDocument, PsdLayer};
pub use raster::{
    decode_image_bytes, decode_image_file, encode_jpeg, encode_png, encode_tiff, DecodedImage,
};
