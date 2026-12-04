//! Canvas-scale spatial editing primitives (`SPEC-017` / `WRK-019`):
//! - Labeled card group frames (`CardGroup`) with semantic-zoom header presentation
//! - Deterministic `f64` edge & center alignment snapping (`compute_snap_for_rect`, `SnapGuide`)
//! - Marquee selection box & multi-selection bounding-box rendering in the unified render pass.

use std::collections::HashSet;

use gesso_core::{Color, FontFamily, Scene, WorldRect};

use crate::card::CanvasCard;

/// Default screen-pixel snap capture threshold (`8 px / camera.zoom` in world units).
pub const SNAP_THRESHOLD_PX: f64 = 8.0;
/// Default world-unit padding around member cards inside a `CardGroup` frame.
pub const GROUP_DEFAULT_PADDING: f64 = 24.0;
/// Height of a `CardGroup`'s interactive top header bar in world units.
pub const GROUP_HEADER_HEIGHT: f64 = 34.0;
/// Camera zoom threshold below which `CardGroup` switches to high-contrast Macro cluster labels.
pub const GROUP_MACRO_ZOOM_THRESHOLD: f64 = 0.55;

/// Palette of clean dark-theme accents cycled for newly created card groups.
pub const GROUP_ACCENT_PALETTE: [u32; 5] = [
    0x38BDF8, // sky
    0x22C55E, // emerald
    0xA855F7, // purple
    0xF59E0B, // amber
    0xEC4899, // pink
];

/// A labeled spatial cluster frame enclosing a set of cards by stable `CanvasCard::id`.
#[derive(Debug, Clone, PartialEq)]
pub struct CardGroup {
    pub id: String,
    pub title: String,
    pub accent: Color,
    pub card_ids: Vec<String>,
    pub padding: f64,
}

