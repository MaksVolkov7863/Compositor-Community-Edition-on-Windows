use crate::color::Color;
use crate::geometry::Rect;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub type LayerId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    #[serde(rename = "Color Dodge")]
    ColorDodge,
    #[serde(rename = "Color Burn")]
    ColorBurn,
    Difference,
    #[serde(rename = "Soft Light")]
    SoftLight,
    #[serde(rename = "Hard Light")]
    HardLight,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub fn from_name(name: &str) -> Self {
        match name.trim() {
            "Multiply" => Self::Multiply,
            "Screen" => Self::Screen,
            "Overlay" => Self::Overlay,
            "Darken" => Self::Darken,
            "Lighten" => Self::Lighten,
            "Color Dodge" | "ColorDodge" => Self::ColorDodge,
            "Color Burn" | "ColorBurn" => Self::ColorBurn,
            "Difference" => Self::Difference,
            "Soft Light" | "SoftLight" => Self::SoftLight,
            "Hard Light" | "HardLight" => Self::HardLight,
            "Exclusion" => Self::Exclusion,
            "Hue" => Self::Hue,
            "Saturation" => Self::Saturation,
            "Color" => Self::Color,
            "Luminosity" => Self::Luminosity,
            _ => Self::Normal,
        }
    }

    pub fn as_name(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Overlay => "Overlay",
            Self::Darken => "Darken",
            Self::Lighten => "Lighten",
            Self::ColorDodge => "Color Dodge",
            Self::ColorBurn => "Color Burn",
            Self::Difference => "Difference",
            Self::SoftLight => "Soft Light",
            Self::HardLight => "Hard Light",
            Self::Exclusion => "Exclusion",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Color => "Color",
            Self::Luminosity => "Luminosity",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerEffects {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<Value>,
    #[serde(rename = "innerShadow", skip_serializing_if = "Option::is_none")]
    pub inner_shadow: Option<Value>,
    #[serde(rename = "colorOverlay", skip_serializing_if = "Option::is_none")]
    pub color_overlay: Option<Value>,
    #[serde(rename = "outerGlow", skip_serializing_if = "Option::is_none")]
    pub outer_glow: Option<Value>,
    #[serde(rename = "innerGlow", skip_serializing_if = "Option::is_none")]
    pub inner_glow: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextColorRun {
    pub location: usize,
    pub length: usize,
    pub red: f64,
    pub green: f64,
    pub blue: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextFontRun {
    pub location: usize,
    pub length: usize,
    #[serde(rename = "fontName")]
    pub font_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LayerKind {
    Raster {
        width: u32,
        height: u32,
    },
    VectorShape {
        fill_color: Color,
        shape_type: String,
        corner_radius: f64,
    },
    LiveText {
        text: String,
        font_size: f64,
        font_family: String,
        #[serde(default)]
        color_runs: Vec<TextColorRun>,
        #[serde(default)]
        font_runs: Vec<TextFontRun>,
    },
    Adjustment {
        kind: String,
        settings: Value,
    },
    Group {
        children_ids: Vec<LayerId>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub bounds: Rect,
    pub rotation: f64,
    pub flip_x: bool,
    pub flip_y: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    pub visible: bool,
    pub locked: bool,
    pub clipping_mask: bool,
    pub parent_id: Option<LayerId>,
    pub mask_source_id: Option<LayerId>,
    pub mask_enabled: bool,
    pub effects: Option<LayerEffects>,
    pub kind: LayerKind,
}

impl Layer {
    pub fn new_raster(name: impl Into<String>, bounds: Rect, width: u32, height: u32) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            bounds,
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            locked: false,
            clipping_mask: false,
            parent_id: None,
            mask_source_id: None,
            mask_enabled: true,
            effects: None,
            kind: LayerKind::Raster { width, height },
        }
    }

    pub fn new_group(name: impl Into<String>, bounds: Rect) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            bounds,
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            locked: false,
            clipping_mask: false,
            parent_id: None,
            mask_source_id: None,
            mask_enabled: true,
            effects: None,
            kind: LayerKind::Group {
                children_ids: Vec::new(),
            },
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self.kind, LayerKind::Group { .. })
    }
}
