# Gesso

**Headless-first infinite spatial canvas engine in Rust (`wgpu`) & zero-dependency Python.**

Gesso unifies analytic SDF vector UI, directed cubic Bezier graphs, crisp zoom-aware typography, GPU RGBA textures, multi-series telemetry sparklines, ear-clipped 2D vector paths, and live-editable custom WGSL fragment shaders inside **one scene representation and one single `wgpu::RenderPass`**. Inner card reflow across semantic zoom tiers (`Macro` / `Meso` / `Micro`) is powered by `drape-core`, and every visual capability runs headlessly without a display server (`WAYLAND_DISPLAY="" DISPLAY=""`) on both hardware Vulkan and Mesa Lavapipe software Vulkan.

---

## Visual Showcase

### Bidirectional Interactive Python Spatial Notebook (`gesso.show` v2)
Live SDF controls (`Slider`, `Toggle`, `TextInput`, `Button`, `Label`), `drape-core` telemetry cards, live 32×32 GPU RGBA interference heatmap, custom WGSL shader, and vector waveform driven over zero-dep NDJSON stdio from [python/examples/interactive_wave_notebook.py](python/examples/interactive_wave_notebook.py):

![Interactive Python Spatial Notebook](assets/showcase/interactive_notebook.png)

### GPU RGBA Textures, Linear Gradients & General 2D Vectors
Single-pass `Nearest`/`Linear` RGBA textures, concave ear-clipped polygons, dashed polylines, arcs, donut ring sectors, and arbitrary-angle linear gradients exported to both PNG and deterministic SVG 1.1 from [python/examples/heatmap_and_vector_showcase.py](python/examples/heatmap_and_vector_showcase.py):

![GPU Textures and 2D Vector Primitives](assets/showcase/heatmap_and_vectors.png)

### 1,000-Card Scale with Hardware SDF Instancing & `SpatialGridIndex`
1,000 cards, 1,167 edges, and 4 labeled cluster frames rendered at **7.31 ms/frame (~137 FPS)** in full `Macro` overview (`3,008` hardware SDF instances in `10` batches) and **7.23 ms/frame** zoomed into `Micro` detail (`99.1%` culled by `SpatialGridIndex`, `0.99 ms` `drape-core` solve):

![1,000-Card Spatial Overview](assets/showcase/thousand_cards_macro.png)

---

## Architecture

```mermaid
flowchart LR
    Py["python/gesso/ (Zero-Dep ctypes + Notebook NDJSON v2)"] --> FFI["crates/gesso-ffi/ (Panic-Safe C ABI cdylib)"]
    Py -. "NDJSON stdio (--stdio / --worker)" .-> Win["crates/gesso-window/ (Thin winit Shell + gesso_watch)"]
    FFI --> Core["crates/gesso-core/ (Headless Single-Pass wgpu Pipeline + SVG)"]
    FFI --> Layout["crates/gesso-layout/ (drape-core Cards, SpatialGridIndex, Groups, CodeEditor)"]
    Layout --> Core
    Win --> Layout
    Win --> Core
    Taut["crates/gesso-taut/ (Flagship Taut Supervisor Spatial Workbench)"] --> Win
    Taut --> Layout
    Taut --> Core
```

### Core Architectural Invariants

1. **One unified GPU pipeline** ([crates/gesso-core/](crates/gesso-core/)): hardware-instanced analytic SDF shapes/shadows, adaptive `f64` de Casteljau Bezier curves & arrowheads, zoom-aware `fontdue` glyph atlas with frame-safe LRU eviction, RGBA textures, linear gradients, ear-clipped vector paths, sparklines, and live user WGSL fragment shaders execute in strict painter's order in a single `wgpu::RenderPass` — plus deterministic vector SVG 1.1 export.
2. **Headless-first** (enforced by [tools/gate.py](tools/gate.py)): `crates/gesso-core/` never imports windowing crates; every visual feature is tested headlessly via offscreen RGBA/PNG readback.
3. **Layout belongs to Drape** ([crates/gesso-layout/](crates/gesso-layout/)): `drape-core` solves responsive card layouts (`< 0.1 ms/card`, `0.0%` hard violations) with real `fontdue` text metrics, semantic zoom hysteresis, uniform `SpatialGridIndex`, multi-select/marquee, labeled `CardGroup` frames, snap alignment guides, and syntax-highlighted live code editing with selection and 128-step undo/redo.
4. **Infinite-canvas precision**: world coordinates live in `f64` and project camera-relative to `f32` before GPU upload, preventing jitter at `10^6` world offsets or deep zoom.

---

## Quickstart

### 1. Standalone Setup & Headless Verification (Rust + Python + Gates)

Gesso links sibling `drape-core` (`../drape/rust/drape-core`) for sub-millisecond card layout:

```bash
# Clone sibling drape alongside gesso (if not already present)
git clone https://github.com/cheery/drape.git ../drape

# Structural & architectural boundary gates (< 0.1s)
python3 tools/gate.py

# Build C ABI cdylib & interactive binaries, run all Rust + Python headless tests
WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut
WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release
WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v

# Optional: editable Python install (`gesso-watch` console script, zero third-party deps)
pip install --no-build-isolation -e ./python
```

