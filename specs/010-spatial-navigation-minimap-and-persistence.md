# SPEC-010: Spatial Navigation, Interactive Minimap, Search Palette & Layout Persistence

- **Status:** verified

## Problem & Scope

As Gesso workspaces grow from 2–3 cards to full Taut service topologies and multi-card shader/diagram canvases, users need fast spatial orientation and durable manual layout adjustments without leaving the infinite canvas:

1. **Smooth camera transitions & auto-framing (`crates/gesso-core/src/camera.rs`)**:
   - `Camera2D::fit_bounds(bounds, viewport, padding_px, max_zoom)` computes an exact `f64` framing camera that centers `bounds` inside `viewport` with guaranteed padding.
   - `CameraTween` smoothly animates from `from: Camera2D` to `to: Camera2D` over `duration_s` using cubic ease-out `e(t) = 1 - (1 - t)^3`, linearly interpolating `center` in `f64` and logarithmically interpolating `zoom` (`from_zoom * (to_zoom / from_zoom)^e`) so perceived zoom speed stays uniform.
   - Any manual user pan or wheel zoom cancels an active tween immediately so the camera never fights the user.
2. **Headless spatial minimap & card search/jump palette (`crates/gesso-layout/` `nav` module)**:
   - `MinimapLayout` computes a uniform, aspect-preserving mapping between the padded union bounding box of all cards + current viewport and a screen-pinned minimap rectangle (scaled by `ui_scale`), exposing exact `world_to_screen` and `screen_to_world` transforms.
   - `emit_minimap(...)` draws the minimap panel, status-colored card footprints, selected-card highlight, Bezier edges, and current camera viewport frame directly through `gesso-core`'s single unified `Scene`.
   - `SearchPalette` (`/` or `Ctrl+K`) filters cards by case-insensitive scored matching across `id`, `title`, `subtitle`, and `badges`, renders a clean centered overlay via `emit_search_palette(...)`, and focuses the chosen card with `CameraTween` (zooming smoothly into `Micro` detail).
3. **Zero-dependency JSON workspace layout persistence (`crates/gesso-layout/` `persist` module)**:
   - `WorkspaceLayoutSnapshot` serializes and deserializes versioned JSON (`version: 1`, camera `cx`/`cy`/`zoom`, and per-card `id`/`x`/`y`/`w`/`h`) using pure Rust stdlib (zero new dependencies, `--offline`-friendly).
   - Applying a loaded snapshot restores matching card geometry (clamping dimensions to valid finite minimums `>= 180x140`) while cleanly ignoring stale card IDs and leaving newly added cards at their default positions.
4. **Interactive shell & Taut integration (`crates/gesso-window/src/lib.rs`, `crates/gesso-taut/`)**:
   - Hotkeys: `F` = smooth fit-all, `M` = toggle minimap, `/` or `Ctrl+K` = open/close search palette (`Up`/`Down`/`Enter`/`Esc`), double-click on a card header = smooth focus-to-Micro.
   - Clicking or dragging inside the minimap pans the camera directly to the clicked world point.
   - Optional `--layout <path>` persistence in `gesso_taut` / `gesso_demo` (plus auto-save on drag/resize completion or clean exit when a layout path is configured).

## Invariants & Worked Examples

All worked examples below become automated headless tests in `crates/gesso-core` and `crates/gesso-layout`.

### Example 1 — `Camera2D::fit_bounds` and Logarithmic Cubic Ease-Out `CameraTween`

Given `bounds = WorldRect::new(-400.0, -200.0, 800.0, 400.0)`, `viewport = Viewport::new(1280, 720)`, `padding_px = 64.0`, `max_zoom = 2.0`:
- `avail_w = 1152.0`, `avail_h = 592.0`.
- `fit = Camera2D::fit_bounds(bounds, viewport, 64.0, 2.0)` yields `center == [0.0, 0.0]` and `zoom == min(1152.0 / 800.0, 592.0 / 400.0) = 1.44` (within `1e-9`).

