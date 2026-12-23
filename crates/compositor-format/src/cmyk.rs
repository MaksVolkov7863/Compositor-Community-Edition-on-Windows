//! ICC-based CMYK color management: profile discovery, sRGB <-> CMYK conversion,
//! 33x33x33 soft-proof + gamut-warning LUTs (matching upstream `CMYK.swift`),
//! and CMYK export to TIFF (Photometric=5 + ICC tag 34675), JPEG (4-channel + APP2 ICC),
//! and PDF 1.4 (`/ICCBased` `/N 4` `/Alternate /DeviceCMYK`).

use crate::comp::FormatError;
use flate2::{write::ZlibEncoder, Compression};
use moxcms::{
    ColorProfile, DataColorSpace, Layout, LutDataType, LutStore, LutWarehouse, Matrix3d,
    ProfileClass, ProfileText, RenderingIntent, TransformOptions, Xyzd,
};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::OnceLock;
use tiff::encoder::colortype::CMYK8;
use tiff::encoder::TiffEncoder;
use tiff::tags::{ResolutionUnit, Tag};

pub const PROOF_LUT_DIMENSION: usize = 33;
pub const BUILTIN_CMYK_PROFILE_ID: &str = "builtin:generic-cmyk";
pub const BUILTIN_CMYK_PROFILE_NAME: &str = "Generic CMYK Profile";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CmykProfileInfo {
    pub id: String,
    pub name: String,
    pub path: Option<String>,
    pub builtin: bool,
}

#[derive(Debug, Clone)]
pub struct CmykProofLookups {
    pub dimension: usize,
    /// `dimension^3 * 4` floats (`[r, g, b, 1.0]`) — printed sRGB through the CMYK profile.
    pub proof: Vec<f32>,
    /// `dimension^3 * 4` floats — proof color, with out-of-gamut entries marked `[0.5, 0.5, 0.5, 1.0]`.
    pub warning: Vec<f32>,
    /// `dimension^3 * 4` floats — original sRGB, with out-of-gamut entries marked `[0.5, 0.5, 0.5, 1.0]`.
    pub marked: Vec<f32>,
}

/// Realistic coated-paper subtractive CMYK reflectance in linear sRGB.
/// Pure neutral K (`c = m = y = 0`) reproduces strictly neutral gray; pure C/M/Y inks
/// exhibit real cross-channel absorption so out-of-gamut screen blues/reds dull naturally.
fn cmyk_ink_to_linear_srgb(c: f64, m: f64, y: f64, k: f64) -> [f64; 3] {
    // Transmittance of 100% Cyan, Magenta, Yellow offset inks in linear RGB
    let c_r = 1.0 - c * 0.94;
    let c_g = 1.0 - c * 0.30;
    let c_b = 1.0 - c * 0.14;

    let m_r = 1.0 - m * 0.18;
    let m_g = 1.0 - m * 0.92;
    let m_b = 1.0 - m * 0.52;

    let y_r = 1.0 - y * 0.04;
    let y_g = 1.0 - y * 0.10;
    let y_b = 1.0 - y * 0.93;

    // Neutral black ink attenuates all channels identically so grays remain strictly neutral
    let k_t = 1.0 - k * 0.985;

    [
        (c_r * m_r * y_r * k_t).clamp(0.0, 1.0),
        (c_g * m_g * y_g * k_t).clamp(0.0, 1.0),
        (c_b * m_b * y_b * k_t).clamp(0.0, 1.0),
    ]
}

