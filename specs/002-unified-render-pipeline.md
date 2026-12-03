# SPEC-002: Unified Single-Pass 2D Vector, Bezier, Text & Custom WGSL Shader Pipeline

- **Status:** verified

## Problem & Scope

Gesso's core thesis (`docs/charter.md`) is that **vector UI shapes, graph edges/diagrams, crisp zoomable typography, clipped code/log views, and live custom WGSL shaders** execute inside **one unified scene representation and one GPU render pass** — identically for headless offscreen verification and interactive window surfaces.

Phase 1 (`WRK-003`) upgrades `gesso-core` from Phase 0's solid-rectangle spike into a reusable `GessoPipeline` (targeting any `wgpu::TextureView`, wrapped by `HeadlessRenderer` for RGBA/PNG readback) supporting five unified primitives in strict painter's order:

1. **Analytic SDF Rounded Rectangles & Borders** (`DrawCmd::RoundedRect`): camera-relative `f64 -> f32` screen quads evaluated with Inigo Quilez's rounded-box SDF (`1.0 px` analytic anti-aliasing on both outer silhouette and inner border).
2. **Anti-Aliased Cubic Bezier Curves** (`DrawCmd::CubicBezier`): screen-space `f64` de Casteljau adaptive flattening (`<= 0.25 px` flatness tolerance) into capsule segments shaded via exact segment SDF (`sd_segment(p, a, b) - half_width`), giving smooth round joins and scale-invariant crispness from `0.25x` to `4.0x+` zoom.
3. **Zoom-Aware Glyph Atlas Text** (`DrawCmd::Text`): pure-Rust `fontdue` rasterization backed by bundled deterministic fonts (`assets/fonts/LiberationSans-Regular.ttf` and `assets/fonts/LiberationMono-Regular.ttf`) into a shelf-packed `R8Unorm` GPU atlas keyed by `(FontFamily, glyph_index, quantized_screen_px)` so text is rasterized at native screen resolution across zoom levels, with `\n` and optional `max_width` wrapping plus a `measure_text()` helper.
4. **Nested Scissor Clipping** (`DrawCmd::PushClip` / `DrawCmd::PopClip`): world-space clip rectangles projected through `Camera2D`, intersected with parent clips and viewport bounds; empty intersections suppress draws cleanly without submitting invalid `wgpu` scissor rects.
5. **First-Class Custom WGSL Shader Cards** (`DrawCmd::ShaderRect` + `ShaderRegistry`): user-supplied WGSL fragment functions implementing `fn gesso_fragment(uv: vec2<f32>, local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32>` compile into `wgpu::RenderPipeline`s with shared uniforms (`viewport`, `time`, `zoom`, `rect_px`, `corner_radius_px`, `params`) and automatic SDF rounded-rect masking, executing inline inside the same `wgpu::RenderPass` and respecting clip stacks.

### Single Render Pass Execution Contract

Before calling `encoder.begin_render_pass(...)`:
1. Walk `Scene::commands` in order, maintaining a scissor clip stack.
2. Emit geometry into per-pipeline staging vertex buffers (`sdf_verts`, `bezier_verts`, `glyph_verts`, `shader_draws`) while coalescing consecutive commands that share `(scissor, pipeline_kind)` into `DrawBatch` runs.
3. Upload dirty glyph atlas pixels (if any) and upload vertex/uniform buffers once.
4. Open **one** `wgpu::RenderPass`, iterating `DrawBatch` runs in exact painter's order (`set_scissor_rect`, `set_pipeline`, `set_bind_group`, `draw`).

## Invariants & Worked Examples

All worked examples below become automated headless tests in `gesso-core`.

### Example 1 — Analytic SDF Rounded Rectangle & Border

Render a `100 x 60` `RoundedRect` at screen `(20, 20)` with `corner_radius = 12.0`, `border_width = 4.0`, fill `#223042`, border `#38BDF8`, over background `#12161E`:

- Top-left bounding-box corner `(20, 20)` has signed distance `d = 12 * (sqrt(2) - 1) ≈ +4.97 px > 0.5 px` -> background `#12161E`.
- Top border midpoint `(70, 22)` has `d = -2.0 px` and `inner_d = d + 4.0 = +2.0 px` -> border `#38BDF8`.
- Interior center `(70, 50)` has `d = -30.0 px` and `inner_d = -26.0 px` -> fill `#223042`.

### Example 2 — Adaptive Screen-Space Cubic Bezier Curve