Given `tween = CameraTween::new(Camera2D::new([0.0, 0.0], 0.5), Camera2D::new([1000.0, -500.0], 2.0), 0.25)`:
- At `t = 0.0`: `center == [0.0, 0.0]`, `zoom == 0.5`.
- At `t = 0.125` (`u = 0.5`, `e = 1 - 0.5^3 = 0.875`):
  - `center == [875.0, -437.5]` (within `1e-9`)
  - `zoom == 0.5 * 4.0^0.875 == 1.6817928305...` (within `1e-6`).
- At `t >= 0.25`: `center == [1000.0, -500.0]`, `zoom == 2.0`, `is_finished() == true`.

### Example 2 — Zero-Dep JSON Workspace Layout Persistence Round-Trip & Safety

Given a 3-card `SpatialWorkspace` where card `"svc::auth"` was dragged to `(-125.5, 42.25)` and resized to `460.0 x 390.0` with camera `([12.5, -88.0], 1.15)`:
- `let json = workspace.export_layout_json(&cam);` produces valid JSON containing `"version": 1`, the camera coordinates, and all 3 cards (including JSON-escaped special characters in IDs).
- Reloading into a fresh workspace with an extra new card `"svc::new"` and missing old card `"svc::gone"` restores `"svc::auth"` to exact `(-125.5, 42.25, 460.0, 390.0)`, keeps `"svc::new"` at its initial position, and restores the camera.
- Malformed JSON or non-finite/tiny card dimensions (`w = 10.0` or `NaN`) return a clean `Err` or clamp safely without panicking.

### Example 3 — Minimap Inverse Projection Parity & Search Palette Scoring

Given 4 cards spanning `[-670, 670] x [-420, 420]` and a `MinimapLayout` at `1280 x 720` (`ui_scale = 1.0`):
- For every card center `(cx, cy)`, `let (sx, sy) = minimap.world_to_screen(cx, cy)` lies strictly inside `minimap.inner_rect`, and `minimap.screen_to_world(sx, sy)` recovers `(cx, cy)` with `< 1e-6` error.
- Clicking outside `minimap.outer_rect` returns `None`.
- `SearchPalette::filter(&cards, "auth")` ranks `"svc::auth"` (`#1`) above cards that only mention `"auth"` in a subtitle or badge; empty query lists all cards in deterministic order; non-matching query returns empty list without crashing.

### Example 4 — Headless Golden Render of Minimap & Search Palette

Render a 4-card workspace at `1280 x 720` on both `AdapterPreference::Auto` (Intel Arc Vulkan) and `AdapterPreference::SoftwareFallback` (`llvmpipe`) with both the corner minimap and centered search palette (`query = "auth"`) emitted into the same single-pass `Scene`:
- Both backends succeed with non-empty card footprints + viewport frame inside the minimap region and legible search modal pixels in the top-center region.
- Visually inspect the dumped PNG to verify spacing, contrast, and zero overlap with HUD/bottom bars.

## Blind Spots

- **Headless tween tests do not verify Wayland frame pacing jitter**: Unit tests step `CameraTween` deterministically with synthetic `dt`; real 60 Hz smoothness on Wayland still requires visual interactive verification in `gesso_demo` / `gesso_taut`.
- **Single-process JSON file persistence (no cross-process file locking)**: Writing layout JSON uses atomic temp-file + rename on POSIX to prevent partial writes, but concurrent instances pointing at the same `--layout` path follow last-writer-wins semantics.
- **Minimap placement vs. custom hook overlays**: `gesso-window` reserves a configurable bottom inset so the minimap sits cleanly above `gesso-taut`'s bottom Watch/Review row, verified at `ui_scale in [1.0, 2.5]`, though custom third-party overlays outside `gesso-taut` would need to respect the same inset.
