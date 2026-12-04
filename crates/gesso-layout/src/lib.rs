//! Gesso Layout: Semantic zoom hysteresis, `drape-core` card compiler, and hit-testing.

pub mod bridge;
pub mod card;
pub mod zoom;

pub use bridge::{DrapeLayoutEngine, LayoutMode, ShaderCompiler, TextMeasurer};
pub use card::{
    CanvasCard, CanvasEdge, CardHit, CardHitZone, CardMetric, CardSlot, CardStatus,
    LIVE_PLASMA_SHADER_WGSL, MIN_CARD_HEIGHT, MIN_CARD_WIDTH, RESIZE_HANDLE_SIZE,
    STATUS_SHADER_WGSL, SolvedCardLayout, SpatialWorkspace,
};
pub use drape_core::solver::{LayoutHistory, SolverConfig, verify_hard_invariants};
pub use drape_core::types::{LayoutRect, LayoutResult, NodeRole, Topology, UiNode, UiTree};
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
}
