//! Selection mask operations matching `windows/src/engine/selection-mask.js`.

use compositor_core::Point;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskBounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Even-odd fill of a closed polygon sampled at pixel centers.
pub fn rasterize_polygon(points: &[Point], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut mask = vec![0u8; w * h];
    if points.len() < 3 || w == 0 || h == 0 {
        return mask;
    }

    let n = points.len();
    let mut xs = Vec::new();
    for y in 0..h {
        let cy = y as f64 + 0.5;
        xs.clear();
        let mut j = n - 1;
        for i in 0..n {
            let a = points[i];
            let b = points[j];
            if (a.y > cy) != (b.y > cy) {
                xs.push(a.x + (cy - a.y) * (b.x - a.x) / (b.y - a.y));
            }
            j = i;
        }
        xs.sort_by(|p, q| p.total_cmp(q));
        let mut k = 0;
        while k + 1 < xs.len() {
            let x0 = ((xs[k] - 0.5).ceil() as isize).max(0) as usize;
            let x1 = ((xs[k + 1] - 0.5).floor() as isize).min(w as isize - 1);
            if x1 >= x0 as isize {
                for x in x0..=(x1 as usize) {
                    mask[y * w + x] = 255;
                }
            }
            k += 2;
        }
    }
    mask
}

pub fn invert_mask(mask: &[u8]) -> Vec<u8> {
    mask.iter().map(|&v| 255 - v).collect()
}

pub fn mask_bounds(mask: &[u8], width: u32, height: u32, threshold: u8) -> Option<MaskBounds> {
    let w = width as usize;
    let h = height as usize;
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x: Option<usize> = None;
    let mut max_y: Option<usize> = None;

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            if mask[row + x] >= threshold {
                if x < min_x {
                    min_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                max_x = Some(max_x.map_or(x, |m| m.max(x)));
                max_y = Some(max_y.map_or(y, |m| m.max(y)));
            }
        }
    }

    let (mx, my) = (max_x?, max_y?);
    Some(MaskBounds {
        x: min_x as u32,
        y: min_y as u32,
        width: (mx - min_x + 1) as u32,
        height: (my - min_y + 1) as u32,
    })
}

#[derive(Clone, Copy)]
enum BoxOp {
    Mean,
    Max,
    Min,
}

fn box_pass(
    input: &[u8],
    width: usize,
    height: usize,
    radius: usize,
    horizontal: bool,
    op: BoxOp,
) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    let lines = if horizontal { height } else { width };
    let length = if horizontal { width } else { height };
    let at = |line: usize, i: usize| -> usize {
        if horizontal {
            line * width + i
        } else {
            i * width + line
        }
    };

    let r = radius as isize;
    let denom = (2 * radius + 1) as f64;

    for line in 0..lines {
        match op {
            BoxOp::Mean => {
                let mut sum: i64 = 0;
                for k in -r..=r {
                    if k >= 0 && (k as usize) < length {
                        sum += input[at(line, k as usize)] as i64;
                    }
                }
                for i in 0..length {
                    out[at(line, i)] = ((sum as f64 / denom).round().clamp(0.0, 255.0)) as u8;
                    let enter = i as isize + r + 1;
                    let leave = i as isize - r;
                    if enter < length as isize {
                        sum += input[at(line, enter as usize)] as i64;
                    }
                    if leave >= 0 {
                        sum -= input[at(line, leave as usize)] as i64;
                    }
                }
            }
            BoxOp::Max | BoxOp::Min => {
                let expand = matches!(op, BoxOp::Max);
                for i in 0..length {
                    let mut v = if expand { 0u8 } else { 255u8 };
                    for k in -r..=r {
                        let j = i as isize + k;
                        let sample = if j >= 0 && (j as usize) < length {
                            input[at(line, j as usize)]
                        } else {
                            0
                        };
                        v = if expand { v.max(sample) } else { v.min(sample) };
                    }
                    out[at(line, i)] = v;
                }
            }
        }
    }
    out
}

/// Three separable box passes approximate a Gaussian feather of `radius`.
pub fn feather_mask(mask: &[u8], width: u32, height: u32, radius: f64) -> Vec<u8> {
    let r = (radius / 3.0).round().max(1.0) as usize;
    let w = width as usize;
    let h = height as usize;
    let mut m = mask.to_vec();
    for _ in 0..3 {
        let horiz = box_pass(&m, w, h, r, true, BoxOp::Mean);
        m = box_pass(&horiz, w, h, r, false, BoxOp::Mean);
    }
    m
}

/// Expand (`radius > 0`) or contract (`radius < 0`) a mask with a square structuring element.
pub fn grow_mask(mask: &[u8], width: u32, height: u32, radius: f64) -> Vec<u8> {
    let r = radius.abs().round() as usize;
    if r == 0 {
        return mask.to_vec();
    }
    let op = if radius > 0.0 { BoxOp::Max } else { BoxOp::Min };
    let w = width as usize;
    let h = height as usize;
    let horiz = box_pass(mask, w, h, r, true, op);
    box_pass(&horiz, w, h, r, false, op)
}

/// Selects pixels whose RGB color is within `fuzziness` (0..255) of `target`,
/// using a smooth falloff zone around the threshold and weighting by pixel alpha.
pub fn select_color_range(
    pixels: &[u8],
    width: u32,
    height: u32,
    target: [u8; 3],
    fuzziness: f32,
) -> Vec<u8> {
    let count = width as usize * height as usize;
    let mut out = vec![0u8; count];
    if count == 0 || pixels.len() < count * 4 {
        return out;
    }
    let tol = fuzziness.clamp(1.0, 255.0);
    let inner = tol * 0.5;
    let outer = tol * 1.5;
    let span = (outer - inner).max(1.0);
    let [tr, tg, tb] = [target[0] as f32, target[1] as f32, target[2] as f32];
    for (idx, dst) in out.iter_mut().enumerate() {
        let p = &pixels[idx * 4..idx * 4 + 4];
        if p[3] == 0 {
            continue;
        }
        let dr = p[0] as f32 - tr;
        let dg = p[1] as f32 - tg;
        let db = p[2] as f32 - tb;
        let dist = (dr * dr + dg * dg + db * db).sqrt();
        let weight = if dist <= inner {
            1.0
        } else if dist >= outer {
            0.0
        } else {
            1.0 - (dist - inner) / span
        };
        *dst = ((weight * p[3] as f32).round().clamp(0.0, 255.0)) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_range_isolates_matching_pixels() {
        // 3 pixels: exact red, dark red, pure blue
        let rgba = [255, 0, 0, 255, 220, 10, 10, 255, 0, 0, 255, 255];
        let mask = select_color_range(&rgba, 3, 1, [255, 0, 0], 40.0);
        assert_eq!(mask[0], 255);
        assert!(mask[1] > 100 && mask[1] < 255);
        assert_eq!(mask[2], 0);
    }
}
