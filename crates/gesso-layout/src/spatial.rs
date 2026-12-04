//! Zero-dependency uniform spatial hash grid for 1,000+ card canvases (`SPEC-018` / `WRK-020`).
//!
//! Replaces `O(N)` linear card scans with `O(1)` point hit-testing and `O(visible_cells)`
//! viewport/marquee rectangle queries while preserving exact reverse-z-order hit semantics.

use std::collections::HashMap;

use gesso_core::WorldRect;

use crate::card::{CanvasCard, CardHit};
use crate::edit::rect_intersects;

/// Default uniform grid cell size in world units (`512 x 512` holds ~1-2 standard cards).
pub const DEFAULT_SPATIAL_CELL_SIZE: f64 = 512.0;

/// Uniform 2D spatial hash grid indexing `CanvasCard` indices by overlapped world-space cells.
#[derive(Debug, Clone)]
pub struct SpatialGridIndex {
    cell_size: f64,
    inv_cell_size: f64,
    cells: HashMap<(i32, i32), Vec<usize>>,
    indexed_cards: usize,
}

impl Default for SpatialGridIndex {
    fn default() -> Self {
        Self::new(DEFAULT_SPATIAL_CELL_SIZE)
    }
}

impl SpatialGridIndex {
    pub fn new(cell_size: f64) -> Self {
        let cs = cell_size.max(32.0);
        Self {
            cell_size: cs,
            inv_cell_size: 1.0 / cs,
            cells: HashMap::new(),
            indexed_cards: 0,
        }
    }

    #[inline]
    pub fn cell_size(&self) -> f64 {
        self.cell_size
    }

    #[inline]
    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    #[inline]
    pub fn indexed_cards(&self) -> usize {
        self.indexed_cards
    }

    #[inline]
    fn cell_coord(&self, v: f64) -> i32 {
        (v * self.inv_cell_size).floor() as i32
    }

    /// Clear and rebuild the uniform grid from `cards` in `O(N)` time.
    pub fn rebuild(&mut self, cards: &[CanvasCard]) {
        self.cells.clear();
        self.indexed_cards = cards.len();
        for (idx, card) in cards.iter().enumerate() {
            let x0 = self.cell_coord(card.rect.x);
            let y0 = self.cell_coord(card.rect.y);
            let x1 = self.cell_coord(card.rect.right());
            let y1 = self.cell_coord(card.rect.bottom());
            for gy in y0..=y1 {
                for gx in x0..=x1 {
                    self.cells.entry((gx, gy)).or_default().push(idx);
                }
            }
        }
    }

    /// Return candidate card indices (in ascending z-order) stored in the cell containing `world_pt`.
    pub fn query_point(&self, world_pt: [f64; 2]) -> &[usize] {
        let key = (self.cell_coord(world_pt[0]), self.cell_coord(world_pt[1]));
        self.cells.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Perform exact front-most (reverse z-order) card hit-testing using the spatial grid.
    pub fn hit_test_cards(&self, cards: &[CanvasCard], world_pt: [f64; 2]) -> Option<CardHit> {
        let candidates = self.query_point(world_pt);
        for &idx in candidates.iter().rev() {
            if let Some(card) = cards.get(idx) {
                if let Some(zone) = card.hit_test(world_pt) {
                    return Some(CardHit {
                        card_index: idx,
                        zone,
                    });
                }
            }
        }
        None
    }

    /// Return sorted, deduplicated card indices whose `rect` intersects `rect`.
    pub fn query_rect(&self, cards: &[CanvasCard], rect: WorldRect) -> Vec<usize> {
        if cards.is_empty() || self.cells.is_empty() {
            return Vec::new();
        }
        let x0 = self.cell_coord(rect.x);
        let y0 = self.cell_coord(rect.y);
        let x1 = self.cell_coord(rect.right());
        let y1 = self.cell_coord(rect.bottom());

        // If the query spans more cells than occupied buckets, iterate occupied buckets directly
        // so ultra-zoomed-out queries never walk millions of empty cells!
        let span_x = (x1 as i64 - x0 as i64 + 1).max(0) as usize;
        let span_y = (y1 as i64 - y0 as i64 + 1).max(0) as usize;
        let query_cells = span_x.saturating_mul(span_y);

        let mut seen = vec![false; cards.len()];
        let mut out = Vec::new();

        if query_cells <= self.cells.len() {
            for gy in y0..=y1 {
                for gx in x0..=x1 {
                    if let Some(bucket) = self.cells.get(&(gx, gy)) {
                        for &idx in bucket {
                            if idx < seen.len() && !seen[idx] {
                                seen[idx] = true;
                                if rect_intersects(cards[idx].rect, rect) {
                                    out.push(idx);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            for (&(gx, gy), bucket) in &self.cells {
                if gx < x0 || gx > x1 || gy < y0 || gy > y1 {
                    continue;
                }
                for &idx in bucket {
                    if idx < seen.len() && !seen[idx] {
                        seen[idx] = true;
                        if rect_intersects(cards[idx].rect, rect) {
                            out.push(idx);
                        }
                    }
                }
            }
        }

        out.sort_unstable();
        out
    }
}
