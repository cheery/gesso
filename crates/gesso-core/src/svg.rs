//! Deterministic vector SVG 1.1 exporter for `gesso_core::Scene` (`SPEC-013`).
//!
//! Projects every `DrawCmd` in `f64` world space with frustum culling matching
//! `GessoPipeline`, emitting crisp standalone XML without any external dependencies.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use crate::camera::{Camera2D, Viewport, WorldRect};
use crate::scene::{Color, DrawCmd, FontFamily, Scene};

/// Export `scene` framed by `camera` and `viewport` as a standalone SVG 1.1 document.
pub fn export_scene_svg(scene: &Scene, camera: &Camera2D, viewport: Viewport) -> String {
    let w = viewport.width.max(1);
    let h = viewport.height.max(1);
    let frustum = camera
        .visible_world_rect(viewport)
        .expand(4.0 / camera.zoom.max(Camera2D::MIN_ZOOM));

    let mut defs = String::new();
    let mut body = String::with_capacity(4096);
    let mut clip_id_counter = 0u32;
    let mut grad_id_counter = 0u32;
    let mut shadow_filters: BTreeMap<u32, String> = BTreeMap::new();
    let mut clip_depth = 0usize;

    // Background fill
    let _ = writeln!(
        body,
        "  <rect x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" fill=\"{}\"{}/>",
        hex_rgb(scene.background),
        opacity_attr("fill-opacity", scene.background.a),
    );

    for cmd in &scene.commands {
        match cmd {
            DrawCmd::PushClip(world_rect) => {
                clip_id_counter += 1;
                let id = format!("clip{clip_id_counter}");
                let [sx, sy, sw, sh] = project_rect(*world_rect, camera, viewport);
                let _ = writeln!(
                    defs,
                    "    <clipPath id=\"{id}\"><rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{:.2}\" height=\"{:.2}\"/></clipPath>",
                    sw.max(0.0),
                    sh.max(0.0),
                );
                let _ = writeln!(body, "  <g clip-path=\"url(#{id})\">");
                clip_depth += 1;
            }
            DrawCmd::PopClip => {
                if clip_depth > 0 {
                    body.push_str("  </g>\n");
                    clip_depth -= 1;
                }
            }
            DrawCmd::DropShadow(c) => {
                if c.color.a == 0 {
                    continue;
                }
                let shadow_world = WorldRect::new(
                    c.rect.x + c.offset[0] - c.spread,
                    c.rect.y + c.offset[1] - c.spread,
                    (c.rect.w + c.spread * 2.0).max(0.0),
                    (c.rect.h + c.spread * 2.0).max(0.0),
                );
                if !shadow_world.expand(c.blur_radius * 2.0).intersects(frustum) {
                    continue;
                }
                let [sx, sy, sw, sh] = project_rect(shadow_world, camera, viewport);
                if sw <= 0.1 || sh <= 0.1 {
                    continue;
                }
                let blur_px = (c.blur_radius * camera.zoom * 0.5).max(0.5);
                let blur_key = (blur_px * 10.0).round() as u32;
                let filter_id = shadow_filters
                    .entry(blur_key)
                    .or_insert_with(|| {
                        let fid = format!("shadow{blur_key}");
                        let _ = writeln!(
                            defs,
                            "    <filter id=\"{fid}\" x=\"-30%\" y=\"-30%\" width=\"160%\" height=\"160%\"><feGaussianBlur stdDeviation=\"{blur_px:.2}\"/></filter>"
                        );
                        fid
                    })
                    .clone();
                let rx = ((c.corner_radius + c.spread.max(0.0)) * camera.zoom)
                    .clamp(0.0, (sw * 0.5).min(sh * 0.5));
                let _ = writeln!(
                    body,
                    "  <rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" rx=\"{rx:.2}\" fill=\"{}\"{} filter=\"url(#{filter_id})\"/>",
                    hex_rgb(c.color),
                    opacity_attr("fill-opacity", c.color.a),
                );
            }
            DrawCmd::RoundedRect(c) => {
                if !c.rect.expand(c.border_width * 0.5).intersects(frustum) {
                    continue;
                }
                let [sx, sy, sw, sh] = project_rect(c.rect, camera, viewport);
                if sw <= 0.05 || sh <= 0.05 {
                    continue;
                }
                let rx = (c.corner_radius * camera.zoom).clamp(0.0, (sw * 0.5).min(sh * 0.5));
                let bw = (c.border_width * camera.zoom).max(0.0);
                let fill_str = if c.fill.a == 0 {
                    " fill=\"none\"".to_string()
                } else {
                    format!(
                        " fill=\"{}\"{}",
                        hex_rgb(c.fill),
                        opacity_attr("fill-opacity", c.fill.a)
                    )
                };
                let stroke_str = if bw <= 0.0 || c.border_color.a == 0 {
                    String::new()
                } else {
                    format!(
                        " stroke=\"{}\"{} stroke-width=\"{bw:.2}\"",
                        hex_rgb(c.border_color),
                        opacity_attr("stroke-opacity", c.border_color.a)
                    )
                };
                let _ = writeln!(
                    body,
                    "  <rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" rx=\"{rx:.2}\"{fill_str}{stroke_str}/>"
                );
            }
            DrawCmd::LinearGradientRect(c) => {
                if !c.rect.expand(c.border_width * 0.5).intersects(frustum) {
                    continue;
                }
                let [sx, sy, sw, sh] = project_rect(c.rect, camera, viewport);
                if sw <= 0.05 || sh <= 0.05 {
                    continue;
                }
                grad_id_counter += 1;
                let gid = format!("lgrad{grad_id_counter}");
                let rad = c.angle_deg.to_radians();
                let dx = rad.cos();
                let dy = rad.sin();
                let x1 = (0.5 - dx * 0.5).clamp(0.0, 1.0);
                let y1 = (0.5 - dy * 0.5).clamp(0.0, 1.0);
                let x2 = (0.5 + dx * 0.5).clamp(0.0, 1.0);
                let y2 = (0.5 + dy * 0.5).clamp(0.0, 1.0);
                let _ = writeln!(
                    defs,
                    "    <linearGradient id=\"{gid}\" x1=\"{x1:.4}\" y1=\"{y1:.4}\" x2=\"{x2:.4}\" y2=\"{y2:.4}\"><stop offset=\"0%\" stop-color=\"{}\"{}/><stop offset=\"100%\" stop-color=\"{}\"{}/></linearGradient>",
                    hex_rgb(c.start_color),
                    opacity_attr("stop-opacity", c.start_color.a),
                    hex_rgb(c.end_color),
                    opacity_attr("stop-opacity", c.end_color.a),
                );
                let rx = (c.corner_radius * camera.zoom).clamp(0.0, (sw * 0.5).min(sh * 0.5));
                let bw = (c.border_width * camera.zoom).max(0.0);
                let stroke_str = if bw <= 0.0 || c.border_color.a == 0 {
                    String::new()
                } else {
                    format!(
                        " stroke=\"{}\"{} stroke-width=\"{bw:.2}\"",
                        hex_rgb(c.border_color),
                        opacity_attr("stroke-opacity", c.border_color.a)
                    )
                };
                let _ = writeln!(
                    body,
                    "  <rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" rx=\"{rx:.2}\" fill=\"url(#{gid})\"{stroke_str}/>"
                );
            }
            DrawCmd::ImageRect(c) => {
                if !c.rect.expand(c.border_width * 0.5).intersects(frustum) {
                    continue;
                }
                let [sx, sy, sw, sh] = project_rect(c.rect, camera, viewport);
                if sw <= 0.05 || sh <= 0.05 {
                    continue;
                }
                let rx = (c.corner_radius * camera.zoom).clamp(0.0, (sw * 0.5).min(sh * 0.5));
                let bw = (c.border_width * camera.zoom).max(0.0);
                let stroke_str = if bw <= 0.0 || c.border_color.a == 0 {
                    String::new()
                } else {
                    format!(
                        " stroke=\"{}\"{} stroke-width=\"{bw:.2}\"",
                        hex_rgb(c.border_color),
                        opacity_attr("stroke-opacity", c.border_color.a)
                    )
                };
                let _ = writeln!(
                    body,
                    "  <rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" rx=\"{rx:.2}\" fill=\"#111827\" fill-opacity=\"0.85\"{stroke_str} data-gesso-image-id=\"{}\"/>",
                    c.image_id.0
                );
            }
            DrawCmd::VectorPath(c) => {
                if c.points.len() < 2 {
                    continue;
                }
                let mut min_x = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for &p in &c.points {
                    if p[0].is_finite() && p[1].is_finite() {
                        min_x = min_x.min(p[0]);
                        max_x = max_x.max(p[0]);
                        min_y = min_y.min(p[1]);
                        max_y = max_y.max(p[1]);
                    }
                }
                if !min_x.is_finite() {
                    continue;
                }
                let bounds = WorldRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
                    .expand(c.stroke_width * 0.5 + 1.0);
                if !bounds.intersects(frustum) {
                    continue;
                }
                let mut pts_attr = String::new();
                for (i, &p) in c.points.iter().enumerate() {
                    if !p[0].is_finite() || !p[1].is_finite() {
                        continue;
                    }
                    let sp = camera.world_to_screen(p, viewport);
                    if i > 0 {
                        pts_attr.push(' ');
                    }
                    let _ = write!(pts_attr, "{:.2},{:.2}", sp[0], sp[1]);
                }
                if pts_attr.is_empty() {
                    continue;
                }
                let tag = if c.closed { "polygon" } else { "polyline" };
                let fill_str = if c.closed && c.fill.a > 0 {
                    format!(
                        " fill=\"{}\"{}",
                        hex_rgb(c.fill),
                        opacity_attr("fill-opacity", c.fill.a)
                    )
                } else {
                    " fill=\"none\"".to_string()
                };
                let sw = (c.stroke_width * camera.zoom).max(0.0);
                let stroke_str = if sw > 0.0 && c.stroke_color.a > 0 {
                    let dash_str = if c.dash_pattern.is_empty() {
                        String::new()
                    } else {
                        let vals: Vec<String> = c
                            .dash_pattern
                            .iter()
                            .copied()
                            .filter(|v| v.is_finite() && *v > 1e-6)
                            .map(|v| format!("{:.2}", v * camera.zoom))
                            .collect();
                        if vals.is_empty() {
                            String::new()
                        } else {
                            format!(" stroke-dasharray=\"{}\"", vals.join(","))
                        }
                    };
                    format!(
                        " stroke=\"{}\"{} stroke-width=\"{sw:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{dash_str}",
                        hex_rgb(c.stroke_color),
                        opacity_attr("stroke-opacity", c.stroke_color.a)
                    )
                } else {
                    String::new()
                };
                let _ = writeln!(
                    body,
                    "  <{tag} points=\"{pts_attr}\"{fill_str}{stroke_str}/>"
                );
            }
            DrawCmd::CubicBezier(c) => {
                let min_x = c.p0[0].min(c.p1[0]).min(c.p2[0]).min(c.p3[0]);
                let max_x = c.p0[0].max(c.p1[0]).max(c.p2[0]).max(c.p3[0]);
                let min_y = c.p0[1].min(c.p1[1]).min(c.p2[1]).min(c.p3[1]);
                let max_y = c.p0[1].max(c.p1[1]).max(c.p2[1]).max(c.p3[1]);
                let hull = WorldRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
                    .expand(c.thickness * 0.5 + c.arrow_end);
                if !hull.intersects(frustum) {
                    continue;
                }
                let sp0 = camera.world_to_screen(c.p0, viewport);
                let sp1 = camera.world_to_screen(c.p1, viewport);
                let sp2 = camera.world_to_screen(c.p2, viewport);
                let sp3 = camera.world_to_screen(c.p3, viewport);
                let sw = (c.thickness * camera.zoom).max(0.5);
                let arrow_len = c.arrow_end * camera.zoom;

                let mut end_pt = sp3;
                let mut arrow_poly: Option<([f64; 2], [f64; 2], [f64; 2])> = None;
                if arrow_len >= 1.5 {
                    let dir = end_tangent(sp0, sp1, sp2, sp3);
                    let nx = -dir[1];
                    let ny = dir[0];
                    let half_base = (arrow_len * 0.48).max(sw * 0.72);
                    let base = [sp3[0] - dir[0] * arrow_len, sp3[1] - dir[1] * arrow_len];
                    let left = [base[0] + nx * half_base, base[1] + ny * half_base];
                    let right = [base[0] - nx * half_base, base[1] - ny * half_base];
                    end_pt = [
                        sp3[0] - dir[0] * (arrow_len * 0.68),
                        sp3[1] - dir[1] * (arrow_len * 0.68),
                    ];
                    arrow_poly = Some((sp3, left, right));
                }

                let _ = writeln!(
                    body,
                    "  <path d=\"M {:.2},{:.2} C {:.2},{:.2} {:.2},{:.2} {:.2},{:.2}\" fill=\"none\" stroke=\"{}\"{} stroke-width=\"{sw:.2}\" stroke-linecap=\"round\"/>",
                    sp0[0],
                    sp0[1],
                    sp1[0],
                    sp1[1],
                    sp2[0],
                    sp2[1],
                    end_pt[0],
                    end_pt[1],
                    hex_rgb(c.color),
                    opacity_attr("stroke-opacity", c.color.a),
                );
                if let Some((tip, left, right)) = arrow_poly {
                    let _ = writeln!(
                        body,
                        "  <polygon points=\"{:.2},{:.2} {:.2},{:.2} {:.2},{:.2}\" fill=\"{}\"{}/>",
                        tip[0],
                        tip[1],
                        left[0],
                        left[1],
                        right[0],
                        right[1],
                        hex_rgb(c.color),
                        opacity_attr("fill-opacity", c.color.a),
                    );
                }
            }
            DrawCmd::Text(c) => {
                if c.text.is_empty() {
                    continue;
                }
                let est_w = match c.max_width {
                    Some(mw) if mw > 0.0 => mw,
                    _ => (c.text.lines().map(|l| l.chars().count()).max().unwrap_or(1) as f64)
                        * c.font_size
                        * 1.15,
                };
                let est_h = (c.text.lines().count().max(1) as f64) * c.font_size * 1.6;
                let est_rect = WorldRect::new(c.origin[0], c.origin[1], est_w, est_h);
                if !est_rect.intersects(frustum) {
                    continue;
                }
                let sp = camera.world_to_screen(c.origin, viewport);
                let font_px = c.font_size * camera.zoom;
                if font_px < 1.5 {
                    continue;
                }
                let (fam, weight_attr) = match c.family {
                    FontFamily::Sans => ("Liberation Sans, DejaVu Sans, sans-serif", ""),
                    FontFamily::Mono => ("Liberation Mono, DejaVu Sans Mono, monospace", ""),
                    FontFamily::SansBold => (
                        "Liberation Sans, DejaVu Sans, sans-serif",
                        " font-weight=\"bold\"",
                    ),
                    FontFamily::MonoBold => (
                        "Liberation Mono, DejaVu Sans Mono, monospace",
                        " font-weight=\"bold\"",
                    ),
                };
                let baseline_y = sp[1] + font_px * 0.82;
                let line_step = font_px * 1.25;
                let lines: Vec<&str> = c.text.split('\n').collect();
                if lines.len() == 1 {
                    let _ = writeln!(
                        body,
                        "  <text x=\"{:.2}\" y=\"{baseline_y:.2}\" font-family=\"{fam}\"{weight_attr} font-size=\"{font_px:.2}\" fill=\"{}\"{}>{}</text>",
                        sp[0],
                        hex_rgb(c.color),
                        opacity_attr("fill-opacity", c.color.a),
                        xml_escape(lines[0]),
                    );
                } else {
                    let _ = write!(
                        body,
                        "  <text x=\"{:.2}\" y=\"{baseline_y:.2}\" font-family=\"{fam}\"{weight_attr} font-size=\"{font_px:.2}\" fill=\"{}\"{}>",
                        sp[0],
                        hex_rgb(c.color),
                        opacity_attr("fill-opacity", c.color.a),
                    );
                    for (li, line) in lines.iter().enumerate() {
                        let ly = baseline_y + (li as f64) * line_step;
                        let _ = write!(
                            body,
                            "<tspan x=\"{:.2}\" y=\"{ly:.2}\">{}</tspan>",
                            sp[0],
                            xml_escape(line),
                        );
                    }
                    body.push_str("</text>\n");
                }
            }
            DrawCmd::ShaderRect(c) => {
                if !c.rect.intersects(frustum) {
                    continue;
                }
                let [sx, sy, sw, sh] = project_rect(c.rect, camera, viewport);
                if sw <= 0.1 || sh <= 0.1 {
                    continue;
                }
                grad_id_counter += 1;
                let gid = format!("shader{grad_id_counter}");
                // Vector gradient approximation tinted by `params.rgb` (exact GPU shader pixels
                // are captured in the companion PNG snapshot).
                let ar = (c.params[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                let ag = (c.params[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                let ab = (c.params[2].clamp(0.0, 1.0) * 255.0).round() as u8;
                let accent = if ar == 0 && ag == 0 && ab == 0 {
                    Color::from_hex(0x38BDF8)
                } else {
                    Color::rgb(ar, ag, ab)
                };
                let _ = writeln!(
                    defs,
                    "    <linearGradient id=\"{gid}\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\"><stop offset=\"0%\" stop-color=\"#121C30\"/><stop offset=\"55%\" stop-color=\"{}\" stop-opacity=\"0.65\"/><stop offset=\"100%\" stop-color=\"#121C30\"/></linearGradient>",
                    hex_rgb(accent),
                );
                let rx = (c.corner_radius * camera.zoom).clamp(0.0, (sw * 0.5).min(sh * 0.5));
                let _ = writeln!(
                    body,
                    "  <rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" rx=\"{rx:.2}\" fill=\"url(#{gid})\"/>"
                );
            }
            DrawCmd::SparklineChart(c) => {
                if !c.rect.intersects(frustum) {
                    continue;
                }
                let [sx, sy, sw, sh] = project_rect(c.rect, camera, viewport);
                if sw <= 2.0 || sh <= 2.0 {
                    continue;
                }
                let rx = (c.corner_radius * camera.zoom).clamp(0.0, (sw * 0.5).min(sh * 0.5));
                let bw = (1.0 * camera.zoom).max(0.75);
                let _ = writeln!(
                    body,
                    "  <rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" rx=\"{rx:.2}\" fill=\"{}\"{} stroke=\"{}\" stroke-width=\"{bw:.2}\"/>",
                    hex_rgb(c.background),
                    opacity_attr("fill-opacity", c.background.a),
                    hex_rgb(c.border_color),
                );

                clip_id_counter += 1;
                let cid = format!("clip{clip_id_counter}");
                let _ = writeln!(
                    defs,
                    "    <clipPath id=\"{cid}\"><rect x=\"{sx:.2}\" y=\"{sy:.2}\" width=\"{sw:.2}\" height=\"{sh:.2}\" rx=\"{rx:.2}\"/></clipPath>"
                );
                let _ = writeln!(body, "  <g clip-path=\"url(#{cid})\">");

                let pad_x = (6.0 * camera.zoom).clamp(2.0, sw * 0.12);
                let pad_top = (15.0 * camera.zoom).clamp(4.0, sh * 0.32);
                let pad_bot = (6.0 * camera.zoom).clamp(2.0, sh * 0.16);
                let plot_x0 = sx + pad_x;
                let plot_w = (sw - pad_x * 2.0).max(2.0);
                let plot_y0 = sy + pad_top;
                let plot_h = (sh - pad_top - pad_bot).max(2.0);
                let plot_y1 = plot_y0 + plot_h;

                if c.grid_lines > 0 && c.grid_color.a > 0 {
                    for gi in 1..=c.grid_lines {
                        let t = gi as f64 / (c.grid_lines + 1) as f64;
                        let gy = plot_y0 + t * plot_h;
                        let _ = writeln!(
                            body,
                            "    <line x1=\"{plot_x0:.2}\" y1=\"{gy:.2}\" x2=\"{:.2}\" y2=\"{gy:.2}\" stroke=\"{}\"{} stroke-width=\"1.0\"/>",
                            plot_x0 + plot_w,
                            hex_rgb(c.grid_color),
                            opacity_attr("stroke-opacity", c.grid_color.a),
                        );
                    }
                }

                for series in &c.series {
                    let finite: Vec<f64> = series
                        .values
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite())
                        .collect();
                    if finite.is_empty() {
                        continue;
                    }
                    let (lo, hi) = match series.domain {
                        Some([d_lo, d_hi])
                            if d_lo.is_finite() && d_hi.is_finite() && d_hi > d_lo =>
                        {
                            (d_lo, d_hi)
                        }
                        _ => {
                            let mut min_v = f64::INFINITY;
                            let mut max_v = f64::NEG_INFINITY;
                            for &v in &finite {
                                min_v = min_v.min(v);
                                max_v = max_v.max(v);
                            }
                            let span = max_v - min_v;
                            if span.abs() < 1e-9 {
                                (min_v - 1.0, max_v + 1.0)
                            } else {
                                (min_v - span * 0.08, max_v + span * 0.08)
                            }
                        }
                    };
                    let inv_span = 1.0 / (hi - lo);
                    let n = finite.len();
                    let pts: Vec<[f64; 2]> = finite
                        .iter()
                        .enumerate()
                        .map(|(i, &val)| {
                            let tx = if n == 1 {
                                0.5
                            } else {
                                i as f64 / (n - 1) as f64
                            };
                            let norm = ((val - lo) * inv_span).clamp(0.0, 1.0);
                            [plot_x0 + tx * plot_w, plot_y1 - norm * plot_h]
                        })
                        .collect();

                    if series.fill_color.a > 0 && pts.len() >= 2 {
                        grad_id_counter += 1;
                        let gid = format!("area{grad_id_counter}");
                        let top_a = series.fill_color.a as f64 / 255.0;
                        let _ = writeln!(
                            defs,
                            "    <linearGradient id=\"{gid}\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0%\" stop-color=\"{}\" stop-opacity=\"{top_a:.3}\"/><stop offset=\"100%\" stop-color=\"{}\" stop-opacity=\"0\"/></linearGradient>",
                            hex_rgb(series.fill_color),
                            hex_rgb(series.fill_color),
                        );
                        let mut poly = String::new();
                        for p in &pts {
                            let _ = write!(poly, "{:.2},{:.2} ", p[0], p[1]);
                        }
                        let _ = write!(
                            poly,
                            "{:.2},{plot_y1:.2} {:.2},{plot_y1:.2}",
                            pts[pts.len() - 1][0],
                            pts[0][0],
                        );
                        let _ = writeln!(
                            body,
                            "    <polygon points=\"{poly}\" fill=\"url(#{gid})\"/>"
                        );
                    }

                    if pts.len() >= 2 {
                        let mut line_pts = String::new();
                        for (i, p) in pts.iter().enumerate() {
                            if i > 0 {
                                line_pts.push(' ');
                            }
                            let _ = write!(line_pts, "{:.2},{:.2}", p[0], p[1]);
                        }
                        let sw_px = (series.stroke_width * camera.zoom).max(1.2);
                        let _ = writeln!(
                            body,
                            "    <polyline points=\"{line_pts}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{sw_px:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
                            hex_rgb(series.stroke_color),
                        );
                    }

                    if let Some(&last) = pts.last() {
                        let dot_r = ((series.stroke_width * 1.45) * camera.zoom).clamp(2.2, 5.5);
                        let _ = writeln!(
                            body,
                            "    <circle cx=\"{:.2}\" cy=\"{:.2}\" r=\"{dot_r:.2}\" fill=\"{}\" stroke=\"#0F172A\" stroke-width=\"1.0\"/>",
                            last[0],
                            last[1],
                            hex_rgb(series.stroke_color),
                        );
                    }
                }
                body.push_str("  </g>\n");
            }
        }
    }

    while clip_depth > 0 {
        body.push_str("  </g>\n");
        clip_depth -= 1;
    }

    let mut svg = String::with_capacity(defs.len() + body.len() + 192);
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">"
    );
    if !defs.is_empty() {
        svg.push_str("  <defs>\n");
        svg.push_str(&defs);
        svg.push_str("  </defs>\n");
    }
    svg.push_str(&body);
    svg.push_str("</svg>\n");
    svg
}

/// Write `export_scene_svg(...)` to `path` as UTF-8 text.
pub fn write_scene_svg(
    path: impl AsRef<Path>,
    scene: &Scene,
    camera: &Camera2D,
    viewport: Viewport,
) -> Result<(), String> {
    let svg = export_scene_svg(scene, camera, viewport);
    std::fs::write(path.as_ref(), svg.as_bytes())
        .map_err(|e| format!("Failed to write SVG {}: {e}", path.as_ref().display()))
}

fn project_rect(r: WorldRect, camera: &Camera2D, vp: Viewport) -> [f64; 4] {
    let tl = camera.world_to_screen([r.x, r.y], vp);
    [tl[0], tl[1], r.w * camera.zoom, r.h * camera.zoom]
}

fn end_tangent(p0: [f64; 2], p1: [f64; 2], p2: [f64; 2], p3: [f64; 2]) -> [f64; 2] {
    for prev in [p2, p1, p0] {
        let dx = p3[0] - prev[0];
        let dy = p3[1] - prev[1];
        let len = (dx * dx + dy * dy).sqrt();
        if len > 1e-6 {
            return [dx / len, dy / len];
        }
    }
    [1.0, 0.0]
}

fn hex_rgb(c: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn opacity_attr(name: &str, alpha: u8) -> String {
    if alpha == 255 {
        String::new()
    } else {
        format!(" {name}=\"{:.3}\"", alpha as f64 / 255.0)
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}