/// Separates linear sRGB into coated-paper CMYK inks (relative colorimetric projection).
/// Pure neutral grays (`r == g == b`) map strictly to `(0, 0, 0, k)` for exact gray neutrality.
fn linear_srgb_to_cmyk_ink(r: f64, g: f64, b: f64) -> [f64; 4] {
    let r = r.clamp(0.0, 1.0);
    let g = g.clamp(0.0, 1.0);
    let b = b.clamp(0.0, 1.0);
    let max_c = r.max(g).max(b);
    if max_c <= 1e-6 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let k = ((1.0 - max_c) / 0.985).clamp(0.0, 1.0);
    let k_t = (1.0 - k * 0.985).max(1e-6);

    // Chromatic ratios after factoring out neutral black ink
    let tr = (r / k_t).clamp(0.0, 1.0);
    let tg = (g / k_t).clamp(0.0, 1.0);
    let tb = (b / k_t).clamp(0.0, 1.0);

    // If nearly neutral, keep pure K with zero CMY
    if (tr - tg).abs() < 1e-5 && (tg - tb).abs() < 1e-5 {
        return [0.0, 0.0, 0.0, k];
    }

    // Iterative Gauss-Newton / fixed-point separation against our ink transmittance model
    let mut c = ((1.0 - tr) / 0.94).clamp(0.0, 1.0);
    let mut m = ((1.0 - tg) / 0.92).clamp(0.0, 1.0);
    let mut y = ((1.0 - tb) / 0.93).clamp(0.0, 1.0);

    for _ in 0..8 {
        let m_r = 1.0 - m * 0.18;
        let y_r = 1.0 - y * 0.04;
        let c_g = 1.0 - c * 0.30;
        let y_g = 1.0 - y * 0.10;
        let c_b = 1.0 - c * 0.14;
        let m_b = 1.0 - m * 0.52;

        let desired_cr = (tr / (m_r * y_r).max(1e-4)).clamp(0.0, 1.0);
        let desired_mg = (tg / (c_g * y_g).max(1e-4)).clamp(0.0, 1.0);
        let desired_yb = (tb / (c_b * m_b).max(1e-4)).clamp(0.0, 1.0);

        c = ((1.0 - desired_cr) / 0.94).clamp(0.0, 1.0);
        m = ((1.0 - desired_mg) / 0.92).clamp(0.0, 1.0);
        y = ((1.0 - desired_yb) / 0.93).clamp(0.0, 1.0);
    }

    [c, m, y, k]
}

fn invert_3x3(m: Matrix3d) -> Matrix3d {
    let a = m.v;
    let c00 = a[1][1] * a[2][2] - a[1][2] * a[2][1];
    let c01 = -(a[1][0] * a[2][2] - a[1][2] * a[2][0]);
    let c02 = a[1][0] * a[2][1] - a[1][1] * a[2][0];
    let c10 = -(a[0][1] * a[2][2] - a[0][2] * a[2][1]);
    let c11 = a[0][0] * a[2][2] - a[0][2] * a[2][0];
    let c12 = -(a[0][0] * a[2][1] - a[0][1] * a[2][0]);
    let c20 = a[0][1] * a[1][2] - a[0][2] * a[1][1];
    let c21 = -(a[0][0] * a[1][2] - a[0][2] * a[1][0]);
    let c22 = a[0][0] * a[1][1] - a[0][1] * a[1][0];
    let det = a[0][0] * c00 + a[0][1] * c01 + a[0][2] * c02;
    let inv = 1.0 / det;
    Matrix3d {
        v: [
            [c00 * inv, c10 * inv, c20 * inv],
            [c01 * inv, c11 * inv, c21 * inv],
            [c02 * inv, c12 * inv, c22 * inv],
        ],
    }
}

fn mul_mat3(m: Matrix3d, v: [f64; 3]) -> [f64; 3] {
    [
        m.v[0][0] * v[0] + m.v[0][1] * v[1] + m.v[0][2] * v[2],
        m.v[1][0] * v[0] + m.v[1][1] * v[1] + m.v[1][2] * v[2],
        m.v[2][0] * v[0] + m.v[2][1] * v[1] + m.v[2][2] * v[2],
    ]
}

