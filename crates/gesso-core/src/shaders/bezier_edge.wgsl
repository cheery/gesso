struct VertexInput {
    @location(0) pos_ndc: vec2<f32>,
    @location(1) p_px: vec2<f32>,
    @location(2) a_px: vec2<f32>,
    @location(3) b_px: vec2<f32>,
    @location(4) half_width_px: f32,
    @location(5) color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) p_px: vec2<f32>,
    @location(1) a_px: vec2<f32>,
    @location(2) b_px: vec2<f32>,
    @location(3) half_width_px: f32,
    @location(4) color: vec4<f32>,
}

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_pos = vec4<f32>(in.pos_ndc, 0.0, 1.0);
    out.p_px = in.p_px;
    out.a_px = in.a_px;
    out.b_px = in.b_px;
    out.half_width_px = in.half_width_px;
    out.color = in.color;
    return out;
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let denom = max(dot(ba, ba), 1e-6);
    let h = clamp(dot(pa, ba) / denom, 0.0, 1.0);
    return length(pa - ba * h);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let d = sd_segment(in.p_px, in.a_px, in.b_px) - in.half_width_px;
    let cov = smoothstep(0.5, -0.5, d);
    if (cov <= 0.0) {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * cov);
}
