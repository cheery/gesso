# SPEC-013: Live-Reloading Interactive Python Canvas Runner & Vector SVG / PNG Snapshot Export

- **Status:** verified

## Problem & Scope

Until now, Python users (`python/gesso/`, `python/examples/`) could only render offline PNGs via `HeadlessRenderer`, and interactive `gesso-window` sessions had no built-in way to export deterministic snapshots (PNG or scalable vector SVG). Turning Gesso into a live spatial notebook and diagram tool requires three clean capabilities built with zero new external dependencies:

1. **Deterministic Vector SVG Export & Offscreen GPU Snapshot Helper (`crates/gesso-core/src/svg.rs`, `crates/gesso-core/src/pipeline.rs`)**:
   - `export_scene_svg(scene, camera, viewport) -> String` converts any `Scene` into valid, standalone, XML-escaped SVG 1.1 (`<svg xmlns="http://www.w3.org/2000/svg" width="..." height="..." viewBox="0 0 W H">`), faithfully emitting `RoundedRect`, `DropShadow` (`<feGaussianBlur>`), `CubicBezier` + directed arrowheads (`<path>` + `<polygon>`), `Text` (`<text>`/`<tspan>` with XML escaping), `SparklineChart` (`<linearGradient>` area fills, `<polyline>`, terminal `<circle>`), `ShaderRect` (rounded gradient fill), and nested `PushClip`/`PopClip` (`<clipPath>`), using the exact same `f64` world-to-screen projection and frustum culling as `GessoPipeline`.
   - `GessoPipeline::render_offscreen_rgba(device, queue, scene, camera, viewport, time_secs)` renders any `Scene` offscreen using an existing live GPU device (reusing all registered custom WGSL shaders) so interactive windows export crisp PNGs without initializing a second adapter.
2. **Interactive `Ctrl+S` PNG + SVG Export & `gesso_watch` Live-Reload Python Runner (`crates/gesso-window/src/watch.rs`, `crates/gesso-window/src/bin/gesso_watch.rs`, `crates/gesso-window/src/lib.rs`)**:
   - Pressing `Ctrl+S` in any `gesso-window` app (`gesso_demo`, `gesso_taut`, `gesso_watch`) exports a deterministic PNG and matching vector SVG snapshot (`gesso-snapshot-<ts>` PNG + SVG) and shows a brief HUD confirmation toast.
   - `PythonWatchHook` polls file metadata (`mtime` + size) on a target Python script, executes `python3 -m gesso._eval_script <script.py>` on launch and on every file save, updates `SpatialWorkspace` + extra `Scene` overlay commands + custom WGSL shaders live while preserving dragged/resized card geometry, and on any Python syntax/runtime failure retains the last-known-good canvas while showing a crisp crimson inline error overlay banner with the traceback.
3. **C ABI & Zero-Dep Python API (`crates/gesso-ffi/`, `python/gesso/`)**:
   - Expose `gesso_scene_export_svg`, `gesso_scene_push_drop_shadow`, and `gesso_scene_push_directed_cubic_bezier` over the panic-safe C ABI (`crates/gesso-ffi/include/gesso.h`).
   - Add `Scene.export_svg` / `Scene.save_svg`, `Workspace.export_svg` / `Workspace.save_svg`, `Scene.drop_shadow`, `Scene.directed_cubic_bezier`, `gesso.show(...)`, and a curated live-reloadable example `python/examples/live_spatial_notebook.py` (all stdlib-only, zero third-party Python dependencies).

## Invariants & Worked Examples

All worked examples below become automated headless tests across `crates/gesso-core`, `crates/gesso-window`, `crates/gesso-ffi`, and `python/tests/`.

### Example 1 — Deterministic Vector SVG Export & XML Validity (`gesso-core`)

