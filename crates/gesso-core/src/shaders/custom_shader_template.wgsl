struct GessoUniforms {
    viewport_size: vec2<f32>,
    time: f32,
    zoom: f32,
    rect_px: vec4<f32>,
    corner_radius_px: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
    params: vec4<f32>,
}

@group(0) @binding(0) var<uniform> gesso_u: GessoUniforms;

struct CustomVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) local_px: vec2<f32>,
}

@vertex
fn vs_gesso_custom(@builtin(vertex_index) vid: u32) -> CustomVertexOut {
    let x = gesso_u.rect_px.x;
    let y = gesso_u.rect_px.y;
    let w = gesso_u.rect_px.z;
    let h = gesso_u.rect_px.w;
    let pad = 1.5;

    let x0 = x - pad;
    let y0 = y - pad;
    let x1 = x + w + pad;
    let y1 = y + h + pad;

    var px = vec2<f32>(x0, y0);
    switch (vid) {
        case 0u: { px = vec2<f32>(x0, y0); }
        case 1u: { px = vec2<f32>(x0, y1); }
        case 2u: { px = vec2<f32>(x1, y1); }
        case 3u: { px = vec2<f32>(x0, y0); }
        case 4u: { px = vec2<f32>(x1, y1); }
        default: { px = vec2<f32>(x1, y0); }
    }

    let ndc_x = (px.x / gesso_u.viewport_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (px.y / gesso_u.viewport_size.y) * 2.0;

    var out: CustomVertexOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = vec2<f32>((px.x - x) / max(w, 1e-4), (px.y - y) / max(h, 1e-4));
    out.local_px = px - vec2<f32>(x + w * 0.5, y + h * 0.5);
    return out;
}

fn gesso_sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// --- USER SHADER SNIPPET BEGIN ---
// Must define: fn gesso_fragment(uv: vec2<f32>, local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32>
__GESSO_USER_FRAGMENT__
// --- USER SHADER SNIPPET END ---

@fragment
fn fs_gesso_custom(in: CustomVertexOut) -> @location(0) vec4<f32> {
    let half_size = gesso_u.rect_px.zw * 0.5;
    let r = min(gesso_u.corner_radius_px, min(half_size.x, half_size.y));
    let d = gesso_sd_rounded_box(in.local_px, half_size, r);
    let mask = smoothstep(0.5, -0.5, d);
    if (mask <= 0.0) {
        discard;
    }
    let c = gesso_fragment(in.uv, in.local_px, gesso_u);
    return vec4<f32>(c.rgb, c.a * mask);
}
