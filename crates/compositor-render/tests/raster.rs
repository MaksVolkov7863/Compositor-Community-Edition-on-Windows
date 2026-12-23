use compositor_render::raster::{Layer, Plane, Revision, Timeline};
use compositor_render::tile::TILE_SIZE;

fn revision(id: u64) -> Revision {
    Revision {
        id,
        width: 3,
        height: 1,
        planes: vec![
            Plane {
                width: 2,
                height: 1,
                tiles: vec![1],
            },
            Plane {
                width: 2,
                height: 1,
                tiles: vec![2],
            },
        ],
        scene: Some(vec![Layer {
            pixels: 0,
            mask: Some(1),
            offset: [1.0, 0.0],
            mask_offset: [0.0, 0.0],
            opacity: 1.0,
            mode: 0,
            ..Layer::default()
        }]),
        retain: vec![],
        uploads: vec![(1, 8), (2, 8)],
    }
}

#[test]
fn shared_tiles_survive_pruning_and_rejected_commits() {
    let mut t = Timeline::default();
    let data = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, 255, 255, 255, 128,
    ];
    t.commit(revision(1), &data).unwrap();
    let old = t.get(1).unwrap();
    let mut next = revision(2);
    next.uploads.clear();
    t.commit(next, &[]).unwrap();
    assert!(t.get(1).is_err());
    assert!(t.commit(revision(3), &data[..7]).is_err());
    assert_eq!(t.get(2).unwrap().restore(), data);
    assert_eq!(
        old.composite(false).unwrap().0,
        [0, 0, 0, 0, 255, 0, 0, 128, 0, 0, 0, 0]
    );
}

#[test]
fn cow_mutate_plane_shares_untouched_tiles_and_tracks_dirty_indices() {
    let mut t = Timeline::default();
    // 2x1 tiles: width = TILE_SIZE + 16, height = 16
    let w = (TILE_SIZE + 16) as u32;
    let h = 16u32;
    let t0 = vec![10u8; TILE_SIZE * 16 * 4];
    let t1 = vec![20u8; 16 * 16 * 4];
    let mut raw = Vec::with_capacity(t0.len() + t1.len());
    raw.extend_from_slice(&t0);
    raw.extend_from_slice(&t1);

    t.commit(
        Revision {
            id: 1,
            width: w,
            height: h,
            planes: vec![Plane {
                width: w,
                height: h,
                tiles: vec![100, 101],
            }],
            scene: Some(vec![Layer {
                pixels: 0,
                opacity: 1.0,
                ..Layer::default()
            }]),
            retain: vec![],
            uploads: vec![(100, t0.len()), (101, t1.len())],
        },
        &raw,
    )
    .unwrap();

    // Mutate only a single pixel in tile 0 (x=2, y=2); tile 1 must stay untouched & keep id 101.
    let summary = t
        .mutate_plane(1, 2, 0, vec![1], 200, |rgba, pw, _| {
            let idx = (2 * pw as usize + 2) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[255, 0, 0, 255]);
            Ok(())
        })
        .unwrap();

    assert_eq!(summary.revision_id, 2);
    assert_eq!(summary.dirty_tile_indices, vec![0]);
    assert_eq!(summary.tile_ids, vec![200, 101]);

    // Original revision 1 must remain unmodified while revision 2 shows the mutated pixel.
    let (_, _, rev1_px) = t.get(1).unwrap().plane_rgba(0).unwrap();
    let (_, _, rev2_px) = t.get(2).unwrap().plane_rgba(0).unwrap();
    let idx = (2 * w as usize + 2) * 4;
    assert_eq!(&rev1_px[idx..idx + 4], &[10, 10, 10, 10]);
    assert_eq!(&rev2_px[idx..idx + 4], &[255, 0, 0, 255]);
}

