use compositor_render::raster::{Layer, Plane, Revision, Timeline};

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
            offset: [1, 0],
            mask_offset: [0, 0],
            opacity: 1.0,
            mode: 0,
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

#[cfg(feature = "gpu")]
#[test]
fn gpu_matches_cpu_for_all_blends() {
    if std::env::var_os("COMPOSITOR_GPU_TEST").is_none() {
        return;
    }
    for mode in 0..12 {
        let mut t = Timeline::default();
        let mut r = revision(1);
        let scene = r.scene.as_mut().unwrap();
        scene.insert(
            0,
            Layer {
                pixels: 1,
                mask: None,
                offset: [0, 0],
                mask_offset: [0, 0],
                opacity: 0.9,
                mode: 0,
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
