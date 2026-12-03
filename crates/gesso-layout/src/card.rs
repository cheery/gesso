//! Spatial canvas cards powered by `drape-core` layout and semantic zoom tiers.

use std::time::Instant;

use drape_core::solver::{LayoutHistory, verify_hard_invariants};
use drape_core::types::{LayoutRect, LayoutResult, NodeRole, UiNode, UiTree};
use gesso_core::{Camera2D, Color, FontFamily, Scene, ShaderId, WorldRect};

use crate::bridge::DrapeLayoutEngine;
use crate::zoom::{SemanticTier, SemanticZoomConfig, SemanticZoomTracker};

pub const MIN_CARD_WIDTH: f64 = 180.0;
pub const MIN_CARD_HEIGHT: f64 = 120.0;
pub const RESIZE_HANDLE_SIZE: f64 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardStatus {
    Running,
    Frozen,
    Stopped,
    Fault,
}

impl CardStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Frozen => "FROZEN",
            Self::Stopped => "STOPPED",
            Self::Fault => "ANDON",
        }
    }

    pub fn accent_color(self) -> Color {
        match self {
            Self::Running => Color::from_hex(0x22C55E),
            Self::Frozen => Color::from_hex(0x38BDF8),
            Self::Stopped => Color::from_hex(0x94A3B8),
            Self::Fault => Color::from_hex(0xEF4444),
        }
    }

    pub fn shader_params(self) -> [f32; 4] {
        match self {
            Self::Running => [0.13, 0.77, 0.37, 1.0],
            Self::Frozen => [0.22, 0.74, 0.97, 0.45],
            Self::Stopped => [0.45, 0.52, 0.62, 0.15],
            Self::Fault => [0.94, 0.27, 0.27, 2.5],
        }
    }
}

#[derive(Debug, Clone)]
pub struct CardMetric {
    pub label: String,
    pub value: String,
    pub accent: Color,
}

impl CardMetric {
    pub fn new(label: impl Into<String>, value: impl Into<String>, accent: Color) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            accent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardSlot {
    Root,
    Header,
    Title,
    StatusBadge,
    ExtraBadge(usize),
    ShaderBanner,
    MetricsPanel,
    MetricCard(usize),
    CodePane,
}

#[derive(Debug, Clone)]
pub struct SolvedCardLayout {
    pub tier: SemanticTier,
    pub tree: UiTree,
    pub slots: Vec<CardSlot>,
    pub result: LayoutResult,
    pub header_rect: WorldRect,
    pub code_pane_rect: Option<WorldRect>,
    pub resize_handle_rect: WorldRect,
    pub solve_us: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardHitZone {
    Header,
    ResizeHandle,
    CodePane,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardHit {
    pub card_index: usize,
    pub zone: CardHitZone,
}

/// A live spatial UI card on Gesso's infinite canvas whose inner layout is solved by `drape-core`.
#[derive(Debug, Clone)]
pub struct CanvasCard {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub rect: WorldRect,
    pub status: CardStatus,
    pub badges: Vec<String>,
    pub metrics: Vec<CardMetric>,
    pub code_lines: Vec<String>,
    pub shader_id: Option<ShaderId>,
    zoom_tracker: SemanticZoomTracker,
    macro_history: LayoutHistory,
    meso_history: LayoutHistory,
    micro_history: LayoutHistory,
    last_solved: Option<SolvedCardLayout>,
}

impl CanvasCard {
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        rect: WorldRect,
        status: CardStatus,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            rect: WorldRect::new(
                rect.x,
                rect.y,
                rect.w.max(MIN_CARD_WIDTH),
                rect.h.max(MIN_CARD_HEIGHT),
            ),
            status,
            badges: Vec::new(),
            metrics: Vec::new(),
            code_lines: vec![String::new()],
            shader_id: None,
            zoom_tracker: SemanticZoomTracker::new(SemanticZoomConfig::default()),
            macro_history: LayoutHistory::new(4),
            meso_history: LayoutHistory::new(16),
            micro_history: LayoutHistory::new(24),
            last_solved: None,
        }
    }

