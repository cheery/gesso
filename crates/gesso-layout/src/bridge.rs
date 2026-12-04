//! Bridge from Gesso canvas cards to `drape-core` (< 0.5 ms CPU neuro-symbolic layout)
//! with real `fontdue` text measurement (`TextMeasurer`) and live WGSL `ShaderCompiler` hooks.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use drape_core::baseline::tuned_heuristic_params;
use drape_core::gnn::{TreeGnnWeights, TreeGnnWorkspace};
use drape_core::infer_and_solve;
use drape_core::solver::{LayoutHistory, SolverConfig, solve_layout};
use drape_core::types::{LayoutParams, LayoutResult, UiTree, Viewport};
use gesso_core::{FontFamily, HeadlessRenderer, ShaderId, TextEngine};

/// Callback interface supplying real font-shaping/glyph-metric bounds to `drape-core` card layout.
pub trait TextMeasurer {
    /// Measure world-space `[width, height]` of `text` rendered in `family` at `font_size`,
    /// optionally wrapping lines to `max_width`.
    fn measure_text(
        &self,
        text: &str,
        family: FontFamily,
        font_size: f64,
        max_width: Option<f64>,
    ) -> [f64; 2];
}

impl TextMeasurer for TextEngine {
    fn measure_text(
        &self,
        text: &str,
        family: FontFamily,
        font_size: f64,
        max_width: Option<f64>,
    ) -> [f64; 2] {
        TextEngine::measure_text(self, text, family, font_size, max_width)
    }
}

/// Abstract GPU WGSL compiler allowing both `HeadlessRenderer` and `gesso-window`'s
/// `GessoPipeline` to hot-recompile live shader editor cards cleanly.
pub trait ShaderCompiler {
    fn register_shader(&mut self, wgsl_fragment_snippet: &str) -> Result<ShaderId, String>;
    fn update_shader(
        &mut self,
        shader_id: ShaderId,
        wgsl_fragment_snippet: &str,
    ) -> Result<(), String>;
}

impl ShaderCompiler for HeadlessRenderer {
    fn register_shader(&mut self, wgsl_fragment_snippet: &str) -> Result<ShaderId, String> {
        HeadlessRenderer::register_shader(self, wgsl_fragment_snippet)
    }

    fn update_shader(
        &mut self,
        shader_id: ShaderId,
        wgsl_fragment_snippet: &str,
    ) -> Result<(), String> {
        HeadlessRenderer::update_shader(self, shader_id, wgsl_fragment_snippet)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    /// Trained `TreeGNN` weights + 4-pass hard-constraint solver.
    TrainedGnn,
    /// Built-in `tuned_heuristic_params` + 4-pass hard-constraint solver (zero weight files needed).
    TunedHeuristicFallback,
}

/// Reusable `drape-core` layout engine for Gesso cards, paired with Gesso's `TextEngine`
/// so every card layout solve uses real `fontdue` glyph metrics.
pub struct DrapeLayoutEngine {
    weights: Option<TreeGnnWeights>,
    ws: TreeGnnWorkspace,
    params_buf: LayoutParams,
    config: SolverConfig,
    text_engine: TextEngine,
}

impl DrapeLayoutEngine {
    /// Create a heuristic-only engine (no external `.drap` weights file required).
    pub fn heuristic_only() -> Self {
        Self {
            weights: None,
            ws: TreeGnnWorkspace::default(),
            params_buf: LayoutParams::default_for(1),
            config: SolverConfig::default(),
            text_engine: TextEngine::new(),
        }
    }

    /// Create an engine backed by preloaded `TreeGnnWeights`.
    pub fn with_weights(weights: TreeGnnWeights) -> Self {
        Self {
            weights: Some(weights),
            ws: TreeGnnWorkspace::default(),
            params_buf: LayoutParams::default_for(1),
            config: SolverConfig::default(),
            text_engine: TextEngine::new(),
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

    pub fn text_engine(&self) -> &TextEngine {
        &self.text_engine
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
