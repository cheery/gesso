# SPEC-017 — Canvas-Scale Spatial Editing & Live-Code Selection / Undo

- **Work item:** `WRK-019`
- **Status:** verified
- **Depends on:** `specs/003-semantic-zoom-drape-cards-and-window-shell.md`, `specs/010-spatial-navigation-minimap-and-persistence.md`, `specs/012-live-code-surface-syntax-cursor-scroll-clipboard.md`

## Problem & Scope

Working productively with 15–100+ spatial cards and editing WGSL or config buffers inside `Micro` cards requires core spatial and text editing primitives directly inside Gesso's headless `gesso-layout` engine and thin `gesso-window` shell:

1. **Multi-card selection & bulk move**:
   - `Shift+Click` toggles individual cards in/out of the active selection set; `Shift+Left-Drag` on empty canvas draws a translucent marquee rectangle selecting all intersecting cards; `Ctrl+A` (when not editing code) selects all cards.
   - Dragging any selected card translates all selected cards rigidly as a unit; `SpatialWorkspace::selected_card` remains synced as the primary focus card for 100% backwards compatibility.
2. **Labeled card group frames with semantic zoom**:
   - `CardGroup` groups member cards by stable card ID (`Ctrl+G` groups current selection, `Ctrl+Shift+G` ungroups).
   - Frame bounds dynamically fit member cards plus padding; dragging a group header translates all member cards together; double-clicking a group header smoothly zooms to fit the cluster.
   - Semantic zoom adapts frame presentation: at `Macro` zoom (`zoom < 0.55` or narrow screen width), frames emphasize a crisp cluster title banner + member count; at `Meso`/`Micro` zoom, frames render a subtle tinted backdrop + corner label pill behind edges and cards.
   - Optional group persistence inside `WorkspaceLayoutSnapshot` (`crates/gesso-layout/src/persist.rs`) while remaining backwards-compatible with existing v1 layout JSON files.
3. **Snap-to-alignment guides**:
   - Pure `f64` deterministic alignment solver (`compute_snap_for_rect`) snapping moving single cards, multi-selections, or group frames against non-moving peer cards across left/right/centerX and top/bottom/centerY edges within `8.0 / camera.zoom` world units (temporarily disabled while holding `Alt`).
   - Emits crisp dashed alignment guide lines in `GessoPipeline`'s single render pass (`emit_snap_guides`).
   - Interactive dragging accumulates raw unsnapped pointer deltas and applies snap offsets per frame so cards glide cleanly off snap lines without permanent drift.
4. **Live-code text selection & undo/redo (`Micro` `CodePane`)**:
   - Unicode-safe `CodeSelection` (`anchor`, `head`) driven by `Shift+Arrows`/`Shift+Home`/`Shift+End`/`Shift+PageUp`/`Shift+PageDown`, `Ctrl+A` (select all), and pointer click-drag inside `CodePane`.
   - Selection-aware `Ctrl+C` (copy selection or all), `Ctrl+X` (cut selection or line), `Ctrl+V` (replace selection), typing, `Backspace`, `Delete`, and `Enter`, with translucent selection highlight rectangles rendered behind syntax-highlighted tokens.
   - Bounded 128-step `CodeHistory` undo/redo stack (`Ctrl+Z`, `Ctrl+Shift+Z`, `Ctrl+Y`) treating multi-character pastes (`edit_insert_str`) as single atomic undo transactions and triggering live WGSL recompile (`shader_dirty`) on undo/redo.

Zero new external Rust crates are added (`--offline` build preserved); `crates/gesso-core` remains 100% display-free.

## Invariants & Worked Examples

### Spatial & Editor Invariants

1. **Backwards-compatible selection union**: `SpatialWorkspace::is_card_selected(idx)` returns `true` for both `selected_card == Some(idx)` and `selected_cards.contains(&idx)` so single-card callers continue working identically.
2. **Rigid bulk translation**: translating a multi-selection or group by `(dx, dy)` shifts every member card by the exact same `(dx, dy)` with zero relative drift.
3. **Snap idempotence & non-self-snapping**: `compute_snap_for_rect` never snaps a card against itself or against sibling cards moving in the same multi-selection/group; applying `(res.dx, res.dy)` aligns the snapped edge to within `1e-9` world units.
4. **Unicode-safe selection & atomic paste undo**: all `CodeSelection` column indices are Unicode scalar offsets; deleting or replacing a multi-line selection never splits a UTF-8 codepoint; `edit_insert_str` records exactly one undo entry; `undo` -> `redo` restores byte-exact `code_lines`, `cursor`, and `selection_anchor`.
5. **Single-pass visual order**: `CardGroup` backdrops render strictly behind directed Bezier edges and cards; marquee rectangles and alignment snap guides render cleanly above cards inside the same `wgpu::RenderPass`.

