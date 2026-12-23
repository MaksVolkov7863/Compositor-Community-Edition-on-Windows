// Header (7 u32): region_w, region_h, count, region_x (i32), region_y (i32), doc_w, doc_h.
// Layer record (24 u32 each):
//   0: pixels_offset, 1: w, 2: h, 3: offset_x (f32), 4: offset_y (f32),
//   5: opacity (f32), 6: mode (0..15), 7: flags,
//   8: cos_inv (f32), 9: sin_inv (f32),
//   10: mask_offset (0 = none), 11: mask_w, 12: mask_h,
//   13: mask_ox (f32), 14: mask_oy (f32), 15: mask_sx (f32), 16: mask_sy (f32),
//   17: mask_cos_inv (f32), 18: mask_sin_inv (f32),
//   19: clip_to_index,
//   20: ov_r (f32), 21: ov_g (f32), 22: ov_b (f32), 23: ov_a (f32)
@group(0) @binding(0) var<storage,read> src: array<u32>;
@group(0) @binding(1) var<storage,read_write> frame: array<u32>;

const HEADER_LEN: u32 = 7u;
const RECORD_LEN: u32 = 24u;

const FLAG_FLIP_X: u32 = 1u;
const FLAG_FLIP_Y: u32 = 2u;
const FLAG_COLOR_OVERLAY: u32 = 4u;
const FLAG_MASK_FLIP_X: u32 = 8u;
const FLAG_MASK_FLIP_Y: u32 = 16u;
const FLAG_CLIP_TO: u32 = 32u;
const FLAG_BILINEAR: u32 = 64u;
const FLAG_MASK_BILINEAR: u32 = 128u;

fn lum(c: vec3<f32>) -> f32 {
    return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
}

fn clip_color(c_in: vec3<f32>) -> vec3<f32> {
    var c = c_in;
    let l = lum(c);
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    if n < 0.0 && abs(l - n) > 1e-6 {
        c = vec3<f32>(l) + ((c - vec3<f32>(l)) * l) / (l - n);
    }
    if x > 1.0 && abs(x - l) > 1e-6 {
        c = vec3<f32>(l) + ((c - vec3<f32>(l)) * (1.0 - l)) / (x - l);
    }
    return c;
}

fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    let d = l - lum(c);
    return clip_color(c + vec3<f32>(d));
}

fn sat(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
}

fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let cmin = min(c.r, min(c.g, c.b));
    let cmax = max(c.r, max(c.g, c.b));
    if cmax <= cmin {
        return vec3<f32>(0.0);
    }
    let scale = s / (cmax - cmin);
    return (c - vec3<f32>(cmin)) * scale;
}

fn channel(b: f32, s: f32, mode: u32) -> f32 {
    switch mode {
        case 1u: { return b * s; }
        case 2u: { return b + s - b * s; }
        case 3u: { return select(2.0 * b * s, 1.0 - 2.0 * (1.0 - b) * (1.0 - s), b >= 0.5); }
        case 4u: { return min(b, s); }
        case 5u: { return max(b, s); }
        case 6u: { if b <= 0.0 { return 0.0; } if s >= 1.0 { return 1.0; } return min(1.0, b / (1.0 - s)); }
        case 7u: { if b >= 1.0 { return 1.0; } if s <= 0.0 { return 0.0; } return 1.0 - min(1.0, (1.0 - b) / s); }
        case 8u: { return abs(b - s); }
        case 9u: {
            let d = select(sqrt(b), ((16.0 * b - 12.0) * b + 4.0) * b, b <= 0.25);
            return select(b + (2.0 * s - 1.0) * (d - b), b - (1.0 - 2.0 * s) * b * (1.0 - b), s <= 0.5);
        }
        case 10u: { return select(2.0 * b * s, 1.0 - 2.0 * (1.0 - b) * (1.0 - s), s >= 0.5); }
        case 11u: { return b + s - 2.0 * b * s; }
        default: { return s; }
    }
}

