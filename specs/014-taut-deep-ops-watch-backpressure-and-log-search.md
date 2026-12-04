# SPEC-014: Taut Deep Operations (`CALL`/`REACT`/`STEP` Drawer, `WATCH` Backpressure & `Micro` Log Search)

- **Status:** verified

## Problem & Scope

`docs/charter.md` flags `WATCH` event-storm race conditions (unbounded channels and unthrottled full-snapshot refreshes on the UI thread) as an open blind spot, and daily-driver Taut supervision benefits from invoking live `CALL`, `REACT`, and `STEP` RPCs plus filtering node `Micro` log panes directly from the spatial canvas:

1. **Bounded Coalescing `WATCH` Queue & Refresh Backpressure (`crates/gesso-taut/src/watch_queue.rs`, `crates/gesso-taut/src/client.rs`, `crates/gesso-taut/src/app.rs`)**:
   - Replace the unbounded `mpsc::channel()` in `TautCanvasHook::live_with_canvas` with a bounded coalescing ring queue `WatchEventQueue` (default capacity `256` events).
   - Under event storms, the background `WATCH` thread never blocks and never allocates beyond `capacity`, dropping the oldest queued events while tracking `total_received`, `total_dropped`, `high_water_mark`, and a single coalesced `needs_refresh` flag.
   - The UI thread drains at most `MAX_DRAIN_PER_TICK` (`64`) newest events per frame and rate-limits live `fetch_snapshot` refreshes to `MIN_LIVE_REFRESH_INTERVAL` (`200 ms`, `<= 5 Hz`), preventing UI stalls even during 10,000+ event bursts.
2. **Interactive `CALL`/`REACT`/`STEP` Operations Drawer (`crates/gesso-taut/src/overlay.rs`, `crates/gesso-taut/src/app.rs`, `crates/gesso-taut/src/client.rs`, `crates/gesso-window/src/lib.rs`)**:
   - Add `ActiveDrawer::Ops` (opened via toolbar `Ops` button or hotkey `O`) in the mutually-exclusive drawer slot so zero panels overlap across `ui_scale in [1.0, 2.5]`.
   - Support switching between `CALL <node>`, `REACT <spec>`, `STEP <node> commit=true`, and `STEP <node> commit=false` (dry run), editing the inline payload text (via `CanvasHook` keyboard focus callbacks in `gesso-window`), cycling node-aware presets, executing the RPC live over `AF_UNIX` `SOCK_SEQPACKET` (or deterministically in `--demo`), and displaying the reply inside the drawer.
3. **Live Substring & Severity Filtering in `Micro` Log Panes (`crates/gesso-taut/src/mapper.rs`, `crates/gesso-taut/src/overlay.rs`, `crates/gesso-taut/src/app.rs`)**:
   - Add `LogSeverityFilter` (`All`, `WarnPlus`, `ErrorOnly`) and `LogFilter { query, severity }` applied across node `Micro` log panes (with syntax-highlighted `CodeLanguage::Log` rendering from `WRK-014`).
   - Expose toolbar severity cycling (`Log:All` / `Log:Warn+` / `Log:Err`, hotkey `L`) and an inline substring search input inside the `Ops` drawer (or hotkey `G` to focus log filter query) with clear `(matched/total)` header counts.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `crates/gesso-taut`.

### Example 1 — Bounded `WatchEventQueue` & 10,000-Event Kernel `SOCK_SEQPACKET` Storm Stress Test

1. **Unit queue invariants** (`capacity = 64`):
   - Pushing 2,000 synthetic `TautEvent`s (`seq = 1..=2000`) into `WatchEventQueue::new(64)` never exceeds `len <= 64`, records `total_received == 2000`, `total_dropped == 1936`, and retains the newest 64 events (`seq = 1937..=2000`) in exact monotonic order.
   - `drain_batch(32)` returns the newest 32 events (`1969..=2000`) with `needs_refresh == true`, `total_dropped == 1968` (`1936` dropped on push + `32` coalesced on drain, preserving `total_dropped + delivered == total_received`), and empties the queue in `O(1)` time.
