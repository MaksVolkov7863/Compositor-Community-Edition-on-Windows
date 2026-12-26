//! Native immutable raster revisions, Rust-owned COW plane mutations, and
//! full CPU + band-sliced wgpu compositing (all 16 W3C blend modes, affine
//! transforms, detached mask transforms, clipping masks, cached layer effects,
//! non-destructive filter/adjustment layers, and 8K+ support).
use crate::{
    blend::blend_pixel,
    camera_raw::{apply_camera_raw_full, CameraRawSettings},
    curves::CurvesSettings,
    effects::{
        apply_effect_stack, ColorOverlayEffect, EffectStack, GlowEffect, ShadowEffect, StrokeEffect,
    },
    filters::{
        adjust_brightness_contrast, apply_add_noise, apply_bloom_glow, apply_dither,
        apply_exposure, apply_film_grain, apply_gaussian_blur, apply_hue_saturation, apply_levels,
        apply_motion_blur, apply_scanlines, apply_sharpen, apply_vignette, invert, DitherMethod,
        DitherPalette,
    },
    filters_v2::{
        apply_black_and_white, apply_color_balance, apply_lens_correction, apply_pixelate,
        apply_progressive_blur, apply_reduce_noise, apply_retro_print, apply_rgb_split,
        apply_rim_light, apply_tonal_contrast,
    },
    lens::{
        apply_lens_effects, apply_volumetric_light, LensEffectsSettings, VolumetricLightSettings,
    },
    tile::TILE_SIZE,
};
use compositor_core::BlendMode;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const MAX_EFFECT_CACHE_ENTRIES: usize = 64;
const SYNTHETIC_TILE_ID_START: u64 = 1u64 << 62;

pub const DEFAULT_MAX_POOL_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB across revisions
pub const DEFAULT_MAX_REVISION_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB per revision (multi-layer 8K)

