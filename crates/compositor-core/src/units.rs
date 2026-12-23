use serde::{Deserialize, Serialize};

pub const MAX_CANVAS_SIDE: u32 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DocumentUnits {
    #[default]
    Pixels,
    Inches,
    Centimeters,
    Millimeters,
}

impl DocumentUnits {
    pub fn parse(unit: &str) -> Self {
        match unit.trim().to_ascii_lowercase().as_str() {
            "inches" | "in" => Self::Inches,
            "millimeters" | "mm" => Self::Millimeters,
            "centimeters" | "cm" => Self::Centimeters,
            _ => Self::Pixels,
        }
    }
}

pub struct UnitConverter {
    pub dpi: f64,
}

impl UnitConverter {
    pub fn new(dpi: f64) -> Self {
        Self {
            dpi: if dpi <= 0.0 || !dpi.is_finite() {
                72.0
            } else {
                dpi
            },
        }
    }

    pub fn to_pixels(&self, value: f64, units: DocumentUnits) -> f64 {
        match units {
            DocumentUnits::Pixels => value,
            DocumentUnits::Inches => value * self.dpi,
            DocumentUnits::Centimeters => (value / 2.54) * self.dpi,
            DocumentUnits::Millimeters => (value / 25.4) * self.dpi,
        }
    }

    pub fn from_pixels(&self, pixels: f64, target: DocumentUnits) -> f64 {
        match target {
            DocumentUnits::Pixels => pixels,
            DocumentUnits::Inches => pixels / self.dpi,
            DocumentUnits::Centimeters => (pixels / self.dpi) * 2.54,
            DocumentUnits::Millimeters => (pixels / self.dpi) * 25.4,
        }
    }

    /// Parses user text input to validated canvas pixels (1..=30000), matching `unitToPixels` in JS.
    pub fn parse_to_pixels(&self, raw_value: &str, units: DocumentUnits) -> Option<u32> {
        let normalized = raw_value.trim().replace(',', ".");
        let num: f64 = normalized.parse().ok()?;
        if !num.is_finite() || num <= 0.0 {
            return None;
        }
        if units == DocumentUnits::Pixels && (raw_value.contains('.') || raw_value.contains(',')) {
            return None;
        }
        let px = self.to_pixels(num, units).round();
        if px < 1.0 || px > MAX_CANVAS_SIDE as f64 {
            return None;
        }
        Some(px as u32)
    }

    /// Formats pixels to compact unit text, matching `pixelsToUnitText` in JS.
    pub fn format_pixels(&self, pixels: f64, target: DocumentUnits) -> String {
        if target == DocumentUnits::Pixels {
            return (pixels.round() as i64).to_string();
        }
        let val = self.from_pixels(pixels, target);
        let s = format!("{val:.2}");
        if let Some(stripped) = s.strip_suffix(".00") {
            stripped.to_string()
        } else if s.ends_with('0') && s.contains('.') {
            s[..s.len() - 1].to_string()
        } else {
            s
        }
    }
}