impl CardGroup {
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        accent: Color,
        card_ids: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            accent,
            card_ids,
            padding: GROUP_DEFAULT_PADDING,
        }
    }

    /// Compute `(bounds, present_member_count)` in `O(N)` time using a hash set of member IDs.
    pub fn compute_bounds_and_count(&self, cards: &[CanvasCard]) -> Option<(WorldRect, usize)> {
        if self.card_ids.is_empty() || cards.is_empty() {
            return None;
        }
        let members: HashSet<&str> = self.card_ids.iter().map(String::as_str).collect();
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut count = 0usize;

        for c in cards {
            if members.contains(c.id.as_str()) {
                min_x = min_x.min(c.rect.x);
                min_y = min_y.min(c.rect.y);
                max_x = max_x.max(c.rect.right());
                max_y = max_y.max(c.rect.bottom());
                count += 1;
            }
        }
        if count == 0 {
            return None;
        }
        let pad = self.padding.max(8.0);
        Some((
            WorldRect::new(
                min_x - pad,
                min_y - pad - GROUP_HEADER_HEIGHT,
                (max_x - min_x) + pad * 2.0,
                (max_y - min_y) + pad * 2.0 + GROUP_HEADER_HEIGHT,
            ),
            count,
        ))
    }

    /// Compute the fitted world-space frame enclosing all present member cards plus header padding.
    pub fn compute_bounds(&self, cards: &[CanvasCard]) -> Option<WorldRect> {
        self.compute_bounds_and_count(cards).map(|(b, _)| b)
    }

    /// Count how many cards currently present in `cards` belong to this group.
    pub fn present_member_count(&self, cards: &[CanvasCard]) -> usize {
        if self.card_ids.is_empty() || cards.is_empty() {
            return 0;
        }
        let members: HashSet<&str> = self.card_ids.iter().map(String::as_str).collect();
        cards.iter().filter(|c| members.contains(c.id.as_str())).count()
    }

    /// Interactive draggable header strip along the top edge of `bounds`.
    pub fn header_rect(bounds: WorldRect) -> WorldRect {
        WorldRect::new(bounds.x, bounds.y, bounds.w, GROUP_HEADER_HEIGHT + 8.0)
    }

    /// Emit this group frame behind cards/edges inside `GessoPipeline`'s single render pass,
    /// adapting label prominence across `Macro` vs `Meso`/`Micro` zoom.
    pub fn emit_to_scene(
        &self,
        cards: &[CanvasCard],
        camera_zoom: f64,
        highlighted: bool,
        scene: &mut Scene,
    ) {
        let Some((bounds, member_count)) = self.compute_bounds_and_count(cards) else {
            return;
        };
        self.emit_with_bounds(bounds, member_count, camera_zoom, highlighted, scene);
    }

    /// Emit this group frame using precomputed `(bounds, member_count)` (zero redundant scans).
    pub fn emit_with_bounds(
        &self,
        bounds: WorldRect,
        member_count: usize,
        camera_zoom: f64,
        highlighted: bool,
        scene: &mut Scene,
    ) {
        let z = camera_zoom.max(0.05);
        let is_macro = z < GROUP_MACRO_ZOOM_THRESHOLD;

        let fill_alpha = if is_macro {
            if highlighted { 46 } else { 32 }
        } else if highlighted {
            30
        } else {
            18
        };
        let border_alpha = if highlighted {
            230
        } else if is_macro {
            185
        } else {
            125
        };
        let border_w = ((if highlighted { 2.2 } else { 1.5 }) / z.min(1.0)).clamp(1.2, 4.5);

        scene.push_rounded_rect(
            bounds,
            16.0,
            self.accent.with_alpha(fill_alpha),
            border_w,
            self.accent.with_alpha(border_alpha),
        );

        let badge_text = if member_count == 1 {
            format!("{} · 1 card", self.title)
        } else {
            format!("{} · {} cards", self.title, member_count)
        };

        if is_macro {
            // High-contrast scaled cluster header readable at Macro overview zoom
            let inv_scale = (1.0 / z.clamp(0.22, GROUP_MACRO_ZOOM_THRESHOLD)).min(2.8);
            let font_sz = (11.5 * inv_scale).clamp(12.5, 30.0);
            let pill_h = (font_sz * 1.65).min(bounds.h * 0.45);
            let pill_w = ((badge_text.chars().count() as f64 * font_sz * 0.64) + 24.0)
                .min((bounds.w - 16.0).max(80.0));
            let pill_rect = WorldRect::new(bounds.x + 8.0, bounds.y + 8.0, pill_w, pill_h);
            scene.push_rounded_rect(
                pill_rect,
                8.0,
                Color::rgba(15, 23, 42, 235),
                (1.4 * inv_scale).min(3.5),
                self.accent.with_alpha(220),
            );
            scene.push_clip(pill_rect);
            scene.push_text(
                [pill_rect.x + 10.0, pill_rect.y + (pill_h - font_sz) * 0.42],
                badge_text,
                FontFamily::Mono,
                font_sz,
                self.accent,
                None,
            );
            scene.pop_clip();
        } else {
            // Refined top-left cluster label pill in Meso / Micro zoom
            let font_sz = 12.0;
            let pill_h = 24.0;
            let pill_w = ((badge_text.chars().count() as f64 * 7.4) + 22.0)
                .min((bounds.w - 20.0).max(80.0));
            let pill_rect = WorldRect::new(bounds.x + 10.0, bounds.y + 8.0, pill_w, pill_h);
            scene.push_rounded_rect(
                pill_rect,
                6.0,
                Color::rgba(15, 23, 42, 220),
                1.1,
                self.accent.with_alpha(180),
            );
            scene.push_clip(pill_rect);
            scene.push_text(
                [pill_rect.x + 10.0, pill_rect.y + 5.5],
                badge_text,
                FontFamily::Mono,
                font_sz,
                self.accent,
                None,
            );
            scene.pop_clip();
        }
    }
}

/// Axis of an active alignment snap guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapAxis {
    Vertical,
    Horizontal,
}

/// Whether the guide aligns card edges or card centers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapKind {
    Edge,
    Center,
}

/// One active visual alignment guide emitted while dragging cards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapGuide {
    pub axis: SnapAxis,
    pub coord: f64,
    pub span_start: f64,
    pub span_end: f64,
    pub kind: SnapKind,
}

/// Result of snapping a moving rectangle against static peer rectangles.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SnapResult {
    pub dx: f64,
    pub dy: f64,
    pub guides: Vec<SnapGuide>,
}

