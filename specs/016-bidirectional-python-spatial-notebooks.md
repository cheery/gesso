# SPEC-016 — Bidirectional Interactive Python Spatial Notebooks (`gesso.show` v2)

- **Work item:** `WRK-018`
- **Status:** verified
- **Depends on:** `specs/013-python-live-reload-runner-and-svg-export.md`, `specs/015-image-textures-and-rich-vector-primitives.md`

## Problem & Scope

Upgrade Gesso's Python runner from one-way file-save reload (`gesso_watch` v1) to a full bidirectional interactive spatial notebook runtime (`gesso.show` v2):

1. **Structured NDJSON (JSON-Lines) bidirectional protocol (`protocol: 2`)** over stdio/pipes between `gesso_watch` and a persistent Python worker (either spawned by `gesso_watch --worker <script.py>` or driven directly by a live Python process via `gesso.show(notebook)` spawning `gesso_watch --stdio`).
2. **Interactive SDF canvas widget dock** rendered inside `GessoPipeline`'s single `wgpu::RenderPass` (HiDPI-scaled via `ui_scale`, single source of truth layout + hit-testing, zero overlap with HUD/minimap):
   - `Slider` (click-to-jump and smooth pointer-drag scrubbing with step quantization + live numeric readout)
   - `Toggle` (rounded pill switch)
   - `Button` (hover-highlighted accent action button)
   - `TextInput` (click-to-focus routed via `CanvasHook::wants_text_input` / `on_text_input`, live editing, `Enter` submit, `Esc` blur)
   - `Label` (readout metric / status text)
3. **Live scene, image, shader, and camera updates without restarting the window**:
   - `scene_update`: updates Drape cards, edges, extra rich vector/image/gradient/sparkline/shader commands, widgets, background, title, and optional camera while preserving manually dragged/resized card geometry by default.
   - `update_image`: pure-Rust RFC 4648 base64 RGBA upload/in-place texture update (`Nearest` / `Linear`) onto the live `GessoPipeline`.
   - `update_shader`: live WGSL compile/hot-swap onto the live `GessoPipeline`, emitting `shader_error` back to Python while keeping the last-known-good shader rendered if validation fails.
   - `set_camera`, `toast`, `error`, `close`.
4. **Structured canvas interaction events streamed back to Python**:
   - `ready`, `widget_event`, `card_select`, `card_move`, `card_resize`, `code_edit`, `canvas_click`, `key`, `shader_error`, `close`.
5. **Bounded coalescing inbound queue**:
   - A dedicated reader thread decodes NDJSON lines into a bounded `VecDeque` (`DEFAULT_INBOUND_CAPACITY = 128`). If Python pushes `scene_update` frames faster than the renderer drains them, the oldest stale `scene_update` is dropped/coalesced while resource updates (`update_image` / `update_shader`) and `close` are preserved, preventing memory growth or Wayland UI stalls.
6. **Zero new Rust or Python dependencies**: pure stdlib Rust (`std::io`, `std::thread`, `std::sync`) and pure stdlib Python `3.14` (`json`, `base64`, `subprocess`, `threading`).
7. **Full backwards compatibility**: one-way `def build():` scripts continue working identically in `gesso_watch <script.py>` and `gesso.show(...)`.

## 2. Protocol Specification (NDJSON, `protocol: 2`)

Every message is a single UTF-8 JSON object terminated by `\n` (no embedded unescaped newlines).

### 2.1 Python -> Gesso (`InboundMsg`)

- `scene_update`:
  ```json
  {
    "type": "scene_update",
    "seq": 1,
    "preserve_geometry": true,
    "doc": {
      "version": 2,
      "title": "Wave Lab",
      "background": "#0B1020",
      "camera": { "cx": 0.0, "cy": 0.0, "zoom": 0.85 },
      "cards": [ ... ],
      "edges": [ ... ],
      "commands": [ ... ],
      "widgets": [ ... ]
    }
  }
  ```
  `commands` supports all unified primitives: `rounded_rect`, `drop_shadow`, `bezier`, `text`, `linear_gradient_rect`, `vector_path` (polygon/polyline + `dash`), `arc`, `ring_sector`, `sparkline_chart`, `image_rect` (`image_id` referencing a registered key), `shader_rect` (`shader_id` referencing a registered key), `push_clip`, and `pop_clip`.
