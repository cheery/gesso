# SPEC-019 — Standalone Readiness, Bold/Unicode Typography & Interactive Port-to-Port Wire Authoring

- **Work item:** `WRK-021`
- **Status:** verified
- **Depends on:** `specs/002-unified-render-pipeline.md`, `specs/016-bidirectional-python-spatial-notebooks.md`, `specs/017-canvas-spatial-editing-and-code-selection-undo.md`, `specs/018-scale-instancing-packaging-and-readme.md`

## Problem & Scope

Prepare Gesso `v0.2.0` for real-world dogfooding and standalone installation by closing three ergonomic polish gaps already identified in `docs/charter.md`:

1. **Bold Typography & Automatic Unicode Symbol Fallback (`crates/gesso-core/`, `crates/gesso-ffi/`, `python/gesso/`)**:
   - Bundle `assets/fonts/LiberationSans-Bold.ttf`, `assets/fonts/LiberationMono-Bold.ttf`, and `assets/fonts/DejaVuSans.ttf` (Unicode/math/arrow/box-drawing/checkmark symbol fallback).
   - Add `FontFamily::SansBold` and `FontFamily::MonoBold` (matching C ABI `FONT_SANS_BOLD = 2`, `FONT_MONO_BOLD = 3`, Python `bold: bool = False`, and SVG `font-weight="bold"`).
   - In `TextEngine::measure_text` and `TextEngine::layout_text`, whenever a character is missing from the primary Liberation font (`lookup_glyph_index(ch) == 0`) and present in `DejaVuSans`, automatically fall back to `DejaVuSans`—eliminating `.notdef` tofu boxes for `→`, `←`, `✓`, `⚠`, `∑`, `≈`, `≤`, `≥`, `×`, Greek letters, and box-drawing glyphs across cards, HUD, Taut logs, and Python notebooks.
   - Use `SansBold` for card titles and `MonoBold` for prominent KPI metric values inside `CanvasCard`.
2. **Interactive Port-to-Port Bezier Wire Authoring (`crates/gesso-layout/`, `crates/gesso-window/`, `python/gesso/`)**:
   - Expose left-center `CardHitZone::InputPort` and right-center `CardHitZone::OutputPort` hit zones on `Meso`/`Micro` cards, drawing crisp interactive port sockets on cards.
   - Dragging from a card's `OutputPort` renders a live glowing cyan Bezier preview wire (`SpatialWorkspace::active_wire_preview`) that snaps to hovered target `InputPort`s; releasing on another card creates a directed `CanvasEdge` (or toggles/removes an identical existing `(from, to)` edge cleanly via `SpatialWorkspace::connect_or_toggle_edge`).
   - Notify `CanvasHook::on_edge_changed(from_id, to_id, added)` so bidirectional Python notebooks receive structured `edge_add` / `edge_remove` NDJSON events.
   - Optionally persist authored edges by stable card ID in `WorkspaceLayoutSnapshot` (100% backwards-compatible with v1 JSON files without `"edges"`).
3. **Standalone Polish & Packaging Readiness**:
   - Align workspace crate version in root `Cargo.toml` to `0.2.0` (matching `python/pyproject.toml`).
   - Enhance `python/gesso/native.py::find_library_path` and `python/gesso/live.py::find_watch_binary` to check package-local `_lib` and `_bin` directories and `PATH` (`shutil.which("gesso_watch")`) in addition to repo `target/{release,debug}`, enabling clean standalone installed wheel usage.
   - Ensure `cargo doc --workspace --no-deps --offline` builds with zero warnings and `README.md` documents standalone `drape` setup and `pip install -e ./python`.

Zero new external Rust or Python dependencies are added (`--offline` build preserved); `crates/gesso-core` remains 100% display-free.

## Invariants & Worked Examples

### Invariants

