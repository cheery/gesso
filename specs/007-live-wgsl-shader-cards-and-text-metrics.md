# SPEC-007: Live WGSL Shader Editor Cards & Real `fontdue` Text Metrics in `drape-core`

- **Status:** verified

## Problem & Scope

Gesso's charter (`docs/charter.md`) places live code, custom WGSL shaders, and adaptive `drape-core` UI cards inside a single unified GPU pipeline. Two gaps remained after Phases 1–4:

1. **Live WGSL shader editing & in-place hot-recompilation**: `GessoPipeline::register_shader` could compile custom WGSL at startup, and `CanvasCard` allowed typing into a `Micro` code pane, but editing WGSL inside a card did not hot-recompile the card's GPU shader or display validation diagnostics inline.
2. **Real `fontdue` text measurement into `drape-core` layout**: `CanvasCard::build_tree_for_tier` previously passed hardcoded `min_w`/`pref_w`/`min_h`/`pref_h` guesses for headings, badges, KPI cards, and wrapped text panes, relying on `drape-core`'s analytical `wrapped_text_min_height` heuristic instead of actual `fontdue` glyph metrics.

`WRK-009` closes both gaps across `crates/gesso-core/`, `crates/gesso-layout/`, and `crates/gesso-window/` while maintaining strict headless-first testability and `0.0%` `drape-core` hard-constraint violations:

1. **In-place WGSL hot-recompilation & diagnostic formatting** (`crates/gesso-core/src/pipeline.rs`, `crates/gesso-core/src/headless.rs`):
   - Add `GessoPipeline::update_shader(&mut self, device, shader_id, wgsl_fragment_snippet) -> Result<(), String>` and `HeadlessRenderer::update_shader(...)`.
   - Invalid WGSL returns a concise, user-snippet-relative diagnostic error while **preserving the last-known-good GPU pipeline** at `shader_id` (zero crashes, zero blank flashes, zero leaked pipeline slots across repeated edits).
2. **Real `fontdue` `TextMeasurer` callback into `drape-core`** (`crates/gesso-layout/src/bridge.rs`, `crates/gesso-layout/src/card.rs`):
   - Introduce `pub trait TextMeasurer` implemented for `gesso_core::TextEngine` and owned by `DrapeLayoutEngine` so every card solve measures real Liberation Sans/Mono glyph widths and wrapped heights.
   - Perform a deterministic 2-pass width-coupled solve: Pass 1 seeds `Title`, `StatusBadge`, `ExtraBadge`, `MetricCard`, `ShaderErrorBanner`, and `CodePane` bounds from `TextEngine::measure_text`; Pass 2 re-measures wrapped text leaves against `drape-core`'s solved horizontal widths (`result.rects[i].w`) and re-solves when wrapped height increases, guaranteeing `0` `drape-core` hard-constraint violations and exact `fontdue` height fit.
3. **Live WGSL Shader Editor `CanvasCard` & interactive hot-reload** (`crates/gesso-layout/src/card.rs`, `crates/gesso-window/src/lib.rs`):
   - Add `live_shader_editor`, `shader_dirty`, `shader_error`, and `CardSlot::ShaderErrorBanner` (`NodeRole::TextBody`) on `CanvasCard`, plus a `ShaderCompiler` trait bridging `gesso-layout` cleanly to both `HeadlessRenderer` and `gesso-window`'s `GessoPipeline`.
   - Render a taller live GPU shader preview (`ShaderBanner`) above the editable WGSL `CodePane` in `Micro` zoom; when compilation fails, `drape-core` + `TextMeasurer` automatically reflows an inline crimson `ShaderErrorBanner` inside the card showing the exact validation error while keeping the last valid shader animating smoothly.
   - Include a live WGSL shader editor card in `SpatialWorkspace::demo_taut_workspace` (`gesso_demo`) so typing, backspacing, newlines, or tabs immediately hot-recompile on every edit.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `gesso-core` and `gesso-layout`.

### Example 1 — In-Place WGSL `update_shader` Hot-Swap & Last-Known-Good Recovery

Register a custom solid-green `gesso_fragment` shader (`ShaderId(0)`) on `HeadlessRenderer` (`Auto` + `SoftwareFallback`), render a `64x64` frame, then:

