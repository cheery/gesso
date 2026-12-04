//! Headless spatial minimap and scored card search/jump palette (`SPEC-010`).
//!
//! Emits directly into `gesso_core::Scene` in screen-pinned coordinates so both
//! overlays execute inside Gesso's single `wgpu::RenderPass` and are 100% testable
//! headlessly without any display server.

use gesso_core::{Camera2D, Color, FontFamily, Scene, Viewport, WorldRect};

use crate::card::{CanvasCard, SpatialWorkspace};

/// Placement options for the screen-pinned spatial minimap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimapPlacement {
    /// Reserved vertical space at the bottom edge (e.g. above Taut's Watch/Review row).
    pub bottom_inset_px: f64,
    /// When `true`, anchors to the bottom-left corner instead of bottom-right.
    pub align_left: bool,
    /// Optional upper bound on outer minimap width so it never collides with adjacent side drawers.
    pub max_width_px: Option<f64>,
}

impl Default for MinimapPlacement {
    fn default() -> Self {
        Self {
            bottom_inset_px: 0.0,
            align_left: false,
            max_width_px: None,
        }
    }
}

/// Aspect-preserving projection between world coordinates and the corner minimap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimapLayout {
    /// Outer panel rect in screen pixels `[x, y, w, h]`.
    pub outer_rect: [f64; 4],
    /// Recessed map plot rect in screen pixels `[x, y, w, h]`.
    pub inner_rect: [f64; 4],
    /// Padded world-space bounds mapped into `inner_rect`.
    pub world_bounds: WorldRect,
    /// Uniform world-to-minimap-pixel scale factor.
    pub scale: f64,
    /// Top-left screen X where `world_bounds.x` projects inside `inner_rect`.
    pub offset_x: f64,
    /// Top-left screen Y where `world_bounds.y` projects inside `inner_rect`.
    pub offset_y: f64,
}

impl MinimapLayout {
    /// Compute the minimap geometry and exact uniform world-to-screen mapping.
    pub fn compute(
        workspace: &SpatialWorkspace,
        camera: &Camera2D,
        viewport: Viewport,
        ui_scale: f64,
        placement: MinimapPlacement,
    ) -> Self {
        let s = ui_scale.clamp(0.75, 3.5);
        let margin = 10.0 * s;
        let vp_w = viewport.width as f64;
        let vp_h = viewport.height as f64;

        let mut map_w = (224.0 * s).min(vp_w * 0.28).max(124.0);
        if let Some(max_w) = placement.max_width_px {
            map_w = map_w.min(max_w.max(96.0));
        }
        let map_h = (146.0 * s).min(vp_h * 0.24).max(88.0);
        let header_h = (22.0 * s).min(map_h * 0.28);
        let pad = (6.0 * s).max(4.0);

        let outer_x = if placement.align_left {
            margin
        } else {
            (vp_w - map_w - margin).max(margin)
        };
        let min_y = (54.0 * s).min(vp_h * 0.25);
        let outer_y = (vp_h - map_h - margin - placement.bottom_inset_px.max(0.0)).max(min_y);
        let outer_rect = [outer_x, outer_y, map_w, map_h];

        let inner_x = outer_x + pad;
        let inner_y = outer_y + header_h + pad * 0.4;
        let inner_w = (map_w - pad * 2.0).max(24.0);
        let inner_h = (map_h - header_h - pad * 1.4).max(24.0);
        let inner_rect = [inner_x, inner_y, inner_w, inner_h];

        let vis = camera.visible_world_rect(viewport);
        let raw_bounds = match workspace.bounds() {
            Some(card_bounds) => card_bounds.union(vis),
            None => vis,
        };
        let world_pad = (raw_bounds.w.max(raw_bounds.h) * 0.10).max(48.0);
        let world_bounds = raw_bounds.expand(world_pad);

        let scale_x = inner_w / world_bounds.w.max(1.0);
        let scale_y = inner_h / world_bounds.h.max(1.0);
        let scale = scale_x.min(scale_y);

        let used_w = world_bounds.w * scale;
        let used_h = world_bounds.h * scale;
        let offset_x = inner_x + (inner_w - used_w) * 0.5;
        let offset_y = inner_y + (inner_h - used_h) * 0.5;

        Self {
            outer_rect,
            inner_rect,
            world_bounds,
            scale,
            offset_x,
            offset_y,
        }
    }

