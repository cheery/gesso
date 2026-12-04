# Work Queue

> Rules enforced by `tools/gate.py`: `## Now` holds at most **1** card. Every card in `Now` or `Next` has a unique `WRK-NNN` ID plus non-empty `Because:`, `Postcondition:`, and `Spec:` fields.

## Now

*(Empty — ready to pull `WRK-013` into `## Now` next.)*

## Next

### WRK-013 — Engine scale & polish: frustum culling, glyph-atlas eviction, SDF shadows/arrowheads, and 100-card benchmark
- **Because:** `docs/charter.md` flags glyph-atlas exhaustion during rapid zoom sweeps and unculled scene traversal as blind spots; adding frustum culling, safe shelf-atlas eviction, analytic card drop shadows, and directed Bezier arrowheads hardens Gesso for 100+ card canvases at 60 FPS.
- **Postcondition:** `GessoPipeline` culls off-screen commands in `f64` world space, `TextEngine` evicts/repacks cleanly when the glyph atlas fills across rapid font-size sweeps, SDF shadows + directed Bezier arrowheads render in the single pass, and a headless 100-card stress test stays within the `16.6 ms` frame budget.
- **Spec:** Planned SPEC-011 (written before implementation)

### WRK-014 — Real live-code surface: syntax highlighting, cursor navigation, scrolling, and clipboard inside Micro cards
- **Because:** `WRK-009` proved live WGSL shader editing inside `Micro` cards, but monochrome end-of-buffer typing limits real authoring and log inspection; adding token-level syntax highlighting, cursor navigation/click placement, vertical scroll, and clipboard copy/paste makes live code a first-class canvas citizen.
- **Postcondition:** `gesso-layout` + `gesso-core` render syntax-highlighted WGSL/log/JSON code inside `Micro` cards with movable caret (`Left`/`Right`/`Up`/`Down`/`Home`/`End`/click), clamped vertical scrolling, and clipboard copy/paste, verified by headless tests and golden renders.
- **Spec:** Planned SPEC-012 (written before implementation)

### WRK-015 — Live-reloading interactive Python canvas runner and SVG/PNG snapshot export
- **Because:** Python users can currently only render offline PNGs (`python/examples/`); an interactive Wayland live-reload runner (`gesso-watch` / `gesso.show`) plus vector SVG & HiDPI PNG export turns Gesso into a live spatial notebook and diagram tool for Python workflows.
- **Postcondition:** A Python script exporting a scene/workspace opens in the interactive `gesso-window` shell (pan, zoom, drag, inspect), hot-reloads on file save with inline error overlays on failures, and exports deterministic PNG and crisp vector SVG from both interactive windows (`Ctrl+S`) and Python.
- **Spec:** Planned SPEC-013 (written before implementation)

### WRK-016 — Taut deep operations: interactive CALL/REACT/STEP drawer, WATCH event-storm backpressure, and log search
- **Because:** `docs/charter.md` flags `WATCH` event-storm race conditions as an open blind spot, and daily-driver Taut supervision benefits from invoking live `CALL`/`REACT`/`STEP` RPCs and filtering node logs directly from the spatial canvas.
- **Postcondition:** `gesso-taut` handles bursty `WATCH` streams via bounded coalescing queues with zero UI stalls, exposes an interactive `CALL`/`REACT`/`STEP` action drawer in `gesso_taut`, and supports live substring/severity filtering in `Micro` log panes, verified by loopback storm stress tests and golden renders.
- **Spec:** Planned SPEC-014 (written before implementation)

## Done

