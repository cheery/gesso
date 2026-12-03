//! Gesso Layout: Semantic zoom hysteresis and `drape-core` card layout integration.

pub mod bridge;
pub mod zoom;

pub use bridge::{DrapeLayoutEngine, LayoutMode};
pub use drape_core::solver::{LayoutHistory, SolverConfig, verify_hard_invariants};
pub use drape_core::types::{LayoutRect, LayoutResult, NodeRole, Topology, UiNode, UiTree};
pub use zoom::{SemanticTier, SemanticZoomConfig, SemanticZoomTracker};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Instant;

    use super::*;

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

        // Also verify Meso <-> Micro boundary with 16 px half-band (436 up, 404 down).
        assert_eq!(tracker.update(430.0), SemanticTier::Meso);
        assert_eq!(tracker.update(436.0), SemanticTier::Micro);
        assert_eq!(tracker.update(410.0), SemanticTier::Micro);
        assert_eq!(tracker.update(404.0), SemanticTier::Meso);
    }

    fn sample_taut_card_tree() -> UiTree {
        // 6-node Taut node card: Root -> Header (+ 2 status badges) + Metric Panel + Log Area
        UiTree::new(vec![
            UiNode {
                parent: None,
                role: NodeRole::Root,
                min_w: 0.0,
                min_h: 0.0,
                pref_w: 640.0,
                pref_h: 400.0,
                max_w: f32::INFINITY,
                max_h: f32::INFINITY,
                priority: 1.0,
                can_scroll: true,
            },
            UiNode {
                parent: Some(0),
                role: NodeRole::Header,
                min_w: 180.0,
                min_h: 40.0,
                pref_w: 600.0,
                pref_h: 48.0,
                max_w: f32::INFINITY,
                max_h: 64.0,
                priority: 0.95,
                can_scroll: false,
            },
            UiNode {
                parent: Some(1),
                role: NodeRole::Badge,
                min_w: 64.0,
                min_h: 24.0,
                pref_w: 84.0,
                pref_h: 26.0,
                max_w: 120.0,
                max_h: 32.0,
                priority: 0.9,
                can_scroll: false,
            },
            UiNode {
                parent: Some(1),
                role: NodeRole::Badge,
                min_w: 64.0,
                min_h: 24.0,
                pref_w: 96.0,
                pref_h: 26.0,
                max_w: 140.0,
                max_h: 32.0,
                priority: 0.85,
                can_scroll: false,
            },
            UiNode {
                parent: Some(0),
                role: NodeRole::Panel,
                min_w: 160.0,
                min_h: 96.0,
                pref_w: 280.0,
                pref_h: 140.0,
                max_w: f32::INFINITY,
                max_h: 240.0,
                priority: 0.8,
                can_scroll: false,
            },
            UiNode {
                parent: Some(0),
                role: NodeRole::TextBody,
                min_w: 180.0,
                min_h: 80.0,
                pref_w: 580.0,
                pref_h: 160.0,
                max_w: f32::INFINITY,
                max_h: f32::INFINITY,
                priority: 0.75,
                can_scroll: true,
            },
        ])
        .expect("valid Taut card UiTree")
    }

    /// SPEC-001 Example 4b: drape-core 6-node Taut card layout (heuristic fallback + trained GNN).
    #[test]
    fn spec001_example_4b_drape_card_layout_zero_violations() {
        let tree = sample_taut_card_tree();

        // 1. Always-available heuristic fallback
        let mut heur = DrapeLayoutEngine::heuristic_only();
        assert_eq!(heur.mode(), LayoutMode::TunedHeuristicFallback);
        for (w, h) in [(320.0, 240.0), (640.0, 400.0)] {
            let res = heur.solve_card(&tree, w, h, None);
            let violations = verify_hard_invariants(&tree, &res);
            assert!(violations.is_empty(), "heuristic ({w}x{h}): {violations:?}");
        }

        // 2. Trained Phase 3B DRAP weights (assets/drape_phase3b.drap)
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let weights_path = manifest_dir.join("../../assets/drape_phase3b.drap");
        let mut gnn = DrapeLayoutEngine::from_drap_file(&weights_path)
            .expect("assets/drape_phase3b.drap must load cleanly");
        assert_eq!(gnn.mode(), LayoutMode::TrainedGnn);

        let mut history = LayoutHistory::new(tree.len());
        for (w, h) in [(320.0, 240.0), (640.0, 400.0)] {
            let res = gnn.solve_card(&tree, w, h, Some(&mut history));
            let violations = verify_hard_invariants(&tree, &res);
            assert!(violations.is_empty(), "gnn ({w}x{h}): {violations:?}");
        }

        // Measure steady-state 100-iteration average latency on this card.
        let iters = 100u32;
        let t0 = Instant::now();
        for _ in 0..iters {
            let _ = gnn.solve_card(&tree, 640.0, 400.0, Some(&mut history));
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!("gesso-layout 6-node Taut card (TrainedGnn) avg latency: {avg_ms:.4} ms");
    }
}
