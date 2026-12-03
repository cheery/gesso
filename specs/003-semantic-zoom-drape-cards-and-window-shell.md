# SPEC-003: Semantic-Zoom Drape Cards & Interactive Window Shell

- **Status:** verified

## Problem & Scope

Phase 1 (`WRK-003`) proved that Gesso's unified single-pass `GessoPipeline` renders SDF shapes, cubic Bezier edges, native-resolution text, scissor clips, and live custom WGSL shaders in one pass. Phase 2 (`WRK-004`) fulfills the second half of Gesso's core thesis (`docs/charter.md`):

1. **Dynamic `drape-core` card layout coupled to semantic zoom** (`gesso-layout`):
   - Each `CanvasCard` lives in `f64` world space (`WorldRect`) with semantic slots: title, subtitle, `CardStatus`, status badges, KPI metrics, live editable code/log lines, and an optional inline WGSL status shader (`ShaderId`).
   - As the camera zooms or the user drags a card's resize handle, `SemanticZoomTracker` selects `Macro` / `Meso` / `Micro` with `±16 px` hysteresis, synthesizes the tier's `UiTree`, solves inner node rectangles via `DrapeLayoutEngine` (`TrainedGnn` via `assets/drape_phase3b.drap` or `TunedHeuristicFallback`) with per-tier `LayoutHistory`, and emits crisp SDF/text/clip/shader commands directly into `gesso_core::Scene`.
   - Because card synthesis, layout solving, scene emission, and spatial hit-testing live inside `gesso-layout` (zero windowing deps), every tier transition, resize drag, and live code edit is **100% testable headlessly**.
2. **Thin interactive Wayland/X11 window shell** (`gesso-window`):
   - Strictly isolated in its own crate (`winit 0.30` + `wgpu::Surface` targeting `gesso_core::GessoPipeline` directly — zero duplicated rendering code, `headless_boundary` gate stays green).
   - Supports 60+ FPS infinite-canvas pan (drag background), fixed-point zoom-to-cursor (scroll wheel or `+`/`-`), card dragging (header drag), live card resizing (bottom-right handle triggering real-time `drape-core` reflow), live code/log pane typing in `Micro` cards, `1`/`2`/`3` zoom-tier presets, `H` (`TrainedGnn` vs `TunedHeuristicFallback` toggle), and an on-canvas telemetry HUD.

### Crate Layering Contract

```text
gesso-core   (wgpu, bytemuck, fontdue, png, pollster — ZERO windowing, ZERO layout)
    ^
gesso-layout (drape-core + gesso-core — semantic zoom, Drape card compiler, hit-testing)
    ^
gesso-window (winit + gesso-core + gesso-layout — thin interactive Wayland/X11 shell)
```

## Invariants & Worked Examples

All worked examples below become automated headless tests in `gesso-layout`.

### Example 1 — Continuous Zoom Sweep (`0.2x -> 2.5x -> 0.2x`) With Zero Flicker & Zero Layout Violations

Given a `CanvasCard` of world size `360 x 260` (containing header, 2 badges, 3 KPI metrics, and 5 code/log lines) swept across 200 zoom steps from `0.2` up to `2.5` and back down to `0.2`:

- `SemanticZoomTracker` visits all three tiers (`Macro`, `Meso`, `Micro`) on both legs.
- Single-step `A -> B -> A` tier flicker count equals `0`.
- Every step solves via `DrapeLayoutEngine` (`TrainedGnn`) with `verify_hard_invariants().is_empty() == true` (`0` hard violations).

### Example 2 — Live Card Resize Sweep (`220 x 160` -> `760 x 480`) With Persistent Hysteresis

Resize a `Micro`-tier card continuously from `220 x 160` to `760 x 480` and back in `8 px` steps with persistent `LayoutHistory` (`hysteresis_px = 24.0`):

- `0` hard-constraint violations across every width/height step.
- `0` single-step `A -> B -> A` topology flickers on the card's KPI `Panel`.
- Steady-state per-card `DrapeLayoutEngine::solve_card` average time stays `< 0.5 ms` in `--release`.

### Example 3 — Spatial Hit-Testing, Resize Clamping & Live Code Editing

Given two cards (`card_a` at `(0, 0, 360, 260)` and overlapping `card_b` at `(180, 80, 360, 260)` drawn later):

- Point `(240, 100)` inside the overlap hits `card_b` (higher z-order), not `card_a`.
- Bottom-right corner of `card_b` hits `CardHitZone::ResizeHandle`; resizing below minimum clamps to `>= 180 x 120` world units.
- Clicking inside a `Micro` card's code/log pane hits `CardHitZone::CodePane`; typing `"ok"`, `Enter`, and `Backspace` updates `code_lines` cleanly with zero out-of-bounds panics.

### Example 4 — Headless Multi-Tier Scene Composition (`0.35x` Macro, `0.95x` Meso, `1.8x` Micro)

Emit a 3-card interconnected spatial canvas (`taut::source` -> `taut::transform` -> `taut::sink` with cubic Bezier edges and inline WGSL status shaders) and render headlessly via `HeadlessRenderer` at `0.35x` (`Macro`), `0.95x` (`Meso`), and `1.8x` (`Micro`):

- All 3 zoom tiers produce valid non-empty PNGs with zero `wgpu` validation errors on both `Auto` (Intel Arc Vulkan) and `SoftwareFallback` (`llvmpipe`).
- Card `Macro` renders compact pill chrome without emitting `Micro` code-pane commands; `Micro` emits full KPI + clipped live-code/log commands.

## Blind Spots

- **Headless tests cannot verify Wayland compositor presentation or live human drag feel**: Automated tests verify every camera transform, hit-test, resize reflow, and rendered frame offscreen, but actual Wayland `winit` input cadence, cursor responsiveness, and VSync frame pacing require manual interactive testing on the desktop session.
- **Logical-vs-physical DPI scaling**: `gesso-window` maps logical pointer coordinates using `winit`'s `scale_factor` into surface pixel coordinates; mixed-DPI multi-monitor transitions are not exercised by automated tests.
- **Single-line-cursor live editing**: Phase 2's inline code/log editor supports append/newline/backspace on the focused card's buffer (sufficient to prove live editable text inside the unified GPU pipeline), not full selection ranges, clipboard, or syntax highlighting yet.
