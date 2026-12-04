# SPEC-015: GPU RGBA Image/Texture Quads & Rich 2D Vector Primitives

- **Status:** verified

## Problem & Scope

`docs/charter.md` (`## Scope Boundaries`) identifies two high-leverage additions to `crates/gesso-core` that unlock scientific/ML plotting, heatmaps, rich dashboards, and custom diagrams across both Rust and Python without breaking Gesso's single-pass headless architecture:

1. **First-Class GPU RGBA Image / Texture Quads (`crates/gesso-core/src/scene.rs`, `crates/gesso-core/src/pipeline.rs`, `crates/gesso-core/src/shaders/image_quad.wgsl`)**:
   - Add `ImageId(pub u32)`, `ImageFilter::{Linear, Nearest}`, and `DrawCmd::ImageRect(ImageRectCmd)` supporting `f64` world rectangles, sub-region `uv_rect: [f32; 4]`, RGBA `tint`, analytic SDF rounded-corner masking (`corner_radius`), and crisp optional borders inside the single `wgpu::RenderPass`.
   - Expose `register_image(width, height, rgba, filter) -> Result<ImageId, String>` and `update_image(image_id, width, height, rgba, filter) -> Result<(), String>` on `GessoPipeline` and `HeadlessRenderer`, reusing the GPU texture in-place via `queue.write_texture` when dimensions and filter mode are unchanged.
2. **General 2D Vector Primitives (`crates/gesso-core/src/vector.rs`, `crates/gesso-core/src/shaders/gradient_rect.wgsl`, `crates/gesso-core/src/pipeline.rs`, `crates/gesso-core/src/svg.rs`)**:
   - Add `DrawCmd::LinearGradientRect(LinearGradientRectCmd)` with arbitrary `angle_deg` (`0°` = left-to-right, `90°` = top-to-bottom), analytic SDF rounded corners, and optional border, exported as a real `<linearGradient>` in `export_scene_svg`.
   - Add `DrawCmd::VectorPath(VectorPathCmd)` supporting arbitrary simple polygons and polylines (both convex and concave) via zero-dependency `f64` ear-clipping triangulation for solid fills, and `f64` arc-length dash subdivision (`dash_pattern`) rendered as anti-aliased capsules through `bezier_pipeline`, exported as `<polygon>` / `<polyline>` with scaled `stroke-dasharray` in `export_scene_svg`.
   - Provide ergonomic `Scene` builders: `push_image_rect`, `push_linear_gradient_rect`, `push_polyline`, `push_polygon`, `push_arc`, and `push_ring_sector` (donut/pie/gauge wedges exercising concave polygon fills).
3. **Panic-Safe C ABI & Zero-Dep Python API (`crates/gesso-ffi`, `python/gesso/`, `python/examples/heatmap_and_vector_showcase.py`)**:
   - Expose image registration/updates and all new vector primitives across `crates/gesso-ffi/src/lib.rs`, `crates/gesso-ffi/include/gesso.h`, and `python/gesso/native.py` with byte-exact Rust/Python parity and a curated headless showcase example exporting both PNG and SVG.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `crates/gesso-core`, `crates/gesso-ffi`, and `python/tests/`.

### Example 1 — GPU RGBA Image Quads (`Nearest` vs `Linear`, Sub-UV, Rounded SDF Mask & In-Place Update)

1. Register a `2 x 2` checkerboard RGBA texture `[Red, Green; Blue, White]` with `ImageFilter::Nearest` and render into a `160 x 160` world rect with `corner_radius = 24.0`:
   - Sample each quadrant center (`TL -> Red`, `TR -> Green`, `BL -> Blue`, `BR -> White`) within `<= 3` channel tolerance.
   - Sample the outer corner pixel `(rect_x + 2, rect_y + 2)`: it must equal the scene background color (confirming analytic SDF rounded-corner clipping).
2. Call `update_image` in-place to replace the `2 x 2` texture with solid Cyan `[0, 255, 255, 255]` and re-render:
   - All 4 quadrant centers now match Cyan within `<= 3` tolerance.