fn build_generic_cmyk_icc_bytes() -> Vec<u8> {
    let srgb = ColorProfile::new_srgb();
    let rgb_to_xyz = srgb.rgb_to_xyz_matrix();
    let xyz_to_rgb = invert_3x3(rgb_to_xyz);

    // ICC PCS XYZ scaling in mft2 (u1.15 fixed point: 32768 == 1.0, max 65535 == 1.99997).
    let to_u16_xyz = |v: f64| -> u16 { (v * 32768.0).round().clamp(0.0, 65535.0) as u16 };
    let to_u16_unit = |v: f64| -> u16 { (v * 65535.0).round().clamp(0.0, 65535.0) as u16 };

    // A2B0/A2B1: 4 -> 3 CLUT (CMYK -> D50 XYZ), grid = 9
    let a2b_grid: usize = 9;
    let mut a2b_clut = Vec::with_capacity(a2b_grid.pow(4) * 3);
    for ci in 0..a2b_grid {
        let c = ci as f64 / (a2b_grid - 1) as f64;
        for mi in 0..a2b_grid {
            let m = mi as f64 / (a2b_grid - 1) as f64;
            for yi in 0..a2b_grid {
                let y = yi as f64 / (a2b_grid - 1) as f64;
                for ki in 0..a2b_grid {
                    let k = ki as f64 / (a2b_grid - 1) as f64;
                    let lin = cmyk_ink_to_linear_srgb(c, m, y, k);
                    let xyz = mul_mat3(rgb_to_xyz, lin);
                    a2b_clut.push(to_u16_xyz(xyz[0]));
                    a2b_clut.push(to_u16_xyz(xyz[1]));
                    a2b_clut.push(to_u16_xyz(xyz[2]));
                }
            }
        }
    }
    let a2b_lut = LutWarehouse::Lut(LutDataType {
        num_input_channels: 4,
        num_output_channels: 3,
        num_clut_grid_points: a2b_grid as u8,
        matrix: Matrix3d::IDENTITY,
        num_input_table_entries: 2,
        num_output_table_entries: 2,
        input_table: LutStore::Store16(vec![0, 65535, 0, 65535, 0, 65535, 0, 65535]),
        clut_table: LutStore::Store16(a2b_clut),
        output_table: LutStore::Store16(vec![0, 65535, 0, 65535, 0, 65535]),
        lut_type: moxcms::LutType::Lut16,
    });

    // B2A0/B2A1: 3 -> 4 CLUT (D50 XYZ -> CMYK), grid = 17
    let b2a_grid: usize = 17;
    let mut b2a_clut = Vec::with_capacity(b2a_grid.pow(3) * 4);
    for xi in 0..b2a_grid {
        let x = (xi as f64 / (b2a_grid - 1) as f64) * (65535.0 / 32768.0);
        for yi in 0..b2a_grid {
            let y = (yi as f64 / (b2a_grid - 1) as f64) * (65535.0 / 32768.0);
            for zi in 0..b2a_grid {
                let z = (zi as f64 / (b2a_grid - 1) as f64) * (65535.0 / 32768.0);
                let lin = mul_mat3(xyz_to_rgb, [x, y, z]);
                let cmyk = linear_srgb_to_cmyk_ink(lin[0], lin[1], lin[2]);
                b2a_clut.push(to_u16_unit(cmyk[0]));
                b2a_clut.push(to_u16_unit(cmyk[1]));
                b2a_clut.push(to_u16_unit(cmyk[2]));
                b2a_clut.push(to_u16_unit(cmyk[3]));
            }
        }
    }
    let b2a_lut = LutWarehouse::Lut(LutDataType {
        num_input_channels: 3,
        num_output_channels: 4,
        num_clut_grid_points: b2a_grid as u8,
        matrix: Matrix3d::IDENTITY,
        num_input_table_entries: 2,
        num_output_table_entries: 2,
        input_table: LutStore::Store16(vec![0, 65535, 0, 65535, 0, 65535]),
        clut_table: LutStore::Store16(b2a_clut),
        output_table: LutStore::Store16(vec![0, 65535, 0, 65535, 0, 65535, 0, 65535]),
        lut_type: moxcms::LutType::Lut16,
    });

    let mut profile = ColorProfile::default();
    profile.profile_class = ProfileClass::OutputDevice;
    profile.color_space = DataColorSpace::Cmyk;
    profile.pcs = DataColorSpace::Xyz;
    profile.rendering_intent = RenderingIntent::RelativeColorimetric;
    profile.white_point = Xyzd::new(0.9642, 1.0, 0.8249);
    profile.description = Some(ProfileText::PlainString(
        BUILTIN_CMYK_PROFILE_NAME.to_string(),
    ));
    profile.copyright = Some(ProfileText::PlainString(
        "Compositor Community Edition (MIT)".to_string(),
    ));
    profile.lut_a_to_b_colorimetric = Some(a2b_lut.clone());
    profile.lut_a_to_b_perceptual = Some(a2b_lut);
    profile.lut_b_to_a_colorimetric = Some(b2a_lut.clone());
    profile.lut_b_to_a_perceptual = Some(b2a_lut);

    profile
        .encode()
        .expect("built-in Generic CMYK ICC profile must encode cleanly")
}

