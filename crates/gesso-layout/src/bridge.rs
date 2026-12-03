//! Bridge from Gesso canvas cards to `drape-core` (< 0.5 ms CPU neuro-symbolic layout).

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use drape_core::baseline::tuned_heuristic_params;
use drape_core::gnn::{TreeGnnWeights, TreeGnnWorkspace};
use drape_core::infer_and_solve;
use drape_core::solver::{LayoutHistory, SolverConfig, solve_layout};
use drape_core::types::{LayoutParams, LayoutResult, UiTree, Viewport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    /// Trained `TreeGNN` weights + 4-pass hard-constraint solver.
    TrainedGnn,
    /// Built-in `tuned_heuristic_params` + 4-pass hard-constraint solver (zero weight files needed).
    TunedHeuristicFallback,
}

/// Reusable `drape-core` layout engine for Gesso cards.
///
/// Reuses scratch buffers across frames so steady-state card reflow performs
/// minimal/zero allocations on the hot path.
pub struct DrapeLayoutEngine {
    weights: Option<TreeGnnWeights>,
    ws: TreeGnnWorkspace,
    params_buf: LayoutParams,
    config: SolverConfig,
}

impl DrapeLayoutEngine {
    /// Create a heuristic-only engine (no external `.drap` weights file required).
    pub fn heuristic_only() -> Self {
        Self {
            weights: None,
            ws: TreeGnnWorkspace::default(),
            params_buf: LayoutParams::default_for(1),
            config: SolverConfig::default(),
        }
    }

    /// Create an engine backed by preloaded `TreeGnnWeights`.
    pub fn with_weights(weights: TreeGnnWeights) -> Self {
        Self {
            weights: Some(weights),
            ws: TreeGnnWorkspace::default(),
            params_buf: LayoutParams::default_for(1),
            config: SolverConfig::default(),
        }
    }

    /// Load a `DRAP` v1 weights file from disk.
    pub fn from_drap_file(path: impl AsRef<Path>) -> Result<Self, String> {
        let file = File::open(path.as_ref())
            .map_err(|e| format!("Failed to open {}: {e}", path.as_ref().display()))?;
        let weights = TreeGnnWeights::read_from(BufReader::new(file))
            .map_err(|e| format!("Failed to parse DRAP weights {}: {e}", path.as_ref().display()))?;
        Ok(Self::with_weights(weights))
    }

    /// Try loading `DRAP` weights from `path`; if missing or unreadable, fall back cleanly
    /// to `tuned_heuristic_params` without failing.
    pub fn from_drap_or_fallback(path: impl AsRef<Path>) -> Self {
        Self::from_drap_file(path).unwrap_or_else(|_| Self::heuristic_only())
    }

    pub fn mode(&self) -> LayoutMode {
        if self.weights.is_some() {
            LayoutMode::TrainedGnn
        } else {
            LayoutMode::TunedHeuristicFallback
        }
    }

    pub fn solver_config_mut(&mut self) -> &mut SolverConfig {
        &mut self.config
    }

    /// Solve inner card layout for `tree` inside a card viewport of `(width, height)`.
    pub fn solve_card(
        &mut self,
        tree: &UiTree,
        width: f32,
        height: f32,
        history: Option<&mut LayoutHistory>,
    ) -> LayoutResult {
        let vp = Viewport { width, height };
        if let Some(weights) = &self.weights {
            infer_and_solve(
                weights,
                tree,
                vp,
                self.config,
                &mut self.ws,
                &mut self.params_buf,
                history,
            )
        } else {
            let params = tuned_heuristic_params(tree);
            solve_layout(tree, &params, vp, self.config, history)
        }
    }
}
