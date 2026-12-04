# Gesso — Agent Entry Map

> Cold-start rule: read `AGENTS.md`, `WORK.md`, `FIXME.md`, and the latest entry in `JOURNAL.md` before changing anything. Keep this file `<= 80` lines (enforced by `tools/gate.py`). All repo docs and code are in English.

## Map

- `docs/charter.md` — Purpose, unified pipeline thesis, `drape` + `taut` integration, roadmap, and metric blind spots.
- `docs/gates.md` — Every mechanical gate, its enforced rule, and what it cannot see.
- `docs/origin.fi.md` — Original Finnish seed note (archived verbatim; do not edit).
- `WORK.md` — WIP-1 work queue (`Now` <= 1 `WRK-NNN` card; every active card has `Because:`, `Postcondition:`, and `Spec:`).
- `FIXME.md` — Numbered defect ledger (`BUG-NNN` assigned before any fix; `fixed` requires `Root cause:` and `Verification:`).
- `JOURNAL.md` — Decision log (`DEC-NNN` with `Why:` + `Rejected:`) and 3-question Kaizen per session.
- `specs/` — Spec-before-code contracts (`specs/001-architecture-and-headless-spike.md` through `specs/019-standalone-polish-typography-and-wire-authoring.md`).
- `crates/` — Rust workspace (`crates/gesso-core/`, `crates/gesso-layout/`, `crates/gesso-window/`, `crates/gesso-ffi/`, `crates/gesso-taut/`).
- `python/` — Zero-dep Python `ctypes` bindings (`python/gesso/`), curated examples (`python/examples/`), and headless tests (`python/tests/`).
- `assets/` — Bundled `assets/drape_phase3b.drap` weights (optional; falls back to heuristic) and deterministic `assets/fonts/` (Liberation Sans/Mono Regular/Bold + DejaVuSans symbol fallback).
- `tools/gate.py` — Sub-second, stdlib-only, repo-file-only structural & boundary gate (`.githooks/pre-commit`).

## Commands

```bash
# 1. Run all structural & architecture gates (< 1s) and print blind spots
python3 tools/gate.py && python3 tools/gate.py --explain

# 2. Run headless Rust + Python parity tests (works with WAYLAND_DISPLAY="" DISPLAY="")
cargo build --release --offline -p gesso-ffi && cargo test --workspace --offline && python3 -m unittest discover -s python/tests -v

# 3. Launch Taut spatial UI (--demo offline or --sock <taut.sock> live) or basic canvas demo
cargo run --release -p gesso-taut --bin gesso_taut -- --demo
```

## Architectural Invariants

1. **One unified graphics pipeline**: vector shapes, text, graphs/diagrams, live code, and custom shaders execute in a single scene representation and GPU pipeline (no separate ad-hoc CPU/HTML rendering paths).
2. **Headless-first**: the core renderer crate never imports windowing or OS event loops (`winit`, `glutin`, `glfw`, `sdl2`); every visual feature is testable without a display via offscreen RGBA/PNG readback.
3. **Layout belongs to Drape**: Gesso primes and draws the infinite canvas; `drape-core` computes inner card layout (`< 0.5 ms` CPU) as cards resize or cross semantic zoom tiers.
4. **Precision on an infinite canvas**: world coordinates live in `f64` and are converted camera-relative to `f32` before GPU upload to prevent float jitter at large pan offsets or deep zoom.

## Working Contract

1. **WIP = 1**: keep at most one `WRK-NNN` card in `## Now` in `WORK.md`.
2. **Spec before code**: non-trivial math, shader/pipeline designs, or protocol bridges get a `specs/NNN-*.md` contract with exact worked examples before implementation.
3. **Number bugs first**: open a `BUG-NNN` entry in `FIXME.md` before fixing any defect.
4. **Close every session in `JOURNAL.md`**: log settled `DEC-NNN` decisions and answer `Learned:`, `Mistakes & mechanism:`, and `Next:`.

## Traps

- **Host environment (verified 2026-12-03)**: Linux x86_64, `rustc 1.97.1`, `Python 3.14.4`, `uv 0.13.7`, Wayland (`wayland-0`), Intel Arc GPU (`/dev/dri/renderD128`, `libvulkan_intel.so`), and Mesa Lavapipe software Vulkan (`libvulkan_lvp.so`) for headless testing.
- **Python 3.14 ABI caution**: the host runs Python `3.14.4`; verify `PyO3` / `abi3` compatibility vs. a panic-safe `cdylib` C ABI (`ctypes`) before committing to a Python binding mechanism.
- **Global git SSH signing**: host git config enables `commit.gpgsign=true` (`~/.ssh/id_ed25519.pub`); keep `.githooks/pre-commit` active via `core.hooksPath = .githooks`.
- **Green gates != visual truth**: `tools/gate.py` only inspects repository files, never rendered pixels or GPU driver behavior. Always check declared blind spots in `docs/gates.md` and `docs/charter.md`.
- **Headless Vulkan stderr noise when `XDG_RUNTIME_DIR` is unset**: Mesa Vulkan WSI prints `XDG_RUNTIME_DIR is invalid or not set` during adapter enumeration even when `compatible_surface: None`; harmless and offscreen rendering succeeds on both Intel Arc and `llvmpipe`.
- **Wayland/Vulkan `winit` shutdown drop order (`BUG-001`)**: in `crates/gesso-window/`, `wgpu::Surface` MUST drop strictly before `Arc<Window>` (declare `window` last) AND `self.gpu = None` must run inside `ApplicationHandler::exiting()` before `winit` closes `wl_display`, or shutdown segfaults in `vkDestroySurfaceKHR`.
- **No busy-loop `ControlFlow::Poll` or uncapped `PresentMode::Mailbox` (`BUG-002`)**: always use VSync `PresentMode::Fifo`, paced `ControlFlow::WaitUntil`/`Wait`, and cached `drape` layouts (`emit_cached`) when idle, or laptop CPU pins at 110%.