### WRK-012 — Spatial navigation, interactive minimap, card search palette, and JSON workspace persistence
- **Because:** Navigating multi-card infinite canvases in `gesso_taut` and `gesso_demo` currently lacks smooth camera transitions (`fit-all`, double-click/jump-to-card), spatial orientation at deep zoom (minimap), quick card search, and persistence of dragged/resized card geometry across restarts.
- **Postcondition:** `gesso-core` provides cubic ease-out `CameraTween` + `fit_bounds`, `gesso-layout` + `gesso-window` provide a clickable corner minimap, `/` or `Ctrl+K` card search/jump palette, and zero-dep JSON layout persistence (`--layout`), verified by headless tests and visual PNG inspection.
- **Spec:** `specs/010-spatial-navigation-minimap-and-persistence.md`
- **Result:** Verified on 2026-12-04 with `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release` (42/42 Rust tests passed, 0 warnings, covering all 4 SPEC-010 worked examples across Intel Arc Vulkan + Mesa `llvmpipe` plus `spec010_taut_minimap_non_overlap_across_ui_scales` across `ui_scale in [1.0, 2.5]`), `python3 -m unittest discover -s python/tests -v` (8/8 Python tests passed), `python3 tools/gate.py` (8/8 passed), and visual inspection of rendered `nav_minimap_and_search` and `taut_with_minimap` PNGs. Added `Camera2D::fit_bounds` + `CameraTween` in `crates/gesso-core/src/camera.rs`, `MinimapLayout`/`emit_minimap` + `SearchPalette`/`emit_search_palette` in `crates/gesso-layout/src/nav.rs`, zero-dep RFC 8259 JSON layout persistence with atomic writes in `crates/gesso-layout/src/persist.rs`, and full interactive integration (`F` fit-all, `M` minimap toggle/click-drag pan, `/` or `Ctrl+K` search palette, double-click card header focus-to-Micro, and `--layout <path>`) in `gesso-window`, `gesso_demo`, and `gesso_taut`.

### WRK-011 — Python spatial scripting & diagram/UI generation examples
- **Because:** Exposing runnable, well-documented Python workflows (`python/gesso/`) demonstrates Gesso as a scriptable visual engine for diagrams, dashboards, and automated visual regression pipelines.
- **Postcondition:** Curated zero-dep Python examples generate multi-card `drape` dashboards, Bezier architecture graphs, and custom WGSL shader visualizations headlessly to PNG, all executed and verified in the automated test suite.
- **Spec:** `specs/009-python-spatial-scripting-examples.md`
- **Result:** Verified on 2026-12-04 with `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi`, `cargo test --workspace --offline --release` (37/37 Rust tests passed, 0 warnings, including `spec009_update_shader_and_sparkline_c_abi` in `crates/gesso-ffi/src/lib.rs`), `python3 -m unittest discover -s python/tests -v` (8/8 Python tests passed in `2.82s` covering all 4 SPEC-009 worked examples, stdlib-only PNG pixel verification, and AST zero-third-party-import verification), `python3 tools/gate.py` (8/8 passed), and visual inspection of all 5 rendered PNGs (`dashboard_macro`, `dashboard_meso`, `dashboard_micro`, `arch_graph`, `shader_gallery`). Extended the C ABI + Python bindings with `Renderer.update_shader`, `Scene.sparkline_chart`, and `Workspace.add_sparkline`, and added 3 curated zero-dep examples plus `python/examples/README.md`.

### WRK-010 — Unified GPU telemetry sparklines and time-series charts inside canvas cards
- **Because:** Diagrams and charts are first-class primitives in Gesso's unified pipeline, and live `cpu_usage_usec` / `memory_current` sparklines make Taut node cards immediately informative at `Meso` and `Micro` zoom.
- **Postcondition:** Single-pass `GessoPipeline` renders anti-aliased multi-series sparklines/area charts inside `drape`-solved card slots with zero display dependency, verified by headless golden tests and wired to live Taut telemetry history.
- **Spec:** `specs/008-gpu-telemetry-sparklines.md`
- **Result:** Verified on 2026-12-04 with `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (36/36 Rust tests passed, 0 warnings, including all 4 SPEC-008 worked examples across `gesso-core`, `gesso-layout`, and `gesso-taut` on Intel Arc Vulkan and Mesa `llvmpipe`), `python3 -m unittest discover -s python/tests -v` (3/3 passed), `python3 tools/gate.py` (8/8 passed), and visual inspection of rendered `taut_sparkline_meso` and `taut_sparkline_micro` PNGs. Added first-class `DrawCmd::SparklineChart` + `crates/gesso-core/src/shaders/area_fill.wgsl` vertical-gradient area-fill pipeline inside `GessoPipeline`'s single `wgpu::RenderPass`, `CardSlot::Sparkline` (`NodeRole::Media`) in `gesso-layout`, and bounded 48-sample `TelemetryHistory` (`crates/gesso-taut/src/telemetry.rs`) wired to both 1 Hz live `STATUS` telemetry sampling and deterministic `--demo` replay.

### WRK-009 — Live WGSL shader editor cards & real text-measurement callback into `drape-core`
- **Because:** Gesso's founding thesis puts live code and custom shaders inside the same pipeline, and coupling Gesso's real `fontdue` text metrics back into `drape-core` eliminates analytical wrap-height approximations.
- **Postcondition:** Editing WGSL inside a canvas card hot-recompiles live (surfacing validation errors inline inside the card without crashing), and `gesso-layout` passes real `TextEngine::measure_text` bounds into `drape-core` layout with zero hard-constraint violations.
- **Spec:** `specs/007-live-wgsl-shader-cards-and-text-metrics.md`
- **Result:** Verified on 2026-12-04 with `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (32/32 Rust tests passed, 0 warnings, including all 4 SPEC-007 worked examples: in-place `update_shader` hot-swap & last-known-good recovery, real `fontdue` badge & width-coupled wrap growth across `220..=640 px` with 0 `drape-core` violations at `0.0961 ms` avg Micro solve, full edit->compile->error->fix lifecycle, and Intel Arc + `llvmpipe` golden renders), `python3 -m unittest discover -s python/tests -v` (3/3 passed), `python3 tools/gate.py` (8/8 passed), and visual inspection of rendered `live_wgsl_ok` and `live_wgsl_error` PNGs. Added `GessoPipeline::update_shader` with snippet-relative line-number diagnostics, `TextMeasurer` + `ShaderCompiler` traits in `gesso-layout`, `CardSlot::ShaderErrorBanner`, and a live editable `wgsl::plasma` card in `gesso_demo`.

