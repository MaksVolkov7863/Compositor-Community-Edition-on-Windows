//! Shape-preserving cubic Hermite (Fritsch–Carlson) Curves, matching `windows/src/curves.js`.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub const MAX_CURVE_POINTS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub x: f64,
    pub y: f64,
}

impl CurvePoint {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurvesSettings {
    /// 4 channels: 0 = RGB, 1 = Red, 2 = Green, 3 = Blue.
    pub channels: [Vec<CurvePoint>; 4],
}

impl Default for CurvesSettings {
    fn default() -> Self {
        let id = || vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(255.0, 255.0)];
        Self {
            channels: [id(), id(), id(), id()],
        }
    }
}

impl CurvesSettings {
    pub fn is_valid(&self) -> bool {
        self.channels.iter().all(|pts| {
            pts.len() >= 2
                && pts.len() <= MAX_CURVE_POINTS
                && (pts[0].x - 0.0).abs() < f64::EPSILON
                && (pts[pts.len() - 1].x - 255.0).abs() < f64::EPSILON
                && pts.iter().all(|p| {
                    p.x.is_finite()
                        && p.y.is_finite()
                        && (0.0..=255.0).contains(&p.x)
                        && (0.0..=255.0).contains(&p.y)
                })
                && pts.windows(2).all(|w| w[0].x < w[1].x)
        })
    }

    pub fn is_identity(&self) -> bool {
        self.channels
            .iter()
            .all(|pts| pts.iter().all(|p| (p.x - p.y).abs() < f64::EPSILON))
    }

    /// Evaluates the monotonic cubic Hermite spline at `x` for `channel` (0..=3).
    pub fn value(&self, x: f64, channel: usize) -> f64 {
        let p = &self.channels[channel.min(3)];
        if p.len() < 2 {
            return x.clamp(0.0, 255.0);
        }

        let mut i = 0usize;
        for (k, pt) in p.iter().enumerate() {
            if pt.x <= x {
                i = k;
            }
        }
        i = i.min(p.len() - 2);

        let d: Vec<f64> = p
            .windows(2)
            .map(|w| (w[1].y - w[0].y) / (w[1].x - w[0].x))
            .collect();

        let slope = |j: usize| -> f64 {
            if j == 0 {
                return d[0];
            }
            if j == p.len() - 1 {
                return d[d.len() - 1];
            }
            if d[j - 1] * d[j] <= 0.0 {
                return 0.0;
            }
            2.0 / (1.0 / d[j - 1] + 1.0 / d[j])
        };

        let h = p[i + 1].x - p[i].x;
        let t = ((x - p[i].x) / h).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let y = (2.0 * t3 - 3.0 * t2 + 1.0) * p[i].y
            + (t3 - 2.0 * t2 + t) * h * slope(i)
            + (-2.0 * t3 + 3.0 * t2) * p[i + 1].y
            + (t3 - t2) * h * slope(i + 1);
        y.clamp(0.0, 255.0)
    }

    /// Builds lookup tables [R, G, B]: channel curve first, then composite RGB curve.
    pub fn tables(&self) -> [[u8; 256]; 3] {
        let mut out = [[0u8; 256]; 3];
        for (idx, ch) in [1usize, 2, 3].into_iter().enumerate() {
            for (i, slot) in out[idx].iter_mut().enumerate() {
                let v = self.value(self.value(i as f64, ch), 0);
                *slot = v.round().clamp(0.0, 255.0) as u8;
            }
        }
        out
    }

    /// Applies the curves in-place to an RGBA8 pixel buffer (alpha preserved).
    pub fn apply_to_rgba(&self, pixels: &mut [u8]) {
        let [r_lut, g_lut, b_lut] = self.tables();
        if pixels.len() >= 65_536 {
            pixels.par_chunks_exact_mut(4).for_each(|px| {
                px[0] = r_lut[px[0] as usize];
                px[1] = g_lut[px[1] as usize];
                px[2] = b_lut[px[2] as usize];
            });
        } else {
            for px in pixels.as_chunks_mut::<4>().0 {
                px[0] = r_lut[px[0] as usize];
                px[1] = g_lut[px[1] as usize];
                px[2] = b_lut[px[2] as usize];
            }
        }
    }
}
