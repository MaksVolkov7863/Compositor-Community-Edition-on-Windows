//! Cross-platform system font enumeration powered by `fontdb` (DirectWrite/GDI on Windows,
//! fontconfig on Linux, CoreText on macOS) for `FontMenuFaces` parity.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontFaceInfo {
    pub postscript_name: String,
    pub family: String,
    pub style: String,
    pub weight: u16,
    pub italic: bool,
}

fn style_label(weight: u16, style: fontdb::Style) -> String {
    let weight_name = match weight {
        0..=150 => "Thin",
        151..=250 => "ExtraLight",
        251..=350 => "Light",
        351..=450 => "Regular",
        451..=550 => "Medium",
        551..=650 => "SemiBold",
        651..=750 => "Bold",
        751..=850 => "ExtraBold",
        _ => "Black",
    };
    let slant = match style {
        fontdb::Style::Normal => "",
        fontdb::Style::Italic => "Italic",
        fontdb::Style::Oblique => "Oblique",
    };
    match (weight_name, slant) {
        ("Regular", "") => "Regular".to_string(),
        ("Regular", s) => s.to_string(),
        (w, "") => w.to_string(),
        (w, s) => format!("{w} {s}"),
    }
}

fn fallback_postscript_name(family: &str, style: &str) -> String {
    let clean_family: String = family.chars().filter(|c| !c.is_whitespace()).collect();
    if style.is_empty() || style == "Regular" {
        clean_family
    } else {
        let clean_style: String = style.chars().filter(|c| !c.is_whitespace()).collect();
        format!("{clean_family}-{clean_style}")
    }
}

pub fn load_system_fonts() -> Vec<FontFaceInfo> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();

    let mut by_ps: BTreeMap<String, FontFaceInfo> = BTreeMap::new();
    for face in db.faces() {
        let family = face
            .families
            .first()
            .map(|(name, _)| name.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| face.post_script_name.trim().to_string());
        if family.is_empty() {
            continue;
        }
        let weight = face.weight.0;
        let italic = matches!(face.style, fontdb::Style::Italic | fontdb::Style::Oblique);
        let style = style_label(weight, face.style);
        let postscript_name = {
            let ps = face.post_script_name.trim();
            if ps.is_empty() {
                fallback_postscript_name(&family, &style)
            } else {
                ps.to_string()
            }
        };
        if postscript_name.is_empty() {
            continue;
        }
        by_ps
            .entry(postscript_name.clone())
            .or_insert(FontFaceInfo {
                postscript_name,
                family,
                style,
                weight,
                italic,
            });
    }

    by_ps.into_values().collect()
}

pub fn cached_system_fonts() -> &'static [FontFaceInfo] {
    static CACHE: OnceLock<Vec<FontFaceInfo>> = OnceLock::new();
    CACHE.get_or_init(load_system_fonts).as_slice()
}

#[tauri::command]
pub fn list_system_fonts() -> Vec<FontFaceInfo> {
    cached_system_fonts().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_label_and_fallback_postscript_name_format_cleanly() {
        assert_eq!(style_label(400, fontdb::Style::Normal), "Regular");
        assert_eq!(style_label(700, fontdb::Style::Normal), "Bold");
        assert_eq!(style_label(400, fontdb::Style::Italic), "Italic");
        assert_eq!(style_label(700, fontdb::Style::Italic), "Bold Italic");
        assert_eq!(
            fallback_postscript_name("Segoe UI", "Bold Italic"),
            "SegoeUI-BoldItalic"
        );
        assert_eq!(fallback_postscript_name("Arial", "Regular"), "Arial");
    }

    #[test]
    fn list_system_fonts_returns_sorted_unique_faces() {
        let faces = list_system_fonts();
        // Verify sorted and deduplicated by postscript_name on any host OS.
        for pair in faces.windows(2) {
            assert!(
                pair[0].postscript_name < pair[1].postscript_name,
                "Expected strict ascending order: {} vs {}",
                pair[0].postscript_name,
                pair[1].postscript_name
            );
        }
        #[cfg(target_os = "windows")]
        assert!(
            !faces.is_empty(),
            "Windows host must enumerate installed DirectWrite/GDI system fonts"
        );
    }
}
