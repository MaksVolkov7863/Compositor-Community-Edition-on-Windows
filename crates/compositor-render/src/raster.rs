//! Native immutable raster revisions. The editor sends only tiles changed since
//! the last acknowledged revision. Branching and pruning drop Arc references.
use crate::{blend::blend_pixel, tile::TILE_SIZE};
use compositor_core::BlendMode;
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

const MODES: [BlendMode; 12] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::Difference,
    BlendMode::SoftLight,
    BlendMode::HardLight,
    BlendMode::Exclusion,
];

#[derive(Deserialize, Clone)]
pub struct Plane {
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<u64>,
}

#[derive(Deserialize, Clone)]
pub struct Layer {
    pub pixels: usize,
    pub mask: Option<usize>,
    pub offset: [i32; 2],
    pub mask_offset: [i32; 2],
    pub opacity: f32,
    pub mode: usize,
}

#[derive(Deserialize)]
pub struct Revision {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub planes: Vec<Plane>,
    // None means the document needs a feature handled by the preview renderer.
    pub scene: Option<Vec<Layer>>,
    pub retain: Vec<u64>,
    pub uploads: Vec<(u64, usize)>,
}

struct Frame {
    spec: Revision,
    tiles: HashMap<u64, Arc<[u8]>>,
}

#[derive(Default)]
pub struct Timeline {
    frames: HashMap<u64, Arc<Frame>>,
}

fn valid_size(w: u32, h: u32) -> bool {
    w != 0 && h != 0 && w <= 50000 && h <= 50000 && u64::from(w) * u64::from(h) <= 100_000_000
}

impl Plane {
    fn layout(&self) -> impl Iterator<Item = (u64, usize, usize, usize, usize)> + '_ {
        let w = self.width as usize;
        let h = self.height as usize;
        let cols = w.div_ceil(TILE_SIZE);
        self.tiles.iter().enumerate().map(move |(n, &id)| {
            let x = (n % cols) * TILE_SIZE;
            let y = (n / cols) * TILE_SIZE;
            (id, x, y, (w - x).min(TILE_SIZE), (h - y).min(TILE_SIZE))
        })
    }
}

impl Timeline {
    pub fn commit(&mut self, spec: Revision, raw: &[u8]) -> Result<(), &'static str> {
        if self.frames.contains_key(&spec.id)
            || spec.retain.len() > 100
            || !valid_size(spec.width, spec.height)
        {
            return Err("Invalid revision");
        }
        let mut uploaded = HashMap::new();
        let mut rest = raw;
        for &(id, len) in &spec.uploads {
            if len == 0
                || len > TILE_SIZE * TILE_SIZE * 4
                || len > rest.len()
                || uploaded.contains_key(&id)
            {
                return Err("Invalid tile upload");
            }
            uploaded.insert(id, Arc::<[u8]>::from(&rest[..len]));
            rest = &rest[len..];
        }
        if !rest.is_empty() {
            return Err("Trailing pixel data");
        }
        let mut tiles = HashMap::new();
        let mut total = 0u64;
        for p in &spec.planes {
            if !valid_size(p.width, p.height)
                || p.tiles.len()
                    != (p.width as usize).div_ceil(TILE_SIZE)
                        * (p.height as usize).div_ceil(TILE_SIZE)
            {
                return Err("Invalid tile grid");
            }
            total += u64::from(p.width) * u64::from(p.height) * 4;
            if total > 512 * 1024 * 1024 {
                return Err("Revision exceeds native memory budget");
            }
            for (id, _, _, w, h) in p.layout() {
                let tile = uploaded
                    .get(&id)
                    .or_else(|| self.frames.values().find_map(|f| f.tiles.get(&id)))
                    .ok_or("Missing tile")?;
                if tile.len() != w * h * 4 {
                    return Err("Tile dimensions mismatch");
                }
                tiles.insert(id, Arc::clone(tile));
            }
        }
        if let Some(scene) = &spec.scene {
            for layer in scene {
                let p = spec.planes.get(layer.pixels).ok_or("Missing plane")?;
                if let Some(m) = layer.mask {
                    let mask = spec.planes.get(m).ok_or("Missing mask")?;
                    if (mask.width, mask.height) != (p.width, p.height) {
                        return Err("Mask size mismatch");
                    }
                }
                if layer.mode >= MODES.len()
                    || !(0.0..=1.0).contains(&layer.opacity)
                    || layer
                        .offset
                        .iter()
                        .chain(&layer.mask_offset)
                        .any(|v| v.unsigned_abs() > 1_000_000)
                {
                    return Err("Invalid layer settings");
                }
            }
        }
        self.frames.retain(|id, _| spec.retain.contains(id));
        self.frames.insert(spec.id, Arc::new(Frame { spec, tiles }));
        Ok(())
    }

    pub fn get(&self, id: u64) -> Result<Snapshot, &'static str> {
        self.frames
            .get(&id)
            .cloned()
            .map(Snapshot)
            .ok_or("Revision unavailable")
    }
}