fn blend_rgb(b: vec3<f32>, s: vec3<f32>, mode: u32) -> vec3<f32> {
    switch mode {
        case 12u: { return set_lum(set_sat(s, sat(b)), lum(b)); }
        case 13u: { return set_lum(set_sat(b, sat(s)), lum(b)); }
        case 14u: { return set_lum(s, lum(b)); }
        case 15u: { return set_lum(b, lum(s)); }
        default: { return vec3<f32>(channel(b.r, s.r, mode), channel(b.g, s.g, mode), channel(b.b, s.b, mode)); }
    }
}

fn fetch_plane(offset: u32, w: u32, h: u32, x: i32, y: i32) -> vec4<f32> {
    if x < 0 || y < 0 || u32(x) >= w || u32(y) >= h {
        return vec4<f32>(0.0);
    }
    return unpack4x8unorm(src[offset + u32(y) * w + u32(x)]);
}

fn sample_plane_bilinear(offset: u32, w: u32, h: u32, u: f32, v: f32) -> vec4<f32> {
    if u < -0.5 || v < -0.5 || u >= f32(w) + 0.5 || v >= f32(h) + 0.5 {
        return vec4<f32>(0.0);
    }
    let fx = u - 0.5;
    let fy = v - 0.5;
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let c00 = fetch_plane(offset, w, h, x0, y0);
    let c10 = fetch_plane(offset, w, h, x0 + 1, y0);
    let c01 = fetch_plane(offset, w, h, x0, y0 + 1);
    let c11 = fetch_plane(offset, w, h, x0 + 1, y0 + 1);
    let p00 = vec4<f32>(c00.rgb * c00.a, c00.a);
    let p10 = vec4<f32>(c10.rgb * c10.a, c10.a);
    let p01 = vec4<f32>(c01.rgb * c01.a, c01.a);
    let p11 = vec4<f32>(c11.rgb * c11.a, c11.a);
    let top = mix(p00, p10, tx);
    let bot = mix(p01, p11, tx);
    let p = mix(top, bot, ty);
    if p.a <= 1e-6 {
        return vec4<f32>(0.0);
    }
    return unpack4x8unorm(pack4x8unorm(vec4<f32>(clamp(p.rgb / p.a, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(p.a, 0.0, 1.0))));
}

fn transform_to_local(
    px: f32, py: f32,
    ox: f32, oy: f32,
    w: f32, h: f32,
    cos_inv: f32, sin_inv: f32,
    flip_x: bool, flip_y: bool,
) -> vec2<f32> {
    let cx = ox + w * 0.5;
    let cy = oy + h * 0.5;
    let dx = px - cx;
    let dy = py - cy;
    var rx = dx * cos_inv - dy * sin_inv;
    var ry = dx * sin_inv + dy * cos_inv;
    if flip_x { rx = -rx; }
    if flip_y { ry = -ry; }
    return vec2<f32>(rx + w * 0.5, ry + h * 0.5);
}

fn sample_layer_rgba(layer_idx: u32, doc_x: i32, doc_y: i32) -> vec4<f32> {
    let k = HEADER_LEN + RECORD_LEN * layer_idx;
    let offset = src[k];
    let w = src[k + 1u];
    let h = src[k + 2u];
    let ox = bitcast<f32>(src[k + 3u]);
    let oy = bitcast<f32>(src[k + 4u]);
    let flags = src[k + 7u];
    var s: vec4<f32>;
    if (flags & FLAG_BILINEAR) == 0u {
        var lx = doc_x - i32(ox);
        var ly = doc_y - i32(oy);
        if (flags & FLAG_FLIP_X) != 0u { lx = i32(w) - 1 - lx; }
        if (flags & FLAG_FLIP_Y) != 0u { ly = i32(h) - 1 - ly; }
        s = fetch_plane(offset, w, h, lx, ly);
    } else {
        let local = transform_to_local(
            f32(doc_x) + 0.5, f32(doc_y) + 0.5,
            ox, oy, f32(w), f32(h),
            bitcast<f32>(src[k + 8u]), bitcast<f32>(src[k + 9u]),
            (flags & FLAG_FLIP_X) != 0u, (flags & FLAG_FLIP_Y) != 0u,
        );
        s = sample_plane_bilinear(offset, w, h, local.x, local.y);
    }
    if s.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    var mask_a = 1.0;
    let mask_off = src[k + 10u];
    if mask_off != 0u {
        let mw = src[k + 11u];
        let mh = src[k + 12u];
        let mox = bitcast<f32>(src[k + 13u]);
        let moy = bitcast<f32>(src[k + 14u]);
        if (flags & FLAG_MASK_BILINEAR) == 0u {
            var mx = doc_x - i32(mox);
            var my = doc_y - i32(moy);
            if (flags & FLAG_MASK_FLIP_X) != 0u { mx = i32(mw) - 1 - mx; }
            if (flags & FLAG_MASK_FLIP_Y) != 0u { my = i32(mh) - 1 - my; }
            mask_a = fetch_plane(mask_off, mw, mh, mx, my).a;
        } else {
            let msx = bitcast<f32>(src[k + 15u]);
            let msy = bitcast<f32>(src[k + 16u]);
            let target_w = f32(mw) / max(msx, 1e-6);
            let target_h = f32(mh) / max(msy, 1e-6);
            let mlocal = transform_to_local(
                f32(doc_x) + 0.5, f32(doc_y) + 0.5,
                mox, moy, target_w, target_h,
                bitcast<f32>(src[k + 17u]), bitcast<f32>(src[k + 18u]),
                (flags & FLAG_MASK_FLIP_X) != 0u, (flags & FLAG_MASK_FLIP_Y) != 0u,
            );
            mask_a = sample_plane_bilinear(mask_off, mw, mh, mlocal.x * msx, mlocal.y * msy).a;
        }
    }
    return vec4<f32>(s.rgb, s.a * mask_a);
}

fn sample_clip_coverage(start_idx: u32, doc_x: i32, doc_y: i32) -> f32 {
    var cov = 1.0;
    var cur = start_idx;
    for (var hop = 0u; hop < 8u; hop++) {
        let k = HEADER_LEN + RECORD_LEN * cur;
        let flags = src[k + 7u];
        if (flags & FLAG_CLIP_TO) == 0u {
            break;
        }
        let base_idx = src[k + 19u];
        if base_idx >= cur {
            break;
        }
        let base_k = HEADER_LEN + RECORD_LEN * base_idx;
        let base_op = bitcast<f32>(src[base_k + 5u]);
        let base_s = sample_layer_rgba(base_idx, doc_x, doc_y);
        cov *= base_s.a * base_op;
        if cov <= 0.0 {
            return 0.0;
        }
        cur = base_idx;
    }
    return cov;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let reg_w = src[0];
    let reg_h = src[1];
    if id.x >= reg_w || id.y >= reg_h {
        return;
    }
    let doc_x = bitcast<i32>(src[3]) + i32(id.x);
    let doc_y = bitcast<i32>(src[4]) + i32(id.y);
    let count = src[2];
    var dst = vec4<f32>(0.0);
    for (var i = 0u; i < count; i++) {
        let k = HEADER_LEN + RECORD_LEN * i;
        var s = sample_layer_rgba(i, doc_x, doc_y);
        if s.a <= 0.0 {
            continue;
        }
        let flags = src[k + 7u];
        let op = bitcast<f32>(src[k + 5u]);
        var a = s.a * op;
        if (flags & FLAG_CLIP_TO) != 0u {
            a *= sample_clip_coverage(i, doc_x, doc_y);
        }
        if a <= 0.0 {
            continue;
        }
        if (flags & FLAG_COLOR_OVERLAY) != 0u {
            let ov_rgb = vec3<f32>(
                bitcast<f32>(src[k + 20u]),
                bitcast<f32>(src[k + 21u]),
                bitcast<f32>(src[k + 22u]),
            );
            let ov_a = clamp(bitcast<f32>(src[k + 23u]), 0.0, 1.0);
            s = vec4<f32>(mix(s.rgb, ov_rgb, ov_a), s.a);
        }
        let m = src[k + 6u];
        let b = blend_rgb(dst.rgb, s.rgb, m);
        let alpha = a + dst.a * (1.0 - a);
        let rgb = (a * mix(s.rgb, b, dst.a) + (1.0 - a) * dst.a * dst.rgb) / alpha;
        dst = unpack4x8unorm(pack4x8unorm(vec4<f32>(rgb, alpha)));
    }
    frame[id.y * reg_w + id.x] = pack4x8unorm(dst);
}