    /// Project a world-space point `(wx, wy)` into minimap screen pixels `[sx, sy]`.
    #[inline]
    pub fn world_to_screen(&self, wx: f64, wy: f64) -> [f64; 2] {
        [
            self.offset_x + (wx - self.world_bounds.x) * self.scale,
            self.offset_y + (wy - self.world_bounds.y) * self.scale,
        ]
    }

    /// Project a world-space rectangle into minimap screen pixels `[x, y, w, h]`.
    #[inline]
    pub fn world_rect_to_screen(&self, r: WorldRect) -> [f64; 4] {
        let [sx, sy] = self.world_to_screen(r.x, r.y);
        [sx, sy, r.w * self.scale, r.h * self.scale]
    }

    /// Test whether a screen-space point lies inside `outer_rect`.
    #[inline]
    pub fn contains_screen_point(&self, sx: f64, sy: f64) -> bool {
        screen_rect_contains(self.outer_rect, [sx, sy])
    }

    /// Unproject a minimap click `(sx, sy)` into world coordinates.
    /// Returns `None` if `(sx, sy)` is outside `outer_rect`.
    pub fn screen_to_world(&self, sx: f64, sy: f64) -> Option<[f64; 2]> {
        if !self.contains_screen_point(sx, sy) {
            return None;
        }
        Some(self.screen_to_world_clamped(sx, sy))
    }

    /// Unproject a screen point (e.g. while dragging inside the minimap) into world coordinates,
    /// clamping to `inner_rect` if the pointer drifts onto the minimap border.
    #[inline]
    pub fn screen_to_world_clamped(&self, sx: f64, sy: f64) -> [f64; 2] {
        let cx = sx.clamp(self.inner_rect[0], self.inner_rect[0] + self.inner_rect[2]);
        let cy = sy.clamp(self.inner_rect[1], self.inner_rect[1] + self.inner_rect[3]);
        [
            self.world_bounds.x + (cx - self.offset_x) / self.scale,
            self.world_bounds.y + (cy - self.offset_y) / self.scale,
        ]
    }
}

