# Engineering Journal & Decision Log

> Rules enforced by `tools/gate.py`: every session adds a `## YYYY-MM-DD — <title>` entry with unique `DEC-NNN` decisions (each carrying `- **Why:**` and `- **Rejected:**`) and non-empty 3-question Kaizen fields (`Learned:`, `Mistakes & mechanism:`, `Next:`).

## 2026-12-03 — Bootstrap Gesso Operating System & Phase 0 Formulation

### Decisions

- **DEC-001 — Flat cross-session state + code-aware architectural boundary gate**
  - **Why:** Following the lean flat-root pattern (`AGENTS.md` <= 80 lines, `WORK.md`, `FIXME.md`, `JOURNAL.md`) keeps cold-start context loading fast while extending `tools/gate.py` beyond prose hygiene with a static `headless_boundary` gate that prevents `gesso-core` from ever importing windowing crates (`winit`, etc.). Every `WORK.md` card also requires an explicit `Spec:` link, and every `DEC-NNN` records `Rejected:` alternatives so future sessions do not re-litigate settled forks.
  - **Rejected:** Heavy multi-directory ADR/issue hierarchies (high friction to read on cold start) and pure memory-based guidelines without mechanical enforcement.
- **DEC-002 — Propose a unified `wgpu` (WGSL) SDF + glyph-atlas + custom-shader pipeline over `vello` or CPU-only rendering**
  - **Why:** A focused `wgpu` pipeline runs natively on this host's Intel Arc GPU AND headlessly on Mesa Lavapipe software Vulkan (`libvulkan_lvp.so`), lets analytic SDF vectors, anti-aliased Bezier edges, zoomable text, and live user WGSL shaders coexist in a single draw stream and camera transform, and keeps compile times and dependency depth small.
  - **Rejected:** `vello` (heavy compute pipeline and harder to interleave arbitrary user fragment shaders in draw order) and HTML/DOM or pure-CPU 2D rasterizers (cannot host live GPU shaders in the same pipeline).
- **DEC-003 — Adopt the Taut Canvas Supervisor UI as Gesso's flagship demo application**
  - **Why:** Taut already exposes a clean `AF_UNIX` `SOCK_SEQPACKET` control plane (`GRAPH`, `STATUS`, `INSPECT`, `LOGS`, `WATCH`, `REVIEWS`, `ANDON`) for a live process graph. Building Taut's spatial UI exercises every Gesso requirement simultaneously: infinite zoomable graph edges, `drape-core` semantic-zoom card reflow, live log/code panes, telemetry sparklines, and status shaders, plus deterministic offline replay for headless tests.
  - **Rejected:** Synthetic toy rectangles/demos disconnected from real systems workflows.

### Kaizen

- **Learned:** Probing the host and sibling repositories (`drape` and `taut`) before writing code paid off immediately: `drape-core` is a zero-dependency Rust edition-2024 crate with trained Phase 3B weights ready to link directly; the host runs Wayland + Intel Arc Vulkan + Mesa Lavapipe for headless rendering + Python `3.14.4`; and Taut's `SOCK_SEQPACKET` card protocol maps one-to-one onto Gesso's spatial canvas primitives.
- **Mistakes & mechanism:** While drafting `docs/gates.md`, backticking planned future paths (like a not-yet-created crate directory) would immediately trigger our own `path_references` gate. Mechanism: keep uncreated paths out of prose backticks (use crate names or fenced diagrams) so `path_references` stays 100% strict with zero escape hatches.
- **Next:** Present the repository organization and `specs/001-architecture-and-headless-spike.md` open forks (graphics stack, Python binding mechanism on Python 3.14, and `drape-core` integration path) to Henri; once confirmed, pull `WRK-002` into `## Now` and execute the Phase 0 headless spike.

## 2026-12-03 — Phase 0 Headless wgpu, f64 Camera & Drape Spike Verified (WRK-002)

### Decisions

- **DEC-004 — Settle Phase 0 stack: custom `wgpu` 24 WGSL pipeline, C ABI (`cdylib`) + Python `ctypes`, and sibling `drape-core` path with bundled optional DRAP weights**
  - **Why:** Confirmed with Henri. `wgpu` 24 compiles cleanly offline after initial fetch and renders deterministically on both Intel Arc Vulkan and Mesa `llvmpipe` software Vulkan without a display (`WAYLAND_DISPLAY="" DISPLAY=""`). Sibling `path = "../drape/rust/drape-core"` in root `[workspace.dependencies]` allows frictionless co-evolution (e.g., future font-shaping callbacks) and is a 1-line flip to a pinned git rev once stable. Because sibling `drape` ignores its outputs directory in git, copying the 311 KB `assets/drape_phase3b.drap` locally while defaulting to `tuned_heuristic_params` fallback guarantees zero broken cross-repo weight paths.
  - **Rejected:** `vello` (heavy compute dependency / harder inline custom shader interleaving), `PyO3` on Python `3.14.4` (unnecessary ABI churn), and hardcoding `../drape/outputs/...` to a gitignored file.

### Phase 0 Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **5/5 tests passed, 0 warnings** (`0.18s` `gesso-core`, `0.01s` `gesso-layout`).
- Headless GPU adapters verified on exact `128x128` RGBA + PNG readback at `(1_000_000, -500_000)` world offset:
  - `Auto`: `Intel(R) Graphics (LNL)` (`Vulkan`, `IntegratedGpu`)
  - `SoftwareFallback`: `llvmpipe (LLVM 21.1.8, 256 bits)` (`Vulkan`, `Cpu`)
- `gesso-layout`: semantic zoom hysteresis verified (`160/420 px` with `16 px` half-band, zero flicker); 6-node Taut card solved with `0` hard violations in **`0.0566–0.0723 ms`** avg (`TrainedGnn` release) plus `TunedHeuristicFallback`.

### Kaizen

- **Learned:** Probing `wgpu` Vulkan-first (before GL) and avoiding eager `.or(async_call().await)` prevents unnecessary EGL initialization when Vulkan is already present; Mesa Vulkan WSI still logs two harmless `XDG_RUNTIME_DIR` lines when unset, while both Intel Arc and `llvmpipe` render cleanly without any display server.
- **Mistakes & mechanism:** Caught an eager `Option::or(fut.await)` evaluation while refining the Vulkan-to-GL fallback in `crates/gesso-core/src/headless.rs` and replaced it with a lazy `match` before closing the task; documented the `XDG_RUNTIME_DIR` headless Vulkan note in `AGENTS.md` (`## Traps`).
- **Next:** Author spec 002 (unified render pipeline) and pull `WRK-003` (Phase 1: unified single-pass SDF rounded rects/borders, anti-aliased cubic Bezier edges, glyph-atlas zoomable text, scissor clipping, and first-class custom WGSL shader cards with headless golden tests at `0.25x`, `1.0x`, and `4.0x` zoom).

## 2026-12-03 — Phase 1 Unified Single-Pass SDF, Bezier, Text & Custom WGSL Pipeline (WRK-003)

### Decisions

- **DEC-005 — Target-agnostic single-pass `GessoPipeline`, embedded Liberation fonts, and dynamic-offset inline WGSL shader cards**
  - **Why:** Splitting `GessoPipeline` (`crates/gesso-core/src/pipeline.rs`) from `HeadlessRenderer` lets Phase 2's Wayland window shell render through the exact same single `wgpu::RenderPass` batch encoder with zero duplicated code. Embedding `assets/fonts/LiberationSans-Regular.ttf` and `assets/fonts/LiberationMono-Regular.ttf` via `include_bytes!` with `fontdue` (`0.9`) guarantees deterministic metrics and crisp native-resolution glyph rasterization across `0.25x`–`4.0x` zoom regardless of host font configuration. Compiling user `gesso_fragment` WGSL snippets inside a `wgpu::ErrorFilter::Validation` scope with dynamic uniform offsets and automatic SDF rounded-rect masking turns live custom shaders into safe first-class canvas cards.
  - **Rejected:** Loading OS fonts by path at runtime (non-deterministic across distros and sensitive to CWD), multi-pass per-card offscreen compositing for custom shaders (unnecessary overhead for Phase 1), and CPU-side rasterization of vector/text primitives.

### Phase 1 Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **10/10 tests passed, 0 warnings** (`0.54s` `gesso-core`, `0.01s` `gesso-layout`).
- Verified all 5 worked examples from `specs/002-unified-render-pipeline.md` (SDF rounded rect + border, adaptive `f64` cubic Bezier flatness & pixel hit, native-resolution glyph caching at `6/24/96 px`, nested & empty scissor clips, custom WGSL UV shader + invalid WGSL error handling, and full composite Taut-like showcase at `0.25x`, `1.0x`, `4.0x` on both Intel Arc Vulkan and `llvmpipe`).
- Visually inspected rendered showcase PNGs at `0.25x`, `1.0x`, and `4.0x`: confirmed crisp SDF corners/borders, smooth anti-aliased Bezier curves with zero faceting at `4x`, sharp native-resolution typography, clean scissor clipping, and exact painter's order across cards, edges, text, and custom WGSL shaders.

### Kaizen

- **Learned:** Evaluating all four primitive classes (SDF shapes, capsule Bezier segments, glyph quads, and vertex-index-generated custom shader quads) in `f64` camera-relative screen space before opening one `wgpu::RenderPass` keeps draw order exact, eliminates `f32` world-space jitter, and runs in `< 1 ms` per frame.
- **Mistakes & mechanism:** Noted a subtle blending limitation in capsule-segmented Bezier strokes: opaque curves (`alpha = 1.0`) join seamlessly, whereas translucent curves (`alpha < 1.0`) would slightly double-blend at shared round segment caps. Mechanism: documented explicitly in `specs/002-unified-render-pipeline.md` (`## Blind Spots`) so future translucent-edge work knows to switch to stencil or curve-local coverage.
- **Next:** Author spec 003 and pull `WRK-004` (Phase 2: wire `gesso-layout` semantic zoom + `drape-core` live card reflow into rendered canvas cards, and build a thin `gesso-window` Wayland/X11 `winit` shell reusing `GessoPipeline` for 60+ FPS interactive pan/zoom/resize).

