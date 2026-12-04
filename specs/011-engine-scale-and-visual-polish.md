# SPEC-011: Engine Scale & Visual Polish (Frustum Culling, Glyph-Atlas Eviction, SDF Shadows/Arrowheads & 100-Card Benchmark)

- **Status:** verified

## Problem & Scope

`docs/charter.md` identifies two concrete scaling blind spots in Gesso's unified pipeline—unbounded glyph-atlas fills during rapid zoom sweeps (which previously wiped the atlas mid-frame and corrupted earlier glyph quads) and unculled scene traversal when hundreds of cards sit outside the viewport—while visual hierarchy on dense graphs benefits from soft analytic card elevation shadows and directed Bezier edge arrowheads.

This spec hardens `gesso-core` and `gesso-layout` for 100+ card canvases at 60 FPS inside Gesso's existing single `wgpu::RenderPass`:

1. **`f64` World-Space Frustum Culling & `FrameStats` (`crates/gesso-core/src/pipeline.rs`, `crates/gesso-core/src/camera.rs`)**:
   - Compute the visible world frustum once per frame in `f64` (`camera.visible_world_rect(viewport)` expanded by `2.0 / camera.zoom` AA margin).
   - Cull `RoundedRect`, `DropShadow`, `CubicBezier` (via exact 4-point control-hull AABB expanded by stroke + arrow size), `ShaderRect`, `SparklineChart`, and `Text` (via conservative upper-bound world AABB) in `f64` world space **before** vertex generation, Bezier flattening, or `fontdue` glyph shaping.
   - Record and expose `FrameStats` (`total_commands`, `culled_commands`, `rendered_commands`, `batch_count`, `atlas_evictions`, `atlas_repacks`) on `GessoPipeline` and `HeadlessRenderer::last_frame_stats()`.
2. **Frame-Safe Shelf Glyph-Atlas Eviction & Repack (`crates/gesso-core/src/text.rs`, `crates/gesso-core/src/pipeline.rs`)**:
   - Track `frame_id`, per-glyph `last_used_frame`, `atlas_generation`, `eviction_count`, and `repack_count` in `TextEngine`.
   - When the `1024x1024` `R8Unorm` shelf atlas runs out of vertical room, evict stale glyphs (`last_used_frame < current_frame`), reset shelf cursors, and repack only active current-frame glyphs cleanly.
   - If `atlas_generation` advances mid-frame during `GessoPipeline::encode_scene`, re-encode the scene command buffer once (`<= 1` retry) so every glyph quad in the submitted frame references consistent, uncorrupted UVs in the uploaded atlas texture.
3. **Single-Pass Analytic SDF Drop Shadows & Directed Bezier Arrowheads (`crates/gesso-core/src/scene.rs`, `crates/gesso-core/src/shaders/sdf_shape.wgsl`, `crates/gesso-core/src/shaders/bezier_edge.wgsl`)**:
   - Add `DrawCmd::DropShadow(DropShadowCmd)` rendered directly inside `crates/gesso-core/src/shaders/sdf_shape.wgsl` via an analytic rounded-box Gaussian error-function (`erf`) falloff—requiring zero extra render passes and batching directly with `RoundedRect` into `BatchKind::Sdf`.
   - Add `arrow_end: f64` to `CubicBezierCmd` (`Scene::push_directed_cubic_bezier`) rendered as an exact analytic anti-aliased isosceles-triangle SDF inside `crates/gesso-core/src/shaders/bezier_edge.wgsl` aligned to the exact curve arrival tangent $B'(1)$, trimming the curve polyline cleanly inside the arrowhead base so round stroke caps never protrude past the tip.
   - Wire soft elevation shadows onto `CanvasCard` and directed arrowheads onto `SpatialWorkspace` edges in `crates/gesso-layout/src/card.rs`.
4. **100-Card Headless Stress Benchmark**:
   - Stress-test a 100-card, 140-edge workspace at `1280x720` across both full-overview (`Macro`) and zoomed-in (`Micro`, >85% culled) views, asserting that steady-state per-frame encode + GPU render time on hardware Vulkan (`AdapterPreference::Auto`) stays within the `16.6 ms` (60 FPS) budget and that Mesa `llvmpipe` renders deterministically without errors.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `crates/gesso-core` and `crates/gesso-layout`.

### Example 1 — `f64` World-Space Frustum Culling Zero-False-Cull & Skip Ratio

