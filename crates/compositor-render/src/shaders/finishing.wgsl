// Unified WGSL Finishing & Adjustments compute shader:
// mode 0 = Levels, 1 = Exposure, 2 = Vignette, 3 = Sharpen, 4 = BloomGlow, 5 = Scanlines, 6 = AddNoise
struct FinishingParams {
    width: u32,
    height: u32,
    mode: u32,
    flags: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    p4: f32,
    p5: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0) var<uniform> u: FinishingParams;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;

fn load_px(x: i32, y: i32) -> vec4<f32> {
    let cx = clamp(x, 0, i32(u.width) - 1);
    let cy = clamp(y, 0, i32(u.height) - 1);
    return unpack4x8unorm(src[u32(cy) * u.width + u32(cx)]);
}

fn pcg_hash(v: u32) -> f32 {
    var state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    let res = (word >> 22u) ^ word;
    return f32(res) / 4294967295.0;
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u.width || gid.y >= u.height) {
        return;
    }
    let idx = gid.y * u.width + gid.x;
    let raw = src[idx];
    let px = unpack4x8unorm(raw);
    if (px.a <= 0.0) {
        dst[idx] = raw;
        return;
    }
    var rgb = px.rgb;

    if (u.mode == 0u) {
        // Levels: p0=black/255, p1=inv_gamma, p2=white/255, p3=out_black/255, p4=out_range/255
        let rng = max(u.p2 - u.p0, 1.0 / 255.0);
        let norm = clamp((rgb - vec3<f32>(u.p0)) / rng, vec3<f32>(0.0), vec3<f32>(1.0));
        rgb = clamp(vec3<f32>(u.p3) + pow(norm, vec3<f32>(u.p1)) * u.p4, vec3<f32>(0.0), vec3<f32>(1.0));
    } else if (u.mode == 1u) {
        // Exposure: p0=2^exposure, p1=offset, p2=inv_gamma
        let v = clamp(rgb * u.p0 + vec3<f32>(u.p1), vec3<f32>(0.0), vec3<f32>(1.0));
        rgb = pow(v, vec3<f32>(u.p2));
    } else if (u.mode == 2u) {
        // Vignette: p0=amount, p1=radius, p2=roundness
        let nx = (f32(gid.x) / max(1.0, f32(u.width - 1u)) - 0.5) * 2.0;
        let ny = (f32(gid.y) / max(1.0, f32(u.height - 1u)) - 0.5) * 2.0;
        let aspect = f32(u.width) / max(1.0, f32(u.height));
        let ax = nx * mix(1.0, aspect, u.p2);
        let dist = sqrt(ax * ax + ny * ny);
        let t = clamp((dist - u.p1) / max(0.05, 1.42 - u.p1), 0.0, 1.0);
        let falloff = t * t * (3.0 - 2.0 * t);
        let gain = max(0.0, 1.0 - falloff * u.p0);
        rgb = clamp(rgb * gain, vec3<f32>(0.0), vec3<f32>(1.0));
    } else if (u.mode == 3u) {
        // Sharpen (3x3 unsharp mask): p0=amount
        let x = i32(gid.x);
        let y = i32(gid.y);
        let blur = (load_px(x - 1, y).rgb + load_px(x + 1, y).rgb + load_px(x, y - 1).rgb + load_px(x, y + 1).rgb) * 0.25;
        rgb = clamp(rgb + (rgb - blur) * u.p0, vec3<f32>(0.0), vec3<f32>(1.0));
    } else if (u.mode == 4u) {
        // BloomGlow: p0=threshold (0..1), p1=intensity
        let lum = dot(rgb, vec3<f32>(0.299, 0.587, 0.114));
        if (lum > u.p0) {
            let excess = (lum - u.p0) / max(0.004, 1.0 - u.p0);
            rgb = clamp(rgb + rgb * (excess * u.p1), vec3<f32>(0.0), vec3<f32>(1.0));
        }
    } else if (u.mode == 5u) {
        // Scanlines: p0=spacing, p1=line_width, p2=intensity, p3=glow, p4=black_level, flags=horizontal
        let coord = select(f32(gid.x), f32(gid.y), (u.flags & 1u) != 0u);
        let spacing = max(2.0, u.p0);
        let phase = coord - floor(coord / spacing) * spacing;
        let line_w = clamp(u.p1, 0.5, spacing);
        let in_line = phase < line_w;
        if (in_line) {
            let atten = 1.0 - u.p2 * (1.0 - u.p4);
            rgb = clamp(rgb * atten, vec3<f32>(0.0), vec3<f32>(1.0));
        } else if (u.p3 > 0.0) {
            rgb = clamp(rgb * (1.0 + u.p3 * 0.25), vec3<f32>(0.0), vec3<f32>(1.0));
        }
    } else if (u.mode == 6u) {
        // AddNoise: p0=amount (0..1), flags=seed
        let h1 = pcg_hash(idx * 3u ^ u.flags);
        let delta = (h1 * 2.0 - 1.0) * u.p0;
        rgb = clamp(rgb + vec3<f32>(delta), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    dst[idx] = pack4x8unorm(vec4<f32>(rgb, px.a));
}
