//! Perspective & quadrilateral distortion geometry + bilinear RGBA warping.
//! Matches `DistortWarp` in `windows/src/distort-warp.js`.

use compositor_core::{Point, Transform2D};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Homography {
    pub a: f64,
    pub b: f64,
    pub x0: f64,
    pub d: f64,
    pub e: f64,
    pub y0: f64,
    pub g: f64,
    pub h: f64,
}

impl Homography {
    /// Projective mapping of unit square [0..1]x[0..1] onto quad corners [TL, TR, BR, BL].
    pub fn from_unit_square(c: [Point; 4]) -> Self {
        let sx = c[0].x - c[1].x + c[2].x - c[3].x;
        let sy = c[0].y - c[1].y + c[2].y - c[3].y;
        let mut g = 0.0;
        let mut h = 0.0;

        if sx.abs() > 1e-9 || sy.abs() > 1e-9 {
            let dx1 = c[1].x - c[2].x;
            let dx2 = c[3].x - c[2].x;
            let dy1 = c[1].y - c[2].y;
            let dy2 = c[3].y - c[2].y;
            let den = dx1 * dy2 - dx2 * dy1;
            if den.abs() > 1e-12 {
                g = (sx * dy2 - dx2 * sy) / den;
                h = (dx1 * sy - sx * dy1) / den;
            }
        }

        let a = c[1].x - c[0].x + g * c[1].x;
        let b = c[3].x - c[0].x + h * c[3].x;
        let x0 = c[0].x;
        let d = c[1].y - c[0].y + g * c[1].y;
        let e = c[3].y - c[0].y + h * c[3].y;
        let y0 = c[0].y;

        Self {
            a,
            b,
            x0,
            d,
            e,
            y0,
            g,
            h,
        }
    }

    #[inline]
    pub fn map_point(&self, p: Point) -> Point {
        let w = self.g * p.x + self.h * p.y + 1.0;
        Point::new(
            (self.a * p.x + self.b * p.y + self.x0) / w,
            (self.d * p.x + self.e * p.y + self.y0) / w,
        )
    }

    /// Adjugate inverse of the 3x3 projective matrix mapping quad coordinates back to [0..1]^2.
    pub fn inverse(&self) -> Option<[[f64; 3]; 3]> {
        let m = [
            [self.a, self.b, self.x0],
            [self.d, self.e, self.y0],
            [self.g, self.h, 1.0],
        ];
        let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
        let c01 = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]);
        let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];

        let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
        if det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;

        let c10 = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]);
        let c11 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
        let c12 = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]);

        let c20 = m[0][1] * m[1][2] - m[0][2] * m[1][1];
        let c21 = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]);
        let c22 = m[0][0] * m[1][1] - m[0][1] * m[1][0];

        Some([
            [c00 * inv, c10 * inv, c20 * inv],
            [c01 * inv, c11 * inv, c21 * inv],
            [c02 * inv, c12 * inv, c22 * inv],
        ])
    }
}

pub struct DistortWarp;