Given a `640x480` viewport with `Camera2D::new([0.0, 0.0], 1.0)` (visible world `[-320, 320] x [-240, 240]`):
- Push 1 visible card at `(-100, -60, 200, 120)` plus 100 off-screen cards distributed at `x >= 2000.0` (each with shadow, rounded rect, Bezier edge, and text).
- Render and inspect `renderer.last_frame_stats()`:
  - `culled_commands >= 400` (all 100 off-screen cards' shadows, rects, curves, and text culled before vertex/glyph work).
  - Rendered pixels match an identical 1-card scene byte-for-byte (`0` diff across all `640 * 480 * 4` RGBA bytes).
- A cubic Bezier whose endpoints `p0 = (-500, 0)` and `p3 = (-500, 0)` are off-screen but whose control points `p1 = (300, -100)`, `p2 = (300, 100)` pull the curve across the center of the viewport MUST NOT be culled (convex-hull AABB invariant) and renders visible pixels at screen center.

### Example 2 — Rapid Zoom-Sweep Glyph-Atlas Exhaustion & Safe Eviction/Repack

On a `HeadlessRenderer` (`ATLAS_SIZE = 1024`), render 45 consecutive frames sweeping font screen size from `18 px` to `118 px` (rendering full alphanumeric strings in both `Sans` and `Mono`):
- The shelf atlas exceeds capacity during the sweep, triggering `atlas_repacks >= 1` and `atlas_evictions > 0` with zero panics or `wgpu` validation errors.
- On a frame that deliberately triggers a mid-frame repack (drawing 10 distinct text runs across the viewport), the first text run AND the last text run both produce crisp non-background ink pixels in their exact screen bounding boxes (proving zero mid-frame UV corruption).

### Example 3 — Analytic SDF Drop Shadow Falloff & Directed Bezier Arrowhead Geometry

1. **Analytic SDF Drop Shadow** at `240x180`, `Camera2D::new([120.0, 90.0], 1.0)`:
   - Draw a `DropShadowCmd` (`rect = (60, 50, 120, 80)`, `corner_radius = 12`, `offset = [0, 8]`, `blur_radius = 16`, `spread = 0`, `color = rgba(0, 0, 0, 200)`) on a light slate background (`0xE2E8F0`), followed by a crisp white card on top.
   - Measure shadow luminance along a vertical line below the card bottom edge (`y = 132, 138, 146, 174`): brightness increases monotonically from dark penumbra near the card edge back to pure background far away (`lum(132) < lum(138) < lum(146) < lum(174)`), confirming smooth Gaussian falloff without hard quad clipping.
2. **Directed Bezier Arrowhead** at `260x140`, `Camera2D::new([130.0, 70.0], 1.0)`:
   - Draw `push_directed_cubic_bezier([30, 70], [90, 20], [150, 120], [210, 70], 4.0, 0xF59E0B, 16.0)`.
   - Tip pixel `(209, 70)` and interior arrow pixels `(200, 68)` / `(200, 72)` match amber (`0xF59E0B`), while `(214, 70)` just past the tip stays pure background (`0x12161E`)—confirming the stroke does not protrude past the sharp arrowhead tip.

### Example 4 — 100-Card Spatial Workspace Stress Benchmark (`< 16.6 ms`) & Golden Render

Construct a `10 x 10` grid of 100 `CanvasCard`s with 140 directed Bezier edges, shadows, sparklines, and status shaders at `1280x720`:
- Verify both **Macro overview** (all 100 cards visible) and **Micro zoomed view** (~6–12 cards visible, `culled_commands > 75%` of total commands).
- On `AdapterPreference::Auto` (hardware Vulkan), warm up 2 frames and measure steady-state average frame time over 10 renders (encode + GPU submit + readback): average frame time stays `< 16.6 ms` (with GPU-only encode + submit strictly faster).
- Dump golden PNGs (`shadows_and_arrows`, `hundred_cards_overview`, and `hundred_cards_micro` under gitignored `outputs/` when `GESSO_DUMP_PNG=1`) for visual inspection.

## Blind Spots

- **Headless readback (`map_async` + `device.poll(Maintain::Wait)`) adds CPU-GPU sync overhead not present in windowed VSync**: The benchmark measures full headless readback time (`encode + submit + readback`), which is strictly conservative (slower than windowed rendering); however, it does not measure OS compositor / Wayland swapchain latency.
- **Extreme single-frame atlas overflow**: If a single frame contains >100 unique `128 px` glyphs that cannot fit simultaneously in a `1024x1024` atlas even after evicting all prior frames, capping mid-frame retries at `1` prevents infinite loops, though the earliest glyphs in that extreme single frame would drop until `ATLAS_SIZE` is increased dynamically in a future milestone.
- **Analytic SDF shadow approximates a rounded-box Gaussian along the signed distance normal**: For large blur radii relative to small corner radii, the SDF-normal Gaussian is slightly sharper at outer corners than an exact 2D separable box-Gaussian convolution, which is imperceptible for UI card elevation shadows and avoids multi-pass offscreen blur textures.
