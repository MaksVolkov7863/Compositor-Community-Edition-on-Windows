//! PSD Type Tool (`TySh`) & `EngineData` parser matching upstream `PSDText.swift`.

use crate::psd_descriptor::parse_descriptor_at;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdTextLayer {
    pub text: String,
    pub font_name: String,
    pub font_size: f64,
    pub color: String,
    pub alignment: String,
    pub tracking: f64,
    pub leading: Option<f64>,
    pub transform: [f64; 6],
    pub warped: bool,
}

fn read_u16_be(buf: &[u8], off: &mut usize) -> Option<u16> {
    let s: [u8; 2] = buf.get(*off..*off + 2)?.try_into().ok()?;
    *off += 2;
    Some(u16::from_be_bytes(s))
}

fn read_u32_be(buf: &[u8], off: &mut usize) -> Option<u32> {
    let s: [u8; 4] = buf.get(*off..*off + 4)?.try_into().ok()?;
    *off += 4;
    Some(u32::from_be_bytes(s))
}

fn read_f64_be(buf: &[u8], off: &mut usize) -> Option<f64> {
    let s: [u8; 8] = buf.get(*off..*off + 8)?.try_into().ok()?;
    *off += 8;
    Some(f64::from_be_bytes(s))
}

/// Decodes a PostScript/PDF literal string `(...)` from `EngineData` (handling UTF-16BE BOM `\xFE\xFF`).
fn extract_ps_string_after(haystack: &[u8], key: &[u8]) -> Option<String> {
    let pos = haystack.windows(key.len()).position(|w| w == key)?;
    let rest = &haystack[pos + key.len()..];
    let open = rest.iter().position(|&b| b == b'(')?;
    let mut i = open + 1;
    let mut raw = Vec::new();
    let mut depth = 1usize;
    while i < rest.len() {
        let b = rest[i];
        if b == b'\\' && i + 1 < rest.len() {
            raw.push(rest[i + 1]);
            i += 2;
            continue;
        }
        if b == b'(' {
            depth += 1;
            raw.push(b);
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                break;
            }
            raw.push(b);
        } else {
            raw.push(b);
        }
        i += 1;
    }
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let (chunks, _) = raw[2..].as_chunks::<2>();
        let units: Vec<u16> = chunks.iter().map(|c| u16::from_be_bytes(*c)).collect();
        return Some(String::from_utf16_lossy(&units));
    }
    Some(String::from_utf8_lossy(&raw).into_owned())
}

fn extract_ps_number_after(text: &str, key: &str) -> Option<f64> {
    let idx = text.find(key)?;
    let after = text[idx + key.len()..].trim_start();
    let token: String = after
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+')
        .collect();
    token.parse::<f64>().ok()
}

fn extract_ps_fill_color_hex(text: &str) -> Option<String> {
    let idx = text.find("/FillColor")?;
    let sub = &text[idx..];
    let v_idx = sub.find("/Values")?;
    let bracket = &sub[v_idx..];
    let open = bracket.find('[')?;
    let close = bracket[open + 1..].find(']')?;
    let nums: Vec<f64> = bracket[open + 1..open + 1 + close]
        .split_whitespace()
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    // EngineData FillColor Values are [alpha, r, g, b] in 0..1
    if nums.len() >= 4 {
        let r = (nums[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (nums[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (nums[3].clamp(0.0, 1.0) * 255.0).round() as u8;
        return Some(format!("#{r:02X}{g:02X}{b:02X}"));
    }
    None
}

/// Parses a `TySh` (Photoshop 6+ Type Tool Object Setting) block.
/// Returns `(Option<PsdTextLayer>, conversion_notes)`.
pub fn parse_tysh_block(buf: &[u8]) -> (Option<PsdTextLayer>, Vec<String>) {
    let mut notes = Vec::new();
    let mut off = 0usize;
    let Some(version) = read_u16_be(buf, &mut off) else {
        return (None, notes);
    };
    if version != 1 {
        return (None, notes);
    }
    let mut transform = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for slot in &mut transform {
        let Some(v) = read_f64_be(buf, &mut off) else {
            return (None, notes);
        };
        *slot = v;
    }

    // Text version (u16 == 50), descriptor version (u32 == 16), then text descriptor
    let Some(text_ver) = read_u16_be(buf, &mut off) else {
        return (None, notes);
    };
    let Some(desc_ver) = read_u32_be(buf, &mut off) else {
        return (None, notes);
    };
    if text_ver != 50 || desc_ver != 16 {
        return (None, notes);
    }
    let Some(text_desc) = parse_descriptor_at(buf, &mut off, 0) else {
        return (None, notes);
    };

    let raw_text = text_desc.get_text("Txt ").unwrap_or("").replace('\r', "\n");
    let text = raw_text.trim_end_matches('\n').to_string();

    let mut font_name = "Segoe UI".to_string();
    let mut font_size = 24.0;
    let mut color = "#000000".to_string();
    let mut alignment = "left".to_string();
    let mut tracking = 0.0;
    let mut leading = None;

    if let Some(engine_bytes) = text_desc.get_raw_data("EngineData") {
        if let Some(f) = extract_ps_string_after(engine_bytes, b"/Name") {
            let trimmed = f.trim();
            if !trimmed.is_empty() {
                font_name = trimmed.to_string();
            }
        }
        let engine_str = String::from_utf8_lossy(engine_bytes);
        if let Some(sz) = extract_ps_number_after(&engine_str, "/FontSize") {
            if sz > 0.1 {
                // Scale by Y component of transform matrix
                let scale_y = (transform[2].hypot(transform[3])).max(0.01);
                font_size = (sz * scale_y * 10.0).round() / 10.0;
            }
        }
        if let Some(hex) = extract_ps_fill_color_hex(&engine_str) {
            color = hex;
        }
        if let Some(tr) = extract_ps_number_after(&engine_str, "/Tracking") {
            tracking = tr;
        }
        if let Some(ld) = extract_ps_number_after(&engine_str, "/Leading") {
            if ld > 0.0 {
                leading = Some(ld);
            }
        }
        if let Some(just) = extract_ps_number_after(&engine_str, "/Justification") {
            alignment = match just.round() as i32 {
                1 => "right",
                2 => "center",
                _ => "left",
            }
            .to_string();
        }
    }

    // Optional Warp section right after text descriptor: u16 warp_ver (= 1), u32 desc_ver (= 16), descriptor
    let mut warped = false;
    if off + 6 <= buf.len() {
        let mut woff = off;
        if let (Some(1), Some(16)) = (read_u16_be(buf, &mut woff), read_u32_be(buf, &mut woff)) {
            if let Some(warp_desc) = parse_descriptor_at(buf, &mut woff, 0) {
                if let Some(style) = warp_desc.get_enum("warpStyle") {
                    if style != "warpNone" {
                        warped = true;
                        notes.push(format!(
                            "Warped PSD text ('{style}') kept as raster pixels for visual fidelity"
                        ));
                    }
                }
            }
        }
    }

    (
        Some(PsdTextLayer {
            text,
            font_name,
            font_size,
            color,
            alignment,
            tracking,
            leading,
            transform,
            warped,
        }),
        notes,
    )
}
