# SPEC-001: Architecture, Infinite Camera, and Headless Spike

- **Status:** verified

## Problem & Scope

Gesso must render an infinite, zoomable 2D spatial UI where vector shapes, diagrams/edges, crisp text, live code, and custom shaders share one graphics pipeline, run headlessly for deterministic testing, delegate inner card layout to `drape-core` (`< 0.5 ms` CPU), expose a Python API, and power a real spatial UI for Taut.

Before building the full vector/text/shader pipeline, Phase 0 (`WRK-002`) validates the four load-bearing technical assumptions on this host with the smallest runnable workspace:

1. **Crate boundaries (headless-first)**:
   ```text
   Cargo.toml (workspace)
   crates/
     gesso-core/    # Scene graph, f64 Camera2D, unified wgpu renderer, headless PNG/RGBA readback (ZERO windowing deps)
     gesso-layout/  # Semantic zoom tier controller + drape-core bridge (path dep on sibling drape-core)
     gesso-window/  # Thin Wayland/X11 winit shell for interactive display (Phase 2)
     gesso-py/      # Python bindings (Phase 3)
     gesso-taut/    # Taut SOCK_SEQPACKET client, offline fixture replay, and spatial UI (Phase 4)
   ```
2. **Headless `wgpu` rendering**: Verify offscreen texture rendering + buffer copy-to-CPU works without any display connection on this Linux host (both hardware Intel Arc Vulkan and forced fallback Lavapipe software Vulkan).
3. **`f64 -> f32` infinite canvas camera**: World positions and sizes are stored in `f64`. Rendering subtracts the camera center `(cx, cy)` in `f64` and scales by `zoom` in `f64` before casting local screen/NDC vertices to `f32`, eliminating single-precision jitter even at `|x|, |y| >= 10^6`.
4. **`drape-core` semantic zoom card bridge**: Verify `drape-core` compiles and solves a multi-widget card in `< 0.5 ms` with `0` hard-constraint violations, and switches semantic zoom tiers (`Macro` / `Meso` / `Micro`) with hysteresis so zooming near a boundary never flickers.

### Settled Architectural Choices (Aligned 2026-12-03)

1. **Unified rendering stack**: Lean custom `wgpu` (WGSL) pipeline (analytic SDF shapes + AA cubic Beziers + glyph atlas text + first-class user WGSL shaders in one render pass).
2. **Python binding mechanism (host runs Python `3.14.4`)**: Panic-safe `cdylib` C ABI (`gesso-ffi`) + idiomatic pure-Python `ctypes` wrapper (immune to Python 3.14 `PyO3` ABI churn and reusable from C/Zig).
3. **`drape-core` dependency linkage & weights**: Single root `[workspace.dependencies]` path entry to sibling `../drape/rust/drape-core` during Phases 0–2 (1-line switch to pinned `git` rev once the API stabilizes). Trained Phase 3B weights are stored locally at `assets/drape_phase3b.drap` (311 KB, optional at runtime) with automatic fallback to `drape-core`'s built-in `tuned_heuristic_params` + 4-pass solver.

## Invariants & Worked Examples

All worked examples below become automated unit/integration tests in `WRK-002`.

### Example 1 — `f64` Camera-Relative Transform Stability at Large Pan Offsets

Given `Camera2D { center: (1_000_000.0, -500_000.0), zoom: 2.0 }` and viewport `800 x 600` (screen origin top-left, viewport center `(400, 300)`):

- World point `P = (1_000_010.5, -499_985.25)`:
  - `dx = (1_000_010.5 - 1_000_000.0) * 2.0 = 21.0`
  - `dy = (-499_985.25 - (-500_000.0)) * 2.0 = 29.5`
  - `screen = (421.0, 329.5)`
- Round-trip `screen_to_world(world_to_screen(P))` recovers `P` within `<= 1e-9` world units.
- Naive `f32` subtraction would lose ~`0.0625` units of precision at `10^6`; `f64` camera-relative subtraction keeps `f32` vertex error `< 1e-5 px`.

### Example 2 — Zoom-to-Cursor Fixed Point Invariant

Given `Camera2D { center: (100.0, 200.0), zoom: 1.0 }`, viewport `1000 x 800`, and cursor at screen `(750.0, 600.0)`:

- Before zoom, world point under cursor is `W = (100 + (750 - 500)/1.0, 200 + (600 - 400)/1.0) = (350.0, 400.0)`.
- Zooming by factor `2.0` around `(750.0, 600.0)` updates `zoom = 2.0` and `center = (350.0 - 250.0/2.0, 400.0 - 200.0/2.0) = (225.0, 300.0)`.
- Invariant: `world_to_screen(W)` after zoom equals `(750.0, 600.0)` within `<= 1e-9 px`.

### Example 3 — Semantic Zoom Tier Hysteresis (Anti-Flicker)

Each canvas card with world width `w` has projected screen width `sw = w * camera.zoom`. Nominal tier thresholds:

- `Macro` (`sw < 160 px`): compact badge/pill.
- `Meso` (`160 px <= sw < 420 px`): summary card.
- `Micro` (`sw >= 420 px`): full detail workspace.

With hysteresis half-band `h = 16 px`:

- Staying in `Macro`: upgrades to `Meso` only when `sw >= 160 + 16 = 176 px`.
- Staying in `Meso`: downgrades to `Macro` only when `sw <= 160 - 16 = 144 px`; upgrades to `Micro` only when `sw >= 420 + 16 = 436 px`.
- Staying in `Micro`: downgrades to `Meso` only when `sw <= 420 - 16 = 404 px`.
- Sweep `sw = [120, 170, 176, 162, 150, 144, 168]` yields `[Macro, Macro, Meso, Meso, Meso, Macro, Macro]` — zero rapid oscillation around `160 px`.

### Example 4 — Headless Offscreen RGBA Readback & `drape-core` Card Layout

- Headless `wgpu` renders a `128 x 128` offscreen target with background `#12161E` and a centered `64 x 64` `#E85D4A` rectangle:
  - Pixel `(4, 4)` equals `(0x12, 0x16, 0x1E, 0xFF)` (tolerance `<= 1` channel unit for sRGB/linear rounding).
  - Pixel `(64, 64)` equals `(0xE8, 0x5D, 0x4A, 0xFF)`.
- Passing a 6-node Taut-card `UiTree` (Root -> Header + 2 Badges + Metric Panel + Log Area) into `drape-core` at `320 x 240` and `640 x 400` yields `verify_hard_invariants().is_empty() == true` and solves in `< 0.5 ms` release CPU time.

## Blind Spots

- **Driver & adapter variance**: Passing headless pixel assertions on Mesa Lavapipe does not guarantee zero artifacts or identical sRGB/MSAA behavior on Intel Arc hardware Vulkan (or vice versa); Phase 0 should report which adapter executed and test both when available.
- **No text/shader stress in Phase 0**: The Phase 0 spike only validates offscreen pipeline setup, camera math, hysteresis, and `drape-core` linkage; glyph atlas pressure, Bezier tessellation/SDF edge quality, and dynamic WGSL shader compilation errors remain untested until Phase 1.
- **Network/crate availability**: `wgpu` requires downloading crates from crates.io during initial `cargo build`; sandboxed builds must either fetch dependencies once or use a populated local cargo cache.
