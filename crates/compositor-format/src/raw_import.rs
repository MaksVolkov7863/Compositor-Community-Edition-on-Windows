//! Camera RAW decoding and 16-bit linear develop pipeline powered by `rawler` (LGPL-2.1).
//! Supports DNG, CR2, CR3, NEF, ARW, RAF, ORF, RW2.
//! Matches upstream `RawImportTests.swift`:
//!  - Memory guard `can_prepare_raw(pixels, memory)` (`pixels <= (memory / 16) / 12`)
//!  - Clean error rejection on non-RAW / corrupted files without partial output
//!  - Background pre-preparation queue (`RawPrepareQueue`) reused only for matching settings
//!  - 16-bit `Rgba16Buffer` output + Bayer-dithered 8-bit sRGB preview.

use crate::comp::FormatError;
use compositor_core::Rgba16Buffer;
use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const RAW_EXTENSIONS: &[&str] = &["dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2"];

pub fn is_raw_extension(ext: &str) -> bool {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    RAW_EXTENSIONS.contains(&lower.as_str())
}

/// Returns whether a RAW image of `pixels` fits comfortably for background pre-preparation:
/// at 12 bytes/pixel within 1/16 of system RAM (matches upstream `RawImporter.canPrepare`).
pub fn can_prepare_raw(pixels: u64, system_memory_bytes: u64) -> bool {
    pixels <= (system_memory_bytes / 16) / 12
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawDevelopSettings {
    /// Stops of exposure adjustment (-5.0..=+5.0, default 0.0).
    #[serde(default)]
    pub exposure: f32,
    /// White balance temperature in Kelvin (2000..=15000, default 5000).
    #[serde(default = "default_temp")]
    pub temperature: f32,
    /// Green-magenta tint (-150..=+150, default 0).
    #[serde(default)]
    pub tint: f32,
    /// Highlight recovery (-1.0..=+1.0, default 0.0).
    #[serde(default)]
    pub highlights: f32,
    /// Shadow lift (-1.0..=+1.0, default 0.0).
    #[serde(default)]
    pub shadows: f32,
    /// Tone curve boost (0.0..=1.0, default 1.0).
    #[serde(default = "default_boost")]
    pub boost: f32,
    /// Camera's as-shot baseline temperature in Kelvin.
    #[serde(default = "default_temp")]
    pub as_shot_temperature: f32,
    /// Camera's as-shot baseline tint.
    #[serde(default)]
    pub as_shot_tint: f32,
}

fn default_temp() -> f32 {
    5000.0
}

fn default_boost() -> f32 {
    1.0
}

impl Default for RawDevelopSettings {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            temperature: 5000.0,
            tint: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            boost: 1.0,
            as_shot_temperature: 5000.0,
            as_shot_tint: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawProbeInfo {
    pub width: u32,
    pub height: u32,
    pub camera_model: String,
    pub as_shot_wb: [f32; 4],
    pub can_prepare: bool,
    pub default_settings: RawDevelopSettings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedRawImage {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
    pub rgba16: Vec<u16>,
    pub as_shot_wb: [f32; 4],
    pub camera_model: String,
}

#[inline]
fn linear_to_srgb(v: f32) -> f32 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// Applies exposure, white balance delta (temperature/tint relative to as-shot),
/// highlights/shadows recovery, and tone boost to linear RGB f32 pixels, then encodes
/// to 16-bit sRGB `Rgba16Buffer` + Bayer-dithered 8-bit sRGB `Vec<u8>`.
pub fn develop_linear_rgb_to_rgba16_and_rgba8(
    linear_rgb: &[f32],
    width: u32,
    height: u32,
    settings: &RawDevelopSettings,
) -> Result<(Vec<u16>, Vec<u8>), FormatError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| FormatError::Validation("RAW dimensions overflow".into()))?;
    if width == 0 || height == 0 || linear_rgb.len() != expected {
        return Err(FormatError::Validation(
            "Linear RGB buffer does not match RAW dimensions".into(),
        ));
    }

    let exp_mult = 2.0f32.powf(settings.exposure.clamp(-6.0, 6.0));
    let base_temp = settings.as_shot_temperature.clamp(2000.0, 15000.0);
    let target_temp = settings.temperature.clamp(2000.0, 15000.0);
    let temp_delta = ((target_temp - base_temp) / 4000.0).clamp(-1.0, 1.0);
    let tint_delta = ((settings.tint - settings.as_shot_tint) / 150.0).clamp(-1.0, 1.0);

    let r_gain = (1.0 + temp_delta * 0.35 + tint_delta * 0.15).max(0.1);
    let g_gain = (1.0 - tint_delta * 0.25).max(0.1);
    let b_gain = (1.0 - temp_delta * 0.35 + tint_delta * 0.15).max(0.1);

    let hi = settings.highlights.clamp(-1.0, 1.0);
    let sh = settings.shadows.clamp(-1.0, 1.0);
    let boost = settings.boost.clamp(0.0, 1.0);

    let px_count = (width as usize) * (height as usize);
    let mut data16 = Vec::with_capacity(px_count * 4);

    for rgb in linear_rgb.as_chunks::<3>().0 {
        let mut r = (rgb[0].max(0.0)) * exp_mult * r_gain;
        let mut g = (rgb[1].max(0.0)) * exp_mult * g_gain;
        let mut b = (rgb[2].max(0.0)) * exp_mult * b_gain;

        let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b).max(0.0);
        if (sh.abs() > 1e-4 || hi.abs() > 1e-4) && lum > 1e-6 {
            let shadow_w = (1.0 - (lum * 2.5).min(1.0)).powi(2);
            let high_w = ((lum - 0.5) * 2.0).clamp(0.0, 1.0).powi(2);
            let adj = 2.0f32.powf(sh * 1.2 * shadow_w + hi * 1.0 * high_w);
            r *= adj;
            g *= adj;
            b *= adj;
        }

        // Gentle filmic shoulder when boost > 0 preserves highlight roll-off
        if boost > 1e-4 {
            let shoulder = |c: f32| -> f32 {
                let s = c / (1.0 + c * 0.18 * boost);
                c * (1.0 - boost) + s * boost * (1.0 + 0.18 * boost)
            };
            r = shoulder(r);
            g = shoulder(g);
            b = shoulder(b);
        }

        let sr = (linear_to_srgb(r) * 65535.0).round().clamp(0.0, 65535.0) as u16;
        let sg = (linear_to_srgb(g) * 65535.0).round().clamp(0.0, 65535.0) as u16;
        let sb = (linear_to_srgb(b) * 65535.0).round().clamp(0.0, 65535.0) as u16;
        data16.extend_from_slice(&[sr, sg, sb, 65535]);
    }

    let buf16 = Rgba16Buffer {
        width,
        height,
        data: data16,
    };
    let rgba8 = buf16.to_rgba8_dithered();
    Ok((buf16.data, rgba8))
}

