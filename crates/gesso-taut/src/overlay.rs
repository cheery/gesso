//! Governance overlays (ANDON halt banner, Kanban review card, WATCH ticker) and
//! animated active-pull Bezier pulses rendered inside Gesso's single `wgpu::RenderPass`.

use gesso_core::{Camera2D, Color, FontFamily, Scene, Viewport, WorldRect, eval_cubic};
use gesso_layout::SpatialWorkspace;
use gesso_window::hud_bar_screen_rect;

use crate::mapper::EdgeMeta;
use crate::protocol::TautSnapshot;

/// Screen-space geometry `[x, y, w, h]` for all Taut auxiliary overlay panels at a given `ui_scale`.
#[derive(Debug, Clone, Copy)]
pub struct OverlayScreenLayout {
    pub hud: [f64; 4],
    pub andon: [f64; 4],
    pub watch: [f64; 4],
    pub review: [f64; 4],
}

/// Compute non-overlapping screen-space rectangles for all auxiliary overlays scaled by `ui_scale`.
pub fn compute_overlay_layout(vp: Viewport, ui_scale: f64) -> OverlayScreenLayout {
    let s = ui_scale.clamp(0.75, 3.5);
    let margin = 10.0 * s;
    let gap = 10.0 * s;
    let hud = hud_bar_screen_rect(vp, s);

    let andon_y = hud[1] + hud[3] + gap;
    let andon_w = (vp.width as f64 - margin * 2.0).max(240.0);
    let andon_h = 64.0 * s;
    let andon = [margin, andon_y, andon_w, andon_h];

    // Partition bottom row so WATCH (left) and REVIEW (right) never collide at any scale.
    let usable_bottom_w = (vp.width as f64 - margin * 2.0 - gap).max(200.0);
    let max_watch_w = usable_bottom_w * 0.47;
    let max_review_w = usable_bottom_w * 0.52;

    let watch_w = (460.0 * s).min(max_watch_w).max(120.0);
    let watch_h = (112.0 * s).min((vp.height as f64) * 0.36);
    let watch_y = (vp.height as f64 - watch_h - margin).max(andon_y + gap);
    let watch = [margin, watch_y, watch_w, watch_h];

    let review_w = (500.0 * s).min(max_review_w).max(120.0);
    let review_h = (144.0 * s).min((vp.height as f64) * 0.42);
    let review_x = (vp.width as f64 - review_w - margin).max(watch[0] + watch[2] + gap);
    let review_y = (vp.height as f64 - review_h - margin).max(andon_y + gap);
    let review = [review_x, review_y, review_w, review_h];

    OverlayScreenLayout {
        hud,
        andon,
        watch,
        review,
    }
}