    pub fn with_zoom_config(mut self, config: SemanticZoomConfig) -> Self {
        self.zoom_tracker = SemanticZoomTracker::new(config);
        self
    }

    pub fn current_tier(&self) -> Option<SemanticTier> {
        self.zoom_tracker.current()
    }

    pub fn last_solved(&self) -> Option<&SolvedCardLayout> {
        self.last_solved.as_ref()
    }

    /// Resize card in world space while enforcing minimum card bounds.
    pub fn resize_to(&mut self, new_w: f64, new_h: f64) {
        self.rect.w = new_w.max(MIN_CARD_WIDTH);
        self.rect.h = new_h.max(MIN_CARD_HEIGHT);
    }

    /// Translate card in world space.
    pub fn translate(&mut self, dx: f64, dy: f64) {
        self.rect.x += dx;
        self.rect.y += dy;
    }

    /// Append a printable character to the end of the live code/log buffer.
    pub fn edit_insert_char(&mut self, ch: char) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
        }
        if let Some(last) = self.code_lines.last_mut() {
            last.push(ch);
        }
    }

    /// Insert a newline in the live code/log buffer.
    pub fn edit_newline(&mut self) {
        self.code_lines.push(String::new());
    }

    /// Delete the previous character (or merge empty trailing line) in the live code/log buffer.
    pub fn edit_backspace(&mut self) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
            return;
        }
        let popped_empty = {
            let last = self.code_lines.last_mut().unwrap();
            if last.pop().is_some() {
                false
            } else {
                self.code_lines.len() > 1
            }
        };
        if popped_empty {
            self.code_lines.pop();
        }
    }

    /// Synthesize the `UiTree` for `tier` (in local card coordinates matching `self.rect.w x self.rect.h`).
    pub fn build_tree_for_tier(&self, tier: SemanticTier) -> (UiTree, Vec<CardSlot>) {
        let cw = self.rect.w as f32;
        let ch = self.rect.h as f32;
        let mut nodes = Vec::new();
        let mut slots = Vec::new();

        // 0: Root card container
        nodes.push(UiNode {
            parent: None,
            role: NodeRole::Root,
            min_w: 0.0,
            min_h: 0.0,
            pref_w: cw,
            pref_h: ch,
            max_w: f32::INFINITY,
            max_h: f32::INFINITY,
            priority: 1.0,
            can_scroll: true,
        });
        slots.push(CardSlot::Root);

        match tier {
            SemanticTier::Macro => {
                // Compact overview tile: Header (Title + StatusBadge) + full-width status ShaderBanner
                let header_idx = nodes.len();
                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::Header,
                    min_w: 120.0,
                    min_h: 56.0,
                    pref_w: (cw - 24.0).max(120.0),
                    pref_h: (ch * 0.42).clamp(56.0, 96.0),
                    max_w: f32::INFINITY,
                    max_h: 120.0,
                    priority: 0.95,
                    can_scroll: false,
                });
                slots.push(CardSlot::Header);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::TextHeading,
                    min_w: 72.0,
                    min_h: 28.0,
                    pref_w: 190.0,
                    pref_h: 36.0,
                    max_w: f32::INFINITY,
                    max_h: 56.0,
                    priority: 0.95,
                    can_scroll: false,
                });
                slots.push(CardSlot::Title);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::Badge,
                    min_w: 56.0,
                    min_h: 24.0,
                    pref_w: 78.0,
                    pref_h: 28.0,
                    max_w: 112.0,
                    max_h: 36.0,
                    priority: 0.9,
                    can_scroll: false,
                });
                slots.push(CardSlot::StatusBadge);

                if self.shader_id.is_some() {
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Media,
                        min_w: 120.0,
                        min_h: 48.0,
                        pref_w: (cw - 24.0).max(120.0),
                        pref_h: (ch * 0.38).clamp(48.0, 120.0),
                        max_w: f32::INFINITY,
                        max_h: f32::INFINITY,
                        priority: 0.8,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ShaderBanner);
                }
            }
            SemanticTier::Meso => {
                // Summary card: Header (+ Title + StatusBadge + up to 1 extra badge) + optional ShaderBanner + MetricsPanel
                let header_idx = nodes.len();
                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::Header,
                    min_w: 150.0,
                    min_h: 40.0,
                    pref_w: (cw - 24.0).max(150.0),
                    pref_h: 46.0,
                    max_w: f32::INFINITY,
                    max_h: 64.0,
                    priority: 0.95,
                    can_scroll: false,
                });
                slots.push(CardSlot::Header);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::TextHeading,
                    min_w: 70.0,
                    min_h: 24.0,
                    pref_w: 160.0,
                    pref_h: 28.0,
                    max_w: f32::INFINITY,
                    max_h: 40.0,
                    priority: 0.95,
                    can_scroll: false,
                });
                slots.push(CardSlot::Title);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::Badge,
                    min_w: 56.0,
                    min_h: 22.0,
                    pref_w: 76.0,
                    pref_h: 24.0,
                    max_w: 108.0,
                    max_h: 30.0,
                    priority: 0.9,
                    can_scroll: false,
                });
                slots.push(CardSlot::StatusBadge);

                if !self.badges.is_empty() {
                    nodes.push(UiNode {
                        parent: Some(header_idx),
                        role: NodeRole::Badge,
                        min_w: 48.0,
                        min_h: 22.0,
                        pref_w: 68.0,
                        pref_h: 24.0,
                        max_w: 96.0,
                        max_h: 30.0,
                        priority: 0.7,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ExtraBadge(0));
                }

                if self.shader_id.is_some() {
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Media,
                        min_w: 120.0,
                        min_h: 28.0,
                        pref_w: (cw - 24.0).max(120.0),
                        pref_h: 36.0,
                        max_w: f32::INFINITY,
                        max_h: 52.0,
                        priority: 0.75,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ShaderBanner);
                }

                if !self.metrics.is_empty() {
                    let panel_idx = nodes.len();
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Panel,
                        min_w: 140.0,
                        min_h: 64.0,
                        pref_w: (cw - 24.0).max(140.0),
                        pref_h: 96.0,
                        max_w: f32::INFINITY,
                        max_h: f32::INFINITY,
                        priority: 0.85,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::MetricsPanel);

                    for idx in 0..self.metrics.len() {
                        nodes.push(UiNode {
                            parent: Some(panel_idx),
                            role: NodeRole::Card,
                            min_w: 68.0,
                            min_h: 48.0,
                            pref_w: 100.0,
                            pref_h: 58.0,
                            max_w: 220.0,
                            max_h: 92.0,
                            priority: 0.8,
                            can_scroll: false,
                        });
                        slots.push(CardSlot::MetricCard(idx));
                    }
                }
            }
            SemanticTier::Micro => {
                // Full workspace: Header + optional ShaderBanner + MetricsPanel + Live Code/Log Pane
                let header_idx = nodes.len();
                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::Header,
                    min_w: 150.0,
                    min_h: 42.0,
                    pref_w: (cw - 24.0).max(150.0),
                    pref_h: 48.0,
                    max_w: f32::INFINITY,
                    max_h: 64.0,
                    priority: 0.98,
                    can_scroll: false,
                });
                slots.push(CardSlot::Header);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::TextHeading,
                    min_w: 80.0,
                    min_h: 24.0,
                    pref_w: 180.0,
                    pref_h: 30.0,
                    max_w: f32::INFINITY,
                    max_h: 40.0,
                    priority: 0.96,
                    can_scroll: false,
                });
                slots.push(CardSlot::Title);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::Badge,
                    min_w: 60.0,
                    min_h: 22.0,
                    pref_w: 78.0,
                    pref_h: 24.0,
                    max_w: 112.0,
                    max_h: 30.0,
                    priority: 0.92,
                    can_scroll: false,
                });
                slots.push(CardSlot::StatusBadge);

                if !self.badges.is_empty() {
                    nodes.push(UiNode {
                        parent: Some(header_idx),
                        role: NodeRole::Badge,
                        min_w: 50.0,
                        min_h: 22.0,
                        pref_w: 72.0,
                        pref_h: 24.0,
                        max_w: 108.0,
                        max_h: 30.0,
                        priority: 0.72,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ExtraBadge(0));
                }

                if self.shader_id.is_some() {
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Media,
                        min_w: 140.0,
                        min_h: 34.0,
                        pref_w: (cw - 24.0).max(140.0),
                        pref_h: 42.0,
                        max_w: f32::INFINITY,
                        max_h: 58.0,
                        priority: 0.78,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ShaderBanner);
                }

                if !self.metrics.is_empty() {
                    let panel_idx = nodes.len();
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Panel,
                        min_w: 150.0,
                        min_h: 64.0,
                        pref_w: (cw - 24.0).max(150.0),
                        pref_h: 76.0,
                        max_w: f32::INFINITY,
                        max_h: 150.0,
                        priority: 0.85,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::MetricsPanel);

                    for idx in 0..self.metrics.len() {
                        nodes.push(UiNode {
                            parent: Some(panel_idx),
                            role: NodeRole::Card,
                            min_w: 68.0,
                            min_h: 44.0,
                            pref_w: 104.0,
                            pref_h: 54.0,
                            max_w: 220.0,
                            max_h: 82.0,
                            priority: 0.82,
                            can_scroll: false,
                        });
                        slots.push(CardSlot::MetricCard(idx));
                    }
                }

                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::TextBody,
                    min_w: 150.0,
                    min_h: 64.0,
                    pref_w: (cw - 24.0).max(150.0),
                    pref_h: 120.0,
                    max_w: f32::INFINITY,
                    max_h: f32::INFINITY,
                    priority: 0.9,
                    can_scroll: true,
                });
                slots.push(CardSlot::CodePane);
            }
        }

        let tree = UiTree::new(nodes).expect("synthesized card UiTree must be valid");
        (tree, slots)
    }

    /// Update semantic zoom tier for `camera`, solve inner layout via `drape-core`,
    /// and cache exact solved world rects for rendering and hit-testing.
    pub fn solve(
        &mut self,
        engine: &mut DrapeLayoutEngine,
        camera: &Camera2D,
    ) -> &SolvedCardLayout {
        let screen_w = self.rect.w * camera.zoom;
        let tier = self.zoom_tracker.update(screen_w);
        let (tree, slots) = self.build_tree_for_tier(tier);

        let history = match tier {
            SemanticTier::Macro => &mut self.macro_history,
            SemanticTier::Meso => &mut self.meso_history,
            SemanticTier::Micro => &mut self.micro_history,
        };
        history.resize_to(tree.len());

        let t0 = Instant::now();
        let result = engine.solve_card(&tree, self.rect.w as f32, self.rect.h as f32, Some(history));
        let solve_us = t0.elapsed().as_secs_f64() * 1_000_000.0;

        debug_assert!(
            verify_hard_invariants(&tree, &result).is_empty(),
            "drape-core violated hard invariants for card '{}'",
            self.id
        );

        let mut header_rect = WorldRect::new(self.rect.x, self.rect.y, self.rect.w, 48.0);
        let mut code_pane_rect = None;
        for (idx, &slot) in slots.iter().enumerate() {
            let wr = local_to_world(self.rect, result.rects[idx]);
            match slot {
                CardSlot::Header => header_rect = wr,
                CardSlot::CodePane => code_pane_rect = Some(wr),
                _ => {}
            }
        }

        let resize_handle_rect = WorldRect::new(
            self.rect.x + self.rect.w - RESIZE_HANDLE_SIZE,
            self.rect.y + self.rect.h - RESIZE_HANDLE_SIZE,
            RESIZE_HANDLE_SIZE,
            RESIZE_HANDLE_SIZE,
        );

        self.last_solved = Some(SolvedCardLayout {
            tier,
            tree,
            slots,
            result,
            header_rect,
            code_pane_rect,
            resize_handle_rect,
            solve_us,
        });
        self.last_solved.as_ref().unwrap()
    }

    /// Emit this card's solved layout directly into a `gesso_core::Scene`.
    pub fn emit_to_scene(
        &self,
        scene: &mut Scene,
        is_selected: bool,
        is_editing_code: bool,
    ) {
        let Some(solved) = &self.last_solved else {
            return;
        };

        let accent = self.status.accent_color();
        let border_color = if is_selected {
            Color::from_hex(0x38BDF8)
        } else if self.status == CardStatus::Fault {
            accent
        } else {
            Color::from_hex(0x334155)
        };
        let border_w = if is_selected { 2.5 } else { 1.75 };

        // Outer card shell
        scene.push_rounded_rect(
            self.rect,
            12.0,
            Color::from_hex(0x161E2E),
            border_w,
            border_color,
        );

        // Clip all inner widgets cleanly to the card's inner bounds
        let inner_clip = WorldRect::new(
            self.rect.x + 2.0,
            self.rect.y + 2.0,
            (self.rect.w - 4.0).max(1.0),
            (self.rect.h - 4.0).max(1.0),
        );
        scene.push_clip(inner_clip);

        for (idx, &slot) in solved.slots.iter().enumerate() {
            let r = local_to_world(self.rect, solved.result.rects[idx]);
            match slot {
                CardSlot::Root => {}
                CardSlot::Header => {
                    scene.push_rounded_rect(
                        r,
                        8.0,
                        Color::from_hex(0x1E293B),
                        1.0,
                        Color::from_hex(0x2A384D),
                    );
                }
                CardSlot::Title => {
                    let font_size = match solved.tier {
                        SemanticTier::Macro => 20.0,
                        SemanticTier::Meso => 15.0,
                        SemanticTier::Micro => 15.0,
                    };
                    let text_y = r.y + ((r.h - font_size) * 0.5).max(2.0);
                    scene.push_clip(r);
                    scene.push_text(
                        [r.x + 6.0, text_y],
                        &self.title,
                        FontFamily::Sans,
                        font_size,
                        Color::from_hex(0xF8FAFC),
                        None,
                    );
                    scene.pop_clip();
                }
                CardSlot::StatusBadge => {
                    scene.push_rounded_rect(
                        r,
                        r.h * 0.45,
                        Color::from_hex(0x0F172A),
                        1.2,
                        accent,
                    );
                    let dot_r = 4.0;
                    scene.push_circle(
                        [r.x + 10.0, r.y + r.h * 0.5],
                        dot_r,
                        accent,
                        0.0,
                        Color::TRANSPARENT,
                    );
                    scene.push_clip(r);
                    scene.push_text(
                        [r.x + 18.0, r.y + ((r.h - 10.0) * 0.5).max(2.0)],
                        self.status.label(),
                        FontFamily::Mono,
                        10.0,
                        Color::from_hex(0xE2E8F0),
                        None,
                    );
                    scene.pop_clip();
                }
                CardSlot::ExtraBadge(bi) => {
                    if let Some(label) = self.badges.get(bi) {
                        scene.push_rounded_rect(
                            r,
                            r.h * 0.45,
                            Color::from_hex(0x0F172A),
                            1.0,
                            Color::from_hex(0x475569),
                        );
                        scene.push_clip(r);
                        scene.push_text(
                            [r.x + 8.0, r.y + ((r.h - 10.0) * 0.5).max(2.0)],
                            label,
                            FontFamily::Mono,
                            10.0,
                            Color::from_hex(0x94A3B8),
                            None,
                        );
                        scene.pop_clip();
                    }
                }
                CardSlot::ShaderBanner => {
                    if let Some(shader_id) = self.shader_id {
                        scene.push_shader_rect(r, 8.0, shader_id, self.status.shader_params());
                        scene.push_clip(r);
                        scene.push_text(
                            [r.x + 10.0, r.y + ((r.h - 11.0) * 0.5).max(4.0)],
                            &self.subtitle,
                            FontFamily::Mono,
                            11.0,
                            Color::from_hex(0xF8FAFC),
                            None,
                        );
                        scene.pop_clip();
                    }
                }
                CardSlot::MetricsPanel => {
                    scene.push_rounded_rect(
                        r,
                        8.0,
                        Color::from_hex(0x111827),
                        1.0,
                        Color::from_hex(0x243044),
                    );
                }
                CardSlot::MetricCard(mi) => {
                    if let Some(m) = self.metrics.get(mi) {
                        scene.push_rounded_rect(
                            r,
                            6.0,
                            Color::from_hex(0x1B2537),
                            1.0,
                            Color::from_hex(0x2E3D54),
                        );
                        scene.push_clip(r);
                        scene.push_text(
                            [r.x + 8.0, r.y + 7.0],
                            &m.label,
                            FontFamily::Mono,
                            10.0,
                            Color::from_hex(0x94A3B8),
                            None,
                        );
                        scene.push_text(
                            [r.x + 8.0, r.y + 23.0],
                            &m.value,
                            FontFamily::Mono,
                            14.0,
                            m.accent,
                            None,
                        );
                        scene.pop_clip();
                    }
                }
                CardSlot::CodePane => {
                    let pane_border = if is_editing_code {
                        Color::from_hex(0x38BDF8)
                    } else {
                        Color::from_hex(0x2A384D)
                    };
                    scene.push_rounded_rect(
                        r,
                        8.0,
                        Color::from_hex(0x0B1120),
                        if is_editing_code { 1.5 } else { 1.0 },
                        pane_border,
                    );
                    scene.push_clip(r);
                    let mut rendered = String::new();
                    for (li, line) in self.code_lines.iter().enumerate() {
                        if li > 0 {
                            rendered.push('\n');
                        }
                        let cursor = if is_editing_code && li + 1 == self.code_lines.len() {
                            "_"
                        } else {
                            ""
                        };
                        rendered.push_str(&format!("{:>2} | {}{}", li + 1, line, cursor));
                    }
                    scene.push_text(
                        [r.x + 8.0, r.y + 8.0],
                        rendered,
                        FontFamily::Mono,
                        11.5,
                        Color::from_hex(0x93C5FD),
                        None,
                    );
                    scene.pop_clip();
                }
            }
        }

        // Subtle resize grip in bottom-right corner on Meso & Micro cards
        if solved.tier != SemanticTier::Macro {
            let h = solved.resize_handle_rect;
            scene.push_rounded_rect(
                WorldRect::new(h.x + 6.0, h.y + 6.0, h.w - 10.0, h.h - 10.0),
                3.0,
                Color::from_hex(0x334155),
                1.0,
                Color::from_hex(0x64748B),
            );
        }

        scene.pop_clip();
    }

    pub fn hit_test(&self, world_pt: [f64; 2]) -> Option<CardHitZone> {
        if !rect_contains(self.rect, world_pt) {
            return None;
        }
        if let Some(solved) = &self.last_solved {
            if solved.tier != SemanticTier::Macro && rect_contains(solved.resize_handle_rect, world_pt)
            {
                return Some(CardHitZone::ResizeHandle);
            }
            if let Some(code_rect) = solved.code_pane_rect {
                if rect_contains(code_rect, world_pt) {
                    return Some(CardHitZone::CodePane);
                }
            }
            if rect_contains(solved.header_rect, world_pt) {
                return Some(CardHitZone::Header);
            }
        }
        Some(CardHitZone::Body)
    }
}

