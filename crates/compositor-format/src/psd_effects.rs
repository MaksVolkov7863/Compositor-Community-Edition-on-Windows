//! PSD Layer Effects (`lfx2` / `lmfx`) & Fill Opacity (`iOpa`) parser matching upstream `PSDEffects.swift`.

use crate::psd_descriptor::{extract_rgb01, parse_descriptor_at, DescValue, PsdDescriptor};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdShadowFx {
    pub enabled: bool,
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub opacity: f64,
    pub angle: f64,
    pub distance: f64,
    pub blur: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdGlowFx {
    pub enabled: bool,
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub opacity: f64,
    pub size: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdStrokeFx {
    pub enabled: bool,
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub opacity: f64,
    pub size: f64,
    pub position: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdColorOverlayFx {
    pub enabled: bool,
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub opacity: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsdLayerEffects {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drop_shadow: Option<PsdShadowFx>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner_shadow: Option<PsdShadowFx>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outer_glow: Option<PsdGlowFx>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner_glow: Option<PsdGlowFx>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<PsdStrokeFx>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_overlay: Option<PsdColorOverlayFx>,
}

fn color_or_default(d: &PsdDescriptor, fallback: [f64; 3]) -> [f64; 3] {
    d.get_object("Clr ")
        .and_then(extract_rgb01)
        .unwrap_or(fallback)
}

fn opacity01(d: &PsdDescriptor, fallback: f64) -> f64 {
    d.get_f64("Opct")
        .map(|v| (v / 100.0).clamp(0.0, 1.0))
        .unwrap_or(fallback)
}

fn parse_shadow(d: &PsdDescriptor) -> Option<PsdShadowFx> {
    if !d.get_bool("enab").unwrap_or(true) {
        return None;
    }
    let [red, green, blue] = color_or_default(d, [0.0, 0.0, 0.0]);
    Some(PsdShadowFx {
        enabled: true,
        red,
        green,
        blue,
        opacity: opacity01(d, 0.75),
        angle: d.get_f64("lagl").unwrap_or(120.0),
        distance: d.get_f64("Dstn").unwrap_or(5.0).max(0.0),
        blur: d.get_f64("blur").unwrap_or(5.0).max(0.0),
    })
}

fn parse_glow(d: &PsdDescriptor) -> Option<PsdGlowFx> {
    if !d.get_bool("enab").unwrap_or(true) {
        return None;
    }
    let [red, green, blue] = color_or_default(d, [1.0, 1.0, 0.75]);
    Some(PsdGlowFx {
        enabled: true,
        red,
        green,
        blue,
        opacity: opacity01(d, 0.75),
        size: d.get_f64("blur").unwrap_or(10.0).max(1.0),
    })
}

fn parse_stroke(d: &PsdDescriptor) -> Option<PsdStrokeFx> {
    if !d.get_bool("enab").unwrap_or(true) {
        return None;
    }
    let [red, green, blue] = color_or_default(d, [0.0, 0.0, 0.0]);
    let pos = match d.get_enum("Styl").unwrap_or("OutF") {
        "InsF" => "inside",
        "CtrF" => "center",
        _ => "outside",
    };
    Some(PsdStrokeFx {
        enabled: true,
        red,
        green,
        blue,
        opacity: opacity01(d, 1.0),
        size: d.get_f64("Sz  ").unwrap_or(3.0).max(1.0),
        position: pos.to_string(),
    })
}

fn parse_color_overlay(d: &PsdDescriptor) -> Option<PsdColorOverlayFx> {
    if !d.get_bool("enab").unwrap_or(true) {
        return None;
    }
    let [red, green, blue] = color_or_default(d, [1.0, 0.0, 0.0]);
    Some(PsdColorOverlayFx {
        enabled: true,
        red,
        green,
        blue,
        opacity: opacity01(d, 1.0),
    })
}

fn first_enabled_object<'a>(
    root: &'a PsdDescriptor,
    single: &str,
    multi: &str,
) -> Option<&'a PsdDescriptor> {
    if let Some(obj) = root.get_object(single) {
        if obj.get_bool("enab").unwrap_or(true) {
            return Some(obj);
        }
    }
    if let Some(list) = root.get_list(multi) {
        for item in list {
            if let DescValue::Object(obj) = item {
                if obj.get_bool("enab").unwrap_or(true) {
                    return Some(obj);
                }
            }
        }
    }
    None
}

/// Parses an `lfx2` or `lmfx` additional layer info block (`u32 obj_ver`, `u32 desc_ver == 16`, descriptor).
/// Returns `(Option<PsdLayerEffects>, conversion_notes)`.
pub fn parse_lfx2_block(buf: &[u8]) -> (Option<PsdLayerEffects>, Vec<String>) {
    let mut notes = Vec::new();
    if buf.len() < 12 {
        return (None, notes);
    }
    // `lfx2`/`lmfx` starts with `u32 version (= 0)` then `u32 descriptor_version (= 16)`
    let first = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let second = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let mut off = if first == 0 && second == 16 {
        8usize
    } else if first == 16 {
        4usize
    } else {
        return (None, notes);
    };

    let Some(root) = parse_descriptor_at(buf, &mut off, 0) else {
        return (None, notes);
    };

    if !root.get_bool("masterFXSwitch").unwrap_or(true) {
        return (None, notes);
    }

    let mut fx = PsdLayerEffects::default();
    if let Some(d) = first_enabled_object(&root, "DrSh", "dropShadowMulti") {
        fx.drop_shadow = parse_shadow(d);
    }
    if let Some(d) = first_enabled_object(&root, "IrSh", "innerShadowMulti") {
        fx.inner_shadow = parse_shadow(d);
    }
    if let Some(d) = root.get_object("OrGl") {
        fx.outer_glow = parse_glow(d);
    }
    if let Some(d) = root.get_object("IrGl") {
        fx.inner_glow = parse_glow(d);
    }
    if let Some(d) = first_enabled_object(&root, "FrFX", "frameFXMulti") {
        fx.stroke = parse_stroke(d);
    }
    if let Some(d) = first_enabled_object(&root, "SoFi", "solidFillMulti") {
        fx.color_overlay = parse_color_overlay(d);
    }

    // Record unsupported Photoshop effects for PSDConversionSheet
    for (key, label) in [
        ("ebbl", "Bevel & Emboss"),
        ("ChFX", "Satin"),
        ("GrFl", "Gradient Overlay"),
        ("patternFill", "Pattern Overlay"),
    ] {
        if let Some(obj) = root.get_object(key) {
            if obj.get_bool("enab").unwrap_or(false) {
                notes.push(format!(
                    "PSD layer effect '{label}' is not natively supported"
                ));
            }
        }
    }

    let any = fx.drop_shadow.is_some()
        || fx.inner_shadow.is_some()
        || fx.outer_glow.is_some()
        || fx.inner_glow.is_some()
        || fx.stroke.is_some()
        || fx.color_overlay.is_some();

    (if any { Some(fx) } else { None }, notes)
}
