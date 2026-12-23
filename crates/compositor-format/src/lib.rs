//! Project package (.comp v1–v25), PSD/PSB (composite & per-layer), Animated GIF, HEIC (WIC), and raster image serialization.

pub mod comp;
pub mod gif_anim;
pub mod heic;
pub mod movie;
pub mod psd;
pub mod raster;

pub use comp::{
    CompDimensions, CompDocument, CompGuide, CompLayerRecord, CompLayerTransform, CompManifest,
    CompPackage, FormatError, COMP_FORMAT_ID,
};
pub use gif_anim::{decode_gif_frames, encode_gif_frames, DecodedGif, GifFrame};
pub use heic::decode_heic_file;
pub use movie::{
    build_movie_export_args, export_movie_processed, extract_movie_frame, parse_ffprobe_json,
    probe_movie, MovieCropRect, MovieExportOptions, MovieFrame, MovieLayerMeta, MovieProbeInfo,
};
pub use psd::{
    decode_psd_composite, decode_psd_layers, encode_psd_layers, parse_artboard_block, read_psd,
    DecodedPsdDocument, DecodedPsdLayer, PsdAdjustment, PsdArtboard, PsdBounds, PsdComposite,
    PsdDocument, PsdExportDocument, PsdExportLayer, PsdLayer,
};
pub use raster::{
    decode_image_bytes, decode_image_file, decode_png16, encode_jpeg, encode_png, encode_png16,
    encode_tiff, encode_tiff16, encode_webp, DecodedImage,
};
