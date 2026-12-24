// 33x33x33 3D Color LUT trilinear lookup compute shader for Camera Raw (Basic + HSL + Grading + Calibration).
struct Params {
    width: u32,
    height: u32,
    lut_dim: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read> lut: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> dst: array<u32>;

fn lut_at(r: u32, g: u32, b: u32, n: u32) -> vec3<f32> {
    return lut[(b * n + g) * n + r].xyz;
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let idx = gid.y * params.width + gid.x;
    let raw = src[idx];
    let px = unpack4x8unorm(raw);
    if (px.a <= 0.0) {
        dst[idx] = raw;
        return;
    }

    let n = params.lut_dim;
    let scale = f32(n - 1u);
    let rx = px.r * scale;
    let gy = px.g * scale;
    let bz = px.b * scale;

    let r0 = min(u32(floor(rx)), n - 1u);
    let g0 = min(u32(floor(gy)), n - 1u);
    let b0 = min(u32(floor(bz)), n - 1u);
    let r1 = min(r0 + 1u, n - 1u);
    let g1 = min(g0 + 1u, n - 1u);
    let b1 = min(b0 + 1u, n - 1u);

    let fr = rx - f32(r0);
    let fg = gy - f32(g0);
    let fb = bz - f32(b0);

    let c00 = mix(lut_at(r0, g0, b0, n), lut_at(r1, g0, b0, n), fr);
    let c10 = mix(lut_at(r0, g1, b0, n), lut_at(r1, g1, b0, n), fr);
    let c01 = mix(lut_at(r0, g0, b1, n), lut_at(r1, g0, b1, n), fr);
    let c11 = mix(lut_at(r0, g1, b1, n), lut_at(r1, g1, b1, n), fr);
    let c0 = mix(c00, c10, fg);
    let c1 = mix(c01, c11, fg);
    let rgb = clamp(mix(c0, c1, fb), vec3<f32>(0.0), vec3<f32>(1.0));

    dst[idx] = pack4x8unorm(vec4<f32>(rgb, px.a));
}
