//! Gesso Layout: Semantic zoom hysteresis, `drape-core` card compiler, and hit-testing.

pub mod bridge;
pub mod card;
pub mod zoom;

pub use bridge::{DrapeLayoutEngine, LayoutMode};
pub use card::{
    CanvasCard, CanvasEdge, CardHit, CardHitZone, CardMetric, CardSlot, CardStatus,
    MIN_CARD_HEIGHT, MIN_CARD_WIDTH, RESIZE_HANDLE_SIZE, STATUS_SHADER_WGSL, SolvedCardLayout,
    SpatialWorkspace,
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
}
