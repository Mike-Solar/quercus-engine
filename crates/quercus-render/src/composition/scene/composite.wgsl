// One invocation owns a canvas pixel. Dispatch order is paint order.
struct Params {
    dims: vec4<u32>,
    x: vec4<f32>,
    y: vec4<f32>,
    flags: vec4<u32>,
}
@group(0) @binding(0) var<storage, read> source: array<u32>;
@group(0) @binding(1) var<storage, read_write> canvas: array<u32>;
@group(0) @binding(2) var<storage, read> matte: array<u32>;
@group(0) @binding(3) var<uniform> p: Params;

fn adjust(c: vec4<f32>) -> vec4<f32> {
    let saturation=bitcast<f32>(p.flags.w);
    if saturation==1.0 && p.y.w==1.0 {return c;}
    let y=dot(c.rgb,vec3<f32>(0.2126,0.7152,0.0722));
    let rgb=mix(vec3<f32>(y),c.rgb,saturation)*p.y.w;
    return unpack4x8unorm(pack4x8unorm(vec4<f32>(rgb,c.a)));
}
fn texel(pos: vec2<u32>) -> vec4<f32> {
    let xy = min(pos, p.dims.zw - vec2<u32>(1));
    let c = adjust(unpack4x8unorm(source[xy.y*p.dims.z+xy.x]));
    return vec4<f32>(c.rgb*c.a, c.a);
}
fn sample_rgba(uv: vec2<f32>) -> vec4<f32> {
    if p.flags.x != 0u { return adjust(unpack4x8unorm(source[0])); }
    let pos = max(uv-vec2<f32>(0.5), vec2<f32>(0.0));
    let ij = vec2<u32>(pos);
    let f = fract(pos);
    let top = mix(texel(ij),texel(ij+vec2<u32>(1,0)),f.x);
    let bottom = mix(texel(ij+vec2<u32>(0,1)),texel(ij+vec2<u32>(1,1)),f.x);
    let c = mix(top,bottom,f.y);
    return unpack4x8unorm(pack4x8unorm(vec4<f32>(c.rgb/max(c.a,1e-10),c.a)));
}
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy>=p.dims.xy) {return;}
    let xy=vec3<f32>(vec2<f32>(id.xy)+0.5,1.0);
    let uv=vec2<f32>(dot(p.x.xyz,xy),dot(p.y.xyz,xy));
    if any(uv<vec2<f32>(0.0)) || any(uv>=vec2<f32>(p.dims.zw)){return;}
    let idx=id.y*p.dims.x+id.x;
    var coverage=p.x.w;
    if p.flags.z!=0u {
        let m=unpack4x8unorm(matte[idx]);
        var factor=m.a;
        if p.flags.z>=3u {factor*=dot(m.rgb,vec3<f32>(0.2126,0.7152,0.0722));}
        if (p.flags.z&1u)==0u {factor=1.0-factor;}
        coverage*=factor;
    }
    let s=sample_rgba(uv);
    let a=s.a*coverage;
    if a<=0.0{return;}
    let d=unpack4x8unorm(canvas[idx]);
    var color=s.rgb;
    switch p.flags.y {
        case 1u: {color=s.rgb*d.rgb;}
        case 2u: {color=s.rgb+d.rgb-s.rgb*d.rgb;}
        case 3u: {color=min(s.rgb+d.rgb,vec3<f32>(1.0));}
        default: {}
    }
    let alpha=a+d.a*(1.0-a);
    let rgb=(a*mix(s.rgb,color,d.a)+(1.0-a)*d.a*d.rgb)/alpha;
    canvas[idx]=pack4x8unorm(vec4<f32>(rgb,alpha));
}