### 2. Interactive Desktop Apps (Wayland / X11)

```bash
# Interactive multi-card Drape + live WGSL shader editor demo
cargo run --release -p gesso-window --bin gesso_demo

# Flagship Taut spatial supervisor workbench (offline deterministic demo or live AF_UNIX daemon)
cargo run --release -p gesso-taut --bin gesso_taut -- --demo
cargo run --release -p gesso-taut --bin gesso_taut -- --name taut-custom

# Bidirectional interactive Python spatial notebook (live sliders, heatmap, WGSL shader)
PYTHONPATH=python python3 python/examples/interactive_wave_notebook.py
# Or run any Python script directly in gesso_watch (auto-detects Notebook vs build() hot-reload):
cargo run --release -p gesso-window --bin gesso_watch -- python/examples/interactive_wave_notebook.py
```

### 3. Zero-Dependency Python API

Installable directly from [python/pyproject.toml](python/pyproject.toml) (zero third-party runtime dependencies; Python `>= 3.10`):

```python
import gesso

app = gesso.Notebook(title="Quick Canvas", camera=gesso.Camera((0.0, 0.0), 0.9))
app.slider("freq", "Frequency", 0.5, 8.0, value=2.5, step=0.25)

@app.render
def draw(ctx: gesso.NotebookContext) -> gesso.Scene:
    s = gesso.Scene(gesso.Color.from_hex(0x0B1020))
    s.linear_gradient_rect(
        -180, -90, 360, 180,
        start_color=gesso.Color.from_hex(0x0284C7),
        end_color=gesso.Color.from_hex(0x22C55E),
        angle_deg=35.0,
        corner_radius=14.0,
    )
    s.text(-140, -14, f"f = {ctx.value('freq'):.2f} Hz", font_size=26.0, mono=True)
    return s

# Open live interactive window (or render headlessly with `app.render_headless(...)`)
gesso.show(app)
```

See [python/examples/README.md](python/examples/README.md) for curated examples covering Drape dashboards, Bezier architecture graphs, WGSL shader galleries, heatmaps/vectors, and live spatial notebooks.

---

## Interactive Controls

| Action | Shortcut / Gesture |
| --- | --- |
| Pan / Zoom | Left-drag empty canvas or Middle-drag / Mouse wheel (or `+` / `-`) |
| Fit all / Reset camera / Semantic tiers | `F` / `R` / `1` (Macro), `2` (Meso), `3` (Micro) |
| Card search / Minimap / Export PNG+SVG | `/` or `Ctrl+K` / `M` / `Ctrl+S` |
| Multi-select & Marquee | `Shift+Click` cards, `Shift+Drag` empty canvas, `Ctrl+A` |
| Card Groups & Alignment Snapping | `Ctrl+G` (group), `Ctrl+Shift+G` (ungroup), drag group header, hold `Alt` to bypass snap |
| Port-to-Port Bezier Wire Authoring | Drag from a card's right output port socket to another card's input port (toggles edge) |
| Live Code Pane (`Micro`) | Click code to edit, `Shift+Arrows`/drag to select, `Ctrl+C`/`X`/`V`, `Ctrl+Z` / `Ctrl+Shift+Z` (`Ctrl+Y`) |
| HiDPI Overlay UI Scale / Pause shaders | `,` / `.` (`F1`/`F2`, `[`/`]`, `0` reset) / `Space` |

---

## Measured Benchmarks (1,000 Cards @ 1280×720)

Measured via `spec018_example_3_thousand_card_60fps_benchmark_and_golden` (includes full synchronous GPU→CPU RGBA readback):

| Adapter | Scenario | Visible / Solved | SDF Instances / Batches | Mean Frame Time |
| --- | --- | --- | --- | --- |
| Intel(R) Graphics (LNL) Vulkan | 1,000-card Macro overview | 1,000 visible (LOD) | 3,008 instances / 10 batches | **7.31 ms/frame** |
| Intel(R) Graphics (LNL) Vulkan | 1,000-card Micro zoomed | 9 solved (`0.99 ms` Drape) | 99.1% culled via `SpatialGridIndex` | **7.23 ms/frame** |
| Mesa `llvmpipe` (Software CPU Vulkan) | 1,000-card Macro overview | 1,000 visible (LOD) | 3,008 instances / 10 batches | **15.28 ms/frame** |
| Mesa `llvmpipe` (Software CPU Vulkan) | 1,000-card Micro zoomed | 9 solved (`1.10 ms` Drape) | 99.1% culled via `SpatialGridIndex` | **16.44 ms/frame** |

---

## Project Documentation

- [docs/charter.md](docs/charter.md) — Founding thesis, scope boundaries, and known blind spots.
- [docs/gates.md](docs/gates.md) — Sub-second mechanical gates and declared blind spots.
- [specs/](specs/) — Spec-before-code contracts (`specs/001-architecture-and-headless-spike.md` through `specs/019-standalone-polish-typography-and-wire-authoring.md`).
- [WORK.md](WORK.md), [FIXME.md](FIXME.md), [JOURNAL.md](JOURNAL.md) — WIP-1 queue, defect ledger, and architectural decision log.