/// Returns the cached built-in `Generic CMYK Profile` ICC bytes.
pub fn builtin_generic_cmyk_profile_bytes() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(build_generic_cmyk_icc_bytes).as_slice()
}

pub fn profile_description(profile_bytes: &[u8]) -> Option<String> {
    let prof = ColorProfile::new_from_slice(profile_bytes).ok()?;
    let desc = prof.description?;
    let name = match desc {
        ProfileText::PlainString(s) => s,
        ProfileText::Description(d) => d.ascii_string,
        ProfileText::Localizable(list) => {
            list.into_iter().next().map(|l| l.value).unwrap_or_default()
        }
    };
    let trimmed = name.trim().trim_end_matches('\0').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn system_icc_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Ok(root) = std::env::var("SystemRoot") {
            dirs.push(PathBuf::from(root).join("System32\\spool\\drivers\\color"));
        } else {
            dirs.push(PathBuf::from(r"C:\Windows\System32\spool\drivers\color"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/ColorSync/Profiles"));
        dirs.push(PathBuf::from("/Library/ColorSync/Profiles"));
    }
    #[cfg(target_os = "linux")]
    {
        dirs.push(PathBuf::from("/usr/share/color/icc"));
        dirs.push(PathBuf::from("/usr/local/share/color/icc"));
    }
    dirs
}

/// Lists available CMYK ICC profiles: always includes built-in `Generic CMYK Profile`
/// plus any valid CMYK `.icc`/`.icm` profiles discovered in OS profile directories.
pub fn list_cmyk_profiles() -> Vec<CmykProfileInfo> {
    let mut result = vec![CmykProfileInfo {
        id: BUILTIN_CMYK_PROFILE_ID.to_string(),
        name: BUILTIN_CMYK_PROFILE_NAME.to_string(),
        path: None,
        builtin: true,
    }];
    let mut seen_names = std::collections::HashSet::new();
    seen_names.insert(BUILTIN_CMYK_PROFILE_NAME.to_lowercase());

    for dir in system_icc_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext != "icc" && ext != "icm" {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(prof) = ColorProfile::new_from_slice(&bytes) else {
                continue;
            };
            if prof.color_space != DataColorSpace::Cmyk {
                continue;
            }
            let name = profile_description(&bytes).unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("CMYK Profile")
                    .to_string()
            });
            if !seen_names.insert(name.to_lowercase()) {
                continue;
            }
            let path_str = path.to_string_lossy().to_string();
            result.push(CmykProfileInfo {
                id: path_str.clone(),
                name,
                path: Some(path_str),
                builtin: false,
            });
        }
    }
    result[1..].sort_by(|a, b| a.name.cmp(&b.name));
    result
}

/// Resolves a profile ID, name, or file path into `(profile_name, icc_bytes)`.
pub fn resolve_cmyk_profile_bytes(
    id_or_name: Option<&str>,
) -> Result<(String, Vec<u8>), FormatError> {
    let Some(query) = id_or_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok((
            BUILTIN_CMYK_PROFILE_NAME.to_string(),
            builtin_generic_cmyk_profile_bytes().to_vec(),
        ));
    };
    if query == BUILTIN_CMYK_PROFILE_ID || query.eq_ignore_ascii_case(BUILTIN_CMYK_PROFILE_NAME) {
        return Ok((
            BUILTIN_CMYK_PROFILE_NAME.to_string(),
            builtin_generic_cmyk_profile_bytes().to_vec(),
        ));
    }
    for info in list_cmyk_profiles() {
        if info.id == query || info.name.eq_ignore_ascii_case(query) {
            if let Some(ref p) = info.path {
                let bytes = std::fs::read(p)?;
                return Ok((info.name, bytes));
            }
            return Ok((info.name, builtin_generic_cmyk_profile_bytes().to_vec()));
        }
    }
    // Fallback: direct path on disk if valid CMYK ICC profile
    let path = PathBuf::from(query);
    if path.is_file() {
        let bytes = std::fs::read(&path)?;
        let prof = parse_cmyk_profile(&bytes)?;
        let _ = prof;
        let name = profile_description(&bytes).unwrap_or_else(|| query.to_string());
        return Ok((name, bytes));
    }
    Err(FormatError::Validation(format!(
        "CMYK ICC profile not found: {query}"
    )))
}

