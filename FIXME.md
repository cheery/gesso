# Defect Ledger (`FIXME.md`)

> Rules enforced by `tools/gate.py`: every defect gets a unique `BUG-NNN` heading (`### BUG-NNN — Short title`) **before** fixing it, with `- **Status:** open | fixed | wontfix` and `- **Symptom:** ...`. Marking a defect `fixed` requires non-empty, non-TBD `- **Root cause:**` and `- **Verification:**` fields.

### BUG-001 — Segmentation fault on shutdown in `gesso_demo` on Wayland
- **Status:** fixed
- **Symptom:** Exiting `cargo run --release -p gesso-window --bin gesso_demo` (via `Esc` or window close) crashes with `Segmentation fault (core dumped)` instead of exiting cleanly.
- **Root cause:** Two Wayland/Vulkan teardown order defects in `crates/gesso-window/src/lib.rs`: (1) `GpuSurfaceState` declared `window: Arc<Window>` before `surface: wgpu::Surface<'static>`, so Rust dropped `window` (destroying `wl_surface`) before `vkDestroySurfaceKHR` ran; (2) `InteractiveCanvasApp` did not release `self.gpu = None` before `winit`'s `EventLoop` disconnected `wl_display` in `exiting()`.
- **Verification:** Reordered `GpuSurfaceState` fields so `pipeline`, `surface`, `queue`, and `device` drop strictly before `window` (with `device.poll(Maintain::Wait)` in `Drop`), cleared `self.gpu = None` on `CloseRequested`/`Esc` and inside `ApplicationHandler::exiting()`, added a `bug_001_surface_drops_before_window` guard test in `crates/gesso-window/src/lib.rs`, and verified clean `cargo test --workspace --offline` + `cargo build --release -p gesso-window --bin gesso_demo`.