Render a horizontal cubic Bezier with `P0 = (20, 64)`, `P1 = (70, 14)`, `P2 = (130, 114)`, `P3 = (180, 64)`, `thickness = 6.0`, color `#F59E0B` on a `200 x 128` canvas:

- Analytical midpoint `B(0.5) = 0.125*P0 + 0.375*P1 + 0.375*P2 + 0.125*P3 = (100, 64)` -> pixel `(100, 64)` equals `#F59E0B`.
- Far point `(100, 10)` remains background `#12161E`.
- Flattening invariant: segment count at `zoom = 4.0` is strictly greater than at `zoom = 0.25`, while every chord midpoint deviates `<= 0.25 px` from the exact cubic curve.

### Example 3 — Zoom-Aware Glyph Atlas Text (`0.25x`, `1.0x`, `4.0x`)

Render `"GESSO"` (`FontFamily::Mono`, `world_font_size = 24.0`, color `#E2E8F0`) at `0.25x` (`6 px`), `1.0x` (`24 px`), and `4.0x` (`96 px`):

- `measure_text("GESSO", FontFamily::Mono, 24.0)` returns positive width and height (`w > 40.0`, `h >= 20.0`).
- Rendered foreground ink pixel count grows strictly across `0.25x < 1.0x < 4.0x`, and atlas caches distinct native-resolution entries (`px_key` `6`, `24`, `96`) without upscaling blur.

### Example 4 — Nested Scissor Clipping

Draw a `#EF4444` bar spanning `x = [10, 190], y = [40, 80]` inside `PushClip(WorldRect(50, 30, 60, 60))` (`x in [50, 110]`):

- Inside clip `(80, 60)` equals `#EF4444`.
- Left of clip `(25, 60)` and right of clip `(150, 60)` equal background `#12161E`.
- Nested empty clip (`PushClip` outside parent clip) produces zero draws and zero `wgpu` validation errors.

### Example 5 — Inline Custom WGSL Shader Card + Composite Multi-Zoom Showcase

Register a custom WGSL shader:
```wgsl
fn gesso_fragment(uv: vec2<f32>, _local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(uv.x, uv.y, u.params.x, 1.0);
}
```
Render it inside a `120 x 120` rounded card (`corner_radius = 16.0`, `params = [0.5, 0.0, 0.0, 0.0]`) alongside SDF cards, a Bezier graph edge, clipped monospace text, and overlay labels in **one render pass**:

- Top-left card corner outside radius remains background (SDF rounded-rect mask active).
- Sample `(uv = 0.25, 0.25)` matches `(64, 64, 128, 255)` within `<= 4` channel units; sample `(uv = 0.75, 0.75)` matches `(191, 191, 128, 255)` within `<= 4` channel units.
- Rendering the full composite showcase at `0.25x`, `1.0x`, and `4.0x` succeeds cleanly with valid PNG output on both Intel Arc Vulkan (`Auto`) and Mesa Lavapipe (`SoftwareFallback`), AND registering invalid WGSL returns `Err(...)` cleanly via a `wgpu` validation error scope without panicking.

## Blind Spots

- **Linear vs. sRGB alpha blending**: Phase 1 renders directly into `Rgba8Unorm` for exact hex-color byte determinism; thin anti-aliased strokes and glyph fringes blend in sRGB-encoded space rather than gamma-correct linear space, which can make very small light-on-dark text look slightly thinner than sRGB-linear blending.
- **Basic Latin / left-to-right text shaping**: `fontdue` handles per-glyph rasterization and simple kerning/wrapping, but does not perform full HarfBuzz/BiDi/complex-script shaping or ligatures; sufficient for UI labels, metrics, and code/logs, not complex multilingual typography.
- **Fixed atlas capacity (1024x1024)**: A single `1024 x 1024` `R8Unorm` shelf atlas holds thousands of UI glyphs, but extreme continuous zoom sweeps across many large font sizes could fill the atlas and trigger a full atlas reset/re-rasterize frame (acceptable in Phase 1; LRU eviction can follow if needed).
- **Single-pass shader limitations**: Inline `ShaderRect` custom shaders run in the main pass with access to uniforms and `uv`, not framebuffer feedback from pixels rendered underneath (blur/glass effects would require multi-pass render targets in a future phase).
- **Translucent Bezier segment overlap**: Adaptive capsule segments blend seamlessly for opaque curves (`alpha = 1.0`), but semi-transparent curves (`alpha < 1.0`) slightly double-blend at shared round cap joints between adjacent segments.
