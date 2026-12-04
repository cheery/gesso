# Gesso Charter

> Provenance: distilled from the original Finnish project seed preserved verbatim at [docs/origin.fi.md](origin.fi.md).

## Purpose

**Gesso** is a 2D vector and spatial UI renderer designed from the ground up for an **infinite, zoomable canvas** where **text, diagrams/graphs, live code, and custom shaders** live inside the **same graphics pipeline**.

Traditional UI stacks split these worlds apart: DOM/CSS struggles with smooth infinite-canvas transforms and custom shaders, while game engines treat crisp vector typography and dynamic adaptive layout as afterthoughts. Gesso closes that gap by pairing two focused engines:

- **Gesso** (*primes and draws the canvas*): Rust graphics engine + Python API providing `f64`-precision infinite camera transforms, unified vector/text/shader rendering, clipping, and headless offscreen rendering for deterministic testing.
- **Drape** (*computes structure and layout*): sibling neuro-symbolic layout crate (`drape-core`, `< 0.5 ms` on CPU, `0.0%` hard-constraint violations) that dynamically reflows the contents of individual cards/windows on the infinite canvas whenever a card is resized or crosses a **semantic zoom** threshold.

## Flagship Living Demo: Spatial UI for Taut

Rather than building throwaway toy demos, Gesso's primary end-to-end demo application is a **spatial Canvas UI for Taut** (sibling Lean Linux Canvas Supervisor exposing an `AF_UNIX` `SOCK_SEQPACKET` control plane):

- **Graph & Pull Topology**: Taut's `GRAPH` nodes and capability `pulls`/leases render as an interactive spatial graph with anti-aliased Bezier edges and live event pulses driven by `WATCH`.
- **Semantic Zoom + Drape Reflow**: Each Taut node is a Gesso card whose inner layout dynamically reflows via `drape-core` across zoom tiers — from compact status pills (Macro) to metric summary cards (Meso) to full live workspaces with `LOGS` streams, telemetry sparklines, and status shaders (Micro).
- **Human Governance Surfaces**: Kanban `REVIEWS` (`APPROVE`/`REJECT`) and `ANDON` halt overlays live natively on the canvas, backed by both live `SOCK_SEQPACKET` mode and deterministic offline fixture/replay mode for headless CI.

## Core Design Pillars

1. **Unified Graphics Pipeline**: Vector primitives (SDF rounded rects, borders, circles, anti-aliased Bezier curves, charts), crisp zoomable text, live code surfaces, and user WGSL shaders share one scene graph, one camera transform, and one GPU render pass model.
2. **Headless-First Verification**: Core rendering runs without a display server (via Vulkan/Lavapipe or fallback GPU adapter) and outputs deterministic RGBA buffers / PNGs for automated golden-image and pixel-invariant tests.
3. **Dual-Language Access (Rust + Python)**: Core rendering, camera math, and layout bridging are written in Rust; a clean Python API exposes headless rendering, scene construction, and interactive prototyping.
4. **Strict Separation of Concerns**: Windowing and input event loops (`winit`) live strictly outside the core renderer crate; layout constraint solving stays in `drape-core`; Taut protocol parsing stays in the Taut UI crate.

## Phased Roadmap

| Phase | Goal | Exit Signal |
| --- | --- | --- |
| **Phase 0 — Architecture & Headless Spike** | Prove `wgpu` headless RGBA/PNG rendering (Intel Arc + Lavapipe fallback), `f64 -> f32` infinite camera math, and `drape-core` Rust linking on this host. | Headless spike passes deterministic pixel assertions and `drape-core` sub-ms layout test with zero display server dependency. |
| **Phase 1 — Unified 2D Vector, Text & Shader Pipeline** | Build the core scene graph, SDF vector primitives, anti-aliased Bezier/graph edges, zoomable glyph text rendering, clipping, and first-class custom WGSL shader cards in one render pass. | Golden headless renders verify crisp shapes, legible text, curves, and a live custom shader composited in a single pass across `0.25x`, `1x`, and `4x` zoom. |
| **Phase 2 — Drape Semantic Zoom & Windowed Interaction** | Couple semantic zoom tiers (with hysteresis) to `drape-core` card reflow and add a thin Wayland/X11 interactive window shell (pan, zoom-to-cursor, card resize, live code editing). | 60+ FPS interactive pan/zoom/resize with `0.0%` layout violations and zero zoom-tier flicker. |
| **Phase 3 — Python API** | Expose Gesso scenes, headless rendering, and `drape`-backed cards to Python with automated parity tests. | Python script builds and renders a multi-card canvas headlessly to PNG/bytes matching Rust output. |
| **Phase 4 — Taut Spatial UI Demo** | Build the live + offline-replay Taut Canvas UI (`GRAPH`, `STATUS`, `INSPECT`, `LOGS`, `WATCH`, `REVIEWS`, `ANDON`). | Headless golden snapshots pass for Macro/Meso/Micro zoom + Andon state, and live `taut daemon` control works interactively. |

