// GPU Lens, Volumetric Light (with Depth Map), Bilateral Denoise, Dispersion (RGB Split), and Big Brush Coverage shader.
// mode 0 = VolumetricLight, 1 = ReduceNoise (Edge-preserving Bilateral/NLM), 2 = Dispersion (RGB Split), 3 = Bokeh, 4 = BrushCoverage
struct LensParams {
    width: u32,
    height: u32,
    mode: u32,
    samples: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    p4: f32,
    p5: f32,
    p6: f32,
    p7: f32,
};

@group(0) @binding(0) var<uniform> u: LensParams;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read> depth_buf: array<u32>;
@group(0) @binding(3) var<storage, read_write> dst: array<u32>;

fn sample_clamped(x: i32, y: i32) -> vec4<f32> {
    let cx = clamp(x, 0, i32(u.width) - 1);
    let cy = clamp(y, 0, i32(u.height) - 1);
    return unpack4x8unorm(src[u32(cy) * u.width + u32(cx)]);
}

fn sample_bilinear(fx: f32, fy: f32) -> vec4<f32> {
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let tx = clamp(fx - f32(x0), 0.0, 1.0);
    let ty = clamp(fy - f32(y0), 0.0, 1.0);
    let c00 = sample_clamped(x0, y0);
    let c10 = sample_clamped(x0 + 1, y0);
    let c01 = sample_clamped(x0, y0 + 1);
    let c11 = sample_clamped(x0 + 1, y0 + 1);
    return mix(mix(c00, c10, tx), mix(c01, c11, tx), ty);
}