2. **Real kernel `AF_UNIX` `SOCK_SEQPACKET` storm loopback**:
   - A mock Taut server pushes 2,500 rapid `WATCH` event packets back-to-back over a real kernel `SOCK_SEQPACKET` socket.
   - `TautSocketClient::spawn_watch_bounded(128)` ingests the burst without blocking or dropping the connection, `high_water_mark <= 128`, `total_received == 2500`, and `TautCanvasHook::on_tick` drains cleanly in `< 5 ms` with refresh coalescing (`refresh_count <= 2` across the entire 2,500-event storm).

### Example 2 — Live `AF_UNIX` Loopback & Offline `CALL` / `REACT` / `STEP` RPC Execution

1. Over real kernel `AF_UNIX` `SOCK_SEQPACKET` loopback:
   - `client.call_node("source", "ping")` sends `CALL source\nping` and returns the daemon reply.
   - `client.react("0,0 until=10 source.x=42")` sends `REACT 0,0 until=10 source.x=42` and returns the wave summary.
   - `client.step_node("left", "migrate", true)` and `step_node("left", "dry", false)` send `STEP left commit=true\nmigrate` and `STEP left commit=false\ndry`.
2. In `TautCanvasHook::offline_demo()`, opening `ActiveDrawer::Ops` and executing `Call`, `React`, `StepCommit`, and `StepDryRun` updates `ops_last_reply`, appends new `WATCH` events, and preserves zero button/panel overlap across `ui_scale in [1.0, 1.5, 2.0, 2.5]`.

### Example 3 — `Micro` Log Substring & Severity Filtering

Given a node with 6 log lines covering `INFO`, `OK`, `WARN`, and `ERROR` entries:
- `LogFilter { query: "", severity: All }` returns all 6 lines unchanged.
- `LogFilter { query: "", severity: WarnPlus }` returns only `WARN` and `ERROR` lines.
- `LogFilter { query: "", severity: ErrorOnly }` returns only `ERROR` lines.
- `LogFilter { query: "lease", severity: ErrorOnly }` matches case-insensitively (`"ERROR lease_denied"`), and a non-matching query returns an explicit `(0/6 matching lines)` diagnostic without crashing or violating `drape-core` invariants.

### Example 4 — Headless Golden Render of `Ops` Drawer & Filtered `Micro` Log Panes

Render `gesso_taut` headlessly at `1280 x 720` on both `AdapterPreference::Auto` (Intel Arc Vulkan) and `AdapterPreference::SoftwareFallback` (`llvmpipe`) with `ActiveDrawer::Ops` open (showing `CALL`/`REACT`/`STEP` controls + live reply + active log filter) and `Micro` zoom showing filtered syntax-highlighted log lines:
- Verify zero `drape-core` violations, zero overlay button collisions, non-empty Ops drawer pixels, and visually inspect the dumped PNG.

## Blind Spots

- **Loopback storm test runs on localhost `AF_UNIX` without kernel socket buffer exhaustion tuning**: Real remote/slow-reader stalls still depend on Linux `SO_RCVBUF` sizing, though the non-blocking background `WATCH` reader thread drains kernel packets immediately into the bounded userspace ring queue so the kernel socket buffer does not back up while the UI renders.
- **Single-line inline Ops payload input**: The Ops drawer input focuses on fast single-line commands and reactor specs (`CALL`, `REACT`, `STEP`); multi-line script payloads can still be sent via `taut` CLI or MCP tools.
- **Severity detection is lexical**: `LogSeverityFilter` classifies lines via standard severity tokens (`ERROR`/`ERR`/`FATAL`/`FAULT`/`ANDON`/`DENIED`/`FAIL`, `WARN`/`WARNING`/`RETRY`), matching Taut's plain-text log convention rather than a structured JSON log schema.