1. **Zero tofu for Unicode symbols**: `TextEngine` resolves `→`, `✓`, `⚠`, `∑`, `≈`, `≤`, `≥`, `αβγ` via `DejaVuSans` fallback with non-zero rasterized glyph coverage (`metrics.width > 0 && metrics.height > 0`), while ASCII glyphs keep exact Liberation metrics.
2. **Bold & regular SVG/GPU parity**: `FontFamily::SansBold` and `FontFamily::MonoBold` render distinct bolder strokes on GPU and emit `font-weight="bold"` in deterministic SVG 1.1 export.
3. **Wire authoring safety**: `connect_or_toggle_edge(from, to)` rejects self-loops (`from == to`) and out-of-bounds indices, adds a new directed edge when absent, removes it when already present (exact toggle semantics), and emits crisp live Bezier previews in the single `wgpu::RenderPass`.
4. **Standalone binary/library resolution**: `find_library_path()` and `find_watch_binary()` honor env overrides first, then package-local bundled artifacts, then repo `target/`, then system `PATH`.

### Worked Examples (Mandatory Automated Verification)

#### Example 1 — Bold Fonts, Automatic Unicode Symbol Fallback & SVG Bold Export (`crates/gesso-core/`)
- Rasterize `"→ ✓ ⚠ ∑ ≈ ≤ ≥"` in `FontFamily::Sans` and `FontFamily::Mono`: verify every symbol produces non-empty rasterized glyph coverage (via `DejaVuSans` fallback) and distinct non-background pixels on both `Auto` and `SoftwareFallback`.
- Render `"Gesso"` in `FontFamily::Sans` vs `FontFamily::SansBold` and verify `SansBold` covers strictly more foreground ink pixels than `Sans`, and `export_scene_svg` emits `font-weight="bold"`.

#### Example 2 — Interactive Port Hit-Testing, Wire Toggle & Edge Persistence (`crates/gesso-layout/`)
- Place 2 `Meso` cards (`src`, `dst`), solve with `drape-core`, verify `hit_test` returns `CardHitZone::OutputPort` at right-center of `src` and `CardHitZone::InputPort` at left-center of `dst`.
- Call `connect_or_toggle_edge(0, 0)` -> returns `None` (self-loop rejected).
- Call `connect_or_toggle_edge(0, 1)` -> returns `Some(true)` (`edges.len() == 1`); call again -> returns `Some(false)` (`edges.len() == 0`).
- Re-add edge `(0, 1)` and verify `export_layout_json` -> `import_layout_json` round-trips edges cleanly while legacy v1 JSON without `"edges"` stays compatible.

#### Example 3 — Headless Golden Render of Bold Cards, Unicode Symbols & Live Wire Preview (`crates/gesso-layout/`)
- Render a 2-card workspace displaying bold headers/KPI values, Unicode arrow/checkmark/warning glyphs (`ingest → transform ✓ ⚠`), visible input/output port sockets, and an active glowing cyan wire preview (`active_wire_preview`) on both Intel Arc Vulkan (`Auto`) and Mesa `llvmpipe` (`SoftwareFallback`), verifying non-trivial preview wire pixels and visually inspecting the PNG.

#### Example 4 — Python Bold Text API, NDJSON `edge_add`/`edge_remove` Events & Standalone Lookup (`python/tests/`)
- Render bold Sans/Mono + Unicode symbols via Python `Scene.text(..., bold=True)` and verify `font-weight="bold"` in `export_svg` and non-empty PNG pixels.
- Verify `Notebook.handle_event({"type": "edge_add", ...})` and `edge_remove` dispatch cleanly to `@app.on_event("edge_add")` handlers.

## Blind Spots

- Bundled font coverage (`Liberation` + `DejaVuSans`) covers Latin, Greek, Cyrillic, math operators, arrows, checkmarks, and box drawing, but does not include CJK or color emoji glyphs (out of scope for compact binary size).
- Physical mouse port-grab ergonomics on Wayland require live testing during Henri's dogfooding pass.
