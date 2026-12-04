//! Gesso Layout: Semantic zoom hysteresis, `drape-core` card compiler, and hit-testing.

pub mod bridge;
pub mod card;
pub mod code;
pub mod edit;
pub mod nav;
pub mod persist;
pub mod spatial;
pub mod zoom;

pub use bridge::{DrapeLayoutEngine, LayoutMode, ShaderCompiler, TextMeasurer};
pub use card::{
    COMPACT_LOD_SCREEN_WIDTH_PX, CanvasCard, CanvasEdge, CardHit, CardHitZone, CardMetric,
    CardSlot, CardStatus, LIVE_PLASMA_SHADER_WGSL, MIN_CARD_HEIGHT, MIN_CARD_WIDTH,
    PORT_HIT_RADIUS, RESIZE_HANDLE_SIZE, STATUS_SHADER_WGSL, SolvedCardLayout, SpatialWorkspace,
    WirePreview,
};
pub use code::{
    CODE_FONT_SIZE, CODE_LINE_HEIGHT, CodeCursor, CodeHistory, CodeLanguage, CodeSelection,
    CodeSnapshot, MAX_UNDO_STEPS, StyledSpan, TokenKind, cursor_from_world_point, emit_code_pane,
    emit_code_pane_with_selection, gutter_width, max_scroll_line, mono_char_advance, tokenize_line,
    visible_line_count,
};
pub use edit::{
    CardGroup, GROUP_ACCENT_PALETTE, GROUP_DEFAULT_PADDING, GROUP_HEADER_HEIGHT,
    GROUP_MACRO_ZOOM_THRESHOLD, SNAP_THRESHOLD_PX, SnapAxis, SnapGuide, SnapKind, SnapResult,
    compute_snap_for_rect, emit_marquee, emit_multi_selection_bounds, emit_snap_guides,
    rect_from_drag_points, rect_intersects,
};
pub use drape_core::solver::{LayoutHistory, SolverConfig, verify_hard_invariants};
pub use drape_core::types::{LayoutRect, LayoutResult, NodeRole, Topology, UiNode, UiTree};
pub use nav::{
    MinimapLayout, MinimapPlacement, SearchMatch, SearchPalette, SearchPaletteLayout, emit_minimap,
    emit_search_palette,
};
pub use persist::{
    CameraLayoutEntry, CardGroupEntry, CardLayoutEntry, EdgeLayoutEntry, JsonValue,
    LAYOUT_SNAPSHOT_VERSION, MIN_PERSISTED_CARD_HEIGHT, MIN_PERSISTED_CARD_WIDTH,
    WorkspaceLayoutSnapshot, encode_json_string, format_json_f64, parse_json,
};
pub use spatial::{DEFAULT_SPATIAL_CELL_SIZE, SpatialGridIndex};
pub use zoom::{SemanticTier, SemanticZoomConfig, SemanticZoomTracker};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Instant;

    use gesso_core::{AdapterPreference, Camera2D, Color, HeadlessRenderer, Scene, Viewport, WorldRect};

    use super::*;

    fn load_test_engine() -> DrapeLayoutEngine {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let weights_path = manifest_dir.join("../../assets/drape_phase3b.drap");
        DrapeLayoutEngine::from_drap_file(&weights_path)
            .expect("assets/drape_phase3b.drap must load cleanly")
    }

    /// SPEC-001 Example 3: Semantic zoom tier hysteresis sweep with zero rapid oscillation.
    #[test]
    fn spec001_example_3_semantic_zoom_hysteresis() {
        let cfg = SemanticZoomConfig {
            meso_px: 160.0,
            micro_px: 420.0,
            hysteresis_px: 16.0,
        };
        let mut tracker = SemanticZoomTracker::new(cfg);
        let sweep = [120.0, 170.0, 176.0, 162.0, 150.0, 144.0, 168.0];
        let expected = [
            SemanticTier::Macro,
            SemanticTier::Macro,
            SemanticTier::Meso,
            SemanticTier::Meso,
            SemanticTier::Meso,
            SemanticTier::Macro,
            SemanticTier::Macro,
        ];

        for (sw, exp) in sweep.into_iter().zip(expected) {
            let got = tracker.update(sw);
            assert_eq!(got, exp, "failed at screen width {sw}");
        }

        assert_eq!(tracker.update(430.0), SemanticTier::Meso);
        assert_eq!(tracker.update(436.0), SemanticTier::Micro);
        assert_eq!(tracker.update(410.0), SemanticTier::Micro);
        assert_eq!(tracker.update(404.0), SemanticTier::Meso);
    }

    /// SPEC-001 Example 4b: drape-core 6-node Taut card layout (heuristic fallback + trained GNN).
    #[test]
    fn spec001_example_4b_drape_card_layout_zero_violations() {
        let mut ws = SpatialWorkspace::demo_taut_workspace(None);
        let card = &ws.cards[0];
        let (tree, _) = card.build_tree_for_tier(SemanticTier::Micro);

        let mut heur = DrapeLayoutEngine::heuristic_only();
        assert_eq!(heur.mode(), LayoutMode::TunedHeuristicFallback);
        for (w, h) in [(320.0, 240.0), (640.0, 400.0)] {
            let res = heur.solve_card(&tree, w, h, None);
            let violations = verify_hard_invariants(&tree, &res);
            assert!(violations.is_empty(), "heuristic ({w}x{h}): {violations:?}");
        }

        let mut gnn = load_test_engine();
        assert_eq!(gnn.mode(), LayoutMode::TrainedGnn);
        let mut history = LayoutHistory::new(tree.len());
        for (w, h) in [(320.0, 240.0), (640.0, 400.0)] {
            let res = gnn.solve_card(&tree, w, h, Some(&mut history));
            let violations = verify_hard_invariants(&tree, &res);
            assert!(violations.is_empty(), "gnn ({w}x{h}): {violations:?}");
        }

        // Steady-state 100-iteration average latency
        let iters = 100u32;
        let t0 = Instant::now();
        for _ in 0..iters {
            let _ = ws.cards[0].solve(&mut gnn, &Camera2D::new([0.0, 0.0], 1.5));
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!("gesso-layout Micro CanvasCard (TrainedGnn) avg latency: {avg_ms:.4} ms");
    }

    /// SPEC-003 Example 1: Continuous zoom sweep (0.2x -> 2.5x -> 0.2x), 0 flickers, 0 violations.
    #[test]
    fn spec003_example_1_continuous_zoom_sweep_zero_flicker_zero_violations() {
        let mut engine = load_test_engine();
        let mut ws = SpatialWorkspace::demo_taut_workspace(None);
        let card = &mut ws.cards[0];
        card.rect = WorldRect::new(0.0, 0.0, 360.0, 260.0);

        let steps = 200usize;
        let mut tiers = Vec::with_capacity(steps * 2);
        for i in 0..steps {
            let t = i as f64 / (steps - 1) as f64;
            let zoom = 0.2 + (2.5 - 0.2) * t;
            let solved = card.solve(&mut engine, &Camera2D::new([0.0, 0.0], zoom));
            assert!(verify_hard_invariants(&solved.tree, &solved.result).is_empty());
            tiers.push(solved.tier);
        }
        for i in 0..steps {
            let t = i as f64 / (steps - 1) as f64;
            let zoom = 2.5 - (2.5 - 0.2) * t;
            let solved = card.solve(&mut engine, &Camera2D::new([0.0, 0.0], zoom));
            assert!(verify_hard_invariants(&solved.tree, &solved.result).is_empty());
            tiers.push(solved.tier);
        }

        assert!(tiers.contains(&SemanticTier::Macro));
        assert!(tiers.contains(&SemanticTier::Meso));
        assert!(tiers.contains(&SemanticTier::Micro));

        let mut flickers = 0usize;
        for w in tiers.windows(3) {
            if w[0] == w[2] && w[0] != w[1] {
                flickers += 1;
            }
        }
        assert_eq!(flickers, 0, "unexpected single-step A->B->A tier flicker");
    }

    /// SPEC-003 Example 2: Live card resize sweep (220x160 -> 760x480 -> 220x160) with hysteresis.
    #[test]
    fn spec003_example_2_live_card_resize_sweep_zero_flicker() {
        let mut engine = load_test_engine();
        let mut ws = SpatialWorkspace::demo_taut_workspace(None);
        let card = &mut ws.cards[1];
        let cam = Camera2D::new([0.0, 0.0], 2.5); // stays in Micro across entire resize sweep

        let mut widths: Vec<f64> = (220..=760).step_by(8).map(|v| v as f64).collect();
        let mut back = widths.clone();
        back.reverse();
        widths.append(&mut back);

        let mut panel_topos = Vec::with_capacity(widths.len());
        let mut total_us = 0.0;
        for w in &widths {
            let h = (160.0 + (*w - 220.0) * 0.59).clamp(160.0, 480.0);
            card.resize_to(*w, h);
            let solved = card.solve(&mut engine, &cam);
            assert_eq!(solved.tier, SemanticTier::Micro);
            assert!(
                verify_hard_invariants(&solved.tree, &solved.result).is_empty(),
                "hard violation at size ({w}x{h})"
            );
            total_us += solved.solve_us;
            if let Some(panel_idx) = solved
                .slots
                .iter()
                .position(|s| *s == CardSlot::MetricsPanel)
            {
                panel_topos.push(solved.result.overflow[panel_idx].chosen_topology);
            }
        }

        let mut flickers = 0usize;
        for w in panel_topos.windows(3) {
            if w[0] == w[2] && w[0] != w[1] {
                flickers += 1;
            }
        }
        assert_eq!(flickers, 0, "unexpected A->B->A topology flicker during resize");
        let avg_ms = (total_us / widths.len() as f64) / 1000.0;
        eprintln!(
            "SPEC-003 Example 2 resize sweep ({} steps): 0 violations, 0 flickers, avg {:.4} ms/solve",
            widths.len(),
            avg_ms
        );
    }

    /// SPEC-003 Example 3: Z-order hit-testing, resize clamping, and live code editing.
    #[test]
    fn spec003_example_3_hit_testing_resize_clamp_and_live_code_edit() {
        let mut engine = DrapeLayoutEngine::heuristic_only();
        let mut ws = SpatialWorkspace::new();
        ws.cards.push(CanvasCard::new(
            "a",
            "card_a",
            "sub",
            WorldRect::new(0.0, 0.0, 360.0, 260.0),
            CardStatus::Running,
        ));
        ws.cards.push(CanvasCard::new(
            "b",
            "card_b",
            "sub",
            WorldRect::new(180.0, 80.0, 360.0, 260.0),
            CardStatus::Frozen,
        ));

        let cam = Camera2D::new([250.0, 180.0], 1.5); // Micro tier (360*1.5 = 540 px)
        let mut scene = Scene::default();
        ws.solve_and_emit(&mut engine, &cam, &mut scene);

        // Overlapping point hits front-most card (index 1)
        let hit = ws.hit_test([240.0, 100.0]).expect("must hit card_b");
        assert_eq!(hit.card_index, 1);

        // Bottom-right corner hits ResizeHandle
        let rh = ws.cards[1].last_solved().unwrap().resize_handle_rect;
        let handle_hit = ws.hit_test([rh.x + rh.w * 0.5, rh.y + rh.h * 0.5]).unwrap();
        assert_eq!(handle_hit.card_index, 1);
        assert_eq!(handle_hit.zone, CardHitZone::ResizeHandle);

        // Resize clamp enforces MIN_CARD_WIDTH x MIN_CARD_HEIGHT
        ws.cards[1].resize_to(40.0, 30.0);
        assert!(ws.cards[1].rect.w >= MIN_CARD_WIDTH);
        assert!(ws.cards[1].rect.h >= MIN_CARD_HEIGHT);

        // Re-solve at larger size and verify CodePane hit + live editing
        ws.cards[1].resize_to(360.0, 260.0);
        ws.solve_and_emit(&mut engine, &cam, &mut scene);
        let cp = ws.cards[1]
            .last_solved()
            .unwrap()
            .code_pane_rect
            .expect("Micro card must have code pane");
        let code_hit = ws.hit_test([cp.x + 12.0, cp.y + 12.0]).unwrap();
        assert_eq!(code_hit.card_index, 1);
        assert_eq!(code_hit.zone, CardHitZone::CodePane);

        let card_b = &mut ws.cards[1];
        card_b.code_lines = vec!["hi".into()];
        card_b.edit_insert_char('!');
        card_b.edit_newline();
        card_b.edit_insert_char('o');
        card_b.edit_insert_char('k');
        card_b.edit_backspace();
        assert_eq!(card_b.code_lines, vec!["hi!".to_string(), "o".to_string()]);
        // Backspace all the way down safely without panic
        for _ in 0..16 {
            card_b.edit_backspace();
        }
        assert_eq!(card_b.code_lines, vec![String::new()]);
    }

    /// SPEC-003 Example 4: Headless multi-tier render composition (Macro, Meso, Micro).
    #[test]
    fn spec003_example_4_headless_multi_tier_workspace_render() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(960, 540);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto, "Auto adapter must exist");
                continue;
            };
            let shader_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let mut ws = SpatialWorkspace::demo_taut_workspace(Some(shader_id));
            ws.selected_card = Some(1);
            ws.editing_code_card = Some(1);

            for (label, zoom, expected_tier) in [
                ("macro_035x", 0.35, SemanticTier::Macro),
                ("meso_085x", 0.85, SemanticTier::Meso),
                ("micro_150x", 1.50, SemanticTier::Micro),
            ] {
                let cam = Camera2D::new([30.0, 0.0], zoom);
                let mut scene = Scene::new(Color::from_hex(0x0B1020));
                ws.solve_and_emit(&mut engine, &cam, &mut scene);

                // Verify middle card switched to the expected semantic zoom tier
                let solved = ws.cards[1].last_solved().unwrap();
                assert_eq!(solved.tier, expected_tier, "zoom={zoom}");
                if expected_tier == SemanticTier::Macro {
                    assert!(solved.code_pane_rect.is_none());
                } else if expected_tier == SemanticTier::Micro {
                    assert!(solved.code_pane_rect.is_some());
                }

                let frame = renderer.render_at_time(&scene, &cam, vp, 1.25).unwrap();
                let png = frame.encode_png().unwrap();
                assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

                if dump && pref == AdapterPreference::Auto {
                    let _ = std::fs::create_dir_all("outputs/phase2");
                    let _ = frame.write_png(format!("outputs/phase2/{label}.png"));
                }
            }
        }
    }

    /// SPEC-007 Example 2: Real `TextEngine::measure_text` bounds & width-coupled wrap growth in `drape-core`.
    #[test]
    fn spec007_example_2_real_fontdue_text_measurement_and_wrap_growth() {
        let mut engine = load_test_engine();
        let cam = Camera2D::new([0.0, 0.0], 2.5); // stays in Micro across [220..=640] width sweep

        // 1. Extra badge width grows using real fontdue metrics for longer labels
        let mut short_card = CanvasCard::new(
            "short",
            "taut::a",
            "sub",
            WorldRect::new(0.0, 0.0, 420.0, 320.0),
            CardStatus::Running,
        );
        short_card.badges = vec!["ok".into()];
        let solved_short = short_card.solve(&mut engine, &cam);
        assert!(solved_short.text_measurement_calls >= 3);
        let w_short = solved_short.extra_badge_rect.unwrap().w;

        let mut long_card = CanvasCard::new(
            "long",
            "taut::a",
            "sub",
            WorldRect::new(0.0, 0.0, 420.0, 320.0),
            CardStatus::Running,
        );
        long_card.badges = vec!["landlock+pure".into()];
        let solved_long = long_card.solve(&mut engine, &cam);
        let w_long = solved_long.extra_badge_rect.unwrap().w;
        assert!(
            w_long > w_short + 20.0,
            "expected fontdue-measured badge growth: w_long={w_long:.1} vs w_short={w_short:.1}"
        );

        // 2. Narrowing a card with a multi-word ShaderErrorBanner triggers exact fontdue wrap growth
        let err_text = "WGSL line 3:18: expected ';' after return expression while validating custom fragment entry point";
        let mut err_card = CanvasCard::new(
            "err",
            "wgsl::live",
            "live WGSL",
            WorldRect::new(0.0, 0.0, 520.0, 380.0),
            CardStatus::Running,
        );
        err_card.live_shader_editor = true;
        err_card.shader_error = Some(err_text.to_string());

        let wide_solved = err_card.solve(&mut engine, &cam);
        assert!(verify_hard_invariants(&wide_solved.tree, &wide_solved.result).is_empty());
        let h_wide = wide_solved.shader_error_rect.unwrap().h;

        let mut h_narrow = 0.0;
        for w in (220..=640).step_by(30) {
            err_card.resize_to(w as f64, 420.0);
            let s = err_card.solve(&mut engine, &cam);
            let violations = verify_hard_invariants(&s.tree, &s.result);
            assert!(
                violations.is_empty(),
                "width={w}: drape-core violations: {violations:?}"
            );
            let er = s.shader_error_rect.expect("ShaderErrorBanner must be solved");
            let [_, measured_h] = engine.text_engine().measure_text(
                err_text,
                gesso_core::FontFamily::Mono,
                10.5,
                Some((er.w - 16.0).max(40.0)),
            );
            assert!(
                er.h + 0.5 >= measured_h,
                "width={w}: solved height {:.1} < fontdue wrapped height {:.1}",
                er.h,
                measured_h
            );
            if w == 250 {
                h_narrow = er.h;
            }
        }
        assert!(
            h_narrow > h_wide + 8.0,
            "narrow card must wrap ShaderErrorBanner taller: h_narrow={h_narrow:.1} vs h_wide={h_wide:.1}"
        );
    }

    /// SPEC-007 Example 3: Live WGSL shader editor card lifecycle (compile -> hot-edit -> error -> fix).
    #[test]
    fn spec007_example_3_live_wgsl_editor_card_lifecycle() {
        let mut engine = load_test_engine();
        let mut renderer = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();
        let vp = Viewport::new(720, 520);
        let cam = Camera2D::new([0.0, 0.0], 1.2); // Micro tier (440*1.2 = 528 px)

        let cyan_wgsl = "\
fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(0.05, 0.85, 0.90, 1.0);
}";
        let magenta_wgsl = "\
fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(0.95, 0.15, 0.85, 1.0);
}";

        let mut ws = SpatialWorkspace::new();
        let mut card = CanvasCard::new(
            "live",
            "wgsl::editor",
            "live WGSL",
            WorldRect::new(-220.0, -200.0, 440.0, 400.0),
            CardStatus::Running,
        );
        card.set_shader_source(cyan_wgsl);
        ws.cards.push(card);
        ws.selected_card = Some(0);
        ws.editing_code_card = Some(0);

        // 1. Initial compile -> dedicated ShaderId, cyan pixels in ShaderBanner
        let res1 = ws.compile_dirty_shaders(&mut renderer);
        assert_eq!(res1.len(), 1);
        let initial_id = res1[0].1.as_ref().copied().expect("cyan WGSL must compile");
        assert!(ws.cards[0].shader_error.is_none());

        let mut scene1 = Scene::new(Color::from_hex(0x0B1020));
        ws.solve_and_emit(&mut engine, &cam, &mut scene1);
        let banner_rect = ws.cards[0].last_solved().unwrap().shader_banner_rect.unwrap();
        let banner_px = cam.world_to_screen(
            [
                banner_rect.x + banner_rect.w * 0.75,
                banner_rect.y + banner_rect.h * 0.5,
            ],
            vp,
        );
        let f1 = renderer.render(&scene1, &cam, vp).unwrap();
        let p1 = f1.pixel(banner_px[0] as u32, banner_px[1] as u32);
        assert!(p1[1] > 180 && p1[2] > 190 && p1[0] < 80, "expected cyan shader, got {p1:?}");

        // 2. Edit WGSL to bright magenta -> hot-recompiles at SAME ShaderId!
        ws.cards[0].set_shader_source(magenta_wgsl);
        let res2 = ws.compile_dirty_shaders(&mut renderer);
        let hot_id = res2[0].1.as_ref().copied().expect("magenta WGSL must hot-swap");
        assert_eq!(hot_id, initial_id, "hot-reload must update ShaderId in place");
        assert!(ws.cards[0].shader_error.is_none());

        let mut scene2 = Scene::new(Color::from_hex(0x0B1020));
        ws.solve_and_emit(&mut engine, &cam, &mut scene2);
        let f2 = renderer.render(&scene2, &cam, vp).unwrap();
        let p2 = f2.pixel(banner_px[0] as u32, banner_px[1] as u32);
        assert!(p2[0] > 200 && p2[2] > 180 && p2[1] < 90, "expected magenta shader, got {p2:?}");

        // 3. Introduce invalid syntax via live typing -> inline crimson ShaderErrorBanner + magenta preserved!
        ws.cards[0].edit_insert_char('!');
        let res3 = ws.compile_dirty_shaders(&mut renderer);
        assert!(res3[0].1.is_err(), "broken WGSL must report error");
        assert!(ws.cards[0].shader_error.is_some());

        let mut scene3 = Scene::new(Color::from_hex(0x0B1020));
        ws.solve_and_emit(&mut engine, &cam, &mut scene3);
        let solved_err = ws.cards[0].last_solved().unwrap();
        assert!(verify_hard_invariants(&solved_err.tree, &solved_err.result).is_empty());
        let err_rect = solved_err
            .shader_error_rect
            .expect("ShaderErrorBanner must appear on validation failure");
        let banner_rect3 = solved_err.shader_banner_rect.unwrap();

        let f3 = renderer.render(&scene3, &cam, vp).unwrap();
        let err_px = cam.world_to_screen(
            [err_rect.x + err_rect.w * 0.85, err_rect.y + err_rect.h * 0.5],
            vp,
        );
        let p_err = f3.pixel(err_px[0] as u32, err_px[1] as u32);
        assert!(
            p_err[0] > 90 && p_err[0] > p_err[1].saturating_add(40),
            "expected crimson error banner, got {p_err:?}"
        );
        let b3_px = cam.world_to_screen(
            [
                banner_rect3.x + banner_rect3.w * 0.75,
                banner_rect3.y + banner_rect3.h * 0.5,
            ],
            vp,
        );
        let p_keep = f3.pixel(b3_px[0] as u32, b3_px[1] as u32);
        assert!(
            p_keep[0] > 200 && p_keep[2] > 180,
            "last-known-good magenta shader must stay alive during error, got {p_keep:?}"
        );

        // 4. Fix syntax via backspace -> error clears & ShaderErrorBanner disappears cleanly!
        ws.cards[0].edit_backspace();
        let res4 = ws.compile_dirty_shaders(&mut renderer);
        assert!(res4[0].1.is_ok());
        assert!(ws.cards[0].shader_error.is_none());
        let mut scene4 = Scene::new(Color::from_hex(0x0B1020));
        ws.solve_and_emit(&mut engine, &cam, &mut scene4);
        assert!(ws.cards[0].last_solved().unwrap().shader_error_rect.is_none());
    }

    /// SPEC-007 Example 4: Headless golden render of `demo_taut_workspace` live WGSL card (valid & error).
    #[test]
    fn spec007_example_4_headless_golden_live_wgsl_card_and_error_banner() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(1280, 720);
        let cam = Camera2D::new([30.0, 0.0], 1.25);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let mut ws = SpatialWorkspace::demo_taut_workspace(Some(status_id));
            ws.selected_card = Some(1);
            ws.editing_code_card = Some(1);

            let compiled = ws.compile_dirty_shaders(&mut renderer);
            assert_eq!(compiled.len(), 1);
            assert!(compiled[0].1.is_ok());
            assert_ne!(
                ws.cards[1].shader_id,
                Some(status_id),
                "live WGSL card must allocate its own dedicated ShaderId without overwriting status_shader"
            );

            let mut scene_ok = Scene::new(Color::from_hex(0x0B1020));
            ws.solve_and_emit(&mut engine, &cam, &mut scene_ok);
            for c in &ws.cards {
                let s = c.last_solved().unwrap();
                assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
            }
            let f_ok = renderer.render_at_time(&scene_ok, &cam, vp, 1.4).unwrap();
            assert!(f_ok
                .encode_png()
                .unwrap()
                .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // Introduce live WGSL typo and verify inline error banner renders cleanly
            ws.cards[1].edit_insert_char('?');
            let _ = ws.compile_dirty_shaders(&mut renderer);
            assert!(ws.cards[1].shader_error.is_some());

            let mut scene_err = Scene::new(Color::from_hex(0x0B1020));
            ws.solve_and_emit(&mut engine, &cam, &mut scene_err);
            for c in &ws.cards {
                let s = c.last_solved().unwrap();
                assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
            }
            let f_err = renderer.render_at_time(&scene_err, &cam, vp, 1.4).unwrap();
            assert!(f_err
                .encode_png()
                .unwrap()
                .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk009");
                let _ = f_ok.write_png("outputs/wrk009/live_wgsl_ok.png");
                let _ = f_err.write_png("outputs/wrk009/live_wgsl_error.png");
            }
        }
    }

    /// SPEC-008 Example 2: `drape-core` card slot reflow with multi-series sparklines across tiers.
    #[test]
    fn spec008_example_2_drape_card_sparkline_slot_zero_violations() {
        let mut engine = load_test_engine();
        let mut card = CanvasCard::new(
            "tele",
            "taut::worker",
            "lvl 1 · live telemetry",
            WorldRect::new(0.0, 0.0, 380.0, 360.0),
            CardStatus::Running,
        );
        card.metrics = vec![
            CardMetric::new("CPU", "2.1 ms", Color::from_hex(0x38BDF8)),
            CardMetric::new("MEM", "14.2 MB", Color::from_hex(0x22C55E)),
            CardMetric::new("LEASES", "2 in", Color::from_hex(0xF59E0B)),
        ];
        card.sparklines = vec![
            gesso_core::SparklineSeries::new(
                "CPU",
                vec![0.4, 0.9, 1.5, 2.3, 1.9, 2.1],
                Color::from_hex(0x38BDF8),
            ),
            gesso_core::SparklineSeries::new(
                "MEM",
                vec![11.0, 12.1, 13.4, 13.9, 14.0, 14.2],
                Color::from_hex(0x22C55E),
            ),
        ];
        card.code_lines = vec!["[00:01] running".into(), "[00:02] react(0,0) ok".into()];

        // Macro omits sparkline slot
        let s_macro = card.solve(&mut engine, &Camera2D::new([0.0, 0.0], 0.35));
        assert_eq!(s_macro.tier, SemanticTier::Macro);
        assert!(s_macro.sparkline_rect.is_none());
        assert!(verify_hard_invariants(&s_macro.tree, &s_macro.result).is_empty());

        // Meso & Micro both allocate non-overlapping sparkline_rect inside card.rect
        for (zoom, expected) in [(0.85, SemanticTier::Meso), (1.50, SemanticTier::Micro)] {
            let s = card.solve(&mut engine, &Camera2D::new([0.0, 0.0], zoom));
            assert_eq!(s.tier, expected);
            assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
            let sr = s.sparkline_rect.expect("Meso/Micro must allocate sparkline_rect");
            assert!(sr.x >= card.rect.x && sr.y >= card.rect.y);
            assert!(sr.x + sr.w <= card.rect.x + card.rect.w + 0.5);
            assert!(sr.y + sr.h <= card.rect.y + card.rect.h + 0.5);
            assert!(sr.h >= 48.0);
        }

        // Resize sweep across [240..=640] in Micro -> 0 drape-core violations
        let cam_micro = Camera2D::new([0.0, 0.0], 2.5);
        for w in (240..=640).step_by(20) {
            card.resize_to(w as f64, 380.0);
            let s = card.solve(&mut engine, &cam_micro);
            let v = verify_hard_invariants(&s.tree, &s.result);
            assert!(v.is_empty(), "width={w}: violations={v:?}");
            assert!(s.sparkline_rect.is_some());
        }
    }

    /// SPEC-010 Example 2: Zero-dep JSON workspace layout persistence round-trip & safety.
    #[test]
    fn spec010_example_2_json_workspace_persistence_round_trip_and_safety() {
        let mut ws = SpatialWorkspace::new();
        ws.cards.push(CanvasCard::new(
            "svc::auth",
            "Auth Service",
            "oauth2",
            WorldRect::new(-125.5, 42.25, 460.0, 390.0),
            CardStatus::Running,
        ));
        ws.cards.push(CanvasCard::new(
            "svc::\"quoted\"\\edge",
            "Edge Router",
            "ingress",
            WorldRect::new(400.0, -100.0, 320.0, 240.0),
            CardStatus::Frozen,
        ));
        ws.cards.push(CanvasCard::new(
            "svc::gone",
            "Legacy Worker",
            "retiring",
            WorldRect::new(-500.0, 200.0, 300.0, 220.0),
            CardStatus::Stopped,
        ));

        let cam = Camera2D::new([12.5, -88.0], 1.15);
        let json = ws.export_layout_json(&cam);
        assert!(json.contains("\"version\": 1"));
        assert!(json.contains("svc::auth"));

        // Reload into a fresh workspace with an extra new card and missing old card
        let mut ws2 = SpatialWorkspace::new();
        ws2.cards.push(CanvasCard::new(
            "svc::auth",
            "Auth Service",
            "oauth2",
            WorldRect::new(0.0, 0.0, 300.0, 200.0),
            CardStatus::Running,
        ));
        ws2.cards.push(CanvasCard::new(
            "svc::\"quoted\"\\edge",
            "Edge Router",
            "ingress",
            WorldRect::new(0.0, 0.0, 300.0, 200.0),
            CardStatus::Frozen,
        ));
        ws2.cards.push(CanvasCard::new(
            "svc::new",
            "New Billing",
            "fresh",
            WorldRect::new(900.0, 350.0, 340.0, 260.0),
            CardStatus::Running,
        ));

        let restored_cam = ws2
            .import_layout_json(&json)
            .expect("valid layout JSON must import cleanly");
        assert!((restored_cam.center[0] - 12.5).abs() < 1e-9);
        assert!((restored_cam.center[1] + 88.0).abs() < 1e-9);
        assert!((restored_cam.zoom - 1.15).abs() < 1e-9);

        let auth = &ws2.cards[0].rect;
        assert_eq!(*auth, WorldRect::new(-125.5, 42.25, 460.0, 390.0));
        let edge = &ws2.cards[1].rect;
        assert_eq!(*edge, WorldRect::new(400.0, -100.0, 320.0, 240.0));
        let added = &ws2.cards[2].rect;
        assert_eq!(
            *added,
            WorldRect::new(900.0, 350.0, 340.0, 260.0),
            "new card must keep its default geometry"
        );

        // Atomic file round-trip
        let tmp_file = std::env::temp_dir().join(format!(
            "gesso-spec010-layout-{}.json",
            std::process::id()
        ));
        ws.save_layout_file(&tmp_file, &cam).expect("save_layout_file");
        let mut ws3 = SpatialWorkspace::new();
        ws3.cards.push(CanvasCard::new(
            "svc::auth",
            "Auth",
            "sub",
            WorldRect::new(0.0, 0.0, 200.0, 200.0),
            CardStatus::Running,
        ));
        let file_cam = ws3.load_layout_file(&tmp_file).expect("load_layout_file");
        let _ = std::fs::remove_file(&tmp_file);
        assert_eq!(ws3.cards[0].rect, WorldRect::new(-125.5, 42.25, 460.0, 390.0));
        assert!((file_cam.zoom - 1.15).abs() < 1e-9);

        // Safety checks: malformed JSON, NaN, unsupported version, tiny dimensions clamp
        assert!(WorkspaceLayoutSnapshot::from_json("{not valid").is_err());
        assert!(
            WorkspaceLayoutSnapshot::from_json(
                r#"{"version":1,"camera":{"cx":NaN,"cy":0,"zoom":1},"cards":[]}"#
            )
            .is_err()
        );
        assert!(
            WorkspaceLayoutSnapshot::from_json(
                r#"{"version":99,"camera":{"cx":0,"cy":0,"zoom":1},"cards":[]}"#
            )
            .is_err()
        );
        let tiny_json = r#"{"version":1,"camera":{"cx":0,"cy":0,"zoom":1},"cards":[{"id":"svc::auth","x":10,"y":20,"w":10,"h":12}]}"#;
        ws3.import_layout_json(tiny_json)
            .expect("tiny dimensions must clamp safely");
        assert!(ws3.cards[0].rect.w >= MIN_PERSISTED_CARD_WIDTH);
        assert!(ws3.cards[0].rect.h >= MIN_PERSISTED_CARD_HEIGHT);
    }

    /// SPEC-010 Example 3: Minimap inverse projection parity & SearchPalette scoring.
    #[test]
    fn spec010_example_3_minimap_projection_parity_and_search_scoring() {
        let mut ws = SpatialWorkspace::new();
        let mut c0 = CanvasCard::new(
            "svc::gateway",
            "API Gateway",
            "routes traffic and auth headers",
            WorldRect::new(-670.0, -420.0, 320.0, 240.0),
            CardStatus::Running,
        );
        c0.badges = vec!["http".into()];
        let mut c1 = CanvasCard::new(
            "svc::auth",
            "Auth Service",
            "jwt issuer",
            WorldRect::new(350.0, -420.0, 320.0, 240.0),
            CardStatus::Running,
        );
        c1.badges = vec!["oidc".into()];
        let mut c2 = CanvasCard::new(
            "svc::worker",
            "Job Worker",
            "queue consumer",
            WorldRect::new(-670.0, 180.0, 320.0, 240.0),
            CardStatus::Frozen,
        );
        c2.badges = vec!["auth-token".into()];
        let c3 = CanvasCard::new(
            "svc::store",
            "Storage Engine",
            "nvme wal",
            WorldRect::new(350.0, 180.0, 320.0, 240.0),
            CardStatus::Fault,
        );
        ws.cards = vec![c0, c1, c2, c3];
        ws.edges = vec![
            CanvasEdge {
                from: 0,
                to: 1,
                color: Color::from_hex(0x38BDF8),
                thickness: 2.5,
            },
            CanvasEdge {
                from: 1,
                to: 3,
                color: Color::from_hex(0x22C55E),
                thickness: 2.5,
            },
        ];

        let vp = Viewport::new(1280, 720);
        let cam = Camera2D::new([0.0, 0.0], 0.65);
        let minimap = MinimapLayout::compute(&ws, &cam, vp, 1.0, MinimapPlacement::default());

        for card in &ws.cards {
            let [cx, cy] = card.rect.center();
            let [sx, sy] = minimap.world_to_screen(cx, cy);
            assert!(
                sx > minimap.inner_rect[0]
                    && sx < minimap.inner_rect[0] + minimap.inner_rect[2]
                    && sy > minimap.inner_rect[1]
                    && sy < minimap.inner_rect[1] + minimap.inner_rect[3],
                "card '{}' center projected outside minimap inner_rect: ({sx}, {sy}) vs {:?}",
                card.id,
                minimap.inner_rect
            );
            let rt = minimap
                .screen_to_world(sx, sy)
                .expect("point inside minimap must unproject");
            assert!(
                (rt[0] - cx).abs() < 1e-6 && (rt[1] - cy).abs() < 1e-6,
                "round-trip drift for '{}': got {:?}, expected ({cx}, {cy})",
                card.id,
                rt
            );
        }

        // Clicking outside outer_rect returns None
        assert!(minimap.screen_to_world(4.0, 4.0).is_none());
        assert!(
            minimap
                .screen_to_world(minimap.outer_rect[0] - 5.0, minimap.outer_rect[1] + 10.0)
                .is_none()
        );

        // SearchPalette scoring: "svc::auth" (#1) ranks above subtitle/badge mentions
        let matches = SearchPalette::filter(&ws.cards, "auth");
        assert_eq!(matches.len(), 3);
        assert_eq!(matches[0].card_index, 1, "svc::auth must rank #1");
        assert!(matches[0].score > matches[1].score);

        // Empty query returns all cards in deterministic order
        let all = SearchPalette::filter(&ws.cards, "");
        assert_eq!(
            all.iter().map(|m| m.card_index).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );

        // Non-matching query returns empty safely
        let none = SearchPalette::filter(&ws.cards, "zzzz-no-match");
        assert!(none.is_empty());
        let mut pal = SearchPalette::new();
        pal.open();
        pal.query = "zzzz-no-match".into();
        pal.move_selection(1, none.len());
        assert_eq!(pal.selected_card_index(&ws.cards), None);
    }

    /// SPEC-010 Example 4: Headless golden render of Minimap & Search Palette on Auto & Lavapipe.
    #[test]
    fn spec010_example_4_headless_golden_minimap_and_search_palette() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(1280, 720);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();
        let bg = Color::from_hex(0x0B1020);
        let bg_px = [0x0B, 0x10, 0x20, 0xFF];

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let mut ws = SpatialWorkspace::demo_taut_workspace(Some(status_id));
            // Add a 4th card ("svc::auth") so the search query "auth" matches nicely
            let mut auth_card = CanvasCard::new(
                "svc::auth",
                "svc::auth",
                "oidc token issuer · zero-trust",
                WorldRect::new(-610.0, 230.0, 380.0, 280.0),
                CardStatus::Running,
            );
            auth_card.badges = vec!["auth".into(), "tls".into()];
            auth_card.metrics = vec![
                CardMetric::new("RPS", "1.8k/s", Color::from_hex(0x38BDF8)),
                CardMetric::new("P99", "2.4 ms", Color::from_hex(0x22C55E)),
            ];
            auth_card.shader_id = Some(status_id);
            ws.cards.push(auth_card);
            ws.edges.push(CanvasEdge {
                from: 3,
                to: 0,
                color: Color::from_hex(0x22C55E),
                thickness: 2.5,
            });
            ws.cards[0].subtitle = "reactor lvl 0 · auth verified".into();
            ws.selected_card = Some(3);
            let _ = ws.compile_dirty_shaders(&mut renderer);

            let cam = Camera2D::fit_bounds(ws.bounds().unwrap(), vp, 72.0, 1.2);
            let mut scene = Scene::new(bg);
            ws.solve_and_emit(&mut engine, &cam, &mut scene);

            let minimap = emit_minimap(
                &mut scene,
                &ws,
                &cam,
                vp,
                1.0,
                MinimapPlacement::default(),
            );
            let mut palette = SearchPalette::new();
            palette.open();
            palette.query = "auth".to_string();
            let pal_layout =
                emit_search_palette(&mut scene, &palette, &ws.cards, &cam, vp, 1.0);
            assert_eq!(pal_layout.rows.len(), 2);

            let frame = renderer.render_at_time(&scene, &cam, vp, 1.1).unwrap();
            let png = frame.encode_png().unwrap();
            assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // Verify non-background pixels appear inside minimap plot area AND search modal
            let count_region = |r: [f64; 4]| -> usize {
                let x0 = (r[0].max(0.0) as u32).min(vp.width);
                let y0 = (r[1].max(0.0) as u32).min(vp.height);
                let x1 = ((r[0] + r[2]).max(0.0) as u32).min(vp.width);
                let y1 = ((r[1] + r[3]).max(0.0) as u32).min(vp.height);
                let mut n = 0usize;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let px = frame.pixel(x, y);
                        let diff = px[0]
                            .abs_diff(bg_px[0])
                            .max(px[1].abs_diff(bg_px[1]))
                            .max(px[2].abs_diff(bg_px[2]));
                        if diff > 10 {
                            n += 1;
                        }
                    }
                }
                n
            };

            let mini_px = count_region(minimap.inner_rect);
            let modal_px = count_region(pal_layout.modal_rect);
            assert!(
                mini_px > 500,
                "Adapter {:?}: expected rich minimap pixels, got {mini_px}",
                renderer.adapter_summary()
            );
            assert!(
                modal_px > 5000,
                "Adapter {:?}: expected rich search palette pixels, got {modal_px}",
                renderer.adapter_summary()
            );

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk012");
                let _ = frame.write_png("outputs/wrk012/nav_minimap_and_search.png");
            }
        }
    }

    /// SPEC-011 Example 4: 100-card spatial workspace stress benchmark (< 16.6 ms) & golden render.
    #[test]
    fn spec011_example_4_hundred_card_stress_benchmark_and_culling() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(1280, 720);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        let build_hundred_card_ws = |shader_id: gesso_core::ShaderId| -> SpatialWorkspace {
            let mut ws = SpatialWorkspace::new();
            let statuses = [
                CardStatus::Running,
                CardStatus::Running,
                CardStatus::Frozen,
                CardStatus::Stopped,
                CardStatus::Fault,
            ];
            for row in 0..10usize {
                for col in 0..10usize {
                    let idx = row * 10 + col;
                    let x = (col as f64 - 4.5) * 450.0;
                    let y = (row as f64 - 4.5) * 390.0;
                    let status = statuses[(idx * 7 + row) % statuses.len()];
                    let mut card = CanvasCard::new(
                        format!("svc::{row:02}_{col:02}"),
                        format!("node-{idx:02}"),
                        format!("zone-{col} · shard-{row}"),
                        WorldRect::new(x, y, 360.0, 320.0),
                        status,
                    );
                    card.badges = vec![format!("r{row}"), format!("c{col}")];
                    card.metrics = vec![
                        CardMetric::new(
                            "CPU",
                            format!("{:.1} ms", 0.5 + (idx % 12) as f64 * 0.4),
                            Color::from_hex(0x38BDF8),
                        ),
                        CardMetric::new(
                            "MEM",
                            format!("{} MB", 8 + (idx % 24)),
                            Color::from_hex(0x22C55E),
                        ),
                    ];
                    card.sparklines = vec![gesso_core::SparklineSeries::new(
                        "CPU",
                        vec![1.0, 1.4, 1.2, 2.0, 1.8, 2.3, 1.9],
                        Color::from_hex(0x38BDF8),
                    )];
                    card.shader_id = Some(shader_id);
                    ws.cards.push(card);
                }
            }
            // Add 140 directed edges (horizontal + diagonal links)
            for row in 0..10usize {
                for col in 0..9usize {
                    let from = row * 10 + col;
                    let to = from + 1;
                    ws.edges.push(CanvasEdge {
                        from,
                        to,
                        color: if (row + col) % 3 == 0 {
                            Color::from_hex(0xF59E0B)
                        } else {
                            Color::from_hex(0x38BDF8)
                        },
                        thickness: 2.5,
                    });
                    if row < 5 && col % 2 == 0 {
                        ws.edges.push(CanvasEdge {
                            from,
                            to: (row + 1) * 10 + col + 1,
                            color: Color::from_hex(0x22C55E),
                            thickness: 2.0,
                        });
                    }
                }
            }
            ws.selected_card = Some(44);
            ws
        };

        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();
        let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
        let mut ws = build_hundred_card_ws(status_id);

        // 1. Macro overview: all 100 cards framed inside 1280x720
        let overview_cam = Camera2D::fit_bounds(ws.bounds().unwrap(), vp, 48.0, 1.0);
        let mut overview_scene = Scene::new(Color::from_hex(0x0B1020));
        let drape_us_macro = ws.solve_and_emit(&mut engine, &overview_cam, &mut overview_scene);
        assert_eq!(ws.cards.len(), 100);
        assert!(ws.edges.len() >= 115);

        // Warm up 2 frames, then time 10 steady-state frames
        for _ in 0..2 {
            let _ = renderer.render_at_time(&overview_scene, &overview_cam, vp, 0.5).unwrap();
        }
        let t0 = Instant::now();
        let mut last_overview = None;
        for i in 0..10 {
            last_overview = Some(
                renderer
                    .render_at_time(&overview_scene, &overview_cam, vp, 0.5 + i as f32 * 0.016)
                    .unwrap(),
            );
        }
        let overview_avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / 10.0;
        let overview_stats = renderer.last_frame_stats();

        // 2. Micro zoomed view centered on card 44 -> frustum culling skips >75% of commands
        let focus_cam = Camera2D::new(ws.cards[44].rect.center(), 1.25);
        let mut micro_scene = Scene::new(Color::from_hex(0x0B1020));
        let _ = ws.solve_and_emit(&mut engine, &focus_cam, &mut micro_scene);
        for _ in 0..2 {
            let _ = renderer.render_at_time(&micro_scene, &focus_cam, vp, 0.5).unwrap();
        }
        let t1 = Instant::now();
        let mut last_micro = None;
        for i in 0..10 {
            last_micro = Some(
                renderer
                    .render_at_time(&micro_scene, &focus_cam, vp, 0.5 + i as f32 * 0.016)
                    .unwrap(),
            );
        }
        let micro_avg_ms = t1.elapsed().as_secs_f64() * 1000.0 / 10.0;
        let micro_stats = renderer.last_frame_stats();

        let cull_ratio = micro_stats.culled_commands as f64 / micro_stats.total_commands.max(1) as f64;
        eprintln!(
            "SPEC-011 100-card benchmark ({}): Macro overview avg={overview_avg_ms:.2} ms (drape {:.2} ms, batches={}), Micro zoomed avg={micro_avg_ms:.2} ms (culled {}/{} = {:.1}%)",
            renderer.adapter_summary().name,
            drape_us_macro / 1000.0,
            overview_stats.batch_count,
            micro_stats.culled_commands,
            micro_stats.total_commands,
            cull_ratio * 100.0,
        );

        assert!(
            cull_ratio > 0.75,
            "Micro zoomed 100-card view should cull >75% of commands, got {:.1}% ({micro_stats:?})",
            cull_ratio * 100.0
        );
        if renderer.adapter_summary().device_type != "Cpu" {
            assert!(
                overview_avg_ms < 16.6 && micro_avg_ms < 16.6,
                "100-card hardware render exceeded 16.6 ms budget: overview={overview_avg_ms:.2} ms, micro={micro_avg_ms:.2} ms"
            );
        }

        if dump {
            let _ = std::fs::create_dir_all("outputs/wrk013");
            if let Some(f) = last_overview {
                let _ = f.write_png("outputs/wrk013/hundred_cards_overview.png");
            }
            if let Some(f) = last_micro {
                let _ = f.write_png("outputs/wrk013/hundred_cards_micro.png");
            }
        }

        // Also confirm Mesa llvmpipe renders the 100-card scene deterministically without errors
        if let Ok(mut sw) = HeadlessRenderer::new(AdapterPreference::SoftwareFallback) {
            let sw_shader = sw.register_shader(STATUS_SHADER_WGSL).unwrap();
            let mut sw_ws = build_hundred_card_ws(sw_shader);
            let mut sw_scene = Scene::new(Color::from_hex(0x0B1020));
            sw_ws.solve_and_emit(&mut engine, &overview_cam, &mut sw_scene);
            let f_sw = sw.render_at_time(&sw_scene, &overview_cam, vp, 0.5).unwrap();
            assert!(f_sw
                .encode_png()
                .unwrap()
                .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        }
    }

    /// SPEC-012 Example 1: Lossless WGSL, JSON, and Log syntax tokenization.
    #[test]
    fn spec012_example_1_lossless_wgsl_json_log_tokenization() {
        let wgsl_line =
            "fn gesso_fragment(uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(0.5); } // hi";
        let w_spans = tokenize_line(wgsl_line, CodeLanguage::Wgsl);
        let w_joined: String = w_spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(w_joined, wgsl_line, "WGSL tokenization must be lossless");
        let find_kind = |spans: &[StyledSpan], tok: &str| {
            spans
                .iter()
                .find(|s| s.text == tok)
                .map(|s| s.kind)
                .unwrap_or_else(|| panic!("missing token '{tok}' in {spans:?}"))
        };
        assert_eq!(find_kind(&w_spans, "fn"), TokenKind::Keyword);
        assert_eq!(find_kind(&w_spans, "return"), TokenKind::Keyword);
        assert_eq!(find_kind(&w_spans, "vec2"), TokenKind::Type);
        assert_eq!(find_kind(&w_spans, "f32"), TokenKind::Type);
        assert_eq!(find_kind(&w_spans, "vec4"), TokenKind::Type);
        assert_eq!(find_kind(&w_spans, "gesso_fragment"), TokenKind::Function);
        assert_eq!(find_kind(&w_spans, "0.5"), TokenKind::Number);
        assert_eq!(find_kind(&w_spans, "// hi"), TokenKind::Comment);

        let json_line = "  \"version\": 1, \"ok\": true, \"name\": \"taut\"";
        let j_spans = tokenize_line(json_line, CodeLanguage::Json);
        let j_joined: String = j_spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(j_joined, json_line, "JSON tokenization must be lossless");
        assert_eq!(find_kind(&j_spans, "\"version\""), TokenKind::JsonKey);
        assert_eq!(find_kind(&j_spans, "\"ok\""), TokenKind::JsonKey);
        assert_eq!(find_kind(&j_spans, "\"name\""), TokenKind::JsonKey);
        assert_eq!(find_kind(&j_spans, "1"), TokenKind::Number);
        assert_eq!(find_kind(&j_spans, "true"), TokenKind::Keyword);
        assert_eq!(find_kind(&j_spans, "\"taut\""), TokenKind::StringLit);

        let log_line = "[00:02] ERROR pull_denied -> WARN retry OK";
        let l_spans = tokenize_line(log_line, CodeLanguage::Log);
        let l_joined: String = l_spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(l_joined, log_line, "Log tokenization must be lossless");
        assert_eq!(find_kind(&l_spans, "[00:02]"), TokenKind::LogTimestamp);
        assert_eq!(find_kind(&l_spans, "ERROR"), TokenKind::LogError);
        assert_eq!(find_kind(&l_spans, "WARN"), TokenKind::LogWarn);
        assert_eq!(find_kind(&l_spans, "OK"), TokenKind::LogOk);
    }

    /// SPEC-012 Example 2: Mid-buffer cursor navigation, UTF-8 editing, and click placement.
    #[test]
    fn spec012_example_2_cursor_navigation_utf8_editing_and_click_placement() {
        let mut engine = DrapeLayoutEngine::heuristic_only();
        let mut card = CanvasCard::new(
            "code",
            "wgsl::editor",
            "live code",
            WorldRect::new(0.0, 0.0, 440.0, 400.0),
            CardStatus::Running,
        );
        card.code_lines = vec![
            "let a = 1;".into(),
            "let b = 2;".into(),
            "return a + b;".into(),
        ];
        let _ = card.solve(&mut engine, &Camera2D::new([220.0, 200.0], 1.5));

        card.set_cursor(0, 4);
        card.edit_insert_str("mut ");
        assert_eq!(card.code_lines[0], "let mut a = 1;");
        assert_eq!(card.cursor(), CodeCursor { line: 0, col: 8 });

        card.move_cursor_end();
        assert_eq!(card.cursor(), CodeCursor { line: 0, col: 14 });
        card.move_cursor_right();
        assert_eq!(card.cursor(), CodeCursor { line: 1, col: 0 });
        card.move_cursor_left();
        assert_eq!(card.cursor(), CodeCursor { line: 0, col: 14 });

        card.move_cursor_down();
        assert_eq!(card.cursor(), CodeCursor { line: 1, col: 10 });
        card.move_cursor_home();
        assert_eq!(card.cursor(), CodeCursor { line: 1, col: 0 });
        card.edit_delete();
        assert_eq!(card.code_lines[1], "et b = 2;");

        // Multi-byte UTF-8 editing safety
        card.set_cursor(2, 0);
        card.edit_insert_str("αβ");
        card.move_cursor_left();
        card.edit_insert_char('!');
        assert!(card.code_lines[2].starts_with("α!β"));

        // Click placement inside solved code_pane_rect
        let pane = card
            .last_solved()
            .unwrap()
            .code_pane_rect
            .expect("Micro card must have code pane");
        let gw = gutter_width(card.code_lines.len());
        let adv = mono_char_advance();
        let click_x = pane.x + gw + 6.0 + 3.0 * adv;
        let click_y = pane.y + 7.0 + 1.5 * CODE_LINE_HEIGHT;
        let placed = card
            .place_cursor_at_world_point([click_x, click_y])
            .expect("click inside code pane must place cursor");
        assert_eq!(placed, CodeCursor { line: 1, col: 3 });

        // Copy / cut line helpers
        assert_eq!(card.code_copy_line(), "et b = 2;");
        let cut = card.edit_cut_line();
        assert_eq!(cut, "et b = 2;");
        assert_eq!(card.code_lines.len(), 2);
    }

    /// SPEC-012 Example 3: Clamped vertical scrolling & automatic caret follow.
    #[test]
    fn spec012_example_3_clamped_vertical_scroll_and_caret_follow() {
        let mut engine = DrapeLayoutEngine::heuristic_only();
        let mut card = CanvasCard::new(
            "logs",
            "taut::logs",
            "25 lines",
            WorldRect::new(0.0, 0.0, 440.0, 380.0),
            CardStatus::Running,
        );
        card.code_lines = (0..25)
            .map(|i| format!("[00:{i:02}] INFO event #{i} OK"))
            .collect();
        let _ = card.solve(&mut engine, &Camera2D::new([220.0, 190.0], 1.5));

        let pane = card.last_solved().unwrap().code_pane_rect.unwrap();
        let vis = visible_line_count(pane);
        assert!(vis < 25, "expected overflow: vis={vis}");
        assert!(card.code_has_vertical_overflow());

        card.scroll_code_by(1000);
        assert_eq!(card.code_scroll_line, 25 - vis);

        card.scroll_code_by(-1000);
        assert_eq!(card.code_scroll_line, 0);

        // Moving caret down past visible range automatically scrolls to keep caret visible
        card.set_cursor(0, 0);
        for _ in 0..(vis + 4) {
            card.move_cursor_down();
        }
        let cur_line = card.cursor().line;
        assert!(
            cur_line >= card.code_scroll_line && cur_line < card.code_scroll_line + vis,
            "caret line {cur_line} escaped visible scroll window {}..{}",
            card.code_scroll_line,
            card.code_scroll_line + vis
        );
        assert!(card.code_scroll_line >= 4);
    }

    /// SPEC-012 Example 4: Headless golden render of syntax-highlighted WGSL, Log & JSON Micro cards.
    #[test]
    fn spec012_example_4_headless_golden_syntax_highlighted_micro_cards() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(1440, 560);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();

            let mut ws = SpatialWorkspace::new();

            // 1. Live WGSL editor card with active mid-buffer caret
            let mut c_wgsl = CanvasCard::new(
                "wgsl",
                "wgsl::plasma",
                "live WGSL · syntax + caret",
                WorldRect::new(-690.0, -210.0, 440.0, 420.0),
                CardStatus::Running,
            );
            c_wgsl.set_shader_source(
                "// Live procedural plasma\n\
                 fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {\n\
                     let wave = 0.5 + 0.5 * sin(uv.x * 8.0 + u.time * 2.0);\n\
                     let col = mix(vec3<f32>(0.08, 0.28, 0.72), vec3<f32>(0.96, 0.34, 0.58), wave);\n\
                     return vec4<f32>(col, 1.0);\n\
                 }",
            );
            c_wgsl.badges = vec!["live".into()];
            c_wgsl.metrics = vec![
                CardMetric::new("STAGE", "frag", Color::from_hex(0x38BDF8)),
                CardMetric::new("SYNTAX", "WGSL", Color::from_hex(0xC084FC)),
            ];
            c_wgsl.set_cursor(2, 19);

            // 2. Scrollable 24-line Taut log card scrolled down to line 6 with scrollbar thumb
            let mut c_log = CanvasCard::new(
                "logs",
                "taut::worker",
                "scrollable structured log stream",
                WorldRect::new(-220.0, -210.0, 440.0, 420.0),
                CardStatus::Running,
            );
            c_log.shader_id = Some(status_id);
            c_log.badges = vec!["24 lines".into()];
            c_log.metrics = vec![
                CardMetric::new("SCROLL", "L7..", Color::from_hex(0x38BDF8)),
                CardMetric::new("LEVEL", "mixed", Color::from_hex(0xFBBF24)),
            ];
            c_log.code_language = CodeLanguage::Log;
            c_log.code_lines = (0..24)
                .map(|i| match i % 4 {
                    0 => format!("[00:{i:02}] OK pull_granted source -> worker #{i}"),
                    1 => format!("[00:{i:02}] WARN latency=18.4ms retry queue={i}"),
                    2 => format!("[00:{i:02}] ERROR lease_denied path=\"/etc/shadow\""),
                    _ => format!("[00:{i:02}] RUNNING checkpoint saved #{i} VERIFIED"),
                })
                .collect();
            c_log.code_scroll_line = 6;

            // 3. JSON layout snapshot card
            let mut c_json = CanvasCard::new(
                "json",
                "layout.json",
                "workspace snapshot · JSON",
                WorldRect::new(250.0, -210.0, 440.0, 420.0),
                CardStatus::Frozen,
            );
            c_json.shader_id = Some(status_id);
            c_json.badges = vec!["v1".into()];
            c_json.metrics = vec![
                CardMetric::new("FORMAT", "JSON", Color::from_hex(0x4ADE80)),
                CardMetric::new("CARDS", "3", Color::from_hex(0xF59E0B)),
            ];
            c_json.code_language = CodeLanguage::Json;
            c_json.code_lines = vec![
                "{".into(),
                "  \"version\": 1,".into(),
                "  \"camera\": { \"cx\": 0.0, \"zoom\": 1.05 },".into(),
                "  \"cards\": [".into(),
                "    { \"id\": \"wgsl::plasma\", \"live\": true },".into(),
                "    { \"id\": \"taut::worker\", \"pinned\": false }".into(),
                "  ]".into(),
                "}".into(),
            ];

            ws.cards = vec![c_wgsl, c_log, c_json];
            ws.selected_card = Some(0);
            ws.editing_code_card = Some(0);
            let _ = ws.compile_dirty_shaders(&mut renderer);

            let cam = Camera2D::new([0.0, 0.0], 1.02); // 440 * 1.02 = 448.8 px -> Micro tier!
            let mut scene = Scene::new(Color::from_hex(0x0B1020));
            ws.solve_and_emit(&mut engine, &cam, &mut scene);

            for (i, c) in ws.cards.iter().enumerate() {
                let s = c.last_solved().unwrap();
                assert_eq!(s.tier, SemanticTier::Micro, "card {i} must be in Micro tier");
                assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
            }

            let frame = renderer.render_at_time(&scene, &cam, vp, 0.9).unwrap();
            assert!(frame
                .encode_png()
                .unwrap()
                .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // Confirm multiple distinct syntax color hues appear inside the 3 code panes
            let mut violet_px = 0usize;
            let mut amber_px = 0usize;
            let mut green_px = 0usize;
            let mut red_px = 0usize;
            for c in &ws.cards {
                let pr = c.last_solved().unwrap().code_pane_rect.unwrap();
                let tl = cam.world_to_screen([pr.x, pr.y], vp);
                let br = cam.world_to_screen([pr.x + pr.w, pr.y + pr.h], vp);
                let x0 = (tl[0].max(0.0) as u32).min(vp.width);
                let y0 = (tl[1].max(0.0) as u32).min(vp.height);
                let x1 = (br[0].max(0.0) as u32).min(vp.width);
                let y1 = (br[1].max(0.0) as u32).min(vp.height);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let [r, g, b, _] = frame.pixel(x, y);
                        if r > 120 && b > 170 && g < 140 {
                            violet_px += 1;
                        }
                        if r > 180 && g > 110 && b < 70 {
                            amber_px += 1;
                        }
                        if g > 150 && r < 110 && b < 150 {
                            green_px += 1;
                        }
                        if r > 175 && g < 110 && b < 110 {
                            red_px += 1;
                        }
                    }
                }
            }
            assert!(
                violet_px > 20 && amber_px > 20 && green_px > 20 && red_px > 20,
                "Adapter {:?}: expected distinct syntax highlight hues (violet={violet_px}, amber={amber_px}, green={green_px}, red={red_px})",
                renderer.adapter_summary()
            );

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk014");
                let _ = frame.write_png("outputs/wrk014/syntax_code_cards.png");
            }
        }
    }

    /// SPEC-017 Example 1: Multi-select (`Shift+Click`), marquee intersection, and rigid bulk move.
    #[test]
    fn spec017_example_1_multi_select_marquee_and_bulk_move() {
        let mut ws = SpatialWorkspace::new();
        ws.cards.push(CanvasCard::new("a", "Card A", "sub", WorldRect::new(0.0, 0.0, 260.0, 180.0), CardStatus::Running));
        ws.cards.push(CanvasCard::new("b", "Card B", "sub", WorldRect::new(340.0, 0.0, 260.0, 180.0), CardStatus::Running));
        ws.cards.push(CanvasCard::new("c", "Card C", "sub", WorldRect::new(0.0, 260.0, 260.0, 180.0), CardStatus::Frozen));
        ws.cards.push(CanvasCard::new("d", "Card D", "sub", WorldRect::new(340.0, 260.0, 260.0, 180.0), CardStatus::Frozen));

        // Shift+Click toggles a and c
        ws.toggle_select(0);
        ws.toggle_select(2);
        assert_eq!(ws.selected_indices(), vec![0, 2]);
        assert!(ws.is_card_selected(0) && ws.is_card_selected(2) && !ws.is_card_selected(1));

        // Non-additive marquee across top row selects [0, 1]
        let top_marquee = rect_from_drag_points([500.0, 100.0], [-20.0, -10.0]);
        assert_eq!(ws.select_in_marquee(top_marquee, false), vec![0, 1]);

        // Additive marquee over card d yields [0, 1, 3]
        let d_marquee = WorldRect::new(350.0, 270.0, 80.0, 80.0);
        assert_eq!(ws.select_in_marquee(d_marquee, true), vec![0, 1, 3]);

        // Rigid bulk translate shifts a, b, d by exact (45, -30) and leaves c untouched
        ws.translate_selected(45.0, -30.0);
        assert_eq!(ws.cards[0].rect, WorldRect::new(45.0, -30.0, 260.0, 180.0));
        assert_eq!(ws.cards[1].rect, WorldRect::new(385.0, -30.0, 260.0, 180.0));
        assert_eq!(ws.cards[2].rect, WorldRect::new(0.0, 260.0, 260.0, 180.0));
        assert_eq!(ws.cards[3].rect, WorldRect::new(385.0, 230.0, 260.0, 180.0));

        // Ctrl+A selects all, clear_selection empties both fields
        ws.select_all();
        assert_eq!(ws.selected_indices(), vec![0, 1, 2, 3]);
        ws.clear_selection();
        assert!(ws.selected_indices().is_empty());
        assert_eq!(ws.selected_card, None);
    }

    /// SPEC-017 Example 2: Labeled card group frames, header hit-test/drag, ungroup, and JSON persistence.
    #[test]
    fn spec017_example_2_card_groups_and_persistence_round_trip() {
        let mut ws = SpatialWorkspace::new();
        ws.cards.push(CanvasCard::new("a", "Ingest", "sub", WorldRect::new(-200.0, -100.0, 300.0, 220.0), CardStatus::Running));
        ws.cards.push(CanvasCard::new("b", "Compute", "sub", WorldRect::new(160.0, -100.0, 300.0, 220.0), CardStatus::Running));
        ws.cards.push(CanvasCard::new("c", "Sink", "sub", WorldRect::new(600.0, 200.0, 300.0, 220.0), CardStatus::Frozen));

        ws.select_single(0);
        ws.toggle_select(1);
        let g_idx = ws
            .group_selected(Some("Compute Cluster".into()), Some(Color::from_hex(0x38BDF8)))
            .expect("group must be created");
        assert_eq!(g_idx, 0);
        let gb = ws.group_bounds(0).expect("group bounds must exist");
        assert!(gb.x < -200.0 && gb.right() > 460.0);
        assert!(gb.y < -100.0 - GROUP_HEADER_HEIGHT && gb.bottom() > 120.0);

        // Header hit-test hits top header strip cleanly
        let hdr = CardGroup::header_rect(gb);
        assert_eq!(
            ws.hit_test_group_header([hdr.x + 24.0, hdr.y + 12.0]),
            Some(0)
        );

        // Dragging group translates both member cards rigidly and leaves `c` untouched
        ws.translate_group(0, 120.0, 60.0);
        assert_eq!(ws.cards[0].rect.x, -80.0);
        assert_eq!(ws.cards[0].rect.y, -40.0);
        assert_eq!(ws.cards[1].rect.x, 280.0);
        assert_eq!(ws.cards[1].rect.y, -40.0);
        assert_eq!(ws.cards[2].rect.x, 600.0);

        // Export & re-import JSON snapshot preserving groups cleanly
        let cam = Camera2D::new([100.0, 50.0], 0.75);
        let json = ws.export_layout_json(&cam);
        assert!(json.contains("\"groups\": ["));
        assert!(json.contains("Compute Cluster"));

        let mut ws2 = SpatialWorkspace::new();
        ws2.cards.push(CanvasCard::new("a", "Ingest", "sub", WorldRect::new(0.0, 0.0, 300.0, 220.0), CardStatus::Running));
        ws2.cards.push(CanvasCard::new("b", "Compute", "sub", WorldRect::new(0.0, 0.0, 300.0, 220.0), CardStatus::Running));
        ws2.cards.push(CanvasCard::new("c", "Sink", "sub", WorldRect::new(0.0, 0.0, 300.0, 220.0), CardStatus::Frozen));
        let restored = ws2.import_layout_json(&json).expect("import with groups must succeed");
        assert!((restored.zoom - 0.75).abs() < 1e-9);
        assert_eq!(ws2.groups.len(), 1);
        assert_eq!(ws2.groups[0].title, "Compute Cluster");
        assert_eq!(ws2.groups[0].card_ids, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(ws2.cards[0].rect.x, -80.0);

        // Legacy v1 layout JSON without `"groups"` still imports cleanly
        let legacy = r#"{"version":1,"camera":{"cx":0,"cy":0,"zoom":1},"cards":[{"id":"a","x":10,"y":20,"w":300,"h":220}]}"#;
        ws2.import_layout_json(legacy).expect("legacy v1 JSON must stay compatible");
        assert_eq!(ws2.cards[0].rect.x, 10.0);

        // Ungroup removes selected members and prunes empty group
        ws.select_single(0);
        ws.toggle_select(1);
        assert_eq!(ws.ungroup_selected(), 2);
        assert!(ws.groups.is_empty());
    }

    /// SPEC-017 Example 3: Deterministic `f64` edge & center snap alignment solver.
    #[test]
    fn spec017_example_3_deterministic_snap_alignment_solver() {
        let peer = WorldRect::new(400.0, 100.0, 320.0, 240.0); // right=720, cx=560, bottom=340, cy=220

        // 1. Left & top edge snap within threshold 8.0
        let cand_edge = WorldRect::new(404.5, 96.0, 300.0, 240.0);
        let res = compute_snap_for_rect(cand_edge, &[peer], 8.0);
        assert!((res.dx + 4.5).abs() < 1e-9, "expected dx=-4.5, got {}", res.dx);
        assert!((res.dy - 4.0).abs() < 1e-9, "expected dy=+4.0, got {}", res.dy);
        assert_eq!(res.guides.len(), 2);
        assert!(res.guides.iter().any(|g| g.axis == SnapAxis::Vertical && g.kind == SnapKind::Edge && (g.coord - 400.0).abs() < 1e-9));
        assert!(res.guides.iter().any(|g| g.axis == SnapAxis::Horizontal && g.kind == SnapKind::Edge && (g.coord - 100.0).abs() < 1e-9));

        // 2. Horizontal center-axis snap (`cand_cx = 563.0` near `peer_cx = 560.0`)
        let cand_center = WorldRect::new(413.0, 420.0, 300.0, 200.0);
        let res_c = compute_snap_for_rect(cand_center, &[peer], 8.0);
        assert!((res_c.dx + 3.0).abs() < 1e-9, "expected dx=-3.0, got {}", res_c.dx);
        assert!((res_c.dy).abs() < 1e-9);
        assert_eq!(res_c.guides.len(), 1);
        assert_eq!(res_c.guides[0].axis, SnapAxis::Vertical);
        assert_eq!(res_c.guides[0].kind, SnapKind::Center);
        assert!((res_c.guides[0].coord - 560.0).abs() < 1e-9);

        // 3. Far away (> threshold) -> zero snap, zero guides
        let cand_far = WorldRect::new(20.0, 600.0, 300.0, 200.0);
        let res_far = compute_snap_for_rect(cand_far, &[peer], 8.0);
        assert_eq!(res_far.dx, 0.0);
        assert_eq!(res_far.dy, 0.0);
        assert!(res_far.guides.is_empty());
    }

    /// SPEC-017 Example 4: Live-code Unicode-safe multi-line selection, clipboard replacement & undo/redo.
    #[test]
    fn spec017_example_4_live_code_selection_and_undo_redo() {
        let mut card = CanvasCard::new(
            "wgsl",
            "wgsl::edit",
            "live WGSL",
            WorldRect::new(0.0, 0.0, 440.0, 380.0),
            CardStatus::Running,
        );
        card.set_shader_source("// αβγ shader\nlet a = 1.0;\nlet b = 2.0;\nreturn vec4(a, b, 0.5, 1.0);");
        card.shader_dirty = false;

        // Place caret at line 0 col 3 (`α`), Shift+Right 3 times -> selects exact `"αβγ"`
        card.set_cursor(0, 3);
        card.move_cursor_right_ext(true);
        card.move_cursor_right_ext(true);
        card.move_cursor_right_ext(true);
        assert_eq!(card.selected_code_text().as_deref(), Some("αβγ"));
        assert_eq!(card.code_copy_selection_or_all(), "αβγ");

        // Extend down one line -> selects `"αβγ shader\nlet a "`
        card.move_cursor_down_ext(true);
        assert_eq!(card.selected_code_text().as_deref(), Some("αβγ shader\nlet a "));

        // Replace multi-line selection with a multi-line paste (1 atomic undo transaction!)
        card.edit_insert_str("omega\nlet x = ");
        assert!(card.shader_dirty, "replacing selection must mark live WGSL dirty");
        assert_eq!(card.code_lines[0], "// omega");
        assert_eq!(card.code_lines[1], "let x = = 1.0;");
        assert!(card.code_selection().is_none());

        // Single undo restores exact pre-paste buffer AND selection!
        card.shader_dirty = false;
        assert!(card.edit_undo());
        assert!(card.shader_dirty, "undo must mark live WGSL dirty for recompile");
        assert_eq!(card.code_lines[0], "// αβγ shader");
        assert_eq!(card.code_lines[1], "let a = 1.0;");
        assert_eq!(card.selected_code_text().as_deref(), Some("αβγ shader\nlet a "));

        // Single redo restores the pasted buffer cleanly
        assert!(card.edit_redo());
        assert_eq!(card.code_lines[0], "// omega");
        assert_eq!(card.code_lines[1], "let x = = 1.0;");

        // Ctrl+A + Backspace clears buffer, Undo restores it completely
        card.select_all_code();
        assert_eq!(
            card.selected_code_text().as_deref(),
            Some("// omega\nlet x = = 1.0;\nlet b = 2.0;\nreturn vec4(a, b, 0.5, 1.0);")
        );
        card.edit_backspace();
        assert_eq!(card.code_lines, vec![String::new()]);
        assert!(card.edit_undo());
        assert_eq!(card.code_lines.len(), 4);
        assert_eq!(card.code_lines[0], "// omega");
    }

    /// SPEC-017 Example 5: Headless golden renders of labeled groups (Macro + Micro), multi-select,
    /// dashed snap guides, marquee box, and active multi-line code selection on Auto + SoftwareFallback.
    #[test]
    fn spec017_example_5_headless_golden_spatial_editing_and_code_selection() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(1280, 720);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();

            // 1. Macro cluster overview with 2 labeled CardGroup frames + multi-select + marquee
            let mut ws_macro = SpatialWorkspace::new();
            let specs = [
                ("in_a", "ingest::kafka", -620.0, -240.0, CardStatus::Running),
                ("in_b", "ingest::nats", -620.0, 60.0, CardStatus::Running),
                ("tr_a", "proc::filter", -140.0, -240.0, CardStatus::Running),
                ("tr_b", "proc::window", -140.0, 60.0, CardStatus::Frozen),
                ("sk_a", "store::iceberg", 360.0, -90.0, CardStatus::Running),
            ];
            for (id, title, x, y, st) in specs {
                let mut c = CanvasCard::new(id, title, "cluster node", WorldRect::new(x, y, 360.0, 230.0), st);
                c.shader_id = Some(status_id);
                ws_macro.cards.push(c);
            }
            ws_macro.edges = vec![
                CanvasEdge { from: 0, to: 2, color: Color::from_hex(0x38BDF8), thickness: 3.0 },
                CanvasEdge { from: 1, to: 3, color: Color::from_hex(0x38BDF8), thickness: 3.0 },
                CanvasEdge { from: 2, to: 4, color: Color::from_hex(0x22C55E), thickness: 3.0 },
                CanvasEdge { from: 3, to: 4, color: Color::from_hex(0x22C55E), thickness: 3.0 },
            ];
            ws_macro.groups.push(CardGroup::new(
                "g_ingest",
                "INGEST CLUSTER",
                Color::from_hex(0x38BDF8),
                vec!["in_a".into(), "in_b".into()],
            ));
            ws_macro.groups.push(CardGroup::new(
                "g_compute",
                "STREAM COMPUTE",
                Color::from_hex(0xA855F7),
                vec!["tr_a".into(), "tr_b".into(), "sk_a".into()],
            ));
            ws_macro.select_single(0);
            ws_macro.toggle_select(1);
            ws_macro.active_marquee = Some(WorldRect::new(-690.0, -320.0, 480.0, 660.0));

            let cam_macro = Camera2D::new([40.0, -10.0], 0.45);
            let mut scene_macro = Scene::new(Color::from_hex(0x0B1020));
            ws_macro.solve_and_emit(&mut engine, &cam_macro, &mut scene_macro);
            let f_macro = renderer.render_at_time(&scene_macro, &cam_macro, vp, 1.0).unwrap();
            assert!(f_macro.encode_png().unwrap().starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // 2. Micro editing view: labeled group frame + active snap guides + multi-line WGSL selection
            let mut ws_micro = SpatialWorkspace::new();
            let mut c0 = CanvasCard::new(
                "shader",
                "wgsl::harmonic",
                "live WGSL · Shift+Arrows selection",
                WorldRect::new(-470.0, -210.0, 440.0, 420.0),
                CardStatus::Running,
            );
            c0.badges = vec!["live wgsl".into()];
            c0.metrics = vec![
                CardMetric::new("UNDO", "ready", Color::from_hex(0x38BDF8)),
                CardMetric::new("SEL", "3 lines", Color::from_hex(0x22C55E)),
            ];
            c0.set_shader_source(LIVE_PLASMA_SHADER_WGSL);
            c0.set_cursor(1, 4);
            c0.move_cursor_down_ext(true);
            c0.move_cursor_down_ext(true);
            c0.move_cursor_end_ext(true);

            let mut c1 = CanvasCard::new(
                "peer",
                "node::aligned",
                "snapped top + center guide",
                WorldRect::new(40.0, -210.0, 420.0, 420.0),
                CardStatus::Running,
            );
            c1.shader_id = Some(status_id);
            c1.badges = vec!["snapped".into()];
            c1.metrics = vec![
                CardMetric::new("TOP", "-210.0", Color::from_hex(0xF472B6)),
                CardMetric::new("SNAP", "0.0 px", Color::from_hex(0x38BDF8)),
            ];
            c1.code_lines = vec![
                "// Aligned with wgsl::harmonic".into(),
                "{ \"snap_top\": -210.0, \"group\": \"SHADER LAB\" }".into(),
            ];

            ws_micro.cards = vec![c0, c1];
            ws_micro.edges = vec![CanvasEdge {
                from: 0,
                to: 1,
                color: Color::from_hex(0x38BDF8),
                thickness: 3.0,
            }];
            ws_micro.groups.push(CardGroup::new(
                "g_lab",
                "SHADER LAB",
                Color::from_hex(0x22C55E),
                vec!["shader".into(), "peer".into()],
            ));
            ws_micro.select_single(0);
            ws_micro.editing_code_card = Some(0);
            let snap = ws_micro.compute_snap_for_indices(&[1], ws_micro.cards[1].rect, 1.12);
            assert!(!snap.guides.is_empty(), "aligned peer card must produce snap guides");
            ws_micro.active_snap_guides = snap.guides;

            let _ = ws_micro.compile_dirty_shaders(&mut renderer);
            let cam_micro = Camera2D::new([-5.0, -10.0], 1.12);
            let mut scene_micro = Scene::new(Color::from_hex(0x0B1020));
            ws_micro.solve_and_emit(&mut engine, &cam_micro, &mut scene_micro);
            for c in &ws_micro.cards {
                let s = c.last_solved().unwrap();
                assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
            }

            let f_micro = renderer.render_at_time(&scene_micro, &cam_micro, vp, 1.1).unwrap();
            assert!(f_micro.encode_png().unwrap().starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // Verify pink/magenta horizontal snap guide pixels appear along top edge (`y = -210.0`)
            let guide_screen = cam_micro.world_to_screen([-5.0, -210.0], vp);
            let gy = guide_screen[1].clamp(4.0, (vp.height - 5) as f64) as u32;
            let mut pink_px = 0usize;
            for y in (gy - 3)..=(gy + 3) {
                for x in 100..(vp.width - 100) {
                    let [r, g, b, _] = f_micro.pixel(x, y);
                    if r > 180 && b > 140 && g < 160 {
                        pink_px += 1;
                    }
                }
            }
            assert!(
                pink_px > 60,
                "Adapter {:?}: expected pink horizontal snap guide pixels near y={gy}, got {pink_px}",
                renderer.adapter_summary()
            );

            // Verify translucent cyan text selection highlight inside `wgsl::harmonic` CodePane
            let cp = ws_micro.cards[0].last_solved().unwrap().code_pane_rect.unwrap();
            let tl = cam_micro.world_to_screen([cp.x, cp.y], vp);
            let br = cam_micro.world_to_screen([cp.right(), cp.bottom()], vp);
            let mut sel_blue_px = 0usize;
            for y in (tl[1].max(0.0) as u32)..(br[1].min(vp.height as f64) as u32) {
                for x in (tl[0].max(0.0) as u32)..(br[0].min(vp.width as f64) as u32) {
                    let [r, g, b, _] = f_micro.pixel(x, y);
                    if b > 95 && g > 65 && b > r.saturating_add(45) {
                        sel_blue_px += 1;
                    }
                }
            }
            assert!(
                sel_blue_px > 1200,
                "Adapter {:?}: expected multi-line cyan selection highlight pixels inside CodePane, got {sel_blue_px}",
                renderer.adapter_summary()
            );

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk019");
                let _ = f_macro.write_png("outputs/wrk019/macro_groups.png");
                let _ = f_micro.write_png("outputs/wrk019/micro_editing_selection_and_snap.png");
            }
        }
    }

    /// SPEC-018 Example 2: `SpatialGridIndex` exact point hit-test & rect-query parity across 1,000 cards.
    #[test]
    fn spec018_example_2_spatial_grid_index_1000_card_exact_parity() {
        let mut ws = SpatialWorkspace::new();
        for row in 0..25usize {
            for col in 0..40usize {
                let idx = row * 40 + col;
                let x = col as f64 * 420.0 - 8400.0;
                let y = row as f64 * 320.0 - 4000.0;
                let status = match idx % 4 {
                    0 => CardStatus::Running,
                    1 => CardStatus::Frozen,
                    2 => CardStatus::Stopped,
                    _ => CardStatus::Fault,
                };
                ws.cards.push(CanvasCard::new(
                    format!("node_{idx:04}"),
                    format!("svc::{idx:04}"),
                    "grid node",
                    WorldRect::new(x, y, 360.0, 240.0),
                    status,
                ));
            }
        }
        assert_eq!(ws.cards.len(), 1000);
        ws.rebuild_spatial_index();
        assert_eq!(ws.spatial_index().indexed_cards(), 1000);
        assert!(ws.spatial_index().cell_count() > 200);

        // 1. 200 point probes (centers, edges, gaps, outside bounds) -> 100% parity with linear hit_test
        for i in 0..200usize {
            let px = -8600.0 + (i as f64) * 91.3;
            let py = -4100.0 + ((i * 37) % 200) as f64 * 43.7;
            let brute = ws.hit_test([px, py]);
            let indexed = ws.hit_test_indexed([px, py]);
            assert_eq!(indexed, brute, "point hit mismatch at ({px:.1}, {py:.1})");
        }

        // 2. 20 rectangle queries (small marquees, medium viewports, huge full-canvas rect) -> 0 false negatives
        for q in 0..20usize {
            let rx = -8500.0 + (q as f64) * 780.0;
            let ry = -4000.0 + ((q * 7) % 10) as f64 * 720.0;
            let rw = 300.0 + (q as f64) * 260.0;
            let rh = 250.0 + (q as f64) * 190.0;
            let query = WorldRect::new(rx, ry, rw, rh);
            let indexed = ws.spatial_index().query_rect(&ws.cards, query);
            let brute: Vec<usize> = ws
                .cards
                .iter()
                .enumerate()
                .filter_map(|(i, c)| rect_intersects(c.rect, query).then_some(i))
                .collect();
            assert_eq!(indexed, brute, "rect query mismatch on probe {q} ({query:?})");
        }
    }

    /// SPEC-018 Example 3: 1,000-card headless 60 FPS benchmark (SpatialGridIndex + hardware SDF instancing)
    /// across both full Macro overview (all 1,000 cards visible) and zoomed Micro editing view.
    #[test]
    fn spec018_example_3_thousand_card_60fps_benchmark_and_golden() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(1280, 720);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        let build_1000_cards = |status_shader: gesso_core::ShaderId| -> SpatialWorkspace {
            let mut ws = SpatialWorkspace::new();
            for row in 0..25usize {
                for col in 0..40usize {
                    let idx = row * 40 + col;
                    let x = col as f64 * 420.0 - 8400.0;
                    let y = row as f64 * 340.0 - 4250.0;
                    let status = match (row + col) % 7 {
                        0 => CardStatus::Fault,
                        1 | 2 => CardStatus::Frozen,
                        6 => CardStatus::Stopped,
                        _ => CardStatus::Running,
                    };
                    let mut c = CanvasCard::new(
                        format!("c_{idx:04}"),
                        format!("svc::{row:02}x{col:02}"),
                        "1k cluster node",
                        WorldRect::new(x, y, 360.0, 260.0),
                        status,
                    );
                    c.shader_id = Some(status_shader);
                    c.metrics = vec![
                        CardMetric::new("CPU", "1.2 ms", Color::from_hex(0x38BDF8)),
                        CardMetric::new("MEM", "24 MB", Color::from_hex(0x22C55E)),
                    ];
                    c.code_lines = vec![
                        format!("[00:01] node {idx:04} healthy"),
                        format!("rate={}k/s ok", 10 + (idx % 40)),
                    ];
                    ws.cards.push(c);
                }
            }
            // Add 1,000+ directed pipeline edges across rows and columns
            for row in 0..25usize {
                for col in 0..39usize {
                    let from = row * 40 + col;
                    ws.edges.push(CanvasEdge {
                        from,
                        to: from + 1,
                        color: Color::from_hex(0x38BDF8),
                        thickness: 2.5,
                    });
                }
            }
            for col in (0..40usize).step_by(5) {
                for row in 0..24usize {
                    let from = row * 40 + col;
                    ws.edges.push(CanvasEdge {
                        from,
                        to: from + 40,
                        color: Color::from_hex(0x22C55E),
                        thickness: 2.5,
                    });
                }
            }
            // 4 quadrant cluster frames
            let quads = [
                ("q_nw", "INGEST REGION", 0x38BDF8u32, 0..12usize, 0..20usize),
                ("q_ne", "STREAM COMPUTE", 0xA855F7u32, 0..12usize, 20..40usize),
                ("q_sw", "FEATURE STORE", 0x22C55Eu32, 12..25usize, 0..20usize),
                ("q_se", "SERVING FLEET", 0xF59E0Bu32, 12..25usize, 20..40usize),
            ];
            for (gid, title, hex, rrange, crange) in quads {
                let mut ids = Vec::new();
                for r in rrange {
                    for c in crange.clone() {
                        ids.push(format!("c_{:04}", r * 40 + c));
                    }
                }
                ws.groups.push(CardGroup::new(gid, title, Color::from_hex(hex), ids));
            }
            ws.rebuild_spatial_index();
            ws
        };

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let mut ws = build_1000_cards(status_id);
            let is_hw = renderer.adapter_summary().device_type != "Cpu";

            // 1. Full 1,000-card Macro overview (all 1,000 cards visible simultaneously!)
            let bounds = ws.bounds().unwrap();
            let cam_macro = Camera2D::fit_bounds(bounds, vp, 36.0, 0.25);
            let mut scene_macro = Scene::new(Color::from_hex(0x0B1020));
            let (_solve_macro_us, _) =
                ws.solve_and_emit_visible(&mut engine, &cam_macro, vp, &mut scene_macro);
            // Warmup + 5-frame benchmark
            let _ = renderer.render(&scene_macro, &cam_macro, vp).unwrap();
            let stats_macro = renderer.last_frame_stats();
            assert!(
                stats_macro.sdf_instances >= 2500,
                "1,000-card overview must submit instanced SDF shapes, got {}",
                stats_macro.sdf_instances
            );
            let t0 = Instant::now();
            let mut last_macro = None;
            for _ in 0..5 {
                last_macro = Some(renderer.render(&scene_macro, &cam_macro, vp).unwrap());
            }
            let macro_avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / 5.0;

            // 2. Micro zoomed interactive view (only ~6-15 cards visible out of 1,000!)
            let focus_rect = ws.cards[12 * 40 + 20].rect;
            let cam_micro = Camera2D::new(focus_rect.center(), 1.25);
            let mut scene_micro = Scene::new(Color::from_hex(0x0B1020));
            let (solve_micro_us, solved_micro_cards) =
                ws.solve_and_emit_visible(&mut engine, &cam_micro, vp, &mut scene_micro);
            assert!(
                solved_micro_cards > 0 && solved_micro_cards <= 30,
                "SpatialGridIndex must cull >=97% of 1,000 cards before drape-core, solved {solved_micro_cards}"
            );
            for &idx in &ws.query_visible_cards(&cam_micro, vp, 48.0) {
                if let Some(s) = ws.cards[idx].last_solved() {
                    assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
                }
            }
            let _ = renderer.render(&scene_micro, &cam_micro, vp).unwrap();
            let t1 = Instant::now();
            let mut last_micro = None;
            for _ in 0..5 {
                let mut sc = Scene::new(Color::from_hex(0x0B1020));
                let _ = ws.emit_visible(&cam_micro, vp, &mut sc);
                last_micro = Some(renderer.render(&sc, &cam_micro, vp).unwrap());
            }
            let micro_avg_ms = t1.elapsed().as_secs_f64() * 1000.0 / 5.0;

            eprintln!(
                "SPEC-018 1,000-card benchmark ({}): Macro(1000 cards, {} sdf_inst, {} batches)={:.2}ms/f | Micro({} visible solved in {:.2}ms)={:.2}ms/f",
                renderer.adapter_summary().name,
                stats_macro.sdf_instances,
                stats_macro.batch_count,
                macro_avg_ms,
                solved_micro_cards,
                solve_micro_us / 1000.0,
                micro_avg_ms,
            );

            if is_hw {
                assert!(
                    macro_avg_ms < 16.6,
                    "Hardware 1,000-card Macro overview exceeded 16.6ms 60 FPS budget: {macro_avg_ms:.2}ms"
                );
                assert!(
                    micro_avg_ms < 16.6,
                    "Hardware 1,000-card Micro zoomed view exceeded 16.6ms 60 FPS budget: {micro_avg_ms:.2}ms"
                );
            }

            let f_macro = last_macro.unwrap();
            let f_micro = last_micro.unwrap();
            assert!(f_macro.encode_png().unwrap().starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            assert!(f_micro.encode_png().unwrap().starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk020");
                let _ = f_macro.write_png("outputs/wrk020/thousand_cards_macro.png");
                let _ = f_micro.write_png("outputs/wrk020/thousand_cards_micro.png");
            }
        }
    }

    /// SPEC-019 Example 2: Interactive port socket hit-testing, wire connect/toggle, and edge persistence.
    #[test]
    fn spec019_example_2_port_hit_test_wire_toggle_and_edge_persistence() {
        let mut engine = DrapeLayoutEngine::heuristic_only();
        let mut ws = SpatialWorkspace::new();
        ws.cards.push(CanvasCard::new(
            "src",
            "ingest → kafka",
            "stream ✓",
            WorldRect::new(-420.0, -140.0, 360.0, 280.0),
            CardStatus::Running,
        ));
        ws.cards.push(CanvasCard::new(
            "dst",
            "compute ∑",
            "ready ⚠",
            WorldRect::new(100.0, -140.0, 360.0, 280.0),
            CardStatus::Running,
        ));

        let cam = Camera2D::new([0.0, 0.0], 0.9); // Meso tier
        let _ = ws.solve_all(&mut engine, &cam);

        // OutputPort of `src` and InputPort of `dst` hit cleanly
        let src_out = ws.cards[0].output_port_world();
        let dst_in = ws.cards[1].input_port_world();
        let h_out = ws.hit_test(src_out).expect("must hit src OutputPort");
        assert_eq!(h_out, CardHit { card_index: 0, zone: CardHitZone::OutputPort });
        let h_in = ws.hit_test(dst_in).expect("must hit dst InputPort");
        assert_eq!(h_in, CardHit { card_index: 1, zone: CardHitZone::InputPort });
        assert_eq!(ws.hit_test_input_port([dst_in[0] - 4.0, dst_in[1] + 2.0], 0), Some(1));

        // Self-loop rejected, connect adds edge, second call toggles/removes edge
        assert_eq!(ws.connect_or_toggle_edge(0, 0, Color::from_hex(0x38BDF8), 3.0), None);
        assert_eq!(ws.connect_or_toggle_edge(0, 1, Color::from_hex(0x38BDF8), 3.0), Some(true));
        assert_eq!(ws.edges.len(), 1);
        assert_eq!(ws.connect_or_toggle_edge(0, 1, Color::from_hex(0x38BDF8), 3.0), Some(false));
        assert!(ws.edges.is_empty());

        // Re-add edge and verify JSON layout persistence round-trip + legacy v1 compatibility
        assert_eq!(ws.connect_or_toggle_edge(0, 1, Color::from_hex(0x22C55E), 3.0), Some(true));
        let json = ws.export_layout_json(&cam);
        assert!(json.contains("\"edges\": ["));
        assert!(json.contains("\"from_id\": \"src\""));

        let mut ws2 = SpatialWorkspace::new();
        ws2.cards.push(CanvasCard::new("src", "src", "sub", WorldRect::new(0.0, 0.0, 300.0, 200.0), CardStatus::Running));
        ws2.cards.push(CanvasCard::new("dst", "dst", "sub", WorldRect::new(400.0, 0.0, 300.0, 200.0), CardStatus::Running));
        ws2.import_layout_json(&json).expect("edge snapshot must import cleanly");
        assert_eq!(ws2.edges.len(), 1);
        assert_eq!((ws2.edges[0].from, ws2.edges[0].to), (0, 1));
    }

    /// SPEC-019 Example 3: Headless golden render of bold card titles/KPIs, Unicode fallback symbols
    /// (`→ ✓ ⚠ ∑`), port sockets, and glowing live wire preview on Auto + SoftwareFallback.
    #[test]
    fn spec019_example_3_headless_golden_wire_authoring_and_bold_unicode() {
        let mut engine = load_test_engine();
        let vp = Viewport::new(1080, 560);
        let cam = Camera2D::new([0.0, 0.0], 0.98);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let mut ws = SpatialWorkspace::new();

            let mut c0 = CanvasCard::new(
                "src",
                "ingest → kafka ✓",
                "rate ≈ 14.2k/s · αβγ",
                WorldRect::new(-450.0, -155.0, 380.0, 310.0),
                CardStatus::Running,
            );
            c0.shader_id = Some(status_id);
            c0.badges = vec!["port out →".into()];
            c0.metrics = vec![
                CardMetric::new("THROUGHPUT", "14.2k/s ✓", Color::from_hex(0x22C55E)),
                CardMetric::new("LATENCY", "≤ 1.4 ms", Color::from_hex(0x38BDF8)),
            ];

            let mut c1 = CanvasCard::new(
                "dst",
                "compute ∑ transform",
                "backpressure ⚠ 0 drops",
                WorldRect::new(70.0, -155.0, 380.0, 310.0),
                CardStatus::Frozen,
            );
            c1.shader_id = Some(status_id);
            c1.badges = vec!["← port in".into()];
            c1.metrics = vec![
                CardMetric::new("BATCH", "× 64", Color::from_hex(0xF59E0B)),
                CardMetric::new("ERRORS", "0 ⚠", Color::from_hex(0x22C55E)),
            ];

            ws.cards = vec![c0, c1];
            ws.select_single(0);
            ws.active_wire_preview = Some(WirePreview {
                from_card: 0,
                start: ws.cards[0].output_port_world(),
                end: ws.cards[1].input_port_world(),
                snapped_target: Some(1),
            });

            let mut scene = Scene::new(Color::from_hex(0x0B1020));
            ws.solve_and_emit(&mut engine, &cam, &mut scene);
            for c in &ws.cards {
                let s = c.last_solved().unwrap();
                assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
            }

            let frame = renderer.render_at_time(&scene, &cam, vp, 1.0).unwrap();
            assert!(frame.encode_png().unwrap().starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // Verify bright green snapped wire preview pixels exist in the gap between cards (x ~ 540)
            let mut green_wire_px = 0usize;
            for y in 250..310 {
                for x in 475..605 {
                    let [r, g, b, _] = frame.pixel(x, y);
                    if g > 165 && r < 95 && b < 130 {
                        green_wire_px += 1;
                    }
                }
            }
            assert!(
                green_wire_px > 180,
                "Adapter {:?}: expected bright emerald snapped wire preview pixels, got {green_wire_px}",
                renderer.adapter_summary()
            );

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk021");
                let _ = frame.write_png("outputs/wrk021/wire_authoring_and_typography.png");
            }
        }
    }
}
