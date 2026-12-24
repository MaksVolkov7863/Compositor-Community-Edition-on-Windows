//! PSD Vector Mask (`vmsk` / `vsms`) & Fill Layers (`SoCo` / `GdFl`) parser
//! matching upstream `PSDVector.swift`.

use crate::psd_descriptor::{extract_rgb01, parse_versioned_descriptor};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdBezierKnot {
    pub in_x: f64,
    pub in_y: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
    pub out_x: f64,
    pub out_y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdVectorSubpath {
    pub closed: bool,
    pub knots: Vec<PsdBezierKnot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdVectorMask {
    pub disabled: bool,
    pub inverted: bool,
    pub subpaths: Vec<PsdVectorSubpath>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PsdFillLayer {
    SolidColor {
        red: f64,
        green: f64,
        blue: f64,
        hex: String,
    },
    Gradient {
        angle: f64,
        style: String,
    },
}

/// Converts Photoshop signed 8.24 fixed-point path coordinate (`i32`) to normalized `0..1` float.
#[inline]
fn fixed_8_24(bytes: &[u8]) -> f64 {
    let raw = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    f64::from(raw) / 16_777_216.0
}

/// Parses a `vmsk` / `vsms` vector mask block (8-byte header + 26-byte Photoshop path records).
/// Coordinates are scaled into document pixel space using `(doc_width, doc_height)`.
pub fn parse_vmsk_block(buf: &[u8], doc_width: u32, doc_height: u32) -> Option<PsdVectorMask> {
    if buf.len() < 8 {
        return None;
    }
    let version = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if version != 3 {
        return None;
    }
    let flags = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let inverted = (flags & 1) != 0;
    let disabled = (flags & 4) != 0;

    let wf = f64::from(doc_width.max(1));
    let hf = f64::from(doc_height.max(1));

    let mut subpaths: Vec<PsdVectorSubpath> = Vec::new();
    let mut current: Option<PsdVectorSubpath> = None;

    let mut off = 8usize;
    while off + 26 <= buf.len() {
        let rec = &buf[off..off + 26];
        off += 26;
        let selector = u16::from_be_bytes([rec[0], rec[1]]);
        match selector {
            // Closed (0) or Open (3) subpath length record
            0 | 3 => {
                if let Some(sp) = current.take() {
                    if !sp.knots.is_empty() {
                        subpaths.push(sp);
                    }
                }
                current = Some(PsdVectorSubpath {
                    closed: selector == 0,
                    knots: Vec::new(),
                });
            }
            // Bezier knot records (closed: 1,2; open: 4,5). Photoshop stores (Y, X) pairs!
            1 | 2 | 4 | 5 => {
                let in_y = fixed_8_24(&rec[2..6]) * hf;
                let in_x = fixed_8_24(&rec[6..10]) * wf;
                let anchor_y = fixed_8_24(&rec[10..14]) * hf;
                let anchor_x = fixed_8_24(&rec[14..18]) * wf;
                let out_y = fixed_8_24(&rec[18..22]) * hf;
                let out_x = fixed_8_24(&rec[22..26]) * wf;
                let knot = PsdBezierKnot {
                    in_x,
                    in_y,
                    anchor_x,
                    anchor_y,
                    out_x,
                    out_y,
                };
                if let Some(sp) = current.as_mut() {
                    sp.knots.push(knot);
                } else {
                    current = Some(PsdVectorSubpath {
                        closed: selector <= 2,
                        knots: vec![knot],
                    });
                }
            }
            _ => {}
        }
    }
    if let Some(sp) = current {
        if !sp.knots.is_empty() {
            subpaths.push(sp);
        }
    }

    if subpaths.is_empty() {
        return None;
    }

    Some(PsdVectorMask {
        disabled,
        inverted,
        subpaths,
    })
}

/// Parses a `SoCo` (Solid Color Fill) additional layer info descriptor.
pub fn parse_soco_block(buf: &[u8]) -> Option<PsdFillLayer> {
    let desc = parse_versioned_descriptor(buf)?;
    let [red, green, blue] = desc.get_object("Clr ").and_then(extract_rgb01)?;
    let r = (red * 255.0).round() as u8;
    let g = (green * 255.0).round() as u8;
    let b = (blue * 255.0).round() as u8;
    Some(PsdFillLayer::SolidColor {
        red,
        green,
        blue,
        hex: format!("#{r:02X}{g:02X}{b:02X}"),
    })
}

/// Parses a `GdFl` (Gradient Fill) additional layer info descriptor.
pub fn parse_gdfl_block(buf: &[u8]) -> Option<PsdFillLayer> {
    let desc = parse_versioned_descriptor(buf)?;
    let angle = desc.get_f64("Angl").unwrap_or(90.0);
    let style = match desc.get_enum("Type").unwrap_or("Lnr ") {
        "Rdl " => "radial",
        "Angl" => "angle",
        "Rflc" => "reflected",
        "Dmnd" => "diamond",
        _ => "linear",
    };
    Some(PsdFillLayer::Gradient {
        angle,
        style: style.to_string(),
    })
}