#[test]
fn update_scene_creates_zero_copy_revision_and_memory_budget_evicts_lru() {
    // 1 MiB pool cap
    let mut t = Timeline::with_budget(1024 * 1024, 64 * 1024 * 1024);
    let tile_bytes = TILE_SIZE * TILE_SIZE * 4; // 256 KiB per tile
                                                // Commit 5 distinct 256 KiB revisions (~1.25 MiB > 1 MiB pool cap)
    for (tile_id, rev) in (10u64..).zip(1..=5u64) {
        let data = vec![rev as u8; tile_bytes];
        let retain: Vec<u64> = (1..rev).collect();
        t.commit(
            Revision {
                id: rev,
                width: TILE_SIZE as u32,
                height: TILE_SIZE as u32,
                planes: vec![Plane {
                    width: TILE_SIZE as u32,
                    height: TILE_SIZE as u32,
                    tiles: vec![tile_id],
                }],
                scene: Some(vec![Layer {
                    pixels: 0,
                    opacity: 1.0,
                    ..Layer::default()
                }]),
                retain,
                uploads: vec![(tile_id, tile_bytes)],
            },
            &data,
        )
        .unwrap();
    }

    assert!(t.memory_bytes() <= 1024 * 1024);
    assert!(t.get(5).is_ok(), "Latest revision must never be evicted");
    assert!(
        t.get(1).is_err(),
        "Oldest revision must be evicted under budget"
    );

    // Zero-copy scene update must not increase memory_bytes
    let mem_before = t.memory_bytes();
    let retain_all = t.revision_ids();
    t.update_scene(
        5,
        6,
        Some(vec![Layer {
            pixels: 0,
            opacity: 0.5,
            flip_x: true,
            ..Layer::default()
        }]),
        retain_all,
    )
    .unwrap();
    assert_eq!(t.memory_bytes(), mem_before);
    assert!(t.get(6).is_ok());
}

#[test]
fn compositor_supports_transforms_clipping_detached_masks_and_hsl_blends() {
    let mut t = Timeline::default();
    // Base plane 4x4: left half opaque red, right half transparent
    let mut base = vec![0u8; 4 * 4 * 4];
    for y in 0..4 {
        for x in 0..2 {
            let i = (y * 4 + x) * 4;
            base[i..i + 4].copy_from_slice(&[220, 40, 40, 255]);
        }
    }
    // Top plane 4x4: solid cyan everywhere
    let mut top = vec![0u8; 4 * 4 * 4];
    for px in top.as_chunks_mut::<4>().0 {
        *px = [30, 200, 220, 255];
    }
    let mut raw = Vec::new();
    raw.extend_from_slice(&base);
    raw.extend_from_slice(&top);

    t.commit(
        Revision {
            id: 1,
            width: 4,
            height: 4,
            planes: vec![
                Plane {
                    width: 4,
                    height: 4,
                    tiles: vec![1],
                },
                Plane {
                    width: 4,
                    height: 4,
                    tiles: vec![2],
                },
            ],
            scene: Some(vec![
                Layer {
                    pixels: 0,
                    opacity: 1.0,
                    mode: 0,
                    ..Layer::default()
                },
                // Clipped to layer 0 with Color (mode 14) blend mode
                Layer {
                    pixels: 1,
                    opacity: 1.0,
                    mode: 14,
                    clip_to: Some(0),
                    ..Layer::default()
                },
            ]),
            retain: vec![],
            uploads: vec![(1, base.len()), (2, top.len())],
        },
        &raw,
    )
    .unwrap();

    let (frame, _) = t.get(1).unwrap().composite(false).unwrap();
    // Right half (x=3, y=1) must stay transparent because layer 1 is clipped to layer 0
    let right = (4 + 3) * 4;
    assert_eq!(frame[right + 3], 0);
    // Left half (x=1, y=1) must be opaque and have cyan hue/color blended with red's luminosity
    let left = (4 + 1) * 4;
    assert_eq!(frame[left + 3], 255);
    assert!(
        frame[left + 2] > frame[left],
        "Color blend transfers cyan chroma onto red base"
    );

    // Region composite of sub-rect (1, 1, 2, 2) must match full frame slice exactly
    let (region, _) = t
        .get(1)
        .unwrap()
        .composite_region(1, 1, 2, 2, false)
        .unwrap();
    for ry in 0..2 {
        for rx in 0..2 {
            let fi = ((1 + ry) * 4 + (1 + rx)) * 4;
            let ri = (ry * 2 + rx) * 4;
            assert_eq!(&region[ri..ri + 4], &frame[fi..fi + 4]);
        }
    }

    // Flip X + 90-degree rotation + fractional offset must render cleanly without panicking
    t.update_scene(
        1,
        2,
        Some(vec![Layer {
            pixels: 0,
            offset: [0.5, 0.25],
            rotation_deg: 90.0,
            flip_x: true,
            opacity: 1.0,
            color_overlay: Some([0.0, 1.0, 0.0, 0.5]),
            ..Layer::default()
        }]),
        vec![1],
    )
    .unwrap();
    let (rot_frame, _) = t.get(2).unwrap().composite(false).unwrap();
    assert!(rot_frame
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[1] > 80 && px[3] > 0));
}