fn parse_cmyk_profile(profile_bytes: &[u8]) -> Result<ColorProfile, FormatError> {
    let profile = ColorProfile::new_from_slice(profile_bytes)
        .map_err(|e| FormatError::InvalidFormat(format!("Invalid ICC profile: {e}")))?;
    if profile.color_space != DataColorSpace::Cmyk {
        return Err(FormatError::Validation(
            "That profile isn't a CMYK output profile.".into(),
        ));
    }
    Ok(profile)
}

fn transform_options() -> TransformOptions {
    TransformOptions {
        rendering_intent: RenderingIntent::RelativeColorimetric,
        ..TransformOptions::default()
    }
}

/// Converts sRGB RGBA8 pixels (composited over opaque `matte_rgb`, e.g. `[255, 255, 255]`)
/// into 4-channel 8-bit CMYK inks (`0 = no ink, 255 = 100% ink`) via the supplied ICC profile.
pub fn rgba_to_cmyk(
    rgba: &[u8],
    matte_rgb: [u8; 3],
    profile_bytes: &[u8],
) -> Result<Vec<u8>, FormatError> {
    if !rgba.len().is_multiple_of(4) {
        return Err(FormatError::Validation(
            "RGBA buffer length must be a multiple of 4".into(),
        ));
    }
    let pixel_count = rgba.len() / 4;
    let cmyk_profile = parse_cmyk_profile(profile_bytes)?;
    let srgb = ColorProfile::new_srgb();

    // Flatten RGBA over matte in RGB8 (inks have no alpha channel).
    let mut rgb = vec![0u8; pixel_count * 3];
    for (src, dst) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgb.as_chunks_mut::<3>().0.iter_mut())
    {
        let a = src[3] as u32;
        if a == 255 {
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
        } else if a == 0 {
            dst[0] = matte_rgb[0];
            dst[1] = matte_rgb[1];
            dst[2] = matte_rgb[2];
        } else {
            let inv = 255 - a;
            dst[0] = ((src[0] as u32 * a + matte_rgb[0] as u32 * inv + 127) / 255) as u8;
            dst[1] = ((src[1] as u32 * a + matte_rgb[1] as u32 * inv + 127) / 255) as u8;
            dst[2] = ((src[2] as u32 * a + matte_rgb[2] as u32 * inv + 127) / 255) as u8;
        }
    }

    let xform = srgb
        .create_transform_8bit(
            Layout::Rgb,
            &cmyk_profile,
            Layout::Rgba,
            transform_options(),
        )
        .map_err(|e| FormatError::InvalidFormat(format!("CMYK transform failed: {e}")))?;

    let mut cmyk = vec![0u8; pixel_count * 4];
    xform
        .transform(&rgb, &mut cmyk)
        .map_err(|e| FormatError::InvalidFormat(format!("CMYK conversion failed: {e}")))?;
    Ok(cmyk)
}

/// Converts 4-channel 8-bit CMYK inks (`0 = no ink, 255 = 100% ink`) plus optional alpha plane
/// into sRGB RGBA8 via the supplied CMYK ICC profile.
pub fn cmyk_to_rgba(
    cmyk: &[u8],
    alpha: Option<&[u8]>,
    profile_bytes: &[u8],
) -> Result<Vec<u8>, FormatError> {
    if !cmyk.len().is_multiple_of(4) {
        return Err(FormatError::Validation(
            "CMYK buffer length must be a multiple of 4".into(),
        ));
    }
    let pixel_count = cmyk.len() / 4;
    if let Some(a) = alpha {
        if a.len() != pixel_count {
            return Err(FormatError::Validation(
                "Alpha plane length mismatch".into(),
            ));
        }
    }
    let cmyk_profile = parse_cmyk_profile(profile_bytes)?;
    let srgb = ColorProfile::new_srgb();
    let xform = cmyk_profile
        .create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgb, transform_options())
        .map_err(|e| FormatError::InvalidFormat(format!("CMYK->sRGB transform failed: {e}")))?;

    let mut rgb = vec![0u8; pixel_count * 3];
    xform
        .transform(cmyk, &mut rgb)
        .map_err(|e| FormatError::InvalidFormat(format!("CMYK->sRGB conversion failed: {e}")))?;

    let mut rgba = vec![255u8; pixel_count * 4];
    for (idx, (src, dst)) in rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
        .enumerate()
    {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
        dst[3] = alpha.map_or(255, |a| a[idx]);
    }
    Ok(rgba)
}

