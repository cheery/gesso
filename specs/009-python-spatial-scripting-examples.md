# SPEC-009: Python Spatial Scripting & Diagram/UI Generation Examples (`python/examples/`)

- **Status:** verified

## Problem & Scope

Gesso's charter (`docs/charter.md`) positions Gesso as both a Rust interactive graphics engine and a **scriptable headless visual engine from Python** (`python/gesso/`) with zero third-party Python dependencies (pure stdlib `ctypes` over `libgesso_ffi.so`).

`WRK-011` extends the C ABI + Python bindings with `WRK-009`/`WRK-010` primitives (`update_shader` and GPU `SparklineChart` / `Workspace.add_sparkline`) and delivers curated, runnable Python examples demonstrating Gesso's unified pipeline across dashboards, architecture diagrams, and custom WGSL visualizations:

1. **C ABI & Python bindings parity for `WRK-009` + `WRK-010`** (`crates/gesso-ffi/src/lib.rs`, `crates/gesso-ffi/include/gesso.h`, `python/gesso/native.py`):
   - `gesso_renderer_update_shader` / `Renderer.update_shader(shader_id, wgsl_fragment)`: in-place WGSL hot-recompilation preserving the last-known-good pipeline on validation error.
   - `gesso_workspace_card_add_sparkline` / `Workspace.add_sparkline(card_index, label, values, ...)`: attach multi-series GPU sparklines to `drape-core` cards.
   - `gesso_scene_push_sparkline_chart` / `Scene.sparkline_chart(...)`: render standalone multi-series GPU area/sparkline charts directly in a `Scene`.
2. **Curated zero-dep Python examples** (`python/examples/`):
   - `python/examples/drape_telemetry_dashboard.py`: 4-card `drape-core` spatial telemetry dashboard with status shaders, KPI metrics, dual-series GPU sparklines, and Bezier edges rendered headlessly across `macro`, `meso`, and `micro` zoom tiers.
   - `python/examples/bezier_architecture_graph.py`: data-driven layered architecture diagram combining `measure_text`-centered SDF cards, cubic Bezier edges with flow indicators, clipped callouts, and an embedded multi-series GPU sparkline chart.
   - `python/examples/wgsl_shader_gallery.py`: 2x2 custom WGSL fragment shader visualization gallery (domain-warped plasma, SDF concentric ripples, neon perspective grid, harmonic field contours) demonstrating `Renderer.update_shader` hot-recompilation.
   - `python/examples/README.md`: concise index and runnable commands.
3. **Automated headless verification** (`python/tests/test_examples.py`):
   - Runs every example headlessly without a display (`WAYLAND_DISPLAY="" DISPLAY=""`), validates PNG signatures, `IHDR` dimensions, color/coverage invariants, `update_shader` hot-swap parity, and zero third-party Python imports.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `crates/gesso-ffi/src/lib.rs` and `python/tests/test_examples.py`.

### Example 1 — Python & C ABI `update_shader` and `SparklineChart` Parity

From Python (`Renderer(software=True)`):
1. Register a solid-green WGSL shader, render RGBA -> center pixel is green (`G > 200, B < 80`).
2. Call `r.update_shader(sid, blue_wgsl)` -> center pixel turns blue (`B > 200, G < 90`) at the same `ShaderId`.
3. Call `r.update_shader(sid, invalid_wgsl)` -> raises `GessoError` cleanly AND re-rendering still outputs blue pixels (last-known-good pipeline preserved).
4. Render a 2-series `Scene.sparkline_chart(...)` (cyan + emerald) -> both cyan and emerald pixels appear inside the chart rect with zero pixel leakage outside.

### Example 2 — Multi-Card `drape-core` Telemetry Dashboard (`python/examples/drape_telemetry_dashboard.py`)

Execute `drape_telemetry_dashboard.render_dashboard(tmp_dir, software=True)`:
- Produces `dashboard_macro`, `dashboard_meso`, and `dashboard_micro` PNGs (`1280 x 720` valid PNGs).
- Reports `card_tier == "macro"`, `"meso"`, `"micro"` respectively, each with solve latency `< 5 ms` and non-empty sparkline & card pixel coverage.

### Example 3 — Bezier Architecture Diagram (`python/examples/bezier_architecture_graph.py`)

Execute `bezier_architecture_graph.render_architecture_graph(out_png, software=True)`:
- Produces a valid `1280 x 720` PNG containing non-background layered nodes, amber/cyan Bezier curves, typography, and embedded GPU sparkline pixels.

### Example 4 — Custom WGSL Shader Gallery (`python/examples/wgsl_shader_gallery.py`)

Execute `wgsl_shader_gallery.render_shader_gallery(out_png, software=True)`:
- Compiles 4 distinct custom WGSL fragment shaders in one unified render pass, produces a valid `1280 x 720` PNG where all 4 shader card quadrants have distinct high-variance color distributions (proving each custom shader rendered its own procedural output), and verifies in-place `update_shader` live re-rendering.

## Blind Spots

- **Headless PNG output only**: Python examples write offscreen RGBA/PNG images via `libgesso_ffi.so` rather than opening an interactive Wayland window (interactive windowing stays strictly inside `gesso-window`).
- **Pre-built shared library requirement**: Running `python/examples/*.py` requires `libgesso_ffi.so` built via `cargo build --release -p gesso-ffi`; `find_library_path()` raises a clear `FileNotFoundError` pointing to that exact command if absent.
- **No automated pixel-golden diffing across GPU driver versions**: Tests assert exact `IHDR` dimensions, color-region presence, and coverage invariants rather than brittle whole-image SHA-256 hashes, while visual inspection of dumped PNGs verifies aesthetic polish.