/// Deterministic `f64` edge & center snap solver.
///
/// Computes the smallest horizontal (`dx`) and vertical (`dy`) snap offsets within
/// `threshold_world` aligning `candidate` against any rectangle in `peers`, and
/// returns the corresponding visual `SnapGuide` spans.
pub fn compute_snap_for_rect(
    candidate: WorldRect,
    peers: &[WorldRect],
    threshold_world: f64,
) -> SnapResult {
    if peers.is_empty() || !threshold_world.is_finite() || threshold_world <= 0.0 {
        return SnapResult::default();
    }

    let c_left = candidate.x;
    let c_right = candidate.right();
    let c_cx = candidate.x + candidate.w * 0.5;
    let c_top = candidate.y;
    let c_bottom = candidate.bottom();
    let c_cy = candidate.y + candidate.h * 0.5;

    // Best X snap: (abs_dist, signed_dx, guide_x, kind, span_y0, span_y1)
    let mut best_x: Option<(f64, f64, f64, SnapKind, f64, f64)> = None;
    // Best Y snap: (abs_dist, signed_dy, guide_y, kind, span_x0, span_x1)
    let mut best_y: Option<(f64, f64, f64, SnapKind, f64, f64)> = None;

    for peer in peers {
        let p_left = peer.x;
        let p_right = peer.right();
        let p_cx = peer.x + peer.w * 0.5;
        let p_top = peer.y;
        let p_bottom = peer.bottom();
        let p_cy = peer.y + peer.h * 0.5;

        let x_pairs = [
            (p_left - c_left, p_left, SnapKind::Edge),
            (p_right - c_right, p_right, SnapKind::Edge),
            (p_left - c_right, p_left, SnapKind::Edge),
            (p_right - c_left, p_right, SnapKind::Edge),
            (p_cx - c_cx, p_cx, SnapKind::Center),
        ];
        for (dx, gx, kind) in x_pairs {
            let d = dx.abs();
            if d <= threshold_world {
                let better = best_x.is_none_or(|b| d < b.0 - 1e-9);
                if better {
                    let y0 = c_top.min(p_top);
                    let y1 = c_bottom.max(p_bottom);
                    best_x = Some((d, dx, gx, kind, y0, y1));
                }
            }
        }

        let y_pairs = [
            (p_top - c_top, p_top, SnapKind::Edge),
            (p_bottom - c_bottom, p_bottom, SnapKind::Edge),
            (p_top - c_bottom, p_top, SnapKind::Edge),
            (p_bottom - c_top, p_bottom, SnapKind::Edge),
            (p_cy - c_cy, p_cy, SnapKind::Center),
        ];
        for (dy, gy, kind) in y_pairs {
            let d = dy.abs();
            if d <= threshold_world {
                let better = best_y.is_none_or(|b| d < b.0 - 1e-9);
                if better {
                    let x0 = c_left.min(p_left);
                    let x1 = c_right.max(p_right);
                    best_y = Some((d, dy, gy, kind, x0, x1));
                }
            }
        }
    }

    let mut out = SnapResult::default();
    let overshoot = 18.0;
    if let Some((_, dx, gx, kind, y0, y1)) = best_x {
        out.dx = dx;
        let adj_y0 = (y0 + best_y.map_or(0.0, |b| b.1).min(0.0)) - overshoot;
        let adj_y1 = (y1 + best_y.map_or(0.0, |b| b.1).max(0.0)) + overshoot;
        out.guides.push(SnapGuide {
            axis: SnapAxis::Vertical,
            coord: gx,
            span_start: adj_y0,
            span_end: adj_y1,
            kind,
        });
    }
    if let Some((_, dy, gy, kind, x0, x1)) = best_y {
        out.dy = dy;
        let adj_x0 = (x0 + out.dx.min(0.0)) - overshoot;
        let adj_x1 = (x1 + out.dx.max(0.0)) + overshoot;
        out.guides.push(SnapGuide {
            axis: SnapAxis::Horizontal,
            coord: gy,
            span_start: adj_x0,
            span_end: adj_x1,
            kind,
        });
    }
    out
}

