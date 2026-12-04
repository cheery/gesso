@group(0) @binding(0)
var image_tex: texture_2d<f32>;

@group(0) @binding(1)
var image_sampler: sampler;

struct VertexInput {
    @location(0) pos_ndc: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) local_px: vec2<f32>,
    @location(3) half_size_px: vec2<f32>,
    // [corner_radius_px, border_width_px, 0.0, 0.0]
    @location(4) shape_params: vec4<f32>,
    @location(5) tint: vec4<f32>,
    @location(6) border_color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) local_px: vec2<f32>,
    @location(2) half_size_px: vec2<f32>,
    @location(3) shape_params: vec4<f32>,
    @location(4) tint: vec4<f32>,
    @location(5) border_color: vec4<f32>,
}

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_pos = vec4<f32>(in.pos_ndc, 0.0, 1.0);
    out.uv = in.uv;
    out.local_px = in.local_px;
    out.half_size_px = in.half_size_px;
    out.shape_params = in.shape_params;
    out.tint = in.tint;
    out.border_color = in.border_color;
    return out;
}

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let sampled = textureSample(image_tex, image_sampler, in.uv) * in.tint;
    let radius = in.shape_params.x;
    let border_w = in.shape_params.y;
    let d = sd_rounded_box(in.local_px, in.half_size_px, radius);
    let outer_cov = smoothstep(0.5, -0.5, d);
    if (outer_cov <= 0.0) {
        discard;
    }

    if (border_w > 0.0) {
        let inner_d = d + border_w;
        let fill_cov = smoothstep(0.5, -0.5, inner_d);
        let border_cov = clamp(outer_cov - fill_cov, 0.0, 1.0);
        let fill_a = sampled.a * fill_cov;
        let border_a = in.border_color.a * border_cov;
        let out_a = fill_a + border_a;
        if (out_a <= 1e-5) {
            discard;
        }
        let out_rgb = (sampled.rgb * fill_a + in.border_color.rgb * border_a) / out_a;
        return vec4<f32>(out_rgb, out_a);
    }

    return vec4<f32>(sampled.rgb, sampled.a * outer_cov);
}
