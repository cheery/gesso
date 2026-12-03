# SPEC-004: Panic-Safe C ABI (`gesso-ffi`) & Zero-Dependency Python `ctypes` API

- **Status:** verified

## Problem & Scope

`docs/charter.md` requires Gesso to be usable from **Python** as well as Rust for scripting, headless visual testing, and interactive prototyping. Per `DEC-004`, because the host runs **Python `3.14.4`**, Gesso exposes a panic-safe C ABI shared library (`crates/gesso-ffi/`, `crate-type = ["rlib", "cdylib"]`, header `crates/gesso-ffi/include/gesso.h`) wrapped by a zero-dependency pure-Python `ctypes` package (`python/gesso/`).

This design gives three advantages over `PyO3`:
1. Zero Python-version or `abi3` coupling (runs identically on Python 3.11–3.14+ with zero wheel compilation).
2. Zero extra Rust crates (links `gesso-core` + `gesso-layout` directly offline).
3. Direct usability from C, C++, Zig, or any FFI-capable host language.

### C ABI & Safety Contract

- **Opaque handles**: `GessoRenderer`, `GessoScene`, `GessoWorkspace` — owned by Rust, created/destroyed via paired `*_create` / `*_destroy` functions.
- **No panics across `extern "C"`**: every exported symbol wraps execution in `std::panic::catch_unwind`; errors return a non-zero `i32` status (`0 = GESSO_OK`, `1 = GESSO_ERR_NULL`, `2 = GESSO_ERR_INVALID_ARG`, `3 = GESSO_ERR_RUNTIME`, `4 = GESSO_ERR_BUFFER_TOO_SMALL`, `5 = GESSO_ERR_PANIC`) and record a UTF-8 diagnostic readable via `gesso_last_error()`.
- **Packed colors**: `u32` `0xRRGGBBAA` avoids struct layout ambiguity across FFI boundaries.
- **Owned byte buffers**: `gesso_renderer_render_png` allocates a Rust byte buffer returned via `(out_ptr, out_len)` and freed strictly via `gesso_bytes_free(ptr, len)`. `gesso_renderer_render_rgba` writes directly into a caller-owned buffer of size `>= width * height * 4`.
- **Headless guarantee**: `gesso-ffi` depends only on `gesso-core` and `gesso-layout` (never `gesso-window` / `winit`), so Python headless rendering works with `WAYLAND_DISPLAY="" DISPLAY=""`.

## Invariants & Worked Examples

All worked examples below become automated Rust + Python tests in `WRK-005`.

### Example 1 — Byte-Exact Rust-vs-Python Headless Pixel Parity

Construct the exact same `256 x 192` scene (background `#12161E`, rounded SDF card `#1E293B` with `#38BDF8` border, cubic Bezier `#F59E0B` edge, monospace `"GESSO PY"` text, clipped `#EF4444` bar, and custom WGSL gradient shader `vec4(uv.x, uv.y, u.params.x, 1.0)`) via native Rust `HeadlessRenderer` and via Python `gesso.Renderer`:

- Every pixel assertion (`rounded corner`, `border`, `bezier midpoint`, `clipped bar`, `shader uv (0.25, 0.25)` and `(0.75, 0.75)`) passes in Python.
- Comparing the raw RGBA buffers produced by Rust FFI (`gesso_ffi`) and Python `ctypes` on the same adapter yields **0 bytes of difference** (`max_channel_diff == 0`).

### Example 2 — Panic-Safe Error Propagation Across FFI

- Calling `renderer.register_shader("fn bad() {}")` from Python raises `GessoError` containing a non-empty message (zero segfaults or aborts).
- Calling `gesso_renderer_render_rgba` with a null pointer or undersized output buffer returns `GESSO_ERR_NULL` (`1`) or `GESSO_ERR_BUFFER_TOO_SMALL` (`4`) and sets `gesso_last_error()`.

### Example 3 — Python Drape Semantic-Zoom Multi-Card Workspace (`Macro` / `Meso` / `Micro`)

From Python, build a 2-card `gesso.Workspace` backed by `assets/drape_phase3b.drap` (with badges, KPI metrics, live code lines, animated WGSL status shader, and a Bezier pull edge) and render across three zoom levels (`0.35`, `0.85`, `1.55`):

- `workspace.card_tier(0)` transitions cleanly through `"macro" -> "meso" -> "micro"`.
- `solve_us` reported back to Python stays `< 1000.0 us` (`< 1.0 ms`) in release mode.
- Each zoom level outputs a valid PNG (`\x89PNG\r\n\x1a\n...`) with strictly growing non-background coverage.

## Blind Spots

- **Thread safety of `gesso_last_error()`**: `gesso_last_error()` uses a `thread_local!` `CString`, so concurrent threads do not clobber each other's error text, but the returned pointer is only valid until the next FFI call on the *same* thread (Python wrapper copies it immediately).
- **No zero-copy NumPy/buffer-protocol view**: Phase 3 copies RGBA/PNG bytes into standard Python `bytes` objects to stay zero-dependency; high-throughput 60 FPS Python frame streaming may later benefit from `memoryview` / `ctypes` buffer reuse.
- **No live interactive window API from Python**: `gesso-ffi` intentionally exposes headless rendering and layout solving (no `winit` event loop on Python's main thread), keeping Python usage safe for scripts, notebooks, and CI servers.