impl DistortWarp {
    /// Signed twice-area for 3 2D points.
    #[inline]
    pub fn area(a: Point, b: Point, c: Point) -> f64 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }

    /// Four finite corners within +/- 1_000_000 with non-degenerate area in both triangles.
    pub fn is_usable(corners: [Point; 4]) -> bool {
        for p in corners {
            if !p.x.is_finite()
                || !p.y.is_finite()
                || p.x.abs() > 1_000_000.0
                || p.y.abs() > 1_000_000.0
            {
                return false;
            }
        }
        let half1 = Self::area(corners[0], corners[1], corners[2]).abs();
        let half2 = Self::area(corners[0], corners[2], corners[3]).abs();
        half1 > 0.01 && half2 > 0.01
    }

    /// Convex quad wound consistently CW or CCW.
    pub fn is_convex(corners: [Point; 4]) -> bool {
        if !Self::is_usable(corners) {
            return false;
        }
        let mut sign = 0i8;
        for i in 0..4 {
            let a = corners[i];
            let b = corners[(i + 1) % 4];
            let c = corners[(i + 2) % 4];
            let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
            if cross.abs() <= 0.01 {
                return false;
            }
            let cur = if cross < 0.0 { -1 } else { 1 };
            if sign == 0 {
                sign = cur;
            } else if cur != sign {
                return false;
            }
        }
        true
    }

    /// Returns the 4 corners [TL, TR, BR, BL] of a transformed layer box.
    pub fn corners(
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rotation_deg: f64,
        flip_x: bool,
        flip_y: bool,
    ) -> [Point; 4] {
        let rot = rotation_deg.to_radians();
        let (sin, cos) = rot.sin_cos();
        let cx = x + width * 0.5;
        let cy = y + height * 0.5;

        let tp = |px: f64, py: f64| -> Point {
            let mut dx = px - cx;
            let mut dy = py - cy;
            if flip_x {
                dx = -dx;
            }
            if flip_y {
                dy = -dy;
            }
            let rx = dx * cos - dy * sin;
            let ry = dx * sin + dy * cos;
            Point::new(cx + rx, cy + ry)
        };

        [
            tp(x, y),
            tp(x + width, y),
            tp(x + width, y + height),
            tp(x, y + height),
        ]
    }

    /// 2D affine transform taking 3 source points to 3 target points.
    pub fn affine(source: [Point; 3], target: [Point; 3]) -> Option<Transform2D> {
        let [s0, s1, s2] = source;
        let [t0, t1, t2] = target;

        let ux = s1.x - s0.x;
        let uy = s1.y - s0.y;
        let vx = s2.x - s0.x;
        let vy = s2.y - s0.y;

        let uux = t1.x - t0.x;
        let uuy = t1.y - t0.y;
        let vvx = t2.x - t0.x;
        let vvy = t2.y - t0.y;

        let det = ux * vy - vx * uy;
        if det.abs() < 1e-9 {
            return None;
        }

        let a = (uux * vy - vvx * uy) / det;
        let c = (vvx * ux - uux * vx) / det;
        let b = (uuy * vy - vvy * uy) / det;
        let d = (vvy * ux - uuy * vx) / det;
        let tx = t0.x - (a * s0.x + c * s0.y);
        let ty = t0.y - (b * s0.x + d * s0.y);

        Some(Transform2D { a, b, c, d, tx, ty })
    }

    /// Perspective-warps `src` RGBA8 image into `out_width x out_height` target using bilinear sampling.
    pub fn warp_rgba_perspective(
        src: &[u8],
        src_width: u32,
        src_height: u32,
        target_corners: [Point; 4],
        out_width: u32,
        out_height: u32,
    ) -> Option<Vec<u8>> {
        if !Self::is_convex(target_corners) || src_width == 0 || src_height == 0 {
            return None;
        }
        let inv = Homography::from_unit_square(target_corners).inverse()?;
        let ow = out_width as usize;
        let oh = out_height as usize;
        let sw = src_width as usize;
        let sh = src_height as usize;
        let mut out = vec![0u8; ow * oh * 4];

        out.par_chunks_exact_mut(ow * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let py = y as f64 + 0.5;
                for x in 0..ow {
                    let px = x as f64 + 0.5;
                    let w = inv[2][0] * px + inv[2][1] * py + inv[2][2];
                    if w.abs() < 1e-12 {
                        continue;
                    }
                    let u = (inv[0][0] * px + inv[0][1] * py + inv[0][2]) / w;
                    let v = (inv[1][0] * px + inv[1][1] * py + inv[1][2]) / w;
                    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                        continue;
                    }
                    let sx = (u * (sw as f64 - 1.0)).clamp(0.0, sw as f64 - 1.0);
                    let sy = (v * (sh as f64 - 1.0)).clamp(0.0, sh as f64 - 1.0);
                    let x0 = sx.floor() as usize;
                    let y0 = sy.floor() as usize;
                    let x1 = (x0 + 1).min(sw - 1);
                    let y1 = (y0 + 1).min(sh - 1);
                    let fx = (sx - x0 as f64) as f32;
                    let fy = (sy - y0 as f64) as f32;

                    let i00 = (y0 * sw + x0) * 4;
                    let i10 = (y0 * sw + x1) * 4;
                    let i01 = (y1 * sw + x0) * 4;
                    let i11 = (y1 * sw + x1) * 4;
                    let o = x * 4;

                    for c in 0..4 {
                        let top = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                        let bot = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                        row[o + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                    }
                }
            });

        Some(out)
    }

    /// Computes a clean output rectangle `(width, height)` for Perspective Crop from the
    /// quad's opposite edge lengths `[TL, TR, BR, BL]`.
    pub fn perspective_crop_output_size(corners: [Point; 4]) -> (u32, u32) {
        let dist = |a: Point, b: Point| ((b.x - a.x).hypot(b.y - a.y)).round();
        let top = dist(corners[0], corners[1]);
        let bottom = dist(corners[3], corners[2]);
        let left = dist(corners[0], corners[3]);
        let right = dist(corners[1], corners[2]);
        let w = top.max(bottom).clamp(1.0, 16384.0) as u32;
        let h = left.max(right).clamp(1.0, 16384.0) as u32;
        (w, h)
    }

    /// Rectifies a perspective quad `[TL, TR, BR, BL]` in `src` into a rectangular RGBA8 buffer
    /// of `(out_w, out_h)` via projective homography and bilinear sampling.
    pub fn perspective_crop_rgba(
        src: &[u8],
        src_w: u32,
        src_h: u32,
        corners: [Point; 4],
        out_w: u32,
        out_h: u32,
    ) -> Vec<u8> {
        let sw = src_w as usize;
        let sh = src_h as usize;
        let dw = out_w as usize;
        let dh = out_h as usize;
        let mut out = vec![0u8; dw * dh * 4];
        if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < sw * sh * 4 {
            return out;
        }
        if !Self::is_usable(corners) {
            return out;
        }
        let h = Homography::from_unit_square(corners);

        out.par_chunks_exact_mut(dw * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let v = (y as f64 + 0.5) / dh as f64;
                for x in 0..dw {
                    let u = (x as f64 + 0.5) / dw as f64;
                    let mapped = h.map_point(Point::new(u, v));
                    let sx = mapped.x - 0.5;
                    let sy = mapped.y - 0.5;
                    if sx < -0.5 || sy < -0.5 || sx > (sw as f64 - 0.5) || sy > (sh as f64 - 0.5) {
                        continue;
                    }
                    let x0 = (sx.floor() as isize).clamp(0, sw as isize - 1) as usize;
                    let y0 = (sy.floor() as isize).clamp(0, sh as isize - 1) as usize;
                    let x1 = (x0 + 1).min(sw - 1);
                    let y1 = (y0 + 1).min(sh - 1);
                    let fx = (sx - x0 as f64).clamp(0.0, 1.0);
                    let fy = (sy - y0 as f64).clamp(0.0, 1.0);

                    let i00 = (y0 * sw + x0) * 4;
                    let i10 = (y0 * sw + x1) * 4;
                    let i01 = (y1 * sw + x0) * 4;
                    let i11 = (y1 * sw + x1) * 4;

                    let w00 = (1.0 - fx) * (1.0 - fy);
                    let w10 = fx * (1.0 - fy);
                    let w01 = (1.0 - fx) * fy;
                    let w11 = fx * fy;

                    let o = x * 4;
                    for c in 0..4 {
                        let val = src[i00 + c] as f64 * w00
                            + src[i10 + c] as f64 * w10
                            + src[i01 + c] as f64 * w01
                            + src[i11 + c] as f64 * w11;
                        row[o + c] = val.round().clamp(0.0, 255.0) as u8;
                    }
                }
            });

        out
    }
}
