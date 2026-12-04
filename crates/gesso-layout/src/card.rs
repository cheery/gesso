//! Spatial canvas cards powered by `drape-core` layout and semantic zoom tiers.

use std::time::Instant;

use drape_core::solver::{LayoutHistory, verify_hard_invariants};
use drape_core::types::{LayoutRect, LayoutResult, NodeRole, UiNode, UiTree};
use gesso_core::{
    Camera2D, Color, FontFamily, Scene, ShaderId, SparklineChartCmd, SparklineSeries, Viewport,
    WorldRect,
};

use crate::bridge::{DrapeLayoutEngine, ShaderCompiler, TextMeasurer};
use crate::code::{
    CodeCursor, CodeHistory, CodeLanguage, CodeSelection, CodeSnapshot, char_to_byte_idx,
    cursor_from_world_point, emit_code_pane_with_selection, max_scroll_line, visible_line_count,
};
use crate::edit::{
    CardGroup, GROUP_ACCENT_PALETTE, SNAP_THRESHOLD_PX, SnapGuide, SnapResult,
    compute_snap_for_rect, emit_marquee, emit_multi_selection_bounds, emit_snap_guides,
    rect_intersects,
};
use crate::spatial::SpatialGridIndex;
use crate::zoom::{SemanticTier, SemanticZoomConfig, SemanticZoomTracker};

/// Screen-width threshold (in pixels) below which `SpatialWorkspace` emits ultra-dense
/// hardware-instanced SDF LOD cards (merging 1,000+ cards into a single GPU instanced draw call).
pub const COMPACT_LOD_SCREEN_WIDTH_PX: f64 = 56.0;

pub const MIN_CARD_WIDTH: f64 = 180.0;
pub const MIN_CARD_HEIGHT: f64 = 120.0;
pub const RESIZE_HANDLE_SIZE: f64 = 22.0;
pub const PORT_HIT_RADIUS: f64 = 11.0;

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
    ShaderErrorBanner,
    Sparkline,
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
    pub status_badge_rect: Option<WorldRect>,
    pub extra_badge_rect: Option<WorldRect>,
    pub shader_banner_rect: Option<WorldRect>,
    pub shader_error_rect: Option<WorldRect>,
    pub sparkline_rect: Option<WorldRect>,
    pub code_pane_rect: Option<WorldRect>,
    pub resize_handle_rect: WorldRect,
    pub text_measurement_calls: usize,
    pub wrapped_rescan_triggered: bool,
    pub solve_us: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardHitZone {
    Header,
    ResizeHandle,
    CodePane,
    Body,
    InputPort,
    OutputPort,
}