## 2026-12-03 — Phase 2 Semantic-Zoom Drape Cards & Interactive Window Shell (WRK-004)

### Decisions

- **DEC-006 — Keep `CanvasCard` synthesis, scene emission, and spatial hit-testing inside `gesso-layout` so `gesso-window` stays a thin `winit` shell**
  - **Why:** Having `gesso-layout` depend on `drape-core` + `gesso-core` (with zero windowing crates) makes every semantic-zoom transition (`Macro`/`Meso`/`Micro`), continuous zoom/resize sweep, live code edit, and hit-test 100% testable headlessly without a display server. `crates/gesso-window/` becomes a minimal `winit 0.30` + `wgpu::Surface` shell calling `GessoPipeline::encode_scene` directly, keeping `headless_boundary` green and making the shell reusable for Phase 4's Taut spatial UI.
  - **Rejected:** Putting card layout or hit-testing inside `gesso-window` (would make spatial interaction untestable headlessly) or pulling `winit` into `gesso-core` (violates our headless-first invariant).

### Phase 2 Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **14/14 tests passed, 0 warnings** (`0.40s` `gesso-core`, `0.19s` `gesso-layout`); `cargo build --release --offline -p gesso-window --bin gesso_demo` built cleanly with 0 warnings.
- Continuous zoom sweep (`0.2x -> 2.5x -> 0.2x`, 400 steps): `0` hard violations, `0` tier flickers across `Macro`/`Meso`/`Micro`.
- Live card resize sweep (`220x160 -> 760x480 -> 220x160`, 136 steps with `LayoutHistory`): `0` hard violations, `0` KPI topology flickers, **`0.0581 ms` avg/solve** (`TrainedGnn` via `assets/drape_phase3b.drap`).
- Visual PNG inspection across `Macro` (`0.35x`), `Meso` (`0.85x`), and `Micro` (`1.50x`) caught and resolved 3 real layout polish issues before closing `WRK-004`.

### Kaizen

- **Learned:** Even with `0.0%` hard-constraint violations from `drape-core`, real visual PNG inspection immediately exposed three aesthetic defects: a 4th header badge wrapping below `Header`'s `max_h` cap in `Micro`, vertical KPI stacking clipping the 3rd KPI in narrower `Meso` cards, and a manual top accent bar overlapping `Header` in `Macro`. Putting the `Macro` status shader inside the `UiTree` as a `Media` sibling and limiting `Header` to 3 children eliminated all three cleanly.
- **Mistakes & mechanism:** First-pass `CanvasCard` mixed one manual non-Drape rect (the `Macro` top stripe) with Drape-solved nodes, causing an overlap Drape could not see. Mechanism: keep every child surface inside the card's `UiTree` so `drape-core`'s `verify_hard_invariants` governs 100% of inner card geometry, and keep visual inspection of rendered PNGs mandatory per phase.
- **Next:** Author spec 004 and pull `WRK-005` (Phase 3: panic-safe `cdylib` C ABI `gesso-ffi` + pure-Python `ctypes` package with Rust/Python headless pixel-parity tests), then move into `WRK-006` (Phase 4 flagship Taut spatial Canvas UI!).

## 2026-12-03 — Wayland Teardown Fix (`BUG-001`) & Phase 3 C ABI / Python API (`WRK-005`)

### Decisions

- **DEC-007 — Expose a panic-safe opaque-handle C ABI (`crates/gesso-ffi/`) wrapped by zero-dep Python `ctypes` (`python/gesso/`)**
  - **Why:** Runs cleanly on host Python `3.14.4` with zero `PyO3` / wheel / `abi3` build friction and zero third-party Python dependencies (`python3 -m unittest` runs in `0.316s` headlessly), yields byte-exact `0`-diff RGBA parity against direct Rust `HeadlessRenderer`, and simultaneously provides a clean C header (`crates/gesso-ffi/include/gesso.h`) for C/C++/Zig callers. Every `extern "C"` entrypoint catches Rust panics via `catch_unwind` and reports thread-local diagnostics via `gesso_last_error()`.
  - **Rejected:** `PyO3` + `maturin` (unnecessary Python 3.14 ABI risk and extra Rust build dependencies) and requiring `numpy`/`Pillow` for core headless PNG/RGBA output.

### Phase 3 Verification Summary

- `BUG-001` (Wayland shutdown segfault in `gesso_demo`): logged in `FIXME.md` before fixing; fixed `GpuSurfaceState` field drop order (`pipeline`/`surface`/`queue`/`device` before `window`), flushed GPU work in `Drop`, and cleared `self.gpu = None` on exit and in `ApplicationHandler::exiting()`, guarded by `bug_001_surface_drops_before_window`.
- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **16/16 Rust tests passed, 0 warnings** (including 0-byte diff across all 196,608 RGBA bytes between direct Rust and C ABI).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **3/3 Python tests passed in `0.316s`** (multi-primitive parity on Auto + `llvmpipe`, panic-safe WGSL/null error propagation, and 2-card `assets/drape_phase3b.drap` semantic-zoom `macro -> meso -> micro` canvas rendered to PNG).

### Kaizen

- **Learned:** In `winit 0.30` + `wgpu` on Wayland, two independent teardown ordering rules both matter: struct field drop order (`wgpu::Surface` must drop before `Arc<Window>`) AND lifecycle timing (`self.gpu = None` must happen inside `ApplicationHandler::exiting()` before `EventLoop::run_app` closes `wl_display`). On the FFI side, Rust edition 2024 requires `#[unsafe(no_mangle)]` and packed `u32` `0xRRGGBBAA` colors keep the C header tiny and unambiguous.
- **Mistakes & mechanism:** Declared `window: Arc<Window>` first in `GpuSurfaceState`, causing `BUG-001` (`SIGSEGV` on Wayland exit) which headless tests could not catch. Mechanism: recorded as an explicit trap in `AGENTS.md` (`## Traps`), added `bug_001_surface_drops_before_window` regression guard in `crates/gesso-window/src/lib.rs`, and documented the fix in `FIXME.md`.
- **Next:** Commit `WRK-005`, then author spec 005 and pull `WRK-006` (Phase 4 flagship spatial UI for `/home/henri/taut` Canvas Supervisor: live `AF_UNIX` `SOCK_SEQPACKET` client + deterministic offline replay fixtures, `GRAPH`/`STATUS`/`INSPECT`/`LOGS`/`WATCH`/`REVIEWS`/`ANDON` surfaces, interactive actions, and headless multi-zoom + Andon golden tests).

## 2026-12-03 — Idle CPU Fix (`BUG-002`) & Phase 4 Flagship Taut Spatial UI (`WRK-006`)

### Decisions

- **DEC-008 — Reuse `gesso-window` via a `CanvasHook` trait and speak native Linux `AF_UNIX` `SOCK_SEQPACKET` directly in `gesso-taut`**
  - **Why:** Extending `crates/gesso-window/src/lib.rs` with a small `CanvasHook` trait (`on_tick`, `on_key`, `emit_overlay`, `hud_suffix`, `needs_periodic_tick`) lets `crates/gesso-taut/` inherit VSync `PresentMode::Fifo`, paced `ControlFlow::WaitUntil`/`Wait` (`BUG-002`), and safe Wayland teardown (`BUG-001`) with zero duplicated `winit`/`wgpu` code. Implementing Taut's `AF_UNIX` `SOCK_SEQPACKET` client directly over `libc` (already locked in `Cargo.lock`) adds zero new external crates while supporting real kernel `SOCK_SEQPACKET` daemons, non-polling `WATCH` threads, and deterministic offline `--demo` replay.
  - **Rejected:** Spawning `taut` CLI subprocesses on a timer (slow, brittle, loses live `WATCH` streaming) or duplicating the `winit` event loop inside `gesso-taut`.

### Phase 4 Verification Summary