1. Call `update_shader(id, solid_blue_wgsl)` -> succeeds without allocating a new `ShaderId`; re-rendering produces blue pixels (`B > 200, G < 40`) at the exact same `ShaderId`.
2. Call `update_shader(id, invalid_wgsl)` -> returns `Err(...)` containing a diagnostic message; re-rendering the same `ShaderId` **still** produces clean blue pixels (last-known-good pipeline preserved, zero crash).

### Example 2 — Real `TextEngine::measure_text` Bounds & Width-Coupled Wrap Growth in `drape-core`

Given a `CanvasCard` with a long title, long extra badge (`"landlock+pure"`), and a multi-word `shader_error` diagnostic:

1. Solving with `DrapeLayoutEngine` invokes real `TextEngine::measure_text` metrics: the solved `ExtraBadge(0)` width grows cleanly to accommodate `"landlock+pure"` compared to a short `"ok"` badge (`w_long > w_short`).
2. Narrowing the card from `520 px` to `260 px` triggers the width-coupled `fontdue` callback on `ShaderErrorBanner`: the solved banner height strictly increases (`h_narrow > h_wide`) and satisfies `solved_h >= measured_fontdue_h` with `0` `drape-core` hard-constraint violations across all widths in `[220..=640]`.

### Example 3 — Live WGSL Shader Editor Card Lifecycle (Edit -> Hot-Compile -> Syntax Error -> Fix)

Create a `live_shader_editor` `CanvasCard` in `SpatialWorkspace`, solve at `Micro` zoom (`1.5x`), and drive it through `HeadlessRenderer`:

1. Initial `compile_dirty_shaders` registers a dedicated `ShaderId`, sets `shader_error == None`, and renders cyan/teal pixels in `ShaderBanner`.
2. Mutating the WGSL snippet to output bright magenta (`vec4<f32>(0.95, 0.15, 0.85, 1.0)`) and calling `compile_dirty_shaders` hot-recompiles in place (`shader_id` unchanged) and renders magenta pixels (`R > 200, B > 180, G < 90`).
3. Inserting invalid syntax via `edit_insert_char('!')` + `compile_dirty_shaders` populates `shader_error = Some(...)`, triggers `drape-core` reflow inserting `CardSlot::ShaderErrorBanner` with `0` hard violations, renders unmistakable crimson error-banner pixels inside the card, AND keeps the magenta shader rendering cleanly above it.
4. Fixing the syntax via `edit_backspace()` + `compile_dirty_shaders` clears `shader_error == None` and removes `ShaderErrorBanner` cleanly.

### Example 4 — Headless Multi-Card Golden Render (`gesso_demo` Live WGSL Card + Error State)

Render `SpatialWorkspace::demo_taut_workspace` headlessly (`1280 x 720`, `Micro` zoom) on both `Auto` (Intel Arc Vulkan) and `SoftwareFallback` (`llvmpipe`) in both valid live-WGSL state and inline-error state:

- Both frames produce valid PNGs with `0` `drape-core` hard violations across all cards.
- Error-state frame displays a visible crimson `ShaderErrorBanner` inside the live WGSL card while preserving the active shader preview above it.

## Blind Spots

- **Single-cursor append editing in `CanvasCard`**: Interactive typing currently edits at the end of `code_lines` (insert/newline/tab/backspace); full arbitrary caret positioning, mouse-click text selection, and clipboard copy/paste are deferred to a dedicated editor milestone.
- **No external `drape-core` repo mutation**: Width-coupled `fontdue` measurement runs as a deterministic 2-pass callback inside `crates/gesso-layout/` wrapping `drape-core`'s 4-pass solver (keeping sibling `/home/henri/drape` untouched). If a container's horizontal topology depends on wrapped text height before width assignment, the 2-pass loop converges on height after topology selection rather than jointly optimizing topology from wrapped height.
- **Sync `wgpu` validation pop on each keystroke**: `update_shader` blocks briefly (`~0.5–3 ms`) inside `device.pop_error_scope()` on each keystroke while editing WGSL; for giant shaders on slow drivers, optional debouncing (`100 ms`) could be layered later.