fn downsample_linear_rgb(
    src: &[f32],
    src_w: u32,
    src_h: u32,
    max_edge: u32,
) -> (u32, u32, Vec<f32>) {
    let longest = src_w.max(src_h);
    if max_edge == 0 || longest <= max_edge {
        return (src_w, src_h, src.to_vec());
    }
    let scale = max_edge as f32 / longest as f32;
    let dst_w = (src_w as f32 * scale).round().max(1.0) as u32;
    let dst_h = (src_h as f32 * scale).round().max(1.0) as u32;
    let mut dst = vec![0.0f32; (dst_w as usize) * (dst_h as usize) * 3];
    for y in 0..dst_h {
        let sy =
            ((y as f32 + 0.5) * (src_h as f32 / dst_h as f32) - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let ty = sy - y0 as f32;
        for x in 0..dst_w {
            let sx = ((x as f32 + 0.5) * (src_w as f32 / dst_w as f32) - 0.5)
                .clamp(0.0, (src_w - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let tx = sx - x0 as f32;
            let i00 = ((y0 * src_w + x0) * 3) as usize;
            let i10 = ((y0 * src_w + x1) * 3) as usize;
            let i01 = ((y1 * src_w + x0) * 3) as usize;
            let i11 = ((y1 * src_w + x1) * 3) as usize;
            let out_i = ((y * dst_w + x) * 3) as usize;
            for c in 0..3 {
                let top = src[i00 + c] + (src[i10 + c] - src[i00 + c]) * tx;
                let bot = src[i01 + c] + (src[i11 + c] - src[i01 + c]) * tx;
                dst[out_i + c] = top + (bot - top) * ty;
            }
        }
    }
    (dst_w, dst_h, dst)
}

fn intermediate_to_linear_rgb(inter: Intermediate) -> Result<(u32, u32, Vec<f32>), FormatError> {
    match inter {
        Intermediate::ThreeColor(pix) => {
            let dim = pix.dim();
            Ok((dim.w as u32, dim.h as u32, pix.flatten()))
        }
        Intermediate::Monochrome(pix) => {
            let dim = pix.dim();
            let mut rgb = Vec::with_capacity(pix.data.len() * 3);
            for &v in &pix.data {
                rgb.extend_from_slice(&[v, v, v]);
            }
            Ok((dim.w as u32, dim.h as u32, rgb))
        }
        Intermediate::FourColor(pix) => {
            let dim = pix.dim();
            let flat = pix.flatten();
            let mut rgb = Vec::with_capacity((dim.w * dim.h) * 3);
            for px in flat.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[px[0], px[1], px[2]]);
            }
            Ok((dim.w as u32, dim.h as u32, rgb))
        }
    }
}

/// Probes a camera RAW file for dimensions, camera model, as-shot white balance, and memory budget.
pub fn probe_raw_file(
    path: impl AsRef<Path>,
    system_memory_bytes: u64,
) -> Result<RawProbeInfo, FormatError> {
    let raw = rawler::decode_file(path.as_ref())
        .map_err(|e| FormatError::InvalidFormat(format!("Failed to decode RAW file: {e}")))?;
    let width = raw.width as u32;
    let height = raw.height as u32;
    if width == 0 || height == 0 {
        return Err(FormatError::InvalidFormat(
            "RAW image has zero dimensions".into(),
        ));
    }
    let camera_model = if !raw.clean_model.is_empty() {
        format!("{} {}", raw.clean_make, raw.clean_model)
            .trim()
            .to_string()
    } else {
        format!("{} {}", raw.make, raw.model).trim().to_string()
    };
    let pixels = u64::from(width) * u64::from(height);
    Ok(RawProbeInfo {
        width,
        height,
        camera_model,
        as_shot_wb: raw.wb_coeffs,
        can_prepare: can_prepare_raw(pixels, system_memory_bytes),
        default_settings: RawDevelopSettings::default(),
    })
}

/// Decodes and develops a camera RAW file into a 16-bit `rgba16` buffer and dithered 8-bit `rgba8`.
/// When `preview_limit` is `Some(max_edge)`, downsamples the linear buffer for fast live dialog previews.
pub fn decode_raw_file(
    path: impl AsRef<Path>,
    settings: &RawDevelopSettings,
    preview_limit: Option<u32>,
) -> Result<DecodedRawImage, FormatError> {
    let raw = rawler::decode_file(path.as_ref())
        .map_err(|e| FormatError::InvalidFormat(format!("Failed to decode RAW file: {e}")))?;
    let camera_model = if !raw.clean_model.is_empty() {
        format!("{} {}", raw.clean_make, raw.clean_model)
            .trim()
            .to_string()
    } else {
        format!("{} {}", raw.make, raw.model).trim().to_string()
    };
    let as_shot_wb = raw.wb_coeffs;

    let developer = RawDevelop::new_with(&[
        ProcessingStep::Rescale,
        ProcessingStep::Demosaic,
        ProcessingStep::FujiRotate,
        ProcessingStep::CropActiveArea,
        ProcessingStep::WhiteBalance,
        ProcessingStep::Calibrate,
        ProcessingStep::CropDefault,
    ]);
    let inter = developer
        .develop_intermediate(&raw)
        .map_err(|e| FormatError::InvalidFormat(format!("RAW develop failed: {e}")))?;
    let (mut width, mut height, mut linear_rgb) = intermediate_to_linear_rgb(inter)?;

    if let Some(limit) = preview_limit {
        let (dw, dh, down) = downsample_linear_rgb(&linear_rgb, width, height, limit);
        width = dw;
        height = dh;
        linear_rgb = down;
    }

    let (rgba16, rgba8) =
        develop_linear_rgb_to_rgba16_and_rgba8(&linear_rgb, width, height, settings)?;

    Ok(DecodedRawImage {
        width,
        height,
        rgba8,
        rgba16,
        as_shot_wb,
        camera_model,
    })
}

/// Reusable pre-preparation queue matching upstream `RawImporter.Queue`:
/// caches the developed full-frame result only when `(path, settings)` match exactly.
#[derive(Default)]
pub struct RawPrepareQueue {
    prepared: Option<(PathBuf, RawDevelopSettings, DecodedRawImage)>,
}

impl RawPrepareQueue {
    pub fn prepare(
        &mut self,
        path: impl AsRef<Path>,
        settings: RawDevelopSettings,
        system_memory_bytes: u64,
    ) {
        let path_buf = path.as_ref().to_path_buf();
        if let Some((ref cached_path, ref cached_settings, _)) = self.prepared {
            if cached_path == &path_buf && cached_settings == &settings {
                return;
            }
        }
        let Ok(probe) = probe_raw_file(&path_buf, system_memory_bytes) else {
            return;
        };
        if !probe.can_prepare {
            return;
        }
        if let Ok(decoded) = decode_raw_file(&path_buf, &settings, None) {
            self.prepared = Some((path_buf, settings, decoded));
        }
    }

    pub fn take_or_decode(
        &mut self,
        path: impl AsRef<Path>,
        settings: &RawDevelopSettings,
    ) -> Result<DecodedRawImage, FormatError> {
        let path_ref = path.as_ref();
        if let Some((cached_path, cached_settings, decoded)) = self.prepared.take() {
            if cached_path == path_ref && &cached_settings == settings {
                return Ok(decoded);
            }
        }
        decode_raw_file(path_ref, settings, None)
    }

    pub fn release(&mut self, path: impl AsRef<Path>) {
        if let Some((ref cached_path, _, _)) = self.prepared {
            if cached_path == path.as_ref() {
                self.prepared = None;
            }
        }
    }
}
