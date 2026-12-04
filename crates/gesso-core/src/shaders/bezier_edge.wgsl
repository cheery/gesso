struct VertexInput {
    @location(0) pos_ndc: vec2<f32>,
    @location(1) p_px: vec2<f32>,
    @location(2) a_px: vec2<f32>,
    @location(3) b_px: vec2<f32>,
    // >= 0.0: capsule segment half-width in px; < 0.0: directed arrowhead half-base (-half_width_px)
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

// Exact signed distance to an isosceles triangle with base width 2*w at y=0 and tip at (0, h).
fn sd_isosceles_arrow(p_local: vec2<f32>, w: f32, h: f32) -> f32 {
    let p = vec2<f32>(abs(p_local.x), h - p_local.y);
    let q = vec2<f32>(w, h);
    let a = p - q * clamp(dot(p, q) / max(dot(q, q), 1e-6), 0.0, 1.0);
    let b = p - q * vec2<f32>(clamp(p.x / max(q.x, 1e-6), 0.0, 1.0), 1.0);
    let s = -1.0;
    let d = min(
        vec2<f32>(dot(a, a), s * (p.x * q.y - p.y * q.x)),
        vec2<f32>(dot(b, b), s * (p.y - q.y))
    );
    return -sqrt(d.x) * sign(d.y);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    var d: f32;
    if (in.half_width_px < 0.0) {
        let axis = in.b_px - in.a_px;
        let len = max(length(axis), 1e-4);
        let t_dir = axis / len;
        let n_dir = vec2<f32>(-t_dir.y, t_dir.x);
        let rel = in.p_px - in.a_px;
        let local = vec2<f32>(dot(rel, n_dir), dot(rel, t_dir));
        d = sd_isosceles_arrow(local, -in.half_width_px, len);
    } else {
        d = sd_segment(in.p_px, in.a_px, in.b_px) - in.half_width_px;
    }

    let cov = smoothstep(0.5, -0.5, d);
    if (cov <= 0.0) {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * cov);
}
