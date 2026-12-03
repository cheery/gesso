//! Governance overlays (ANDON halt banner, Kanban review card, WATCH ticker) and
//! animated active-pull Bezier pulses rendered inside Gesso's single `wgpu::RenderPass`.

use gesso_core::{Camera2D, Color, FontFamily, Scene, Viewport, WorldRect, eval_cubic};
use gesso_layout::SpatialWorkspace;

use crate::mapper::EdgeMeta;
use crate::protocol::TautSnapshot;

/// Emit active pull pulse dots along Bezier edges plus screen-pinned Taut governance overlays.
pub fn emit_taut_overlays(
    scene: &mut Scene,
    workspace: &SpatialWorkspace,
    snapshot: &TautSnapshot,
    edges: &[EdgeMeta],
    camera: &Camera2D,
    vp: Viewport,
    time_secs: f32,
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

    let inv_z = 1.0 / camera.zoom;

    // 2. Red ANDON HALTED banner pinned below the top HUD bar
    if snapshot.andon.halted {
        let banner_w = (vp.width as f64 - 24.0).max(260.0);
        let banner_h = 46.0;
        let tl = camera.screen_to_world([12.0, 50.0], vp);
        let banner_rect = WorldRect::new(tl[0], tl[1], banner_w * inv_z, banner_h * inv_z);
        scene.push_rounded_rect(
            banner_rect,
            8.0 * inv_z,
            Color::rgba(153, 27, 27, 240),
            2.0 * inv_z,
            Color::from_hex(0xF87171),
        );
        let line1 = format!(
            "ANDON HALTED  |  source: {}  |  reason: {}",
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
        let line2 = format!("frozen_nodes: {frozen_list}   |   Press '!' to ANDON_CLEAR");
        scene.push_clip(banner_rect);
        scene.push_text(
            camera.screen_to_world([26.0, 57.0], vp),
            line1,
            FontFamily::Mono,
            13.0 * inv_z,
            Color::from_hex(0xFEF2F2),
            None,
        );
        scene.push_text(
            camera.screen_to_world([26.0, 75.0], vp),
            line2,
            FontFamily::Mono,
            11.0 * inv_z,
            Color::from_hex(0xFECACA),
            None,
        );
        scene.pop_clip();
    }

    // 3. Bottom-right Kanban pending REVIEW card overlay
    let pending = snapshot.pending_reviews();
    if let Some(rev) = pending.first() {
        let card_w = 416.0f64.min(vp.width as f64 - 24.0);
        let card_h = 104.0;
        let sx = (vp.width as f64 - card_w - 14.0).max(12.0);
        let sy = (vp.height as f64 - card_h - 14.0).max(60.0);
        let tl = camera.screen_to_world([sx, sy], vp);
        let rect = WorldRect::new(tl[0], tl[1], card_w * inv_z, card_h * inv_z);

        scene.push_rounded_rect(
            rect,
            10.0 * inv_z,
            Color::rgba(17, 24, 39, 238),
            2.0 * inv_z,
            Color::from_hex(0xF59E0B),
        );
        scene.push_clip(rect);
        let risk = rev.risk_level.as_deref().unwrap_or("normal");
        let hdr = format!(
            "REVIEW #{} ({}) · risk: {} · {} pending",
            rev.review_id,
            rev.kind,
            risk,
            pending.len()
        );
        scene.push_text(
            camera.screen_to_world([sx + 12.0, sy + 10.0], vp),
            hdr,
            FontFamily::Mono,
            11.5 * inv_z,
            Color::from_hex(0xFCD34D),
            None,
        );
        scene.push_text(
            camera.screen_to_world([sx + 12.0, sy + 30.0], vp),
            &rev.summary,
            FontFamily::Sans,
            13.0 * inv_z,
            Color::from_hex(0xF8FAFC),
            Some((card_w - 24.0) * inv_z),
        );
        scene.push_text(
            camera.screen_to_world([sx + 12.0, sy + 78.0], vp),
            format!("source: {}   |   [A] Approve   [X] Reject", rev.source),
            FontFamily::Mono,
            11.0 * inv_z,
            Color::from_hex(0x94A3B8),
            None,
        );
        scene.pop_clip();
    }

    // 4. Bottom-left live WATCH event ticker (up to 3 most recent events)
    if !snapshot.recent_events.is_empty() {
        let ticker_w = 360.0f64.min((vp.width as f64) * 0.45);
        let ticker_h = 74.0;
        let sx = 14.0;
        let sy = (vp.height as f64 - ticker_h - 14.0).max(60.0);
        let tl = camera.screen_to_world([sx, sy], vp);
        let rect = WorldRect::new(tl[0], tl[1], ticker_w * inv_z, ticker_h * inv_z);

        scene.push_rounded_rect(
            rect,
            8.0 * inv_z,
            Color::rgba(15, 23, 42, 224),
            1.2 * inv_z,
            Color::from_hex(0x334155),
        );
        scene.push_clip(rect);
        scene.push_text(
            camera.screen_to_world([sx + 10.0, sy + 8.0], vp),
            "WATCH STREAM",
            FontFamily::Mono,
            10.5 * inv_z,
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
            camera.screen_to_world([sx + 10.0, sy + 24.0], vp),
            lines,
            FontFamily::Mono,
            10.5 * inv_z,
            Color::from_hex(0xCBD5E1),
            None,
        );
        scene.pop_clip();
    }
}
