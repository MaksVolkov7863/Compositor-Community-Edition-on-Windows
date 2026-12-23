use crate::comp::FormatError;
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

                    // Additional layer info (adjustments)
                    let mut adjustment = None;
                    while offset + 12 <= extra_end {
                        if &buf[offset..offset + 4] != b"8BIM" {
                            break;
                        }
                        let adj_key = &buf[offset + 4..offset + 8];
                        let adj_len = read_u32_be(buf, offset + 8)? as usize;
                        offset += 12;
                        if offset + adj_len > extra_end {
                            break;
                        }
                        let adj_data = &buf[offset..offset + adj_len];
                        if adj_key == b"levl" {
                            adjustment = parse_levels_adj(adj_data);
                        } else if adj_key == b"hue2" || adj_key == b"hue " {
                            adjustment = parse_hue_adj(adj_data);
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

                    layers.push(PsdLayer {
                        name,
                        bounds,
                        blend_mode: map_blend_key(&blend_key).to_string(),
                        blend_key,
                        opacity,
                        is_visible,
                        clipping,
                        adjustment,
                    });
                }
            }
        }
        offset = section_end;
    }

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
    })
}

/// Decodes the flattened Image Data section of an 8-bit RGB or Grayscale PSD/PSB to RGBA8.
pub fn decode_psd_composite(buf: &[u8]) -> Result<PsdComposite, FormatError> {
    let doc = read_psd(buf)?;
    if doc.depth != 8 {
        return Err(FormatError::InvalidFormat(format!(
            "Unsupported PSD bit depth: {}",
            doc.depth
        )));
    }
    if doc.color_mode != 3 && doc.color_mode != 1 {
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

    let gray = doc.color_mode == 1;
    let alpha_idx = if gray {
        (channels > 1).then_some(1)
    } else {
        (channels > 3).then_some(3)
    };

    let mut rgba = vec![0u8; plane_size * 4];
    for i in 0..plane_size {
        let j = i * 4;
        rgba[j] = planes[0][i];
        rgba[j + 1] = if gray { planes[0][i] } else { planes[1][i] };
        rgba[j + 2] = if gray { planes[0][i] } else { planes[2][i] };
        rgba[j + 3] = match alpha_idx {
            Some(idx) => planes[idx][i],
            None => 255,
        };
    }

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

/// Parses an 8-bit RGB/Grayscale PSD/PSB and decodes every individual layer's RGBA8 pixel buffer.
pub fn decode_psd_layers(buf: &[u8]) -> Result<DecodedPsdDocument, FormatError> {
    let doc = read_psd(buf)?;
    if doc.depth != 8 {
        return Err(FormatError::InvalidFormat(format!(
            "Unsupported PSD bit depth: {}",
            doc.depth
        )));
    }
    if doc.color_mode != 3 && doc.color_mode != 1 {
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
        return Ok(DecodedPsdDocument {
            doc,
            layers: Vec::new(),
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
        return Ok(DecodedPsdDocument {
            doc,
            layers: Vec::new(),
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

    for (meta, chans) in doc.layers.iter().zip(layer_channels.iter()) {
        let lw = meta.bounds.width as usize;
        let lh = meta.bounds.height as usize;
        let plane_size = lw * lh;
        let mut r_plane: Option<Vec<u8>> = None;
        let mut g_plane: Option<Vec<u8>> = None;
        let mut b_plane: Option<Vec<u8>> = None;
        let mut a_plane: Option<Vec<u8>> = None;

        for &(chan_id, chan_len) in chans {
            let end = offset.saturating_add(chan_len).min(section_end);
            let slice = &buf[offset..end];
            offset = end;

            if plane_size == 0 {
                continue;
            }
            if matches!(chan_id, -1..=2) {
                if let Ok(plane) = decode_channel_plane(slice, lw, lh, doc.is_psb) {
                    match chan_id {
                        -1 => a_plane = Some(plane),
                        0 => r_plane = Some(plane),
                        1 => g_plane = Some(plane),
                        2 => b_plane = Some(plane),
                        _ => {}
                    }
                }
            }
        }

        let mut rgba = vec![0u8; plane_size * 4];
        if plane_size > 0 {
            for i in 0..plane_size {
                let j = i * 4;
                let r = r_plane.as_ref().map_or(0, |p| p[i]);
                let g = if is_gray {
                    r
                } else {
                    g_plane.as_ref().map_or(0, |p| p[i])
                };
                let b = if is_gray {
                    r
                } else {
                    b_plane.as_ref().map_or(0, |p| p[i])
                };
                let a = a_plane.as_ref().map_or(255, |p| p[i]);
                rgba[j] = r;
                rgba[j + 1] = g;
                rgba[j + 2] = b;
                rgba[j + 3] = a;
            }
        }

        decoded_layers.push(DecodedPsdLayer {
            meta: meta.clone(),
            rgba,
        });
    }

    Ok(DecodedPsdDocument {
        doc,
        layers: decoded_layers,
    })
}