#[derive(Debug, Clone)]
pub struct CanvasEdge {
    pub from: usize,
    pub to: usize,
    pub color: Color,
    pub thickness: f64,
}

/// Multi-card spatial workspace coordinating `drape-core` layout, edges, and hit-testing.
pub struct SpatialWorkspace {
    pub cards: Vec<CanvasCard>,
    pub edges: Vec<CanvasEdge>,
    pub selected_card: Option<usize>,
    pub editing_code_card: Option<usize>,
}

impl Default for SpatialWorkspace {
    fn default() -> Self {
        Self::new()
    }
}

impl SpatialWorkspace {
    pub fn new() -> Self {
        Self {
            cards: Vec::new(),
            edges: Vec::new(),
            selected_card: None,
            editing_code_card: None,
        }
    }

    /// Solve all cards via `drape-core` and emit the entire spatial canvas into `scene`.
    /// Returns total CPU layout time across all cards in microseconds.
    pub fn solve_and_emit(
        &mut self,
        engine: &mut DrapeLayoutEngine,
        camera: &Camera2D,
        scene: &mut Scene,
    ) -> f64 {
        let total_us = self.solve_all(engine, camera);
        self.emit_cached(scene);
        total_us
    }

    /// Re-solve `drape-core` layouts for all cards and return total solve time in microseconds.
    pub fn solve_all(&mut self, engine: &mut DrapeLayoutEngine, camera: &Camera2D) -> f64 {
        let mut total_us = 0.0;
        for card in &mut self.cards {
            let solved = card.solve(engine, camera);
            total_us += solved.solve_us;
        }
        total_us
    }