3. Verify invalid payloads (e.g., `width == 0`, mismatched `rgba.len() != width * height * 4`, or out-of-range `ImageId`) return deterministic `Err(...)` without panicking.

### Example 2 — Concave Ear-Clipping Triangulation, `f64` Arc-Length Dashing & Ring Sectors

1. **Concave L-shape / 5-point star polygon**:
   - `triangulate_polygon` on a non-convex 6-vertex L-shape (`area = 100*100 - 50*50 = 7500`) produces exactly `4` triangles whose total unsigned area equals `7500.0` within `1e-6`.
   - Rendering the concave L-shape headlessly fills the solid arms and leaves the concave cutout empty (matching background color).
2. **Dashed polyline (`[20.0, 20.0]`)**:
   - `dash_polyline_segments` on a horizontal segment `(0, 0) -> (100, 0)` with pattern `[20.0, 20.0]` produces 3 dash segments `[0..20]`, `[40..60]`, `[80..100]`.
   - Headless render confirms colored pixels at `x = 10, 50, 90` and background pixels inside the gaps at `x = 30, 70`.
3. **Ring sector & arc**:
   - A `90°` ring sector (`inner_r = 40`, `outer_r = 80`) leaves the center `(cx, cy)` equal to background while coloring the midpoint at radius `60`.

### Example 3 — Linear Gradient Rect & Deterministic Vector SVG 1.1 Parity

1. Render a `200 x 80` `LinearGradientRect` from pure Red `(255, 0, 0)` to pure Blue `(0, 0, 255)` at `angle_deg = 0.0` with `corner_radius = 12.0`:
   - Left interior sample has `R > 220, B < 35`; center sample has `R ~ 128, B ~ 128`; right interior sample has `R < 35, B > 220`.
2. Export a composite scene containing `ImageRect`, `LinearGradientRect`, concave `VectorPath` polygon, dashed polyline, and ring sector via `export_scene_svg`:
   - Confirm well-formed XML containing `<linearGradient`, `<polygon`, `<polyline`, `stroke-dasharray=`, and `data-gesso-image-id=`, with identical bytes on repeated calls and frustum culling of off-screen paths.

### Example 4 — Rust/Python C ABI Parity & Headless Visual Showcase

1. In `crates/gesso-ffi`, verify `gesso_renderer_register_image`, `gesso_renderer_update_image`, `gesso_scene_push_image_rect`, `gesso_scene_push_linear_gradient_rect`, `gesso_scene_push_vector_path`, `gesso_scene_push_arc`, and `gesso_scene_push_ring_sector` match direct `gesso_core` output byte-for-byte across all RGBA pixels and catch invalid/null pointers cleanly.
2. Execute `python/examples/heatmap_and_vector_showcase.py` headlessly in `python/tests/test_examples.py` (producing both PNG and valid SVG) and visually inspect the rendered golden PNG across both `AdapterPreference::Auto` (Intel Arc Vulkan) and `AdapterPreference::SoftwareFallback` (Mesa `llvmpipe`).

## Blind Spots

- **Simple polygons only (no holes / self-intersections)**: The zero-dep ear-clipping triangulator handles arbitrary simple convex and concave polygons (including ring sectors, stars, L-shapes, and chart ribbons), but self-intersecting polygons or multi-ring polygons with interior holes are not decomposed with bridge edges yet.
- **No GPU mipmap chain for extreme image minification**: `ImageFilter::Linear` uses bilinear filtering on mip level 0; shrinking a high-frequency image below `0.25x` screen scale may alias slightly until optional mipmap generation is added.
- **SVG image export emits a labeled placeholder frame**: `export_scene_svg(&Scene, ...)` operates purely on CPU `Scene` commands without access to GPU texture pixels, so `ImageRect` exports as a rounded frame with `data-gesso-image-id` while the companion PNG carries exact GPU pixels.