pub struct Snapshot(Arc<Frame>);

impl Snapshot {
    pub fn restore(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for p in &self.0.spec.planes {
            for id in &p.tiles {
                out.extend_from_slice(&self.0.tiles[id]);
            }
        }
        out
    }

    fn pixel(&self, plane: usize, x: i32, y: i32) -> &[u8] {
        let p = &self.0.spec.planes[plane];
        if x < 0 || y < 0 || x >= p.width as i32 || y >= p.height as i32 {
            return &[0; 4];
        }
        let (x, y) = (x as usize, y as usize);
        let width = p.width as usize;
        let index = y / TILE_SIZE * width.div_ceil(TILE_SIZE) + x / TILE_SIZE;
        let stride = TILE_SIZE.min(width - x / TILE_SIZE * TILE_SIZE);
        let i = ((y % TILE_SIZE) * stride + x % TILE_SIZE) * 4;
        &self.0.tiles[&p.tiles[index]][i..i + 4]
    }

    pub fn composite(&self, allow_gpu: bool) -> Option<(Vec<u8>, bool)> {
        let spec = &self.0.spec;
        let scene = spec.scene.as_ref()?;
        #[cfg(feature = "gpu")]
        if allow_gpu && spec.width as u64 * spec.height as u64 <= 32_000_000 {
            if let Some(frame) = self.gpu_frame(scene) {
                return Some((frame, true));
            }
        }
        let _ = allow_gpu;
        let mut frame = vec![0; spec.width as usize * spec.height as usize * 4];
        frame
            .par_chunks_exact_mut(4)
            .enumerate()
            .for_each(|(i, dst)| {
                let x = (i % spec.width as usize) as i32;
                let y = (i / spec.width as usize) as i32;
                for l in scene {
                    let src = self.pixel(l.pixels, x - l.offset[0], y - l.offset[1]);
                    if src[3] == 0 {
                        continue;
                    }
                    let coverage = l.mask.map_or(1.0, |m| {
                        self.pixel(m, x - l.mask_offset[0], y - l.mask_offset[1])[3] as f32 / 255.0
                    });
                    blend_pixel(dst, src, coverage * l.opacity, MODES[l.mode]);
                }
            });
        Some((frame, false))
    }

    #[cfg(feature = "gpu")]
    fn gpu_frame(&self, scene: &[Layer]) -> Option<Vec<u8>> {
        let spec = &self.0.spec;
        let header = 3 + 10 * scene.len();
        let bytes = header * 4
            + spec
                .planes
                .iter()
                .map(|p| p.width as usize * p.height as usize * 4)
                .sum::<usize>();
        if bytes > 128 * 1024 * 1024 {
            return None;
        }
        let mut packed = vec![0; bytes];
        let mut offsets = Vec::new();
        let mut base = header * 4;
        for p in &spec.planes {
            offsets.push((base / 4) as u32);
            for (id, x, y, w, h) in p.layout() {
                let tile = &self.0.tiles[&id];
                for row in 0..h {
                    let start = base + ((y + row) * p.width as usize + x) * 4;
                    packed[start..start + w * 4]
                        .copy_from_slice(&tile[row * w * 4..(row + 1) * w * 4]);
                }
            }
            base += p.width as usize * p.height as usize * 4;
        }
        let mut cursor = 0;
        let mut push = |v: u32| {
            packed[cursor..cursor + 4].copy_from_slice(&v.to_le_bytes());
            cursor += 4;
        };
        push(spec.width);
        push(spec.height);
        push(scene.len() as u32);
        for l in scene {
            let p = &spec.planes[l.pixels];
            for v in [
                offsets[l.pixels],
                p.width,
                p.height,
                l.offset[0] as u32,
                l.offset[1] as u32,
                l.opacity.to_bits(),
                l.mode as u32,
                l.mask.map_or(0, |m| offsets[m]),
                l.mask_offset[0] as u32,
                l.mask_offset[1] as u32,
            ] {
                push(v);
            }
        }
        crate::gpu::render(&packed, spec.width, spec.height)
    }
}