/// Active live Bezier wire preview while dragging from a card's output port (`SPEC-019`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WirePreview {
    pub from_card: usize,
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub snapped_target: Option<usize>,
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
    pub extra_badge_accent: Option<Color>,
    pub metrics: Vec<CardMetric>,
    /// Multi-series telemetry sparklines rendered inside a `drape-core`-solved slot in Meso & Micro.
    pub sparklines: Vec<SparklineSeries>,
    pub code_lines: Vec<String>,
    /// Syntax highlighting language (`Auto` detects WGSL/JSON/Log automatically).
    pub code_language: CodeLanguage,
    /// Optional explicit caret position (`None` defaults to end-of-buffer for backwards compatibility).
    pub code_cursor: Option<CodeCursor>,
    /// Optional text selection anchor (`Some(a)` with `a != cursor()` selects text in `CodePane`).
    pub code_selection_anchor: Option<CodeCursor>,
    /// Top visible 0-based line index inside the `Micro` `CodePane`.
    pub code_scroll_line: usize,
    pub read_only_code: bool,
    pub shader_id: Option<ShaderId>,
    /// When `true`, `code_lines` holds live WGSL (`fn gesso_fragment`) hot-recompiled into `shader_id`.
    pub live_shader_editor: bool,
    /// Set whenever live WGSL source changes and needs GPU recompilation.
    pub shader_dirty: bool,
    /// Inline WGSL validation error surfaced inside the card without crashing.
    pub shader_error: Option<String>,
    code_history: CodeHistory,
    owns_shader: bool,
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
            extra_badge_accent: None,
            metrics: Vec::new(),
            sparklines: Vec::new(),
            code_lines: vec![String::new()],
            code_language: CodeLanguage::Auto,
            code_cursor: None,
            code_selection_anchor: None,
            code_scroll_line: 0,
            read_only_code: false,
            shader_id: None,
            live_shader_editor: false,
            shader_dirty: false,
            shader_error: None,
            code_history: CodeHistory::default(),
            owns_shader: false,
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

    /// Return the current caret position clamped to `code_lines` (defaulting to end-of-buffer).
    pub fn cursor(&self) -> CodeCursor {
        if self.code_lines.is_empty() {
            return CodeCursor::default();
        }
        match self.code_cursor {
            Some(c) => {
                let line = c.line.min(self.code_lines.len() - 1);
                let col = c.col.min(self.code_lines[line].chars().count());
                CodeCursor { line, col }
            }
            None => {
                let line = self.code_lines.len() - 1;
                let col = self.code_lines[line].chars().count();
                CodeCursor { line, col }
            }
        }
    }

    /// Explicitly move the caret to `(line, col)` (clamped to valid Unicode character bounds),
    /// clear any active selection, and scroll so the caret remains visible.
    pub fn set_cursor(&mut self, line: usize, col: usize) {
        self.code_selection_anchor = None;
        self.set_cursor_keeping_anchor(line, col);
    }

    fn set_cursor_keeping_anchor(&mut self, line: usize, col: usize) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
        }
        let l = line.min(self.code_lines.len() - 1);
        let c = col.min(self.code_lines[l].chars().count());
        self.code_cursor = Some(CodeCursor { line: l, col: c });
        self.ensure_cursor_visible();
    }

    fn move_to_with_selection(&mut self, line: usize, col: usize, extend_selection: bool) {
        if extend_selection {
            if self.code_selection_anchor.is_none() {
                self.code_selection_anchor = Some(self.cursor());
            }
            self.set_cursor_keeping_anchor(line, col);
        } else {
            self.set_cursor(line, col);
        }
    }

    /// Active non-empty text selection inside `code_lines`, if any.
    pub fn code_selection(&self) -> Option<CodeSelection> {
        let raw_anchor = self.code_selection_anchor?;
        if self.code_lines.is_empty() {
            return None;
        }
        let al = raw_anchor.line.min(self.code_lines.len() - 1);
        let ac = raw_anchor.col.min(self.code_lines[al].chars().count());
        let sel = CodeSelection {
            anchor: CodeCursor { line: al, col: ac },
            head: self.cursor(),
        };
        if sel.is_empty() { None } else { Some(sel) }
    }

    /// Clear any active text selection while keeping the caret position.
    pub fn clear_code_selection(&mut self) {
        self.code_selection_anchor = None;
    }

    /// Select the entire code buffer (`Ctrl+A`).
    pub fn select_all_code(&mut self) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
        }
        let last_line = self.code_lines.len() - 1;
        let last_col = self.code_lines[last_line].chars().count();
        self.code_selection_anchor = Some(CodeCursor { line: 0, col: 0 });
        self.set_cursor_keeping_anchor(last_line, last_col);
    }

    /// Extract the exact currently selected Unicode substring, or `None` if no text is selected.
    pub fn selected_code_text(&self) -> Option<String> {
        let sel = self.code_selection()?;
        let (start, end) = sel.ordered();
        if start.line == end.line {
            let line = &self.code_lines[start.line];
            let b0 = char_to_byte_idx(line, start.col);
            let b1 = char_to_byte_idx(line, end.col);
            return Some(line[b0..b1].to_string());
        }
        let mut out = String::new();
        let first = &self.code_lines[start.line];
        out.push_str(&first[char_to_byte_idx(first, start.col)..]);
        for mid in (start.line + 1)..end.line {
            out.push('\n');
            out.push_str(&self.code_lines[mid]);
        }
        out.push('\n');
        let last = &self.code_lines[end.line];
        out.push_str(&last[..char_to_byte_idx(last, end.col)]);
        Some(out)
    }

    /// Move caret left by one Unicode character (optionally extending selection).
    pub fn move_cursor_left_ext(&mut self, extend_selection: bool) {
        if !extend_selection {
            if let Some(sel) = self.code_selection() {
                let (start, _) = sel.ordered();
                self.set_cursor(start.line, start.col);
                return;
            }
        }
        let cur = self.cursor();
        if cur.col > 0 {
            self.move_to_with_selection(cur.line, cur.col - 1, extend_selection);
        } else if cur.line > 0 {
            let prev_len = self.code_lines[cur.line - 1].chars().count();
            self.move_to_with_selection(cur.line - 1, prev_len, extend_selection);
        } else {
            self.move_to_with_selection(0, 0, extend_selection);
        }
    }

    /// Move caret left by one Unicode character, wrapping to the end of the previous line at col 0.
    pub fn move_cursor_left(&mut self) {
        self.move_cursor_left_ext(false);
    }

    /// Move caret right by one Unicode character (optionally extending selection).
    pub fn move_cursor_right_ext(&mut self, extend_selection: bool) {
        if !extend_selection {
            if let Some(sel) = self.code_selection() {
                let (_, end) = sel.ordered();
                self.set_cursor(end.line, end.col);
                return;
            }
        }
        let cur = self.cursor();
        let line_len = self
            .code_lines
            .get(cur.line)
            .map(|l| l.chars().count())
            .unwrap_or(0);
        if cur.col < line_len {
            self.move_to_with_selection(cur.line, cur.col + 1, extend_selection);
        } else if cur.line + 1 < self.code_lines.len() {
            self.move_to_with_selection(cur.line + 1, 0, extend_selection);
        } else {
            self.move_to_with_selection(cur.line, line_len, extend_selection);
        }
    }

    /// Move caret right by one Unicode character, wrapping to the start of the next line at EOL.
    pub fn move_cursor_right(&mut self) {
        self.move_cursor_right_ext(false);
    }

    /// Move caret up one line (optionally extending selection).
    pub fn move_cursor_up_ext(&mut self, extend_selection: bool) {
        let cur = self.cursor();
        let target_line = cur.line.saturating_sub(1);
        self.move_to_with_selection(target_line, cur.col, extend_selection);
    }

    /// Move caret up one line, clamping column to the target line's character length.
    pub fn move_cursor_up(&mut self) {
        self.move_cursor_up_ext(false);
    }

    /// Move caret down one line (optionally extending selection).
    pub fn move_cursor_down_ext(&mut self, extend_selection: bool) {
        let cur = self.cursor();
        let max_line = self.code_lines.len().saturating_sub(1);
        let target_line = (cur.line + 1).min(max_line);
        self.move_to_with_selection(target_line, cur.col, extend_selection);
    }

    /// Move caret down one line, clamping column to the target line's character length.
    pub fn move_cursor_down(&mut self) {
        self.move_cursor_down_ext(false);
    }

    /// Move caret to column 0 of the current line (optionally extending selection).
    pub fn move_cursor_home_ext(&mut self, extend_selection: bool) {
        let cur = self.cursor();
        self.move_to_with_selection(cur.line, 0, extend_selection);
    }

    /// Move caret to column 0 of the current line.
    pub fn move_cursor_home(&mut self) {
        self.move_cursor_home_ext(false);
    }

    /// Move caret to the end of the current line (optionally extending selection).
    pub fn move_cursor_end_ext(&mut self, extend_selection: bool) {
        let cur = self.cursor();
        let len = self
            .code_lines
            .get(cur.line)
            .map(|l| l.chars().count())
            .unwrap_or(0);
        self.move_to_with_selection(cur.line, len, extend_selection);
    }

    /// Move caret to the end of the current line.
    pub fn move_cursor_end(&mut self) {
        self.move_cursor_end_ext(false);
    }

    /// Move caret up or down by one visible page of lines (optionally extending selection).
    pub fn move_cursor_page_ext(&mut self, pages: isize, extend_selection: bool) {
        let vis = self
            .last_solved
            .as_ref()
            .and_then(|s| s.code_pane_rect)
            .map(visible_line_count)
            .unwrap_or(8)
            .max(1) as isize;
        let cur = self.cursor();
        let max_line = self.code_lines.len().saturating_sub(1) as isize;
        let target = (cur.line as isize + pages * vis).clamp(0, max_line) as usize;
        self.move_to_with_selection(target, cur.col, extend_selection);
    }

    /// Move caret up or down by one visible page of lines.
    pub fn move_cursor_page(&mut self, pages: isize) {
        self.move_cursor_page_ext(pages, false);
    }

    /// Place the caret at the character position under `world_pt` inside the solved `CodePane`,
    /// clearing any active selection.
    pub fn place_cursor_at_world_point(&mut self, world_pt: [f64; 2]) -> Option<CodeCursor> {
        let pane = self.last_solved.as_ref()?.code_pane_rect?;
        let cursor = cursor_from_world_point(pane, world_pt, &self.code_lines, self.code_scroll_line);
        self.set_cursor(cursor.line, cursor.col);
        Some(cursor)
    }

    /// Extend the active text selection (during mouse drag or `Shift+Click`) to `world_pt`.
    pub fn extend_selection_to_world_point(&mut self, world_pt: [f64; 2]) -> Option<CodeCursor> {
        let pane = self.last_solved.as_ref()?.code_pane_rect?;
        let cursor = cursor_from_world_point(pane, world_pt, &self.code_lines, self.code_scroll_line);
        self.move_to_with_selection(cursor.line, cursor.col, true);
        Some(cursor)
    }

    /// Scroll the `Micro` `CodePane` vertically by `delta_lines` (positive = down, negative = up),
    /// strictly clamped to `0..=max_scroll`.
    pub fn scroll_code_by(&mut self, delta_lines: isize) {
        let pane = self.last_solved.as_ref().and_then(|s| s.code_pane_rect);
        let max_s = max_scroll_line(self.code_lines.len(), pane) as isize;
        let next = (self.code_scroll_line as isize + delta_lines).clamp(0, max_s);
        self.code_scroll_line = next as usize;
    }

    /// Whether the `Micro` `CodePane` currently has more lines than fit without scrolling.
    pub fn code_has_vertical_overflow(&self) -> bool {
        let Some(pane) = self.last_solved.as_ref().and_then(|s| s.code_pane_rect) else {
            return false;
        };
        self.code_lines.len() > visible_line_count(pane)
    }

    /// Adjust `code_scroll_line` minimally so the current caret line stays inside the visible window.
    pub fn ensure_cursor_visible(&mut self) {
        let pane = self.last_solved.as_ref().and_then(|s| s.code_pane_rect);
        let max_s = max_scroll_line(self.code_lines.len(), pane);
        self.code_scroll_line = self.code_scroll_line.min(max_s);
        let Some(pane_rect) = pane else {
            return;
        };
        let vis = visible_line_count(pane_rect).max(1);
        let line = self.cursor().line;
        if line < self.code_scroll_line {
            self.code_scroll_line = line;
        } else if line >= self.code_scroll_line + vis {
            self.code_scroll_line = (line + 1).saturating_sub(vis).min(max_s);
        }
    }

    fn code_snapshot(&self) -> CodeSnapshot {
        CodeSnapshot {
            lines: self.code_lines.clone(),
            cursor: self.cursor(),
            selection_anchor: self.code_selection_anchor,
        }
    }

    fn record_undo_snapshot(&mut self) {
        let snap = self.code_snapshot();
        self.code_history.push_undo(snap);
    }

    fn restore_code_snapshot(&mut self, snap: CodeSnapshot) {
        self.code_lines = if snap.lines.is_empty() {
            vec![String::new()]
        } else {
            snap.lines
        };
        self.code_selection_anchor = snap.selection_anchor;
        self.set_cursor_keeping_anchor(snap.cursor.line, snap.cursor.col);
        if self.live_shader_editor {
            self.shader_dirty = true;
        }
    }

    /// Undo the most recent code edit (`Ctrl+Z`). Returns `true` if a state was restored.
    pub fn edit_undo(&mut self) -> bool {
        let cur = self.code_snapshot();
        let Some(prev) = self.code_history.undo(cur) else {
            return false;
        };
        self.restore_code_snapshot(prev);
        true
    }

    /// Redo the most recently undone code edit (`Ctrl+Shift+Z` / `Ctrl+Y`).
    pub fn edit_redo(&mut self) -> bool {
        let cur = self.code_snapshot();
        let Some(next) = self.code_history.redo(cur) else {
            return false;
        };
        self.restore_code_snapshot(next);
        true
    }

    pub fn can_undo(&self) -> bool {
        self.code_history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.code_history.can_redo()
    }

    fn delete_selection_inner(&mut self) -> bool {
        let Some(sel) = self.code_selection() else {
            return false;
        };
        let (start, end) = sel.ordered();
        if start.line == end.line {
            let line = &mut self.code_lines[start.line];
            let b0 = char_to_byte_idx(line, start.col);
            let b1 = char_to_byte_idx(line, end.col);
            line.replace_range(b0..b1, "");
        } else {
            let prefix_end = char_to_byte_idx(&self.code_lines[start.line], start.col);
            let suffix_start = char_to_byte_idx(&self.code_lines[end.line], end.col);
            let suffix = self.code_lines[end.line][suffix_start..].to_string();
            self.code_lines[start.line].truncate(prefix_end);
            self.code_lines[start.line].push_str(&suffix);
            self.code_lines.drain((start.line + 1)..=end.line);
        }
        self.code_selection_anchor = None;
        self.code_cursor = Some(start);
        self.ensure_cursor_visible();
        true
    }

    /// Delete the currently selected text as a single undoable step.
    pub fn delete_selected_code(&mut self) -> bool {
        if self.code_selection().is_none() {
            return false;
        }
        self.record_undo_snapshot();
        let changed = self.delete_selection_inner();
        if changed && self.live_shader_editor {
            self.shader_dirty = true;
        }
        changed
    }

    /// Copy the current caret line (for `Ctrl+Shift+C` / `Ctrl+X`).
    pub fn code_copy_line(&self) -> String {
        let cur = self.cursor();
        self.code_lines
            .get(cur.line)
            .cloned()
            .unwrap_or_default()
    }

    /// Copy the entire code buffer joined by `\n` (for `Ctrl+C` when nothing is selected).
    pub fn code_copy_all(&self) -> String {
        self.code_lines.join("\n")
    }

    /// Copy the active text selection if non-empty, otherwise copy the entire buffer (`Ctrl+C`).
    pub fn code_copy_selection_or_all(&self) -> String {
        self.selected_code_text()
            .unwrap_or_else(|| self.code_copy_all())
    }

    /// Cut (copy & remove) the current caret line.
    pub fn edit_cut_line(&mut self) -> String {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
            return String::new();
        }
        self.record_undo_snapshot();
        let cur = self.cursor();
        let removed = if self.code_lines.len() == 1 {
            std::mem::take(&mut self.code_lines[0])
        } else {
            self.code_lines.remove(cur.line)
        };
        let next_line = cur.line.min(self.code_lines.len() - 1);
        self.set_cursor(next_line, 0);
        if self.live_shader_editor {
            self.shader_dirty = true;
        }
        removed
    }

    /// Cut the active text selection if non-empty, otherwise cut the current line (`Ctrl+X`).
    pub fn edit_cut_selection_or_line(&mut self) -> String {
        if let Some(sel_text) = self.selected_code_text() {
            self.delete_selected_code();
            return sel_text;
        }
        self.edit_cut_line()
    }

    fn insert_char_raw(&mut self, ch: char) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
        }
        let cur = self.cursor();
        let byte_idx = char_to_byte_idx(&self.code_lines[cur.line], cur.col);
        self.code_lines[cur.line].insert(byte_idx, ch);
        self.code_cursor = Some(CodeCursor {
            line: cur.line,
            col: cur.col + 1,
        });
    }

    fn insert_newline_raw(&mut self) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
        }
        let cur = self.cursor();
        let byte_idx = char_to_byte_idx(&self.code_lines[cur.line], cur.col);
        let tail = self.code_lines[cur.line].split_off(byte_idx);
        self.code_lines.insert(cur.line + 1, tail);
        self.code_cursor = Some(CodeCursor {
            line: cur.line + 1,
            col: 0,
        });
    }

    /// Insert a printable character at the current caret position (replacing any active selection).
    pub fn edit_insert_char(&mut self, ch: char) {
        self.record_undo_snapshot();
        let _ = self.delete_selection_inner();
        self.insert_char_raw(ch);
        self.ensure_cursor_visible();
        if self.live_shader_editor {
            self.shader_dirty = true;
        }
    }

    /// Insert a string (e.g. tab spaces or pasted multi-line snippet) as one atomic undoable edit,
    /// replacing any active selection first.
    pub fn edit_insert_str(&mut self, s: &str) {
        if s.is_empty() && self.code_selection().is_none() {
            return;
        }
        self.record_undo_snapshot();
        let _ = self.delete_selection_inner();
        for ch in s.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                self.insert_newline_raw();
            } else if ch == '\t' {
                for _ in 0..4 {
                    self.insert_char_raw(' ');
                }
            } else if !ch.is_control() {
                self.insert_char_raw(ch);
            }
        }
        self.ensure_cursor_visible();
        if self.live_shader_editor {
            self.shader_dirty = true;
        }
    }

    /// Split the current line at the caret position (replacing any active selection).
    pub fn edit_newline(&mut self) {
        self.record_undo_snapshot();
        let _ = self.delete_selection_inner();
        self.insert_newline_raw();
        self.ensure_cursor_visible();
        if self.live_shader_editor {
            self.shader_dirty = true;
        }
    }

    /// Delete the active selection, or the character immediately before the caret.
    pub fn edit_backspace(&mut self) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
            self.code_cursor = Some(CodeCursor::default());
            return;
        }
        if self.code_selection().is_some() {
            self.delete_selected_code();
            return;
        }
        let cur = self.cursor();
        if cur.line == 0 && cur.col == 0 {
            self.code_cursor = Some(CodeCursor::default());
            return;
        }
        self.record_undo_snapshot();
        if cur.col > 0 {
            let start = char_to_byte_idx(&self.code_lines[cur.line], cur.col - 1);
            let end = char_to_byte_idx(&self.code_lines[cur.line], cur.col);
            self.code_lines[cur.line].replace_range(start..end, "");
            self.code_cursor = Some(CodeCursor {
                line: cur.line,
                col: cur.col - 1,
            });
        } else if cur.line > 0 {
            let current = self.code_lines.remove(cur.line);
            let prev_len = self.code_lines[cur.line - 1].chars().count();
            self.code_lines[cur.line - 1].push_str(&current);
            self.code_cursor = Some(CodeCursor {
                line: cur.line - 1,
                col: prev_len,
            });
        }
        self.ensure_cursor_visible();
        if self.live_shader_editor {
            self.shader_dirty = true;
        }
    }

    /// Delete the active selection, or the character at the caret (or join the next line at EOL).
    pub fn edit_delete(&mut self) {
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
            return;
        }
        if self.code_selection().is_some() {
            self.delete_selected_code();
            return;
        }
        let cur = self.cursor();
        let line_len = self.code_lines[cur.line].chars().count();
        if cur.col >= line_len && cur.line + 1 >= self.code_lines.len() {
            return;
        }
        self.record_undo_snapshot();
        if cur.col < line_len {
            let start = char_to_byte_idx(&self.code_lines[cur.line], cur.col);
            let end = char_to_byte_idx(&self.code_lines[cur.line], cur.col + 1);
            self.code_lines[cur.line].replace_range(start..end, "");
            self.code_cursor = Some(cur);
        } else if cur.line + 1 < self.code_lines.len() {
            let next = self.code_lines.remove(cur.line + 1);
            self.code_lines[cur.line].push_str(&next);
            self.code_cursor = Some(cur);
        }
        self.ensure_cursor_visible();
        if self.live_shader_editor {
            self.shader_dirty = true;
        }
    }

    /// Return the full WGSL snippet currently stored in `code_lines`.
    pub fn shader_source(&self) -> String {
        self.code_lines.join("\n")
    }

    /// Replace the live WGSL snippet in `code_lines` and schedule hot-recompilation.
    pub fn set_shader_source(&mut self, wgsl: &str) {
        self.code_lines = wgsl.trim_matches('\n').lines().map(ToOwned::to_owned).collect();
        if self.code_lines.is_empty() {
            self.code_lines.push(String::new());
        }
        self.code_language = CodeLanguage::Wgsl;
        self.code_cursor = None;
        self.code_scroll_line = 0;
        self.live_shader_editor = true;
        self.shader_dirty = true;
    }

    /// Hot-recompile this card's WGSL snippet in place if dirty.
    ///
    /// Preserves the last-known-good `shader_id` on error and records `shader_error` inline.
    pub fn compile_if_dirty<C: ShaderCompiler>(
        &mut self,
        compiler: &mut C,
    ) -> Option<Result<ShaderId, String>> {
        if !self.live_shader_editor || !self.shader_dirty {
            return None;
        }
        let src = self.shader_source();
        self.shader_dirty = false;
        let outcome = if self.owns_shader {
            if let Some(id) = self.shader_id {
                compiler.update_shader(id, &src).map(|()| id)
            } else {
                compiler.register_shader(&src)
            }
        } else {
            compiler.register_shader(&src)
        };
        match &outcome {
            Ok(id) => {
                self.shader_id = Some(*id);
                self.owns_shader = true;
                self.shader_error = None;
            }
            Err(err) => {
                self.shader_error = Some(err.clone());
            }
        }
        Some(outcome)
    }

    /// Preserve a previously compiled live WGSL `ShaderId` across hot-reloads or notebook scene updates,
    /// avoiding redundant GPU recompilation and blank banner flashes when `code_lines` are unchanged.
    pub fn preserve_compiled_shader_from(&mut self, prev: &CanvasCard) {
        if self.live_shader_editor && prev.live_shader_editor && prev.shader_id.is_some() {
            self.shader_id = prev.shader_id;
            self.owns_shader = prev.owns_shader;
            if self.code_lines == prev.code_lines {
                self.shader_dirty = false;
                self.shader_error = prev.shader_error.clone();
            }
        }
    }

    fn effective_status_label(&self) -> &'static str {
        if self.live_shader_editor {
            if self.shader_error.is_some() {
                "WGSL ERR"
            } else {
                "WGSL OK"
            }
        } else {
            self.status.label()
        }
    }

    fn effective_accent(&self) -> Color {
        if self.live_shader_editor && self.shader_error.is_some() {
            Color::from_hex(0xEF4444)
        } else {
            self.status.accent_color()
        }
    }

    /// Synthesize the `UiTree` for `tier` using real `fontdue` metrics from `TextEngine`.
    pub fn build_tree_for_tier(&self, tier: SemanticTier) -> (UiTree, Vec<CardSlot>) {
        let te = gesso_core::TextEngine::new();
        let (tree, slots, _) = self.build_tree_for_tier_measured(tier, &te);
        (tree, slots)
    }

    /// Synthesize the `UiTree` for `tier` using real text metrics from `measurer`.
    pub fn build_tree_for_tier_measured(
        &self,
        tier: SemanticTier,
        measurer: &dyn TextMeasurer,
    ) -> (UiTree, Vec<CardSlot>, usize) {
        let cw = self.rect.w as f32;
        let ch = self.rect.h as f32;
        let mut nodes = Vec::new();
        let mut slots = Vec::new();
        let mut calls = 0usize;

        let mut measure = |text: &str, family: FontFamily, size: f64, max_w: Option<f64>| -> [f32; 2] {
            calls += 1;
            let [w, h] = measurer.measure_text(text, family, size, max_w);
            [w as f32, h as f32]
        };

        let status_label = self.effective_status_label();
        let [sb_tw, sb_th] = measure(status_label, FontFamily::Mono, 10.0, None);
        let status_min_w = (sb_tw + 26.0).clamp(56.0, 124.0);
        let status_pref_w = (sb_tw + 30.0).clamp(status_min_w, 136.0);
        let status_h = (sb_th + 10.0).clamp(22.0, 32.0);

        let extra_badge_dims = self.badges.first().map(|b| {
            let [ew, eh] = measure(b, FontFamily::Mono, 10.0, None);
            let min_w = (ew + 18.0).clamp(44.0, 136.0);
            let pref_w = (ew + 22.0).clamp(min_w, 144.0);
            let h = (eh + 10.0).clamp(22.0, 32.0);
            (min_w, pref_w, h)
        });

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
                let [t_w, t_h] = measure(&self.title, FontFamily::Sans, 20.0, None);
                let title_min_w = (t_w + 14.0).clamp(64.0, (cw * 0.52).max(64.0));
                let title_pref_w = (t_w + 18.0).max(title_min_w);
                let title_h = (t_h + 10.0).clamp(28.0, 48.0);

                let header_idx = nodes.len();
                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::Header,
                    min_w: 120.0,
                    min_h: (title_h.max(status_h) + 18.0).clamp(54.0, 80.0),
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
                    min_w: title_min_w,
                    min_h: title_h,
                    pref_w: title_pref_w,
                    pref_h: (title_h + 4.0).min(56.0),
                    max_w: f32::INFINITY,
                    max_h: 56.0,
                    priority: 0.95,
                    can_scroll: false,
                });
                slots.push(CardSlot::Title);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::Badge,
                    min_w: status_min_w,
                    min_h: status_h,
                    pref_w: status_pref_w,
                    pref_h: (status_h + 2.0).min(36.0),
                    max_w: (status_pref_w + 20.0).max(112.0),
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
                let [t_w, t_h] = measure(&self.title, FontFamily::Sans, 15.0, None);
                let title_min_w = (t_w + 12.0).clamp(64.0, (cw * 0.44).max(64.0));
                let title_pref_w = (t_w + 16.0).max(title_min_w);
                let title_h = (t_h + 8.0).clamp(24.0, 38.0);

                let header_idx = nodes.len();
                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::Header,
                    min_w: 150.0,
                    min_h: (title_h.max(status_h) + 14.0).clamp(40.0, 56.0),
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
                    min_w: title_min_w,
                    min_h: title_h,
                    pref_w: title_pref_w,
                    pref_h: (title_h + 4.0).min(40.0),
                    max_w: f32::INFINITY,
                    max_h: 40.0,
                    priority: 0.95,
                    can_scroll: false,
                });
                slots.push(CardSlot::Title);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::Badge,
                    min_w: status_min_w,
                    min_h: status_h,
                    pref_w: status_pref_w,
                    pref_h: status_h,
                    max_w: (status_pref_w + 18.0).max(112.0),
                    max_h: 32.0,
                    priority: 0.9,
                    can_scroll: false,
                });
                slots.push(CardSlot::StatusBadge);

                if let Some((eb_min_w, eb_pref_w, eb_h)) = extra_badge_dims {
                    nodes.push(UiNode {
                        parent: Some(header_idx),
                        role: NodeRole::Badge,
                        min_w: eb_min_w,
                        min_h: eb_h,
                        pref_w: eb_pref_w,
                        pref_h: eb_h,
                        max_w: (eb_pref_w + 16.0).max(108.0),
                        max_h: 32.0,
                        priority: 0.72,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ExtraBadge(0));
                }

                if self.shader_id.is_some() {
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Media,
                        min_w: 120.0,
                        min_h: if self.live_shader_editor { 44.0 } else { 28.0 },
                        pref_w: (cw - 24.0).max(120.0),
                        pref_h: if self.live_shader_editor { 56.0 } else { 36.0 },
                        max_w: f32::INFINITY,
                        max_h: if self.live_shader_editor { 84.0 } else { 52.0 },
                        priority: 0.75,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ShaderBanner);
                }

                if !self.sparklines.is_empty() {
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Media,
                        min_w: 120.0,
                        min_h: 50.0,
                        pref_w: (cw - 24.0).max(120.0),
                        pref_h: 64.0,
                        max_w: f32::INFINITY,
                        max_h: 96.0,
                        priority: 0.84,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::Sparkline);
                }

                if !self.metrics.is_empty() {
                    let panel_idx = nodes.len();
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Panel,
                        min_w: 140.0,
                        min_h: 64.0,
                        pref_w: (cw - 24.0).max(140.0),
                        pref_h: 76.0,
                        max_w: f32::INFINITY,
                        max_h: 136.0,
                        priority: 0.85,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::MetricsPanel);

                    for (idx, m) in self.metrics.iter().enumerate() {
                        let [lw, lh] = measure(&m.label, FontFamily::Mono, 10.0, None);
                        let [vw, vh] = measure(&m.value, FontFamily::Mono, 14.0, None);
                        let mw = (lw.max(vw) + 18.0).clamp(64.0, 116.0);
                        let mh = (lh + vh + 18.0).clamp(46.0, 74.0);
                        nodes.push(UiNode {
                            parent: Some(panel_idx),
                            role: NodeRole::Card,
                            min_w: mw,
                            min_h: mh,
                            pref_w: (mw + 16.0).max(96.0),
                            pref_h: (mh + 8.0).max(56.0),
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
                let [t_w, t_h] = measure(&self.title, FontFamily::Sans, 15.0, None);
                let title_min_w = (t_w + 12.0).clamp(68.0, (cw * 0.44).max(68.0));
                let title_pref_w = (t_w + 16.0).max(title_min_w);
                let title_h = (t_h + 8.0).clamp(24.0, 38.0);

                let header_idx = nodes.len();
                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::Header,
                    min_w: 150.0,
                    min_h: (title_h.max(status_h) + 14.0).clamp(42.0, 56.0),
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
                    min_w: title_min_w,
                    min_h: title_h,
                    pref_w: title_pref_w,
                    pref_h: (title_h + 4.0).min(40.0),
                    max_w: f32::INFINITY,
                    max_h: 40.0,
                    priority: 0.96,
                    can_scroll: false,
                });
                slots.push(CardSlot::Title);

                nodes.push(UiNode {
                    parent: Some(header_idx),
                    role: NodeRole::Badge,
                    min_w: status_min_w,
                    min_h: status_h,
                    pref_w: status_pref_w,
                    pref_h: status_h,
                    max_w: (status_pref_w + 18.0).max(116.0),
                    max_h: 32.0,
                    priority: 0.92,
                    can_scroll: false,
                });
                slots.push(CardSlot::StatusBadge);

                if let Some((eb_min_w, eb_pref_w, eb_h)) = extra_badge_dims {
                    nodes.push(UiNode {
                        parent: Some(header_idx),
                        role: NodeRole::Badge,
                        min_w: eb_min_w,
                        min_h: eb_h,
                        pref_w: eb_pref_w,
                        pref_h: eb_h,
                        max_w: (eb_pref_w + 16.0).max(112.0),
                        max_h: 32.0,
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
                        min_h: if self.live_shader_editor { 56.0 } else { 34.0 },
                        pref_w: (cw - 24.0).max(140.0),
                        pref_h: if self.live_shader_editor { 92.0 } else { 42.0 },
                        max_w: f32::INFINITY,
                        max_h: if self.live_shader_editor { 132.0 } else { 58.0 },
                        priority: 0.82,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ShaderBanner);
                }

                if let Some(ref err_msg) = self.shader_error {
                    let est_inner_w = (cw - 44.0).max(80.0);
                    let [_, err_th] = measure(err_msg, FontFamily::Mono, 10.5, Some(est_inner_w as f64));
                    let err_h = (err_th + 14.0).clamp(28.0, 140.0);
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::TextBody,
                        min_w: 140.0,
                        min_h: err_h,
                        pref_w: (cw - 32.0).max(140.0),
                        pref_h: err_h,
                        max_w: f32::INFINITY,
                        max_h: 160.0,
                        priority: 0.94,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::ShaderErrorBanner);
                }

                if !self.sparklines.is_empty() {
                    nodes.push(UiNode {
                        parent: Some(0),
                        role: NodeRole::Media,
                        min_w: 140.0,
                        min_h: 54.0,
                        pref_w: (cw - 24.0).max(140.0),
                        pref_h: 70.0,
                        max_w: f32::INFINITY,
                        max_h: 112.0,
                        priority: 0.86,
                        can_scroll: false,
                    });
                    slots.push(CardSlot::Sparkline);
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

                    for (idx, m) in self.metrics.iter().enumerate() {
                        let [lw, lh] = measure(&m.label, FontFamily::Mono, 10.0, None);
                        let [vw, vh] = measure(&m.value, FontFamily::Mono, 14.0, None);
                        let mw = (lw.max(vw) + 18.0).clamp(64.0, 116.0);
                        let mh = (lh + vh + 16.0).clamp(44.0, 72.0);
                        nodes.push(UiNode {
                            parent: Some(panel_idx),
                            role: NodeRole::Card,
                            min_w: mw,
                            min_h: mh,
                            pref_w: (mw + 16.0).max(96.0),
                            pref_h: (mh + 6.0).max(52.0),
                            max_w: 220.0,
                            max_h: 82.0,
                            priority: 0.82,
                            can_scroll: false,
                        });
                        slots.push(CardSlot::MetricCard(idx));
                    }
                }

                let code_preview = self.format_code_lines(false);
                let [_, code_th] = measure(&code_preview, FontFamily::Mono, 11.5, None);
                let code_pref_h = (code_th + 16.0).clamp(84.0, 240.0);
                nodes.push(UiNode {
                    parent: Some(0),
                    role: NodeRole::TextBody,
                    min_w: 140.0,
                    min_h: 64.0,
                    pref_w: (cw - 32.0).max(140.0),
                    pref_h: code_pref_h,
                    max_w: f32::INFINITY,
                    max_h: f32::INFINITY,
                    priority: 0.9,
                    can_scroll: true,
                });
                slots.push(CardSlot::CodePane);
            }
        }

        let tree = UiTree::new(nodes).expect("synthesized card UiTree must be valid");
        (tree, slots, calls)
    }

    fn format_code_lines(&self, is_editing_code: bool) -> String {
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
        rendered
    }

    /// Update semantic zoom tier for `camera`, solve inner layout via `drape-core`
    /// using `engine`'s built-in `fontdue` `TextEngine` (zero allocations), and cache solved rects.
    pub fn solve(
        &mut self,
        engine: &mut DrapeLayoutEngine,
        camera: &Camera2D,
    ) -> &SolvedCardLayout {
        let t0 = Instant::now();
        let screen_w = self.rect.w * camera.zoom;
        let tier = self.zoom_tracker.update(screen_w);
        let (mut tree, slots, mut measure_calls) =
            self.build_tree_for_tier_measured(tier, engine.text_engine());

        let history = match tier {
            SemanticTier::Macro => &mut self.macro_history,
            SemanticTier::Meso => &mut self.meso_history,
            SemanticTier::Micro => &mut self.micro_history,
        };
        history.resize_to(tree.len());

        let mut result = engine.solve_card(&tree, self.rect.w as f32, self.rect.h as f32, Some(history));
        let mut wrapped_rescan_triggered = false;

        let mut updated_nodes = tree.nodes.clone();
        let mut needs_resolve = false;
        for (idx, &slot) in slots.iter().enumerate() {
            if slot == CardSlot::ShaderErrorBanner {
                if let Some(ref err_msg) = self.shader_error {
                    let solved_w = result.rects[idx].w;
                    let inner_w = (solved_w as f64 - 16.0).max(40.0);
                    measure_calls += 1;
                    let [_, wrapped_h] = engine.text_engine().measure_text(
                        err_msg,
                        FontFamily::Mono,
                        10.5,
                        Some(inner_w),
                    );
                    let req_h = (wrapped_h as f32 + 14.0).clamp(28.0, updated_nodes[idx].max_h);
                    if (req_h - updated_nodes[idx].min_h).abs() > 0.5
                        || (solved_w - updated_nodes[idx].pref_w).abs() > 1.0
                    {
                        updated_nodes[idx].min_h = req_h;
                        updated_nodes[idx].pref_h = req_h;
                        updated_nodes[idx].pref_w =
                            solved_w.clamp(updated_nodes[idx].min_w, updated_nodes[idx].max_w);
                        needs_resolve = true;
                    }
                }
            }
        }
        if needs_resolve {
            tree = UiTree::new(updated_nodes).expect("re-measured card UiTree must be valid");
            result = engine.solve_card(&tree, self.rect.w as f32, self.rect.h as f32, Some(history));
            wrapped_rescan_triggered = true;
        }

        let solve_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        self.finish_solve(
            tier,
            tree,
            slots,
            result,
            measure_calls,
            wrapped_rescan_triggered,
            solve_us,
        )
    }

    /// Solve inner card layout with an explicit `TextMeasurer` callback (2-pass width-coupled
    /// measurement so wrapped text nodes match real `fontdue` height with 0 hard violations).
    pub fn solve_with_measurer(
        &mut self,
        engine: &mut DrapeLayoutEngine,
        camera: &Camera2D,
        measurer: &dyn TextMeasurer,
    ) -> &SolvedCardLayout {
        let t0 = Instant::now();
        let screen_w = self.rect.w * camera.zoom;
        let tier = self.zoom_tracker.update(screen_w);
        let (mut tree, slots, mut measure_calls) =
            self.build_tree_for_tier_measured(tier, measurer);

        let history = match tier {
            SemanticTier::Macro => &mut self.macro_history,
            SemanticTier::Meso => &mut self.meso_history,
            SemanticTier::Micro => &mut self.micro_history,
        };
        history.resize_to(tree.len());

        let mut result = engine.solve_card(&tree, self.rect.w as f32, self.rect.h as f32, Some(history));
        let mut wrapped_rescan_triggered = false;

        let mut updated_nodes = tree.nodes.clone();
        let mut needs_resolve = false;
        for (idx, &slot) in slots.iter().enumerate() {
            if slot == CardSlot::ShaderErrorBanner {
                if let Some(ref err_msg) = self.shader_error {
                    let solved_w = result.rects[idx].w;
                    let inner_w = (solved_w as f64 - 16.0).max(40.0);
                    measure_calls += 1;
                    let [_, wrapped_h] =
                        measurer.measure_text(err_msg, FontFamily::Mono, 10.5, Some(inner_w));
                    let req_h = (wrapped_h as f32 + 14.0).clamp(28.0, updated_nodes[idx].max_h);
                    if (req_h - updated_nodes[idx].min_h).abs() > 0.5
                        || (solved_w - updated_nodes[idx].pref_w).abs() > 1.0
                    {
                        updated_nodes[idx].min_h = req_h;
                        updated_nodes[idx].pref_h = req_h;
                        updated_nodes[idx].pref_w =
                            solved_w.clamp(updated_nodes[idx].min_w, updated_nodes[idx].max_w);
                        needs_resolve = true;
                    }
                }
            }
        }
        if needs_resolve {
            tree = UiTree::new(updated_nodes).expect("re-measured card UiTree must be valid");
            result = engine.solve_card(&tree, self.rect.w as f32, self.rect.h as f32, Some(history));
            wrapped_rescan_triggered = true;
        }

        let solve_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        self.finish_solve(
            tier,
            tree,
            slots,
            result,
            measure_calls,
            wrapped_rescan_triggered,
            solve_us,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_solve(
        &mut self,
        tier: SemanticTier,
        tree: UiTree,
        slots: Vec<CardSlot>,
        result: LayoutResult,
        text_measurement_calls: usize,
        wrapped_rescan_triggered: bool,
        solve_us: f64,
    ) -> &SolvedCardLayout {
        debug_assert!(
            verify_hard_invariants(&tree, &result).is_empty(),
            "drape-core violated hard invariants for card '{}'",
            self.id
        );

        let mut header_rect = WorldRect::new(self.rect.x, self.rect.y, self.rect.w, 48.0);
        let mut status_badge_rect = None;
        let mut extra_badge_rect = None;
        let mut shader_banner_rect = None;
        let mut shader_error_rect = None;
        let mut sparkline_rect = None;
        let mut code_pane_rect = None;
        for (idx, &slot) in slots.iter().enumerate() {
            let wr = local_to_world(self.rect, result.rects[idx]);
            match slot {
                CardSlot::Header => header_rect = wr,
                CardSlot::StatusBadge => status_badge_rect = Some(wr),
                CardSlot::ExtraBadge(0) => extra_badge_rect = Some(wr),
                CardSlot::ShaderBanner => shader_banner_rect = Some(wr),
                CardSlot::ShaderErrorBanner => shader_error_rect = Some(wr),
                CardSlot::Sparkline => sparkline_rect = Some(wr),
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
            status_badge_rect,
            extra_badge_rect,
            shader_banner_rect,
            shader_error_rect,
            sparkline_rect,
            code_pane_rect,
            resize_handle_rect,
            text_measurement_calls,
            wrapped_rescan_triggered,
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

        let accent = self.effective_accent();
        let border_color = if is_selected {
            Color::from_hex(0x38BDF8)
        } else if self.status == CardStatus::Fault || self.shader_error.is_some() {
            accent
        } else {
            Color::from_hex(0x334155)
        };
        let border_w = if is_selected { 2.5 } else { 1.75 };

        // Soft single-pass analytic elevation shadow behind the card
        let (sh_offset, sh_blur, sh_spread, sh_color) = if is_selected {
            ([0.0, 10.0], 22.0, 2.0, Color::rgba(0, 0, 0, 148))
        } else {
            ([0.0, 8.0], 18.0, 1.0, Color::rgba(0, 0, 0, 115))
        };
        scene.push_drop_shadow(self.rect, 12.0, sh_offset, sh_blur, sh_spread, sh_color);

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
                        FontFamily::SansBold,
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
                        self.effective_status_label(),
                        FontFamily::Mono,
                        10.0,
                        Color::from_hex(0xE2E8F0),
                        None,
                    );
                    scene.pop_clip();
                }
                CardSlot::ExtraBadge(bi) => {
                    if let Some(label) = self.badges.get(bi) {
                        let (fill, border, border_w, text_col) = if bi == 0 {
                            if let Some(accent_col) = self.extra_badge_accent {
                                (
                                    Color::rgba(accent_col.r, accent_col.g, accent_col.b, 46),
                                    accent_col,
                                    1.4,
                                    Color::from_hex(0xF8FAFC),
                                )
                            } else {
                                (
                                    Color::from_hex(0x0F172A),
                                    Color::from_hex(0x475569),
                                    1.0,
                                    Color::from_hex(0x94A3B8),
                                )
                            }
                        } else {
                            (
                                Color::from_hex(0x0F172A),
                                Color::from_hex(0x475569),
                                1.0,
                                Color::from_hex(0x94A3B8),
                            )
                        };
                        scene.push_rounded_rect(r, r.h * 0.45, fill, border_w, border);
                        scene.push_clip(r);
                        scene.push_text(
                            [r.x + 8.0, r.y + ((r.h - 10.0) * 0.5).max(2.0)],
                            label,
                            FontFamily::Mono,
                            10.0,
                            text_col,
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
                CardSlot::ShaderErrorBanner => {
                    if let Some(ref err_msg) = self.shader_error {
                        scene.push_rounded_rect(
                            r,
                            6.0,
                            Color::rgba(127, 29, 29, 240),
                            1.5,
                            Color::from_hex(0xF87171),
                        );
                        scene.push_clip(r);
                        scene.push_text(
                            [r.x + 8.0, r.y + 6.0],
                            err_msg,
                            FontFamily::Mono,
                            10.5,
                            Color::from_hex(0xFEE2E2),
                            Some((r.w - 16.0).max(40.0)),
                        );
                        scene.pop_clip();
                    }
                }
                CardSlot::Sparkline => {
                    if !self.sparklines.is_empty() {
                        scene.push_sparkline_chart(SparklineChartCmd {
                            rect: r,
                            corner_radius: 7.0,
                            background: Color::from_hex(0x0D1526),
                            border_color: Color::from_hex(0x263449),
                            grid_color: Color::rgba(148, 163, 184, 34),
                            grid_lines: 2,
                            series: self.sparklines.clone(),
                        });
                        // Compact color-coded legend along top edge of sparkline slot
                        scene.push_clip(r);
                        let mut lx = r.x + 8.0;
                        let ly = r.y + 3.0;
                        for s in &self.sparklines {
                            if lx + 28.0 > r.x + r.w {
                                break;
                            }
                            scene.push_circle(
                                [lx + 3.5, ly + 5.0],
                                3.0,
                                s.stroke_color,
                                0.0,
                                Color::TRANSPARENT,
                            );
                            scene.push_text(
                                [lx + 9.0, ly],
                                &s.label,
                                FontFamily::Mono,
                                9.5,
                                Color::from_hex(0xCBD5E1),
                                None,
                            );
                            lx += (s.label.chars().count() as f64) * 6.2 + 20.0;
                        }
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
                            FontFamily::MonoBold,
                            14.0,
                            m.accent,
                            None,
                        );
                        scene.pop_clip();
                    }
                }
                CardSlot::CodePane => {
                    let lang = self
                        .code_language
                        .resolve(self.live_shader_editor, &self.code_lines);
                    emit_code_pane_with_selection(
                        scene,
                        r,
                        &self.code_lines,
                        lang,
                        self.cursor(),
                        self.code_selection(),
                        self.code_scroll_line,
                        is_editing_code,
                        self.live_shader_editor && self.shader_error.is_some(),
                    );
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

        // Crisp interactive left-input & right-output port sockets on Meso & Micro cards
        if solved.tier != SemanticTier::Macro {
            let in_pt = self.input_port_world();
            let out_pt = self.output_port_world();
            let sock_r = if is_selected { 5.5 } else { 4.5 };
            let sock_border = if is_selected {
                Color::from_hex(0x38BDF8)
            } else {
                Color::from_hex(0x475569)
            };
            scene.push_circle(in_pt, sock_r, Color::from_hex(0x0F172A), 1.5, sock_border);
            scene.push_circle(
                out_pt,
                sock_r,
                if is_selected {
                    Color::from_hex(0x0284C7)
                } else {
                    Color::from_hex(0x1E293B)
                },
                1.5,
                sock_border,
            );
        }
    }

    /// World coordinates of this card's left-center input port socket.
    #[inline]
    pub fn input_port_world(&self) -> [f64; 2] {
        [self.rect.x, self.rect.y + self.rect.h * 0.5]
    }

    /// World coordinates of this card's right-center output port socket.
    #[inline]
    pub fn output_port_world(&self) -> [f64; 2] {
        [self.rect.right(), self.rect.y + self.rect.h * 0.5]
    }

    /// Ultra-dense overview LOD (`screen_w < COMPACT_LOD_SCREEN_WIDTH_PX`): emits 3 unclipped
    /// SDF primitives (shell, accent header strip, inner block) so 1,000+ overview cards merge
    /// into ONE hardware-instanced `pass.draw(0..6, 0..N)` GPU call.
    pub fn emit_compact_lod(&self, scene: &mut Scene, is_selected: bool) {
        let accent = self.effective_accent();
        let border_color = if is_selected {
            Color::from_hex(0x38BDF8)
        } else {
            accent.with_alpha(150)
        };
        let border_w = if is_selected { 6.0 } else { 3.5 };
        scene.push_rounded_rect(
            self.rect,
            16.0,
            Color::from_hex(0x161E2E),
            border_w,
            border_color,
        );
        let pad = (self.rect.w * 0.08).clamp(8.0, 22.0);
        let strip_h = (self.rect.h * 0.24).clamp(18.0, 56.0);
        scene.push_rounded_rect(
            WorldRect::new(
                self.rect.x + pad,
                self.rect.y + pad,
                (self.rect.w - pad * 2.0).max(8.0),
                strip_h,
            ),
            8.0,
            accent.with_alpha(210),
            0.0,
            Color::TRANSPARENT,
        );
        let body_y = self.rect.y + pad + strip_h + pad * 0.65;
        let body_h = (self.rect.bottom() - pad - body_y).max(0.0);
        if body_h > 10.0 {
            scene.push_rounded_rect(
                WorldRect::new(
                    self.rect.x + pad,
                    body_y,
                    (self.rect.w - pad * 2.0).max(8.0),
                    body_h,
                ),
                8.0,
                Color::from_hex(0x1E293B),
                0.0,
                Color::TRANSPARENT,
            );
        }
    }

    pub fn hit_test(&self, world_pt: [f64; 2]) -> Option<CardHitZone> {
        if let Some(solved) = &self.last_solved {
            if solved.tier != SemanticTier::Macro {
                let out_pt = self.output_port_world();
                let odx = world_pt[0] - out_pt[0];
                let ody = world_pt[1] - out_pt[1];
                if odx * odx + ody * ody <= PORT_HIT_RADIUS * PORT_HIT_RADIUS {
                    return Some(CardHitZone::OutputPort);
                }
                let in_pt = self.input_port_world();
                let idx = world_pt[0] - in_pt[0];
                let idy = world_pt[1] - in_pt[1];
                if idx * idx + idy * idy <= PORT_HIT_RADIUS * PORT_HIT_RADIUS {
                    return Some(CardHitZone::InputPort);
                }
            }
        }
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

/// Multi-card spatial workspace coordinating `drape-core` layout, edges, multi-select,
/// labeled group frames, snap guides, and hit-testing.
pub struct SpatialWorkspace {
    pub cards: Vec<CanvasCard>,
    pub edges: Vec<CanvasEdge>,
    pub groups: Vec<CardGroup>,
    /// Primary focused card index (kept in sync with `selected_cards` for backwards compatibility).
    pub selected_card: Option<usize>,
    /// Full set of selected card indices (supports `Shift+Click` and marquee multi-select).
    pub selected_cards: Vec<usize>,
    pub editing_code_card: Option<usize>,
    /// Active drag-snap alignment guides emitted on top of cards while dragging.
    pub active_snap_guides: Vec<SnapGuide>,
    /// Active world-space marquee selection rectangle while `Shift+Drag`ging empty canvas.
    pub active_marquee: Option<WorldRect>,
    /// Active glowing Bezier wire preview while dragging from a card's output port (`SPEC-019`).
    pub active_wire_preview: Option<WirePreview>,
    spatial_index: SpatialGridIndex,
    last_camera_zoom: f64,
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
            groups: Vec::new(),
            selected_card: None,
            selected_cards: Vec::new(),
            editing_code_card: None,
            active_snap_guides: Vec::new(),
            active_marquee: None,
            active_wire_preview: None,
            spatial_index: SpatialGridIndex::default(),
            last_camera_zoom: 1.0,
        }
    }

    // --- Interactive Port-to-Port Bezier Wire Authoring (SPEC-019) ---

    /// Connect `(from, to)` with a directed Bezier edge, or remove it if an identical edge
    /// already exists (toggle semantics). Rejects self-loops and out-of-bounds indices.
    /// Returns `Some(true)` if added, `Some(false)` if removed, or `None` if invalid.
    pub fn connect_or_toggle_edge(
        &mut self,
        from: usize,
        to: usize,
        color: Color,
        thickness: f64,
    ) -> Option<bool> {
        if from == to || from >= self.cards.len() || to >= self.cards.len() {
            return None;
        }
        if let Some(pos) = self.edges.iter().position(|e| e.from == from && e.to == to) {
            self.edges.remove(pos);
            Some(false)
        } else {
            self.edges.push(CanvasEdge {
                from,
                to,
                color,
                thickness: thickness.max(1.0),
            });
            Some(true)
        }
    }

    /// Find a target card whose `InputPort` is within snap radius of `world_pt` (excluding `exclude_card`).
    pub fn hit_test_input_port(&self, world_pt: [f64; 2], exclude_card: usize) -> Option<usize> {
        let snap_r2 = (PORT_HIT_RADIUS * 1.8) * (PORT_HIT_RADIUS * 1.8);
        for (idx, card) in self.cards.iter().enumerate().rev() {
            if idx == exclude_card {
                continue;
            }
            let p = card.input_port_world();
            let dx = world_pt[0] - p[0];
            let dy = world_pt[1] - p[1];
            if dx * dx + dy * dy <= snap_r2 {
                return Some(idx);
            }
        }
        None
    }

    fn emit_wire_preview(preview: WirePreview, scene: &mut Scene) {
        let p0 = preview.start;
        let p3 = preview.end;
        let dx = (p3[0] - p0[0]).abs().max(90.0) * 0.45;
        let p1 = [p0[0] + dx, p0[1]];
        let p2 = [p3[0] - dx, p3[1]];
        let col = if preview.snapped_target.is_some() {
            Color::from_hex(0x22C55E)
        } else {
            Color::from_hex(0x38BDF8)
        };
        scene.push_directed_cubic_bezier(p0, p1, p2, p3, 3.2, col, 13.0);
        scene.push_circle(p0, 6.0, col, 1.8, Color::from_hex(0x0F172A));
        if preview.snapped_target.is_some() {
            scene.push_circle(p3, 7.5, col.with_alpha(95), 2.0, col);
        }
    }

    /// Rebuild the uniform `SpatialGridIndex` from current card bounds (`O(N)`).
    pub fn rebuild_spatial_index(&mut self) {
        self.spatial_index.rebuild(&self.cards);
    }

    /// Borrow the underlying `SpatialGridIndex` for diagnostics or custom queries.
    pub fn spatial_index(&self) -> &SpatialGridIndex {
        &self.spatial_index
    }

    /// `O(1)` average point hit-test via `SpatialGridIndex` (falls back to linear scan if index
    /// has not been built or card count changed).
    pub fn hit_test_indexed(&self, world_pt: [f64; 2]) -> Option<CardHit> {
        if self.spatial_index.indexed_cards() == self.cards.len() && self.spatial_index.cell_count() > 0 {
            self.spatial_index.hit_test_cards(&self.cards, world_pt)
        } else {
            self.hit_test(world_pt)
        }
    }

    /// Query card indices visible inside `(camera, viewport)` expanded by `margin_world`.
    pub fn query_visible_cards(
        &self,
        camera: &Camera2D,
        viewport: Viewport,
        margin_world: f64,
    ) -> Vec<usize> {
        let vis_rect = camera.visible_world_rect(viewport).expand(margin_world.max(0.0));
        if self.spatial_index.indexed_cards() == self.cards.len() && self.spatial_index.cell_count() > 0 {
            self.spatial_index.query_rect(&self.cards, vis_rect)
        } else {
            self.cards
                .iter()
                .enumerate()
                .filter_map(|(i, c)| rect_intersects(c.rect, vis_rect).then_some(i))
                .collect()
        }
    }

    /// Solve `drape-core` layouts ONLY for cards visible inside `(camera, viewport)` (using
    /// `SpatialGridIndex`), returning `(total_solve_us, solved_card_count)`.
    pub fn solve_visible(
        &mut self,
        engine: &mut DrapeLayoutEngine,
        camera: &Camera2D,
        viewport: Viewport,
    ) -> (f64, usize) {
        self.last_camera_zoom = camera.zoom;
        self.rebuild_spatial_index();
        let margin = (48.0 / camera.zoom.max(0.05)).min(600.0);
        let visible = self.query_visible_cards(camera, viewport, margin);
        let mut total_us = 0.0;
        let mut solved_count = 0usize;
        for &idx in &visible {
            let card = &mut self.cards[idx];
            // Ultra-dense overview cards render compact SDF LOD without running drape-core
            if card.rect.w * camera.zoom < COMPACT_LOD_SCREEN_WIDTH_PX {
                continue;
            }
            let solved = card.solve(engine, camera);
            total_us += solved.solve_us;
            solved_count += 1;
        }
        (total_us, solved_count)
    }

    /// Emit only visible groups, edges, and cards inside `(camera, viewport)` into `scene`.
    /// Returns the number of visible cards emitted.
    pub fn emit_visible(&self, camera: &Camera2D, viewport: Viewport, scene: &mut Scene) -> usize {
        let zoom = camera.zoom;
        let margin = (48.0 / zoom.max(0.05)).min(600.0);
        let vis_rect = camera.visible_world_rect(viewport).expand(margin);
        let visible = self.query_visible_cards(camera, viewport, margin);
        let selected_set = self.selected_indices();

        // 1. Visible group frames behind edges & cards (single O(N) pass per group)
        for group in &self.groups {
            let Some((bounds, count)) = group.compute_bounds_and_count(&self.cards) else {
                continue;
            };
            if !rect_intersects(bounds, vis_rect) {
                continue;
            }
            let highlighted = !selected_set.is_empty()
                && selected_set.iter().any(|&i| {
                    self.cards
                        .get(i)
                        .is_some_and(|c| group.card_ids.iter().any(|id| id == &c.id))
                });
            group.emit_with_bounds(bounds, count, zoom, highlighted, scene);
        }

        // 2. Visible directed Bezier edges (skip edges whose bounding box misses viewport)
        let compact_edges = zoom < 0.16;
        for edge in &self.edges {
            let (Some(src), Some(dst)) = (self.cards.get(edge.from), self.cards.get(edge.to))
            else {
                continue;
            };
            let p0 = [src.rect.x + src.rect.w, src.rect.y + src.rect.h * 0.5];
            let p3 = [dst.rect.x - 1.5, dst.rect.y + dst.rect.h * 0.5];
            let dx = (p3[0] - p0[0]).abs().max(90.0) * 0.45;
            let p1 = [p0[0] + dx, p0[1]];
            let p2 = [p3[0] - dx, p3[1]];
            let ex0 = p0[0].min(p1[0]).min(p2[0]).min(p3[0]);
            let ex1 = p0[0].max(p1[0]).max(p2[0]).max(p3[0]);
            let ey0 = p0[1].min(p1[1]).min(p2[1]).min(p3[1]);
            let ey1 = p0[1].max(p1[1]).max(p2[1]).max(p3[1]);
            if !rect_intersects(
                WorldRect::new(ex0, ey0, (ex1 - ex0).max(1.0), (ey1 - ey0).max(1.0)),
                vis_rect,
            ) {
                continue;
            }
            if compact_edges {
                scene.push_polyline(vec![p0, p3], edge.thickness.max(4.0), edge.color.with_alpha(155), Vec::new());
            } else {
                let arrow_size = (edge.thickness * 4.0).clamp(10.0, 16.0);
                scene.push_directed_cubic_bezier(p0, p1, p2, p3, edge.thickness, edge.color, arrow_size);
                scene.push_circle(p0, 4.5, edge.color, 1.5, Color::from_hex(0x0F172A));
            }
        }

        // 3. Visible cards in z-order (ultra-dense overview uses single-batch instanced SDF LOD)
        for &idx in &visible {
            let card = &self.cards[idx];
            let is_sel = self.is_card_selected(idx);
            if card.rect.w * zoom < COMPACT_LOD_SCREEN_WIDTH_PX {
                card.emit_compact_lod(scene, is_sel);
            } else {
                card.emit_to_scene(scene, is_sel, self.editing_code_card == Some(idx));
            }
        }

        // 4. Multi-card selection outline + snap guides + marquee
        if selected_set.len() >= 2 {
            if let Some(bounds) = self.bounds_for_indices(&selected_set) {
                emit_multi_selection_bounds(scene, bounds, selected_set.len(), zoom);
            }
        }
        emit_snap_guides(scene, &self.active_snap_guides, zoom);
        if let Some(preview) = self.active_wire_preview {
            Self::emit_wire_preview(preview, scene);
        }
        if let Some(marquee) = self.active_marquee {
            emit_marquee(scene, marquee, zoom);
        }

        visible.len()
    }

    /// Solve and emit ONLY viewport-visible cards using `SpatialGridIndex`.
    pub fn solve_and_emit_visible(
        &mut self,
        engine: &mut DrapeLayoutEngine,
        camera: &Camera2D,
        viewport: Viewport,
        scene: &mut Scene,
    ) -> (f64, usize) {
        let (solve_us, solved) = self.solve_visible(engine, camera, viewport);
        let _ = self.emit_visible(camera, viewport, scene);
        (solve_us, solved)
    }

    // --- Multi-Card Selection & Bulk Operations (SPEC-017) ---

    /// Return `true` if `idx` is part of the active selection (single or multi).
    pub fn is_card_selected(&self, idx: usize) -> bool {
        self.selected_card == Some(idx) || self.selected_cards.contains(&idx)
    }

    /// Normalized sorted & deduplicated list of currently selected valid card indices.
    pub fn selected_indices(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .selected_cards
            .iter()
            .copied()
            .filter(|&i| i < self.cards.len())
            .collect();
        if let Some(p) = self.selected_card {
            if p < self.cards.len() && !out.contains(&p) {
                out.push(p);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Select a single card, replacing any prior multi-selection.
    pub fn select_single(&mut self, idx: usize) {
        if idx < self.cards.len() {
            self.selected_card = Some(idx);
            self.selected_cards.clear();
            self.selected_cards.push(idx);
        }
    }

    /// Toggle `idx` in/out of the active selection (`Shift+Click`).
    pub fn toggle_select(&mut self, idx: usize) {
        if idx >= self.cards.len() {
            return;
        }
        let mut current = self.selected_indices();
        if let Some(pos) = current.iter().position(|&i| i == idx) {
            current.remove(pos);
            self.selected_cards = current;
            self.selected_card = self.selected_cards.last().copied();
        } else {
            current.push(idx);
            current.sort_unstable();
            self.selected_cards = current;
            self.selected_card = Some(idx);
        }
    }

    /// Clear all selected cards.
    pub fn clear_selection(&mut self) {
        self.selected_card = None;
        self.selected_cards.clear();
    }

    /// Select every card in the workspace (`Ctrl+A`).
    pub fn select_all(&mut self) {
        self.selected_cards = (0..self.cards.len()).collect();
        self.selected_card = self.selected_cards.last().copied();
    }

    /// Select all cards whose `rect` intersects `marquee` (merging if `additive` is `true`).
    pub fn select_in_marquee(&mut self, marquee: WorldRect, additive: bool) -> Vec<usize> {
        let mut next = if additive {
            self.selected_indices()
        } else {
            Vec::new()
        };
        for (idx, card) in self.cards.iter().enumerate() {
            if rect_intersects(card.rect, marquee) && !next.contains(&idx) {
                next.push(idx);
            }
        }
        next.sort_unstable();
        self.selected_cards = next.clone();
        self.selected_card = self.selected_cards.last().copied();
        next
    }

    /// Tight union bounding box of the currently selected cards, or `None` if nothing is selected.
    pub fn selected_bounds(&self) -> Option<WorldRect> {
        let indices = self.selected_indices();
        self.bounds_for_indices(&indices)
    }

    /// Tight union bounding box for an arbitrary slice of card indices.
    pub fn bounds_for_indices(&self, indices: &[usize]) -> Option<WorldRect> {
        let mut iter = indices.iter().filter_map(|&i| self.cards.get(i));
        let first = iter.next()?.rect;
        Some(iter.fold(first, |acc, c| acc.union(c.rect)))
    }

    /// Translate all currently selected cards rigidly by `(dx, dy)`.
    pub fn translate_selected(&mut self, dx: f64, dy: f64) {
        let indices = self.selected_indices();
        self.translate_indices(&indices, dx, dy);
    }

    /// Translate a specific set of card indices rigidly by `(dx, dy)`.
    pub fn translate_indices(&mut self, indices: &[usize], dx: f64, dy: f64) {
        for &idx in indices {
            if let Some(card) = self.cards.get_mut(idx) {
                card.translate(dx, dy);
            }
        }
    }

    // --- Labeled Card Groups (SPEC-017) ---

    /// Group all currently selected cards into a labeled `CardGroup` frame (`Ctrl+G`).
    /// Returns the new group's index, or `None` if no cards are selected.
    pub fn group_selected(
        &mut self,
        title: Option<String>,
        accent: Option<Color>,
    ) -> Option<usize> {
        let indices = self.selected_indices();
        if indices.is_empty() {
            return None;
        }
        let card_ids: Vec<String> = indices
            .iter()
            .filter_map(|&i| self.cards.get(i).map(|c| c.id.clone()))
            .collect();
        // Remove these cards from any prior groups so membership stays flat & unambiguous
        for g in &mut self.groups {
            g.card_ids.retain(|id| !card_ids.contains(id));
        }
        self.groups.retain(|g| !g.card_ids.is_empty());

        let num = self.groups.len() + 1;
        let id = format!("group_{num}");
        let resolved_title = title.unwrap_or_else(|| format!("Group {num}"));
        let resolved_accent = accent.unwrap_or_else(|| {
            Color::from_hex(GROUP_ACCENT_PALETTE[(num - 1) % GROUP_ACCENT_PALETTE.len()])
        });
        self.groups
            .push(CardGroup::new(id, resolved_title, resolved_accent, card_ids));
        Some(self.groups.len() - 1)
    }

    /// Remove currently selected cards from any group frames (deleting empty frames; `Ctrl+Shift+G`).
    /// Returns the number of card memberships removed.
    pub fn ungroup_selected(&mut self) -> usize {
        let selected_ids: Vec<String> = self
            .selected_indices()
            .iter()
            .filter_map(|&i| self.cards.get(i).map(|c| c.id.clone()))
            .collect();
        if selected_ids.is_empty() {
            return 0;
        }
        let mut removed = 0usize;
        for g in &mut self.groups {
            let before = g.card_ids.len();
            g.card_ids.retain(|id| !selected_ids.contains(id));
            removed += before - g.card_ids.len();
        }
        self.groups.retain(|g| !g.card_ids.is_empty());
        removed
    }

    /// Return all card indices belonging to `groups[group_index]`.
    pub fn group_member_indices(&self, group_index: usize) -> Vec<usize> {
        let Some(group) = self.groups.get(group_index) else {
            return Vec::new();
        };
        self.cards
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| {
                if group.card_ids.iter().any(|id| id == &c.id) {
                    Some(idx)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Return the fitted world bounds for `groups[group_index]`.
    pub fn group_bounds(&self, group_index: usize) -> Option<WorldRect> {
        self.groups.get(group_index)?.compute_bounds(&self.cards)
    }

    /// Translate every member card inside `groups[group_index]` by `(dx, dy)`.
    pub fn translate_group(&mut self, group_index: usize, dx: f64, dy: f64) {
        let members = self.group_member_indices(group_index);
        self.translate_indices(&members, dx, dy);
    }

    /// Hit-test group headers in reverse order (front-most group wins).
    pub fn hit_test_group_header(&self, world_pt: [f64; 2]) -> Option<usize> {
        for (idx, group) in self.groups.iter().enumerate().rev() {
            if let Some(bounds) = group.compute_bounds(&self.cards) {
                let hdr = CardGroup::header_rect(bounds);
                if rect_contains(hdr, world_pt) {
                    return Some(idx);
                }
            }
        }
        None
    }

    // --- Snap Alignment Engine (SPEC-017) ---

    /// Compute alignment snaps for a moving bounding box (`moving_indices` excluded from peers).
    pub fn compute_snap_for_indices(
        &self,
        moving_indices: &[usize],
        candidate_bounds: WorldRect,
        camera_zoom: f64,
    ) -> SnapResult {
        let peers: Vec<WorldRect> = self
            .cards
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                if moving_indices.contains(&i) {
                    None
                } else {
                    Some(c.rect)
                }
            })
            .collect();
        let threshold_world = (SNAP_THRESHOLD_PX / camera_zoom.max(0.1)).clamp(2.0, 48.0);
        compute_snap_for_rect(candidate_bounds, &peers, threshold_world)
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

    /// Hot-recompile any dirty `live_shader_editor` cards in the workspace.
    pub fn compile_dirty_shaders<C: ShaderCompiler>(
        &mut self,
        compiler: &mut C,
    ) -> Vec<(String, Result<ShaderId, String>)> {
        let mut results = Vec::new();
        for card in &mut self.cards {
            if let Some(res) = card.compile_if_dirty(compiler) {
                results.push((card.id.clone(), res));
            }
        }
        results
    }

    /// Re-solve `drape-core` layouts for all cards and return total solve time in microseconds.
    pub fn solve_all(&mut self, engine: &mut DrapeLayoutEngine, camera: &Camera2D) -> f64 {
        self.last_camera_zoom = camera.zoom;
        let mut total_us = 0.0;
        for card in &mut self.cards {
            let solved = card.solve(engine, camera);
            total_us += solved.solve_us;
        }
        total_us
    }

    /// Emit already-solved group frames, edges, cards, multi-selection bounds, snap guides,
    /// and marquee overlay into `scene` without re-running `drape-core`.
    pub fn emit_cached(&self, scene: &mut Scene) {
        // 1. Draw labeled group frames strictly behind edges and cards
        let selected_set = self.selected_indices();
        for group in &self.groups {
            let highlighted = self.cards.iter().enumerate().any(|(i, c)| {
                selected_set.contains(&i) && group.card_ids.iter().any(|id| id == &c.id)
            });
            group.emit_to_scene(&self.cards, self.last_camera_zoom, highlighted, scene);
        }

        // 2. Draw directed Bezier graph edges behind cards (source port dot + analytic arrowhead)
        for edge in &self.edges {
            let (Some(src), Some(dst)) = (self.cards.get(edge.from), self.cards.get(edge.to))
            else {
                continue;
            };
            let p0 = [src.rect.x + src.rect.w, src.rect.y + src.rect.h * 0.5];
            let p3 = [dst.rect.x - 1.5, dst.rect.y + dst.rect.h * 0.5];
            let dx = (p3[0] - p0[0]).abs().max(90.0) * 0.45;
            let p1 = [p0[0] + dx, p0[1]];
            let p2 = [p3[0] - dx, p3[1]];
            let arrow_size = (edge.thickness * 4.0).clamp(10.0, 16.0);
            scene.push_directed_cubic_bezier(p0, p1, p2, p3, edge.thickness, edge.color, arrow_size);
            scene.push_circle(p0, 4.5, edge.color, 1.5, Color::from_hex(0x0F172A));
        }

        // 3. Draw cards in z-order (ultra-dense overview uses single-batch instanced SDF LOD)
        for (idx, card) in self.cards.iter().enumerate() {
            let is_sel = self.is_card_selected(idx);
            if card.rect.w * self.last_camera_zoom < COMPACT_LOD_SCREEN_WIDTH_PX {
                card.emit_compact_lod(scene, is_sel);
            } else {
                card.emit_to_scene(scene, is_sel, self.editing_code_card == Some(idx));
            }
        }

        // 4. Multi-card dashed selection bounds pill when 2+ cards are selected
        if selected_set.len() >= 2 {
            if let Some(bounds) = self.bounds_for_indices(&selected_set) {
                emit_multi_selection_bounds(scene, bounds, selected_set.len(), self.last_camera_zoom);
            }
        }

        // 5. Active drag snap alignment guides, live wire preview, and marquee on top
        emit_snap_guides(scene, &self.active_snap_guides, self.last_camera_zoom);
        if let Some(preview) = self.active_wire_preview {
            Self::emit_wire_preview(preview, scene);
        }
        if let Some(marquee) = self.active_marquee {
            emit_marquee(scene, marquee, self.last_camera_zoom);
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

    /// Return the tight world-space bounding box enclosing all cards, or `None` if empty.
    pub fn bounds(&self) -> Option<WorldRect> {
        let mut iter = self.cards.iter();
        let first = iter.next()?.rect;
        Some(iter.fold(first, |acc, c| acc.union(c.rect)))
    }

    /// Export this workspace's card geometry and `camera` to a versioned JSON string.
    pub fn export_layout_json(&self, camera: &Camera2D) -> String {
        crate::persist::WorkspaceLayoutSnapshot::from_workspace(self, camera).to_json()
    }

    /// Parse a versioned JSON layout string and restore matching cards + camera.
    pub fn import_layout_json(&mut self, json: &str) -> Result<Camera2D, String> {
        let snap = crate::persist::WorkspaceLayoutSnapshot::from_json(json)?;
        snap.apply_to_workspace(self)
    }

    /// Atomically save this workspace's card geometry and `camera` to a JSON file.
    pub fn save_layout_file(
        &self,
        path: impl AsRef<std::path::Path>,
        camera: &Camera2D,
    ) -> Result<(), String> {
        crate::persist::WorkspaceLayoutSnapshot::from_workspace(self, camera).save_to_file(path)
    }

    /// Load a JSON layout file and restore matching cards + camera.
    pub fn load_layout_file(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<Camera2D, String> {
        let snap = crate::persist::WorkspaceLayoutSnapshot::load_from_file(path)?;
        snap.apply_to_workspace(self)
    }

    /// Build a realistic 3-node Taut-inspired demo canvas for interactive and headless tests.
    pub fn demo_taut_workspace(status_shader: Option<ShaderId>) -> Self {
        let mut ws = Self::new();

        let mut c0 = CanvasCard::new(
            "source",
            "taut::source",
            "reactor lvl 0 · landlock baseline",
            WorldRect::new(-610.0, -185.0, 380.0, 370.0),
            CardStatus::Running,
        );
        c0.badges = vec!["pid 4821".into(), "root".into()];
        c0.metrics = vec![
            CardMetric::new("CPU", "1.4 ms", Color::from_hex(0x38BDF8)),
            CardMetric::new("MEM", "12.8 MB", Color::from_hex(0x22C55E)),
            CardMetric::new("LEASES", "2 active", Color::from_hex(0xF59E0B)),
        ];
        c0.sparklines = vec![
            SparklineSeries::new(
                "CPU",
                vec![0.8, 1.1, 1.0, 1.6, 2.2, 1.8, 1.3, 1.9, 1.4, 1.5, 1.4],
                Color::from_hex(0x38BDF8),
            ),
            SparklineSeries::new(
                "MEM",
                vec![10.4, 10.9, 11.2, 11.8, 12.1, 12.0, 12.4, 12.6, 12.7, 12.8, 12.8],
                Color::from_hex(0x22C55E),
            ),
        ];
        c0.code_lines = vec![
            "pull_granted -> transform".into(),
            "react(t=10, m=0) x=42".into(),
            "checkpoint saved #18".into(),
        ];
        c0.shader_id = status_shader;

        let mut c1 = CanvasCard::new(
            "shader",
            "wgsl::plasma",
            "live WGSL · click code to edit",
            WorldRect::new(-185.0, -210.0, 440.0, 420.0),
            CardStatus::Running,
        );
        c1.badges = vec!["live wgsl".into()];
        c1.extra_badge_accent = Some(Color::from_hex(0xA78BFA));
        c1.metrics = vec![
            CardMetric::new("STAGE", "frag", Color::from_hex(0x38BDF8)),
            CardMetric::new("PASS", "single", Color::from_hex(0x22C55E)),
            CardMetric::new("HOT", "live", Color::from_hex(0xA78BFA)),
        ];
        c1.set_shader_source(LIVE_PLASMA_SHADER_WGSL);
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

/// Default live-editable WGSL fragment shader for `gesso_demo`'s shader editor card.
pub const LIVE_PLASMA_SHADER_WGSL: &str = r#"fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let w1 = sin(uv.x * 9.0 + u.time * 2.1);
    let w2 = cos(uv.y * 7.0 - u.time * 1.7);
    let glow = 0.5 + 0.5 * sin((w1 + w2) * 1.6);
    let c = mix(vec3<f32>(0.06, 0.55, 0.85), vec3<f32>(0.78, 0.25, 0.95), glow);
    return vec4<f32>(c, 1.0);
}"#;

#[inline]
fn local_to_world(card: WorldRect, r: LayoutRect) -> WorldRect {
    WorldRect::new(card.x + r.x as f64, card.y + r.y as f64, r.w as f64, r.h as f64)
}

#[inline]
fn rect_contains(r: WorldRect, p: [f64; 2]) -> bool {
    p[0] >= r.x && p[0] <= r.x + r.w && p[1] >= r.y && p[1] <= r.y + r.h
}