fn depth_at(x: u32, y: u32) -> f32 {
    if (arrayLength(&depth_buf) == 0u) {
        return 0.0;
    }
    let idx = y * u.width + x;
    let word = depth_buf[idx >> 2u];
    let shift = (idx & 3u) * 8u;
    return f32((word >> shift) & 255u) / 255.0;
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u.width || gid.y >= u.height) {
        return;
    }
    let idx = gid.y * u.width + gid.x;
    let raw = src[idx];
    let base = unpack4x8unorm(raw);

    if (u.mode == 4u) {
        // Big Brush Coverage dab: p0=cx, p1=cy, p2=radius, p3=hardness, p4=opacity, p5=r, p6=g, p7=b
        let dx = f32(gid.x) + 0.5 - u.p0;
        let dy = f32(gid.y) + 0.5 - u.p1;
        let dist = sqrt(dx * dx + dy * dy);
        if (dist >= u.p2) {
            dst[idx] = raw;
            return;
        }
        let inner = u.p2 * clamp(u.p3, 0.0, 0.999);
        var cov = 1.0;
        if (dist > inner) {
            let t = clamp((dist - inner) / max(0.001, u.p2 - inner), 0.0, 1.0);
            cov = 1.0 - t * t * (3.0 - 2.0 * t);
        }
        let sa = clamp(cov * u.p4, 0.0, 1.0);
        let out_a = sa + base.a * (1.0 - sa);
        if (out_a <= 1e-5) {
            dst[idx] = 0u;
        } else {
            let col = vec3<f32>(u.p5, u.p6, u.p7);
            let rgb = (col * sa + base.rgb * base.a * (1.0 - sa)) / out_a;
            dst[idx] = pack4x8unorm(vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), out_a));
        }
        return;
    }

    if (base.a <= 0.0) {
        dst[idx] = raw;
        return;
    }

    if (u.mode == 0u) {
        // VolumetricLight: p0=lx, p1=ly, p2=density, p3=decay, p4=exposure, p5=threshold, p6=depth_fog
        let samples = clamp(u.samples, 8u, 96u);
        var sx = f32(gid.x);
        var sy = f32(gid.y);
        let step_x = (sx - u.p0) * u.p2 / f32(samples);
        let step_y = (sy - u.p1) * u.p2 / f32(samples);
        var illum = 1.0;
        var acc = vec3<f32>(0.0);
        let use_depth = u.p6 > 0.0 && arrayLength(&depth_buf) > 0u;
        let px_d = select(0.0, depth_at(gid.x, gid.y), use_depth);

        for (var s = 0u; s < samples; s = s + 1u) {
            sx -= step_x;
            sy -= step_y;
            let samp = sample_bilinear(sx, sy);
            let lum = dot(samp.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            if (lum > u.p5) {
                var ex = clamp((lum - u.p5) / max(0.01, 1.0 - u.p5), 0.0, 1.0) * illum;
                if (use_depth) {
                    let ix = u32(clamp(i32(round(sx)), 0, i32(u.width) - 1));
                    let iy = u32(clamp(i32(round(sy)), 0, i32(u.height) - 1));
                    ex *= clamp(1.0 - u.p6 * depth_at(ix, iy) * 0.75, 0.1, 1.0);
                }
                acc += samp.rgb * ex;
            }
            illum *= u.p3;
        }
        let fog_scale = select(1.0, 1.0 - u.p6 * px_d * 0.55, use_depth);
        let scale = (u.p4 / (f32(samples) * 0.35)) * fog_scale;
        let tint = vec3<f32>(1.0, 0.94, 0.82);
        let out_rgb = clamp(base.rgb + acc * scale * tint, vec3<f32>(0.0), vec3<f32>(1.0));
        dst[idx] = pack4x8unorm(vec4<f32>(out_rgb, base.a));
        return;
    }

    if (u.mode == 1u) {
        // Edge-preserving Bilateral ReduceNoise: p0=strength(0..1), p1=sigma_range, samples=radius(1..6)
        let r = i32(clamp(u.samples, 1u, 6u));
        let inv_2sp = 1.0 / max(0.5, 2.0 * f32(r * r));
        let inv_2sr = 1.0 / max(0.0004, 2.0 * u.p1 * u.p1);
        var acc = vec3<f32>(0.0);
        var wsum = 0.0;
        for (var dy = -r; dy <= r; dy = dy + 1) {
            for (var dx = -r; dx <= r; dx = dx + 1) {
                let s = sample_clamped(i32(gid.x) + dx, i32(gid.y) + dy);
                let diff = s.rgb - base.rgb;
                let d2 = dot(diff, diff);
                let w = exp(-f32(dx * dx + dy * dy) * inv_2sp - d2 * inv_2sr) * s.a;
                acc += s.rgb * w;
                wsum += w;
            }
        }
        let denoised = acc / max(1e-6, wsum);
        let out_rgb = mix(base.rgb, denoised, clamp(u.p0, 0.0, 1.0));
        dst[idx] = pack4x8unorm(vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), base.a));
        return;
    }

    if (u.mode == 2u) {
        // Dispersion / RGB Split: p0=dx, p1=dy, p2=radial(0/1), p3=cx, p4=cy
        var off_x = u.p0;
        var off_y = u.p1;
        if (u.p2 > 0.5) {
            let rx = f32(gid.x) / max(1.0, f32(u.width)) - u.p3;
            let ry = f32(gid.y) / max(1.0, f32(u.height)) - u.p4;
            off_x = rx * u.p0 * 2.0;
            off_y = ry * u.p0 * 2.0;
        }
        let r_s = sample_bilinear(f32(gid.x) + off_x, f32(gid.y) + off_y).r;
        let b_s = sample_bilinear(f32(gid.x) - off_x, f32(gid.y) - off_y).b;
        dst[idx] = pack4x8unorm(vec4<f32>(r_s, base.g, b_s, base.a));
        return;
    }

    if (u.mode == 3u) {
        // Disc Bokeh blur: p0=radius, p1=highlight_boost
        let r = i32(clamp(u.samples, 1u, 10u));
        let r2 = f32(r * r);
        var acc = vec3<f32>(0.0);
        var wsum = 0.0;
        for (var dy = -r; dy <= r; dy = dy + 1) {
            for (var dx = -r; dx <= r; dx = dx + 1) {
                if (f32(dx * dx + dy * dy) <= r2) {
                    let s = sample_clamped(i32(gid.x) + dx, i32(gid.y) + dy);
                    let lum = dot(s.rgb, vec3<f32>(0.299, 0.587, 0.114));
                    let w = s.a * (1.0 + max(0.0, lum - 0.7) * u.p1);
                    acc += s.rgb * w;
                    wsum += w;
                }
            }
        }
        let out_rgb = clamp(acc / max(1e-6, wsum), vec3<f32>(0.0), vec3<f32>(1.0));
        dst[idx] = pack4x8unorm(vec4<f32>(out_rgb, base.a));
    }
}
