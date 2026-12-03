# Defect Ledger (`FIXME.md`)

> Rules enforced by `tools/gate.py`: every defect gets a unique `BUG-NNN` heading (`### BUG-NNN — Short title`) **before** fixing it, with `- **Status:** open | fixed | wontfix` and `- **Symptom:** ...`. Marking a defect `fixed` requires non-empty, non-TBD `- **Root cause:**` and `- **Verification:**` fields.

### BUG-002 — 110% CPU usage and loud laptop fans in `gesso_demo`
- **Status:** fixed
- **Symptom:** Running `cargo run --release -p gesso-window --bin gesso_demo` pins CPU usage at ~110% even when idle with no mouse or keyboard input.
- **Root cause:** `crates/gesso-window/src/lib.rs` combined three uncapped hot-loop settings: (1) `ControlFlow::Poll` with unconditional `window.request_redraw()` in `about_to_wait()`, spinning the event loop continuously; (2) `PresentMode::Mailbox` allowing uncapped 1000+ FPS presentation; and (3) re-running `DrapeLayoutEngine` on every idle frame even when card sizes and camera zoom had not changed.
- **Verification:** Switched `gesso-window` to VSync `PresentMode::Fifo`, paced idle redraws to 30 Hz via `ControlFlow::WaitUntil` (with `Space` pausing animation to 0% idle `ControlFlow::Wait`), cached `drape-core` layouts via `SpatialWorkspace::emit_cached` (`layout_dirty` flag), added `bug_002_no_busy_poll_or_uncapped_mailbox` guard test in `crates/gesso-window/src/lib.rs`, and verified `cargo test --workspace --offline` + `cargo build --release --offline -p gesso-window --bin gesso_demo`.

### BUG-001 — Segmentation fault on shutdown in `gesso_demo` on Wayland
- **Status:** fixed
- **Symptom:** Exiting `cargo run --release -p gesso-window --bin gesso_demo` (via `Esc` or window close) crashes with `Segmentation fault (core dumped)` instead of exiting cleanly.
- **Root cause:** Two Wayland/Vulkan teardown order defects in `crates/gesso-window/src/lib.rs`: (1) `GpuSurfaceState` declared `window: Arc<Window>` before `surface: wgpu::Surface<'static>`, so Rust dropped `window` (destroying `wl_surface`) before `vkDestroySurfaceKHR` ran; (2) `InteractiveCanvasApp` did not release `self.gpu = None` before `winit`'s `EventLoop` disconnected `wl_display` in `exiting()`.
- **Verification:** Reordered `GpuSurfaceState` fields so `pipeline`, `surface`, `queue`, and `device` drop strictly before `window` (with `device.poll(Maintain::Wait)` in `Drop`), cleared `self.gpu = None` on `CloseRequested`/`Esc` and inside `ApplicationHandler::exiting()`, added a `bug_001_surface_drops_before_window` guard test in `crates/gesso-window/src/lib.rs`, and verified clean `cargo test --workspace --offline` + `cargo build --release -p gesso-window --bin gesso_demo`.