/// Builds the 33x33x33 soft-proof and gamut-warning 3D LUTs (`proof`, `warning`, `marked`),
/// matching upstream `CMYK.proofLookups(_:)` (`off > 10` marks out-of-gamut colors as `0.5`).
pub fn build_proof_lookups(profile_bytes: &[u8]) -> Result<CmykProofLookups, FormatError> {
    let n = PROOF_LUT_DIMENSION;
    let count = n * n * n;
    let mut lattice_rgba = vec![255u8; count * 4];
    let level = |i: usize| -> u8 { ((i as f64 * 255.0) / (n - 1) as f64).round() as u8 };

    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let i = ((b * n + g) * n + r) * 4;
                lattice_rgba[i] = level(r);
                lattice_rgba[i + 1] = level(g);
                lattice_rgba[i + 2] = level(b);
            }
        }
    }

    let cmyk = rgba_to_cmyk(&lattice_rgba, [255, 255, 255], profile_bytes)?;
    let back = cmyk_to_rgba(&cmyk, None, profile_bytes)?;

    let mut proof = vec![1.0f32; count * 4];
    let mut warning = vec![1.0f32; count * 4];
    let mut marked = vec![1.0f32; count * 4];

    for i in 0..count {
        let base = i * 4;
        let mut off = 0i32;
        for c in 0..3 {
            let shown = back[base + c];
            let orig = lattice_rgba[base + c];
            proof[base + c] = shown as f32 / 255.0;
            off = off.max((shown as i32 - orig as i32).abs());
        }
        let outside = off > 10;
        for c in 0..3 {
            warning[base + c] = if outside { 0.5 } else { proof[base + c] };
            marked[base + c] = if outside {
                0.5
            } else {
                lattice_rgba[base + c] as f32 / 255.0
            };
        }
    }

    Ok(CmykProofLookups {
        dimension: n,
        proof,
        warning,
        marked,
    })
}

