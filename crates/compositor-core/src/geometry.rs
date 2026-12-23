use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const ZERO: Self = Self {
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

impl Rect {
    pub const ZERO: Self = Self {
        origin: Point::ZERO,
        size: Size::ZERO,
    };

    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            origin: Point::new(x, y),
            size: Size::new(width, height),
        }
    }

    pub fn min_x(&self) -> f64 {
        self.origin.x
    }

    pub fn max_x(&self) -> f64 {
        self.origin.x + self.size.width
    }

    pub fn min_y(&self) -> f64 {
        self.origin.y
    }

    pub fn max_y(&self) -> f64 {
        self.origin.y + self.size.height
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.origin.x
            && p.x <= self.origin.x + self.size.width
            && p.y >= self.origin.y
            && p.y <= self.origin.y + self.size.height
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.origin.x < other.origin.x + other.size.width
            && self.origin.x + self.size.width > other.origin.x
            && self.origin.y < other.origin.y + other.size.height
            && self.origin.y + self.size.height > other.origin.y
    }

    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        if !self.intersects(other) {
            return None;
        }
        let x0 = self.min_x().max(other.min_x());
        let y0 = self.min_y().max(other.min_y());
        let x1 = self.max_x().min(other.max_x());
        let y1 = self.max_y().min(other.max_y());
        Some(Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform2D {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform2D {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub const fn translate(tx: f64, ty: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx,
            ty,
        }
    }

    pub const fn scale(sx: f64, sy: f64) -> Self {
        Self {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            tx: 0.0,
            ty: 0.0,
        }
    }

    pub fn rotate(radians: f64) -> Self {
        let cos = radians.cos();
        let sin = radians.sin();
        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            tx: 0.0,
            ty: 0.0,
        }
    }

    pub fn concat(&self, other: &Self) -> Self {
        Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            tx: self.a * other.tx + self.c * other.ty + self.tx,
            ty: self.b * other.tx + self.d * other.ty + self.ty,
        }
    }

    pub fn inverse(&self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        Some(Self {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            tx: (self.c * self.ty - self.d * self.tx) * inv,
            ty: (self.b * self.tx - self.a * self.ty) * inv,
        })
    }

    pub fn transform_point(&self, p: Point) -> Point {
        Point {
            x: self.a * p.x + self.c * p.y + self.tx,
            y: self.b * p.x + self.d * p.y + self.ty,
        }
    }
}

/// Normalizes a canvas rotation angle to [-180, 180] and snaps within 5° of cardinal angles.
/// Matches `normalizeRotation` in `windows/src/engine/transform.js`.
pub fn normalize_rotation(angle: f64) -> f64 {
    let mut norm = angle % 360.0;
    if norm > 180.0 {
        norm -= 360.0;
    }
    if norm < -180.0 {
        norm += 360.0;
    }

    const SNAP_THRESHOLD: f64 = 5.0;
    for snap in [0.0, 90.0, -90.0, 180.0, -180.0] {
        if (norm - snap).abs() <= SNAP_THRESHOLD {
            norm = snap;
            break;
        }
    }
    norm
}

/// Snaps a resize handle point to canvas edges and visible sibling layers, optionally locking aspect ratio.
/// Matches `snappedResize` in `windows/src/engine/transform.js`.
pub fn snapped_resize(
    layer_bounds: Rect,
    canvas_width: f64,
    canvas_height: f64,
    other_visible_bounds: &[Rect],
    point: Point,
    tolerance: f64,
    lock_ratio: bool,
) -> Point {
    let mut sx = point.x;
    let mut sy = point.y;

    if (sx - 0.0).abs() <= tolerance {
        sx = 0.0;
    }
    if (sx - canvas_width).abs() <= tolerance {
        sx = canvas_width;
    }
    if (sy - 0.0).abs() <= tolerance {
        sy = 0.0;
    }
    if (sy - canvas_height).abs() <= tolerance {
        sy = canvas_height;
    }

    for other in other_visible_bounds {
        if (sx - other.min_x()).abs() <= tolerance {
            sx = other.min_x();
        }
        if (sx - other.max_x()).abs() <= tolerance {
            sx = other.max_x();
        }
        if (sy - other.min_y()).abs() <= tolerance {
            sy = other.min_y();
        }
        if (sy - other.max_y()).abs() <= tolerance {
            sy = other.max_y();
        }
    }

    if lock_ratio && layer_bounds.size.width > 0.0 && layer_bounds.size.height > 0.0 {
        let aspect = layer_bounds.size.width / layer_bounds.size.height;
        let new_w = sx - layer_bounds.origin.x;
        let new_h = sy - layer_bounds.origin.y;
        if new_w.abs() > (new_h * aspect).abs() {
            sy = layer_bounds.origin.y + new_w / aspect;
        } else {
            sx = layer_bounds.origin.x + new_h * aspect;
        }
    }

    Point::new(sx, sy)
}
