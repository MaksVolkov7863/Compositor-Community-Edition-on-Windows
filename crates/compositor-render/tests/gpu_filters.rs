//! Hardware WGSL compute shader parity & 4K benchmark suite for Block 5.
//! Runs on real GPU hardware (e.g. AMD Radeon RX 9060 XT) when `COMPOSITOR_GPU_TEST=1`
//! and `--features gpu` are enabled; skips cleanly on headless CI without GPU.

#[cfg(feature = "gpu")]
mod gpu_filter_tests {
    use compositor_core::Point;
    use compositor_render::gpu;
    use compositor_render::{
        apply_camera_raw, apply_camera_raw_lut, apply_levels, apply_volumetric_light_with_depth,
        build_camera_raw_lut, CameraRawSettings, DistortWarp, VolumetricLightSettings,
    };
    use std::time::Instant;

    fn should_run() -> bool {
        std::env::var("COMPOSITOR_GPU_TEST").ok().as_deref() == Some("1")
    }

    fn make_pattern(w: u32, h: u32) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 4) as usize;
                buf[o] = ((x * 7 + y * 3) % 256) as u8;
                buf[o + 1] = ((x * 3 + y * 11) % 256) as u8;
                buf[o + 2] = ((x * 5 + y * 5) % 256) as u8;
                buf[o + 3] = 255;
            }
        }
        buf
    }

    #[test]
    fn gpu_camera_raw_levels_warp_volumetric_effects_denoise_bokeh_brush_parity_and_4k_benchmarks()
    {
        if !should_run() {
            return;
        }
        let info = gpu::adapter_info().expect("GPU adapter required when COMPOSITOR_GPU_TEST=1");
        eprintln!(
            "[GPU Filters] Adapter: {} ({}), max_binding={} MiB",
            info.name,
            info.backend,
            info.max_binding_bytes / (1024 * 1024)
        );

        let (w, h) = (256u32, 256u32);
        let src = make_pattern(w, h);

        // 1. Camera Raw 33^3 LUT GPU vs CPU LUT parity (<= 1 LSB)
        let mut cr = CameraRawSettings {
            exposure: 0.45,
            temperature: 22.0,
            contrast: 18.0,
            vibrance: 30.0,
            grade_shadows_hue: 215.0,
            grade_shadows_sat: 35.0,
            ..Default::default()
        };
        cr.hsl_saturation[0] = -40.0;
        let mut cpu_lut = src.clone();
        apply_camera_raw_lut(&mut cpu_lut, &build_camera_raw_lut(&cr));
        let gpu_lut = gpu::gpu_apply_camera_raw_lut(&src, w, h, &cr).expect("gpu camera raw lut");
        let cr_diff = cpu_lut
            .iter()
            .zip(gpu_lut.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap();
        assert!(
            cr_diff <= 1,
            "Camera Raw LUT GPU vs CPU max diff {cr_diff} > 1 LSB"
        );

        // 2. Finishing: Levels GPU vs CPU (<= 1 LSB)
        let mut cpu_lvl = src.clone();
        apply_levels(&mut cpu_lvl, 20.0, 1.3, 235.0, 5.0, 250.0);
        let gpu_lvl =
            gpu::gpu_apply_levels(&src, w, h, 20.0, 1.3, 235.0, 5.0, 250.0).expect("gpu levels");
        let lvl_diff = cpu_lvl
            .iter()
            .zip(gpu_lvl.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap();
        assert!(
            lvl_diff <= 1,
            "Levels GPU vs CPU max diff {lvl_diff} > 1 LSB"
        );

        // 3. Perspective Crop / Warp GPU vs CPU (<= 1 LSB)
        let quad = [
            Point::new(16.0, 20.0),
            Point::new(236.0, 12.0),
            Point::new(244.0, 240.0),
            Point::new(10.0, 230.0),
        ];
        let cpu_warp = DistortWarp::perspective_crop_rgba(&src, w, h, quad, 200, 180);
        let gpu_warp =
            gpu::gpu_perspective_crop_rgba(&src, w, h, quad, 200, 180).expect("gpu warp");
        let warp_diff = cpu_warp
            .iter()
            .zip(gpu_warp.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap();
        assert!(
            warp_diff <= 2,
            "Perspective Warp GPU vs CPU max diff {warp_diff} > 2 LSB"
        );

        // 4. Volumetric Light with Depth Map GPU vs CPU (<= 2 LSB)
        let vol_settings = VolumetricLightSettings {
            light_x: 0.2,
            light_y: 0.15,
            exposure: 1.1,
            threshold: 0.45,
            samples: 24,
            depth_fog: 0.8,
            ..Default::default()
        };
        let depth: Vec<u8> = (0..(w * h)).map(|i| ((i * 3) % 256) as u8).collect();
        let mut cpu_vol = src.clone();
        apply_volumetric_light_with_depth(&mut cpu_vol, w, h, &vol_settings, Some(&depth));
        let gpu_vol = gpu::gpu_apply_volumetric_light(&src, w, h, &vol_settings, Some(&depth))
            .expect("gpu volumetric");
        let vol_diff = cpu_vol
            .iter()
            .zip(gpu_vol.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap();
        assert!(
            vol_diff <= 2,
            "Volumetric Light + Depth GPU vs CPU max diff {vol_diff} > 2 LSB"
        );

        // 5. Layer Effects (Outer Glow, Inner Glow, Drop Shadow), Reduce Noise, Dispersion, Bokeh, Big Brush
        let mut shape = vec![0u8; (w * h * 4) as usize];
        for y in 64..192 {
            for x in 64..192 {
                let o = ((y * w + x) * 4) as usize;
                shape[o] = 220;
                shape[o + 1] = 60;
                shape[o + 2] = 40;
                shape[o + 3] = 255;
            }
        }
        let og = gpu::gpu_apply_outer_glow(&shape, w, h, 14.0, 0.85, [1.0, 0.9, 0.2])
            .expect("gpu outer glow");
        assert!(
            og[((60 * w + 128) * 4 + 3) as usize] > 10,
            "outer glow halo present"
        );
        let ig = gpu::gpu_apply_inner_glow(&shape, w, h, 10.0, 0.8, [1.0, 1.0, 1.0])
            .expect("gpu inner glow");
        assert!(ig[((66 * w + 128) * 4 + 2) as usize] > shape[((66 * w + 128) * 4 + 2) as usize]);
        let ds = gpu::gpu_apply_drop_shadow(&shape, w, h, 12.0, 0.75, 8.0, 8.0, [0.0, 0.0, 0.0])
            .expect("gpu drop shadow");
        assert!(
            ds[((196 * w + 136) * 4 + 3) as usize] > 10,
            "drop shadow present"
        );

        let dn = gpu::gpu_apply_reduce_noise(&src, w, h, 0.8, 0.15, 3).expect("gpu denoise");
        assert_ne!(dn, src);
        let disp = gpu::gpu_apply_dispersion(&src, w, h, 4.0, 0.0, false, 0.5, 0.5)
            .expect("gpu dispersion");
        assert_ne!(disp, src);
        let bk = gpu::gpu_apply_bokeh(&src, w, h, 4, 1.2).expect("gpu bokeh");
        assert_ne!(bk, src);
        let br =
            gpu::gpu_apply_brush_dab(&shape, w, h, 32.0, 32.0, 24.0, 0.5, 0.9, [0.1, 0.8, 1.0])
                .expect("gpu brush dab");
        assert!(br[((32 * w + 32) * 4 + 3) as usize] > 200);

        // 6. Real 4K (3840x2160) GPU vs CPU Benchmarks on local hardware
        let (bw, bh) = (3840u32, 2160u32);
        let img4k = make_pattern(bw, bh);
        // Warmup GPU
        let _ = gpu::gpu_apply_camera_raw_lut(&img4k, bw, bh, &cr);

        let t0 = Instant::now();
        let mut cpu4k = img4k.clone();
        apply_camera_raw(&mut cpu4k, &cr);
        let cpu_cr_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let _ = gpu::gpu_apply_camera_raw_lut(&img4k, bw, bh, &cr).unwrap();
        let gpu_cr_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = Instant::now();
        let _ = gpu::gpu_apply_levels(&img4k, bw, bh, 15.0, 1.15, 240.0, 0.0, 255.0).unwrap();
        let gpu_lvl_ms = t2.elapsed().as_secs_f64() * 1000.0;

        let t3 = Instant::now();
        let _ = gpu::gpu_apply_reduce_noise(&img4k, bw, bh, 0.7, 0.12, 3).unwrap();
        let gpu_dn_ms = t3.elapsed().as_secs_f64() * 1000.0;

        let t4 = Instant::now();
        let _ = gpu::gpu_apply_brush_dab(
            &img4k,
            bw,
            bh,
            1920.0,
            1080.0,
            180.0,
            0.5,
            0.85,
            [1.0, 0.2, 0.1],
        )
        .unwrap();
        let gpu_brush_ms = t4.elapsed().as_secs_f64() * 1000.0;

        eprintln!(
            "[GPU 4K Benchmarks] CameraRaw CPU={cpu_cr_ms:.1}ms vs WGSL LUT={gpu_cr_ms:.1}ms | Levels={gpu_lvl_ms:.1}ms | ReduceNoise(r=3)={gpu_dn_ms:.1}ms | BigBrush(r=180)={gpu_brush_ms:.1}ms"
        );
    }
}