/// Emit the screen-pinned spatial minimap into `scene` inside the single GPU render pass.
pub fn emit_minimap(
    scene: &mut Scene,
    workspace: &SpatialWorkspace,
    camera: &Camera2D,
    viewport: Viewport,
    ui_scale: f64,
    placement: MinimapPlacement,
) -> MinimapLayout {
    let layout = MinimapLayout::compute(workspace, camera, viewport, ui_scale, placement);
    let s = ui_scale.clamp(0.75, 3.5);
    let inv_z = 1.0 / camera.zoom;

    // Outer container panel
    let outer_world = screen_to_world_rect(layout.outer_rect, camera, viewport);
    scene.push_rounded_rect(
        outer_world,
        8.0 * s * inv_z,
        Color::rgba(11, 16, 32, 232),
        (1.2 * s).max(1.0) * inv_z,
        Color::from_hex(0x334155),
    );

    // Header label ("MINIMAP" + card count)
    let [ox, oy, ow, _] = layout.outer_rect;
    let hdr_font = (10.5 * s).min(18.0);
    let hdr_y = oy + (5.5 * s).max(3.0);
    scene.push_clip(outer_world);
    scene.push_text(
        camera.screen_to_world([ox + 8.0 * s, hdr_y], viewport),
        "MINIMAP",
        FontFamily::Mono,
        hdr_font * inv_z,
        Color::from_hex(0x94A3B8),
        None,
    );
    let count_label = format!("{} cards", workspace.cards.len());
    let approx_w = (count_label.len() as f64) * hdr_font * 0.62;
    scene.push_text(
        camera.screen_to_world([ox + ow - approx_w - 8.0 * s, hdr_y], viewport),
        count_label,
        FontFamily::Mono,
        hdr_font * inv_z,
        Color::from_hex(0x64748B),
        None,
    );
    scene.pop_clip();

    // Inner recessed plot surface
    let inner_world = screen_to_world_rect(layout.inner_rect, camera, viewport);
    scene.push_rounded_rect(
        inner_world,
        5.0 * s * inv_z,
        Color::from_hex(0x090E1A),
        1.0 * inv_z,
        Color::from_hex(0x1E293B),
    );

    scene.push_clip(inner_world);

    // Edges between connected cards
    for edge in &workspace.edges {
        let (Some(src), Some(dst)) = (workspace.cards.get(edge.from), workspace.cards.get(edge.to))
        else {
            continue;
        };
        let p0_s = layout.world_to_screen(src.rect.x + src.rect.w, src.rect.y + src.rect.h * 0.5);
        let p3_s = layout.world_to_screen(dst.rect.x, dst.rect.y + dst.rect.h * 0.5);
        let dx = (p3_s[0] - p0_s[0]).abs().max(8.0 * s) * 0.45;
        let p1_s = [p0_s[0] + dx, p0_s[1]];
        let p2_s = [p3_s[0] - dx, p3_s[1]];
        scene.push_cubic_bezier(
            camera.screen_to_world(p0_s, viewport),
            camera.screen_to_world(p1_s, viewport),
            camera.screen_to_world(p2_s, viewport),
            camera.screen_to_world(p3_s, viewport),
            (1.3 * s).max(1.0) * inv_z,
            Color::rgba(edge.color.r, edge.color.g, edge.color.b, 145),
        );
    }

    // Status-colored card footprints
    for (idx, card) in workspace.cards.iter().enumerate() {
        let mut r = layout.world_rect_to_screen(card.rect);
        r[2] = r[2].max(3.5 * s);
        r[3] = r[3].max(2.5 * s);
        let accent = card.status.accent_color();
        let is_sel = workspace.selected_card == Some(idx);
        let fill = if is_sel {
            Color::rgba(56, 189, 248, 120)
        } else {
            Color::rgba(accent.r, accent.g, accent.b, 72)
        };
        let border = if is_sel {
            Color::from_hex(0x38BDF8)
        } else {
            accent
        };
        let border_w = if is_sel { 1.6 * s } else { 1.0 * s }.max(1.0);
        scene.push_rounded_rect(
            screen_to_world_rect(r, camera, viewport),
            (2.5 * s).min(r[2] * 0.3).min(r[3] * 0.3) * inv_z,
            fill,
            border_w * inv_z,
            border,
        );
    }

    // Current camera viewport indicator frame
    let vis_world = camera.visible_world_rect(viewport);
    let mut vis_screen = layout.world_rect_to_screen(vis_world);
    vis_screen[2] = vis_screen[2].max(6.0);
    vis_screen[3] = vis_screen[3].max(4.0);
    scene.push_rounded_rect(
        screen_to_world_rect(vis_screen, camera, viewport),
        2.0 * s * inv_z,
        Color::rgba(56, 189, 248, 28),
        (1.5 * s).max(1.2) * inv_z,
        Color::from_hex(0x38BDF8),
    );

    scene.pop_clip();
    layout
}

/// A scored card search result returned by `SearchPalette::filter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    pub card_index: usize,
    pub score: i32,
}

/// Interactive `/` or `Ctrl+K` card search & jump palette state.
#[derive(Debug, Clone, Default)]
pub struct SearchPalette {
    pub open: bool,
    pub query: String,
    pub selected: usize,
}

impl SearchPalette {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.selected = 0;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.selected = 0;
    }

    pub fn push_char(&mut self, ch: char, cards: &[CanvasCard]) {
        if !ch.is_control() {
            self.query.push(ch);
            let n = Self::filter(cards, &self.query).len();
            self.clamp_selection(n);
        }
    }

    pub fn backspace(&mut self, cards: &[CanvasCard]) {
        self.query.pop();
        let n = Self::filter(cards, &self.query).len();
        self.clamp_selection(n);
    }

    pub fn move_selection(&mut self, delta: isize, match_count: usize) {
        if match_count == 0 {
            self.selected = 0;
            return;
        }
        let n = match_count as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(n)) as usize;
    }

    pub fn clamp_selection(&mut self, match_count: usize) {
        if match_count == 0 {
            self.selected = 0;
        } else if self.selected >= match_count {
            self.selected = match_count - 1;
        }
    }

    /// Return the currently highlighted card index for `cards`, if any.
    pub fn selected_card_index(&self, cards: &[CanvasCard]) -> Option<usize> {
        let matches = Self::filter(cards, &self.query);
        if matches.is_empty() {
            return None;
        }
        let idx = self.selected.min(matches.len() - 1);
        Some(matches[idx].card_index)
    }

    /// Score and rank cards against `query` (case-insensitive across `id`, `title`, `subtitle`,
    /// and `badges`). Empty query returns all cards in deterministic index order.
    pub fn filter(cards: &[CanvasCard], query: &str) -> Vec<SearchMatch> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return (0..cards.len())
                .map(|card_index| SearchMatch {
                    card_index,
                    score: 0,
                })
                .collect();
        }

        let mut matches = Vec::new();
        for (card_index, card) in cards.iter().enumerate() {
            if let Some(score) = score_card(card, &q) {
                matches.push(SearchMatch { card_index, score });
            }
        }
        matches.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.card_index.cmp(&b.card_index))
        });
        matches
    }
}