/// Emit crisp dashed alignment guide lines into `scene` inside the unified render pass.
pub fn emit_snap_guides(scene: &mut Scene, guides: &[SnapGuide], camera_zoom: f64) {
    if guides.is_empty() {
        return;
    }
    let inv_z = 1.0 / camera_zoom.max(0.08);
    let thickness = (1.6 * inv_z).clamp(1.0, 4.0);
    let dash = vec![7.0 * inv_z, 5.0 * inv_z];
    let dot_r = (3.2 * inv_z).clamp(2.2, 6.0);

    for g in guides {
        let color = match g.kind {
            SnapKind::Edge => Color::from_hex(0xF472B6),   // vibrant pink-magenta for edge snap
            SnapKind::Center => Color::from_hex(0x38BDF8), // sky cyan for center-axis snap
        };
        let (p0, p1) = match g.axis {
            SnapAxis::Vertical => ([g.coord, g.span_start], [g.coord, g.span_end]),
            SnapAxis::Horizontal => ([g.span_start, g.coord], [g.span_end, g.coord]),
        };
        scene.push_polyline(vec![p0, p1], thickness, color, dash.clone());
        scene.push_circle(p0, dot_r, color, 0.0, Color::TRANSPARENT);
        scene.push_circle(p1, dot_r, color, 0.0, Color::TRANSPARENT);
    }
}

/// Construct a normalized positive-size `WorldRect` from two arbitrary drag endpoints.
pub fn rect_from_drag_points(a: [f64; 2], b: [f64; 2]) -> WorldRect {
    let x0 = a[0].min(b[0]);
    let y0 = a[1].min(b[1]);
    let x1 = a[0].max(b[0]);
    let y1 = a[1].max(b[1]);
    WorldRect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

/// Exact axis-aligned `WorldRect` intersection test.
#[inline]
pub fn rect_intersects(a: WorldRect, b: WorldRect) -> bool {
    a.x <= b.right() && a.right() >= b.x && a.y <= b.bottom() && a.bottom() >= b.y
}

/// Emit a translucent cyan drag-marquee selection rectangle into `scene`.
pub fn emit_marquee(scene: &mut Scene, rect: WorldRect, camera_zoom: f64) {
    if rect.w < 1e-3 && rect.h < 1e-3 {
        return;
    }
    let inv_z = 1.0 / camera_zoom.max(0.08);
    scene.push_rounded_rect(
        rect,
        (4.0 * inv_z).min(8.0),
        Color::rgba(56, 189, 248, 36),
        (1.5 * inv_z).clamp(1.0, 3.5),
        Color::from_hex(0x38BDF8),
    );
}

/// Emit a subtle dashed outline around a multi-card selection (`count >= 2`) plus a count pill.
pub fn emit_multi_selection_bounds(
    scene: &mut Scene,
    bounds: WorldRect,
    count: usize,
    camera_zoom: f64,
) {
    if count < 2 {
        return;
    }
    let inv_z = 1.0 / camera_zoom.max(0.08);
    let pad = 8.0;
    let r = WorldRect::new(
        bounds.x - pad,
        bounds.y - pad,
        bounds.w + pad * 2.0,
        bounds.h + pad * 2.0,
    );
    let pts = vec![
        [r.x, r.y],
        [r.right(), r.y],
        [r.right(), r.bottom()],
        [r.x, r.bottom()],
        [r.x, r.y],
    ];
    scene.push_polyline(
        pts,
        (1.4 * inv_z).clamp(1.0, 3.0),
        Color::rgba(56, 189, 248, 175),
        vec![6.0 * inv_z, 5.0 * inv_z],
    );

    // Anchor multi-selection count pill at bottom-right so it never covers top-left CardGroup headers
    let badge = format!("{count} selected");
    let font_sz = (11.0 * inv_z).clamp(10.5, 22.0);
    let pill_h = font_sz * 1.65;
    let pill_w = badge.chars().count() as f64 * font_sz * 0.64 + 16.0 * inv_z.min(1.5);
    let pill_rect = WorldRect::new(
        (r.right() - pill_w).max(r.x),
        r.bottom() + 4.0 * inv_z.min(1.5),
        pill_w,
        pill_h,
    );
    scene.push_rounded_rect(
        pill_rect,
        5.0 * inv_z.min(1.5),
        Color::rgba(2, 132, 199, 230),
        0.0,
        Color::TRANSPARENT,
    );
    scene.push_text(
        [pill_rect.x + 7.0 * inv_z.min(1.5), pill_rect.y + (pill_h - font_sz) * 0.42],
        badge,
        FontFamily::Mono,
        font_sz,
        Color::from_hex(0xF8FAFC),
        None,
    );
}
