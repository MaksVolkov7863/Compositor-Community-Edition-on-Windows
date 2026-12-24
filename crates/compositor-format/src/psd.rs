use crate::comp::FormatError;
use crate::psd_effects::{parse_lfx2_block, PsdLayerEffects};
use crate::psd_text::{parse_tysh_block, PsdTextLayer};
use crate::psd_vector::{
    parse_gdfl_block, parse_soco_block, parse_vmsk_block, PsdFillLayer, PsdVectorMask,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PsdBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PsdLevelsRange {
    pub black: u16,
    pub white: u16,
    #[serde(rename = "outputBlack")]
    pub output_black: u16,
    #[serde(rename = "outputWhite")]
    pub output_white: u16,
    pub gamma: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PsdAdjustment {
    #[serde(rename = "levels")]
    Levels { ranges: Vec<PsdLevelsRange> },
    #[serde(rename = "hueSaturation")]
    HueSaturation {
        colorize: bool,
        master_hue: i16,
        master_saturation: i16,
        master_lightness: i16,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PsdLayer {
    pub name: String,
    pub bounds: PsdBounds,
    pub blend_key: String,
    pub blend_mode: String,
    pub opacity: f64,
    pub is_visible: bool,
    pub clipping: bool,
    pub adjustment: Option<PsdAdjustment>,
    #[serde(default)]
    pub artboard_rect: Option<PsdBounds>,
    #[serde(default)]
    pub section_divider: Option<u32>,
    #[serde(default)]
    pub parent_group_index: Option<usize>,
    #[serde(default)]
    pub is_group: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_opacity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<PsdLayerEffects>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<PsdTextLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vector_mask: Option<PsdVectorMask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_layer: Option<PsdFillLayer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversion_notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PsdArtboard {
    pub name: String,
    pub bounds: PsdBounds,
    pub layer_indices: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PsdDocument {
    pub version: u16,
    pub is_psb: bool,
    pub channels: u16,
    pub width: u32,
    pub height: u32,
    pub depth: u16,
    pub color_mode: u16,
    pub resolution: u16,
    pub layers: Vec<PsdLayer>,
    pub image_data_offset: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icc_profile: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmyk_profile_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PsdComposite {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn read_u16_be(buf: &[u8], off: usize) -> Result<u16, FormatError> {
    let slice: [u8; 2] = buf
        .get(off..off + 2)
        .ok_or_else(|| FormatError::InvalidFormat("Unexpected EOF reading u16".into()))?
        .try_into()
        .unwrap();
    Ok(u16::from_be_bytes(slice))
}

fn read_i16_be(buf: &[u8], off: usize) -> Result<i16, FormatError> {
    let slice: [u8; 2] = buf
        .get(off..off + 2)
        .ok_or_else(|| FormatError::InvalidFormat("Unexpected EOF reading i16".into()))?
        .try_into()
        .unwrap();
    Ok(i16::from_be_bytes(slice))
}

fn read_u32_be(buf: &[u8], off: usize) -> Result<u32, FormatError> {
    let slice: [u8; 4] = buf
        .get(off..off + 4)
        .ok_or_else(|| FormatError::InvalidFormat("Unexpected EOF reading u32".into()))?
        .try_into()
        .unwrap();
    Ok(u32::from_be_bytes(slice))
}

fn read_i32_be(buf: &[u8], off: usize) -> Result<i32, FormatError> {
    let slice: [u8; 4] = buf
        .get(off..off + 4)
        .ok_or_else(|| FormatError::InvalidFormat("Unexpected EOF reading i32".into()))?
        .try_into()
        .unwrap();
    Ok(i32::from_be_bytes(slice))
}

fn read_u64_be(buf: &[u8], off: usize) -> Result<u64, FormatError> {
    let slice: [u8; 8] = buf
        .get(off..off + 8)
        .ok_or_else(|| FormatError::InvalidFormat("Unexpected EOF reading u64".into()))?
        .try_into()
        .unwrap();
    Ok(u64::from_be_bytes(slice))
}

fn map_blend_key(key: &str) -> &'static str {
    match key {
        "mul " => "Multiply",
        "scrn" => "Screen",
        "over" => "Overlay",
        "dark" => "Darken",
        "lite" => "Lighten",
        "div " => "Color Dodge",
        "idiv" => "Color Burn",
        "diff" => "Difference",
        "smud" => "Exclusion",
        "sLit" => "Soft Light",
        "hLit" => "Hard Light",
        "colr" => "Color",
        "lum " => "Luminosity",
        "hue " => "Hue",
        "sat " => "Saturation",
        _ => "Normal",
    }
}

fn blend_mode_to_key(mode: &str) -> [u8; 4] {
    match mode {
        "Multiply" => *b"mul ",
        "Screen" => *b"scrn",
        "Overlay" => *b"over",
        "Darken" => *b"dark",
        "Lighten" => *b"lite",
        "Color Dodge" => *b"div ",
        "Color Burn" => *b"idiv",
        "Difference" => *b"diff",
        "Exclusion" => *b"smud",
        "Soft Light" => *b"sLit",
        "Hard Light" => *b"hLit",
        "Color" => *b"colr",
        "Luminosity" => *b"lum ",
        "Hue" => *b"hue ",
        "Saturation" => *b"sat ",
        _ => *b"norm",
    }
}

fn parse_levels_adj(buf: &[u8]) -> Option<PsdAdjustment> {
    if buf.len() < 20 {
        return None;
    }
    let mut ranges = Vec::with_capacity(4);
    let mut off = 0;
    for _ in 0..4 {
        if off + 10 > buf.len() {
            break;
        }
        let black = read_u16_be(buf, off).ok()?;
        let white = read_u16_be(buf, off + 2).ok()?;
        let output_black = read_u16_be(buf, off + 4).ok()?;
        let output_white = read_u16_be(buf, off + 6).ok()?;
        let raw_gamma = read_u16_be(buf, off + 8).ok()? as f64 / 100.0;
        let gamma = if raw_gamma == 0.0 { 1.0 } else { raw_gamma };
        ranges.push(PsdLevelsRange {
            black,
            white,
            output_black,
            output_white,
            gamma,
        });
        off += 10;
    }
    Some(PsdAdjustment::Levels { ranges })
}

fn parse_hue_adj(buf: &[u8]) -> Option<PsdAdjustment> {
    if buf.len() < 12 {
        return None;
    }
    let colorize = buf[2] == 1;
    let master_hue = read_i16_be(buf, 6).ok()?;
    let master_saturation = read_i16_be(buf, 8).ok()?;
    let master_lightness = read_i16_be(buf, 10).ok()?;
    Some(PsdAdjustment::HueSaturation {
        colorize,
        master_hue,
        master_saturation,
        master_lightness,
    })
}

fn parse_luni_name(buf: &[u8]) -> Option<String> {
    if buf.len() < 4 {
        return None;
    }
    let count = read_u32_be(buf, 0).ok()? as usize;
    let byte_len = count.checked_mul(2)?;
    if 4 + byte_len > buf.len() {
        return None;
    }
    let units: Vec<u16> = buf[4..4 + byte_len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    let s = String::from_utf16_lossy(&units);
    let trimmed = s.trim_end_matches('\0');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_desc_unicode_string(buf: &[u8], off: &mut usize) -> Option<String> {
    let count = read_u32_be(buf, *off).ok()? as usize;
    *off = off.checked_add(4)?;
    let byte_len = count.checked_mul(2)?;
    let slice = buf.get(*off..off.checked_add(byte_len)?)?;
    *off += byte_len;
    let units: Vec<u16> = slice
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    Some(
        String::from_utf16_lossy(&units)
            .trim_end_matches('\0')
            .to_string(),
    )
}

fn read_desc_key(buf: &[u8], off: &mut usize) -> Option<String> {
    let raw_len = read_u32_be(buf, *off).ok()? as usize;
    *off = off.checked_add(4)?;
    let len = if raw_len == 0 { 4 } else { raw_len };
    let slice = buf.get(*off..off.checked_add(len)?)?;
    *off += len;
    Some(String::from_utf8_lossy(slice).to_string())
}

fn read_f64_be(buf: &[u8], off: &mut usize) -> Option<f64> {
    let slice: [u8; 8] = buf.get(*off..off.checked_add(8)?)?.try_into().ok()?;
    *off += 8;
    Some(f64::from_be_bytes(slice))
}

fn skip_desc_value(buf: &[u8], off: &mut usize, os_type: &[u8]) -> Option<()> {
    match os_type {
        b"Objc" | b"GlbO" => {
            let _ = read_desc_unicode_string(buf, off)?;
            let _ = read_desc_key(buf, off)?;
            let count = read_u32_be(buf, *off).ok()? as usize;
            *off = off.checked_add(4)?;
            for _ in 0..count {
                let _ = read_desc_key(buf, off)?;
                let t = buf.get(*off..off.checked_add(4)?)?;
                *off += 4;
                skip_desc_value(buf, off, t)?;
            }
            Some(())
        }
        b"VlLs" => {
            let count = read_u32_be(buf, *off).ok()? as usize;
            *off = off.checked_add(4)?;
            for _ in 0..count {
                let t = buf.get(*off..off.checked_add(4)?)?;
                *off += 4;
                skip_desc_value(buf, off, t)?;
            }
            Some(())
        }
        b"doub" => {
            *off = off.checked_add(8)?;
            (buf.len() >= *off).then_some(())
        }
        b"UntF" => {
            *off = off.checked_add(12)?;
            (buf.len() >= *off).then_some(())
        }
        b"TEXT" => {
            let _ = read_desc_unicode_string(buf, off)?;
            Some(())
        }
        b"enum" => {
            let _ = read_desc_key(buf, off)?;
            let _ = read_desc_key(buf, off)?;
            Some(())
        }
        b"long" | b"comp" => {
            *off = off.checked_add(4)?;
            (buf.len() >= *off).then_some(())
        }
        b"bool" => {
            *off = off.checked_add(1)?;
            (buf.len() >= *off).then_some(())
        }
        b"tdta" => {
            let len = read_u32_be(buf, *off).ok()? as usize;
            *off = off.checked_add(4)?.checked_add(len)?;
            (buf.len() >= *off).then_some(())
        }
        _ => None,
    }
}

fn parse_float_rect_descriptor(buf: &[u8], off: &mut usize) -> Option<PsdBounds> {
    let _ = read_desc_unicode_string(buf, off)?;
    let _ = read_desc_key(buf, off)?;
    let count = read_u32_be(buf, *off).ok()? as usize;
    *off = off.checked_add(4)?;
    let (mut top, mut left, mut bottom, mut right) = (None, None, None, None);
    for _ in 0..count {
        let key = read_desc_key(buf, off)?;
        let os_type = buf.get(*off..off.checked_add(4)?)?;
        *off += 4;
        if os_type == b"doub" {
            let val = read_f64_be(buf, off)?;
            match key.as_str() {
                "Top " => top = Some(val),
                "Left" => left = Some(val),
                "Btom" => bottom = Some(val),
                "Rght" => right = Some(val),
                _ => {}
            }
        } else {
            skip_desc_value(buf, off, os_type)?;
        }
    }
    let (t, l, b, r) = (top?, left?, bottom?, right?);
    let x = l.round() as i32;
    let y = t.round() as i32;
    let width = (r - l).round().max(0.0) as u32;
    let height = (b - t).round().max(0.0) as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some(PsdBounds {
        x,
        y,
        width,
        height,
    })
}

/// Parses a Photoshop `artb` / `artd` versioned descriptor block into an artboard rectangle.
pub fn parse_artboard_block(buf: &[u8]) -> Option<PsdBounds> {
    if buf.len() < 16 {
        return None;
    }
    let version = read_u32_be(buf, 0).ok()?;
    if version != 16 {
        return None;
    }
    let mut off = 4usize;
    let _ = read_desc_unicode_string(buf, &mut off)?;
    let _ = read_desc_key(buf, &mut off)?;
    let item_count = read_u32_be(buf, off).ok()? as usize;
    off = off.checked_add(4)?;
    for _ in 0..item_count {
        let key = read_desc_key(buf, &mut off)?;
        let os_type = buf.get(off..off.checked_add(4)?)?;
        off += 4;
        if key == "artboardRect" && (os_type == b"Objc" || os_type == b"GlbO") {
            return parse_float_rect_descriptor(buf, &mut off);
        }
        skip_desc_value(buf, &mut off, os_type)?;
    }
    None
}

fn is_psb_8byte_ali_key(key: &[u8]) -> bool {
    matches!(
        key,
        b"LMsk"
            | b"Lr16"
            | b"Lr32"
            | b"Layr"
            | b"Mt16"
            | b"Mt32"
            | b"Mtrn"
            | b"Alph"
            | b"FMsk"
            | b"lnk2"
            | b"FEid"
            | b"FXid"
            | b"PxSD"
    )
}

impl PsdDocument {
    /// Returns the artboards defined in this PSD (in file order, bottom-to-top),
    /// or `None` when the file has no artboards.
    pub fn artboards(&self) -> Option<Vec<PsdArtboard>> {
        let mut board_indices: Vec<usize> = Vec::new();
        for (idx, layer) in self.layers.iter().enumerate() {
            if layer.artboard_rect.is_some() {
                board_indices.push(idx);
            }
        }
        if board_indices.is_empty() {
            return None;
        }

        let mut boards: Vec<PsdArtboard> = board_indices
            .iter()
            .map(|&idx| PsdArtboard {
                name: self.layers[idx].name.clone(),
                bounds: self.layers[idx].artboard_rect.clone().unwrap(),
                layer_indices: Vec::new(),
            })
            .collect();

        for (idx, layer) in self.layers.iter().enumerate() {
            // Skip group headers and bounding section dividers; keep real content layers.
            if layer.is_group || layer.section_divider == Some(3) || layer.artboard_rect.is_some() {
                continue;
            }
            // Walk ancestor chain to see if this layer sits inside an artboard group.
            let mut cur = layer.parent_group_index;
            let mut hops = 0;
            while let Some(parent_idx) = cur {
                if hops > 64 {
                    break;
                }
                hops += 1;
                if let Some(pos) = board_indices.iter().position(|&b| b == parent_idx) {
                    boards[pos].layer_indices.push(idx);
                    break;
                }
                cur = self
                    .layers
                    .get(parent_idx)
                    .and_then(|p| p.parent_group_index);
            }
        }

        Some(boards)
    }
}

/// Parses an 8BPS Photoshop document (PSD v1 or PSB v2), matching `PSDReader.read` in JS.
pub fn read_psd(buf: &[u8]) -> Result<PsdDocument, FormatError> {
    if buf.len() < 26 {
        return Err(FormatError::InvalidFormat(
            "PSD file too small for header".into(),
        ));
    }
    if &buf[0..4] != b"8BPS" {
        return Err(FormatError::InvalidFormat(
            "Invalid PSD signature (expected 8BPS)".into(),
        ));
    }

    let version = read_u16_be(buf, 4)?;
    if version != 1 && version != 2 {
        return Err(FormatError::UnsupportedVersion(version as u32));
    }
    let is_psb = version == 2;
    let channels = read_u16_be(buf, 12)?;
    let height = read_u32_be(buf, 14)?;
    let width = read_u32_be(buf, 18)?;
    let depth = read_u16_be(buf, 22)?;
    let color_mode = read_u16_be(buf, 24)?;

    let mut offset = 26usize;

    // Color Mode Data Section
    let color_mode_len = read_u32_be(buf, offset)? as usize;
    offset = offset.saturating_add(4 + color_mode_len);

    // Image Resources Section
    let mut resolution = 72u16;
    let mut icc_profile: Option<Vec<u8>> = None;
    if offset + 4 <= buf.len() {
        let res_len = read_u32_be(buf, offset)? as usize;
        offset += 4;
        let res_end = offset.saturating_add(res_len).min(buf.len());
        while offset + 12 <= res_end {
            if &buf[offset..offset + 4] != b"8BIM" {
                break;
            }
            let res_id = read_u16_be(buf, offset + 4)?;
            offset += 6;
            let name_len = buf[offset] as usize;
            offset += 1 + name_len;
            if !(name_len + 1).is_multiple_of(2) {
                offset += 1;
            }
            if offset + 4 > res_end {
                break;
            }
            let data_size = read_u32_be(buf, offset)? as usize;
            offset += 4;
            if res_id == 0x03ED && data_size >= 4 && offset + 2 <= res_end {
                resolution = read_u16_be(buf, offset)?;
            } else if res_id == 0x040F && data_size > 0 && offset + data_size <= res_end {
                icc_profile = Some(buf[offset..offset + data_size].to_vec());
            }
            offset = offset.saturating_add(data_size);
            if !data_size.is_multiple_of(2) {
                offset += 1;
            }
        }
        offset = res_end;
    }

    // Layer and Mask Information Section
    let mut layers = Vec::new();
    let len_size = if is_psb { 8 } else { 4 };
    if offset + len_size <= buf.len() {
        let section_len = if is_psb {
            read_u64_be(buf, offset)? as usize
        } else {
            read_u32_be(buf, offset)? as usize
        };
        offset += len_size;
        let section_end = offset.saturating_add(section_len).min(buf.len());

        if section_len >= len_size && offset + len_size <= section_end {
            let layer_info_len = if is_psb {
                read_u64_be(buf, offset)? as usize
            } else {
                read_u32_be(buf, offset)? as usize
            };
            offset += len_size;

            if layer_info_len > 0 && offset + 2 <= section_end {
                let layer_count = read_i16_be(buf, offset)?.unsigned_abs() as usize;
                offset += 2;

                for i in 0..layer_count {
                    if offset + 34 > section_end {
                        break;
                    }
                    let top = read_i32_be(buf, offset)?;
                    let left = read_i32_be(buf, offset + 4)?;
                    let bottom = read_i32_be(buf, offset + 8)?;
                    let right = read_i32_be(buf, offset + 12)?;
                    let num_channels = read_u16_be(buf, offset + 16)? as usize;
                    offset += 18;

                    let chan_entry_size = 2 + len_size;
                    offset = offset.saturating_add(num_channels * chan_entry_size);
                    if offset + 16 > section_end {
                        break;
                    }

                    let blend_key =
                        String::from_utf8_lossy(&buf[offset + 4..offset + 8]).to_string();
                    let opacity = (buf[offset + 8] as f64 / 255.0).clamp(0.0, 1.0);
                    let clipping = buf[offset + 9] == 1;
                    let flags = buf[offset + 10];
                    let is_visible = (flags & 2) == 0;
                    offset += 12;

                    let extra_len = read_u32_be(buf, offset)? as usize;
                    offset += 4;
                    let extra_end = offset.saturating_add(extra_len).min(section_end);

                    // Layer mask data + blending ranges
                    if offset + 4 <= extra_end {
                        let mask_len = read_u32_be(buf, offset)? as usize;
                        offset = offset.saturating_add(4 + mask_len).min(extra_end);
                    }
                    if offset + 4 <= extra_end {
                        let blend_range_len = read_u32_be(buf, offset)? as usize;
                        offset = offset.saturating_add(4 + blend_range_len).min(extra_end);
                    }

                    // Pascal string layer name padded to 4 bytes
                    let mut name = format!("Layer {}", i + 1);
                    if offset < extra_end {
                        let name_len = buf[offset] as usize;
                        offset += 1;
                        if name_len > 0 && offset + name_len <= extra_end {
                            name = String::from_utf8_lossy(&buf[offset..offset + name_len])
                                .to_string();
                            offset += name_len;
                        }
                        let padded = (name_len + 1) % 4;
                        if padded != 0 {
                            offset = offset.saturating_add(4 - padded).min(extra_end);
                        }
                    }

                    // Additional layer info (adjustments, Unicode names, group dividers, artboards,
                    // layer effects lfx2/lmfx, fill opacity iOpa, type TySh, vector vmsk/SoCo/GdFl)
                    let mut adjustment = None;
                    let mut artboard_rect = None;
                    let mut section_divider = None;
                    let mut fill_opacity = None;
                    let mut effects = None;
                    let mut text = None;
                    let mut vector_mask = None;
                    let mut fill_layer = None;
                    let mut conversion_notes: Vec<String> = Vec::new();
                    while offset + 12 <= extra_end {
                        let sig = &buf[offset..offset + 4];
                        if sig != b"8BIM" && sig != b"8B64" {
                            break;
                        }
                        let adj_key = &buf[offset + 4..offset + 8];
                        let use_u64 = is_psb && is_psb_8byte_ali_key(adj_key);
                        let adj_len = if use_u64 {
                            if offset + 16 > extra_end {
                                break;
                            }
                            let v = read_u64_be(buf, offset + 8)? as usize;
                            offset += 16;
                            v
                        } else {
                            let v = read_u32_be(buf, offset + 8)? as usize;
                            offset += 12;
                            v
                        };
                        if offset + adj_len > extra_end {
                            break;
                        }
                        let adj_data = &buf[offset..offset + adj_len];
                        if adj_key == b"levl" {
                            adjustment = parse_levels_adj(adj_data);
                        } else if adj_key == b"hue2" || adj_key == b"hue " {
                            adjustment = parse_hue_adj(adj_data);
                        } else if adj_key == b"luni" {
                            if let Some(u) = parse_luni_name(adj_data) {
                                name = u;
                            }
                        } else if adj_key == b"lsct" || adj_key == b"lsdk" {
                            if adj_data.len() >= 4 {
                                section_divider = read_u32_be(adj_data, 0).ok();
                            }
                        } else if adj_key == b"artb" || adj_key == b"artd" {
                            artboard_rect = parse_artboard_block(adj_data);
                        } else if adj_key == b"iOpa" && !adj_data.is_empty() {
                            fill_opacity = Some(f64::from(adj_data[0]) / 255.0);
                        } else if adj_key == b"lfx2" || adj_key == b"lmfx" {
                            let (fx, notes) = parse_lfx2_block(adj_data);
                            if fx.is_some() {
                                effects = fx;
                            }
                            conversion_notes.extend(notes);
                        } else if adj_key == b"TySh" {
                            let (parsed_text, notes) = parse_tysh_block(adj_data);
                            if parsed_text.is_some() {
                                text = parsed_text;
                            }
                            conversion_notes.extend(notes);
                        } else if adj_key == b"vmsk" || adj_key == b"vsms" {
                            if let Some(vm) = parse_vmsk_block(adj_data, width, height) {
                                vector_mask = Some(vm);
                            }
                        } else if adj_key == b"SoCo" {
                            fill_layer = parse_soco_block(adj_data);
                        } else if adj_key == b"GdFl" {
                            fill_layer = parse_gdfl_block(adj_data);
                        } else if adj_key == b"PtFl" {
                            conversion_notes.push("Pattern Fill layer rasterized".to_string());
                        }
                        offset += adj_len;
                        if !adj_len.is_multiple_of(2) && offset < extra_end {
                            offset += 1;
                        }
                    }

                    offset = extra_end;

                    let bounds = PsdBounds {
                        x: left,
                        y: top,
                        width: right.saturating_sub(left).max(0) as u32,
                        height: bottom.saturating_sub(top).max(0) as u32,
                    };
                    let is_group = matches!(section_divider, Some(1) | Some(2));

                    layers.push(PsdLayer {
                        name,
                        bounds,
                        blend_mode: map_blend_key(&blend_key).to_string(),
                        blend_key,
                        opacity,
                        is_visible,
                        clipping,
                        adjustment,
                        artboard_rect,
                        section_divider,
                        parent_group_index: None,
                        is_group,
                        fill_opacity,
                        effects,
                        text,
                        vector_mask,
                        fill_layer,
                        conversion_notes,
                    });
                }
            }
        }
        offset = section_end;
    }

    // Resolve group parent hierarchy (PSD stores layers bottom-to-top: divider=3 closes,
    // header=1/2 opens when traversing top-to-bottom).
    let mut group_stack: Vec<usize> = Vec::new();
    for idx in (0..layers.len()).rev() {
        match layers[idx].section_divider {
            Some(1) | Some(2) => {
                layers[idx].parent_group_index = group_stack.last().copied();
                group_stack.push(idx);
            }
            Some(3) => {
                layers[idx].parent_group_index = group_stack.last().copied();
                group_stack.pop();
            }
            _ => {
                layers[idx].parent_group_index = group_stack.last().copied();
            }
        }
    }

    let cmyk_profile_name = if color_mode == 4 {
        icc_profile
            .as_deref()
            .and_then(crate::cmyk::profile_description)
            .or_else(|| Some(crate::cmyk::BUILTIN_CMYK_PROFILE_NAME.to_string()))
    } else {
        None
    };

    Ok(PsdDocument {
        version,
        is_psb,
        channels,
        width,
        height,
        depth,
        color_mode,
        resolution,
        layers,
        image_data_offset: offset,
        icc_profile,
        cmyk_profile_name,
    })
}

/// Decodes the flattened Image Data section of an 8-bit RGB, Grayscale, or CMYK PSD/PSB to RGBA8.
pub fn decode_psd_composite(buf: &[u8]) -> Result<PsdComposite, FormatError> {
    let doc = read_psd(buf)?;
    if doc.depth != 8 {
        return Err(FormatError::InvalidFormat(format!(
            "Unsupported PSD bit depth: {}",
            doc.depth
        )));
    }
    if doc.color_mode != 3 && doc.color_mode != 1 && doc.color_mode != 4 {
        return Err(FormatError::InvalidFormat(format!(
            "Unsupported PSD color mode: {}",
            doc.color_mode
        )));
    }

    let mut offset = doc.image_data_offset;
    if offset + 2 > buf.len() {
        return Err(FormatError::InvalidFormat(
            "PSD has no composite image data".into(),
        ));
    }
    let compression = read_u16_be(buf, offset)?;
    offset += 2;

    let width = doc.width as usize;
    let height = doc.height as usize;
    let channels = doc.channels as usize;
    let plane_size = width
        .checked_mul(height)
        .ok_or_else(|| FormatError::Validation("PSD image size overflow".into()))?;

    let mut planes: Vec<Vec<u8>> = Vec::with_capacity(channels);

    match compression {
        0 => {
            for _ in 0..channels {
                let end = offset
                    .checked_add(plane_size)
                    .ok_or_else(|| FormatError::InvalidFormat("Truncated raw PSD data".into()))?;
                let slice = buf
                    .get(offset..end)
                    .ok_or_else(|| FormatError::InvalidFormat("Truncated raw PSD plane".into()))?;
                planes.push(slice.to_vec());
                offset = end;
            }
        }
        1 => {
            // RLE PackBits
            let count_size = if doc.is_psb { 4 } else { 2 };
            let total_rows = channels
                .checked_mul(height)
                .ok_or_else(|| FormatError::Validation("PSD row count overflow".into()))?;
            let mut counts = Vec::with_capacity(total_rows);
            for _ in 0..total_rows {
                let c = if doc.is_psb {
                    read_u32_be(buf, offset)? as usize
                } else {
                    read_u16_be(buf, offset)? as usize
                };
                counts.push(c);
                offset += count_size;
            }

            for c in 0..channels {
                let mut plane = vec![0u8; plane_size];
                for row in 0..height {
                    let row_bytes = counts[c * height + row];
                    let end = offset.saturating_add(row_bytes).min(buf.len());
                    let base = row * width;
                    let mut x = 0usize;
                    while offset < end && x < width {
                        let n = buf[offset] as i8;
                        offset += 1;
                        if n >= 0 {
                            let run = (n as usize) + 1;
                            for _ in 0..run {
                                if offset >= end || x >= width {
                                    break;
                                }
                                plane[base + x] = buf[offset];
                                offset += 1;
                                x += 1;
                            }
                        } else if n != -128 {
                            if offset >= end {
                                break;
                            }
                            let val = buf[offset];
                            offset += 1;
                            let run = (1 - (n as i32)) as usize;
                            for _ in 0..run {
                                if x >= width {
                                    break;
                                }
                                plane[base + x] = val;
                                x += 1;
                            }
                        }
                    }
                    offset = end;
                }
                planes.push(plane);
            }
        }
        other => {
            return Err(FormatError::InvalidFormat(format!(
                "Unsupported PSD compression: {other}"
            )));
        }
    }

    let rgba = if doc.color_mode == 4 {
        if channels < 4 {
            return Err(FormatError::InvalidFormat(
                "CMYK PSD requires at least 4 channels".into(),
            ));
        }
        // Photoshop stores CMYK channels inverted (0 = 100% ink, 255 = 0% ink).
        let mut cmyk = vec![0u8; plane_size * 4];
        for (i, px) in cmyk.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = 255 - planes[0][i];
            px[1] = 255 - planes[1][i];
            px[2] = 255 - planes[2][i];
            px[3] = 255 - planes[3][i];
        }
        let alpha = (channels > 4).then(|| planes[4].as_slice());
        let prof: &[u8] = match doc.icc_profile.as_deref() {
            Some(p) => p,
            None => crate::cmyk::builtin_generic_cmyk_profile_bytes(),
        };
        crate::cmyk::cmyk_to_rgba(&cmyk, alpha, prof)?
    } else {
        let gray = doc.color_mode == 1;
        let alpha_idx = if gray {
            (channels > 1).then_some(1)
        } else {
            (channels > 3).then_some(3)
        };

        let mut out = vec![0u8; plane_size * 4];
        for (i, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = planes[0][i];
            px[1] = if gray { planes[0][i] } else { planes[1][i] };
            px[2] = if gray { planes[0][i] } else { planes[2][i] };
            px[3] = match alpha_idx {
                Some(idx) => planes[idx][i],
                None => 255,
            };
        }
        out
    };

    Ok(PsdComposite {
        width: doc.width,
        height: doc.height,
        rgba,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedPsdLayer {
    pub meta: PsdLayer,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedPsdDocument {
    pub doc: PsdDocument,
    pub layers: Vec<DecodedPsdLayer>,
    pub artboards: Vec<PsdArtboard>,
}

/// Decodes a single PSD/PSB channel payload (Raw compression=0 or PackBits RLE compression=1).
fn decode_channel_plane(
    buf: &[u8],
    width: usize,
    height: usize,
    is_psb: bool,
) -> Result<Vec<u8>, FormatError> {
    let plane_size = width
        .checked_mul(height)
        .ok_or_else(|| FormatError::Validation("PSD layer size overflow".into()))?;
    if plane_size == 0 {
        return Ok(Vec::new());
    }
    if buf.len() < 2 {
        return Err(FormatError::InvalidFormat(
            "Truncated PSD layer channel header".into(),
        ));
    }
    let compression = read_u16_be(buf, 0)?;
    let mut off = 2usize;

    match compression {
        0 => {
            let end = off + plane_size;
            let slice = buf
                .get(off..end)
                .ok_or_else(|| FormatError::InvalidFormat("Truncated raw layer channel".into()))?;
            Ok(slice.to_vec())
        }
        1 => {
            let count_size = if is_psb { 4 } else { 2 };
            let mut counts = Vec::with_capacity(height);
            for _ in 0..height {
                let c = if is_psb {
                    read_u32_be(buf, off)? as usize
                } else {
                    read_u16_be(buf, off)? as usize
                };
                counts.push(c);
                off += count_size;
            }
            let mut plane = vec![0u8; plane_size];
            for (row, &row_bytes) in counts.iter().enumerate() {
                let end = off.saturating_add(row_bytes).min(buf.len());
                let base = row * width;
                let mut x = 0usize;
                while off < end && x < width {
                    let n = buf[off] as i8;
                    off += 1;
                    if n >= 0 {
                        let run = (n as usize) + 1;
                        for _ in 0..run {
                            if off >= end || x >= width {
                                break;
                            }
                            plane[base + x] = buf[off];
                            off += 1;
                            x += 1;
                        }
                    } else if n != -128 {
                        if off >= end {
                            break;
                        }
                        let val = buf[off];
                        off += 1;
                        let run = (1 - (n as i32)) as usize;
                        for _ in 0..run {
                            if x >= width {
                                break;
                            }
                            plane[base + x] = val;
                            x += 1;
                        }
                    }
                }
                off = end;
            }
            Ok(plane)
        }
        other => Err(FormatError::InvalidFormat(format!(
            "Unsupported PSD layer channel compression: {other}"
        ))),
    }
}

/// Parses an 8-bit RGB, Grayscale, or CMYK PSD/PSB and decodes every individual layer's RGBA8 pixel buffer.
pub fn decode_psd_layers(buf: &[u8]) -> Result<DecodedPsdDocument, FormatError> {
    let doc = read_psd(buf)?;
    if doc.depth != 8 {
        return Err(FormatError::InvalidFormat(format!(
            "Unsupported PSD bit depth: {}",
            doc.depth
        )));
    }
    if doc.color_mode != 3 && doc.color_mode != 1 && doc.color_mode != 4 {
        return Err(FormatError::InvalidFormat(format!(
            "Unsupported PSD color mode: {}",
            doc.color_mode
        )));
    }

    // Re-walk the Layer Info section to collect exact per-layer channel descriptors & pixel data offset.
    let mut offset = 26usize;
    let color_mode_len = read_u32_be(buf, offset)? as usize;
    offset = offset.saturating_add(4 + color_mode_len);
    if offset + 4 <= buf.len() {
        let res_len = read_u32_be(buf, offset)? as usize;
        offset = offset.saturating_add(4 + res_len).min(buf.len());
    }

    let len_size = if doc.is_psb { 8 } else { 4 };
    if offset + len_size * 2 > buf.len() {
        let artboards = doc.artboards().unwrap_or_default();
        return Ok(DecodedPsdDocument {
            doc,
            layers: Vec::new(),
            artboards,
        });
    }
    let section_len = if doc.is_psb {
        read_u64_be(buf, offset)? as usize
    } else {
        read_u32_be(buf, offset)? as usize
    };
    offset += len_size;
    let section_end = offset.saturating_add(section_len).min(buf.len());

    let layer_info_len = if doc.is_psb {
        read_u64_be(buf, offset)? as usize
    } else {
        read_u32_be(buf, offset)? as usize
    };
    offset += len_size;

    if layer_info_len == 0 || offset + 2 > section_end {
        let artboards = doc.artboards().unwrap_or_default();
        return Ok(DecodedPsdDocument {
            doc,
            layers: Vec::new(),
            artboards,
        });
    }

    let layer_count = read_i16_be(buf, offset)?.unsigned_abs() as usize;
    offset += 2;

    let mut layer_channels: Vec<Vec<(i16, usize)>> = Vec::with_capacity(layer_count);
    for _ in 0..layer_count {
        if offset + 34 > section_end {
            break;
        }
        let num_channels = read_u16_be(buf, offset + 16)? as usize;
        offset += 18;
        let mut chans = Vec::with_capacity(num_channels);
        for _ in 0..num_channels {
            if offset + 2 + len_size > section_end {
                break;
            }
            let chan_id = read_i16_be(buf, offset)?;
            let chan_len = if doc.is_psb {
                read_u64_be(buf, offset + 2)? as usize
            } else {
                read_u32_be(buf, offset + 2)? as usize
            };
            chans.push((chan_id, chan_len));
            offset += 2 + len_size;
        }
        layer_channels.push(chans);
        // Skip blend mode (12 bytes) + extra data
        offset = offset.saturating_add(12).min(section_end);
        if offset + 4 <= section_end {
            let extra_len = read_u32_be(buf, offset)? as usize;
            offset = offset.saturating_add(4 + extra_len).min(section_end);
        }
    }

    let mut decoded_layers = Vec::with_capacity(doc.layers.len());
    let is_gray = doc.color_mode == 1;
    let is_cmyk = doc.color_mode == 4;

    for (meta, chans) in doc.layers.iter().zip(layer_channels.iter()) {
        let lw = meta.bounds.width as usize;
        let lh = meta.bounds.height as usize;
        let plane_size = lw * lh;
        let mut c0_plane: Option<Vec<u8>> = None;
        let mut c1_plane: Option<Vec<u8>> = None;
        let mut c2_plane: Option<Vec<u8>> = None;
        let mut c3_plane: Option<Vec<u8>> = None;
        let mut a_plane: Option<Vec<u8>> = None;

        for &(chan_id, chan_len) in chans {
            let end = offset.saturating_add(chan_len).min(section_end);
            let slice = &buf[offset..end];
            offset = end;

            if plane_size == 0 {
                continue;
            }
            if matches!(chan_id, -1..=3) {
                if let Ok(plane) = decode_channel_plane(slice, lw, lh, doc.is_psb) {
                    match chan_id {
                        -1 => a_plane = Some(plane),
                        0 => c0_plane = Some(plane),
                        1 => c1_plane = Some(plane),
                        2 => c2_plane = Some(plane),
                        3 => c3_plane = Some(plane),
                        _ => {}
                    }
                }
            }
        }

        let rgba = if plane_size == 0 {
            Vec::new()
        } else if is_cmyk {
            // Photoshop stores CMYK layer channels inverted (0 = 100% ink, 255 = 0% ink).
            let mut cmyk = vec![0u8; plane_size * 4];
            for (i, px) in cmyk.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px[0] = 255 - c0_plane.as_ref().map_or(255, |p| p[i]);
                px[1] = 255 - c1_plane.as_ref().map_or(255, |p| p[i]);
                px[2] = 255 - c2_plane.as_ref().map_or(255, |p| p[i]);
                px[3] = 255 - c3_plane.as_ref().map_or(255, |p| p[i]);
            }
            let prof: &[u8] = match doc.icc_profile.as_deref() {
                Some(p) => p,
                None => crate::cmyk::builtin_generic_cmyk_profile_bytes(),
            };
            crate::cmyk::cmyk_to_rgba(&cmyk, a_plane.as_deref(), prof)?
        } else {
            let mut out = vec![0u8; plane_size * 4];
            for (i, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let r = c0_plane.as_ref().map_or(0, |p| p[i]);
                let g = if is_gray {
                    r
                } else {
                    c1_plane.as_ref().map_or(0, |p| p[i])
                };
                let b = if is_gray {
                    r
                } else {
                    c2_plane.as_ref().map_or(0, |p| p[i])
                };
                let a = a_plane.as_ref().map_or(255, |p| p[i]);
                px[0] = r;
                px[1] = g;
                px[2] = b;
                px[3] = a;
            }
            out
        };

        decoded_layers.push(DecodedPsdLayer {
            meta: meta.clone(),
            rgba,
        });
    }

    let artboards = doc.artboards().unwrap_or_default();
    Ok(DecodedPsdDocument {
        doc,
        layers: decoded_layers,
        artboards,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct PsdExportLayer {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub opacity: f64,
    pub blend_mode: String,
    pub visible: bool,
    pub clipping: bool,
    pub rgba: Vec<u8>,
    pub mask_alpha: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PsdExportDocument {
    pub width: u32,
    pub height: u32,
    pub resolution: u16,
    pub layers: Vec<PsdExportLayer>,
    pub composite_rgba: Vec<u8>,
}

fn packbits_encode_row(row: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(row.len() + 4);
    let mut i = 0;
    while i < row.len() {
        // Check for repeat run of length >= 3
        let mut run = 1;
        while i + run < row.len() && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((1i32 - run as i32) as i8 as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        // Literal run up to 128 bytes, stopping before a repeat run of >= 3
        let start = i;
        let mut lit = 0;
        while i < row.len() && lit < 128 {
            if i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2] {
                break;
            }
            i += 1;
            lit += 1;
        }
        out.push((lit - 1) as u8);
        out.extend_from_slice(&row[start..start + lit]);
    }
    out
}

fn encode_channel_rle_or_raw(plane: &[u8], width: usize, height: usize) -> Vec<u8> {
    if width == 0 || height == 0 {
        return vec![0, 0]; // Raw empty channel
    }
    let mut rle_rows: Vec<Vec<u8>> = Vec::with_capacity(height);
    let mut rle_total = 2 + height * 2;
    for y in 0..height {
        let encoded = packbits_encode_row(&plane[y * width..(y + 1) * width]);
        rle_total += encoded.len();
        rle_rows.push(encoded);
    }
    if rle_total < 2 + plane.len() {
        let mut out = Vec::with_capacity(rle_total);
        out.extend_from_slice(&1u16.to_be_bytes());
        for r in &rle_rows {
            out.extend_from_slice(&(r.len() as u16).to_be_bytes());
        }
        for r in rle_rows {
            out.extend_from_slice(&r);
        }
        out
    } else {
        let mut out = Vec::with_capacity(2 + plane.len());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(plane);
        out
    }
}

/// Encodes a multi-layer document into an Adobe Photoshop PSD v1 (`8BPS`) binary file
/// with individual RGBA layers, blend modes, opacity, visibility, clipping, optional
/// raster masks, Unicode layer names (`luni`), DPI resource, and flattened composite preview.
pub fn encode_psd_layers(doc: &PsdExportDocument) -> Result<Vec<u8>, FormatError> {
    if doc.width == 0 || doc.height == 0 || doc.width > 30000 || doc.height > 30000 {
        return Err(FormatError::Validation(
            "PSD v1 dimensions must be within 1..=30000".into(),
        ));
    }
    let comp_expected = (doc.width as usize)
        .checked_mul(doc.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| FormatError::Validation("PSD composite size overflow".into()))?;
    if doc.composite_rgba.len() != comp_expected {
        return Err(FormatError::Validation(
            "PSD composite RGBA length mismatch".into(),
        ));
    }
    if doc.layers.len() > i16::MAX as usize {
        return Err(FormatError::Validation("Too many PSD layers".into()));
    }

    let mut out = Vec::new();

    // 1. File Header (26 bytes)
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes()); // PSD v1
    out.extend_from_slice(&[0u8; 6]);
    out.extend_from_slice(&4u16.to_be_bytes()); // 4 channels: R, G, B, A
    out.extend_from_slice(&doc.height.to_be_bytes());
    out.extend_from_slice(&doc.width.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes()); // 8-bit per channel
    out.extend_from_slice(&3u16.to_be_bytes()); // RGB color mode

    // 2. Color Mode Data Section (empty for RGB)
    out.extend_from_slice(&0u32.to_be_bytes());

    // 3. Image Resources Section (0x03ED ResolutionInfo)
    let mut resources = Vec::new();
    resources.extend_from_slice(b"8BIM");
    resources.extend_from_slice(&0x03EDu16.to_be_bytes());
    resources.extend_from_slice(&0u16.to_be_bytes()); // empty Pascal string padded to even
    let dpi = doc.resolution.max(1);
    let mut res_data = Vec::with_capacity(16);
    res_data.extend_from_slice(&dpi.to_be_bytes()); // hRes integer
    res_data.extend_from_slice(&0u16.to_be_bytes()); // hRes frac
    res_data.extend_from_slice(&1u16.to_be_bytes()); // hResUnit = pixels/inch
    res_data.extend_from_slice(&1u16.to_be_bytes()); // widthUnit = inches
    res_data.extend_from_slice(&dpi.to_be_bytes()); // vRes integer
    res_data.extend_from_slice(&0u16.to_be_bytes()); // vRes frac
    res_data.extend_from_slice(&1u16.to_be_bytes()); // vResUnit = pixels/inch
    res_data.extend_from_slice(&1u16.to_be_bytes()); // heightUnit = inches
    resources.extend_from_slice(&(res_data.len() as u32).to_be_bytes());
    resources.extend_from_slice(&res_data);
    out.extend_from_slice(&(resources.len() as u32).to_be_bytes());
    out.extend_from_slice(&resources);

    // 4. Layer and Mask Information Section
    let mut layer_info = Vec::new();
    if !doc.layers.is_empty() {
        // Negative layer count indicates first alpha channel in merged data contains transparency.
        layer_info.extend_from_slice(&(-(doc.layers.len() as i16)).to_be_bytes());

        // Pre-encode per-layer channel data so we know exact lengths for the headers.
        let mut all_layer_channels: Vec<Vec<(i16, Vec<u8>)>> = Vec::with_capacity(doc.layers.len());
        for layer in &doc.layers {
            let lw = layer.width as usize;
            let lh = layer.height as usize;
            let px_count = lw
                .checked_mul(lh)
                .ok_or_else(|| FormatError::Validation("PSD layer size overflow".into()))?;
            if layer.rgba.len() != px_count * 4 {
                return Err(FormatError::Validation(format!(
                    "PSD layer '{}' RGBA length mismatch",
                    layer.name
                )));
            }
            let mut r = vec![0u8; px_count];
            let mut g = vec![0u8; px_count];
            let mut b = vec![0u8; px_count];
            let mut a = vec![0u8; px_count];
            for i in 0..px_count {
                let j = i * 4;
                r[i] = layer.rgba[j];
                g[i] = layer.rgba[j + 1];
                b[i] = layer.rgba[j + 2];
                a[i] = layer.rgba[j + 3];
            }
            let mut chans = vec![
                (-1i16, encode_channel_rle_or_raw(&a, lw, lh)),
                (0i16, encode_channel_rle_or_raw(&r, lw, lh)),
                (1i16, encode_channel_rle_or_raw(&g, lw, lh)),
                (2i16, encode_channel_rle_or_raw(&b, lw, lh)),
            ];
            if let Some(mask) = &layer.mask_alpha {
                if mask.len() != px_count {
                    return Err(FormatError::Validation(format!(
                        "PSD layer '{}' mask length mismatch",
                        layer.name
                    )));
                }
                chans.push((-2i16, encode_channel_rle_or_raw(mask, lw, lh)));
            }
            all_layer_channels.push(chans);
        }

        // Write Layer Records
        for (layer, chans) in doc.layers.iter().zip(&all_layer_channels) {
            let top = layer.y;
            let left = layer.x;
            let bottom = layer.y.saturating_add(layer.height as i32);
            let right = layer.x.saturating_add(layer.width as i32);
            layer_info.extend_from_slice(&top.to_be_bytes());
            layer_info.extend_from_slice(&left.to_be_bytes());
            layer_info.extend_from_slice(&bottom.to_be_bytes());
            layer_info.extend_from_slice(&right.to_be_bytes());
            layer_info.extend_from_slice(&(chans.len() as u16).to_be_bytes());
            for (chan_id, data) in chans {
                layer_info.extend_from_slice(&chan_id.to_be_bytes());
                layer_info.extend_from_slice(&(data.len() as u32).to_be_bytes());
            }
            layer_info.extend_from_slice(b"8BIM");
            layer_info.extend_from_slice(&blend_mode_to_key(&layer.blend_mode));
            let opacity = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            let clipping = u8::from(layer.clipping);
            let flags = if layer.visible { 0x00u8 } else { 0x02u8 };
            layer_info.push(opacity);
            layer_info.push(clipping);
            layer_info.push(flags);
            layer_info.push(0u8); // filler

            // Extra data: mask data + blending ranges + Pascal name + luni Unicode name
            let mut extra = Vec::new();
            if layer.mask_alpha.is_some() {
                extra.extend_from_slice(&20u32.to_be_bytes());
                extra.extend_from_slice(&top.to_be_bytes());
                extra.extend_from_slice(&left.to_be_bytes());
                extra.extend_from_slice(&bottom.to_be_bytes());
                extra.extend_from_slice(&right.to_be_bytes());
                extra.push(255u8); // default color: white (reveal)
                extra.push(0u8); // flags
                extra.extend_from_slice(&0u16.to_be_bytes()); // padding
            } else {
                extra.extend_from_slice(&0u32.to_be_bytes());
            }
            // Blending ranges (empty)
            extra.extend_from_slice(&0u32.to_be_bytes());

            // Pascal string name padded to multiple of 4
            let ascii_name: Vec<u8> = layer
                .name
                .bytes()
                .take(255)
                .map(|b| if b.is_ascii() { b } else { b'?' })
                .collect();
            extra.push(ascii_name.len() as u8);
            extra.extend_from_slice(&ascii_name);
            let pascal_total = 1 + ascii_name.len();
            let pad4 = (4 - (pascal_total % 4)) % 4;
            extra.extend(std::iter::repeat_n(0u8, pad4));

            // Additional Layer Info: `luni` Unicode layer name (UTF-16BE)
            let utf16: Vec<u16> = layer.name.encode_utf16().collect();
            let mut luni = Vec::with_capacity(4 + utf16.len() * 2);
            luni.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
            for unit in utf16 {
                luni.extend_from_slice(&unit.to_be_bytes());
            }
            while !luni.len().is_multiple_of(4) {
                luni.push(0);
            }
            extra.extend_from_slice(b"8BIMluni");
            extra.extend_from_slice(&(luni.len() as u32).to_be_bytes());
            extra.extend_from_slice(&luni);

            layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
            layer_info.extend_from_slice(&extra);
        }

        // Write Channel Image Data
        for chans in &all_layer_channels {
            for (_, data) in chans {
                layer_info.extend_from_slice(data);
            }
        }
        if !layer_info.len().is_multiple_of(2) {
            layer_info.push(0);
        }
    }

    let mut layer_and_mask = Vec::new();
    layer_and_mask.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
    layer_and_mask.extend_from_slice(&layer_info);
    layer_and_mask.extend_from_slice(&0u32.to_be_bytes()); // Global layer mask info
    out.extend_from_slice(&(layer_and_mask.len() as u32).to_be_bytes());
    out.extend_from_slice(&layer_and_mask);

    // 5. Image Data Section (merged composite RGBA planar RLE)
    let w = doc.width as usize;
    let h = doc.height as usize;
    let total_px = w * h;
    let mut r_plane = vec![0u8; total_px];
    let mut g_plane = vec![0u8; total_px];
    let mut b_plane = vec![0u8; total_px];
    let mut a_plane = vec![0u8; total_px];
    for i in 0..total_px {
        let j = i * 4;
        r_plane[i] = doc.composite_rgba[j];
        g_plane[i] = doc.composite_rgba[j + 1];
        b_plane[i] = doc.composite_rgba[j + 2];
        a_plane[i] = doc.composite_rgba[j + 3];
    }
    out.extend_from_slice(&0u16.to_be_bytes()); // Raw planar composite (fast & universally compatible)
    out.extend_from_slice(&r_plane);
    out.extend_from_slice(&g_plane);
    out.extend_from_slice(&b_plane);
    out.extend_from_slice(&a_plane);

    Ok(out)
}