### WRK-008 — Deep Taut spatial workbench (clickable controls, INSPECT, SNAPSHOTS/TX, DIFF/RELOAD)
- **Because:** Live usage against `taut-custom` showed how natural spatial pinning/unpinning feels; surfacing Taut's full governance and state primitives directly on the canvas turns `gesso-taut` into a complete daily-driver workbench.
- **Postcondition:** Cards and overlays support mouse-clickable actions (`Pin`/`Unpin`, `Approve`/`Reject`, `Andon`), `INSPECT` permission/Landlock/port details in `Micro` cards, `SNAPSHOTS`/`RESTORE` and `TX` controls, and live `DIFF`/`RELOAD` preview cards, verified by headless tests and fixtures.
- **Spec:** `specs/006-deep-taut-workbench.md`
- **Result:** Verified on 2026-12-04 with `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (28/28 Rust tests passed, 0 warnings, including all 5 SPEC-006 worked examples: protocol parsing, real `AF_UNIX` `SOCK_SEQPACKET` workbench loopback, zero-overlap hit-testing parity across `ui_scale in [1.0..2.5]`, click-driven offline workbench state machine, and headless Intel Arc + `llvmpipe` golden PNGs), `python3 -m unittest discover -s python/tests -v` (3/3 passed), `python3 tools/gate.py` (8/8 passed), and visual inspection of rendered `micro_inspect`, `diff_drawer`, `snapshots_drawer`, and `taut_andon` PNGs. Extended `CanvasHook` with `on_pointer_move`/`on_click`/`on_select_card`, exposed `drape-core`-solved `extra_badge_rect` clickable `PINNED`/`PIN +` pills on Meso/Micro cards, added `MicroPaneMode` (`Combined`/`Inspect`/`Logs`) showing Landlock/seccomp/TCP/Reactor port details, and built the clickable Workbench Toolbar plus mutually-exclusive `DIFF/RELOAD`, `SNAPSHOTS/TX`, and `FAULTS` drawers (with `--canvas <path>` CLI support).

### WRK-007 — HiDPI-aware and live-adjustable overlay UI scale for auxiliary panels
- **Because:** Auxiliary screen-pinned overlays (top HUD bar, `WATCH STREAM`, `REVIEW`, `ANDON HALTED`) previously used unscaled `10.5–12 px` physical font sizes, making them unreadable on HiDPI laptop displays; Henri requested ~2x larger auxiliary text with live adjustability.
- **Postcondition:** All auxiliary overlays scale cleanly by `effective_ui_scale = display_scale * user_ui_scale` (~2x larger out of the box), never overlap horizontally across `ui_scale in [0.75, 3.0]`, and adjust live via `,`/`.` (or `F1`/`F2`, `[`/`]`, `0` reset, `--ui-scale`, `GESSO_UI_SCALE`), verified by unit tests and visual PNG inspection.
- **Spec:** `specs/005-taut-spatial-ui.md`
- **Result:** Verified on 2026-12-03 with 22/22 Rust tests (`spec005_example_5_hidpi_overlay_ui_scale_non_overlap_and_growth`), 3/3 Python tests, and visual PNG inspection. Added `window.scale_factor()` + `ScaleFactorChanged` tracking in `crates/gesso-window/src/lib.rs`, ~2x larger default auxiliary overlay fonts across HUD, `WATCH STREAM`, `REVIEW`, and `ANDON HALTED`, non-overlapping responsive bottom-row partitioning in `crates/gesso-taut/src/overlay.rs`, and live scaling via `,`/`.` (`F1`/`F2`, `[`/`]`), `0` reset, `--ui-scale`, and `GESSO_UI_SCALE`.

### WRK-006 — Phase 4 flagship spatial UI for Taut Canvas Supervisor
- **Because:** Building a real spatial UI for Taut (`GRAPH`, `STATUS`, `INSPECT`, `LOGS`, `WATCH`, `REVIEWS`, `ANDON`) stress-tests Gesso's unified pipeline, `drape` semantic zoom, live code/log views, and custom status shaders on a genuine multi-process system.
- **Postcondition:** Taut spatial UI renders live `AF_UNIX` `SOCK_SEQPACKET` daemons and deterministic offline replay fixtures, with headless golden tests covering Macro/Meso/Micro zoom, active pull pulses, review cards, and Andon halt mode.
- **Spec:** `specs/005-taut-spatial-ui.md`
- **Result:** Verified on 2026-12-03 with `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (21/21 Rust tests passed, 0 warnings), `cargo build --release --offline -p gesso-taut --bin gesso_taut`, `python3 -m unittest discover -s python/tests -v` (3/3 passed), and visual inspection of rendered Macro/Meso/Micro/ANDON PNGs. Implemented `crates/gesso-taut/` with native `AF_UNIX` `SOCK_SEQPACKET` client + non-polling `WATCH` thread, topological `drape-core` canvas mapper preserving dragged card geometry across refreshes, animated Bezier pull pulses, Kanban review & red ANDON halt overlays, and `--demo` / `--sock` CLI modes. Also resolved `BUG-002` (110% idle CPU spin in `gesso-window`).

