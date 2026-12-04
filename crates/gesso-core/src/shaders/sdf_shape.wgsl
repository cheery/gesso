struct SdfInstance {
    // [x0_ndc, y0_ndc, x1_ndc, y1_ndc] of the padded quad in clip space
    @location(0) ndc_rect: vec4<f32>,
    // [half_w_px, half_h_px, padded_half_w_px, padded_half_h_px]
    @location(1) local_extents_px: vec4<f32>,
    // [corner_radius_px, border_width_px, shadow_blur_px, 0.0]
    @location(2) shape_params: vec4<f32>,
    @location(3) fill_color: vec4<f32>,
    @location(4) border_color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_px: vec2<f32>,
    @location(1) half_size_px: vec2<f32>,
    @location(2) shape_params: vec4<f32>,
    @location(3) fill_color: vec4<f32>,
    @location(4) border_color: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: SdfInstance) -> VertexOutput {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
    );
    let c = corners[vid];
    let pos_ndc = vec2<f32>(
        mix(inst.ndc_rect.x, inst.ndc_rect.z, c.x),
        mix(inst.ndc_rect.y, inst.ndc_rect.w, c.y),
    );
    let local_px = (c * 2.0 - vec2<f32>(1.0, 1.0)) * inst.local_extents_px.zw;

    var out: VertexOutput;
    out.clip_pos = vec4<f32>(pos_ndc, 0.0, 1.0);
    out.local_px = local_px;
    out.half_size_px = inst.local_extents_px.xy;
    out.shape_params = inst.shape_params;
    out.fill_color = inst.fill_color;
    out.border_color = inst.border_color;
    return out;
}

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Fast Winitzki error-function approximation (max error < 3.5e-4 across R).
fn approx_erf(x: f32) -> f32 {
    let s = select(-1.0, 1.0, x >= 0.0);
    let x2 = x * x;
    let a = 0.147;
    let num = 1.27323954 + a * x2; // 4 / pi + a * x^2
    let den = 1.0 + a * x2;
    let e = exp(-x2 * (num / den));
    return s * sqrt(max(1.0 - e, 0.0));
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let radius = in.shape_params.x;
    let border_w = in.shape_params.y;
    let blur_px = in.shape_params.z;
    let d = sd_rounded_box(in.local_px, in.half_size_px, radius);

    // Analytic Gaussian rounded-box drop shadow branch (single-pass, zero offscreen blur).
    if (blur_px > 0.0) {
        let sigma = max(blur_px * 0.5, 0.5);
        let t = d / (sigma * 1.41421356);
        let cov = clamp(0.5 * (1.0 - approx_erf(t)), 0.0, 1.0);
        let alpha = in.fill_color.a * cov;
        if (alpha <= 0.002) {
            discard;
        }
        return vec4<f32>(in.fill_color.rgb, alpha);
    }

    let outer_cov = smoothstep(0.5, -0.5, d);
    if (outer_cov <= 0.0) {
        discard;
    }

    if (border_w > 0.0) {
        let inner_d = d + border_w;
        let fill_cov = smoothstep(0.5, -0.5, inner_d);
        let border_cov = clamp(outer_cov - fill_cov, 0.0, 1.0);
        let fill_a = in.fill_color.a * fill_cov;
        let border_a = in.border_color.a * border_cov;
        let out_a = fill_a + border_a;
        if (out_a <= 1e-5) {
            discard;
        }
        let out_rgb = (in.fill_color.rgb * fill_a + in.border_color.rgb * border_a) / out_a;
        return vec4<f32>(out_rgb, out_a);
    }

    return vec4<f32>(in.fill_color.rgb, in.fill_color.a * outer_cov);
}