### Worked Examples (Mandatory Automated Verification)

#### Example 1 — Multi-Select, Marquee Intersection & Rigid Bulk Move (`crates/gesso-layout/`)
- Arrange 4 cards in a 2x2 grid (`a`, `b`, `c`, `d`).
- `Shift+Click` (`toggle_select`) selects `a` and `c`; `select_in_marquee` over the top row selects `a` and `b` (`additive=false`), then additive marquee over `d` yields `[a, b, d]`.
- `translate_selected(45.0, -30.0)` shifts `a`, `b`, `d` by exact `(45.0, -30.0)` while leaving `c` untouched.

#### Example 2 — Card Group Frames, Header Drag & Persistence Round-Trip (`crates/gesso-layout/`)
- Group `a` and `b` into `"Compute Cluster"` via `workspace.group_selected(...)`.
- Verify `compute_bounds` strictly encloses both cards with padding; `hit_test_group_header` hits the top header strip; `translate_group(0, 120.0, 60.0)` shifts both member cards identically and updates bounds.
- Export and re-import `WorkspaceLayoutSnapshot` JSON verifying group IDs, titles, colors, and member card IDs round-trip cleanly alongside card rects, while legacy v1 JSON without `"groups"` still parses cleanly.

#### Example 3 — Deterministic Edge & Center Snap Alignment Solver (`crates/gesso-layout/`)
- Static peer card at `(400.0, 100.0, 320.0, 240.0)` (center `(560.0, 220.0)`).
- Moving card at `(404.5, 96.0, 300.0, 240.0)` with `threshold = 8.0` snaps by `dx = -4.5` (aligning left edge to `400.0`) and `dy = +4.0` (aligning top edge to `100.0`), emitting 1 vertical and 1 horizontal `SnapGuide`.
- Moving card near peer's horizontal center (`cx = 563.0`, left `413.0` far from `400.0`) snaps `centerX` to `560.0` (`dx = -3.0`, `SnapKind::Center`).
- Moving card `20.0` units away (`> threshold`) returns `dx = 0.0, dy = 0.0` and empty `guides`.

#### Example 4 — Live-Code Multi-Line Selection, Clipboard Replacement & Undo/Redo (`crates/gesso-layout/`)
- Initialize a live WGSL `CanvasCard` with 4 lines including multi-byte UTF-8 (`// αβγ`).
- Select across lines using `Shift+Right` / `Shift+Down` (`move_cursor_*_ext(true)`) and drag (`extend_selection_to_world_point`), verify `selected_code_text()` matches exact Unicode slice.
- Replace selection with multi-line paste via `edit_insert_str("let x = 1.0;\nlet y = 2.0;")`, verify 1 `edit_undo()` restores exact pre-paste text + selection and marks `shader_dirty = true`, and `edit_redo()` restores the pasted text identically.
- Verify `Ctrl+A` (`select_all_code`) + `Backspace` clears to `[""]`, and `edit_undo()` restores the full buffer cleanly.

#### Example 5 — Headless Golden Visual Render (`crates/gesso-layout/`)
- Render a multi-card workspace containing two labeled `CardGroup` frames (at `Macro` overview and `Micro` editing zoom), a multi-card selection with an active marquee box, dashed vertical/horizontal alignment snap guides, and a `Micro` WGSL card with active multi-line syntax-highlighted text selection on both Intel Arc Vulkan (`Auto`) and Mesa `llvmpipe` (`SoftwareFallback`). Assert non-trivial pixel signatures for group frames, snap guides, marquee, and code selection highlight, and visually inspect the rendered PNGs.

## Blind Spots

- Real Wayland `Shift`/`Alt`/`Ctrl` modifier key repeat feel during rapid pointer-drag marquee or text selection cannot be exercised by headless unit tests; manual testing in `gesso_demo` / `gesso_taut` remains the final ergonomic check.
- Deeply nested group-inside-group hierarchies are intentionally out of scope for `WRK-019` (flat labeled cluster frames keep hit-testing and bulk drag unambiguous).