#[test]
fn supports_8k_document_above_32m_pixels_via_shared_tiles_and_region_composite() {
    // 8K UHD = 7680 x 4320 = 33,177,600 pixels (> old 32M cap)
    let w = 7680u32;
    let h = 4320u32;
    let cols = (w as usize).div_ceil(TILE_SIZE);
    let rows = (h as usize).div_ceil(TILE_SIZE);
    let full_tile = vec![128u8; TILE_SIZE * TILE_SIZE * 4];
    // Edge tiles for right/bottom remainder (7680 % 256 == 0, 4320 % 256 == 224)
    let rem_h = h as usize % TILE_SIZE;
    let bottom_tile = vec![200u8; TILE_SIZE * rem_h * 4];

    let mut tiles = Vec::with_capacity(cols * rows);
    for r in 0..rows {
        for _ in 0..cols {
            tiles.push(if r == rows - 1 && rem_h > 0 { 2 } else { 1 });
        }
    }
    let mut raw = Vec::with_capacity(full_tile.len() + bottom_tile.len());
    raw.extend_from_slice(&full_tile);
    raw.extend_from_slice(&bottom_tile);

    let mut t = Timeline::default();
    t.commit(
        Revision {
            id: 1,
            width: w,
            height: h,
            planes: vec![Plane {
                width: w,
                height: h,
                tiles,
            }],
            scene: Some(vec![Layer {
                pixels: 0,
                opacity: 1.0,
                ..Layer::default()
            }]),
            retain: vec![],
            uploads: vec![(1, full_tile.len()), (2, bottom_tile.len())],
        },
        &raw,
    )
    .unwrap();

    // Viewport region composite on 8K document must succeed fast and match tile pixels
    let (patch, _) = t
        .get(1)
        .unwrap()
        .composite_region(7600, 4300, 64, 20, false)
        .unwrap();
    assert_eq!(patch.len(), 64 * 20 * 4);
    assert_eq!(&patch[0..4], &[200, 200, 200, 200]);
}