- `BUG-002` (110% CPU usage in `gesso_demo`): logged in `FIXME.md` before fixing; replaced `ControlFlow::Poll` + `PresentMode::Mailbox` with VSync `PresentMode::Fifo` + 30 Hz `ControlFlow::WaitUntil` (and `Space` pause to 0% idle `ControlFlow::Wait`) + cached `SpatialWorkspace::emit_cached` skipping idle `TreeGNN` solves, guarded by `bug_002_no_busy_poll_or_uncapped_mailbox`.
- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **21/21 Rust tests passed, 0 warnings** (including real kernel `AF_UNIX` `SOCK_SEQPACKET` loopback + live `WATCH` event delivery, topological drag-preservation + 0 `drape-core` violations, and headless golden renders across Macro/Meso/Micro + crimson ANDON halt on Intel Arc and `llvmpipe`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **3/3 Python tests passed**.
- Visual inspection of rendered `taut_meso`, `taut_micro`, and `taut_andon` PNGs caught and fixed a right-edge clip on the Kanban review card header (`"1 pending"`).

### Kaizen

- **Learned:** Uncapped `PresentMode::Mailbox` + `ControlFlow::Poll` passes every headless test while making a real laptop spin at 110% CPU; pacing idle shader ticks to 30 Hz via `ControlFlow::WaitUntil` + VSync `Fifo` + layout caching (`emit_cached`) keeps interactive drags snappy while keeping the laptop cool and quiet.
- **Mistakes & mechanism:** First-pass Kanban review overlay header clipped `"1 pending"` by 4 characters at `370 px` width; caught immediately during visual PNG inspection and widened to `416 px` with concise header copy. Both `BUG-001` and `BUG-002` now have automated source-guard regression tests in `crates/gesso-window/src/lib.rs` and entries in `AGENTS.md` (`## Traps`).
- **Next:** Commit `BUG-002` + `WRK-006`, let Henri test `gesso_taut --demo` (and live `--sock` against a running `taut daemon`) and confirm laptop CPU stays quiet, then decide the next milestone with Henri.

## 2026-12-03 — HiDPI & Live-Adjustable Auxiliary Overlay Scaling (`WRK-007`)

### Decisions

- **DEC-009 — Scale screen-pinned auxiliary overlays by `display_scale_factor * user_ui_scale` with Nordic-friendly live hotkeys (`,`/`.` + `F1`/`F2` + `[`/`]` + `0`)**
  - **Why:** On HiDPI Wayland laptops (`scale_factor = 1.5x–2.0x`), drawing screen-pinned overlays at fixed `10.5–12` physical pixels rendered `5–6 pt` text. Passing `ui_scale = window.scale_factor() * user_ui_scale` into both `emit_hud` and `CanvasHook::emit_overlay` makes auxiliary windows ~2x larger and crisp out of the box across both 1x and HiDPI screens, while binding unshifted `,`/`.` and `F1`/`F2` (in addition to `[`/`]`, `0` reset, `--ui-scale`, and `GESSO_UI_SCALE`) works smoothly on Finnish/Nordic keyboards without `AltGr`.
  - **Rejected:** Hardcoding a single larger pixel constant (would still look half-sized on 2x vs 1x monitors) or only binding `[`/`]` (awkward on Nordic layouts).

### Kaizen

- **Learned:** Screen-pinned HUD/auxiliary overlays must always multiply by `winit::window::Window::scale_factor()` (and update on `ScaleFactorChanged`) because `wgpu::SurfaceConfiguration` dimensions are in physical pixels, not logical points.
- **Mistakes & mechanism:** Original `emit_hud` and `emit_taut_overlays` used unscaled physical pixels and did not guard against bottom-row panel collision when scaled up. Mechanism: centralized `hud_bar_screen_rect` + `compute_overlay_layout` with responsive width clamping and added `spec005_example_5_hidpi_overlay_ui_scale_non_overlap_and_growth` to verify non-overlap across `ui_scale in [1.0, 1.5, 2.0, 2.5]`.
- **Next:** Commit `WRK-007` once Henri verifies the new overlay readability and `,`/`.` live scaling in `gesso_taut --demo`.

## 2026-12-03 — Live Taut `--name` Socket Resolution Verified & Session Handoff

### Decisions

- **DEC-010 — Match `taut`'s `--name <unit>` socket resolution (`$XDG_RUNTIME_DIR/<unit>.sock` / `/tmp/<unit>-<uid>.sock`) and fail loudly on explicit targets**
  - **Why:** Users running named `systemd --user` Taut daemons (`taut-custom`) expect `gesso_taut --name <unit>` to mirror `taut`'s exact `named_socket_path` rules and mutual exclusion with `--sock`, and to report a clear connection error rather than silently falling back to offline demo mode when an explicit `--name` or `--sock` target is given.
  - **Rejected:** Requiring raw `--sock` paths for named Taut instances or silently hiding connection errors behind offline demo fallback when an explicit target was requested.

### Kaizen

- **Learned:** Live end-to-end validation against Henri's running `taut-custom` daemon worked immediately — pinning a live web server node onto the spatial canvas and stopping it by unpinning (`P`) already feels natural and responsive, while exposing how much deeper Taut's full feature surface (`INSPECT` permissions, `SNAPSHOTS`/`RESTORE`, `TX_BEGIN`/`TX_COMMIT`/`TX_ROLLBACK`, `DIFF`/`RELOAD`, `REACT`, `FAULTS`) can enrich the canvas next session.
- **Mistakes & mechanism:** Initially only supported `--sock` and omitted Taut's `--name <unit>` convention. Mechanism: added `named_socket_path` + `taut_named_socket_path_matches_taut_contract` unit test in `crates/gesso-taut/`.
- **Next:** Next session can deepen `gesso-taut` into a richer spatial workbench for Taut's full protocol (`INSPECT` security/Landlock view, interactive clickable cards/buttons, `SNAPSHOTS`/`TX` controls, live `DIFF`/`RELOAD` preview, and `FAULTS` drawer) as prioritized with Henri.

## 2026-12-04 — Deep Taut Spatial Workbench (`WRK-008`)

### Decisions

- **DEC-011 — Single source of truth for clickable workbench geometry (`compute_workbench_layout`) + mutually exclusive drawer slot + `drape-core`-solved clickable card pills**
  - **Why:** Computing every overlay panel and clickable `OverlayButton` once in `compute_workbench_layout` and sharing the exact result between `emit_taut_workbench` and `hit_test_workbench` guarantees zero drift between rendered pixels and pointer hits, while keeping 100% of interaction logic headlessly testable without `winit`. Hosting `DIFF/RELOAD`, `SNAPSHOTS/TX`, and `FAULTS` in a single mutually exclusive center-right `ActiveDrawer` slot strictly between the top toolbar/Andon stack and bottom Watch/Review row guarantees zero panel overlap across `ui_scale in [1.0, 2.5]`. Exposing `extra_badge_rect` on `SolvedCardLayout` lets `drape-core` govern clickable `PINNED`/`PIN +` pills directly inside `Meso`/`Micro` card headers with `0.0%` hard violations.
  - **Rejected:** Maintaining separate hit-test constants outside the renderer (drifts easily under HiDPI scaling), floating overlapping sub-windows for Diff/Snapshots/Faults (collides at 2x HiDPI scale), or making `gesso-taut` cards enter text-edit mode on `Micro` clicks (`read_only_code = true` preserves hotkeys).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **28/28 Rust tests passed, 0 warnings** (including 11/11 in `gesso-taut` covering `INSPECT`/`SNAPSHOTS`/`FAULTS`/`DIFF`/`REVIEW` parsing with multi-warning preservation, real `AF_UNIX` `SOCK_SEQPACKET` loopback, zero-overlap hit-testing parity across `ui_scale in [1.0, 1.5, 2.0, 2.5]`, click-driven offline workbench state machine, and Intel Arc + `llvmpipe` golden PNGs).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **3/3 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed in 35 ms**.
- Visual PNG inspection (rendered `micro_inspect`, `diff_drawer`, `snapshots_drawer`, and `taut_andon` PNGs) caught and resolved 3 polish issues before closing `WRK-008`.

### Kaizen

- **Learned:** Taut's `CanvasDiff::format_cards` emits repeated `warning:` keys inside a single node card, so naive `BTreeMap`-based card parsing silently drops earlier warnings; pairing a multi-entry line parser (`parse_card_pairs`) for `DIFF` preserves every `[HIGH]` and `[WARN]` escalation faithfully.
- **Mistakes & mechanism:** First-pass toolbar used fixed preferred widths (`96*s`) which slightly clipped `"Unpin source"` at `960x540`, and `DIFF` permission summaries clipped mid-word on the drawer's right edge. Mechanism: visual PNG inspection caught both immediately; switched toolbar sizing to label-length-aware `pref_btn_w` + clean `truncate_ellipsis` and shortened Landlock path prefixes (`../parent/leaf`) for `380px` default `Micro` cards, then re-verified visually.
- **Next:** Let Henri test the live clickable workbench against `taut-custom` (`--name taut-custom` / `--canvas <path>`) or `--demo`, then pull `WRK-009` (live WGSL shader editor cards + real `fontdue` text measurement into `drape-core`) or `WRK-010` (GPU telemetry sparklines inside cards).

## 2026-12-04 — Live WGSL Shader Editor Cards & Real `fontdue` Text Metrics in `drape-core` (`WRK-009`)

### Decisions

- **DEC-012 — In-place `GessoPipeline::update_shader` with dedicated per-card `ShaderId` ownership + 2-pass `fontdue` `TextMeasurer` callback wrapping `drape-core`**
  - **Why:** Replacing a custom `wgpu::RenderPipeline` in place at an existing `ShaderId` (only after `wgpu::ErrorFilter::Validation` succeeds) prevents GPU pipeline slot leaks during live typing and guarantees the last-known-good shader stays rendered while an inline `CardSlot::ShaderErrorBanner` surfaces snippet-relative `naga` diagnostics. Tracking `owns_shader: bool` on `CanvasCard` ensures each `live_shader_editor` card allocates its own dedicated `ShaderId` on first compile without mutating sibling cards' shared `status_shader`. Embedding a reusable `TextEngine` inside `DrapeLayoutEngine` and running a 2-pass width-coupled `TextMeasurer` callback gives `drape-core` exact Liberation Sans/Mono widths and wrapped heights in `~0.096 ms` per card with `0.0%` hard violations and zero mutations to the sibling `/home/henri/drape` repository.
  - **Rejected:** Allocating a brand-new `ShaderId` on every keystroke (unbounded GPU pipeline growth), instantiating `TextEngine::new()` per solve (re-parses TTFs and allocates 1 MB atlas per frame), or mutating sibling `drape-core` across repository boundaries when a clean 2-pass callback inside `gesso-layout` converges deterministically.

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **32/32 Rust tests passed, 0 warnings** (`9` `gesso-core`, `1` `gesso-ffi`, `9` `gesso-layout`, `11` `gesso-taut`, `2` `gesso-window`; Micro `CanvasCard` with real `fontdue` metrics averages **`0.0961 ms/solve`** with `0` hard violations).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **3/3 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected rendered `live_wgsl_ok` and `live_wgsl_error` PNGs across Intel Arc Vulkan and Mesa `llvmpipe`.

### Kaizen

- **Learned:** `wgpu 24`'s `Error::Validation` formats `naga` diagnostics under `Shader '' parsing error: ...` and `┌─ wgsl:<line>:<col>` rather than a bare `error:` prefix; parsing both `"parsing error:"` / `"validation error:"` and subtracting the template line offset turns raw `wgpu` validation dumps into crisp inline user-line diagnostics (`WGSL line 7:2: expected ...`).
- **Mistakes & mechanism:** First-pass `format_wgsl_validation_error` fell back to `"Validation Error | In Device::create_shader_module"` (caught immediately by visual inspection of `live_wgsl_error` PNG), and an overly broad `edit_file` target in `crates/gesso-window/src/lib.rs` matched the `bug_001` test's literal string. Mechanism: keep visual PNG inspection mandatory for every visual milestone, and include surrounding context lines in `edit_file` targets whenever a symbol name may appear in source-guard tests.
- **Next:** Ready to commit `WRK-008` + `WRK-009` (or test `gesso_demo` / `gesso_taut` interactively) and proceed to `WRK-010` (unified GPU telemetry sparklines inside canvas cards) or `WRK-011` (Python spatial scripting examples).

## 2026-12-04 — Unified GPU Telemetry Sparklines & Time-Series Charts (`WRK-010`)

### Decisions

- **DEC-013 — First-class `DrawCmd::SparklineChart` + hardware gradient `crates/gesso-core/src/shaders/area_fill.wgsl` inside `GessoPipeline`'s single render pass, paired with `CardSlot::Sparkline` and bounded `TelemetryHistory`**
  - **Why:** Composing rounded SDF chart shells, horizontal gridlines, smooth hardware-interpolated vertical-gradient area fills (`crates/gesso-core/src/shaders/area_fill.wgsl`), anti-aliased SDF capsule polylines (`crates/gesso-core/src/shaders/bezier_edge.wgsl`), and terminal reading dots inside `GessoPipeline`'s existing single `wgpu::RenderPass` preserves strict painter's order, million-unit `f64` precision, and zero display dependency across Intel Arc Vulkan and `llvmpipe`. Treating the sparkline as a `NodeRole::Media` child (`CardSlot::Sparkline`) inside `CanvasCard`'s `UiTree` guarantees `0.0%` `drape-core` violations at both `Meso` and `Micro` zoom. Bounding `TelemetryHistory` to 48 samples per node and sampling live `STATUS` at 1 Hz keeps memory constant and laptop CPU quiet.
  - **Rejected:** Rasterizing sparklines to CPU bitmaps/textures per frame (breaks Gesso's unified GPU pipeline invariant and degrades under deep zoom) or drawing charts outside `drape-core`'s `UiTree` (risks overlapping KPI cards when resizing).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **36/36 Rust tests passed, 0 warnings** (`10` `gesso-core`, `1` `gesso-ffi`, `10` `gesso-layout`, `13` `gesso-taut`, `2` `gesso-window`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **3/3 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visual PNG inspection of rendered `taut_sparkline_meso` and `taut_sparkline_micro` caught and fixed vertical KPI stacking in `Meso` cards (`MetricsPanel` `max_h: 136.0`).

### Kaizen

- **Learned:** Adding a `CardSlot::Sparkline` above `MetricsPanel` in `Meso` cards reduced remaining vertical space enough that `MetricsPanel`'s unbounded `max_h: INFINITY` caused `drape-core` to pick a 3-row `Column` topology (clipping the 3rd KPI card); capping `MetricsPanel`'s `Meso` `pref_h: 76.0` and `max_h: 136.0` restored clean 2-column grid layout with zero clipping.
- **Mistakes & mechanism:** Bare WGSL filenames in `specs/008-gpu-telemetry-sparklines.md` tripped `path_references` on first check, and `Meso` `MetricsPanel` stacked vertically until spotted in the rendered PNG. Mechanism: always cite full repo-relative shader paths in markdown and keep visual PNG inspection mandatory for every layout/rendering change.
- **Next:** Ready to commit `WRK-010` and pull `WRK-011` (Python spatial scripting & diagram/UI generation examples) as the final queued milestone.

## 2026-12-04 — Python Spatial Scripting & Diagram/UI Examples (`WRK-011`)

### Decisions

- **DEC-014 — Expose `update_shader`, `sparkline_chart`, and `Workspace.add_sparkline` over the panic-safe C ABI and verify curated zero-dep Python examples end-to-end with pure-stdlib PNG decoding**
  - **Why:** Bringing `WRK-009` (`gesso_renderer_update_shader`) and `WRK-010` (`gesso_scene_push_sparkline_chart`, `gesso_workspace_card_add_sparkline`) into `crates/gesso-ffi/` and `python/gesso/` gives Python scripts full parity with Gesso's unified GPU pipeline while preserving zero third-party Python dependencies (`ctypes` + stdlib only). Writing a 60-line pure-stdlib `zlib` PNG decoder inside `python/tests/test_examples.py` lets the automated test suite inspect real rendered pixel regions and color distributions directly from the example scripts' generated PNG files without adding Pillow or NumPy.
  - **Rejected:** Adding Pillow/NumPy as test dependencies (violates Gesso's zero-dep Python guarantee on Python `3.14.4`) or only checking non-empty PNG file sizes (misses blank renders or identical shader quadrants).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi && cargo test --workspace --offline --release`: **37/37 Rust tests passed, 0 warnings** (`10` `gesso-core`, `2` `gesso-ffi`, `10` `gesso-layout`, `13` `gesso-taut`, `2` `gesso-window`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **8/8 Python tests passed in `2.82s`** (3 SPEC-004 parity tests + 5 SPEC-009 example/binding/zero-third-party-import tests).
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visual inspection of all 5 rendered example PNGs (`dashboard_macro`, `dashboard_meso`, `dashboard_micro`, `arch_graph`, `shader_gallery`) caught and fixed right-edge banner/chart alignment and sparkline header separation in `python/examples/bezier_architecture_graph.py`, plus bottom code-panel breathing room (`h: 370 -> 400`) in `python/examples/drape_telemetry_dashboard.py`.

### Kaizen

- **Learned:** A tiny pure-stdlib `zlib` PNG scanline unfilterer in `python/tests/test_examples.py` turns headless example scripts into real pixel-level regression tests (verifying distinct variance across all 4 WGSL shader quadrants and dual-series cyan/emerald sparkline pixels) with zero external packages.
- **Mistakes & mechanism:** First-pass `python/examples/bezier_architecture_graph.py` had a 30 px right-edge misalignment between the top banner (`+600`) and `TARGETS` column (`+630`) and placed the sparkline title directly inside the chart plot rect, while `python/examples/drape_telemetry_dashboard.py` had tight bottom padding on line 3 of `Micro` cards. Mechanism: visual inspection of all 5 rendered PNGs caught every issue immediately; aligned all bands to `-590..+630`, separated the chart header from the nested `sparkline_chart`, and increased card height to `400.0`, then re-verified visually.
- **Next:** All queued milestones (`WRK-001` through `WRK-011`) are complete. Ready to commit `WRK-011` (and push `main` if desired) and plan the next phase with Henri.

## 2026-12-04 — Spatial Navigation, Interactive Minimap, Search Palette & Layout Persistence (`WRK-012`)

### Decisions

- **DEC-015 — Implement headless minimap, scored search palette, and zero-dependency RFC 8259 JSON persistence in `gesso-layout`, paired with cubic ease-out `CameraTween` in `gesso-core` and `CanvasHook::minimap_placement` in `gesso-window`**
  - **Why:** Putting `Camera2D::fit_bounds` and logarithmic cubic ease-out `CameraTween` in `gesso-core` keeps camera motion math deterministic and 100% display-free. Implementing `MinimapLayout`, `SearchPalette`, and a pure-stdlib RFC 8259 JSON serializer/parser (`WorkspaceLayoutSnapshot` with atomic temp-file + rename writes) inside `gesso-layout` adds zero new crates (`--offline` build stays fast) and lets every projection, ranking, clamping, and rendering rule be verified headlessly. Exposing `CanvasHook::minimap_placement(...) -> Option<MinimapPlacement>` lets `gesso-taut` stack the minimap cleanly above its bottom-right `REVIEW` card, shift to bottom-left above `WATCH` when a right drawer opens, or yield cleanly when a full-width HiDPI drawer fills the viewport. Rebinding `gesso-taut`'s Faults drawer shortcut from `F` to `E` makes `F` (smooth fit-all) consistent across both `gesso_demo` and `gesso_taut`.
  - **Rejected:** Pulling `serde`/`serde_json` just for a tiny 3-field layout file (breaks `--offline` zero-crate discipline), drawing the minimap in a separate `wgpu` pass (violates single-pass pipeline), or hardcoding bottom-right minimap coordinates without hook inset negotiation (would collide with `gesso-taut`'s `REVIEW` and `DIFF` drawer overlays).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **42/42 Rust tests passed, 0 warnings** (`11` `gesso-core`, `2` `gesso-ffi`, `13` `gesso-layout`, `14` `gesso-taut`, `2` `gesso-window`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **8/8 Python tests passed in `2.79s`**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visual inspection of rendered `nav_minimap_and_search` and `taut_with_minimap` PNGs caught and resolved two subtle polish details: tightened `MinimapLayout` margin (`12*s -> 10*s`) to pixel-align with `REVIEW` and toolbar edges, and increased `SearchPalette` bottom footer padding for clean breathing room.

### Kaizen

- **Learned:** Testing minimap placement across all HiDPI scales (`1.0, 1.5, 2.0, 2.5`) with open drawers immediately caught a real layout collision at `ui_scale = 2.0` on `1280x720`, where `gesso-taut`'s right drawer widens to `1120 px` and leaves less than `124 px` on the left. Returning `Option<MinimapPlacement>` from `CanvasHook` solved both tight clamping (`max_width_px`) and full-width HiDPI drawer yielding cleanly.
- **Mistakes & mechanism:** First-pass `TautCanvasHook` unconditionally anchored the minimap bottom-left when a drawer was open without checking remaining horizontal room against `drawer[0]`, and `MinimapLayout` used `12*s` margin instead of `10*s` (leaving a 2 px right-edge step vs. `REVIEW`). Mechanism: `spec010_taut_minimap_non_overlap_across_ui_scales` now enforces zero overlap across `ui_scale in [1.0..=2.5]` for both default and open-drawer states, and visual PNG inspection verified exact edge alignment.
- **Next:** Ready to commit `WRK-012` (or test `gesso_taut --demo --layout /tmp/taut-layout.json` interactively on Wayland), then pull `WRK-013` (engine scale & polish: frustum culling, glyph-atlas eviction, SDF shadows/arrowheads, and 100-card benchmark) into `## Now` with `SPEC-011`.

## 2026-12-04 — Engine Scale & Visual Polish (`WRK-013`)

### Decisions

- **DEC-016 — Unify analytic Gaussian drop shadows inside `crates/gesso-core/src/shaders/sdf_shape.wgsl` and analytic isosceles arrowheads inside `crates/gesso-core/src/shaders/bezier_edge.wgsl`, paired with `f64` frustum culling and frame-safe 1-retry glyph-atlas eviction**
  - **Why:** Extending `SdfVertex` with `shape_params: [radius, border_w, blur_px, 0.0]` and evaluating a fast Winitzki `erf` Gaussian falloff inside `crates/gesso-core/src/shaders/sdf_shape.wgsl` lets card drop shadows batch directly into `BatchKind::Sdf` with zero extra render passes or pipeline switches. Extending `crates/gesso-core/src/shaders/bezier_edge.wgsl` with an exact Inigo Quilez isosceles-triangle SDF (when `half_width_px < 0.0`) and trimming the curve polyline inside the arrowhead base lets directed edges and their arrowheads share `BatchKind::Bezier` with sharp, anti-aliased tips and zero stroke protrusion. Tracking `last_used_frame` + `atlas_generation` in `TextEngine` and re-encoding once inside `GessoPipeline::encode_scene` whenever a mid-frame repack occurs eliminates UV corruption during rapid zoom sweeps while keeping the atlas fixed at 1 MB (`1024x1024`).
  - **Rejected:** Multi-pass offscreen Gaussian blur render targets for card shadows (breaks single-pass simplicity and burns memory bandwidth on 100-card canvases), un-antialiased raw triangle fans for arrowheads (jagged edges at angled Bezier arrivals), or blindly clearing `atlas_pixels` mid-frame without re-encoding already-emitted glyph quads (corrupts earlier text in the same frame).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **46/46 Rust tests passed, 0 warnings** (`14` `gesso-core`, `2` `gesso-ffi`, `14` `gesso-layout`, `14` `gesso-taut`, `2` `gesso-window`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **8/8 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- 100-card `1280x720` headless benchmark on `Intel(R) Graphics (LNL)` (including synchronous GPU->CPU RGBA readback): **Macro overview `~7.1 ms/frame`** (`drape` 100-card solve `~3.1 ms`), **Micro zoomed `~4.4 ms/frame`** (**`95.1%` commands culled** in `f64` world space)—well within the `16.6 ms` 60 FPS frame budget.
- Visually inspected rendered `shadows_and_arrows`, `hundred_cards_overview`, and `hundred_cards_micro` PNGs.

### Kaizen

- **Learned:** Evaluating drop shadows and Bezier arrowheads analytically inside the existing `crates/gesso-core/src/shaders/sdf_shape.wgsl` and `crates/gesso-core/src/shaders/bezier_edge.wgsl` shaders preserves Gesso's single-pass batch merging so 100 cards + 100 shadows + 115 directed edges + 100 sparklines + 100 live WGSL shaders still render in `~7.1 ms` even with synchronous offscreen readback.
- **Mistakes & mechanism:** First-pass 100-card test fixture used `260 px` card height with both sparklines and 2 metric cards, leaving tight bottom padding on `CPU`/`MEM` values in `hundred_cards_micro` (spotted immediately during visual PNG inspection), and `custom_slot_count` triggered a harmless `unused_assignments` warning. Mechanism: raised 100-card fixture height to `320 px` (`390 px` row pitch), moved `custom_slot_count` inside the retry loop for 0 warnings, and re-verified the rendered PNGs.
- **Next:** Ready to commit `WRK-013`, then pull `WRK-014` (real live-code surface: syntax highlighting, movable caret/click placement, vertical scroll, and clipboard inside `Micro` cards) into `## Now` with `SPEC-012`.

## 2026-12-04 — Live-Code Surface: Syntax Highlighting, Cursor Navigation, Scrolling & Clipboard (`WRK-014`)

### Decisions

- **DEC-017 — Build a zero-dependency lossless single-line tokenizer (`CodeLanguage` for WGSL/JSON/Log), Unicode char-indexed `Option<CodeCursor>` with exact `LiberationMono` advance metrics, and an in-process + Wayland/X11 CLI `Clipboard` bridge**
  - **Why:** Single-line lexical scanners (`crates/gesso-layout/src/code.rs`) add zero crates (`--offline` build stays instant), guarantee `concat(spans) == line` losslessly, and only tokenize visible rows in the scrolled viewport. Using `Option<CodeCursor>` (defaulting to end-of-buffer when `None`) preserves 100% backwards compatibility with append-style callers while enabling full mid-buffer editing (`Left`/`Right`/`Up`/`Down`/`Home`/`End`/`PageUp`/`PageDown`/`Delete`/click-to-place) with Unicode scalar safety. Caching `LiberationMono`'s exact advance via `OnceLock<f64>` aligns per-token text spans, caret bar, and click-to-column mapping to `< 0.01 px`. Backing `Clipboard` (`crates/gesso-window/src/clipboard.rs`) with an in-process buffer plus opportunistic `wl-copy`/`wl-paste`/`xclip`/`xsel` interop guarantees copy/paste works on every Linux host even when optional clipboard utilities are absent.
  - **Rejected:** Pulling `syntect`/`tree-sitter` or `arboard` crates (breaks `--offline` zero-new-dependency velocity and adds heavy binary/build overhead), byte-indexed cursors (panics on multi-byte UTF-8), or hijacking canvas wheel zoom on non-overflowing code panes.

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **51/51 Rust tests passed, 0 warnings** (`14` `gesso-core`, `2` `gesso-ffi`, `18` `gesso-layout`, `14` `gesso-taut`, `3` `gesso-window`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **8/8 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visual inspection of rendered `syntax_code_cards` PNG caught and resolved a subtle left-corner border overwrite caused by the rectangular gutter fill.

### Kaizen

- **Learned:** In single-pass scissor-clipped UI panes, stroking the rounded container border (`Color::TRANSPARENT` fill) *after* popping the inner content clip guarantees crisp rounded corners that inner gutters, highlights, or text can never paint over.
- **Mistakes & mechanism:** First-pass `emit_code_pane` painted a sharp-cornered gutter rect at `pane_rect.x` after stroking the outer border, covering the left `8 px` rounded border on `wgsl::plasma` (caught immediately in the rendered PNG). Mechanism: inset `inner_clip` by `1.5 px`, rounded the gutter rect, and moved the border stroke after `pop_clip`, then re-verified visually.
- **Next:** Ready to commit `WRK-014`, then pull `WRK-015` (live-reloading interactive Python canvas runner and SVG/PNG snapshot export) into `## Now` with `SPEC-013`.

## 2026-12-04 — Live-Reloading Python Canvas Runner & Vector SVG/PNG Snapshot Export (`WRK-015`)

### Decisions

- **DEC-018 — Implement deterministic vector SVG 1.1 export in `gesso-core`, reuse `GessoPipeline::render_offscreen_rgba` for interactive `Ctrl+S` PNG+SVG export, and bridge `gesso_watch`/`gesso.show` via a zero-dep JSON mirror on `gesso.Workspace`/`gesso.Scene`**
  - **Why:** Putting `export_scene_svg` (`crates/gesso-core/src/svg.rs`) alongside `GessoPipeline` guarantees exact `f64` world-to-screen coordinate parity and frustum culling across both GPU PNG and vector SVG outputs with zero external crates. Adding `GessoPipeline::render_offscreen_rgba` (handling both RGBA and BGRA swapchain formats) lets `gesso-window`'s `Ctrl+S` export live custom WGSL shaders directly from the active `wgpu::Device` without creating a second GPU adapter. Mirroring `Workspace`/`Scene` calls into a compact JSON document evaluated by `python3 -m gesso._eval_script` lets Python users write ordinary `gesso.Workspace` / `gesso.Scene` scripts that hot-reload cleanly in `gesso_watch` (preserving dragged card geometry and keeping the last-known-good canvas visible behind an inline crimson error banner on syntax/runtime failures) while keeping `gesso-core` and `gesso-ffi` 100% display-free.
  - **Rejected:** Embedding `CPython` directly inside `gesso-window` via `PyO3` (creates Python 3.14 ABI coupling and risks crashing the Wayland window on user script errors) or pulling `notify`/`inotify` crates when a `250 ms` `mtime`+size check in `PythonWatchHook::on_tick` stays zero-dependency and `< 0.05%` CPU.

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **54/54 Rust tests passed, 0 warnings** (`15` `gesso-core`, `2` `gesso-ffi`, `18` `gesso-layout`, `14` `gesso-taut`, `5` `gesso-window`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **9/9 Python tests passed** (verifying stdlib `xml.etree.ElementTree` SVG parsing, `python3 -m gesso._eval_script`, `live_spatial_notebook` PNG+SVG export, and zero third-party imports).
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected `notebook` PNG and SVG exports from `python/examples/live_spatial_notebook.py`.

### Kaizen

- **Learned:** Recording a lightweight Python dict mirror alongside the `ctypes` C ABI calls inside `gesso.Workspace` and `gesso.Scene` avoids inventing a second DSL for `gesso_watch` / `gesso.show`: the exact same Python script works for headless PNG/SVG rendering AND interactive live-reloading Wayland windows.
- **Mistakes & mechanism:** First-pass `python/examples/live_spatial_notebook.py` passed `ADAPTER_AUTO` positionally to `Renderer()` (which takes `software: bool = False`) and omitted shader IDs during offline `--export-dir` rendering (leaving `wgsl::wave` without its shader banner in the exported PNG, spotted immediately on visual inspection). Mechanism: fixed `Renderer()` call, added optional `status_shader_id`/`wave_shader_id` kwargs to `build()`, and added end-to-end subprocess verification in `test_spec013_example_4_svg_export_and_live_notebook_evaluator`.
- **Next:** Ready to commit `WRK-015`, then pull `WRK-016` (Taut deep operations: interactive `CALL`/`REACT`/`STEP` drawer, `WATCH` event-storm backpressure, and `Micro` log search) as the final queued milestone with `SPEC-014`.

## 2026-12-04 — Taut Deep Ops (`CALL`/`REACT`/`STEP`), `WATCH` Storm Backpressure & `Micro` Log Search (`WRK-016`)

### Decisions

- **DEC-019 — Replace unbounded `WATCH` `mpsc::channel` with a bounded coalescing ring queue (`WatchEventQueue`) + `200 ms` refresh rate-limiter, expose `ActiveDrawer::Ops` with `CanvasHook` keyboard-focus routing, and apply lexical severity + substring `LogFilter` inside `Micro` `CodeLanguage::Log` panes**
  - **Why:** Dropping the oldest queued `TautEvent`s inside a bounded `VecDeque` (`DEFAULT_WATCH_QUEUE_CAPACITY = 256`, `MAX_WATCH_DRAIN_PER_TICK = 64`) while folding all incoming events into a single `needs_refresh` dirty bit guarantees `O(1)` non-blocking socket ingestion and `O(capacity)` memory under 10,000+ event storms, while throttling live `fetch_snapshot` refreshes to `MIN_LIVE_REFRESH_INTERVAL = 200 ms` (`<= 5 Hz`) prevents UI stalls without delaying single interactive events. Adding two optional default no-op methods (`wants_text_input` / `on_text_input`) to `CanvasHook` lets `gesso-taut`'s `Ops` payload and log-search inputs capture typing cleanly without teaching `gesso-window` anything about Taut. Applying `LogFilter` inside `sync_snapshot_to_workspace_with_filter` reuses `WRK-014`'s `CodeLanguage::Log` syntax highlighter and `drape-core` layout pipeline directly.
  - **Rejected:** Bounded `sync_channel` that blocks the `WATCH` reader thread on full buffers (would cause kernel `SOCK_SEQPACKET` buffer backpressure and stall the daemon), spawning a separate floating OS modal window for `CALL`/`REACT`/`STEP` (breaks Gesso's unified single-pass canvas invariant), or regex crate dependencies for log search (breaks zero-new-dependency `--offline` builds).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **58/58 Rust tests passed, 0 warnings** (`15` `gesso-core`, `2` `gesso-ffi`, `18` `gesso-layout`, `18` `gesso-taut`, `5` `gesso-window`).
- Verified all 4 worked examples from `specs/014-taut-deep-ops-watch-backpressure-and-log-search.md`: bounded queue accounting (`total_dropped + delivered == total_received`), real kernel `AF_UNIX` `SOCK_SEQPACKET` 2,500-packet storm (`high_water_mark <= 128`, `< 5 ms` drain ticks, `<= 2` coalesced refreshes, newest event `#2500` preserved), live `CALL`/`REACT`/`STEP` loopback wire commands + offline Ops state machine + zero button overlap across `ui_scale in [1.0, 2.5]`, `Micro` severity+substring filtering with 0 `drape-core` violations, and headless Intel Arc + Mesa `llvmpipe` golden renders.
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **9/9 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected rendered `taut_ops_and_log_filter` PNG.

### Kaizen

- **Learned:** Accounting for both push-time ring evictions AND drain-time tail-trimming in `WatchEventQueue::total_dropped` preserves the exact conservation law `total_dropped + delivered == total_received` and surfaces an honest `storm coalesced (+N)` indicator in the `WATCH STREAM` header.
- **Mistakes & mechanism:** First-pass golden render camera in `spec014_example_4_headless_golden_ops_drawer_and_filtered_logs` clipped the 3rd filtered log line (`ERROR lease_denied`) near the bottom of `taut::source`'s default height (caught immediately by visual PNG inspection). Mechanism: adjusted the test card's Micro height (`440.0`) and camera framing and re-inspected the PNG so every filtered severity line (`WARN`, `ERROR`, `WARN`), the `Ops` drawer, the `WATCH STREAM` storm badge, and the `REVIEW` card are unobstructed.
- **Next:** All 16 queued milestones (`WRK-001`–`WRK-016`) are verified and complete. Ready to commit `WRK-016` and plan the next phase with Henri.

## 2026-12-04 — Post-v0.1 Scope Boundaries Ratified in Charter

### Decisions

- **DEC-020 — Codify explicit In-Scope and Out-of-Scope boundaries in `docs/charter.md` after completing `WRK-001`–`WRK-016`**
  - **Why:** With all 4 original charter phases and 16 milestones complete, a mature v0.1 engine risks scope creep toward becoming a browser, IDE, or 3D engine. Recording agreed post-v0.1 directions (2D image/texture quads & vector paths, bidirectional interactive Python spatial notebooks, multi-select/grouping & code selection/undo, 1,000+ card instancing/spatial index, and packaging) alongside explicit non-goals (no HTML/DOM/CSS, no full IDE/LSP, no 3D/CAD engine, no domain logic inside core crates) keeps future milestone planning aligned with Gesso's founding thesis.
  - **Rejected:** Leaving post-v0.1 scope implicit in chat history (violates our cross-session memory rule) or creating a separate disconnected roadmap doc outside `docs/charter.md`.

### Kaizen

- **Learned:** Reflecting on the completed v0.1 codebase (`~25.8k` LOC across 5 crates + zero-dep Python) against `docs/origin.fi.md` made the boundary between core visual-computing capabilities and distracting non-goals immediately clear.
- **Mistakes & mechanism:** None in this documentation update; keeping scope boundaries directly inside `docs/charter.md` ensures cold-start agents read them automatically without inflating `AGENTS.md`.
- **Next:** Choose the next milestone batch from `docs/charter.md` (`## Scope Boundaries`) with Henri when ready to start v0.2 work.

## 2026-12-04 — GPU RGBA Image Textures & Rich 2D Vector Primitives (`WRK-017`)

### Decisions

- **DEC-021 — Implement SDF-masked RGBA image quads (`crates/gesso-core/src/shaders/image_quad.wgsl`), arbitrary-angle linear gradient rects (`crates/gesso-core/src/shaders/gradient_rect.wgsl`), and zero-dep `f64` ear-clipping triangulation + arc-length dashing reusing `area_pipeline` and `bezier_pipeline` inside the single `wgpu::RenderPass`**
  - **Why:** Reusing `area_pipeline` for ear-clipped concave/convex polygon fills and `bezier_pipeline` for `f64` arc-length dashed capsule strokes adds full polygon, polyline, arc, and ring-sector support with zero new crates and zero extra render passes. Dedicated `crates/gesso-core/src/shaders/image_quad.wgsl` and `crates/gesso-core/src/shaders/gradient_rect.wgsl` shaders preserve compact `SdfVertex` layouts for ordinary cards while giving uploaded RGBA textures (`Nearest` for discrete heatmaps/matrices, `Linear` for smooth fields, with in-place `queue.write_texture` updates) and linear gradients the exact same analytic SDF rounded-corner masking and optional borders.
  - **Rejected:** Pulling `lyon` or `earcutr` crates (breaks zero-new-dependency `--offline` velocity for simple polygon triangulation), rasterizing polygons on CPU into textures (loses crisp infinite-zoom resolution and vector SVG parity), or forcing separate render passes for images.

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **62/62 Rust tests passed, 0 warnings** (`18` `gesso-core`, `3` `gesso-ffi`, `18` `gesso-layout`, `18` `gesso-taut`, `5` `gesso-window`).
- Verified all 4 worked examples from `specs/015-image-textures-and-rich-vector-primitives.md`: `2x2` `Nearest` checkerboard + rounded SDF corner clip + sub-UV crop + in-place `update_image` + invalid payload guards on both Intel Arc Vulkan and Mesa `llvmpipe`; concave L-shape ear-clipping (`4` tris, exact area `7500.0`, cutout verified empty), `[20, 20]` dashed polyline gaps, and `90°` ring-sector hole; arbitrary-angle `LinearGradientRect` color ramp + deterministic SVG 1.1 export (`<linearGradient`, `<polygon`, `<polyline`, `stroke-dasharray=`, `data-gesso-image-id=`, frustum culling); and byte-exact C ABI parity (`spec015_c_abi_image_and_vector_parity`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **10/10 Python tests passed** (including `python/examples/heatmap_and_vector_showcase.py` on both Auto and SoftwareFallback + valid SVG XML + zero-third-party-import AST check).
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected rendered `heatmap_and_vector` PNG: crisp `Nearest` 12x12 heatmap, smooth `Linear` 64x64 spectral field, 4-segment donut gauge with dashed orbital arc, concave 5-point star + dashed L-bracket + dashed sine waveform, and linear gradient swatches with zero artifacts.

### Kaizen

- **Learned:** Extrapolating image quad UVs across the `1 px` analytic-SDF anti-aliasing border pad (paired with `AddressMode::ClampToEdge`) eliminates corner fringing while preserving exact texel-to-pixel alignment for `IMAGE_FILTER_NEAREST` matrices.
- **Mistakes & mechanism:** A non-unique `edit_file` target in `crates/gesso-core/src/pipeline.rs` initially matched two similar blocks (caught immediately from the replacement count `13` for `11` edits and deduplicated before compiling). Mechanism: always verify replacement counts on multi-edit calls and include unique surrounding match arms in `Target`.
- **Next:** Ready to commit `WRK-017` (plus the ratified `docs/charter.md` scope boundaries), then pull `WRK-018` (bidirectional interactive Python spatial notebooks `gesso.show` v2) with `SPEC-016`.

## 2026-12-04 — Bidirectional Interactive Python Spatial Notebooks (`WRK-018`)

### Decisions

- **DEC-022 — Unify `gesso.show(app)` (`--stdio`) and `gesso_watch --worker <script.py>` over a zero-dep NDJSON (`protocol: 2`) stdio transport with a bounded coalescing `InboundQueue`, single-source SDF Controls dock, and live GPU resource key remapping**
  - **Why:** Driving `gesso_watch --stdio` directly from `gesso.show(app)` over stdin/stdout pipes keeps user Python state, datasets, closures, and callbacks alive in-process with zero pickling, zero sockets, and zero new Rust or Python dependencies, while `gesso_watch --worker <script.py>` reuses the exact same `NotebookHook` over `python3 -u -m gesso._worker` (and auto-detects `Notebook` scripts while preserving 100% backwards compatibility with one-way `def build():` scripts). A dedicated background reader thread feeding a bounded `InboundQueue` (capacity `128`, coalescing stale `SceneUpdate` frames while preserving `UpdateImage`/`UpdateShader`/`Close`) prevents Wayland UI stalls under fast Python pushes. Extending `CanvasHook` with small default no-op callbacks (`on_gpu_sync`, `on_pointer_release`, `on_card_transformed`, `on_code_edited`, `on_canvas_click`, `take_camera_request`, `should_close`, `background_color`, `on_close`) lets `NotebookHook` upload base64 RGBA textures and hot-swap WGSL shaders directly onto `GessoPipeline` (remapping Python numeric keys to real `ImageId`/`ShaderId`s) and renders `Slider`/`Toggle`/`Button`/`TextInput`/`Label` controls in the single `wgpu::RenderPass` with zero overlap against HUD and minimap.
  - **Rejected:** Embedding `CPython` via `PyO3` inside `gesso-window` (Python 3.14 ABI coupling and crash coupling with user scripts), HTTP/WebSocket local servers (extra port/auth surface and external crate overhead), or re-rendering automatically on unhandled `shader_error` events (causes an infinite error ping-pong loop when WGSL fails validation).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **65/65 Rust tests passed, 0 warnings** (`18` `gesso-core`, `3` `gesso-ffi`, `18` `gesso-layout`, `18` `gesso-taut`, `8` `gesso-window`).
- Verified all 4 worked examples from `specs/016-bidirectional-python-spatial-notebooks.md`: RFC 4648 base64 + NDJSON + bounded coalescing queue (`300` updates + preserved `UpdateImage`), Controls dock layout/quantization/hit-testing/non-overlap across `ui_scale in [1.0..=2.5]`, real OS-pipe bidirectional `python3 -u -m gesso._worker python/examples/interactive_wave_notebook.py` loopback (live slider `2.50 -> 8.00 Hz` updating Drape card metrics, 32x32 GPU heatmap texture, WGSL shader params, and vector waveform, plus `TextInput`, `code_edit` -> `shader_error` recovery, and `Reset` button), and headless golden renders on both Intel Arc Vulkan and Mesa `llvmpipe`.
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **11/11 Python tests passed** (including in-process `Notebook.serve_stdio`, persistent `_worker` subprocess with `reload_script` widget-value preservation, `interactive_wave_notebook.py --export-dir` PNG+SVG export, and AST zero-third-party-import verification).
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected rendered `interactive_notebook_initial` and `interactive_notebook_8hz` PNGs.

### Kaizen

- **Learned:** Deduplicating unchanged `set_image` / `set_shader` payloads in `python/gesso/notebook.py` AND preserving compiled live `ShaderId`s across matching card IDs via `CanvasCard::preserve_compiled_shader_from` in `crates/gesso-window/src/watch.rs` eliminates both redundant GPU WGSL recompilations during slider scrubs and blank banner flashes on `scene_update`.
- **Mistakes & mechanism:** First-pass visual inspection of the rendered `interactive_notebook_8hz` PNG caught three real issues immediately: `apply_doc_preserving_geometry` wiped `wgsl::harmonic`'s compiled `ShaderId` on `scene_update` (causing a blank banner), `field::harmonic-1`'s `live` badge wrapped at `370 px` width, and the long `NOTEBOOK ...` HUD suffix clipped on the right edge. Additionally, real loopback testing caught a subtle `shader_error -> render -> update_shader` loop hazard when no `shader_error` handler is registered. Mechanism: added `CanvasCard::preserve_compiled_shader_from`, suppressed auto-re-render on unhandled `shader_error`, widened `sim_card` to `405 px`, shortened `hud_suffix`, and re-verified both rendered PNGs visually.
- **Next:** Ready to commit `WRK-018` (and optionally try `python3 python/examples/interactive_wave_notebook.py` interactively on Wayland), then pull `WRK-019` (canvas-scale spatial editing: multi-select, card grouping/frames, snap guides & live-code selection/undo) with `SPEC-017`.

## 2026-12-04 — Canvas-Scale Spatial Editing & Live-Code Selection / Undo (`WRK-019`)

### Decisions

- **DEC-023 — Keep multi-select, labeled `CardGroup` frames, deterministic `f64` snap alignment, and Unicode-safe `CodeSelection` + 128-step `CodeHistory` inside headless `gesso-layout`, anchored by unsnapped drag origins in `gesso-window`**
  - **Why:** Housing `CardGroup` (`crates/gesso-layout/src/edit.rs`), `compute_snap_for_rect`, marquee intersection, `CodeSelection`, and `CodeHistory` (`crates/gesso-layout/src/code.rs`) inside `gesso-layout` makes every spatial selection, grouping, snapping, text-selection, and undo/redo invariant 100% headlessly testable without a display server while rendering everything in `GessoPipeline`'s single `wgpu::RenderPass` (group frames behind edges/cards; multi-selection bounds, dashed snap guides, and marquee on top). Accumulating drags in `gesso-window` from immutable `(start_world, start_rects)` anchors and applying per-frame snap offsets prevents cumulative snap-drift and makes releasing from snap lines effortless (with `Alt` bypassing snap). Grouping `edit_insert_str` into a single `CodeHistory` snapshot ensures pasting multi-line WGSL snippets undoes atomically in one `Ctrl+Z` and marks `shader_dirty = true` for immediate GPU recompile. Keeping `SpatialWorkspace::selected_card` synced with `selected_cards` and making `"groups"` optional in `WorkspaceLayoutSnapshot` preserves 100% backwards compatibility with existing callers and v1 layout JSON files.
  - **Rejected:** Putting snap math or undo state inside `gesso-window` (untestable headlessly), mutating incremental drag deltas with snap offsets (causes cards to stick permanently on snap lines), or pulling rope/text-buffer crates (unnecessary overhead for `Micro` card buffers and breaks zero-new-dependency `--offline` builds).

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **70/70 Rust tests passed, 0 warnings** (`18` `gesso-core`, `3` `gesso-ffi`, `23` `gesso-layout`, `18` `gesso-taut`, `8` `gesso-window`).
- Verified all 5 worked examples from `specs/017-canvas-spatial-editing-and-code-selection-undo.md`: multi-select (`Shift+Click`, marquee, additive marquee, `Ctrl+A`) + rigid bulk move; labeled `CardGroup` frames with header hit-testing, bulk group drag, ungroup, and JSON persistence round-trip (plus legacy v1 compatibility); deterministic `f64` edge + center snap solver (`8 px / zoom` threshold); Unicode-safe (`// αβγ`) multi-line code selection, clipboard replacement, and atomic undo/redo marking `shader_dirty`; and headless golden renders on both Intel Arc Vulkan and Mesa `llvmpipe`.
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **11/11 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected rendered `macro_groups` and `micro_editing_selection_and_snap` PNGs.

### Kaizen

- **Learned:** Anchoring the multi-selection `"N selected"` badge at the bottom-right corner of the dashed selection bounds (rather than top-left) avoids colliding with top-left `CardGroup` cluster headers when an entire group is selected at `Macro` zoom.
- **Mistakes & mechanism:** First-pass `emit_multi_selection_bounds` placed `"2 selected"` at top-left where it overlapped `"INGEST CLUSTER · 2 cards"` in the rendered `macro_groups` PNG (caught immediately on visual inspection). Mechanism: moved the count pill to bottom-right (`r.bottom() + 4.0 * inv_z`) and tuned Macro group pill sizing (`11.5 * inv_scale`, `0.64` width factor), then re-verified `macro_groups` visually.
- **Next:** Ready to commit `WRK-019` and pull `WRK-020` (1,000+ card scale: spatial grid index + SDF instancing, Python packaging & root README) as the final queued milestone with `SPEC-018`.

## 2026-12-04 — 1,000+ Card Scale (Hardware SDF Instancing & `SpatialGridIndex`), Python Packaging & Root README (`WRK-020`)

### Decisions

- **DEC-024 — Switch `BatchKind::Sdf` to hardware `wgpu::VertexStepMode::Instance` (80-byte `SdfInstance`), pair uniform `SpatialGridIndex` with ultra-dense overview LOD (`screen_w < 56 px`), and ship PEP 621 `python/pyproject.toml` + visual root `README.md`**
  - **Why:** Replacing 6 duplicated 72-byte `SdfVertex` structs (`432 bytes/shape`) with 1 compact 80-byte `SdfInstance` generated via `@builtin(vertex_index)` in `crates/gesso-core/src/shaders/sdf_shape.wgsl` cuts SDF GPU upload bandwidth by `5.4x` and CPU vertex writes by `6x` while remaining pixel-identical and zero-bind-group inside Gesso's single `wgpu::RenderPass`. Pairing `SpatialGridIndex` (`crates/gesso-layout/src/spatial.rs`, `512` world-unit cells) with `solve_visible`/`emit_visible` skips `99%+` of off-screen `drape-core` solves on 1,000-card canvases, and switching ultra-dense overview cards (`screen_w < 56 px`) to an unclipped 3-instance SDF LOD (`CanvasCard::emit_compact_lod`) merges all 1,000 visible cards into a single instanced GPU draw batch (`7.31 ms/frame` on Intel Arc Vulkan, `15.28 ms/frame` even on CPU `llvmpipe`). Shipping zero-dep PEP 621 `python/pyproject.toml` (`gesso-watch = "gesso.live:main"`) and root `README.md` with rendered visuals in `assets/showcase/` makes Gesso directly installable and discoverable.
  - **Rejected:** Pull-based quadtree/R-tree external crates (unnecessary dependency weight vs. a 130-line uniform hash grid with adaptive occupied-bucket iteration), omitting Macro overview instancing (1,000 per-card `PushClip` scissor switches break instanced batch coalescing), or shipping synthetic mockups in `README.md` instead of real Gesso headless Vulkan renders.

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut && cargo test --workspace --offline --release`: **73/73 Rust tests passed, 0 warnings** (`19` `gesso-core`, `3` `gesso-ffi`, `25` `gesso-layout`, `18` `gesso-taut`, `8` `gesso-window`).
- Verified all 4 worked examples from `specs/018-scale-instancing-packaging-and-readme.md`: 500-shape hardware SDF instancing merging into 1 batch on Auto + `llvmpipe`; `SpatialGridIndex` 100% parity across 200 point probes and 20 rect queries on 1,000 cards; 1,000-card `1280x720` benchmark (`Intel Arc`: **`7.31 ms/frame`** Macro 1,000 cards / **`7.23 ms/frame`** Micro 9 visible solved in `0.99 ms`; `llvmpipe`: `15.28 ms/frame` / `16.44 ms/frame`); and `python/pyproject.toml` validation via stdlib `tomllib`.
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **12/12 Python tests passed**.
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected rendered `thousand_cards_macro` and `thousand_cards_micro` PNGs plus all 3 generated `assets/showcase/` visuals.

### Kaizen

- **Learned:** Running a real 1,000-card benchmark with 250-card `CardGroup` clusters immediately uncovered an `O(groups * cards * group_size)` linear string-search bottleneck inside `CardGroup::compute_bounds` (`17.92 ms/frame` on just 9 visible Micro cards!). Switching `CardGroup::compute_bounds_and_count` to a `HashSet<&str>` lookup and reusing precomputed bounds via `emit_with_bounds` dropped Micro frame time from `17.92 ms` straight down to **`7.23 ms`**.
- **Mistakes & mechanism:** First-pass `CardGroup::compute_bounds` scanned `self.card_ids.iter().any(...)` linearly inside a `for c in cards` loop and was invoked three times per group per frame in `emit_visible`. Mechanism: replaced with a single `O(N)` `compute_bounds_and_count` pass using `HashSet<&str>` + `emit_with_bounds`, enforced permanently by `spec018_example_3_thousand_card_60fps_benchmark_and_golden`'s strict `< 16.6 ms` hardware gate.
- **Next:** All 20 milestones (`WRK-001` through `WRK-020`) are complete and verified. Ready to commit `WRK-020` and push `main` if desired!

## 2026-12-04 — Standalone Readiness, Bold/Unicode Typography & Port-to-Port Wire Authoring (`WRK-021`)

### Decisions

- **DEC-025 — Add bundled `LiberationSans-Bold`/`LiberationMono-Bold` + automatic per-glyph `DejaVuSans` fallback in `TextEngine`, wire interactive `OutputPort -> InputPort` Bezier authoring through `SpatialWorkspace`/`CanvasHook`/`NotebookHook`, and align `v0.2.0` standalone lookup & docs**
  - **Why:** Embedding `LiberationSans-Bold.ttf`, `LiberationMono-Bold.ttf`, and `DejaVuSans.ttf` (`assets/fonts/`) lets `TextEngine::resolve_slot` fall back per character whenever the primary Liberation font lacks a glyph (`lookup_glyph_index(ch) == 0`), eliminating `.notdef` tofu boxes for arrows (`→`, `←`), checkmarks (`✓`), warnings (`⚠`), Greek, and math symbols (`∑`, `≈`, `≤`, `≥`, `×`) while keeping exact Liberation ASCII metrics and zero new crates. Upgrading `CanvasCard` titles to `SansBold` and KPI values to `MonoBold` sharpens visual hierarchy at a glance. Exposing `CardHitZone::{InputPort, OutputPort}`, `WirePreview`, `SpatialWorkspace::connect_or_toggle_edge`, optional `"edges"` persistence in `WorkspaceLayoutSnapshot` (100% backwards-compatible with v1 JSON), and `CanvasHook::on_edge_changed` -> NDJSON `edge_add`/`edge_remove` turns static edges into direct spatial graph authoring across Rust and Python notebooks inside the single `wgpu::RenderPass`. Aligning root `Cargo.toml` to `0.2.0`, adding package-local and `PATH` resolution in `python/gesso/native.py` and `python/gesso/live.py`, verifying zero-warning `cargo doc --workspace --no-deps --offline`, and documenting standalone `drape` setup + `pip install -e ./python` in `README.md` prepares Gesso cleanly for real-world dogfooding.
  - **Rejected:** Replacing Liberation entirely with DejaVuSans (changes existing ASCII glyph advance widths and breaks `CodeCursor`'s exact `LiberationMono` column geometry), adding external fontconfig/system-font discovery crates (breaks deterministic headless offline parity), or inventing a separate modal dialog to connect cards instead of direct port-to-port Bezier dragging.

### Verification Summary

- `WAYLAND_DISPLAY="" DISPLAY="" cargo build --release --offline -p gesso-ffi -p gesso-window -p gesso-taut`: **0 warnings (`v0.2.0`)**.
- `cargo doc --workspace --no-deps --offline`: **0 warnings** across all 5 crates.
- `WAYLAND_DISPLAY="" DISPLAY="" cargo test --workspace --offline --release`: **76/76 Rust tests passed, 0 warnings** (`20` `gesso-core`, `3` `gesso-ffi`, `27` `gesso-layout`, `18` `gesso-taut`, `8` `gesso-window`), covering all 4 worked examples from `specs/019-standalone-polish-typography-and-wire-authoring.md` on both Intel Arc Vulkan (`Auto`) and Mesa `llvmpipe` (`SoftwareFallback`).
- `WAYLAND_DISPLAY="" DISPLAY="" python3 -m unittest discover -s python/tests -v`: **13/13 Python tests passed** (including `bold=True` GPU PNG + SVG `font-weight="bold"`, `edge_add`/`edge_remove` notebook dispatch, and zero-third-party-import AST verification).
- `python3 tools/gate.py`: **8/8 gates passed**.
- Visually inspected rendered `wire_authoring_and_typography` PNG: bold card headers and mono KPI values, crisp `→`, `←`, `✓`, `⚠`, `∑`, `≈`, `≤`, `αβγ`, `×` glyphs with zero tofu, visible input/output port sockets, and glowing emerald snapped Bezier wire preview.

### Kaizen

- **Learned:** Per-glyph fallback via `fontdue::Font::lookup_glyph_index(ch) == 0` into a bundled `DejaVuSans` slot solves Unicode symbol coverage across both `measure_text` and `layout_screen_glyphs` in ~15 lines of code without perturbing existing ASCII layout metrics or glyph-atlas eviction.
- **Mistakes & mechanism:** Backticked hypothetical `_lib` and `_bin` directory names with trailing slashes in `specs/019-standalone-polish-typography-and-wire-authoring.md` triggered `tools/gate.py`'s `path_references` check (same pattern noted earlier). Mechanism: removed trailing slashes from non-existent placeholder directory names in spec prose and verified `8/8` green gates.
- **Next:** Ready to commit `WRK-021` (`v0.2.0` standalone polish), then pause feature work for Henri's real-world dogfooding sprint.