### WRK-005 — Phase 3 Python API and headless parity tests
- **Because:** `docs/charter.md` requires using Gesso from Python as well as Rust for scripting, prototyping, and visual tests.
- **Postcondition:** Python package builds and renders multi-card Gesso scenes headlessly to RGBA/PNG with automated pixel-parity tests against native Rust output.
- **Spec:** `specs/004-python-c-abi-bindings.md`
- **Result:** Verified on 2026-12-03 with `cargo build --release -p gesso-ffi`, `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (16/16 passed, 0 warnings, byte-exact 0-diff parity across all 196,608 RGBA bytes between direct Rust and C ABI), and `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v` (3/3 passed in `0.316s` on Python `3.14.4` with zero third-party Python dependencies). Implemented `crates/gesso-ffi/` (`crates/gesso-ffi/include/gesso.h`, panic-safe `cdylib`) and `python/gesso/` (`Renderer`, `Scene`, `Workspace`, `Camera`, `Color`) and visually inspected the Python-rendered micro PNG.

### WRK-004 — Phase 2 semantic zoom with hysteresis, drape card reflow, and interactive window shell
- **Because:** Infinite-canvas cards should adaptively reflow their inner layout via `drape-core` when resized or crossing semantic zoom tiers, and we need a thin Wayland/X11 shell (outside `gesso-core`) to validate 60+ FPS pan/zoom/resize feel.
- **Postcondition:** Semantic zoom tier switching (`Macro` / `Meso` / `Micro`) obeys hysteresis with zero flicker across continuous zoom sweeps, `drape-core` reflows cards with `0.0%` hard violations, and the interactive shell runs smoothly on Wayland.
- **Spec:** `specs/003-semantic-zoom-drape-cards-and-window-shell.md`
- **Result:** Verified on 2026-12-03 with `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (14/14 passed, 0 warnings) and `cargo build --release --offline -p gesso-window --bin gesso_demo`. Implemented `CanvasCard` + `SpatialWorkspace` (`crates/gesso-layout/src/card.rs`) compiling `Macro`/`Meso`/`Micro` trees for `drape-core` (`0.0581 ms` avg/solve, `0` hard violations and `0` flickers across 400 zoom steps and 136 resize steps) plus thin `winit 0.30` shell (`crates/gesso-window/`) reusing `GessoPipeline` directly while keeping `gesso-core` 100% headless. Visual inspection of rendered `Macro`/`Meso`/`Micro` PNGs caught and fixed 3 real card-layout polish issues.

