//! Gesso Core: Headless-first unified 2D/vector, text, curve, and WGSL shader renderer.

pub mod bezier;
pub mod camera;
pub mod headless;
pub mod pipeline;
pub mod scene;
pub mod svg;
pub mod text;
pub mod vector;

pub use bezier::{eval_cubic, flatten_cubic_bezier};
pub use camera::{Camera2D, CameraTween, Viewport, WorldRect};
pub use headless::{AdapterPreference, AdapterSummary, HeadlessRenderer, RenderedFrame};
pub use pipeline::{FrameStats, GessoPipeline};
pub use scene::{
    Color, CubicBezierCmd, DrawCmd, DropShadowCmd, FontFamily, ImageFilter, ImageId, ImageRectCmd,
    LinearGradientRectCmd, RoundedRectCmd, Scene, ShaderId, ShaderRectCmd, SparklineChartCmd,
    SparklineSeries, TextCmd, VectorPathCmd,
};
pub use svg::{export_scene_svg, write_scene_svg};
pub use text::TextEngine;
pub use vector::{
    dash_polyline_segments, polygon_signed_area_2, tessellate_arc, tessellate_ring_sector,
    triangle_area, triangulate_polygon,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_pixel_near(actual: [u8; 4], expected: [u8; 4], tol: u8, label: &str) {
        for ch in 0..4 {
            let diff = actual[ch].abs_diff(expected[ch]);
            assert!(
                diff <= tol,
                "{label}: channel {ch} got {actual:?}, expected {expected:?} (tol {tol})"
            );
        }
    }

    fn count_non_bg_pixels(frame: &RenderedFrame, bg: [u8; 4], threshold: u8) -> usize {
        let mut count = 0usize;
        for px in frame.rgba.chunks_exact(4) {
            let max_diff = px[0]
                .abs_diff(bg[0])
                .max(px[1].abs_diff(bg[1]))
                .max(px[2].abs_diff(bg[2]));
            if max_diff > threshold {
                count += 1;
            }
        }
        count
    }

    /// SPEC-001 Example 1: f64 camera-relative transform stability at large pan offsets.
    #[test]
    fn spec001_example_1_f64_camera_precision_at_million_offset() {
        let cam = Camera2D::new([1_000_000.0, -500_000.0], 2.0);
        let vp = Viewport::new(800, 600);
        let p = [1_000_010.5, -499_985.25];

        let screen = cam.world_to_screen(p, vp);
        assert!((screen[0] - 421.0).abs() <= 1e-9, "screen={screen:?}");
        assert!((screen[1] - 329.5).abs() <= 1e-9, "screen={screen:?}");

        let round_trip = cam.screen_to_world(screen, vp);
        assert!((round_trip[0] - p[0]).abs() <= 1e-9, "rt={round_trip:?}");
        assert!((round_trip[1] - p[1]).abs() <= 1e-9, "rt={round_trip:?}");

        let ndc = cam.world_to_ndc_f32(p, vp);
        let expected_ndc_x = (21.0 / 400.0) as f32;
        let expected_ndc_y = (-29.5 / 300.0) as f32;
        assert!(((ndc[0] - expected_ndc_x) * 400.0).abs() < 1e-5);
        assert!(((ndc[1] - expected_ndc_y) * 300.0).abs() < 1e-5);
    }

    /// SPEC-001 Example 2: Zoom-to-cursor fixed point invariant.
    #[test]
    fn spec001_example_2_zoom_to_cursor_fixed_point() {
        let mut cam = Camera2D::new([100.0, 200.0], 1.0);
        let vp = Viewport::new(1000, 800);
        let cursor = [750.0, 600.0];

        let world_before = cam.screen_to_world(cursor, vp);
        assert!((world_before[0] - 350.0).abs() <= 1e-9);
        assert!((world_before[1] - 400.0).abs() <= 1e-9);

        cam.zoom_at(cursor, 2.0, vp);
        assert!((cam.zoom - 2.0).abs() <= 1e-9);
        assert!((cam.center[0] - 225.0).abs() <= 1e-9);
        assert!((cam.center[1] - 300.0).abs() <= 1e-9);

        let screen_after = cam.world_to_screen(world_before, vp);
        assert!((screen_after[0] - cursor[0]).abs() <= 1e-9);
        assert!((screen_after[1] - cursor[1]).abs() <= 1e-9);
    }

    /// SPEC-001 Example 4a: Headless offscreen RGBA & PNG readback at 10^6 pan offset.
    #[test]
    fn spec001_example_4a_headless_offscreen_rgba_and_png() {
        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto)
            .expect("headless wgpu renderer must initialize");
        let vp = Viewport::new(128, 128);
        let cam = Camera2D::new([1_000_000.0, -500_000.0], 1.0);
        let mut scene = Scene::new(Color::from_hex(0x12161E));
        scene.push_rect(
            WorldRect::centered(1_000_000.0, -500_000.0, 64.0, 64.0),
            Color::from_hex(0xE85D4A),
        );

        let frame = renderer.render(&scene, &cam, vp).expect("render must succeed");
        assert_pixel_near(frame.pixel(4, 4), [0x12, 0x16, 0x1E, 0xFF], 1, "background");
        assert_pixel_near(frame.pixel(64, 64), [0xE8, 0x5D, 0x4A, 0xFF], 1, "center rect");
        assert_pixel_near(frame.pixel(124, 124), [0x12, 0x16, 0x1E, 0xFF], 1, "br bg");

        let png_bytes = frame.encode_png().expect("PNG encoding must succeed");
        assert!(png_bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

        if let Ok(mut sw) = HeadlessRenderer::new(AdapterPreference::SoftwareFallback) {
            let sw_frame = sw.render(&scene, &cam, vp).expect("software render must succeed");
            assert_pixel_near(sw_frame.pixel(4, 4), [0x12, 0x16, 0x1E, 0xFF], 1, "sw bg");
            assert_pixel_near(sw_frame.pixel(64, 64), [0xE8, 0x5D, 0x4A, 0xFF], 1, "sw rect");
        }
    }

    /// SPEC-002 Example 1: Analytic SDF rounded rectangle + crisp border.
    #[test]
    fn spec002_example_1_sdf_rounded_rect_and_border() {
        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();
        let vp = Viewport::new(140, 100);
        let cam = Camera2D::new([70.0, 50.0], 1.0);
        let mut scene = Scene::new(Color::from_hex(0x12161E));
        scene.push_rounded_rect(
            WorldRect::new(20.0, 20.0, 100.0, 60.0),
            12.0,
            Color::from_hex(0x223042),
            4.0,
            Color::from_hex(0x38BDF8),
        );

        let frame = renderer.render(&scene, &cam, vp).unwrap();
        // Outside rounded corner at (20, 20) -> pure background
        assert_pixel_near(frame.pixel(20, 20), [0x12, 0x16, 0x1E, 0xFF], 1, "rounded corner bg");
        // Top border midpoint (70, 22) -> pure border color
        assert_pixel_near(frame.pixel(70, 22), [0x38, 0xBD, 0xF8, 0xFF], 2, "top border");
        // Interior center (70, 50) -> pure fill color
        assert_pixel_near(frame.pixel(70, 50), [0x22, 0x30, 0x42, 0xFF], 2, "interior fill");
    }

    /// SPEC-002 Example 2: Adaptive screen-space anti-aliased cubic Bezier curve.
    #[test]
    fn spec002_example_2_adaptive_cubic_bezier_curve() {
        let p0 = [20.0, 64.0];
        let p1 = [70.0, 14.0];
        let p2 = [130.0, 114.0];
        let p3 = [180.0, 64.0];

        // Verify analytical midpoint B(0.5) == (100, 64)
        let mid = eval_cubic(p0, p1, p2, p3, 0.5);
        assert!((mid[0] - 100.0).abs() < 1e-9 && (mid[1] - 64.0).abs() < 1e-9);

        // Verify adaptive flattening grows strictly with zoom (0.25x < 4.0x)
        let scale = |p: [f64; 2], s: f64| [p[0] * s, p[1] * s];
        let segs_025 = flatten_cubic_bezier(
            scale(p0, 0.25),
            scale(p1, 0.25),
            scale(p2, 0.25),
            scale(p3, 0.25),
            0.25,
        );
        let segs_400 = flatten_cubic_bezier(
            scale(p0, 4.0),
            scale(p1, 4.0),
            scale(p2, 4.0),
            scale(p3, 4.0),
            0.25,
        );
        assert!(
            segs_400.len() > segs_025.len(),
            "4x segs ({}) must exceed 0.25x segs ({})",
            segs_400.len(),
            segs_025.len()
        );

        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();
        let vp = Viewport::new(200, 128);
        let cam = Camera2D::new([100.0, 64.0], 1.0);
        let mut scene = Scene::new(Color::from_hex(0x12161E));
        scene.push_cubic_bezier(p0, p1, p2, p3, 6.0, Color::from_hex(0xF59E0B));

        let frame = renderer.render(&scene, &cam, vp).unwrap();
        assert_pixel_near(frame.pixel(100, 64), [0xF5, 0x9E, 0x0B, 0xFF], 2, "curve midpoint");
        assert_pixel_near(frame.pixel(100, 10), [0x12, 0x16, 0x1E, 0xFF], 1, "far bg");
    }

    /// SPEC-002 Example 3: Zoom-aware native-resolution glyph atlas text across 0.25x, 1x, 4x.
    #[test]
    fn spec002_example_3_zoom_aware_glyph_atlas_text() {
        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();
        let [mw, mh] = renderer.measure_text("GESSO", FontFamily::Mono, 24.0, None);
        assert!(mw > 40.0 && mh >= 20.0, "measured=({mw}, {mh})");

        let vp = Viewport::new(512, 192);
        let bg = [0x12, 0x16, 0x1E, 0xFF];
        let mut scene = Scene::new(Color::from_hex(0x12161E));
        scene.push_text(
            [-40.0, -12.0],
            "GESSO",
            FontFamily::Mono,
            24.0,
            Color::from_hex(0xE2E8F0),
            None,
        );

        let mut ink_counts = Vec::new();
        for zoom in [0.25, 1.0, 4.0] {
            let cam = Camera2D::new([0.0, 0.0], zoom);
            let frame = renderer.render(&scene, &cam, vp).unwrap();
            ink_counts.push(count_non_bg_pixels(&frame, bg, 8));
        }

        assert!(
            ink_counts[0] > 0 && ink_counts[0] < ink_counts[1] && ink_counts[1] < ink_counts[2],
            "ink counts must grow strictly with zoom: {ink_counts:?}"
        );
        // Verify atlas rasterized native pixel sizes 6 px (0.25x), 24 px (1x), and 96 px (4x).
        for px in [6u16, 24u16, 96u16] {
            assert!(
                renderer.text_engine().has_cached_px(FontFamily::Mono, 'G', px),
                "expected native atlas entry for 'G' at {px} px"
            );
        }
    }

    /// SPEC-002 Example 4: Nested scissor clipping including empty clip intersection.
    #[test]
    fn spec002_example_4_nested_scissor_clipping() {
        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();
        let vp = Viewport::new(200, 120);
        let cam = Camera2D::new([100.0, 60.0], 1.0);
        let mut scene = Scene::new(Color::from_hex(0x12161E));

        scene.push_clip(WorldRect::new(50.0, 30.0, 60.0, 60.0));
        scene.push_rect(
            WorldRect::new(10.0, 40.0, 180.0, 40.0),
            Color::from_hex(0xEF4444),
        );
        // Nested disjoint clip must produce zero draws and zero wgpu validation errors.
        scene.push_clip(WorldRect::new(140.0, 30.0, 40.0, 60.0));
        scene.push_rect(
            WorldRect::new(0.0, 0.0, 200.0, 120.0),
            Color::from_hex(0x22C55E),
        );
        scene.pop_clip();
        scene.pop_clip();

        let frame = renderer.render(&scene, &cam, vp).unwrap();
        assert_pixel_near(frame.pixel(80, 60), [0xEF, 0x44, 0x44, 0xFF], 2, "inside clip");
        assert_pixel_near(frame.pixel(25, 60), [0x12, 0x16, 0x1E, 0xFF], 1, "left of clip");
        assert_pixel_near(frame.pixel(150, 60), [0x12, 0x16, 0x1E, 0xFF], 1, "right of clip");
    }

    /// SPEC-002 Example 5: Inline custom WGSL shader card + invalid WGSL handling +
    /// multi-zoom (0.25x, 1.0x, 4.0x) single-pass composite showcase on Auto & Lavapipe.
    #[test]
    fn spec002_example_5_custom_wgsl_shader_and_multi_zoom_showcase() {
        let gradient_wgsl = r#"
fn gesso_fragment(uv: vec2<f32>, _local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(uv.x, uv.y, u.params.x, 1.0);
}
"#;
        let pulse_wgsl = r#"
fn gesso_fragment(uv: vec2<f32>, _local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let wave = 0.5 + 0.5 * sin((uv.x * 6.28318) + u.time * 2.0);
    let r = mix(0.05, 0.14, wave);
    let g = mix(0.32, 0.72, wave * (1.0 - 0.35 * uv.y));
    let b = mix(0.45, 0.85, 1.0 - uv.y * 0.4);
    return vec4<f32>(r, g, b, 1.0);
}
"#;

        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();

        // Invalid WGSL must return Err without panicking.
        let bad_missing_fn = renderer.register_shader("fn wrong() -> f32 { return 1.0; }");
        assert!(bad_missing_fn.is_err());
        let bad_syntax = renderer.register_shader(
            "fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> { return NOT_A_VALID_EXPR; }",
        );
        assert!(bad_syntax.is_err(), "expected WGSL validation error");

        // Verify exact custom shader UV gradient + SDF rounded-rect corner masking.
        let grad_id = renderer.register_shader(gradient_wgsl).unwrap();
        let vp_unit = Viewport::new(160, 160);
        let cam_unit = Camera2D::new([80.0, 80.0], 1.0);
        let mut unit_scene = Scene::new(Color::from_hex(0x12161E));
        unit_scene.push_shader_rect(
            WorldRect::new(20.0, 20.0, 120.0, 120.0),
            16.0,
            grad_id,
            [0.5, 0.0, 0.0, 0.0],
        );
        let unit_frame = renderer.render(&unit_scene, &cam_unit, vp_unit).unwrap();
        // Corner outside radius -> background
        assert_pixel_near(unit_frame.pixel(20, 20), [0x12, 0x16, 0x1E, 0xFF], 1, "shader corner");
        // uv = (0.25, 0.25) -> screen (50, 50)
        assert_pixel_near(unit_frame.pixel(50, 50), [64, 64, 128, 255], 4, "shader uv 0.25");
        // uv = (0.75, 0.75) -> screen (110, 110)
        assert_pixel_near(unit_frame.pixel(110, 110), [191, 191, 128, 255], 4, "shader uv 0.75");

        // Build full composite showcase combining ALL primitives in ONE render pass.
        let build_showcase = |pulse_id: ShaderId| -> Scene {
            let mut s = Scene::new(Color::from_hex(0x0F172A));
            // Card 1: Taut supervisor node with custom WGSL status shader header
            s.push_rounded_rect(
                WorldRect::new(-280.0, -110.0, 220.0, 220.0),
                14.0,
                Color::from_hex(0x1E293B),
                2.0,
                Color::from_hex(0x38BDF8),
            );
            s.push_shader_rect(
                WorldRect::new(-268.0, -98.0, 196.0, 64.0),
                8.0,
                pulse_id,
                [1.0, 0.0, 0.0, 0.0],
            );
            s.push_text(
                [-256.0, -78.0],
                "taut::source",
                FontFamily::Sans,
                18.0,
                Color::from_hex(0xF8FAFC),
                Some(180.0),
            );
            s.push_circle(
                [-252.0, -12.0],
                6.0,
                Color::from_hex(0x22C55E),
                1.5,
                Color::from_hex(0xDCFCE7),
            );
            s.push_text(
                [-238.0, -21.0],
                "RUNNING  pid 4821",
                FontFamily::Mono,
                13.0,
                Color::from_hex(0xCBD5E1),
                None,
            );

            // Bezier capability pull edge from Card 1 -> Card 2
            s.push_cubic_bezier(
                [-60.0, 0.0],
                [0.0, -70.0],
                [0.0, 70.0],
                [60.0, 0.0],
                4.0,
                Color::from_hex(0xF59E0B),
            );

            // Card 2: Consumer node with clipped monospace stderr log pane
            s.push_rounded_rect(
                WorldRect::new(60.0, -110.0, 240.0, 220.0),
                14.0,
                Color::from_hex(0x1E293B),
                2.0,
                Color::from_hex(0x94A3B8),
            );
            s.push_text(
                [76.0, -94.0],
                "taut::worker",
                FontFamily::Sans,
                18.0,
                Color::from_hex(0xF8FAFC),
                Some(200.0),
            );
            let log_box = WorldRect::new(74.0, -56.0, 212.0, 150.0);
            s.push_rounded_rect(
                log_box,
                8.0,
                Color::from_hex(0x0B1120),
                1.0,
                Color::from_hex(0x334155),
            );
            s.push_clip(log_box);
            s.push_text(
                [84.0, -46.0],
                "[00:01] pull granted\n[00:02] tx_begin #42\n[00:03] clip test line that extends far past right edge >>>",
                FontFamily::Mono,
                12.0,
                Color::from_hex(0x93C5FD),
                None,
            );
            s.pop_clip();
            s
        };

        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();
        let vp_show = Viewport::new(720, 420);
        let bg = [0x0F, 0x17, 0x2A, 0xFF];

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut r) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto, "Auto adapter must exist");
                continue;
            };
            let pulse_id = r.register_shader(pulse_wgsl).unwrap();
            let showcase = build_showcase(pulse_id);

            let mut counts = Vec::new();
            for (label, zoom) in [("025x", 0.25), ("100x", 1.0), ("400x", 4.0)] {
                let cam = Camera2D::new([0.0, 0.0], zoom);
                let frame = r.render_at_time(&showcase, &cam, vp_show, 0.75).unwrap();
                let non_bg = count_non_bg_pixels(&frame, bg, 6);
                counts.push(non_bg);
                let png = frame.encode_png().unwrap();
                assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

                if dump && pref == AdapterPreference::Auto {
                    let _ = std::fs::create_dir_all("outputs/phase1");
                    let _ = frame.write_png(format!("outputs/phase1/showcase_{label}.png"));
                }
            }
            assert!(
                counts[0] > 500 && counts[1] > counts[0] && counts[2] > counts[1],
                "Adapter {:?} showcase coverage should grow with zoom: {counts:?}",
                r.adapter_summary()
            );
        }
    }

    /// SPEC-007 Example 1: In-place WGSL `update_shader` hot-swap & last-known-good recovery.
    #[test]
    fn spec007_example_1_in_place_wgsl_hot_swap_and_recovery() {
        let green_wgsl = r#"
fn gesso_fragment(_uv: vec2<f32>, _local_px: vec2<f32>, _u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(0.08, 0.90, 0.20, 1.0);
}
"#;
        let blue_wgsl = r#"
fn gesso_fragment(_uv: vec2<f32>, _local_px: vec2<f32>, _u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(0.10, 0.25, 0.95, 1.0);
}
"#;
        let broken_wgsl = r#"
fn gesso_fragment(_uv: vec2<f32>, _local_px: vec2<f32>, _u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(0.10, 0.25, ???);
}
"#;

        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let vp = Viewport::new(64, 64);

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut r) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let id = r.register_shader(green_wgsl).expect("green WGSL compiles");

            let mut scene = Scene::new(Color::from_hex(0x0B1020));
            scene.push_shader_rect(WorldRect::new(-24.0, -24.0, 48.0, 48.0), 4.0, id, [0.0; 4]);

            let f_green = r.render(&scene, &cam, vp).unwrap();
            let px_g = f_green.pixel(32, 32);
            assert!(px_g[1] > 200 && px_g[2] < 80, "expected green, got {px_g:?}");

            // Hot-swap in place to blue at the exact same ShaderId
            r.update_shader(id, blue_wgsl).expect("blue WGSL hot-swaps");
            let f_blue = r.render(&scene, &cam, vp).unwrap();
            let px_b = f_blue.pixel(32, 32);
            assert!(px_b[2] > 210 && px_b[1] < 90, "expected blue, got {px_b:?}");

            // Broken WGSL returns diagnostic Err AND preserves last-known-good blue shader!
            let err = r
                .update_shader(id, broken_wgsl)
                .expect_err("broken WGSL must fail cleanly");
            assert!(
                !err.is_empty() && err.to_lowercase().contains("wgsl"),
                "expected clear WGSL diagnostic, got: {err}"
            );
            let f_still_blue = r.render(&scene, &cam, vp).unwrap();
            let px_keep = f_still_blue.pixel(32, 32);
            assert!(
                px_keep[2] > 210 && px_keep[1] < 90,
                "last-known-good blue pipeline must survive invalid update, got {px_keep:?}"
            );
        }
    }

    /// SPEC-008 Example 1: Single-pass multi-series GPU sparkline rendering, clipping & edge cases.
    #[test]
    fn spec008_example_1_gpu_sparkline_multi_series_and_edge_cases() {
        let bg = Color::from_hex(0x0B1020);
        let bg_px = [0x0B, 0x10, 0x20, 0xFF];
        let chart_rect = WorldRect::new(-160.0, -80.0, 320.0, 160.0);
        let chart_cmd = SparklineChartCmd {
            rect: chart_rect,
            corner_radius: 8.0,
            background: Color::from_hex(0x111827),
            border_color: Color::from_hex(0x334155),
            grid_color: Color::rgba(148, 163, 184, 38),
            grid_lines: 3,
            series: vec![
                SparklineSeries::new(
                    "CPU",
                    vec![1.0, 3.0, 2.0, 5.0, 8.0, 6.5, 9.2],
                    Color::from_hex(0x38BDF8),
                ),
                SparklineSeries::new(
                    "MEM",
                    vec![6.0, 4.0, 5.0, 3.0, 4.0, 4.5, 3.8],
                    Color::from_hex(0x22C55E),
                ),
            ],
        };

        let mut scene = Scene::new(bg);
        scene.push_sparkline_chart(chart_cmd.clone());

        let vp = Viewport::new(400, 240);
        let cam = Camera2D::new([0.0, 0.0], 1.0);

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut r) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let frame = r.render(&scene, &cam, vp).unwrap();
            let png = frame.encode_png().unwrap();
            assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // Check cyan and emerald series pixels appear strictly inside the chart bounds
            let mut cyan_inside = 0usize;
            let mut green_inside = 0usize;
            for y in 42..198 {
                for x in 42..358 {
                    let [rv, gv, bv, _] = frame.pixel(x, y);
                    if bv > 140 && gv > 110 && rv < 110 {
                        cyan_inside += 1;
                    }
                    if gv > 130 && rv < 100 && bv < 130 {
                        green_inside += 1;
                    }
                }
            }
            assert!(
                cyan_inside > 80 && green_inside > 80,
                "Adapter {:?}: expected both cyan ({cyan_inside}) and green ({green_inside}) sparkline pixels",
                r.adapter_summary()
            );

            // Verify zero pixel leak outside chart rect
            assert_pixel_near(frame.pixel(5, 5), bg_px, 2, "outside top-left");
            assert_pixel_near(frame.pixel(394, 234), bg_px, 2, "outside bottom-right");

            // Edge cases: empty, single sample, constant flat line, and NaN/Inf values
            let mut edge_scene = Scene::new(bg);
            edge_scene.push_sparkline_chart(SparklineChartCmd {
                rect: chart_rect,
                corner_radius: 6.0,
                background: Color::from_hex(0x111827),
                border_color: Color::from_hex(0x334155),
                grid_color: Color::TRANSPARENT,
                grid_lines: 0,
                series: vec![
                    SparklineSeries::new("empty", vec![], Color::from_hex(0x38BDF8)),
                    SparklineSeries::new("single", vec![42.0], Color::from_hex(0x22C55E)),
                    SparklineSeries::new("flat", vec![5.0, 5.0, 5.0], Color::from_hex(0xF59E0B)),
                    SparklineSeries::new(
                        "nan_safe",
                        vec![1.0, f64::NAN, f64::INFINITY, 2.0],
                        Color::from_hex(0xEF4444),
                    ),
                ],
            });
            let f_edge = r.render(&edge_scene, &cam, vp).unwrap();
            assert!(count_non_bg_pixels(&f_edge, bg_px, 6) > 500);

            // Million-offset world-space precision test
            let mut far_scene = Scene::new(bg);
            let mut far_cmd = chart_cmd.clone();
            far_cmd.rect = WorldRect::new(1_000_000.0 - 160.0, -500_000.0 - 80.0, 320.0, 160.0);
            far_scene.push_sparkline_chart(far_cmd);
            let cam_far = Camera2D::new([1_000_000.0, -500_000.0], 1.0);
            let f_far = r.render(&far_scene, &cam_far, vp).unwrap();
            let c_orig = count_non_bg_pixels(&frame, bg_px, 6);
            let c_far = count_non_bg_pixels(&f_far, bg_px, 6);
            assert!(
                c_orig.abs_diff(c_far) < 250,
                "million-offset sparkline coverage drifted: orig={c_orig} vs far={c_far}"
            );
        }
    }

    /// SPEC-010 Example 1: `Camera2D::fit_bounds` and logarithmic cubic ease-out `CameraTween`.
    #[test]
    fn spec010_example_1_fit_bounds_and_camera_tween() {
        let bounds = WorldRect::new(-400.0, -200.0, 800.0, 400.0);
        let vp = Viewport::new(1280, 720);
        let fit = Camera2D::fit_bounds(bounds, vp, 64.0, 2.0);
        assert!(fit.center[0].abs() < 1e-9 && fit.center[1].abs() < 1e-9);
        assert!(
            (fit.zoom - 1.44).abs() < 1e-9,
            "expected zoom 1.44, got {}",
            fit.zoom
        );

        let mut tween = CameraTween::new(
            Camera2D::new([0.0, 0.0], 0.5),
            Camera2D::new([1000.0, -500.0], 2.0),
            0.25,
        );
        let c0 = tween.sample_at(0.0);
        assert!((c0.center[0]).abs() < 1e-9 && (c0.center[1]).abs() < 1e-9);
        assert!((c0.zoom - 0.5).abs() < 1e-9);
        assert!(!tween.is_finished());

        let c_mid = tween.advance(0.125);
        assert!(
            (c_mid.center[0] - 875.0).abs() < 1e-9 && (c_mid.center[1] + 437.5).abs() < 1e-9,
            "mid center={:?}",
            c_mid.center
        );
        let expected_mid_zoom = 0.5 * 4.0_f64.powf(0.875);
        assert!(
            (c_mid.zoom - expected_mid_zoom).abs() < 1e-6,
            "mid zoom={} expected={expected_mid_zoom}",
            c_mid.zoom
        );
        assert!(!tween.is_finished());

        let c_end = tween.advance(0.20);
        assert!(
            (c_end.center[0] - 1000.0).abs() < 1e-9 && (c_end.center[1] + 500.0).abs() < 1e-9
        );
        assert!((c_end.zoom - 2.0).abs() < 1e-9);
        assert!(tween.is_finished());
    }

    /// SPEC-011 Example 1: `f64` world-space frustum culling zero-false-cull & exact pixel parity.
    #[test]
    fn spec011_example_1_frustum_culling_parity_and_bezier_convex_hull() {
        let vp = Viewport::new(640, 480);
        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let bg = Color::from_hex(0x0F172A);

        let build_visible_card = |s: &mut Scene| {
            let r = WorldRect::new(-100.0, -60.0, 200.0, 120.0);
            s.push_drop_shadow(r, 12.0, [0.0, 8.0], 14.0, 1.0, Color::rgba(0, 0, 0, 140));
            s.push_rounded_rect(r, 12.0, Color::from_hex(0x1E293B), 2.0, Color::from_hex(0x38BDF8));
            s.push_text(
                [-80.0, -16.0],
                "VISIBLE",
                FontFamily::Sans,
                20.0,
                Color::from_hex(0xF8FAFC),
                None,
            );
        };

        let mut scene_base = Scene::new(bg);
        build_visible_card(&mut scene_base);

        let mut scene_many = Scene::new(bg);
        build_visible_card(&mut scene_many);
        for i in 0..100 {
            let ox = 2000.0 + (i % 10) as f64 * 420.0;
            let oy = -2000.0 + (i / 10) as f64 * 320.0;
            let r = WorldRect::new(ox, oy, 300.0, 200.0);
            scene_many.push_drop_shadow(r, 12.0, [0.0, 8.0], 14.0, 0.0, Color::rgba(0, 0, 0, 120));
            scene_many.push_rounded_rect(
                r,
                12.0,
                Color::from_hex(0x1E293B),
                2.0,
                Color::from_hex(0x22C55E),
            );
            scene_many.push_directed_cubic_bezier(
                [ox, oy],
                [ox + 100.0, oy - 40.0],
                [ox + 200.0, oy + 40.0],
                [ox + 300.0, oy],
                3.0,
                Color::from_hex(0xF59E0B),
                12.0,
            );
            scene_many.push_text(
                [ox + 16.0, oy + 16.0],
                format!("OFFSCREEN_CARD_{i}"),
                FontFamily::Mono,
                14.0,
                Color::from_hex(0xCBD5E1),
                None,
            );
        }

        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();
        let f_base = renderer.render(&scene_base, &cam, vp).unwrap();
        let f_many = renderer.render(&scene_many, &cam, vp).unwrap();
        let stats = renderer.last_frame_stats();
        assert!(
            stats.culled_commands >= 400,
            "expected >= 400 off-screen commands culled, got {stats:?}"
        );
        assert_eq!(stats.rendered_commands, 3, "only the 3 visible commands should render");
        assert_eq!(
            f_base.rgba, f_many.rgba,
            "culled off-screen cards must produce byte-exact identical RGBA pixels"
        );

        // Convex-hull Bezier test: endpoints off-screen left, control points pull curve through center.
        let mut hull_scene = Scene::new(bg);
        hull_scene.push_cubic_bezier(
            [-500.0, 0.0],
            [300.0, -100.0],
            [300.0, 100.0],
            [-500.0, 0.0],
            6.0,
            Color::from_hex(0xF59E0B),
        );
        let f_hull = renderer.render(&hull_scene, &cam, vp).unwrap();
        let hull_stats = renderer.last_frame_stats();
        assert_eq!(hull_stats.culled_commands, 0, "visible Bezier belly must not be culled");
        // Midpoint B(0.5) = 0.125*(-500) + 0.375*300 + 0.375*300 + 0.125*(-500) = +100, y = 0 -> screen (420, 240)
        assert_pixel_near(f_hull.pixel(420, 240), [0xF5, 0x9E, 0x0B, 0xFF], 4, "bezier belly");
    }

    /// SPEC-011 Example 2: Rapid zoom-sweep glyph-atlas exhaustion & frame-safe eviction/repack.
    #[test]
    fn spec011_example_2_glyph_atlas_exhaustion_eviction_and_midframe_safety() {
        let mut renderer = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();
        let vp = Viewport::new(720, 360);
        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let bg = Color::from_hex(0x0B1020);
        let bg_px = [0x0B, 0x10, 0x20, 0xFF];
        let sample_text = "ABCDEFGHIJKLM NOPQRSTUVWXYZ abcdefghijklm nopqrstuvwxyz 0123456789";

        // Sweep 45 distinct font pixel sizes from 18 px to 118 px to guarantee shelf atlas fills
        for step in 0..45 {
            let font_px = 18.0 + step as f64 * 2.25;
            let mut scene = Scene::new(bg);
            scene.push_text(
                [-340.0, -140.0],
                sample_text,
                FontFamily::Sans,
                font_px,
                Color::from_hex(0xF8FAFC),
                Some(680.0),
            );
            scene.push_text(
                [-340.0, 10.0],
                sample_text,
                FontFamily::Mono,
                font_px,
                Color::from_hex(0x38BDF8),
                Some(680.0),
            );
            let frame = renderer.render(&scene, &cam, vp).unwrap();
            assert!(
                count_non_bg_pixels(&frame, bg_px, 12) > 50,
                "step={step} font_px={font_px:.1}: rendered text disappeared after atlas sweep"
            );
        }

        let stats = renderer.last_frame_stats();
        assert!(
            stats.atlas_repacks >= 1 && stats.atlas_evictions > 0,
            "expected atlas eviction & repack during 45-size sweep, got {stats:?}"
        );

        // Verify zero mid-frame UV corruption: render 10 distinct text runs across top..bottom
        // with large fresh pixel sizes that push the atlas across a repack boundary mid-frame.
        let mut multi_scene = Scene::new(bg);
        for row in 0..10 {
            let y = -165.0 + row as f64 * 33.0;
            multi_scene.push_text(
                [-340.0, y],
                format!("ROW_{row:02}_GESSO_ATLAS_CHECK_XYZ"),
                if row % 2 == 0 {
                    FontFamily::Sans
                } else {
                    FontFamily::Mono
                },
                22.0 + (row as f64) * 0.5,
                Color::from_hex(0xE2E8F0),
                None,
            );
        }
        let f_multi = renderer.render(&multi_scene, &cam, vp).unwrap();
        let count_band = |y0: u32, y1: u32| -> usize {
            let mut n = 0usize;
            for y in y0..y1 {
                for x in 10..700 {
                    let px = f_multi.pixel(x, y);
                    if px[0].abs_diff(bg_px[0]).max(px[1].abs_diff(bg_px[1])) > 20 {
                        n += 1;
                    }
                }
            }
            n
        };
        let top_ink = count_band(10, 48);
        let bot_ink = count_band(305, 355);
        assert!(
            top_ink > 100 && bot_ink > 100,
            "both first row ({top_ink}) and last row ({bot_ink}) must have crisp ink with zero UV corruption"
        );
    }

    /// SPEC-011 Example 3: Analytic SDF drop shadow Gaussian falloff & directed Bezier arrowhead.
    #[test]
    fn spec011_example_3_sdf_drop_shadow_and_directed_bezier_arrowhead() {
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut r) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };

            // 1. Analytic SDF drop shadow on light canvas -> monotonic luminance fade below card
            let vp_s = Viewport::new(240, 180);
            let cam_s = Camera2D::new([120.0, 90.0], 1.0);
            let mut s_shadow = Scene::new(Color::from_hex(0xE2E8F0));
            let card_r = WorldRect::new(60.0, 50.0, 120.0, 80.0);
            s_shadow.push_drop_shadow(
                card_r,
                12.0,
                [0.0, 8.0],
                16.0,
                0.0,
                Color::rgba(0, 0, 0, 200),
            );
            s_shadow.push_rounded_rect(
                card_r,
                12.0,
                Color::from_hex(0xFFFFFF),
                1.0,
                Color::from_hex(0xCBD5E1),
            );
            let f_s = r.render(&s_shadow, &cam_s, vp_s).unwrap();
            let lum = |y: u32| f_s.pixel(120, y)[0];
            let (l132, l138, l146, l174) = (lum(132), lum(138), lum(146), lum(174));
            assert!(
                l132 < l138 && l138 < l146 && l146 < l174,
                "Adapter {:?}: shadow luminance must fade monotonically: 132={l132}, 138={l138}, 146={l146}, 174={l174}",
                r.adapter_summary()
            );
            assert!(l174 >= 220, "far background should return to 0xE2 (226), got {l174}");

            // 2. Directed Bezier arrowhead -> sharp tip at (210, 70), zero protrusion past tip
            let vp_a = Viewport::new(260, 140);
            let cam_a = Camera2D::new([130.0, 70.0], 1.0);
            let mut s_arr = Scene::new(Color::from_hex(0x12161E));
            s_arr.push_directed_cubic_bezier(
                [30.0, 70.0],
                [90.0, 20.0],
                [150.0, 120.0],
                [210.0, 70.0],
                4.0,
                Color::from_hex(0xF59E0B),
                16.0,
            );
            let f_a = r.render(&s_arr, &cam_a, vp_a).unwrap();
            // Interior of arrowhead behind tip along arrival tangent from (150, 120) -> (210, 70)
            let p_body = f_a.pixel(202, 74);
            assert!(
                p_body[0] > 200 && p_body[1] > 120 && p_body[2] < 40,
                "Adapter {:?}: expected amber arrowhead interior at (202,74), got {p_body:?}",
                r.adapter_summary()
            );
            // Just past tip (214, 70) must remain pure dark background (no round cap protrusion!)
            assert_pixel_near(
                f_a.pixel(214, 70),
                [0x12, 0x16, 0x1E, 0xFF],
                2,
                "past arrow tip must be pure bg",
            );

            if dump && pref == AdapterPreference::Auto {
                let mut showcase = Scene::new(Color::from_hex(0x0B1020));
                let c1 = WorldRect::new(-240.0, -90.0, 190.0, 150.0);
                let c2 = WorldRect::new(60.0, -90.0, 190.0, 150.0);
                showcase.push_directed_cubic_bezier(
                    [-50.0, -15.0],
                    [5.0, -65.0],
                    [5.0, 35.0],
                    [58.0, -15.0],
                    3.5,
                    Color::from_hex(0xF59E0B),
                    14.0,
                );
                showcase.push_directed_cubic_bezier(
                    [-50.0, 25.0],
                    [5.0, 55.0],
                    [5.0, 55.0],
                    [58.0, 25.0],
                    3.0,
                    Color::from_hex(0x38BDF8),
                    13.0,
                );
                for (rect, title, border) in [
                    (c1, "Source Card", Color::from_hex(0x38BDF8)),
                    (c2, "Target Card", Color::from_hex(0x22C55E)),
                ] {
                    showcase.push_drop_shadow(
                        rect,
                        12.0,
                        [0.0, 10.0],
                        20.0,
                        2.0,
                        Color::rgba(0, 0, 0, 170),
                    );
                    showcase.push_rounded_rect(rect, 12.0, Color::from_hex(0x161E2E), 2.0, border);
                    showcase.push_text(
                        [rect.x + 16.0, rect.y + 18.0],
                        title,
                        FontFamily::Sans,
                        16.0,
                        Color::from_hex(0xF8FAFC),
                        None,
                    );
                }
                let f_show = r
                    .render(&showcase, &Camera2D::new([0.0, -10.0], 1.25), Viewport::new(720, 360))
                    .unwrap();
                let _ = std::fs::create_dir_all("outputs/wrk013");
                let _ = f_show.write_png("outputs/wrk013/shadows_and_arrows.png");
            }
        }
    }

    /// SPEC-013 Example 1: Deterministic vector SVG export, XML escaping & frustum culling.
    #[test]
    fn spec013_example_1_deterministic_vector_svg_export_and_culling() {
        let vp = Viewport::new(800, 480);
        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let mut scene = Scene::new(Color::from_hex(0x0B1020));

        let card = WorldRect::new(-280.0, -140.0, 240.0, 220.0);
        scene.push_drop_shadow(card, 12.0, [0.0, 8.0], 16.0, 1.0, Color::rgba(0, 0, 0, 140));
        scene.push_rounded_rect(
            card,
            12.0,
            Color::from_hex(0x161E2E),
            2.0,
            Color::from_hex(0x38BDF8),
        );
        scene.push_clip(card);
        scene.push_text(
            [-264.0, -124.0],
            "A < B & \"C\" > 'D'",
            FontFamily::Mono,
            13.0,
            Color::from_hex(0xF8FAFC),
            None,
        );
        scene.push_shader_rect(
            WorldRect::new(-264.0, -90.0, 208.0, 36.0),
            6.0,
            ShaderId(0),
            [0.13, 0.77, 0.37, 1.0],
        );
        scene.push_sparkline_chart(SparklineChartCmd {
            rect: WorldRect::new(-264.0, -40.0, 208.0, 96.0),
            corner_radius: 6.0,
            background: Color::from_hex(0x0D1526),
            border_color: Color::from_hex(0x263449),
            grid_color: Color::rgba(148, 163, 184, 40),
            grid_lines: 2,
            series: vec![SparklineSeries::new(
                "CPU",
                vec![1.0, 3.0, 2.0, 5.0, 4.0],
                Color::from_hex(0x38BDF8),
            )],
        });
        scene.pop_clip();

        scene.push_directed_cubic_bezier(
            [-40.0, -30.0],
            [40.0, -90.0],
            [40.0, 30.0],
            [120.0, -30.0],
            3.0,
            Color::from_hex(0xF59E0B),
            14.0,
        );

        // Off-screen card at x = 9000.0 must be frustum-culled out of SVG output
        scene.push_rounded_rect(
            WorldRect::new(9000.0, 0.0, 240.0, 160.0),
            10.0,
            Color::from_hex(0x1E293B),
            1.5,
            Color::from_hex(0x94A3B8),
        );
        scene.push_text(
            [9020.0, 20.0],
            "OFFSCREEN_MARKER",
            FontFamily::Sans,
            16.0,
            Color::from_hex(0xF8FAFC),
            None,
        );

        let svg1 = export_scene_svg(&scene, &cam, vp);
        let svg2 = export_scene_svg(&scene, &cam, vp);
        assert_eq!(svg1, svg2, "SVG export must be byte-exact deterministic");
        assert!(
            svg1.starts_with(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"800\" height=\"480\" viewBox=\"0 0 800 480\">"
            ),
            "unexpected SVG header"
        );
        assert!(svg1.trim_end().ends_with("</svg>"));
        assert!(svg1.contains("<filter "));
        assert!(svg1.contains("<clipPath "));
        assert!(svg1.contains("<path d=\"M "));
        assert!(svg1.contains("<polygon points=\""));
        assert!(svg1.contains("<polyline points=\""));
        assert!(svg1.contains("<linearGradient "));
        assert!(svg1.contains("A &lt; B &amp; &quot;C&quot; &gt; &apos;D&apos;"));
        assert!(
            !svg1.contains("OFFSCREEN_MARKER"),
            "off-screen text must be frustum-culled out of SVG"
        );
    }

    /// SPEC-015 Example 1: GPU RGBA image quads (`Nearest` vs `Linear`, sub-UV, rounded SDF mask,
    /// in-place `update_image`, and validation errors) on both Auto & SoftwareFallback.
    #[test]
    fn spec015_example_1_gpu_image_quads_and_live_update() {
        let vp = Viewport::new(240, 240);
        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let bg = Color::from_hex(0x0F172A);

        // 2x2 checkerboard: [Red, Green; Blue, White]
        let checker: [u8; 16] = [
            255, 0, 0, 255, 0, 255, 0, 255, // row 0: TL red, TR green
            0, 0, 255, 255, 255, 255, 255, 255, // row 1: BL blue, BR white
        ];
        let cyan: [u8; 16] = [
            0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255,
        ];

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };

            // Validation guards must fail cleanly without panicking
            assert!(renderer.register_image(0, 2, &[], ImageFilter::Nearest).is_err());
            assert!(renderer.register_image(2, 2, &[0u8; 12], ImageFilter::Nearest).is_err());
            assert!(
                renderer
                    .update_image(ImageId(99), 2, 2, &checker, ImageFilter::Nearest)
                    .is_err()
            );

            let img_id = renderer
                .register_image(2, 2, &checker, ImageFilter::Nearest)
                .expect("valid 2x2 RGBA upload");

            // World rect [-80..80, -80..80] maps to screen [40..200, 40..200]
            let mut scene = Scene::new(bg);
            scene.push_image_rect(
                WorldRect::new(-80.0, -80.0, 160.0, 160.0),
                24.0,
                img_id,
                [0.0, 0.0, 1.0, 1.0],
                Color::rgb(255, 255, 255),
                0.0,
                Color::TRANSPARENT,
            );
            let frame1 = renderer.render(&scene, &cam, vp).unwrap();
            assert_pixel_near(frame1.pixel(80, 80), [255, 0, 0, 255], 3, "TL red");
            assert_pixel_near(frame1.pixel(160, 80), [0, 255, 0, 255], 3, "TR green");
            assert_pixel_near(frame1.pixel(80, 160), [0, 0, 255, 255], 3, "BL blue");
            assert_pixel_near(frame1.pixel(160, 160), [255, 255, 255, 255], 3, "BR white");
            // Outer rounded corner must be cleanly masked back to scene background
            assert_pixel_near(
                frame1.pixel(42, 42),
                [bg.r, bg.g, bg.b, 255],
                3,
                "rounded corner clip",
            );

            // Sub-UV crop selecting only bottom-left Blue texel [0.0..0.5, 0.5..1.0]
            let mut sub_scene = Scene::new(bg);
            sub_scene.push_image_rect(
                WorldRect::new(-80.0, -80.0, 160.0, 160.0),
                0.0,
                img_id,
                [0.0, 0.5, 0.5, 1.0],
                Color::rgb(255, 255, 255),
                0.0,
                Color::TRANSPARENT,
            );
            let sub_frame = renderer.render(&sub_scene, &cam, vp).unwrap();
            assert_pixel_near(sub_frame.pixel(120, 120), [0, 0, 255, 255], 3, "sub-UV blue");

            // In-place update_image to solid Cyan
            renderer
                .update_image(img_id, 2, 2, &cyan, ImageFilter::Nearest)
                .expect("in-place update_image");
            let frame2 = renderer.render(&scene, &cam, vp).unwrap();
            for (x, y) in [(80, 80), (160, 80), (80, 160), (160, 160)] {
                assert_pixel_near(frame2.pixel(x, y), [0, 255, 255, 255], 3, "updated cyan");
            }

            // Unknown ImageId in Scene must fail cleanly
            let mut bad_scene = Scene::new(bg);
            bad_scene.push_image(WorldRect::new(-10.0, -10.0, 20.0, 20.0), 0.0, ImageId(42));
            assert!(renderer.render(&bad_scene, &cam, vp).is_err());
        }
    }

    /// SPEC-015 Example 2: Concave ear-clipping triangulation, `f64` arc-length dashing, and ring sectors.
    #[test]
    fn spec015_example_2_concave_polygon_dashing_and_ring_sector() {
        // 1. Unit triangulation on concave L-shape (area = 100*100 - 50*50 = 7500)
        let l_shape = vec![
            [-50.0, -50.0],
            [0.0, -50.0],
            [0.0, 0.0],
            [50.0, 0.0],
            [50.0, 50.0],
            [-50.0, 50.0],
        ];
        let tris = triangulate_polygon(&l_shape);
        assert_eq!(tris.len(), 4, "6-vertex simple polygon must yield 4 triangles");
        let total_area: f64 = tris
            .iter()
            .map(|&[a, b, c]| triangle_area(l_shape[a], l_shape[b], l_shape[c]))
            .sum();
        assert!(
            (total_area - 7500.0).abs() < 1e-6,
            "expected area 7500.0, got {total_area}"
        );

        // 2. Unit arc-length dashing: (0,0)->(100,0) with [20, 20] -> [0..20], [40..60], [80..100]
        let segs = dash_polyline_segments(&[[0.0, 0.0], [100.0, 0.0]], false, &[20.0, 20.0]);
        assert_eq!(segs.len(), 3);
        assert!((segs[0].0[0] - 0.0).abs() < 1e-9 && (segs[0].1[0] - 20.0).abs() < 1e-9);
        assert!((segs[1].0[0] - 40.0).abs() < 1e-9 && (segs[1].1[0] - 60.0).abs() < 1e-9);
        assert!((segs[2].0[0] - 80.0).abs() < 1e-9 && (segs[2].1[0] - 100.0).abs() < 1e-9);

        // 3. Headless render verifying concave cutout, dashed gaps, and ring sector hole
        let vp = Viewport::new(400, 300);
        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let bg = Color::from_hex(0x0B1020);
        let mut scene = Scene::new(bg);

        // Concave L-shape shifted left to x in [-170..-70], y in [-50..50]
        let l_world: Vec<[f64; 2]> = l_shape.iter().map(|p| [p[0] - 120.0, p[1]]).collect();
        scene.push_polygon(l_world, Color::from_hex(0x22C55E), 0.0, Color::TRANSPARENT, Vec::new());

        // Dashed horizontal line across y = 100, x in [-50..50] (screen x in [150..250], y = 250)
        scene.push_polyline(
            vec![[-50.0, 100.0], [50.0, 100.0]],
            6.0,
            Color::from_hex(0xF59E0B),
            vec![20.0, 20.0],
        );

        // 90-degree ring sector centered at (90, -20) (screen (290, 130)), inner=40, outer=80, angle [0..PI/2]
        scene.push_ring_sector(
            [90.0, -20.0],
            40.0,
            80.0,
            0.0,
            std::f64::consts::FRAC_PI_2,
            Color::from_hex(0x38BDF8),
            0.0,
            Color::TRANSPARENT,
        );

        let mut renderer = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();
        let frame = renderer.render(&scene, &cam, vp).unwrap();

        // Concave L-shape: solid lower-left arm vs empty upper-right concave cutout
        assert_pixel_near(frame.pixel(55, 175), [0x22, 0xC5, 0x5E, 255], 4, "L-shape solid arm");
        assert_pixel_near(frame.pixel(105, 125), [bg.r, bg.g, bg.b, 255], 4, "L-shape concave cutout");

        // Dashed polyline: dashes at screen x=160, 200, 240; gaps at screen x=180, 220
        for x in [160u32, 200, 240] {
            assert_pixel_near(frame.pixel(x, 250), [0xF5, 0x9E, 0x0B, 255], 5, "dash hit");
        }
        for x in [180u32, 220] {
            assert_pixel_near(frame.pixel(x, 250), [bg.r, bg.g, bg.b, 255], 4, "dash gap");
        }

        // Ring sector: center (290, 130) empty; midpoint at angle 45 deg, r=60 -> (290+42, 130+42) = (332, 172) filled
        assert_pixel_near(frame.pixel(290, 130), [bg.r, bg.g, bg.b, 255], 4, "ring hole empty");
        assert_pixel_near(frame.pixel(332, 172), [0x38, 0xBD, 0xF8, 255], 4, "ring sector midpoint");
    }

    /// SPEC-015 Example 3: Arbitrary-angle `LinearGradientRect` rendering & deterministic SVG 1.1 export.
    #[test]
    fn spec015_example_3_linear_gradient_rect_and_svg_parity() {
        let vp = Viewport::new(320, 200);
        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let bg = Color::from_hex(0x0B1020);

        let mut scene = Scene::new(bg);
        scene.push_linear_gradient_rect(
            WorldRect::new(-100.0, -40.0, 200.0, 80.0),
            12.0,
            Color::rgb(255, 0, 0),
            Color::rgb(0, 0, 255),
            0.0,
            0.0,
            Color::TRANSPARENT,
        );

        let mut renderer = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();
        let frame = renderer.render(&scene, &cam, vp).unwrap();
        // Rect maps to screen x in [60..260], y in [60..140]
        let left = frame.pixel(70, 100);
        let mid = frame.pixel(160, 100);
        let right = frame.pixel(250, 100);
        assert!(left[0] > 220 && left[2] < 35, "left gradient pixel={left:?}");
        assert!(
            mid[0].abs_diff(128) <= 8 && mid[2].abs_diff(128) <= 8,
            "mid gradient pixel={mid:?}"
        );
        assert!(right[0] < 35 && right[2] > 220, "right gradient pixel={right:?}");

        // Composite SVG export check including ImageRect, LinearGradientRect, VectorPath, dashed polyline, off-screen cull
        scene.push_image(WorldRect::new(-100.0, 50.0, 60.0, 30.0), 6.0, ImageId(0));
        scene.push_polygon(
            vec![[10.0, 50.0], [50.0, 50.0], [30.0, 80.0]],
            Color::from_hex(0x22C55E),
            1.5,
            Color::from_hex(0xF8FAFC),
            Vec::new(),
        );
        scene.push_polyline(
            vec![[-90.0, -60.0], [90.0, -60.0]],
            2.0,
            Color::from_hex(0xF59E0B),
            vec![8.0, 4.0],
        );
        // Off-screen polygon at x=5000 must be culled
        scene.push_polygon(
            vec![[5000.0, 0.0], [5100.0, 0.0], [5050.0, 80.0]],
            Color::from_hex(0xEF4444),
            0.0,
            Color::TRANSPARENT,
            Vec::new(),
        );

        let svg1 = export_scene_svg(&scene, &cam, vp);
        let svg2 = export_scene_svg(&scene, &cam, vp);
        assert_eq!(svg1, svg2);
        assert!(svg1.contains("<linearGradient id=\"lgrad1\""));
        assert!(svg1.contains("data-gesso-image-id=\"0\""));
        assert!(svg1.contains("<polygon points=\""));
        assert!(svg1.contains("<polyline points=\""));
        assert!(svg1.contains("stroke-dasharray=\"8.00,4.00\""));
        assert!(!svg1.contains("#ef4444"), "off-screen polygon must be culled from SVG");
    }

    /// SPEC-018 Example 1: Hardware SDF instancing (`wgpu::VertexStepMode::Instance`) merges
    /// 500 rounded rects, circles, and Gaussian drop shadows into 1 instanced draw batch.
    #[test]
    fn spec018_example_1_hardware_sdf_instancing_parity_and_batch_stats() {
        let vp = Viewport::new(640, 360);
        let cam = Camera2D::new([320.0, 180.0], 1.0);
        let mut scene = Scene::new(Color::from_hex(0x0B1020));

        // Emit 500 SDF shapes (200 drop shadows + 200 rounded rects + 100 circles) with no scissor changes
        for i in 0..200u32 {
            let col = (i % 20) as f64;
            let row = (i / 20) as f64;
            let r = WorldRect::new(20.0 + col * 30.0, 20.0 + row * 32.0, 22.0, 22.0);
            scene.push_drop_shadow(r, 5.0, [0.0, 3.0], 6.0, 0.0, Color::rgba(0, 0, 0, 110));
            scene.push_rounded_rect(
                r,
                5.0,
                Color::from_hex(0x1E293B),
                1.5,
                Color::from_hex(0x38BDF8),
            );
        }
        for i in 0..100u32 {
            let cx = 31.0 + (i % 20) as f64 * 30.0;
            let cy = 31.0 + (i / 20) as f64 * 32.0;
            scene.push_circle([cx, cy], 4.5, Color::from_hex(0x22C55E), 0.0, Color::TRANSPARENT);
        }

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let frame = renderer.render(&scene, &cam, vp).unwrap();
            let stats = renderer.last_frame_stats();
            assert_eq!(stats.sdf_instances, 500, "all 500 SDF shapes must submit as instances");
            assert_eq!(
                stats.batch_count, 1,
                "unclipped SDF instances must coalesce into a single hardware instanced draw call"
            );
            // Center of first circle (31, 31) must be bright emerald green
            let c_px = frame.pixel(31, 31);
            assert!(
                c_px[1] > 170 && c_px[0] < 80,
                "Adapter {:?}: expected emerald instanced circle at (31,31), got {c_px:?}",
                renderer.adapter_summary()
            );
            // Border of row 6 rect (20, 212) must be cyan
            let b_px = frame.pixel(20, 223);
            assert!(
                b_px[2] > 160 && b_px[1] > 120,
                "Adapter {:?}: expected cyan instanced border, got {b_px:?}",
                renderer.adapter_summary()
            );
        }
    }

    /// SPEC-019 Example 1: Bold fonts (`SansBold`/`MonoBold`), automatic `DejaVuSans` Unicode
    /// symbol fallback (`→ ✓ ⚠ ∑ ≈ ≤ ≥`), and SVG `font-weight="bold"` parity.
    #[test]
    fn spec019_example_1_bold_fonts_unicode_fallback_and_svg() {
        let mut te = TextEngine::new();
        te.begin_frame();

        let symbols = "→ ✓ ⚠ ∑ ≈ ≤ ≥";
        let [sw, sh] = te.measure_text(symbols, FontFamily::Sans, 24.0, None);
        assert!(sw > 80.0 && sh > 20.0, "Unicode symbols must measure non-zero: {sw:.1}x{sh:.1}");

        let quads = te.layout_screen_glyphs(symbols, FontFamily::Mono, [10.0, 10.0], 24.0, 1.0, None);
        assert_eq!(
            quads.len(),
            7,
            "all 7 non-space Unicode symbols must rasterize via DejaVuSans fallback"
        );
        for q in &quads {
            assert!(q.w > 2.0 && q.h > 2.0, "symbol glyph must have non-zero bitmap: {q:?}");
        }

        let vp = Viewport::new(420, 180);
        let cam = Camera2D::new([210.0, 90.0], 1.0);
        let mut scene_reg = Scene::new(Color::from_hex(0x0B1020));
        scene_reg.push_text([20.0, 40.0], "Gesso Engine", FontFamily::Sans, 32.0, Color::from_hex(0xF8FAFC), None);
        scene_reg.push_text([20.0, 100.0], symbols, FontFamily::Mono, 24.0, Color::from_hex(0x38BDF8), None);

        let mut scene_bold = Scene::new(Color::from_hex(0x0B1020));
        scene_bold.push_text([20.0, 40.0], "Gesso Engine", FontFamily::SansBold, 32.0, Color::from_hex(0xF8FAFC), None);
        scene_bold.push_text([20.0, 100.0], "0.2.0", FontFamily::MonoBold, 24.0, Color::from_hex(0x22C55E), None);

        let svg = export_scene_svg(&scene_bold, &cam, vp);
        assert!(svg.contains("font-weight=\"bold\""), "SVG must emit font-weight=bold");

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let f_reg = renderer.render(&scene_reg, &cam, vp).unwrap();
            let f_bold = renderer.render(&scene_bold, &cam, vp).unwrap();

            let count_bright = |f: &RenderedFrame, y0: u32, y1: u32| -> usize {
                let mut n = 0usize;
                for y in y0..y1 {
                    for x in 15..380 {
                        let [r, g, b, _] = f.pixel(x, y);
                        if r > 120 || g > 120 || b > 140 {
                            n += 1;
                        }
                    }
                }
                n
            };
            let reg_ink = count_bright(&f_reg, 30, 85);
            let bold_ink = count_bright(&f_bold, 30, 85);
            let sym_ink = count_bright(&f_reg, 95, 145);
            assert!(
                bold_ink > reg_ink,
                "Adapter {:?}: SansBold ink ({bold_ink}) must exceed regular Sans ink ({reg_ink})",
                renderer.adapter_summary()
            );
            assert!(
                sym_ink > 180,
                "Adapter {:?}: Unicode fallback symbols must render visible ink, got {sym_ink}",
                renderer.adapter_summary()
            );
        }
    }
}