#[inline]
fn sample_lut_trilinear(lut: &[f32], n: usize, r: u8, g: u8, b: u8) -> [u8; 3] {
    let scale = (n - 1) as f32 / 255.0;
    let fr = r as f32 * scale;
    let fg = g as f32 * scale;
    let fb = b as f32 * scale;

    let r0 = (fr.floor() as usize).min(n - 1);
    let g0 = (fg.floor() as usize).min(n - 1);
    let b0 = (fb.floor() as usize).min(n - 1);
    let r1 = (r0 + 1).min(n - 1);
    let g1 = (g0 + 1).min(n - 1);
    let b1 = (b0 + 1).min(n - 1);
    let tr = fr - r0 as f32;
    let tg = fg - g0 as f32;
    let tb = fb - b0 as f32;

    let idx = |ri: usize, gi: usize, bi: usize| ((bi * n + gi) * n + ri) * 4;
    let c000 = idx(r0, g0, b0);
    let c100 = idx(r1, g0, b0);
    let c010 = idx(r0, g1, b0);
    let c110 = idx(r1, g1, b0);
    let c001 = idx(r0, g0, b1);
    let c101 = idx(r1, g0, b1);
    let c011 = idx(r0, g1, b1);
    let c111 = idx(r1, g1, b1);

    let mut out = [0u8; 3];
    for ch in 0..3 {
        let x00 = lut[c000 + ch] + (lut[c100 + ch] - lut[c000 + ch]) * tr;
        let x10 = lut[c010 + ch] + (lut[c110 + ch] - lut[c010 + ch]) * tr;
        let x01 = lut[c001 + ch] + (lut[c101 + ch] - lut[c001 + ch]) * tr;
        let x11 = lut[c011 + ch] + (lut[c111 + ch] - lut[c011 + ch]) * tr;
        let y0 = x00 + (x10 - x00) * tg;
        let y1 = x01 + (x11 - x01) * tg;
        let v = y0 + (y1 - y0) * tb;
        out[ch] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    out
}

/// Applies CMYK soft proofing and/or gamut warning to RGBA8 pixels in-place (preserving alpha).
pub fn apply_soft_proof_rgba(
    rgba: &mut [u8],
    profile_bytes: &[u8],
    proof_colors: bool,
    gamut_warning: bool,
) -> Result<(), FormatError> {
    if !proof_colors && !gamut_warning {
        return Ok(());
    }
    if !rgba.len().is_multiple_of(4) {
        return Err(FormatError::Validation(
            "RGBA buffer length must be a multiple of 4".into(),
        ));
    }
    let lookups = build_proof_lookups(profile_bytes)?;
    let lut = match (proof_colors, gamut_warning) {
        (true, false) => &lookups.proof,
        (true, true) => &lookups.warning,
        (false, true) => &lookups.marked,
        (false, false) => return Ok(()),
    };
    for px in rgba.as_chunks_mut::<4>().0.iter_mut() {
        if px[3] == 0 {
            continue;
        }
        let mapped = sample_lut_trilinear(lut, lookups.dimension, px[0], px[1], px[2]);
        px[0] = mapped[0];
        px[1] = mapped[1];
        px[2] = mapped[2];
    }
    Ok(())
}

/// Encodes RGBA8 pixels to a 4-channel CMYK TIFF (`PhotometricInterpretation = 5`)
/// with embedded `ICCProfile` tag (`34675`) and DPI resolution tags.
pub fn encode_tiff_cmyk(
    rgba: &[u8],
    width: u32,
    height: u32,
    dpi: u16,
    profile_bytes: &[u8],
) -> Result<Vec<u8>, FormatError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| FormatError::Validation("TIFF dimensions overflow".into()))?;
    if rgba.len() != expected || width == 0 || height == 0 {
        return Err(FormatError::Validation(
            "RGBA buffer size does not match TIFF dimensions".into(),
        ));
    }
    let cmyk = rgba_to_cmyk(rgba, [255, 255, 255], profile_bytes)?;
    let mut out = Cursor::new(Vec::new());
    let mut tiff = TiffEncoder::new(&mut out)
        .map_err(|e| FormatError::InvalidFormat(format!("TIFF encoder init failed: {e}")))?;
    let mut img = tiff
        .new_image::<CMYK8>(width, height)
        .map_err(|e| FormatError::InvalidFormat(format!("TIFF CMYK image init failed: {e}")))?;
    img.resolution(
        ResolutionUnit::Inch,
        tiff::encoder::Rational {
            n: dpi.max(1) as u32,
            d: 1,
        },
    );
    img.encoder()
        .write_tag(Tag::IccProfile, profile_bytes)
        .map_err(|e| FormatError::InvalidFormat(format!("TIFF ICC tag write failed: {e}")))?;
    img.write_data(&cmyk)
        .map_err(|e| FormatError::InvalidFormat(format!("TIFF CMYK write failed: {e}")))?;
    Ok(out.into_inner())
}

/// Encodes RGBA8 pixels to a 4-channel Adobe APP14 CMYK JPEG with embedded APP2 `ICC_PROFILE`.
pub fn encode_jpeg_cmyk(
    rgba: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    profile_bytes: &[u8],
) -> Result<Vec<u8>, FormatError> {
    if width == 0 || height == 0 || width > u16::MAX as u32 || height > u16::MAX as u32 {
        return Err(FormatError::Validation(
            "JPEG dimensions must be in 1..=65535".into(),
        ));
    }
    let expected = (width as usize) * (height as usize) * 4;
    if rgba.len() != expected {
        return Err(FormatError::Validation(
            "RGBA buffer size does not match JPEG dimensions".into(),
        ));
    }
    let cmyk = rgba_to_cmyk(rgba, [255, 255, 255], profile_bytes)?;
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    enc.add_icc_profile(profile_bytes)
        .map_err(|e| FormatError::InvalidFormat(format!("JPEG ICC embed failed: {e}")))?;
    // `jpeg-encoder` expects Adobe-convention inverted CMYK (`255 - ink`) or direct CmykAsYcck;
    // `ColorType::Cmyk` writes Adobe APP14 (transform=0) with standard inverted CMYK channel sense.
    let adobe_cmyk: Vec<u8> = cmyk.iter().map(|&v| 255 - v).collect();
    enc.encode(
        &adobe_cmyk,
        width as u16,
        height as u16,
        jpeg_encoder::ColorType::Cmyk,
    )
    .map_err(|e| FormatError::InvalidFormat(format!("JPEG CMYK encode failed: {e}")))?;
    Ok(out)
}

