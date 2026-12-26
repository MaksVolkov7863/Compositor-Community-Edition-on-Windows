//! Project package (.comp v1–v25), PSD/PSB (composite & per-layer), Animated GIF, HEIC (WIC), and raster image serialization.

pub mod cmyk;
pub mod comp;
pub mod gif_anim;
pub mod heic;
pub mod mac_export;
pub mod movie;
pub mod pdf_import;
pub mod psd;
pub mod psd_descriptor;
pub mod psd_effects;
pub mod psd_text;
pub mod psd_vector;
pub mod raster;
pub mod raw_import;

pub use cmyk::{
    apply_soft_proof_rgba, build_proof_lookups, builtin_generic_cmyk_profile_bytes, cmyk_to_rgba,
    encode_jpeg_cmyk, encode_pdf_cmyk, encode_tiff_cmyk, list_cmyk_profiles, profile_description,
    resolve_cmyk_profile_bytes, rgba_to_cmyk, CmykProfileInfo, CmykProofLookups,
    BUILTIN_CMYK_PROFILE_ID, BUILTIN_CMYK_PROFILE_NAME, PROOF_LUT_DIMENSION,
};

pub use comp::{
    CompDimensions, CompDocument, CompGuide, CompLayerRecord, CompLayerTransform, CompManifest,
    CompPackage, FormatError, COMP_FORMAT_ID,
};
pub use gif_anim::{decode_gif_frames, encode_gif_frames, DecodedGif, GifFrame};
pub use heic::decode_heic_file;
pub use mac_export::{mac_project, mac_project_zip, MacProject};
pub use movie::{
    build_movie_export_args, export_movie_processed, extract_movie_frame, parse_ffprobe_json,
    probe_movie, MovieCropRect, MovieExportOptions, MovieFrame, MovieLayerMeta, MovieProbeInfo,
};
pub use pdf_import::{
    decode_pdf_pages, DecodedPdfDocument, DecodedPdfPage, DEFAULT_PDF_IMPORT_DPI,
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
pub use raw_import::{
    can_prepare_raw, decode_raw_file, develop_linear_rgb_to_rgba16_and_rgba8, is_raw_extension,
    probe_raw_file, DecodedRawImage, RawDevelopSettings, RawPrepareQueue, RawProbeInfo,
    RAW_EXTENSIONS,
};