    /// Emit already-solved card layouts and edges into `scene` without re-running `drape-core`.
    pub fn emit_cached(&self, scene: &mut Scene) {
        // Draw Bezier graph edges behind cards (with endpoint port dots)
        for edge in &self.edges {
            let (Some(src), Some(dst)) = (self.cards.get(edge.from), self.cards.get(edge.to))
            else {
                continue;
            };
            let p0 = [src.rect.x + src.rect.w, src.rect.y + src.rect.h * 0.5];
            let p3 = [dst.rect.x, dst.rect.y + dst.rect.h * 0.5];
            let dx = (p3[0] - p0[0]).abs().max(90.0) * 0.45;
            let p1 = [p0[0] + dx, p0[1]];
            let p2 = [p3[0] - dx, p3[1]];
            scene.push_cubic_bezier(p0, p1, p2, p3, edge.thickness, edge.color);
            scene.push_circle(p0, 4.5, edge.color, 1.5, Color::from_hex(0x0F172A));
            scene.push_circle(p3, 4.5, edge.color, 1.5, Color::from_hex(0x0F172A));
        }

        // Draw cards in z-order
        for (idx, card) in self.cards.iter().enumerate() {
            card.emit_to_scene(
                scene,
                self.selected_card == Some(idx),
                self.editing_code_card == Some(idx),
            );
        }
    }

