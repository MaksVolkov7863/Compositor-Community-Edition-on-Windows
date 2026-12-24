// GPU Layer Effects compute shader:
// pass_mode 0 = Horizontal separable Gaussian blur of alpha
// pass_mode 1 = Vertical separable Gaussian blur of alpha
// pass_mode 2 = Outer Glow composite
// pass_mode 3 = Inner Glow composite
// pass_mode 4 = Drop Shadow composite (with offset_x, offset_y)
struct EffectsParams {
    width: u32,
    height: u32,
    pass_mode: u32,
    radius: u32,
    sigma: f32,
    opacity: f32,
    offset_x: f32,
    offset_y: f32,
    color_r: f32,
    color_g: f32,
    color_b: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> u: EffectsParams;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read> aux: array<f32>;
@group(0) @binding(3) var<storage, read_write> dst_u32: array<u32>;
@group(0) @binding(4) var<storage, read_write> dst_f32: array<f32>;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u.width || gid.y >= u.height) {
        return;
    }
    let idx = gid.y * u.width + gid.x;
    let r = i32(min(u.radius, 64u));
    let inv_2s2 = 1.0 / max(0.001, 2.0 * u.sigma * u.sigma);

    if (u.pass_mode == 0u) {
        // Horizontal Gaussian blur of source alpha into dst_f32
        var sum = 0.0;
        var wsum = 0.0;
        for (var k = -r; k <= r; k = k + 1) {
            let sx = clamp(i32(gid.x) + k, 0, i32(u.width) - 1);
            let a = unpack4x8unorm(src[gid.y * u.width + u32(sx)]).a;
            let w = exp(-f32(k * k) * inv_2s2);
            sum += a * w;
            wsum += w;
        }
        dst_f32[idx] = sum / max(1e-6, wsum);
        return;
    }

    if (u.pass_mode == 1u) {
        // Vertical Gaussian blur of aux into dst_f32
        var sum = 0.0;
        var wsum = 0.0;
        for (var k = -r; k <= r; k = k + 1) {
            let sy = clamp(i32(gid.y) + k, 0, i32(u.height) - 1);
            let a = aux[u32(sy) * u.width + gid.x];
            let w = exp(-f32(k * k) * inv_2s2);
            sum += a * w;
            wsum += w;
        }
        dst_f32[idx] = sum / max(1e-6, wsum);
        return;
    }

    let base = unpack4x8unorm(src[idx]);
    let fx_col = vec3<f32>(u.color_r, u.color_g, u.color_b);

    if (u.pass_mode == 2u) {
        // Outer Glow: draw blurred alpha halo behind source pixel
        let glow_a = clamp(aux[idx] * u.opacity, 0.0, 1.0);
        let out_a = base.a + glow_a * (1.0 - base.a);
        if (out_a <= 1e-5) {
            dst_u32[idx] = 0u;
        } else {
            let rgb = (base.rgb * base.a + fx_col * glow_a * (1.0 - base.a)) / out_a;
            dst_u32[idx] = pack4x8unorm(vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), out_a));
        }
        return;
    }

    if (u.pass_mode == 3u) {
        // Inner Glow: inside source pixels where blurred alpha drops near edge
        let edge_glow = clamp((1.0 - aux[idx]) * u.opacity, 0.0, 1.0) * base.a;
        let rgb = mix(base.rgb, fx_col, edge_glow);
        dst_u32[idx] = pack4x8unorm(vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), base.a));
        return;
    }

    if (u.pass_mode == 4u) {
        // Drop Shadow: sample blurred alpha shifted by (-offset_x, -offset_y) behind source
        let sx = i32(round(f32(gid.x) - u.offset_x));
        let sy = i32(round(f32(gid.y) - u.offset_y));
        var sh_a = 0.0;
        if (sx >= 0 && sy >= 0 && sx < i32(u.width) && sy < i32(u.height)) {
            sh_a = clamp(aux[u32(sy) * u.width + u32(sx)] * u.opacity, 0.0, 1.0);
        }
        let out_a = base.a + sh_a * (1.0 - base.a);
        if (out_a <= 1e-5) {
            dst_u32[idx] = 0u;
        } else {
            let rgb = (base.rgb * base.a + fx_col * sh_a * (1.0 - base.a)) / out_a;
            dst_u32[idx] = pack4x8unorm(vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), out_a));
        }
    }
}