/// Encodes RGBA8 pixels into a valid single-page PDF 1.4 document carrying a Flate-compressed
/// 4-channel CMYK image XObject with an embedded `/ICCBased` (`/N 4`, `/Alternate /DeviceCMYK`) color space.
pub fn encode_pdf_cmyk(
    rgba: &[u8],
    width: u32,
    height: u32,
    dpi: u16,
    profile_bytes: &[u8],
) -> Result<Vec<u8>, FormatError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| FormatError::Validation("PDF dimensions overflow".into()))?;
    if rgba.len() != expected || width == 0 || height == 0 {
        return Err(FormatError::Validation(
            "RGBA buffer size does not match PDF dimensions".into(),
        ));
    }
    let cmyk = rgba_to_cmyk(rgba, [255, 255, 255], profile_bytes)?;
    let dpi_f = dpi.max(1) as f64;
    let page_w = (width as f64) * 72.0 / dpi_f;
    let page_h = (height as f64) * 72.0 / dpi_f;

    let compress = |data: &[u8]| -> Result<Vec<u8>, FormatError> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data)?;
        Ok(enc.finish()?)
    };
    let icc_zlib = compress(profile_bytes)?;
    let img_zlib = compress(&cmyk)?;
    let content_stream = format!("q\n{page_w:.4} 0 0 {page_h:.4} 0 0 cm\n/Im0 Do\nQ\n");

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets: Vec<usize> = vec![0]; // obj 0 free entry

    let push_obj = |pdf: &mut Vec<u8>, offsets: &mut Vec<usize>, id: usize, body: &[u8]| {
        offsets.push(pdf.len());
        let header = format!("{id} 0 obj\n");
        pdf.extend_from_slice(header.as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    };

    // 1: Catalog
    push_obj(
        &mut pdf,
        &mut offsets,
        1,
        b"<< /Type /Catalog /Pages 2 0 R >>",
    );
    // 2: Pages
    push_obj(
        &mut pdf,
        &mut offsets,
        2,
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    );
    // 3: Page
    let page_dict = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.4} {page_h:.4}] /Resources << /XObject << /Im0 6 0 R >> >> /Contents 4 0 R >>"
    );
    push_obj(&mut pdf, &mut offsets, 3, page_dict.as_bytes());
    // 4: Contents
    let mut obj4 = format!("<< /Length {} >>\nstream\n", content_stream.len()).into_bytes();
    obj4.extend_from_slice(content_stream.as_bytes());
    obj4.extend_from_slice(b"endstream");
    push_obj(&mut pdf, &mut offsets, 4, &obj4);
    // 5: ICCBased ColorSpace stream (/N 4 /Alternate /DeviceCMYK)
    let mut obj5 = format!(
        "<< /N 4 /Alternate /DeviceCMYK /Filter /FlateDecode /Length {} >>\nstream\n",
        icc_zlib.len()
    )
    .into_bytes();
    obj5.extend_from_slice(&icc_zlib);
    obj5.extend_from_slice(b"\nendstream");
    push_obj(&mut pdf, &mut offsets, 5, &obj5);
    // 6: CMYK Image XObject
    let mut obj6 = format!(
        "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace [/ICCBased 5 0 R] /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
        img_zlib.len()
    )
    .into_bytes();
    obj6.extend_from_slice(&img_zlib);
    obj6.extend_from_slice(b"\nendstream");
    push_obj(&mut pdf, &mut offsets, 6, &obj6);

    let xref_offset = pdf.len();
    let xref_hdr = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len());
    pdf.extend_from_slice(xref_hdr.as_bytes());
    for &off in &offsets[1..] {
        let entry = format!("{off:010} 00000 n \n");
        pdf.extend_from_slice(entry.as_bytes());
    }
    let trailer = format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
        offsets.len()
    );
    pdf.extend_from_slice(trailer.as_bytes());
    Ok(pdf)
}
