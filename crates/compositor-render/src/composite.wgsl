// Header: width, height, count. Records: pixel offset, dimensions, signed
// origin, opacity, mode, mask offset (zero when absent), signed mask origin.
@group(0) @binding(0) var<storage,read> src: array<u32>;
@group(0) @binding(1) var<storage,read_write> frame: array<u32>;

fn channel(b:f32, s:f32, mode:u32) -> f32 {
    switch mode {
        case 1u: { return b*s; }
        case 2u: { return b+s-b*s; }
        case 3u: { return select(2*b*s,1-2*(1-b)*(1-s),b>=0.5); }
        case 4u: { return min(b,s); }
        case 5u: { return max(b,s); }
        case 6u: { if b==0 {return 0.0;} if s==1 {return 1.0;} return min(1.0,b/(1-s)); }
        case 7u: { if b==1 {return 1.0;} if s==0 {return 0.0;} return 1-min(1.0,(1-b)/s); }
        case 8u: { return abs(b-s); }
        case 9u: {
            let d=select(sqrt(b),((16*b-12)*b+4)*b,b<=0.25);
            return select(b+(2*s-1)*(d-b),b-(1-2*s)*b*(1-b),s<=0.5);
        }
        case 10u: { return select(2*b*s,1-2*(1-b)*(1-s),s>=0.5); }
        case 11u: { return b+s-2*b*s; }
        default: {return s;}
    }
}

@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x>=src[0] || id.y>=src[1] {return;}
    var dst=vec4<f32>(0);
    for(var i=0u;i<src[2];i++){
        let k=3u+10u*i;
        let w=src[k+1]; let h=src[k+2];
        let x=id.x-src[k+3]; let y=id.y-src[k+4];
        if x>=w || y>=h {continue;}
        let s=unpack4x8unorm(src[src[k]+y*w+x]);
        var a=s.a*bitcast<f32>(src[k+5]);
        if src[k+7]!=0u {
            let mx=id.x-src[k+8]; let my=id.y-src[k+9];
            if mx>=w || my>=h {continue;}
            a*=unpack4x8unorm(src[src[k+7]+my*w+mx]).a;
        }
        if a<=0 {continue;}
        let m=src[k+6];
        let b=vec3<f32>(channel(dst.r,s.r,m),channel(dst.g,s.g,m),channel(dst.b,s.b,m));
        let alpha=a+dst.a*(1-a);
        let rgb=(a*mix(s.rgb,b,dst.a)+(1-a)*dst.a*dst.rgb)/alpha;
        dst=unpack4x8unorm(pack4x8unorm(vec4<f32>(rgb,alpha)));
    }
    frame[id.y*src[0]+id.x]=pack4x8unorm(dst);
}
