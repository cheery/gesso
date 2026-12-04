# SPEC-018 — 1,000+ Card Scale (Spatial Grid Index + Hardware SDF Instancing), Python Packaging & Root README

- **Work item:** `WRK-020`
- **Status:** verified
- **Depends on:** `specs/011-engine-scale-and-visual-polish.md`, `specs/015-image-textures-and-rich-vector-primitives.md`, `specs/016-bidirectional-python-spatial-notebooks.md`, `specs/017-canvas-spatial-editing-and-code-selection-undo.md`

## Problem & Scope

Gesso's `WRK-013` benchmark proved 100-card canvases comfortably fit inside a 60 FPS (`16.6 ms`) frame budget, but scaling to **1,000+ cards** exposes two `O(N)` bottlenecks and two adoption gaps:

1. **Hardware SDF Instancing (`crates/gesso-core/`)**:
   - Currently each rounded rectangle, circle, and drop shadow emits 6 duplicated 72-byte `SdfVertex` structs (`432 bytes/shape`).
   - Switching `BatchKind::Sdf` in `crates/gesso-core/src/shaders/sdf_shape.wgsl` and `crates/gesso-core/src/pipeline.rs` to `wgpu::VertexStepMode::Instance` with one compact 80-byte `SdfInstance` per shape (`5.4x` smaller GPU upload, `6x` fewer CPU writes) and hardware `pass.draw(0..6, instance_range)` sustains 60 FPS across 1,000+ cards inside Gesso's single `wgpu::RenderPass` while producing pixel-identical output.
   - `FrameStats` records `sdf_instances: usize` for direct observability.
2. **Uniform Spatial Grid Index & Viewport-Scoped Solving (`crates/gesso-layout/`)**:
   - Adding a zero-dependency `SpatialGridIndex` (`crates/gesso-layout/src/spatial.rs`) with configurable `cell_size` (default `512.0` world units) replaces `O(N)` linear scans for point hit-testing (`hit_test_indexed`), rectangle/marquee queries (`query_rect`), snap-peer lookups, and viewport-scoped layout solving & scene emission (`solve_visible`, `emit_visible`, `solve_and_emit_visible`).
   - `crates/gesso-window/src/lib.rs` automatically uses `solve_visible` / `emit_visible` on large canvases (`>= 64` cards) so interactive pan/zoom across 1,000+ cards stays smooth without stalling on off-screen `drape-core` solves.
3. **Zero-Dependency Python Packaging (`python/pyproject.toml`)**:
   - Ship PEP 621 packaging metadata (`name = "gesso"`, `version = "0.2.0"`, `dependencies = []`, `requires-python = ">=3.10"`, console script `gesso-watch = "gesso.live:main"`) validated with stdlib `tomllib`.
4. **Discoverable Visual Root `README.md`**:
   - Document Gesso's unified single-pass GPU pipeline architecture, quickstart commands for Rust/Python/`gesso_taut`/`gesso_watch`, keyboard shortcuts, measured 1,000-card benchmark numbers, and rendered visual showcases stored in `assets/showcase/`.

Zero new external Rust or Python dependencies are added (`--offline` build preserved); `crates/gesso-core` remains 100% display-free.

## Invariants & Worked Examples

### Scale & Correctness Invariants

1. **Pixel-exact SDF instancing parity**: hardware-instanced `SdfInstance` rendering preserves exact SDF anti-aliasing, rounded corners, borders, circles, and Gaussian drop shadows across all existing `gesso-core`, `gesso-ffi`, `gesso-layout`, `gesso-taut`, and Python parity tests (`0` regressions).
2. **Spatial index exactness**: for any card set, `SpatialGridIndex::hit_test_cards` returns the exact same front-most card index as brute-force reverse-z-order `SpatialWorkspace::hit_test`, and `query_rect` returns the exact same set of intersecting cards as brute-force intersection testing (`0` false negatives).
3. **1,000-card 60 FPS budget**: on a 1,000-card (`40 x 25` grid) workspace at `1280x720`, zoomed-in interactive `Micro`/`Meso` frames via `solve_and_emit_visible` + instanced SDF rendering stay strictly `< 16.6 ms/frame` (and cull `>= 95%` of off-screen cards), and full `Macro` overview frames of all 1,000 cards render cleanly with hardware SDF instancing within `< 16.6 ms/frame` on hardware Vulkan (`Intel Arc`).
4. **Clean Python packaging**: `python/pyproject.toml` parses cleanly via Python stdlib `tomllib`, declares zero third-party runtime dependencies, and references valid importable entry points.

### Worked Examples (Mandatory Automated Verification)

#### Example 1 — Hardware SDF Instancing Parity & Batch Metrics (`crates/gesso-core/`)
- Render a scene with 500 rounded rects, circles, and Gaussian drop shadows on both `Auto` and `SoftwareFallback`.
- Verify `FrameStats::sdf_instances == 500`, `FrameStats::batch_count == 1` (single merged instanced draw call when scissor is unchanged), and exact RGBA pixel assertions on corners, borders, circles, and shadow falloff.

#### Example 2 — `SpatialGridIndex` Exact Parity Across 1,000 Cards (`crates/gesso-layout/`)
- Populate a 1,000-card (`40 x 25` grid) `SpatialWorkspace` with `SpatialGridIndex` (`cell_size = 512.0`).
- Probe 200 world points (card centers, edges, gaps, negative coordinates) and verify `hit_test_indexed` matches brute-force `hit_test` on 100% of probes.
- Probe 20 viewport & marquee rectangles and verify `SpatialGridIndex::query_rect` matches brute-force `rect_intersects` with 0 false negatives and 0 missing cards.

#### Example 3 — 1,000-Card Headless Benchmark (Macro Overview + Micro Zoomed) (`crates/gesso-layout/`)
- Build a 1,000-card (`40 x 25` grid) `SpatialWorkspace` with 1,024 directed Bezier edges and labeled `CardGroup` clusters.
- Benchmark `Micro` zoomed view (`solve_and_emit_visible` + `HeadlessRenderer::render` at `1280x720`) over 5 steady-state frames: verify `<= 30` visible cards solved (`>= 97%` culled before `drape-core`), `0` `drape-core` violations, and mean frame time `< 16.6 ms` on hardware Vulkan (`Auto`).
- Benchmark full `Macro` overview (`1,000` cards simultaneously visible at `1280x720`): verify `sdf_instances >= 2000`, valid PNG output, and mean render time `< 16.6 ms` on hardware Vulkan (`Auto`).
- Render both views cleanly on `SoftwareFallback` (`llvmpipe`) as well, and visually inspect the dumped PNGs.

#### Example 4 — Python Packaging Metadata & Entry Point Validation (`python/tests/`)
- Parse `python/pyproject.toml` with stdlib `tomllib`; assert `project.name == "gesso"`, `project.dependencies == []`, `project.scripts["gesso-watch"] == "gesso.live:main"`, and verify `gesso.live.main` is callable and zero third-party imports exist across `python/`.

## Blind Spots

- Headless `HeadlessRenderer::render` timings include synchronous GPU-to-CPU RGBA readback (`map_async` + `device.poll(Wait)`), which is strictly slower than Wayland swapchain presentation; conversely, real interactive Wayland sessions also perform OS input dispatch and compositor presentation not measured by headless readback.
- `pip install ./python` against an external PyPI index is not exercised in offline sandbox runs (no network access); packaging validity is verified structurally via stdlib `tomllib` and entry-point resolution.