#[test]
fn compositor_renders_cached_layer_effects_and_filter_layers_natively() {
    use compositor_render::effects::{GlowEffect, ShadowEffect, StrokeEffect};
    use compositor_render::raster::{FilterLayerOp, LayerEffectsSpec};

    let mut t = Timeline::default();
    // 16x16 layer with an opaque 4x4 red square centered at (6..10, 6..10)
    let (w, h) = (16usize, 16usize);
    let mut layer_px = vec![0u8; w * h * 4];
    for y in 6..10 {
        for x in 6..10 {
            let i = (y * w + x) * 4;
            layer_px[i..i + 4].copy_from_slice(&[220, 40, 40, 255]);
        }
    }
    // 16x16 mask covering only the left half (x < 8) for the Filter Layer
    let mut mask_px = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..8 {
            let i = (y * w + x) * 4;
            mask_px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }

    let mut raw = Vec::new();
    raw.extend_from_slice(&layer_px);
    raw.extend_from_slice(&mask_px);

    let fx = LayerEffectsSpec {
        outer_glow: Some(GlowEffect {
            size: 2.0,
            red: 0.0,
            green: 1.0,
            blue: 0.0,
            opacity: 1.0,
            enabled: true,
        }),
        inner_glow: Some(GlowEffect {
            size: 1.0,
            red: 0.0,
            green: 0.0,
            blue: 1.0,
            opacity: 0.5,
            enabled: true,
        }),
        stroke: Some(StrokeEffect {
            size: 1.0,
            red: 1.0,
            green: 1.0,
            blue: 0.0,
            opacity: 1.0,
            inside: false,
            enabled: true,
        }),
        drop_shadow: Some(ShadowEffect {
            angle: 45.0,
            distance: 2.0,
            blur: 1.0,
            red: 0.0,
            green: 0.0,
            blue: 0.0,
            opacity: 0.8,
            enabled: true,
        }),
        ..LayerEffectsSpec::default()
    };

    t.commit(
        Revision {
            id: 1,
            width: w as u32,
            height: h as u32,
            planes: vec![
                Plane {
                    width: w as u32,
                    height: h as u32,
                    tiles: vec![1],
                },
                Plane {
                    width: w as u32,
                    height: h as u32,
                    tiles: vec![2],
                },
            ],
            scene: Some(vec![
                Layer {
                    pixels: 0,
                    opacity: 1.0,
                    effects: Some(fx.clone()),
                    ..Layer::default()
                },
                // Non-destructive Invert Filter Layer masked to left half (x < 8)
                Layer {
                    pixels: 0,
                    mask: Some(1),
                    opacity: 1.0,
                    filter_op: Some(FilterLayerOp {
                        kind: "invert".into(),
                        params: serde_json::json!({}),
                    }),
                    ..Layer::default()
                },
            ]),
            retain: vec![],
            uploads: vec![(1, layer_px.len()), (2, mask_px.len())],
        },
        &raw,
    )
    .unwrap();

    assert_eq!(t.effect_cache_len(), 1);
    let snap = t.get(1).unwrap();
    // restore() must still return ONLY the original user planes (not synthetic baked effect planes)
    assert_eq!(snap.restore().len(), raw.len());

    let (frame, _) = snap.composite(false).unwrap();
    // Outer glow / stroke around (5, 7) (just outside the 6..10 square) must now have non-zero alpha!
    let halo_idx = (7 * w + 5) * 4;
    assert!(
        frame[halo_idx + 3] > 0,
        "Outer glow/stroke must expand beyond original opaque rect"
    );
    // Left half of square (x=7, y=7) was inverted by masked Filter Layer (low red, high cyan);
    // right half of square (x=8, y=7) was NOT inverted (high red).
    let left_sq = (7 * w + 7) * 4;
    let right_sq = (7 * w + 8) * 4;
    assert!(
        frame[right_sq] > 120 && frame[left_sq] < 120,
        "Masked Invert Filter Layer must invert left half only: left={:?} right={:?}",
        &frame[left_sq..left_sq + 4],
        &frame[right_sq..right_sq + 4]
    );

    // Updating scene with identical effects & tiles hits the effect cache (no new entry)
    t.update_scene(
        1,
        2,
        Some(vec![Layer {
            pixels: 0,
            opacity: 0.75,
            effects: Some(fx),
            ..Layer::default()
        }]),
        vec![1],
    )
    .unwrap();
    assert_eq!(t.effect_cache_len(), 1);
}

#[cfg(feature = "gpu")]
#[test]
fn gpu_matches_cpu_for_all_blends() {
    if std::env::var_os("COMPOSITOR_GPU_TEST").is_none() {
        return;
    }
    for mode in 0..16 {
        let mut t = Timeline::default();
        let mut r = revision(1);
        let scene = r.scene.as_mut().unwrap();
        scene.insert(
            0,
            Layer {
                pixels: 1,
                mask: None,
                offset: [0.0, 0.0],
                mask_offset: [0.0, 0.0],
                opacity: 0.9,
                mode: 0,
                ..Layer::default()
            },
        );
        scene[1].mode = mode;
        let data = [
            219, 57, 129, 211, 0, 255, 0, 255, 0, 0, 0, 0, 46, 200, 92, 140,
        ];
        t.commit(r, &data).unwrap();
        let frame = t.get(1).unwrap();
        let (out, gpu) = frame.composite(true).unwrap();
        assert!(gpu);
        let expected = frame.composite(false).unwrap().0;
        assert!(
            expected.iter().zip(&out).all(|(a, b)| a.abs_diff(*b) <= 1),
            "{mode} {expected:?} {out:?}"
        );
    }
}
