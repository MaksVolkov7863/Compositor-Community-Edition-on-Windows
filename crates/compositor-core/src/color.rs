use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    pub const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_f32(self) -> RgbaF32 {
        RgbaF32 {
            r: self.r as f32 / 255.0,
            g: self.g as f32 / 255.0,
            b: self.b as f32 / 255.0,
            a: self.a as f32 / 255.0,
        }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let s = hex.trim().trim_start_matches('#');
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                Some(Self::new(r, g, b, 255))
            }
            8 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                let a = u8::from_str_radix(&s[6..8], 16).ok()?;
                Some(Self::new(r, g, b, a))
            }
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn luminance(self) -> f32 {
        0.299 * self.r as f32 + 0.587 * self.g as f32 + 0.114 * self.b as f32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct RgbaF32 {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl RgbaF32 {
    pub const TRANSPARENT: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    pub fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_u8(self) -> Rgba8 {
        Rgba8 {
            r: (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            g: (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            b: (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            a: (self.a.clamp(0.0, 1.0) * 255.0).round() as u8,
        }
    }

    pub fn srgb_to_linear(self) -> Self {
        Self {
            r: srgb_channel_to_linear(self.r),
            g: srgb_channel_to_linear(self.g),
            b: srgb_channel_to_linear(self.b),
            a: self.a,
        }
    }

    pub fn linear_to_srgb(self) -> Self {
        Self {
            r: linear_channel_to_srgb(self.r),
            g: linear_channel_to_srgb(self.g),
            b: linear_channel_to_srgb(self.b),
            a: self.a,
        }
    }
}

#[inline]
pub fn srgb_channel_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn linear_channel_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// RGB (0..255) to HSL (h: 0..360, s: 0..1, l: 0..1), matching engine.js rgbToHsl.
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;

    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }

    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };

    let mut h = if (max - rf).abs() < f32::EPSILON {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < f32::EPSILON {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    (h, s, l)
}

/// HSL (h: 0..360, s: 0..1, l: 0..1) to RGB (0..255).
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 360.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);

    if s <= 0.0 {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }

    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;

    let hue2rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 0.5 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    };

    let r = (hue2rgb(h + 1.0 / 3.0).clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (hue2rgb(h).clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (hue2rgb(h - 1.0 / 3.0).clamp(0.0, 1.0) * 255.0).round() as u8;
    (r, g, b)
}

pub type Color = Rgba8;

/// Pixel bit depth for raster layers (matches macOS .comp v12 8-bit and 16-bit PNG layers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PixelDepth {
    #[default]
    U8 = 8,
    U16 = 16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rgba16 {
    pub r: u16,
    pub g: u16,
    pub b: u16,
    pub a: u16,
}

impl Rgba16 {
    pub const fn from_u8(px: Rgba8) -> Self {
        Self {
            r: (px.r as u16) * 257,
            g: (px.g as u16) * 257,
            b: (px.b as u16) * 257,
            a: (px.a as u16) * 257,
        }
    }

    pub const fn to_u8_rounded(self) -> Rgba8 {
        Rgba8 {
            r: (((self.r as u32) * 255 + 32768) / 65535) as u8,
            g: (((self.g as u32) * 255 + 32768) / 65535) as u8,
            b: (((self.b as u32) * 255 + 32768) / 65535) as u8,
            a: (((self.a as u32) * 255 + 32768) / 65535) as u8,
        }
    }
}

/// Interleaved 16-bit per channel RGBA buffer for banding-free tonal editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba16Buffer {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u16>,
}

const BAYER4: [[f32; 4]; 4] = [
    [0.0 / 16.0, 8.0 / 16.0, 2.0 / 16.0, 10.0 / 16.0],
    [12.0 / 16.0, 4.0 / 16.0, 14.0 / 16.0, 6.0 / 16.0],
    [3.0 / 16.0, 11.0 / 16.0, 1.0 / 16.0, 9.0 / 16.0],
    [15.0 / 16.0, 7.0 / 16.0, 13.0 / 16.0, 5.0 / 16.0],
];

impl Rgba16Buffer {
    pub fn from_rgba8(width: u32, height: u32, rgba8: &[u8]) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if rgba8.len() != expected {
            return None;
        }
        let data = rgba8.iter().map(|&v| u16::from(v) * 257).collect();
        Some(Self {
            width,
            height,
            data,
        })
    }

    /// Converts RGBA16 down to RGBA8 with 4x4 ordered Bayer dithering on RGB channels
    /// to prevent gradient banding during 16->8 bit conversion.
    pub fn to_rgba8_dithered(&self) -> Vec<u8> {
        let w = self.width as usize;
        let h = self.height as usize;
        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let threshold = BAYER4[y & 3][x & 3] - 0.5;
                for ch in 0..3 {
                    let v = (self.data[i + ch] as f32 / 65535.0) * 255.0 + threshold;
                    out[i + ch] = v.clamp(0.0, 255.0).round() as u8;
                }
                out[i + 3] = (((self.data[i + 3] as u32) * 255 + 32768) / 65535) as u8;
            }
        }
        out
    }

    pub fn to_rgba8_rounded(&self) -> Vec<u8> {
        self.data
            .iter()
            .map(|&v| (((u32::from(v)) * 255 + 32768) / 65535) as u8)
            .collect()
    }

    /// Applies exposure in 16-bit space, preserving subtle tonal steps without 8-bit quantization.
    pub fn apply_exposure(&mut self, stops: f32) {
        let mult = 2.0f32.powf(stops);
        for px in self.data.as_chunks_mut::<4>().0 {
            for ch in px.iter_mut().take(3) {
                let v = (*ch as f32 / 65535.0) * mult;
                *ch = (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
            }
        }
    }
}