const MODES: [BlendMode; 16] = [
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
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

#[cfg(feature = "gpu")]
const HEADER_LEN: usize = 7;
#[cfg(feature = "gpu")]
const RECORD_LEN: usize = 24;
#[cfg(feature = "gpu")]
const FLAG_FLIP_X: u32 = 1;
#[cfg(feature = "gpu")]
const FLAG_FLIP_Y: u32 = 2;
#[cfg(feature = "gpu")]
const FLAG_COLOR_OVERLAY: u32 = 4;
#[cfg(feature = "gpu")]
const FLAG_MASK_FLIP_X: u32 = 8;
#[cfg(feature = "gpu")]
const FLAG_MASK_FLIP_Y: u32 = 16;
#[cfg(feature = "gpu")]
const FLAG_CLIP_TO: u32 = 32;
#[cfg(feature = "gpu")]
const FLAG_BILINEAR: u32 = 64;
#[cfg(feature = "gpu")]
const FLAG_MASK_BILINEAR: u32 = 128;

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Plane {
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<u64>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LayerEffectsSpec {
    #[serde(default)]
    pub outer_glow: Option<GlowEffect>,
    #[serde(default)]
    pub inner_glow: Option<GlowEffect>,
    #[serde(default)]
    pub stroke: Option<StrokeEffect>,
    #[serde(default)]
    pub drop_shadow: Option<ShadowEffect>,
    #[serde(default)]
    pub inner_shadow: Option<ShadowEffect>,
    #[serde(default)]
    pub color_overlay: Option<ColorOverlayEffect>,
    #[serde(default)]
    pub fill_opacity: Option<f32>,
}

impl LayerEffectsSpec {
    fn stack(&self) -> EffectStack {
        EffectStack {
            drop_shadow: self.drop_shadow,
            outer_glow: self.outer_glow,
            stroke: self.stroke,
            color_overlay: self.color_overlay,
            inner_glow: self.inner_glow,
            inner_shadow: self.inner_shadow,
            fill_opacity: self.fill_opacity,
        }
    }

    pub fn has_complex_effect(&self) -> bool {
        self.outer_glow
            .is_some_and(|e| e.enabled && e.size > 0.0 && e.opacity > 0.0)
            || self
                .inner_glow
                .is_some_and(|e| e.enabled && e.size > 0.0 && e.opacity > 0.0)
            || self
                .stroke
                .is_some_and(|e| e.enabled && e.size > 0.0 && e.opacity > 0.0)
            || self
                .drop_shadow
                .is_some_and(|e| e.enabled && e.opacity > 0.0)
            || self
                .inner_shadow
                .is_some_and(|e| e.enabled && e.opacity > 0.0)
            || self
                .fill_opacity
                .is_some_and(|f| f.is_finite() && (f - 1.0).abs() > 1e-4)
            || self
                .color_overlay
                .is_some_and(|e| e.enabled && e.opacity > 0.0)
    }

    pub fn outer_padding(&self) -> u32 {
        let mut pad = 0.0f32;
        if let Some(og) = self.outer_glow {
            if og.enabled && og.opacity > 0.0 && og.size > 0.0 {
                pad = pad.max(og.size * 1.5);
            }
        }
        if let Some(st) = self.stroke {
            if st.enabled && st.opacity > 0.0 && !st.inside && st.size > 0.0 {
                pad = pad.max(st.size + 1.0);
            }
        }
        if let Some(ds) = self.drop_shadow {
            if ds.enabled && ds.opacity > 0.0 {
                pad = pad.max(ds.distance.abs() + ds.blur * 1.5);
            }
        }
        // A blur of `n` pixels has a deviation of n / 2 and ends at three of them
        if pad > 0.0 {
            pad.ceil().min(8192.0) as u32 + 2
        } else {
            0
        }
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FilterLayerOp {
    pub kind: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct Layer {
    #[serde(default)]
    pub pixels: usize,
    #[serde(default)]
    pub mask: Option<usize>,
    #[serde(default)]
    pub offset: [f32; 2],
    #[serde(default)]
    pub mask_offset: [f32; 2],
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub mode: usize,
    #[serde(default)]
    pub rotation_deg: f32,
    #[serde(default)]
    pub flip_x: bool,
    #[serde(default)]
    pub flip_y: bool,
    #[serde(default)]
    pub mask_size: Option<[f32; 2]>,
    #[serde(default)]
    pub mask_rotation_deg: f32,
    #[serde(default)]
    pub mask_flip_x: bool,
    #[serde(default)]
    pub mask_flip_y: bool,
    #[serde(default)]
    pub clip_to: Option<usize>,
    #[serde(default)]
    pub color_overlay: Option<[f32; 4]>,
    #[serde(default)]
    pub effects: Option<LayerEffectsSpec>,
    #[serde(default)]
    pub filter_op: Option<FilterLayerOp>,
}

fn default_opacity() -> f32 {
    1.0
}

#[derive(Deserialize, Clone)]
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

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MutationSummary {
    pub revision_id: u64,
    pub plane_index: usize,
    pub tile_ids: Vec<u64>,
    pub dirty_tile_indices: Vec<usize>,
    pub next_tile_id: u64,
}

#[derive(Clone)]
struct CachedEffectPlane {
    plane: Plane,
    tiles: Vec<(u64, Arc<[u8]>)>,
    pad: u32,
}

struct Frame {
    spec: Revision,
    tiles: HashMap<u64, Arc<[u8]>>,
    base_plane_count: usize,
}

pub struct Timeline {
    frames: HashMap<u64, Arc<Frame>>,
    order: Vec<u64>,
    max_pool_bytes: u64,
    max_revision_bytes: u64,
    effect_cache: HashMap<u64, CachedEffectPlane>,
    effect_order: Vec<u64>,
    next_synth_tile_id: u64,
}

impl Default for Timeline {
    fn default() -> Self {
        Self::with_budget(DEFAULT_MAX_POOL_BYTES, DEFAULT_MAX_REVISION_BYTES)
    }
}

fn valid_size(w: u32, h: u32) -> bool {
    w != 0 && h != 0 && w <= 50000 && h <= 50000 && u64::from(w) * u64::from(h) <= 100_000_000
}

fn validate_scene(planes: &[Plane], scene: &[Layer]) -> Result<(), &'static str> {
    for (idx, layer) in scene.iter().enumerate() {
        let plane_dims = if layer.filter_op.is_some() {
            None
        } else {
            let p = planes.get(layer.pixels).ok_or("Missing plane")?;
            Some((p.width, p.height))
        };
        if let Some(m) = layer.mask {
            let mask = planes.get(m).ok_or("Missing mask")?;
            if mask.width == 0 || mask.height == 0 {
                return Err("Invalid mask dimensions");
            }
            if layer.mask_size.is_none() {
                if let Some((pw, ph)) = plane_dims {
                    if (mask.width, mask.height) != (pw, ph) {
                        return Err("Mask size mismatch");
                    }
                }
            }
        }
        if let Some(sz) = layer.mask_size {
            if !sz[0].is_finite() || !sz[1].is_finite() || sz[0] <= 0.0 || sz[1] <= 0.0 {
                return Err("Invalid mask size");
            }
        }
        if let Some(clip) = layer.clip_to {
            if clip >= idx {
                return Err("Invalid clipping base index");
            }
        }
        if layer.mode >= MODES.len()
            || !layer.opacity.is_finite()
            || !(0.0..=1.0).contains(&layer.opacity)
            || !layer.rotation_deg.is_finite()
            || !layer.mask_rotation_deg.is_finite()
            || layer
                .offset
                .iter()
                .chain(&layer.mask_offset)
                .any(|v| !v.is_finite() || v.abs() > 1_000_000.0)
        {
            return Err("Invalid layer settings");
        }
    }
    Ok(())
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
    pub fn with_budget(max_pool_bytes: u64, max_revision_bytes: u64) -> Self {
        Self {
            frames: HashMap::new(),
            order: Vec::new(),
            max_pool_bytes: max_pool_bytes.max(1024 * 1024),
            max_revision_bytes: max_revision_bytes.max(1024 * 1024),
            effect_cache: HashMap::new(),
            effect_order: Vec::new(),
            next_synth_tile_id: SYNTHETIC_TILE_ID_START,
        }
    }

    pub fn effect_cache_len(&self) -> usize {
        self.effect_cache.len()
    }

    fn hash_effect_key(plane: &Plane, mask: Option<&Plane>, fx: &LayerEffectsSpec) -> u64 {
        // Deterministic FNV-1a 64-bit hash over plane geometry, tile IDs, and effect JSON.
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mix = |h: &mut u64, bytes: &[u8]| {
            for &b in bytes {
                *h ^= u64::from(b);
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        };
        mix(&mut h, &plane.width.to_le_bytes());
        mix(&mut h, &plane.height.to_le_bytes());
        for &tid in &plane.tiles {
            mix(&mut h, &tid.to_le_bytes());
        }
        if let Some(mask) = mask {
            mix(&mut h, b"mask");
            for &tid in &mask.tiles {
                mix(&mut h, &tid.to_le_bytes());
            }
        }
        if let Ok(json) = serde_json::to_vec(fx) {
            mix(&mut h, &json);
        }
        h
    }

    fn bake_effects_into_frame(
        &mut self,
        spec: &mut Revision,
        tiles: &mut HashMap<u64, Arc<[u8]>>,
    ) {
        let Some(mut scene) = spec.scene.take() else {
            return;
        };
        for layer in &mut scene {
            if layer.filter_op.is_some() {
                continue;
            }
            let Some(ref fx) = layer.effects else {
                continue;
            };
            if !fx.has_complex_effect() {
                continue;
            }
            let Some(src_plane) = spec.planes.get(layer.pixels).cloned() else {
                continue;
            };
            // A mask that lies exactly on its layer. One placed apart still hides the finished result.
            let mask = layer
                .mask
                .filter(|_| {
                    layer.mask_size.is_none()
                        && layer.mask_offset == layer.offset
                        && layer.mask_rotation_deg == 0.0
                        && !layer.mask_flip_x
                        && !layer.mask_flip_y
                })
                .and_then(|m| spec.planes.get(m).cloned());
            let key = Self::hash_effect_key(&src_plane, mask.as_ref(), fx);
            let cached = if let Some(hit) = self.effect_cache.get(&key).cloned() {
                hit
            } else {
                let mut pad = fx.outer_padding();
                // Huge shadows of huge layers are cut off sooner than they fill the memory
                while pad > 256
                    && u64::from(src_plane.width + pad * 2) * u64::from(src_plane.height + pad * 2)
                        > 200_000_000
                {
                    pad = pad * 3 / 4;
                }
                let out_w = src_plane.width + pad * 2;
                let out_h = src_plane.height + pad * 2;
                let out_w_usize = out_w as usize;
                let mut buf = vec![0u8; out_w_usize * out_h as usize * 4];
                for (tid, tx, ty, tw, th) in src_plane.layout() {
                    if let Some(tile) = tiles.get(&tid) {
                        for row in 0..th {
                            let dst_off =
                                ((ty + row + pad as usize) * out_w_usize + (tx + pad as usize)) * 4;
                            let src_off = row * tw * 4;
                            buf[dst_off..dst_off + tw * 4]
                                .copy_from_slice(&tile[src_off..src_off + tw * 4]);
                        }
                    }
                }

                if let Some(mask) = &mask {
                    // Effects follow the part of the layer its mask shows
                    for (tid, tx, ty, tw, th) in mask.layout() {
                        let Some(tile) = tiles.get(&tid) else {
                            continue;
                        };
                        for row in 0..th {
                            let start =
                                ((ty + row + pad as usize) * out_w_usize + (tx + pad as usize)) * 4;
                            let line = &mut buf[start..start + tw * 4];
                            let cover = &tile[row * tw * 4..(row + 1) * tw * 4];
                            for (px, m) in line
                                .as_chunks_mut::<4>()
                                .0
                                .iter_mut()
                                .zip(cover.as_chunks::<4>().0)
                            {
                                px[3] = ((px[3] as u32 * m[3] as u32 + 127) / 255) as u8;
                            }
                        }
                    }
                }
                apply_effect_stack(&mut buf, out_w, out_h, &fx.stack());

                // Tile the baked effect plane for standard CPU + WGSL compositing.
                let cols = out_w_usize.div_ceil(TILE_SIZE);
                let rows = (out_h as usize).div_ceil(TILE_SIZE);
                let mut synth_ids = Vec::with_capacity(cols * rows);
                let mut synth_tiles = Vec::with_capacity(cols * rows);
                for ty in 0..rows {
                    let y0 = ty * TILE_SIZE;
                    let th = (out_h as usize - y0).min(TILE_SIZE);
                    for tx in 0..cols {
                        let x0 = tx * TILE_SIZE;
                        let tw = (out_w_usize - x0).min(TILE_SIZE);
                        let mut tile_bytes = Vec::with_capacity(tw * th * 4);
                        for row in 0..th {
                            let start = ((y0 + row) * out_w_usize + x0) * 4;
                            tile_bytes.extend_from_slice(&buf[start..start + tw * 4]);
                        }
                        let tid = self.next_synth_tile_id;
                        self.next_synth_tile_id = self
                            .next_synth_tile_id
                            .wrapping_add(1)
                            .max(SYNTHETIC_TILE_ID_START);
                        synth_ids.push(tid);
                        synth_tiles.push((tid, Arc::<[u8]>::from(tile_bytes)));
                    }
                }
                let entry = CachedEffectPlane {
                    plane: Plane {
                        width: out_w,
                        height: out_h,
                        tiles: synth_ids,
                    },
                    tiles: synth_tiles,
                    pad,
                };
                if self.effect_cache.len() >= MAX_EFFECT_CACHE_ENTRIES {
                    if let Some(oldest) = self.effect_order.first().copied() {
                        self.effect_order.remove(0);
                        self.effect_cache.remove(&oldest);
                    }
                }
                self.effect_cache.insert(key, entry.clone());
                self.effect_order.push(key);
                entry
            };

            let synth_plane_idx = spec.planes.len();
            spec.planes.push(cached.plane);
            for (tid, arc) in cached.tiles {
                tiles.insert(tid, arc);
            }
            layer.pixels = synth_plane_idx;
            layer.offset[0] -= cached.pad as f32;
            layer.offset[1] -= cached.pad as f32;
            layer.color_overlay = None;
            layer.effects = None;
            if mask.is_some() {
                layer.mask = None;
            }
        }
        spec.scene = Some(scene);
    }

    pub fn memory_bytes(&self) -> u64 {
        let mut seen = HashSet::new();
        let mut total = 0u64;
        for frame in self.frames.values() {
            for (&id, tile) in &frame.tiles {
                if seen.insert(id) {
                    total += tile.len() as u64;
                }
            }
        }
        total
    }

    pub fn revision_ids(&self) -> Vec<u64> {
        self.order.clone()
    }

    fn enforce_budget(&mut self, keep_id: u64) {
        while self.frames.len() > 1 && self.memory_bytes() > self.max_pool_bytes {
            if let Some(pos) = self.order.iter().position(|&id| id != keep_id) {
                let victim = self.order.remove(pos);
                self.frames.remove(&victim);
            } else {
                break;
            }
        }
    }

    fn insert_frame(&mut self, retain: &[u64], mut frame: Frame) {
        self.bake_effects_into_frame(&mut frame.spec, &mut frame.tiles);
        let id = frame.spec.id;
        self.frames.retain(|existing, _| retain.contains(existing));
        self.order.retain(|existing| retain.contains(existing));
        self.frames.insert(id, Arc::new(frame));
        self.order.push(id);
        self.enforce_budget(id);
    }

    pub fn commit(&mut self, spec: Revision, raw: &[u8]) -> Result<(), &'static str> {
        if self.frames.contains_key(&spec.id)
            || spec.retain.len() > 256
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
            if total > self.max_revision_bytes {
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
            validate_scene(&spec.planes, scene)?;
        }
        let retain = spec.retain.clone();
        let base_plane_count = spec.planes.len();
        self.insert_frame(
            &retain,
            Frame {
                spec,
                tiles,
                base_plane_count,
            },
        );
        Ok(())
    }

    /// Creates a new revision from `base_id` with updated scene descriptors (transforms,
    /// visibility, opacity, blend mode, layer order) in O(1) without copying or uploading tiles.
    pub fn update_scene(
        &mut self,
        base_id: u64,
        new_id: u64,
        scene: Option<Vec<Layer>>,
        retain: Vec<u64>,
    ) -> Result<(), &'static str> {
        if self.frames.contains_key(&new_id) || retain.len() > 256 {
            return Err("Invalid revision");
        }
        let base = self
            .frames
            .get(&base_id)
            .cloned()
            .ok_or("Base revision unavailable")?;
        let base_planes = base.spec.planes[..base.base_plane_count].to_vec();
        if let Some(ref s) = scene {
            validate_scene(&base_planes, s)?;
        }
        let spec = Revision {
            id: new_id,
            width: base.spec.width,
            height: base.spec.height,
            planes: base_planes,
            scene,
            retain: retain.clone(),
            uploads: Vec::new(),
        };
        let tiles = base.tiles.clone();
        let base_plane_count = base.base_plane_count;
        self.insert_frame(
            &retain,
            Frame {
                spec,
                tiles,
                base_plane_count,
            },
        );
        Ok(())
    }

    /// Mutates a single plane directly in Rust, producing a new revision that reuses
    /// unchanged `Arc<[u8]>` tiles (COW) and allocates new tile IDs only for dirty tiles.
    pub fn mutate_plane<F>(
        &mut self,
        base_id: u64,
        new_id: u64,
        plane_index: usize,
        retain: Vec<u64>,
        mut next_tile_id: u64,
        mutate: F,
    ) -> Result<MutationSummary, String>
    where
        F: FnOnce(&mut [u8], u32, u32) -> Result<(), String>,
    {
        if self.frames.contains_key(&new_id) || retain.len() > 256 {
            return Err("Invalid revision".into());
        }
        let base = self
            .frames
            .get(&base_id)
            .cloned()
            .ok_or_else(|| "Base revision unavailable".to_string())?;
        let base_plane = base
            .spec
            .planes
            .get(plane_index)
            .ok_or_else(|| "Missing plane".to_string())?;
        let pw = base_plane.width as usize;
        let ph = base_plane.height as usize;

        // Materialize contiguous RGBA buffer from the plane's COW tiles.
        let mut rgba = vec![0u8; pw * ph * 4];
        for (id, x, y, w, h) in base_plane.layout() {
            let tile = &base.tiles[&id];
            for row in 0..h {
                let dst = ((y + row) * pw + x) * 4;
                let src = row * w * 4;
                rgba[dst..dst + w * 4].copy_from_slice(&tile[src..src + w * 4]);
            }
        }

        // Execute Rust-native pixel mutation in place.
        mutate(&mut rgba, base_plane.width, base_plane.height)?;

        // Re-tile with COW deduplication: untouched tiles keep their original ID & Arc.
        let mut new_tile_ids = Vec::with_capacity(base_plane.tiles.len());
        let mut dirty_tile_indices = Vec::new();
        let mut new_tiles = base.tiles.clone();
        let mut scratch = Vec::new();

        for (tile_idx, (old_id, x, y, w, h)) in base_plane.layout().enumerate() {
            scratch.clear();
            scratch.reserve(w * h * 4);
            for row in 0..h {
                let start = ((y + row) * pw + x) * 4;
                scratch.extend_from_slice(&rgba[start..start + w * 4]);
            }
            let old_tile = &base.tiles[&old_id];
            if old_tile.as_ref() == scratch.as_slice() {
                new_tile_ids.push(old_id);
            } else {
                let fresh_id = next_tile_id;
                next_tile_id = next_tile_id.wrapping_add(1).max(1);
                new_tiles.insert(fresh_id, Arc::<[u8]>::from(scratch.as_slice()));
                new_tile_ids.push(fresh_id);
                dirty_tile_indices.push(tile_idx);
            }
        }

        let mut new_planes = base.spec.planes[..base.base_plane_count].to_vec();
        new_planes[plane_index].tiles = new_tile_ids.clone();

        // Prune tiles no longer referenced by any base plane in the new revision.
        let referenced: HashSet<u64> = new_planes
            .iter()
            .flat_map(|p| p.tiles.iter().copied())
            .collect();
        new_tiles.retain(|id, _| referenced.contains(id));

        let base_plane_count = new_planes.len();
        let spec = Revision {
            id: new_id,
            width: base.spec.width,
            height: base.spec.height,
            planes: new_planes,
            scene: base.spec.scene.clone(),
            retain: retain.clone(),
            uploads: Vec::new(),
        };
        self.insert_frame(
            &retain,
            Frame {
                spec,
                tiles: new_tiles,
                base_plane_count,
            },
        );
        Ok(MutationSummary {
            revision_id: new_id,
            plane_index,
            tile_ids: new_tile_ids,
            dirty_tile_indices,
            next_tile_id,
        })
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

#[inline(always)]
fn is_integer_f32(v: f32) -> bool {
    (v - v.round()).abs() < 1e-4
}

#[derive(Clone, Copy)]
struct LocalTransform {
    ox: f32,
    oy: f32,
    w: f32,
    h: f32,
    cos_inv: f32,
    sin_inv: f32,
    flip_x: bool,
    flip_y: bool,
}

#[inline(always)]
fn transform_to_local(px: f32, py: f32, tr: LocalTransform) -> (f32, f32) {
    let cx = tr.ox + tr.w * 0.5;
    let cy = tr.oy + tr.h * 0.5;
    let dx = px - cx;
    let dy = py - cy;
    let mut rx = dx * tr.cos_inv - dy * tr.sin_inv;
    let mut ry = dx * tr.sin_inv + dy * tr.cos_inv;
    if tr.flip_x {
        rx = -rx;
    }
    if tr.flip_y {
        ry = -ry;
    }
    (rx + tr.w * 0.5, ry + tr.h * 0.5)
}

struct PreparedLayer {
    pixels: usize,
    mask: Option<usize>,
    w: f32,
    h: f32,
    ox: f32,
    oy: f32,
    cos_inv: f32,
    sin_inv: f32,
    flip_x: bool,
    flip_y: bool,
    bilinear: bool,
    mw: f32,
    mh: f32,
    mox: f32,
    moy: f32,
    msx: f32,
    msy: f32,
    m_cos_inv: f32,
    m_sin_inv: f32,
    m_flip_x: bool,
    m_flip_y: bool,
    m_bilinear: bool,
    opacity: f32,
    mode: BlendMode,
    clip_to: Option<usize>,
    color_overlay: Option<[f32; 4]>,
}

impl Snapshot {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.0.spec.width, self.0.spec.height)
    }

    pub fn restore(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for p in &self.0.spec.planes[..self.0.base_plane_count] {
            for id in &p.tiles {
                out.extend_from_slice(&self.0.tiles[id]);
            }
        }
        out
    }

    pub fn plane_rgba(&self, plane_index: usize) -> Option<(u32, u32, Vec<u8>)> {
        let p = self.0.spec.planes.get(plane_index)?;
        let pw = p.width as usize;
        let ph = p.height as usize;
        let mut out = vec![0u8; pw * ph * 4];
        for (id, x, y, w, h) in p.layout() {
            let tile = &self.0.tiles[&id];
            for row in 0..h {
                let dst = ((y + row) * pw + x) * 4;
                let src = row * w * 4;
                out[dst..dst + w * 4].copy_from_slice(&tile[src..src + w * 4]);
            }
        }
        Some((p.width, p.height, out))
    }

    #[inline(always)]
    fn pixel(&self, plane: usize, x: i32, y: i32) -> [u8; 4] {
        let p = &self.0.spec.planes[plane];
        if x < 0 || y < 0 || x >= p.width as i32 || y >= p.height as i32 {
            return [0; 4];
        }
        let (x, y) = (x as usize, y as usize);
        let width = p.width as usize;
        let index = y / TILE_SIZE * width.div_ceil(TILE_SIZE) + x / TILE_SIZE;
        let stride = TILE_SIZE.min(width - x / TILE_SIZE * TILE_SIZE);
        let i = ((y % TILE_SIZE) * stride + x % TILE_SIZE) * 4;
        let slice = &self.0.tiles[&p.tiles[index]][i..i + 4];
        [slice[0], slice[1], slice[2], slice[3]]
    }

    #[inline(always)]
    fn sample_bilinear(&self, plane: usize, u: f32, v: f32) -> [u8; 4] {
        let p = &self.0.spec.planes[plane];
        let wf = p.width as f32;
        let hf = p.height as f32;
        if u < -0.5 || v < -0.5 || u >= wf + 0.5 || v >= hf + 0.5 {
            return [0; 4];
        }
        let fx = u - 0.5;
        let fy = v - 0.5;
        let x0 = fx.floor() as i32;
        let y0 = fy.floor() as i32;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let c00 = self.pixel(plane, x0, y0);
        let c10 = self.pixel(plane, x0 + 1, y0);
        let c01 = self.pixel(plane, x0, y0 + 1);
        let c11 = self.pixel(plane, x0 + 1, y0 + 1);

        let w00 = (1.0 - tx) * (1.0 - ty);
        let w10 = tx * (1.0 - ty);
        let w01 = (1.0 - tx) * ty;
        let w11 = tx * ty;

        let a00 = c00[3] as f32 / 255.0;
        let a10 = c10[3] as f32 / 255.0;
        let a01 = c01[3] as f32 / 255.0;
        let a11 = c11[3] as f32 / 255.0;

        let out_a = a00 * w00 + a10 * w10 + a01 * w01 + a11 * w11;
        if out_a <= 1e-6 {
            return [0; 4];
        }
        let mut out = [0u8; 4];
        for ch in 0..3 {
            let p_ch = (c00[ch] as f32 / 255.0) * a00 * w00
                + (c10[ch] as f32 / 255.0) * a10 * w10
                + (c01[ch] as f32 / 255.0) * a01 * w01
                + (c11[ch] as f32 / 255.0) * a11 * w11;
            out[ch] = ((p_ch / out_a).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        out[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
        out
    }

    fn prepare_layers(&self, scene: &[Layer]) -> Vec<PreparedLayer> {
        let spec = &self.0.spec;
        scene
            .iter()
            .map(|l| {
                let (pw, ph) = spec
                    .planes
                    .get(l.pixels)
                    .map_or((0.0, 0.0), |p| (p.width as f32, p.height as f32));
                let rad = -l.rotation_deg.to_radians();
                let (sin_inv, cos_inv) = rad.sin_cos();
                let bilinear = l.rotation_deg.abs() > 1e-4
                    || !is_integer_f32(l.offset[0])
                    || !is_integer_f32(l.offset[1]);
                let (mw, mh, msx, msy, m_cos_inv, m_sin_inv, m_bilinear) =
                    if let Some(m_idx) = l.mask {
                        let mp = &spec.planes[m_idx];
                        let target = l.mask_size.unwrap_or([mp.width as f32, mp.height as f32]);
                        let sx = mp.width as f32 / target[0].max(1e-6);
                        let sy = mp.height as f32 / target[1].max(1e-6);
                        let mrad = -l.mask_rotation_deg.to_radians();
                        let (ms, mc) = mrad.sin_cos();
                        let mb = l.mask_rotation_deg.abs() > 1e-4
                            || (sx - 1.0).abs() > 1e-4
                            || (sy - 1.0).abs() > 1e-4
                            || !is_integer_f32(l.mask_offset[0])
                            || !is_integer_f32(l.mask_offset[1]);
                        (mp.width as f32, mp.height as f32, sx, sy, mc, ms, mb)
                    } else {
                        (0.0, 0.0, 1.0, 1.0, 1.0, 0.0, false)
                    };
                PreparedLayer {
                    pixels: l.pixels,
                    mask: l.mask,
                    w: pw,
                    h: ph,
                    ox: l.offset[0],
                    oy: l.offset[1],
                    cos_inv,
                    sin_inv,
                    flip_x: l.flip_x,
                    flip_y: l.flip_y,
                    bilinear,
                    mw,
                    mh,
                    mox: l.mask_offset[0],
                    moy: l.mask_offset[1],
                    msx,
                    msy,
                    m_cos_inv,
                    m_sin_inv,
                    m_flip_x: l.mask_flip_x,
                    m_flip_y: l.mask_flip_y,
                    m_bilinear,
                    opacity: l.opacity,
                    mode: MODES[l.mode],
                    clip_to: l.clip_to,
                    color_overlay: l.color_overlay,
                }
            })
            .collect()
    }

    #[inline(always)]
    fn sample_prepared(&self, l: &PreparedLayer, doc_x: i32, doc_y: i32) -> ([u8; 4], f32) {
        let src = if !l.bilinear {
            let mut lx = doc_x - l.ox.round() as i32;
            let mut ly = doc_y - l.oy.round() as i32;
            if l.flip_x {
                lx = l.w as i32 - 1 - lx;
            }
            if l.flip_y {
                ly = l.h as i32 - 1 - ly;
            }
            self.pixel(l.pixels, lx, ly)
        } else {
            let (u, v) = transform_to_local(
                doc_x as f32 + 0.5,
                doc_y as f32 + 0.5,
                LocalTransform {
                    ox: l.ox,
                    oy: l.oy,
                    w: l.w,
                    h: l.h,
                    cos_inv: l.cos_inv,
                    sin_inv: l.sin_inv,
                    flip_x: l.flip_x,
                    flip_y: l.flip_y,
                },
            );
            self.sample_bilinear(l.pixels, u, v)
        };
        if src[3] == 0 {
            return ([0; 4], 0.0);
        }
        let mask_cov = if let Some(m) = l.mask {
            if !l.m_bilinear {
                let mut mx = doc_x - l.mox.round() as i32;
                let mut my = doc_y - l.moy.round() as i32;
                if l.m_flip_x {
                    mx = l.mw as i32 - 1 - mx;
                }
                if l.m_flip_y {
                    my = l.mh as i32 - 1 - my;
                }
                self.pixel(m, mx, my)[3] as f32 / 255.0
            } else {
                let target_w = l.mw / l.msx.max(1e-6);
                let target_h = l.mh / l.msy.max(1e-6);
                let (mu, mv) = transform_to_local(
                    doc_x as f32 + 0.5,
                    doc_y as f32 + 0.5,
                    LocalTransform {
                        ox: l.mox,
                        oy: l.moy,
                        w: target_w,
                        h: target_h,
                        cos_inv: l.m_cos_inv,
                        sin_inv: l.m_sin_inv,
                        flip_x: l.m_flip_x,
                        flip_y: l.m_flip_y,
                    },
                );
                self.sample_bilinear(m, mu * l.msx, mv * l.msy)[3] as f32 / 255.0
            }
        } else {
            1.0
        };
        (src, mask_cov)
    }

    #[inline(always)]
    fn sample_mask_cov(&self, l: &PreparedLayer, doc_x: i32, doc_y: i32) -> f32 {
        let Some(m) = l.mask else {
            return 1.0;
        };
        if !l.m_bilinear {
            let mut mx = doc_x - l.mox.round() as i32;
            let mut my = doc_y - l.moy.round() as i32;
            if l.m_flip_x {
                mx = l.mw as i32 - 1 - mx;
            }
            if l.m_flip_y {
                my = l.mh as i32 - 1 - my;
            }
            self.pixel(m, mx, my)[3] as f32 / 255.0
        } else {
            let target_w = l.mw / l.msx.max(1e-6);
            let target_h = l.mh / l.msy.max(1e-6);
            let (mu, mv) = transform_to_local(
                doc_x as f32 + 0.5,
                doc_y as f32 + 0.5,
                LocalTransform {
                    ox: l.mox,
                    oy: l.moy,
                    w: target_w,
                    h: target_h,
                    cos_inv: l.m_cos_inv,
                    sin_inv: l.m_sin_inv,
                    flip_x: l.m_flip_x,
                    flip_y: l.m_flip_y,
                },
            );
            self.sample_bilinear(m, mu * l.msx, mv * l.msy)[3] as f32 / 255.0
        }
    }

    fn composite_cpu_layers(
        &self,
        frame: &mut [u8],
        prepared: &[PreparedLayer],
        range: std::ops::Range<usize>,
        rx: i32,
        ry: i32,
        rw: u32,
    ) {
        if range.is_empty() {
            return;
        }
        let rw_usize = rw as usize;
        frame
            .par_chunks_exact_mut(4)
            .enumerate()
            .for_each(|(i, dst)| {
                let doc_x = rx + (i % rw_usize) as i32;
                let doc_y = ry + (i / rw_usize) as i32;
                for layer_idx in range.clone() {
                    let l = &prepared[layer_idx];
                    let (mut src, mask_cov) = self.sample_prepared(l, doc_x, doc_y);
                    if src[3] == 0 || mask_cov <= 0.0 {
                        continue;
                    }
                    let mut clip_cov = 1.0f32;
                    let mut cur = layer_idx;
                    for _ in 0..8 {
                        let Some(base_idx) = prepared[cur].clip_to else {
                            break;
                        };
                        if base_idx >= cur {
                            break;
                        }
                        let base = &prepared[base_idx];
                        let (base_src, base_mask) = self.sample_prepared(base, doc_x, doc_y);
                        clip_cov *= (base_src[3] as f32 / 255.0) * base_mask * base.opacity;
                        if clip_cov <= 0.0 {
                            break;
                        }
                        cur = base_idx;
                    }
                    if clip_cov <= 0.0 {
                        continue;
                    }
                    if let Some([or, og, ob, oa]) = l.color_overlay {
                        let oa = oa.clamp(0.0, 1.0);
                        src[0] = ((src[0] as f32 / 255.0 * (1.0 - oa) + or * oa).clamp(0.0, 1.0)
                            * 255.0)
                            .round() as u8;
                        src[1] = ((src[1] as f32 / 255.0 * (1.0 - oa) + og * oa).clamp(0.0, 1.0)
                            * 255.0)
                            .round() as u8;
                        src[2] = ((src[2] as f32 / 255.0 * (1.0 - oa) + ob * oa).clamp(0.0, 1.0)
                            * 255.0)
                            .round() as u8;
                    }
                    blend_pixel(dst, &src, mask_cov * clip_cov * l.opacity, l.mode);
                }
            });
    }

    pub fn composite(&self, allow_gpu: bool) -> Option<(Vec<u8>, bool)> {
        let spec = &self.0.spec;
        self.composite_region(0, 0, spec.width, spec.height, allow_gpu)
    }

    pub fn composite_region(
        &self,
        rx: i32,
        ry: i32,
        rw: u32,
        rh: u32,
        allow_gpu: bool,
    ) -> Option<(Vec<u8>, bool)> {
        let spec = &self.0.spec;
        let scene = spec.scene.as_ref()?;
        if rw == 0 || rh == 0 {
            return Some((Vec::new(), false));
        }

        let has_filter_layers = scene.iter().any(|l| l.filter_op.is_some());
        if !has_filter_layers {
            #[cfg(feature = "gpu")]
            if allow_gpu {
                if let Some(frame) = self.gpu_region_banded(scene, rx, ry, rw, rh) {
                    return Some((frame, true));
                }
            }
            let _ = allow_gpu;
            let prepared = self.prepare_layers(scene);
            let mut frame = vec![0u8; rw as usize * rh as usize * 4];
            self.composite_cpu_layers(&mut frame, &prepared, 0..prepared.len(), rx, ry, rw);
            return Some((frame, false));
        }

        // Segmented native compositing when non-destructive Filter / Adjustment Layers are present:
        // initial normal layer run uses GPU when available, each Filter/Adjustment Layer executes
        // directly in Rayon Rust with mask + opacity, and upper layers composite cleanly on top.
        let prepared = self.prepare_layers(scene);
        let mut frame = vec![0u8; rw as usize * rh as usize * 4];
        #[cfg(feature = "gpu")]
        let mut used_gpu = false;
        #[cfg(not(feature = "gpu"))]
        let used_gpu = false;
        let mut seg_start = 0usize;
        #[cfg(feature = "gpu")]
        let mut first_segment = true;

        for (idx, layer) in scene.iter().enumerate() {
            let Some(ref filter_op) = layer.filter_op else {
                continue;
            };
            if seg_start < idx {
                #[cfg(feature = "gpu")]
                let mut segment_done_gpu = false;
                #[cfg(not(feature = "gpu"))]
                let segment_done_gpu = false;
                #[cfg(feature = "gpu")]
                if allow_gpu && first_segment {
                    if let Some(gpu_frame) =
                        self.gpu_region_banded(&scene[seg_start..idx], rx, ry, rw, rh)
                    {
                        frame = gpu_frame;
                        used_gpu = true;
                        segment_done_gpu = true;
                    }
                }
                if !segment_done_gpu {
                    self.composite_cpu_layers(&mut frame, &prepared, seg_start..idx, rx, ry, rw);
                }
            }
            #[cfg(feature = "gpu")]
            {
                first_segment = false;
            }

            let op_alpha = layer.opacity.clamp(0.0, 1.0);
            if op_alpha > 0.0 {
                let mut filtered = frame.clone();
                apply_filter_layer_op(&mut filtered, rw, rh, filter_op);
                let prep = &prepared[idx];
                let rw_usize = rw as usize;
                frame
                    .par_chunks_exact_mut(4)
                    .zip(filtered.par_chunks_exact(4))
                    .enumerate()
                    .for_each(|(i, (dst, flt))| {
                        let doc_x = rx + (i % rw_usize) as i32;
                        let doc_y = ry + (i / rw_usize) as i32;
                        let m = self.sample_mask_cov(prep, doc_x, doc_y);
                        let a = op_alpha * m;
                        if a <= 0.0 {
                            return;
                        }
                        if a >= 0.9999 {
                            dst.copy_from_slice(flt);
                        } else {
                            for c in 0..4 {
                                dst[c] = (dst[c] as f32 + (flt[c] as f32 - dst[c] as f32) * a)
                                    .round()
                                    .clamp(0.0, 255.0)
                                    as u8;
                            }
                        }
                    });
            }
            seg_start = idx + 1;
        }

        if seg_start < scene.len() {
            self.composite_cpu_layers(&mut frame, &prepared, seg_start..scene.len(), rx, ry, rw);
        }

        let _ = allow_gpu;
        Some((frame, used_gpu))
    }

    #[cfg(feature = "gpu")]
    fn gpu_region_banded(
        &self,
        scene: &[Layer],
        rx: i32,
        ry: i32,
        rw: u32,
        rh: u32,
    ) -> Option<Vec<u8>> {
        let max_binding = crate::gpu::max_binding_bytes()?;
        let row_bytes = u64::from(rw) * 4;
        if row_bytes == 0 || row_bytes > max_binding {
            return None;
        }
        // Choose band height so output fits comfortably under max_binding, and
        // input strip packing also scales cleanly for multi-layer 8K+ documents.
        let max_out_rows = (max_binding / row_bytes).clamp(1, u64::from(rh)) as u32;
        let full_planes_bytes: u64 = self
            .0
            .spec
            .planes
            .iter()
            .map(|p| u64::from(p.width) * u64::from(p.height) * 4)
            .sum();
        let header_bytes = (HEADER_LEN + RECORD_LEN * scene.len()) as u64 * 4;

        // Fast single-pass path when full planes + full output fit inside device limits.
        if header_bytes + full_planes_bytes <= max_binding
            && u64::from(rw) * u64::from(rh) * 4 <= max_binding
        {
            let packed = self.pack_gpu_band(scene, rx, ry, rw, rh, false)?;
            return crate::gpu::render(&packed, rw, rh);
        }

        // Band-sliced path for 8K+ or large multi-layer scenes exceeding single-buffer limit.
        let mut band_h = max_out_rows.clamp(1, 512);
        loop {
            let mut full_out = Vec::with_capacity(rw as usize * rh as usize * 4);
            let mut y = 0u32;
            let mut ok = true;
            while y < rh {
                let h = (rh - y).min(band_h);
                let Some(packed) = self.pack_gpu_band(scene, rx, ry + y as i32, rw, h, true) else {
                    ok = false;
                    break;
                };
                if packed.len() as u64 > max_binding {
                    ok = false;
                    break;
                }
                let band_pixels = crate::gpu::render(&packed, rw, h)?;
                full_out.extend_from_slice(&band_pixels);
                y += h;
            }
            if ok {
                return Some(full_out);
            }
            if band_h <= 32 {
                return None;
            }
            band_h /= 2;
        }
    }

    #[cfg(feature = "gpu")]
    fn pack_gpu_band(
        &self,
        scene: &[Layer],
        rx: i32,
        ry: i32,
        rw: u32,
        rh: u32,
        strip_planes: bool,
    ) -> Option<Vec<u8>> {
        let spec = &self.0.spec;
        let prepared = self.prepare_layers(scene);

        // Compute per-plane vertical row ranges needed for this band when strip_planes is active.
        let mut plane_ranges: Vec<(u32, u32)> = spec.planes.iter().map(|p| (0, p.height)).collect();
        if strip_planes {
            let mut need_full = vec![false; spec.planes.len()];
            let mut min_y = vec![u32::MAX; spec.planes.len()];
            let mut max_y = vec![0u32; spec.planes.len()];
            for l in &prepared {
                if l.bilinear || l.flip_y {
                    need_full[l.pixels] = true;
                } else {
                    let y0 = (ry - l.oy.round() as i32 - 1).max(0) as u32;
                    let y1 = (ry + rh as i32 - l.oy.round() as i32 + 2)
                        .clamp(0, spec.planes[l.pixels].height as i32)
                        as u32;
                    min_y[l.pixels] = min_y[l.pixels].min(y0);
                    max_y[l.pixels] = max_y[l.pixels].max(y1);
                }
                if let Some(m) = l.mask {
                    if l.m_bilinear || l.m_flip_y {
                        need_full[m] = true;
                    } else {
                        let y0 = (ry - l.moy.round() as i32 - 1).max(0) as u32;
                        let y1 = (ry + rh as i32 - l.moy.round() as i32 + 2)
                            .clamp(0, spec.planes[m].height as i32)
                            as u32;
                        min_y[m] = min_y[m].min(y0);
                        max_y[m] = max_y[m].max(y1);
                    }
                }
            }
            for (idx, p) in spec.planes.iter().enumerate() {
                if need_full[idx] || min_y[idx] >= max_y[idx] {
                    plane_ranges[idx] = if need_full[idx] {
                        (0, p.height)
                    } else {
                        (0, 1)
                    };
                } else {
                    plane_ranges[idx] = (min_y[idx], max_y[idx].min(p.height));
                }
            }
        }

        let header_words = HEADER_LEN + RECORD_LEN * scene.len();
        let pixel_bytes: usize = spec
            .planes
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                let (y0, y1) = plane_ranges[idx];
                p.width as usize * (y1 - y0) as usize * 4
            })
            .sum();
        let total_bytes = header_words * 4 + pixel_bytes;
        let mut packed = vec![0u8; total_bytes];

        let mut offsets = Vec::with_capacity(spec.planes.len());
        let mut base = header_words * 4;
        for (idx, p) in spec.planes.iter().enumerate() {
            let (y0, y1) = plane_ranges[idx];
            offsets.push((base / 4) as u32);
            let strip_h = (y1 - y0) as usize;
            let pw = p.width as usize;
            for (id, tx, ty, tw, th) in p.layout() {
                let tile_y0 = ty.max(y0 as usize);
                let tile_y1 = (ty + th).min(y1 as usize);
                if tile_y0 >= tile_y1 {
                    continue;
                }
                let tile = &self.0.tiles[&id];
                for py in tile_y0..tile_y1 {
                    let src_row = (py - ty) * tw * 4;
                    let dst_row = base + ((py - y0 as usize) * pw + tx) * 4;
                    packed[dst_row..dst_row + tw * 4]
                        .copy_from_slice(&tile[src_row..src_row + tw * 4]);
                }
            }
            base += pw * strip_h * 4;
        }

        let mut cursor = 0usize;
        let mut push = |v: u32| {
            packed[cursor..cursor + 4].copy_from_slice(&v.to_le_bytes());
            cursor += 4;
        };
        push(rw);
        push(rh);
        push(scene.len() as u32);
        push(rx as u32);
        push(ry as u32);
        push(spec.width);
        push(spec.height);

        for (l, prep) in scene.iter().zip(&prepared) {
            let p = &spec.planes[l.pixels];
            let (py0, py1) = plane_ranges[l.pixels];
            let eff_oy = l.offset[1] + py0 as f32;
            let mut flags = 0u32;
            if prep.flip_x {
                flags |= FLAG_FLIP_X;
            }
            if prep.flip_y {
                flags |= FLAG_FLIP_Y;
            }
            if prep.color_overlay.is_some() {
                flags |= FLAG_COLOR_OVERLAY;
            }
            if prep.m_flip_x {
                flags |= FLAG_MASK_FLIP_X;
            }
            if prep.m_flip_y {
                flags |= FLAG_MASK_FLIP_Y;
            }
            if prep.clip_to.is_some() {
                flags |= FLAG_CLIP_TO;
            }
            if prep.bilinear {
                flags |= FLAG_BILINEAR;
            }
            if prep.m_bilinear {
                flags |= FLAG_MASK_BILINEAR;
            }

            let (m_off, mw, mh, eff_moy) = if let Some(m) = l.mask {
                let mp = &spec.planes[m];
                let (my0, my1) = plane_ranges[m];
                (
                    offsets[m],
                    mp.width,
                    my1 - my0,
                    l.mask_offset[1] + my0 as f32,
                )
            } else {
                (0, 0, 0, 0.0)
            };
            let ov = prep.color_overlay.unwrap_or([0.0; 4]);

            for v in [
                offsets[l.pixels],
                p.width,
                py1 - py0,
                l.offset[0].to_bits(),
                eff_oy.to_bits(),
                l.opacity.to_bits(),
                l.mode as u32,
                flags,
                prep.cos_inv.to_bits(),
                prep.sin_inv.to_bits(),
                m_off,
                mw,
                mh,
                l.mask_offset[0].to_bits(),
                eff_moy.to_bits(),
                prep.msx.to_bits(),
                prep.msy.to_bits(),
                prep.m_cos_inv.to_bits(),
                prep.m_sin_inv.to_bits(),
                prep.clip_to.unwrap_or(0) as u32,
                ov[0].to_bits(),
                ov[1].to_bits(),
                ov[2].to_bits(),
                ov[3].to_bits(),
            ] {
                push(v);
            }
        }
        Some(packed)
    }
}

fn param_f32(params: &serde_json::Value, key: &str, default: f32) -> f32 {
    params
        .get(key)
        .and_then(serde_json::Value::as_f64)
        .map_or(default, |v| v as f32)
}

fn param_bool(params: &serde_json::Value, key: &str, default: bool) -> bool {
    params
        .get(key)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(default)
}

fn param_vec3(params: &serde_json::Value, key: &str, default: [f32; 3]) -> [f32; 3] {
    let Some(arr) = params.get(key).and_then(serde_json::Value::as_array) else {
        return default;
    };
    if arr.len() < 3 {
        return default;
    }
    [
        arr[0].as_f64().unwrap_or(f64::from(default[0])) as f32,
        arr[1].as_f64().unwrap_or(f64::from(default[1])) as f32,
        arr[2].as_f64().unwrap_or(f64::from(default[2])) as f32,
    ]
}

/// Applies a non-destructive Filter Layer or Adjustment Layer operation in-place on `buf`.
pub fn apply_filter_layer_op(buf: &mut [u8], width: u32, height: u32, op: &FilterLayerOp) {
    let kind = op.kind.to_ascii_lowercase().replace(['_', ' '], "-");
    let p = &op.params;
    match kind.as_str() {
        "gaussian-blur" | "blur" => {
            apply_gaussian_blur(
                buf,
                width,
                height,
                param_f32(p, "radius", 8.0),
                param_bool(p, "preserveTransparency", false),
            );
        }
        "motion-blur" => {
            apply_motion_blur(
                buf,
                width,
                height,
                param_f32(p, "angle", 0.0),
                param_f32(p, "distance", 12.0),
            );
        }
        "progressive-blur" => {
            apply_progressive_blur(
                buf,
                width,
                height,
                param_f32(p, "fromRadius", 0.0),
                param_f32(p, "toRadius", 16.0),
                param_f32(p, "startX", 0.5),
                param_f32(p, "startY", 0.0),
                param_f32(p, "endX", 0.5),
                param_f32(p, "endY", 1.0),
                param_bool(p, "radial", false),
                param_bool(p, "inverted", false),
            );
        }
        "pixelate" => apply_pixelate(buf, width, height, param_f32(p, "cellSize", 8.0)),
        "rgb-split" => apply_rgb_split(
            buf,
            width,
            height,
            param_f32(p, "distance", 8.0),
            param_f32(p, "angle", 0.0),
            param_bool(p, "radial", false),
            param_f32(p, "cx", 0.5),
            param_f32(p, "cy", 0.5),
            param_f32(p, "reach", 1.0),
        ),
        "tonal-contrast" => apply_tonal_contrast(
            buf,
            width,
            height,
            param_f32(p, "amount", 0.5),
            param_f32(p, "radius", 8.0),
            param_f32(p, "shadows", 1.0),
            param_f32(p, "midtones", 1.0),
            param_f32(p, "highlights", 1.0),
        ),
        "reduce-noise" => apply_reduce_noise(
            buf,
            width,
            height,
            param_f32(p, "strength", 0.5),
            param_f32(p, "details", 0.3),
            param_f32(p, "color", 0.5),
        ),
        "add-noise" => apply_add_noise(
            buf,
            param_f32(p, "amount", 15.0),
            p.get("seed")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0x1234_5678),
        ),
        "film-grain" | "grain" => apply_film_grain(
            buf,
            width,
            height,
            param_f32(p, "amount", 25.0),
            param_f32(p, "size", 2.0),
            param_f32(p, "roughness", 0.5),
        ),
        "retro-print" => apply_retro_print(
            buf,
            width,
            height,
            param_f32(p, "dotSize", 6.0),
            param_f32(p, "inkWear", 0.2),
            param_f32(p, "grain", 0.15),
            param_f32(p, "glow", 0.1),
        ),
        "volumetric-light" => {
            let settings: VolumetricLightSettings =
                serde_json::from_value(p.clone()).unwrap_or_default();
            apply_volumetric_light(buf, width, height, &settings);
        }
        "lens-effects" => {
            let settings: LensEffectsSettings =
                serde_json::from_value(p.clone()).unwrap_or_default();
            apply_lens_effects(buf, width, height, &settings);
        }
        "lens-correction" => apply_lens_correction(
            buf,
            width,
            height,
            param_f32(p, "distortion", 0.0),
            param_f32(p, "chromatic", 0.0),
            param_f32(p, "vignette", 0.0),
        ),
        "rim-light" => {
            let color = param_vec3(p, "color", [255.0, 240.0, 220.0]);
            apply_rim_light(
                buf,
                width,
                height,
                param_f32(p, "angleDeg", 0.0),
                param_f32(p, "widthPx", 8.0),
                param_f32(p, "intensity", 65.0),
                [
                    color[0].clamp(0.0, 255.0) as u8,
                    color[1].clamp(0.0, 255.0) as u8,
                    color[2].clamp(0.0, 255.0) as u8,
                ],
            );
        }
        "exposure" => apply_exposure(
            buf,
            param_f32(p, "exposure", 0.0),
            param_f32(p, "offset", 0.0),
            param_f32(p, "gamma", 1.0),
        ),
        "levels" => apply_levels(
            buf,
            param_f32(p, "blackPoint", param_f32(p, "black", 0.0)),
            param_f32(p, "gamma", 1.0),
            param_f32(p, "whitePoint", param_f32(p, "white", 255.0)),
            param_f32(p, "outBlack", param_f32(p, "outputBlack", 0.0)),
            param_f32(p, "outWhite", param_f32(p, "outputWhite", 255.0)),
        ),
        "curves" => {
            if let Ok(settings) = serde_json::from_value::<CurvesSettings>(p.clone()) {
                settings.apply_to_rgba(buf);
            }
        }
        "hue-saturation" | "huesat" | "hue/saturation" => apply_hue_saturation(
            buf,
            param_f32(p, "hueShift", param_f32(p, "hue", 0.0)),
            param_f32(p, "satShift", param_f32(p, "saturation", 0.0)),
            param_f32(p, "lightShift", param_f32(p, "lightness", 0.0)),
        ),
        "invert" => invert(buf),
        "brightness-contrast" => adjust_brightness_contrast(
            buf,
            param_f32(p, "brightness", 0.0),
            param_f32(p, "contrast", 0.0),
        ),
        "camera-raw" => {
            let settings: CameraRawSettings = serde_json::from_value(p.clone()).unwrap_or_default();
            apply_camera_raw_full(buf, width, height, &settings);
        }
        "vignette" => apply_vignette(
            buf,
            width,
            height,
            param_f32(p, "amount", 0.5),
            param_f32(p, "radius", 0.7),
            param_f32(p, "roundness", 1.0),
        ),
        "sharpen" => apply_sharpen(buf, width, height, param_f32(p, "amount", 0.5)),
        "bloom-glow" | "bloom" | "glow" => apply_bloom_glow(
            buf,
            param_f32(p, "threshold", 0.75),
            param_f32(p, "intensity", 0.5),
        ),
        "scanlines" => apply_scanlines(
            buf,
            width,
            height,
            param_f32(p, "spacing", 4.0).max(1.0) as usize,
            param_f32(p, "lineWidth", 1.0).max(1.0) as usize,
            param_f32(p, "intensity", 0.5),
            param_bool(p, "horizontal", true),
            param_f32(p, "glow", 0.0),
            param_f32(p, "blackLevel", 0.0),
        ),
        "dither" => {
            let method = match p
                .get("method")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("bayer4")
            {
                "bayer2" => DitherMethod::Bayer2,
                "bayer8" => DitherMethod::Bayer8,
                "floyd" | "floyd-steinberg" => DitherMethod::FloydSteinberg,
                "atkinson" => DitherMethod::Atkinson,
                _ => DitherMethod::Bayer4,
            };
            let palette = match p
                .get("palette")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("mono")
            {
                "rgb" | "color" | "color4" => DitherPalette::Color4,
                "gray2" | "gray4" => DitherPalette::Gray2,
                _ => DitherPalette::Mono,
            };
            apply_dither(
                buf,
                width,
                height,
                method,
                palette,
                param_f32(p, "spread", 64.0),
                param_f32(p, "chunky", 1.0).max(1.0) as usize,
            );
        }
        "black-and-white" | "black-&-white" | "bw" => apply_black_and_white(
            buf,
            param_f32(p, "reds", 40.0),
            param_f32(p, "yellows", 60.0),
            param_f32(p, "greens", 40.0),
            param_f32(p, "cyans", 60.0),
            param_f32(p, "blues", 20.0),
            param_f32(p, "magentas", 80.0),
        ),
        "color-balance" => apply_color_balance(
            buf,
            param_vec3(p, "shadows", [0.0, 0.0, 0.0]),
            param_vec3(p, "midtones", [0.0, 0.0, 0.0]),
            param_vec3(p, "highlights", [0.0, 0.0, 0.0]),
            param_bool(p, "preserveLuminosity", true),
        ),
        _ => {}
    }
}