    /// Hit-test cards in reverse z-order (front-most card wins).
    pub fn hit_test(&self, world_pt: [f64; 2]) -> Option<CardHit> {
        for (idx, card) in self.cards.iter().enumerate().rev() {
            if let Some(zone) = card.hit_test(world_pt) {
                return Some(CardHit {
                    card_index: idx,
                    zone,
                });
            }
        }
        None
    }

    /// Build a realistic 3-node Taut-inspired demo canvas for interactive and headless tests.
    pub fn demo_taut_workspace(status_shader: Option<ShaderId>) -> Self {
        let mut ws = Self::new();

        let mut c0 = CanvasCard::new(
            "source",
            "taut::source",
            "reactor lvl 0 · landlock baseline",
            WorldRect::new(-610.0, -155.0, 380.0, 310.0),
            CardStatus::Running,
        );
        c0.badges = vec!["pid 4821".into(), "root".into()];
        c0.metrics = vec![
            CardMetric::new("CPU", "1.4 ms", Color::from_hex(0x38BDF8)),
            CardMetric::new("MEM", "12.8 MB", Color::from_hex(0x22C55E)),
            CardMetric::new("LEASES", "2 active", Color::from_hex(0xF59E0B)),
        ];
        c0.code_lines = vec![
            "pull_granted -> transform".into(),
            "react(t=10, m=0) x=42".into(),
            "checkpoint saved #18".into(),
        ];
        c0.shader_id = status_shader;

        let mut c1 = CanvasCard::new(
            "transform",
            "taut::transform",
            "reactor lvl 1 · seccomp pure",
            WorldRect::new(-170.0, -170.0, 400.0, 340.0),
            CardStatus::Running,
        );
        c1.badges = vec!["pid 4829".into(), "pure".into()];
        c1.metrics = vec![
            CardMetric::new("CPU", "0.8 ms", Color::from_hex(0x38BDF8)),
            CardMetric::new("MEM", "8.2 MB", Color::from_hex(0x22C55E)),
            CardMetric::new("TX", "idle", Color::from_hex(0xA78BFA)),
        ];
        c1.code_lines = vec![
            "fn react(x: i64) -> i64 {".into(),
            "    x * 2 + 1 // click to edit".into(),
            "}".into(),
        ];
        c1.shader_id = status_shader;

        let mut c2 = CanvasCard::new(
            "sink",
            "taut::sink",
            "reactor lvl 2 · cgroup.freeze",
            WorldRect::new(290.0, -155.0, 380.0, 310.0),
            CardStatus::Frozen,
        );
        c2.badges = vec!["pid 4834".into(), "frozen".into()];
        c2.metrics = vec![
            CardMetric::new("CPU", "0.0 ms", Color::from_hex(0x94A3B8)),
            CardMetric::new("MEM", "6.1 MB", Color::from_hex(0x38BDF8)),
            CardMetric::new("SNAPS", "4 dedup", Color::from_hex(0x34D399)),
        ];
        c2.code_lines = vec![
            "[quiesce] cooldown 250ms".into(),
            "[freeze] cgroup.freeze = 1".into(),
        ];
        c2.shader_id = status_shader;

        ws.cards = vec![c0, c1, c2];
        ws.edges = vec![
            CanvasEdge {
                from: 0,
                to: 1,
                color: Color::from_hex(0xF59E0B),
                thickness: 3.5,
            },
            CanvasEdge {
                from: 1,
                to: 2,
                color: Color::from_hex(0x38BDF8),
                thickness: 3.5,
            },
        ];
        ws
    }
}

/// Built-in animated status WGSL snippet compatible with `GessoPipeline::register_shader`.
pub const STATUS_SHADER_WGSL: &str = r#"
fn gesso_fragment(uv: vec2<f32>, _local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let speed = u.params.w;
    let wave = 0.5 + 0.5 * sin(uv.x * 6.28318 * 1.5 - u.time * 2.2 * speed);
    let base = vec3<f32>(0.07, 0.11, 0.19);
    let accent = u.params.xyz;
    let glow = (0.28 + 0.34 * wave) * (1.0 - 0.35 * uv.y);
    return vec4<f32>(mix(base, accent, glow), 1.0);
}
"#;

#[inline]
fn local_to_world(card: WorldRect, r: LayoutRect) -> WorldRect {
    WorldRect::new(card.x + r.x as f64, card.y + r.y as f64, r.w as f64, r.h as f64)
}

#[inline]
fn rect_contains(r: WorldRect, p: [f64; 2]) -> bool {
    p[0] >= r.x && p[0] <= r.x + r.w && p[1] >= r.y && p[1] <= r.y + r.h
}