### WRK-003 — Phase 1 unified 2D vector, text, Bezier edge, and WGSL shader pipeline
- **Because:** Gesso's core thesis is that SDF vector UI, diagrams/curves, crisp zoomable text, and live custom shaders live inside one scene graph and one GPU pipeline.
- **Postcondition:** Single render pass draws rounded SDF cards, anti-aliased cubic Bezier edges, glyph-atlas text, scissor-clipped regions, and a custom WGSL fragment shader card; headless golden tests verify visual correctness at `0.25x`, `1.0x`, and `4.0x` zoom.
- **Spec:** `specs/002-unified-render-pipeline.md`
- **Result:** Verified on 2026-12-03 with `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (10/10 passed, 0 warnings, `0.54s` `gesso-core`, `0.01s` `gesso-layout`) and visual inspection of rendered `0.25x`/`1.0x`/`4.0x` showcase PNGs. Implemented target-agnostic single-pass `GessoPipeline` (`crates/gesso-core/src/pipeline.rs`) combining analytic SDF rounded shapes/borders, adaptive `f64` de Casteljau AA cubic Bezier curves, zoom-aware `fontdue` shelf glyph atlas (`assets/fonts/`), nested scissor clipping, and validated inline custom WGSL shader cards on both Intel Arc Vulkan and Mesa `llvmpipe`.

### WRK-002 — Phase 0 headless wgpu, infinite camera, and drape-core spike
- **Because:** Before building the full renderer, we must prove on this host that headless `wgpu` renders deterministic RGBA/PNG frames (Intel Arc + Lavapipe fallback without a display), `f64 -> f32` camera math stays jitter-free at `10^6` world units, and `drape-core` links cleanly for `< 0.5 ms` card layout.
- **Postcondition:** Rust workspace compiles cleanly with `headless_boundary` passing; all worked examples from `specs/001-architecture-and-headless-spike.md` pass as automated tests (`cargo test --workspace`), including an offscreen RGBA render test and a `drape-core` card layout test.
- **Spec:** `specs/001-architecture-and-headless-spike.md`
- **Result:** Verified on 2026-12-03 with `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release` (5/5 passed, 0 warnings) and `python3 tools/gate.py` (8/8 gates, `headless_boundary` actively scanning `crates/gesso-core`). Both `Intel(R) Graphics (LNL)` (Vulkan IntegratedGpu) and `llvmpipe` (Vulkan Cpu) passed exact offscreen RGBA + PNG readback at `(1_000_000, -500_000)` world offset; `gesso-layout` verified hysteresis and solved the 6-node Taut card in `0.0566–0.0723 ms` avg (`TrainedGnn` via `assets/drape_phase3b.drap`, `0` hard violations) plus `TunedHeuristicFallback`.

### WRK-001 — Bootstrap Gesso operating system, mechanical gates, and Phase 0 spec
- **Because:** Gesso is a multi-session graphics and spatial-UI project; without sub-second file-based gates, explicit blind spots, and an architectural boundary guard, structural discipline and headless guarantees decay between sessions.
- **Postcondition:** `AGENTS.md`, `WORK.md`, `FIXME.md`, `JOURNAL.md`, `docs/charter.md`, `docs/gates.md`, `docs/origin.fi.md`, `specs/001-architecture-and-headless-spike.md`, `tools/gate.py`, and `.githooks/pre-commit` exist and pass `python3 tools/gate.py` in `< 1s`.
- **Spec:** `specs/001-architecture-and-headless-spike.md`
- **Result:** Completed on 2026-12-03. All 8 mechanical gates (including the `headless_boundary` architecture guard and `gate_self_honesty` check) pass in `< 50 ms` and are wired to `.githooks/pre-commit`.