*(Phases 0–4 and follow-on hardening milestones `WRK-001`–`WRK-016` are complete and verified in `WORK.md`.)*

## Scope Boundaries

Gesso's identity is a **GPU-native infinite-canvas spatial UI and visual-computing toolkit** (Rust core + Python API, with `drape-core` owning inner card layout). To keep the architecture sharp as the project grows past v0.1, scope is bounded explicitly:

### In Scope (Core & Post-v0.1 Directions)

1. **Richer 2D GPU visual primitives (`crates/gesso-core`)**:
   - Image and RGBA/GPU texture quads (NumPy/image arrays, heatmaps, plots, live framebuffers) composited in the same single render pass.
   - General 2D vector paths and fills (polylines/polygons, arcs/rings, dashed strokes, linear/radial gradients) alongside SDF shapes, Bezier curves, sparklines, and custom WGSL shader cards.
2. **Bidirectional interactive Python notebooks (`crates/gesso-ffi`, `crates/gesso-window`, `python/`)**:
   - Evolving `gesso_watch` / `gesso.show` from save-triggered reload into lightweight bidirectional canvas events (clicks, drags, sliders, text inputs routed back to a running Python process) so Python users can build GPU-native spatial notebooks and dashboards.
3. **Canvas-scale spatial editing & live-code ergonomics (`crates/gesso-layout`, `crates/gesso-window`)**:
   - Multi-select (marquee drag / `Shift+Click`), spatial grouping/frames with semantic zoom over clusters, alignment/snap guides, and interactive port-to-port Bezier wire authoring.
   - Crisp live-code surface polish inside `Micro` cards: text selection (`Shift+Arrows` and drag-select), undo/redo history, and bold/italic/symbol font fallback.
4. **Scale, packaging & real-world validation**:
   - Spatial indexing (BVH/uniform grid) and GPU instancing to sustain 60 FPS across 1,000–10,000 cards.
   - Clean Python packaging, root project documentation with rendered examples, and live soak testing of `gesso-taut` against evolving `taut` daemons.

### Out of Scope (Explicit Non-Goals)

- **HTML, DOM, or CSS layout engines**: Gesso exists specifically to avoid DOM/CSS trade-offs on an infinite GPU canvas; inner layout belongs to `drape-core`, not a re-implemented flexbox/CSS engine.
- **A full IDE or LSP client**: Live-code cards should feel fast, accurate, and pleasant for shaders, scripts, and logs, without turning Gesso into an editor/LSP host.
- **A 3D game engine or CAD kernel**: The spatial world remains a 2D `f64` infinite canvas (custom WGSL shader cards can still render 3D raymarching inside their own rect).
- **Domain/supervisor logic inside core crates**: `crates/gesso-core`, `crates/gesso-layout`, and `crates/gesso-window` stay domain-agnostic; `crates/gesso-taut` (and any future spatial apps) remain thin consumers over their own protocols.

## Quality Metrics & Honest Blind Spots

| Metric | Target | What This Metric Cannot See (Blind Spots) |
| --- | --- | --- |
| **Headless pixel & golden parity** | Exact/bounded-tolerance RGBA checks across zoom levels (`0.25x..4x`) and pan offsets (`10^6` world units) | Subtle subpixel font hinting discomfort, aesthetic legibility, or driver-specific GPU artifacts that differ between Lavapipe and Intel Arc hardware. |
| **Frame time (interactive)** | `<= 16.6 ms` p95 (60 FPS) with `drape` card reflow `<= 0.5 ms` per card | Input-to-photon Wayland compositor latency, thermal throttling, or worst-case glyph atlas eviction stalls during rapid font-size sweeps. |
| **Architectural boundary gates** | `100%` pass in `< 1s` via `tools/gate.py` | Runtime coupling via global state, poorly designed public APIs, or transitive crate dependencies that violate layering. |
| **Taut protocol correctness** | Zero crashes/hangs across live `SOCK_SEQPACKET` and fixture replays | Race conditions under extreme `WATCH` event storms or semantic mismatches when Taut's protocol evolves upstream. |