/// Emit active pull pulse dots along Bezier edges plus HiDPI-scaled Taut governance overlays.
#[allow(clippy::too_many_arguments)]
pub fn emit_taut_overlays(
    scene: &mut Scene,
    workspace: &SpatialWorkspace,
    snapshot: &TautSnapshot,
    edges: &[EdgeMeta],
    camera: &Camera2D,
    vp: Viewport,
    time_secs: f32,
    ui_scale: f64,
) {
    // 1. Animated pulse beads travelling along active capability-pull Bezier curves
    if !snapshot.andon.halted {
        for (i, edge) in edges.iter().enumerate() {
            if !edge.active {
                continue;
            }
            let (Some(src), Some(dst)) = (
                workspace.cards.get(edge.from_idx),
                workspace.cards.get(edge.to_idx),
            ) else {
                continue;
            };
            let p0 = [src.rect.x + src.rect.w, src.rect.y + src.rect.h * 0.5];
            let p3 = [dst.rect.x, dst.rect.y + dst.rect.h * 0.5];
            let dx = (p3[0] - p0[0]).abs().max(90.0) * 0.45;
            let p1 = [p0[0] + dx, p0[1]];
            let p2 = [p3[0] - dx, p3[1]];

            let phase = ((time_secs as f64 * 0.55) + (i as f64 * 0.31)).fract();
            let pt = eval_cubic(p0, p1, p2, p3, phase);
            scene.push_circle(
                pt,
                7.0,
                Color::from_hex(0xFEF08A),
                2.0,
                Color::from_hex(0xF59E0B),
            );
        }
    }

    let s = ui_scale.clamp(0.75, 3.5);
    let inv_z = 1.0 / camera.zoom;
    let layout = compute_overlay_layout(vp, s);

    // 2. Red ANDON HALTED banner pinned below the top HUD bar
    if snapshot.andon.halted {
        let [ax, ay, aw, ah] = layout.andon;
        let tl = camera.screen_to_world([ax, ay], vp);
        let banner_rect = WorldRect::new(tl[0], tl[1], aw * inv_z, ah * inv_z);
        scene.push_rounded_rect(
            banner_rect,
            8.0 * s * inv_z,
            Color::rgba(153, 27, 27, 242),
            2.0 * s * inv_z,
            Color::from_hex(0xF87171),
        );
        let line1 = format!(
            "ANDON HALTED | source: {} | reason: {}",
            if snapshot.andon.source.is_empty() {
                "operator"
            } else {
                &snapshot.andon.source
            },
            if snapshot.andon.reason.is_empty() {
                "line stopped"
            } else {
                &snapshot.andon.reason
            }
        );
        let frozen_list = if snapshot.andon.frozen_nodes.is_empty() {
            "none".to_string()
        } else {
            snapshot.andon.frozen_nodes.join(", ")
        };
        let line2 = format!("frozen: {frozen_list} | Press '!' to ANDON_CLEAR");
        scene.push_clip(banner_rect);
        scene.push_text(
            camera.screen_to_world([ax + 14.0 * s, ay + 10.0 * s], vp),
            line1,
            FontFamily::Mono,
            18.0 * s * inv_z,
            Color::from_hex(0xFEF2F2),
            None,
        );
        scene.push_text(
            camera.screen_to_world([ax + 14.0 * s, ay + 36.0 * s], vp),
            line2,
            FontFamily::Mono,
            15.0 * s * inv_z,
            Color::from_hex(0xFECACA),
            None,
        );
        scene.pop_clip();
    }

    // 3. Bottom-right Kanban pending REVIEW card overlay
    let pending = snapshot.pending_reviews();
    if let Some(rev) = pending.first() {
        let [rx, ry, rw, rh] = layout.review;
        let tl = camera.screen_to_world([rx, ry], vp);
        let rect = WorldRect::new(tl[0], tl[1], rw * inv_z, rh * inv_z);

        scene.push_rounded_rect(
            rect,
            10.0 * s * inv_z,
            Color::rgba(17, 24, 39, 240),
            2.0 * s * inv_z,
            Color::from_hex(0xF59E0B),
        );
        scene.push_clip(rect);
        let risk = rev.risk_level.as_deref().unwrap_or("normal");
        let hdr = format!(
            "REVIEW #{} ({}) · {} · {} open",
            rev.review_id,
            rev.kind,
            risk,
            pending.len()
        );
        scene.push_text(
            camera.screen_to_world([rx + 14.0 * s, ry + 12.0 * s], vp),
            hdr,
            FontFamily::Mono,
            15.0 * s * inv_z,
            Color::from_hex(0xFCD34D),
            None,
        );
        scene.push_text(
            camera.screen_to_world([rx + 14.0 * s, ry + 38.0 * s], vp),
            &rev.summary,
            FontFamily::Sans,
            17.5 * s * inv_z,
            Color::from_hex(0xF8FAFC),
            Some((rw - 28.0 * s).max(80.0) * inv_z),
        );
        scene.push_text(
            camera.screen_to_world([rx + 14.0 * s, ry + rh - 28.0 * s], vp),
            format!("source: {} | [A] Approve  [X] Reject", rev.source),
            FontFamily::Mono,
            14.5 * s * inv_z,
            Color::from_hex(0x94A3B8),
            None,
        );
        scene.pop_clip();
    }

    // 4. Bottom-left live WATCH event ticker (up to 3 most recent events)
    if !snapshot.recent_events.is_empty() {
        let [wx, wy, ww, wh] = layout.watch;
        let tl = camera.screen_to_world([wx, wy], vp);
        let rect = WorldRect::new(tl[0], tl[1], ww * inv_z, wh * inv_z);

        scene.push_rounded_rect(
            rect,
            8.0 * s * inv_z,
            Color::rgba(15, 23, 42, 232),
            1.4 * s * inv_z,
            Color::from_hex(0x334155),
        );
        scene.push_clip(rect);
        scene.push_text(
            camera.screen_to_world([wx + 12.0 * s, wy + 10.0 * s], vp),
            "WATCH STREAM",
            FontFamily::Mono,
            14.5 * s * inv_z,
            Color::from_hex(0x38BDF8),
            None,
        );
        let start = snapshot.recent_events.len().saturating_sub(3);
        let mut lines = String::new();
        for (i, ev) in snapshot.recent_events[start..].iter().enumerate() {
            if i > 0 {
                lines.push('\n');
            }
            lines.push_str(&ev.short_line());
        }
        scene.push_text(
            camera.screen_to_world([wx + 12.0 * s, wy + 32.0 * s], vp),
            lines,
            FontFamily::Mono,
            15.0 * s * inv_z,
            Color::from_hex(0xCBD5E1),
            None,
        );
        scene.pop_clip();
    }
}
