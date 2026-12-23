//! Straight-alpha raster painting. Coordinates refer to pixel centers in layer space.
use crate::blend::blend_pixel;
use compositor_core::BlendMode;
use rayon::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Brush {
    pub color: [u8; 3],
    pub radius: f32,
    pub hardness: f32,
    pub opacity: f32,
    pub erase: bool,
    pub points: Vec<[f32; 2]>,
    /// Optional spacing ratio relative to brush diameter (e.g. 0.2 = 20% of diameter).
    /// When present and `points.len() >= 2`, consecutive points are interpolated along each segment.
    #[serde(default)]
    pub spacing: Option<f32>,
}

struct StampParams {
    width: u32,
    height: u32,
    outer: f32,
    edge: f32,
    source: [u8; 4],
}

impl Brush {
    fn stamp(&self, pixels: &mut [u8], params: &StampParams, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let left = (x - params.outer).floor().max(0.0) as u32;
        let top = (y - params.outer).floor().max(0.0) as u32;
        let right = ((x + params.outer).ceil().max(0.0) as u32).min(params.width);
        let bottom = ((y + params.outer).ceil().max(0.0) as u32).min(params.height);
        for row in top..bottom {
            let dy = row as f32 + 0.5 - y;
            for col in left..right {
                let dx = col as f32 + 0.5 - x;
                let alpha = ((params.outer - (dx * dx + dy * dy).sqrt()) / params.edge)
                    .clamp(0.0, 1.0)
                    * self.opacity;
                if alpha <= 0.0 {
                    continue;
                }
                let i = (row as usize * params.width as usize + col as usize) * 4;
                if self.erase {
                    pixels[i + 3] = (pixels[i + 3] as f32 * (1.0 - alpha)).round() as u8;
                    if pixels[i + 3] == 0 {
                        pixels[i..i + 3].fill(0);
                    }
                } else {
                    blend_pixel(
                        &mut pixels[i..i + 4],
                        &params.source,
                        alpha,
                        BlendMode::Normal,
                    );
                }
            }
        }
    }

    pub fn paint(&self, pixels: &mut [u8], width: u32, height: u32) -> Result<(), &'static str> {
        if width == 0
            || height == 0
            || width as u64 * height as u64 != (pixels.len() / 4) as u64
            || !pixels.len().is_multiple_of(4)
            || !(0.1..=4096.0).contains(&self.radius)
            || !(0.0..=1.0).contains(&self.opacity)
            || !(0.0..=1.0).contains(&self.hardness)
            || self.points.len() > 1_000_000
        {
            return Err("Invalid brush");
        }
        if self.points.is_empty() {
            return Ok(());
        }
        let r = self.radius;
        let [red, green, blue] = self.color;
        let params = StampParams {
            width,
            height,
            edge: (r * (1.0 - self.hardness)).max(1.0),
            outer: if self.hardness >= 0.95 { r + 0.5 } else { r },
            source: [red, green, blue, 255],
        };