fn score_card(card: &CanvasCard, q: &str) -> Option<i32> {
    let id_l = card.id.to_lowercase();
    let title_l = card.title.to_lowercase();
    let sub_l = card.subtitle.to_lowercase();

    let mut best: Option<i32> = None;
    let mut consider = |s: i32| {
        best = Some(best.map_or(s, |cur| cur.max(s)));
    };

    if id_l == q || title_l == q {
        consider(1000);
    } else {
        if id_l.starts_with(q) || title_l.starts_with(q) {
            consider(800);
        }
        if matches_segment(&id_l, q) || matches_segment(&title_l, q) {
            consider(720);
        }
        if id_l.contains(q) {
            consider(550);
        }
        if title_l.contains(q) {
            consider(520);
        }
    }

    if sub_l.contains(q) {
        consider(250);
    }
    for badge in &card.badges {
        if badge.to_lowercase().contains(q) {
            consider(200);
            break;
        }
    }
    if card.status.label().to_lowercase().contains(q) {
        consider(100);
    }

    best
}

fn matches_segment(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| matches!(c, ':' | '/' | '-' | '_' | ' ' | '.'))
        .any(|seg| !seg.is_empty() && (seg == needle || seg.starts_with(needle)))
}

/// Screen-space geometry of the centered search palette for rendering & mouse hit-testing.
#[derive(Debug, Clone)]
pub struct SearchPaletteLayout {
    pub modal_rect: [f64; 4],
    pub input_rect: [f64; 4],
    pub rows: Vec<([f64; 4], usize)>,
}

impl SearchPaletteLayout {
    pub fn hit_test_row(&self, screen_pt: [f64; 2]) -> Option<usize> {
        for &(rect, card_idx) in &self.rows {
            if screen_rect_contains(rect, screen_pt) {
                return Some(card_idx);
            }
        }
        None
    }

    pub fn contains_modal(&self, screen_pt: [f64; 2]) -> bool {
        screen_rect_contains(self.modal_rect, screen_pt)
    }
}

