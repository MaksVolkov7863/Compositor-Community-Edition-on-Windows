//! Project package (.comp v1–v11), PSD/PSB (composite & per-layer), HEIC (WIC), and raster image serialization.

pub mod comp;
pub mod heic;
pub mod psd;
pub mod raster;

pub use comp::{
    CompDimensions, CompDocument, CompGuide, CompLayerRecord, CompLayerTransform, CompManifest,
    CompPackage, FormatError, COMP_FORMAT_ID,
};
pub use heic::decode_heic_file;
pub use psd::{
    decode_psd_composite, decode_psd_layers, read_psd, DecodedPsdDocument, DecodedPsdLayer,
    PsdAdjustment, PsdComposite, PsdDocument, PsdLayer,
};
pub use raster::{
    decode_image_bytes, decode_image_file, encode_jpeg, encode_png, encode_tiff, encode_webp,
    DecodedImage,
};