        if let Some(spacing) = self.spacing {
            let step = (r * 2.0 * spacing.clamp(0.05, 4.0)).max(1.0);
            let mut prev = self.points[0];
            self.stamp(pixels, &params, prev[0], prev[1]);
            let mut carry = 0.0f32;
            for &pt in &self.points[1..] {
                let dx = pt[0] - prev[0];
                let dy = pt[1] - prev[1];
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= f32::EPSILON {
                    continue;
                }
                let mut d = step - carry;
                while d <= dist {
                    let t = d / dist;
                    self.stamp(pixels, &params, prev[0] + dx * t, prev[1] + dy * t);
                    d += step;
                }
                carry = dist - (d - step);
                prev = pt;
            }
        } else {
            for &[x, y] in &self.points {
                self.stamp(pixels, &params, x, y);
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub struct Gradient {
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub from: [u8; 3],
    pub to: [u8; 3],
    pub radial: bool,
    #[serde(default)]
    pub opacity: Option<f32>,
}

impl Gradient {
    pub fn paint(&self, pixels: &mut [u8], width: u32) {
        if width == 0 {
            return;
        }
        let [x, y] = self.start;
        let dx = self.end[0] - x;
        let dy = self.end[1] - y;
        let length2 = dx * dx + dy * dy;
        if length2 <= f32::EPSILON {
            return;
        }
        let opacity = self.opacity.unwrap_or(1.0).clamp(0.0, 1.0);
        pixels
            .par_chunks_exact_mut(4)
            .enumerate()
            .for_each(|(i, p)| {
                let px = (i % width as usize) as f32 + 0.5 - x;
                let py = (i / width as usize) as f32 + 0.5 - y;
                let t = if self.radial {
                    ((px * px + py * py) / length2).sqrt()
                } else {
                    (px * dx + py * dy) / length2
                }
                .clamp(0.0, 1.0);
                let src = [
                    ((1.0 - t) * self.from[0] as f32 + t * self.to[0] as f32).round() as u8,
                    ((1.0 - t) * self.from[1] as f32 + t * self.to[1] as f32).round() as u8,
                    ((1.0 - t) * self.from[2] as f32 + t * self.to[2] as f32).round() as u8,
                    255,
                ];
                if opacity >= 1.0 {
                    p.copy_from_slice(&src);
                } else if opacity > 0.0 {
                    blend_pixel(p, &src, opacity, BlendMode::Normal);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brush_clips_and_erases() {
        let mut pixels = [0; 12];
        let mut brush = Brush {
            color: [10, 20, 30],
            points: vec![[-10.0, -20.0], [0.5, 0.5]],
            radius: 0.5,
            hardness: 1.0,
            opacity: 1.0,
            erase: false,
            spacing: None,
        };
        brush.paint(&mut pixels, 3, 1).unwrap();
        assert_eq!(&pixels[..4], &[10, 20, 30, 255]);
        assert_eq!(&pixels[4..], &[0; 8]);
        brush.erase = true;
        brush.paint(&mut pixels, 3, 1).unwrap();
        assert_eq!(pixels, [0; 12]);
    }

    #[test]
    fn brush_interpolates_polyline_with_spacing() {
        let mut pixels = vec![0u8; 10 * 3 * 4];
        let brush = Brush {
            color: [200, 100, 50],
            points: vec![[0.5, 1.5], [9.5, 1.5]],
            radius: 1.0,
            hardness: 1.0,
            opacity: 1.0,
            erase: false,
            spacing: Some(0.25),
        };
        brush.paint(&mut pixels, 10, 3).unwrap();
        // Every pixel along the middle row (y = 1) should be painted
        for x in 0..10 {
            let i = (10 + x) * 4;
            assert_eq!(pixels[i + 3], 255, "missing stroke at x={x}");
        }
    }

    #[test]
    fn brush_rejects_invalid_params_and_allows_empty_points() {
        let mut pixels = vec![0u8; 16];
        let empty = Brush {
            color: [1, 2, 3],
            points: vec![],
            radius: 2.0,
            hardness: 0.5,
            opacity: 0.5,
            erase: false,
            spacing: Some(0.2),
        };
        assert!(empty.paint(&mut pixels, 2, 2).is_ok());
        assert!(pixels.iter().all(|&b| b == 0));

        let bad = Brush {
            radius: 0.0,
            ..empty
        };
        assert!(bad.paint(&mut pixels, 2, 2).is_err());
    }

    #[test]
    fn gradients_interpolate_at_pixel_centers() {
        for radial in [false, true] {
            let g = Gradient {
                start: [0.5, 0.5],
                end: [2.5, 0.5],
                from: [0; 3],
                to: [255; 3],
                radial,
                opacity: None,
            };
            let mut px = [0; 12];
            g.paint(&mut px, 3);
            assert_eq!(px, [0, 0, 0, 255, 128, 128, 128, 255, 255, 255, 255, 255]);
        }
    }

    #[test]
    fn gradient_zero_vector_is_noop() {
        let g = Gradient {
            start: [1.0, 1.0],
            end: [1.0, 1.0],
            from: [255, 0, 0],
            to: [0, 0, 255],
            radial: false,
            opacity: Some(1.0),
        };
        let mut px = [42u8; 16];
        g.paint(&mut px, 2);
        assert_eq!(px, [42u8; 16]);
    }
}