- `update_image`:
  ```json
  {
    "type": "update_image",
    "key": 1,
    "width": 32,
    "height": 32,
    "filter": "nearest",
    "rgba_b64": "..."
  }
  ```
- `update_shader`:
  ```json
  {
    "type": "update_shader",
    "key": 1,
    "wgsl": "fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> { return vec4<f32>(uv.x, uv.y, 0.5, 1.0); }"
  }
  ```
- `set_camera`: `{"type": "set_camera", "cx": 0.0, "cy": 0.0, "zoom": 1.0, "animate": true}`
- `toast`: `{"type": "toast", "message": "Step 42"}`
- `error`: `{"type": "error", "message": "ValueError: ..."}` (shows crimson inline error banner while preserving last-known-good canvas; empty/null clears it)
- `close`: `{"type": "close"}`

### 2.2 Gesso -> Python (`CanvasEvent`)

- `ready`: `{"type": "ready", "protocol": 2, "viewport": [1280, 720]}`
- `widget_event`:
  - Slider: `{"type": "widget_event", "id": "freq", "kind": "slider", "value": 3.5}`
  - Toggle: `{"type": "widget_event", "id": "animate", "kind": "toggle", "value": false}`
  - Button: `{"type": "widget_event", "id": "reset", "kind": "button", "value": true}`
  - TextInput: `{"type": "widget_event", "id": "note", "kind": "text_input", "value": "hi", "submitted": true}`
- `card_select`: `{"type": "card_select", "card_id": "wave"}` (or `null`)
- `card_move`: `{"type": "card_move", "card_id": "wave", "x": 10.0, "y": 20.0, "w": 360.0, "h": 280.0}`
- `card_resize`: `{"type": "card_resize", "card_id": "wave", "x": 10.0, "y": 20.0, "w": 420.0, "h": 340.0}`
- `code_edit`: `{"type": "code_edit", "card_id": "shader", "code": "..."}`
- `canvas_click`: `{"type": "canvas_click", "world": [12.5, -8.0], "screen": [640.0, 360.0], "card_id": null}`
- `key`: `{"type": "key", "key": "n"}`
- `shader_error`: `{"type": "shader_error", "key": 1, "error": "WGSL line ..."}`
- `close`: `{"type": "close"}`

## Invariants & Worked Examples

### Widget Layout & Interaction Invariants

1. **Single source of truth**: `compute_widget_panel_layout(widgets, viewport, ui_scale)` computes the outer panel rect and per-widget interactive rects (slider track, toggle pill, button box, text input box) in physical screen pixels, shared identically by `emit_widget_panel` and `NotebookHook` hit-testing.
2. **Non-overlap**: The Controls dock anchors at top-left strictly below `hud_bar_screen_rect(viewport, ui_scale)`. `NotebookHook::minimap_placement` reserves left-side clearance (or returns `None` on narrow HiDPI viewports) so the widget panel, top HUD bar, and bottom-right minimap never overlap across `ui_scale in [1.0, 1.5, 2.0, 2.5]`.
3. **Slider quantization**: For a pointer `x` on track `[tx, tx + tw]`, normalized `t = clamp((x - tx) / tw, 0.0, 1.0)`, raw `v = min + t * (max - min)`. If `step > 0.0`, `v = clamp(min + round((v - min) / step) * step, min, max)`.
4. **Live GPU resource remapping**: Python-assigned integer keys (`key: u32`) in `update_image` / `update_shader` are mapped inside `NotebookHook` to real `GessoPipeline` `ImageId` / `ShaderId` handles during `CanvasHook::on_gpu_sync`, keeping `Scene` pure CPU data.

## 4. Python API (`python/gesso/notebook.py` & `gesso.show` v2)

```python
app = gesso.Notebook(title="Interactive Wave Lab", camera=gesso.Camera((0.0, 0.0), 0.82))
app.slider("freq", "Frequency", 0.5, 8.0, value=2.5, step=0.25)
app.toggle("grid", "Show Grid", value=True)
app.text_input("label", "Title", value="Harmonic Field")
app.button("reset", "Reset")
app.label("peak", "Peak", "1.00")

@app.on_click("reset")
def _reset(ctx: gesso.NotebookContext) -> None:
    ctx.set_value("freq", 2.5)
    ctx.toast("Reset to defaults")

@app.render
def _draw(ctx: gesso.NotebookContext):
    img = ctx.set_image("field", 32, 32, rgba_bytes, filter_mode=gesso.IMAGE_FILTER_LINEAR)
    scene = gesso.Scene()
    scene.image_rect(-200, -140, 280, 280, img, corner_radius=12)
    return workspace, scene

gesso.show(app)
```

