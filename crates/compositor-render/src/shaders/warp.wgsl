// GPU Perspective Homography & Perspective Crop warp compute shader.
struct WarpParams {
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    h_a: f32,
    h_b: f32,
    h_x0: f32,
    h_d: f32,
    h_e: f32,
    h_y0: f32,
    h_g: f32,
    h_h: f32,
};

@group(0) @binding(0) var<uniform> u: WarpParams;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;

fn sample_src(x: i32, y: i32) -> vec4<f32> {
    let cx = clamp(x, 0, i32(u.src_w) - 1);
    let cy = clamp(y, 0, i32(u.src_h) - 1);
    return unpack4x8unorm(src[u32(cy) * u.src_w + u32(cx)]);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u.dst_w || gid.y >= u.dst_h) {
        return;
    }
    let pu = (f32(gid.x) + 0.5) / f32(u.dst_w);
    let pv = (f32(gid.y) + 0.5) / f32(u.dst_h);
    let w = u.h_g * pu + u.h_h * pv + 1.0;
    if (abs(w) < 1e-9) {
        dst[gid.y * u.dst_w + gid.x] = 0u;
        return;
    }
    let mx = (u.h_a * pu + u.h_b * pv + u.h_x0) / w - 0.5;
    let my = (u.h_d * pu + u.h_e * pv + u.h_y0) / w - 0.5;

    if (mx < -0.5 || my < -0.5 || mx > f32(u.src_w) - 0.5 || my > f32(u.src_h) - 0.5) {
        dst[gid.y * u.dst_w + gid.x] = 0u;
        return;
    }

    let x0 = i32(floor(mx));
    let y0 = i32(floor(my));
    let fx = clamp(mx - f32(x0), 0.0, 1.0);
    let fy = clamp(my - f32(y0), 0.0, 1.0);

    let c00 = sample_src(x0, y0);
    let c10 = sample_src(x0 + 1, y0);
    let c01 = sample_src(x0, y0 + 1);
    let c11 = sample_src(x0 + 1, y0 + 1);

    let top = mix(c00, c10, fx);
    let bot = mix(c01, c11, fx);
    dst[gid.y * u.dst_w + gid.x] = pack4x8unorm(mix(top, bot, fy));
}
