# SPEC-008: Unified GPU Telemetry Sparklines & Time-Series Charts

- **Status:** verified

## Problem & Scope

Diagrams and time-series charts are first-class primitives in Gesso's unified pipeline (`docs/charter.md`), and Taut's `STATUS` telemetry (`cpu_usage_usec`, `memory_current`) becomes far more informative when surfaced as live sparklines inside `Meso` and `Micro` node cards rather than instantaneous point numbers alone.

`WRK-010` adds a first-class GPU multi-series sparkline/area-chart primitive to `GessoPipeline`, integrates it as a `drape-core`-governed card slot in `gesso-layout`, and wires live + offline telemetry history into `gesso-taut`:

1. **Unified single-pass `DrawCmd::SparklineChart` primitive** (`crates/gesso-core/src/scene.rs`, `crates/gesso-core/src/pipeline.rs`, `crates/gesso-core/src/shaders/area_fill.wgsl`):
   - Represent charts directly in `Scene` via `SparklineSeries` (`label`, `values`, `stroke_color`, `fill_color`, `stroke_width`, optional `domain`) and `SparklineChartCmd` (`rect`, `corner_radius`, `background`, `border_color`, `grid_color`, `grid_lines`, `series`).
   - Add a hardware-interpolated translucent vertical-gradient area-fill pipeline (`crates/gesso-core/src/shaders/area_fill.wgsl`) alongside existing analytic SDF capsules (`crates/gesso-core/src/shaders/bezier_edge.wgsl`) and SDF rounded shapes (`crates/gesso-core/src/shaders/sdf_shape.wgsl`), executing gridlines, gradient area fills, anti-aliased multi-series polylines, and terminal sample indicator dots in strict painter's order inside **ONE single `wgpu::RenderPass`**.
   - Handle edge cases cleanly in `f64` camera-relative coordinates: empty series, single-sample series, constant/flat series (`min == max`), non-finite samples (`NaN`/`inf`), and large world offsets (`10^6`).
2. **`drape-core`-governed `CardSlot::Sparkline` inside `CanvasCard`** (`crates/gesso-layout/src/card.rs`):
   - Add `CanvasCard::sparklines: Vec<SparklineSeries>`, `CardSlot::Sparkline` (`NodeRole::Media`), and `SolvedCardLayout::sparkline_rect`.
   - Render multi-series sparklines with compact color-keyed series labels inside both `Meso` and `Micro` cards with `0` `drape-core` hard-constraint violations.
3. **Live & deterministic Taut telemetry history** (`crates/gesso-taut/src/telemetry.rs`, `crates/gesso-taut/src/mapper.rs`, `crates/gesso-taut/src/app.rs`):
   - Maintain a bounded per-node ring buffer (`TelemetryHistory`, capacity `48`) recording `cpu_ms` (`cpu_usage_usec / 1000.0`) and `mem_mb` (`memory_current / 1 MiB`) across live `STATUS` updates (1 Hz lightweight telemetry refresh + `WATCH` events) and deterministic `--demo` replay.
   - Project each node's dual-series `CPU` (cyan) + `MEM` (emerald, or crimson under fault/ANDON) history directly into its `CanvasCard::sparklines`.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `gesso-core`, `gesso-layout`, and `gesso-taut`.

### Example 1 — Single-Pass Multi-Series Sparkline Rendering & Edge-Case Safety (`gesso-core`)

Render a `320 x 160` `SparklineChartCmd` containing two overlapping series — Series A (cyan rising ramp `[1.0, 3.0, 2.0, 5.0, 8.0]`, translucent cyan area fill) and Series B (emerald wave `[6.0, 4.0, 5.0, 3.0, 4.0]`, translucent emerald fill) — on both `Auto` (Intel Arc Vulkan) and `SoftwareFallback` (`llvmpipe`):

- Both cyan (`B > 150, G > 110`) and emerald (`G > 140, R < 100`) foreground pixels appear strictly inside the chart plot rect, with zero pixels leaking outside the chart bounds.
- Edge-case charts (empty series, 1-sample series, constant `[5.0, 5.0, 5.0]` series, and `NaN` values) render cleanly with zero panics and zero `NaN` vertices.
- Multi-zoom (`0.5x`, `1.0x`, `2.5x`) and million-offset `(1_000_000.0, -500_000.0)` renders produce valid PNGs with matching chart coverage.

### Example 2 — `drape-core` Card Slot Reflow with Sparklines Across `Macro`/`Meso`/`Micro` (`gesso-layout`)

Given a `CanvasCard` populated with 2 `SparklineSeries` (`CPU` and `MEM`), 3 KPI metrics, and `Micro` code lines:

- At `Macro` zoom (`0.35x`): `sparkline_rect` is `None` (clean overview tile).
- At `Meso` (`0.85x`) and `Micro` (`1.50x`): `sparkline_rect` is `Some(rect)` strictly inside `card.rect`, non-overlapping with `Header`, `ShaderBanner`, `MetricsPanel`, and `CodePane`, with `0` `drape-core` hard-constraint violations across a resize sweep `[240..=640]`.

### Example 3 — Taut `TelemetryHistory` Ring Buffer & Bounded Eviction (`gesso-taut`)

Feed 60 consecutive `TautSnapshot` updates into `TelemetryHistory::new(48)`:

- Each node retains at most `48` samples (FIFO eviction of oldest entries).
- Latest recorded `cpu_ms` and `mem_mb` match the 60th snapshot's `cpu_usage_usec / 1000.0` and `memory_current / (1024 * 1024)` within `1e-6`.
- Mapping into `SpatialWorkspace` populates `card.sparklines.len() == 2` (`CPU` and `MEM`) for every node with `0` `drape-core` violations at both `Meso` and `Micro` zoom.

### Example 4 — Headless Visual Golden Composition of Taut Sparkline Cards (`gesso-taut`)

Render the 4-node Taut Diamond Reactor with seeded `TelemetryHistory` headlessly (`1280 x 720`) in `Meso` (`0.68x`) and `Micro` (`1.35x`) on both `Auto` (Intel Arc Vulkan) and `SoftwareFallback` (`llvmpipe`):

- Every `Meso`/`Micro` node card contains distinct cyan (`CPU`) and emerald (`MEM`) sparkline pixels inside its `drape-core`-solved `sparkline_rect`.
- Both frames encode valid PNGs and pass visual inspection.

## Blind Spots

- **Cumulative `cpu_usage_usec` vs. instantaneous CPU rate**: `TelemetryHistory` records `cpu_usage_usec / 1000.0` directly (matching the KPI card's `CPU` reading), so on live `cgroup v2` daemons the `CPU` curve rises monotonically during work bursts and flattens when idle; computing a derivative/rate series (`Δcpu / Δt`) can be added as an optional mode later.
- **No interactive hover crosshair tooltip on individual sparkline samples**: `WRK-010` renders static axis-free sparklines with series legend labels and terminal value dots; cursor-scrubbing tooltips over individual timestamps are deferred.
- **Shared vs. independent Y-axes**: Each `SparklineSeries` auto-scales independently to its own `[min, max]` (unless `domain` is explicitly specified), so `CPU` (`ms`) and `MEM` (`MB`) both fill the vertical plot range clearly without one unit dwarfing the other; users comparing absolute magnitudes across series should inspect the adjacent KPI cards.