- `gesso.show(app)` launches `gesso_watch --stdio` and drives the NDJSON event loop directly in the caller's Python process.
- `gesso_watch --worker <script.py>` (or `gesso_watch <script.py>` when the script exports `APP` / `NOTEBOOK` / `create_app()`) spawns `python3 -m gesso._worker <script.py>` as a persistent worker process over stdio pipes.
- `app.serve_stdio(in_stream, out_stream)` allows 100% deterministic in-process and real-subprocess headless loopback testing without a display server.

### Worked Examples (Mandatory Automated Verification)

### Example 1 — Pure-Rust Base64, NDJSON Parsing & Bounded Coalescing Queue (`gesso-window`)
- Decode RFC 4648 base64 payloads (`""`, `"Zg=="`, `"Zm8="`, `"Zm9v"`, plus 4x4 RGBA = 64 bytes) byte-for-byte; reject malformed length/characters cleanly.
- Push 300 `scene_update` messages + 1 `update_image` into `InboundQueue` (capacity `128`): verify queue length never exceeds `128`, `dropped_updates >= 172`, newest `seq == 300` is delivered, and `update_image` is never dropped.

### Example 2 — Widget Panel Layout, Slider Quantization, Hit-Testing & Non-Overlap (`gesso-window`)
- Compute widget layout for 5 widgets (`Slider`, `Toggle`, `Button`, `TextInput`, `Label`) across `ui_scale in [1.0, 1.5, 2.0, 2.5]` at `1280x720`: verify zero overlap with HUD bar and minimap, zero overlap between sibling widget rows.
- Click slider midpoint -> exact quantized value emitted in `widget_event`; drag slider to right edge -> clamped `max` emitted; release stops drag.
- Click toggle -> flipped bool emitted; click button -> button event emitted; click text input -> `wants_text_input() == true`, type `"ok"` + `Enter` -> `widget_event` with `submitted: true`.

### Example 3 — Real Bidirectional Rust <-> Python Persistent Worker Loopback (`gesso-window` + `python/tests/`)
- Spawn real `python3 -m gesso._worker python/examples/interactive_wave_notebook.py` connected via OS pipes (`stdin`/`stdout`) to `NotebookHook` (no display server).
- Verify initial `scene_update` + `update_image` + `update_shader` arrive and upload cleanly onto a headless `HeadlessRenderer` (`Intel Arc` + `llvmpipe`).
- Simulate user interactions through `NotebookHook` (slider drag on `"freq"`, toggle click on `"animate"`, text input edit on `"tag"`, button click on `"reset"`, card move, live WGSL `code_edit`), verify the persistent Python worker processes every event in-memory without restarting, updates metrics/heatmap RGBA bytes/shader, and shuts down cleanly on `close`.
- Also verify invalid WGSL `update_shader` emits `shader_error` back to Python while keeping the previous valid shader rendered.

### Example 4 — Headless Golden Visual Render of Interactive Notebook (`gesso-window` + `python/tests/`)
- Render the live Python-driven `python/examples/interactive_wave_notebook.py` scene (Drape cards + live GPU heatmap `ImageRect` + live WGSL shader + vector waveform + Controls widget dock with Slider/Toggle/TextInput/Button/Label + HUD + Minimap) to PNG via `HeadlessRenderer` (`Auto` and `SoftwareFallback`), assert non-trivial pixel variance across heatmap, shader, card, and widget dock regions, and visually inspect the rendered PNG.

## Blind Spots

- Real Wayland keyboard focus, IME composition, and high-frequency pointer-drag feel on physical laptop hardware cannot be exercised by headless pipe loopback tests; manual run of `gesso_watch --worker python/examples/interactive_wave_notebook.py` or `python3 python/examples/interactive_wave_notebook.py` remains the final ergonomic check.
- Large raw RGBA textures (e.g., 4K frames at 60 FPS) over base64 NDJSON pipes will incur CPU base64 + JSON framing overhead compared to shared memory (`memfd`); this milestone targets interactive scientific plots, heatmaps, and live notebook frames (`<= 512x512` at interactive rates).