Given a composite `Scene` containing a `DropShadow`, `RoundedRect`, directed `CubicBezier` (`arrow_end = 14.0`), `Text` with XML special chars (`"A < B & \"C\" > 'D'"`), `SparklineChart`, `ShaderRect`, nested `PushClip`/`PopClip`, and an off-screen card at `x = 9000.0`:
- `export_scene_svg(&scene, &cam, Viewport::new(800, 480))`:
  - Starts with `<svg xmlns="http://www.w3.org/2000/svg" width="800" height="480" viewBox="0 0 800 480">` and ends with `</svg>`.
  - Contains `<filter`, `<clipPath`, `<path d="M `, `<polygon points="`, `<polyline points="`, `<linearGradient`, and XML-escaped `A &lt; B &amp; &quot;C&quot; &gt; &apos;D&apos;`.
  - Frustum-culls the off-screen card at `x = 9000.0` (its title `"OFFSCREEN_MARKER"` does NOT appear in the SVG output).
  - Running `export_scene_svg` twice produces byte-for-byte identical output.

### Example 2 — Live-Reload Python Runner Lifecycle: Load, Hot-Reload, Error Overlay & Recovery (`gesso-window`)

Using `PythonWatchHook` headlessly against a temporary Python script exporting `build()`:
1. Initial load creates 2 cards (`"api"`, `"db"`) and 1 directed edge; `last_error()` is `None`.
2. User drags `"api"` to `(123.0, -45.0)`.
3. Script is edited on disk to add a 3rd card `"cache"` and update `"api"`'s subtitle -> `reload_now()` updates `"api"`'s subtitle, adds `"cache"`, and **preserves** `"api"`'s dragged coordinates `(123.0, -45.0)`.
4. Script is edited on disk with a Python `SyntaxError` -> `reload_now()` records a non-empty error diagnostic (`last_error().is_some()`), emits a visible crimson error overlay banner in `emit_overlay`, and **retains** all 3 last-known-good cards without crashing.
5. Script is fixed on disk -> `reload_now()` clears `last_error()` cleanly.

### Example 3 — Interactive Snapshot Export (`PNG` + `SVG`) Parity (`gesso-core` + `gesso-window`)

Given a multi-card `SpatialWorkspace`, `export_workspace_snapshot(dir, stem, ...)` writes both `<stem>.png` (valid PNG signature, non-empty pixels matching `HeadlessRenderer`) and `<stem>.svg` (well-formed XML parseable by Python `xml.etree.ElementTree.fromstring`) deterministically without any display connection.

### Example 4 — Python C ABI SVG Export, `python/examples/live_spatial_notebook.py` & Zero-Dep Invariant (`python/tests/`)

From Python `3.14.4` (zero third-party imports):
- `Scene.export_svg` and `Workspace.export_svg` return valid SVG XML verified with stdlib `xml.etree.ElementTree.fromstring`, containing expected card titles, `<path>`, `<polyline>`, and `<polygon>` elements.
- `python3 -m gesso._eval_script python/examples/live_spatial_notebook.py` emits valid JSON parsed by `json.loads` with cards, metrics, sparklines, and edges.
- All files in `python/gesso/` and `python/examples/` still pass the AST zero-third-party-import gate.

## Blind Spots

- **Custom WGSL fragment shaders in vector SVG export**: Arbitrary GPU fragment shaders (`DrawCmd::ShaderRect`) cannot be represented as exact SVG vector equations, so `export_scene_svg` renders them as clean rounded vector gradients tinted by `params` (while the companion PNG snapshot captures exact GPU-executed WGSL shader pixels).
- **Polling-based file watch (`250 ms` mtime + size check)**: `PythonWatchHook` polls file metadata on `on_tick` rather than linking `inotify` crates, which keeps `--offline` builds dependency-free and CPU negligible (`< 0.05%`), with a maximum reload latency of `~250 ms` on file save.
- **Unrestricted local Python execution**: Running `gesso_watch <script.py>` executes `<script.py>` with the user's local `python3` interpreter (same trust boundary as running `python3 <script.py>` directly).
