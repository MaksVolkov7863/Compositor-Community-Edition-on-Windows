use crate::comp::FormatError;
use crate::psd::decode_psd_composite;
use image::{ImageFormat, RgbaImage};
use std::io::Cursor;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub rgba: Vec<u8>,
}

/// Decodes PNG, JPEG, WebP, TIFF, BMP, or PSD/PSB into RGBA8 pixels.
pub fn decode_image_file(path: impl AsRef<Path>) -> Result<DecodedImage, FormatError> {
    let path = path.as_ref();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "heic" || ext == "heif" {
        return crate::heic::decode_heic_file(path);
    }

    let bytes = std::fs::read(path)?;
    decode_image_bytes(&bytes, &ext)
}

pub fn decode_image_bytes(bytes: &[u8], ext_hint: &str) -> Result<DecodedImage, FormatError> {
    if ext_hint == "psd" || ext_hint == "psb" || bytes.starts_with(b"8BPS") {
        let comp = decode_psd_composite(bytes)?;
        return Ok(DecodedImage {
            width: comp.width,
            height: comp.height,
            format: if ext_hint == "psb" { "psb" } else { "psd" }.to_string(),
            rgba: comp.rgba,
        });
    }

    let guessed = image::guess_format(bytes).ok();
    let fmt_name = match guessed {
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Jpeg) => "jpeg",
        Some(ImageFormat::WebP) => "webp",
        Some(ImageFormat::Tiff) => "tiff",
        Some(ImageFormat::Bmp) => "bmp",
        _ if !ext_hint.is_empty() => ext_hint,
        _ => "unknown",
    }
    .to_string();

    let dyn_img = image::load_from_memory(bytes)?;
    let rgba_img = dyn_img.to_rgba8();
    let (width, height) = rgba_img.dimensions();

    Ok(DecodedImage {
        width,
        height,
        format: fmt_name,
        rgba: rgba_img.into_raw(),
    })
}

pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, FormatError> {
    let img = RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
        FormatError::Validation("RGBA buffer size does not match dimensions".into())
    })?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// A layer mask as macOS stores it: an 8-bit grayscale PNG without alpha, white reveals.
/// A picture with transparency holds the coverage in its alpha channel (older Windows files).
/// Files that already have that format are returned unchanged.
pub fn mask_to_gray_png(png: &[u8]) -> Result<Vec<u8>, FormatError> {
    let img = image::load_from_memory_with_format(png, ImageFormat::Png)?;
    if img.color() == image::ColorType::L8 {
        return Ok(png.to_vec());
    }
    let rgba = img.to_rgba8();
    let gray = if rgba.pixels().any(|p| p[3] < 255) {
        image::GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            image::Luma([rgba.get_pixel(x, y)[3]])
        })
    } else {
        img.to_luma8()
    };
    let mut out = Cursor::new(Vec::new());
    gray.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

pub fn encode_tiff(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, FormatError> {
    let img = RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
        FormatError::Validation("RGBA buffer size does not match dimensions".into())
    })?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Tiff)?;
    Ok(out.into_inner())
}

pub fn encode_jpeg(
    rgba: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, FormatError> {
    let img = RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
        FormatError::Validation("RGBA buffer size does not match dimensions".into())
    })?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut out = Cursor::new(Vec::new());
    let mut enc =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
    enc.encode_image(&rgb)?;
    Ok(out.into_inner())
}

/// Encodes RGBA8 pixels to lossless WebP (preserving transparency), matching Compositor 1.8.3+.
pub fn encode_webp(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, FormatError> {
    let img = RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
        FormatError::Validation("RGBA buffer size does not match dimensions".into())
    })?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::WebP)?;
    Ok(out.into_inner())
}

/// Encodes 16-bit per channel RGBA16 pixels to 16-bit PNG (matching macOS .comp v12 16-bit layer storage).
pub fn encode_png16(rgba16: &[u16], width: u32, height: u32) -> Result<Vec<u8>, FormatError> {
    let img =
        image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(width, height, rgba16.to_vec())
            .ok_or_else(|| {
                FormatError::Validation("RGBA16 buffer size does not match dimensions".into())
            })?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// Decodes a 16-bit (or 8-bit promoted) PNG/TIFF into interleaved RGBA16 pixels.
pub fn decode_png16(bytes: &[u8]) -> Result<(u32, u32, Vec<u16>), FormatError> {
    let dyn_img = image::load_from_memory(bytes)?;
    let rgba16 = dyn_img.to_rgba16();
    let (w, h) = rgba16.dimensions();
    Ok((w, h, rgba16.into_raw()))
}

/// Encodes 16-bit per channel RGBA16 pixels to 16-bit lossless TIFF.
pub fn encode_tiff16(rgba16: &[u16], width: u32, height: u32) -> Result<Vec<u8>, FormatError> {
    let img =
        image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(width, height, rgba16.to_vec())
            .ok_or_else(|| {
                FormatError::Validation("RGBA16 buffer size does not match dimensions".into())
            })?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Tiff)?;
    Ok(out.into_inner())
}