/// Emit the centered card search/jump palette into `scene` inside the single GPU render pass.
pub fn emit_search_palette(
    scene: &mut Scene,
    palette: &SearchPalette,
    cards: &[CanvasCard],
    camera: &Camera2D,
    viewport: Viewport,
    ui_scale: f64,
) -> SearchPaletteLayout {
    let s = ui_scale.clamp(0.75, 3.5);
    let inv_z = 1.0 / camera.zoom;
    let vp_w = viewport.width as f64;
    let vp_h = viewport.height as f64;

    let matches = SearchPalette::filter(cards, &palette.query);
    const MAX_VISIBLE: usize = 6;
    let shown = matches.len().min(MAX_VISIBLE);
    let sel = if matches.is_empty() {
        0
    } else {
        palette.selected.min(matches.len() - 1)
    };
    let scroll_start = if sel >= MAX_VISIBLE {
        sel + 1 - MAX_VISIBLE
    } else {
        0
    };
    let visible_slice = &matches[scroll_start..(scroll_start + shown).min(matches.len())];

    let modal_w = (520.0 * s).min(vp_w - 32.0 * s).max(260.0);
    let pad = 12.0 * s;
    let input_h = 34.0 * s;
    let row_h = 36.0 * s;
    let row_gap = 4.0 * s;
    let footer_h = 22.0 * s;
    let rows_count = visible_slice.len().max(1);
    let list_h = (rows_count as f64) * row_h + (rows_count.saturating_sub(1) as f64) * row_gap;
    let modal_h = (pad + input_h + 10.0 * s + list_h + 10.0 * s + footer_h + pad)
        .min(vp_h - 80.0 * s);

    let modal_x = ((vp_w - modal_w) * 0.5).max(16.0);
    let modal_y = (62.0 * s).min(vp_h * 0.18).max(46.0);
    let modal_rect = [modal_x, modal_y, modal_w, modal_h];
    let input_rect = [modal_x + pad, modal_y + pad, modal_w - pad * 2.0, input_h];

    // Elevated modal panel
    let modal_world = screen_to_world_rect(modal_rect, camera, viewport);
    scene.push_rounded_rect(
        modal_world,
        10.0 * s * inv_z,
        Color::rgba(15, 23, 42, 246),
        (1.6 * s).max(1.2) * inv_z,
        Color::from_hex(0x38BDF8),
    );

    // Search input field
    let input_world = screen_to_world_rect(input_rect, camera, viewport);
    scene.push_rounded_rect(
        input_world,
        6.0 * s * inv_z,
        Color::from_hex(0x0B1120),
        (1.2 * s).max(1.0) * inv_z,
        Color::from_hex(0x38BDF8),
    );
    let input_font = (14.0 * s).min(24.0);
    let input_text_y = input_rect[1] + ((input_rect[3] - input_font) * 0.5).max(3.0 * s);
    scene.push_clip(input_world);
    let (display_q, q_col) = if palette.query.is_empty() {
        (
            "> Jump to card... (id, title, subtitle, badge)".to_string(),
            Color::from_hex(0x64748B),
        )
    } else {
        (
            format!("> {}_", palette.query),
            Color::from_hex(0xF8FAFC),
        )
    };
    scene.push_text(
        camera.screen_to_world([input_rect[0] + 10.0 * s, input_text_y], viewport),
        display_q,
        FontFamily::Mono,
        input_font * inv_z,
        q_col,
        None,
    );
    let count_str = format!("{}/{}", matches.len(), cards.len());
    let count_font = (11.5 * s).min(19.0);
    let count_w = (count_str.len() as f64) * count_font * 0.62;
    scene.push_text(
        camera.screen_to_world(
            [
                input_rect[0] + input_rect[2] - count_w - 10.0 * s,
                input_rect[1] + ((input_rect[3] - count_font) * 0.5).max(3.0 * s),
            ],
            viewport,
        ),
        count_str,
        FontFamily::Mono,
        count_font * inv_z,
        Color::from_hex(0x94A3B8),
        None,
    );
    scene.pop_clip();

    // Matching card rows
    let mut rows_out = Vec::with_capacity(visible_slice.len());
    let list_y0 = input_rect[1] + input_rect[3] + 10.0 * s;

    if visible_slice.is_empty() {
        let empty_rect = [modal_x + pad, list_y0, modal_w - pad * 2.0, row_h];
        let empty_world = screen_to_world_rect(empty_rect, camera, viewport);
        scene.push_rounded_rect(
            empty_world,
            6.0 * s * inv_z,
            Color::rgba(30, 41, 59, 120),
            1.0 * inv_z,
            Color::from_hex(0x1E293B),
        );
        let msg_font = (12.5 * s).min(20.0);
        scene.push_clip(empty_world);
        scene.push_text(
            camera.screen_to_world(
                [
                    empty_rect[0] + 12.0 * s,
                    empty_rect[1] + ((empty_rect[3] - msg_font) * 0.5).max(3.0 * s),
                ],
                viewport,
            ),
            "No matching cards",
            FontFamily::Mono,
            msg_font * inv_z,
            Color::from_hex(0x94A3B8),
            None,
        );
        scene.pop_clip();
    } else {
        for (vi, m) in visible_slice.iter().enumerate() {
            let abs_idx = scroll_start + vi;
            let is_sel = abs_idx == sel;
            let ry = list_y0 + (vi as f64) * (row_h + row_gap);
            if ry + row_h > modal_y + modal_h - footer_h {
                break;
            }
            let row_rect = [modal_x + pad, ry, modal_w - pad * 2.0, row_h];
            rows_out.push((row_rect, m.card_index));

            let card = &cards[m.card_index];
            let accent = card.status.accent_color();
            let row_world = screen_to_world_rect(row_rect, camera, viewport);
            scene.push_rounded_rect(
                row_world,
                6.0 * s * inv_z,
                if is_sel {
                    Color::rgba(30, 58, 95, 235)
                } else {
                    Color::rgba(20, 30, 48, 210)
                },
                (if is_sel { 1.4 * s } else { 1.0 }).max(1.0) * inv_z,
                if is_sel {
                    Color::from_hex(0x38BDF8)
                } else {
                    Color::from_hex(0x263449)
                },
            );

            scene.push_clip(row_world);

            // Status dot
            let dot_x = row_rect[0] + 14.0 * s;
            let dot_y = row_rect[1] + row_rect[3] * 0.5;
            scene.push_circle(
                camera.screen_to_world([dot_x, dot_y], viewport),
                4.2 * s * inv_z,
                accent,
                0.0,
                Color::TRANSPARENT,
            );

            // Status pill on the right
            let status_txt = card.status.label();
            let pill_font = (10.5 * s).min(17.0);
            let pill_w = (status_txt.len() as f64) * pill_font * 0.64 + 14.0 * s;
            let pill_h = (20.0 * s).min(row_rect[3] - 8.0 * s);
            let pill_rect = [
                row_rect[0] + row_rect[2] - pill_w - 8.0 * s,
                row_rect[1] + (row_rect[3] - pill_h) * 0.5,
                pill_w,
                pill_h,
            ];
            scene.push_rounded_rect(
                screen_to_world_rect(pill_rect, camera, viewport),
                (pill_h * 0.45) * inv_z,
                Color::rgba(accent.r, accent.g, accent.b, 38),
                1.0 * inv_z,
                accent,
            );
            scene.push_text(
                camera.screen_to_world(
                    [
                        pill_rect[0] + 7.0 * s,
                        pill_rect[1] + ((pill_rect[3] - pill_font) * 0.5).max(2.0 * s),
                    ],
                    viewport,
                ),
                status_txt,
                FontFamily::Mono,
                pill_font * inv_z,
                Color::from_hex(0xE2E8F0),
                None,
            );

            // Title + subtitle on the left (clipped before status pill)
            let text_x = row_rect[0] + 26.0 * s;
            let title_font = (13.0 * s).min(20.0);
            let sub_font = (10.5 * s).min(16.0);
            let max_text_w = (pill_rect[0] - text_x - 8.0 * s).max(40.0);
            let title_chars = (max_text_w / (title_font * 0.60)).floor().max(6.0) as usize;
            let sub_chars = (max_text_w / (sub_font * 0.60)).floor().max(8.0) as usize;

            let title_display = if card.id == card.title {
                truncate_ellipsis(&card.title, title_chars)
            } else {
                truncate_ellipsis(&format!("{}  [{}]", card.title, card.id), title_chars)
            };
            scene.push_text(
                camera.screen_to_world([text_x, row_rect[1] + 4.0 * s], viewport),
                title_display,
                FontFamily::Sans,
                title_font * inv_z,
                Color::from_hex(0xF8FAFC),
                None,
            );
            scene.push_text(
                camera.screen_to_world([text_x, row_rect[1] + row_rect[3] * 0.54], viewport),
                truncate_ellipsis(&card.subtitle, sub_chars),
                FontFamily::Mono,
                sub_font * inv_z,
                Color::from_hex(0x94A3B8),
                None,
            );

            scene.pop_clip();
        }
    }

    // Footer shortcut hints
    let footer_font = (10.5 * s).min(17.0);
    let footer_y = modal_y + modal_h - pad - footer_h + (footer_h - footer_font) * 0.5;
    scene.push_clip(modal_world);
    scene.push_text(
        camera.screen_to_world([modal_x + pad, footer_y], viewport),
        "Up/Down select  |  Enter jump to Micro  |  Esc close",
        FontFamily::Mono,
        footer_font * inv_z,
        Color::from_hex(0x64748B),
        None,
    );
    scene.pop_clip();

    SearchPaletteLayout {
        modal_rect,
        input_rect,
        rows: rows_out,
    }
}

fn screen_to_world_rect(r: [f64; 4], camera: &Camera2D, vp: Viewport) -> WorldRect {
    let inv_z = 1.0 / camera.zoom;
    let tl = camera.screen_to_world([r[0], r[1]], vp);
    WorldRect::new(tl[0], tl[1], r[2] * inv_z, r[3] * inv_z)
}

fn screen_rect_contains(r: [f64; 4], pt: [f64; 2]) -> bool {
    pt[0] >= r[0] && pt[0] <= r[0] + r[2] && pt[1] >= r[1] && pt[1] <= r[1] + r[3]
}

fn truncate_ellipsis(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars <= 3 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}
