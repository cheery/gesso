# SPEC-005: Flagship Spatial UI for Taut Canvas Supervisor (`gesso-taut`)

- **Status:** verified

## Problem & Scope

Gesso's flagship end-to-end validation (`docs/charter.md`) is a **spatial Canvas UI for `/home/henri/taut`** — a Lean Linux Canvas Supervisor exposing an owner-only `AF_UNIX` `SOCK_SEQPACKET` control plane (`STATUS`, `GRAPH`, `INSPECT`, `LOGS`, `WATCH`, `REVIEWS`, `ANDON`, `FAULTS`, plus human governance mutations `PIN`, `UNPIN`, `APPROVE`, `REJECT`, `ANDON_PULL`, `ANDON_CLEAR`).

`crates/gesso-taut/` connects all four prior Gesso phases into one real systems application:
1. **Protocol parser & `AF_UNIX` `SOCK_SEQPACKET` client** (`crates/gesso-taut/src/protocol.rs`, `crates/gesso-taut/src/client.rs`): parses Taut's `\n\n`-separated `key: value` cards and speaks native Linux `SOCK_SEQPACKET` (zero extra network crates; uses `libc` already in `Cargo.lock`), including a non-polling background `WATCH` thread delivering live `SupervisorEvent` packets over a channel.
2. **Topological Canvas mapper** (`crates/gesso-taut/src/mapper.rs`): projects Taut's `GRAPH` levels (`0, 1, 2...`), `STATUS` telemetry (`cpu_usage_usec`, `memory_current`, `leases`, `tx`), `LOGS` streams, and active vs. declared `pulls` into a `gesso-layout` `SpatialWorkspace` whose cards reflow dynamically via `drape-core` across `Macro`/`Meso`/`Micro` semantic zoom tiers while preserving user-dragged card positions across refreshes.
3. **Unified governance overlays & active pull pulses** (`crates/gesso-taut/src/overlay.rs`): draws animated cubic Bezier pulse dots (`eval_cubic`) along active pull edges, a bottom-right Kanban `REVIEWS` card (`[A] Approve` / `[X] Reject`), a bottom-left live `WATCH` event ticker, and a full-width red `ANDON HALTED` banner (`[!] ANDON_CLEAR`) — all inside Gesso's single `wgpu::RenderPass`.
4. **Live daemon mode + deterministic offline fixture/replay mode** (`crates/gesso-taut/src/bin/gesso_taut.rs`): connects to a live Taut daemon (`--sock <path>` or `$TAUT_SOCK` or `$XDG_RUNTIME_DIR/taut.sock`), or runs in deterministic `--demo` / offline fixture mode so both human exploration and headless CI tests work without requiring a running `systemd --user` daemon.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `gesso-taut`.

### Example 1 — Taut Plain-Text Card Parsing (`STATUS`, `GRAPH`, `REVIEWS`, `ANDON`, `LOGS`)

Given authentic Taut `STATUS`, `GRAPH`, `REVIEWS`, `ANDON`, and `LOGS` plain-text multi-card responses (matching Taut's `format_*_cards` contract):

- `parse_status` extracts `backend`, `andon` status, `wip` string, `faults`, `pending_reviews`, and every node's `state`, `pid`, `pinned`, `leases`, `memory_current`, `cpu_usage_usec`, and `tx`.
- `parse_graph` extracts topological `level`, `gc_root`, `gc_reachable`, `declared_pulls`, and `active_pulls` (ignoring `"none"`).
- `parse_reviews` extracts every review's `review_id`, `status`, `kind`, `source`, `summary`, and `risk_level`, counting pending items accurately.
- `parse_logs` separates the `node`/`lines` header card from raw stderr log lines cleanly.

### Example 2 — Real Linux `AF_UNIX` `SOCK_SEQPACKET` Loopback Integration

Bind a real temporary `AF_UNIX` `SOCK_SEQPACKET` server socket in `/tmp`, serve `STATUS`, `GRAPH`, `REVIEWS`, `ANDON`, `LOGS <node>`, `PIN <node>`, and a live `WATCH` event packet (`seq: 7`, `event: pull_granted`, `from: source`, `to: left`), and connect `TautSocketClient`:

- `fetch_snapshot()` returns the complete typed `TautSnapshot` with exact node states, edges, and pending reviews.
- `send_command("PIN source")` returns `Ok("OK pinned source")`.
- `spawn_watch()` receives the live `TautEvent { seq: 7, event: "pull_granted", from: Some("source"), to: Some("left"), .. }` over the channel with zero busy-polling.

### Example 3 — Topological Canvas Layout Preservation & `drape-core` Zero-Violation Reflow

Map a 4-node Diamond Reactor fixture (`source` lvl 0 -> `left`, `right` lvl 1 -> `sink` lvl 2) into `SpatialWorkspace`:

- Node `x` coordinates increase strictly by topological level (`source.x < left.x == right.x < sink.x`).
- Active pull edges (`source -> left`, `source -> right`, `left -> sink`) use bright amber/cyan accent colors while inactive declared edges use muted slate.
- After manually moving a card to `(123.0, -45.0)` and resizing it to `(460.0, 350.0)`, applying a refreshed `TautSnapshot` updates metrics/status/logs **without** clobbering the user's `(123.0, -45.0)` position or `(460.0, 350.0)` size!
- Solving all cards across `Macro` (`0.35x`), `Meso` (`0.85x`), and `Micro` (`1.55x`) yields `0` `drape-core` hard violations.

### Example 4 — Headless Visual Golden Composition (Normal, Pending Review, Active Pulses & ANDON Halt)

Render the 4-node Taut Diamond Reactor headlessly via `HeadlessRenderer` (`960 x 540`) in:
1. `Macro` (`0.35x`), `Meso` (`0.72x`), and `Micro` (`1.45x`) with pending review card `#1` and active Bezier pull pulses.
2. `ANDON HALTED` mode (all running nodes visually flagged, red top Andon banner rendered):
   - Top banner region contains unmistakable red Andon pixels (`R > 160, R > G + 60, R > B + 60`).
   - All rendered frames produce valid PNGs on both `Auto` (Intel Arc Vulkan) and `SoftwareFallback` (`llvmpipe`).

### Example 5 — HiDPI & Live-Adjustable Auxiliary Overlay Scale (`ui_scale`)

Auxiliary screen-pinned overlays (top HUD bar, red `ANDON HALTED` banner, bottom-left `WATCH STREAM` ticker, bottom-right `REVIEW` card) compute screen-space pixel geometry from `ui_scale = display_scale_factor * user_ui_scale` (clamped to `[0.75, 3.5]`, default ~2x larger than Phase 4's original `10.5–12 px` physical fonts, adjustable live via `,`/`.` or `F1`/`F2` or `[`/`]`, `0` to reset, and `--ui-scale` / `GESSO_UI_SCALE`):

- For `viewport = 1280 x 720` across `ui_scale in [1.0, 1.5, 2.0, 2.5]`:
  - `WATCH STREAM` right edge stays strictly left of `REVIEW` left edge (`watch.x + watch.w < review.x`) — zero horizontal collision.
  - `ANDON HALTED` top edge stays strictly below the HUD bar (`andon.y > hud.y + hud.h`) — zero vertical collision.
  - Auxiliary text foreground pixel count at `ui_scale = 2.0` is strictly greater than at `ui_scale = 1.0`.

## Blind Spots

- **Protocol drift if Taut changes field names**: `gesso-taut` parses Taut's documented plain-text card keys (from Taut's control protocol specification); if Taut adds or renames card keys upstream, unknown keys are ignored gracefully rather than failing, so newly added telemetry fields won't appear until mapped.
- **No direct `SCM_RIGHTS` `PULL <node>` data-channel streaming**: `gesso-taut` focuses on supervisor introspection, live `WATCH` observation, and human governance (`PIN`/`UNPIN`/`APPROVE`/`REJECT`/`ANDON`), not sending application-specific RPC cards directly to child component fds.
- **Interactive hotkeys vs. clickable overlay buttons**: Phase 4 renders the Kanban review card and Andon banner as screen-pinned overlays controlled via instant hotkeys (`P` pin/unpin selected node, `A`/`X` approve/reject oldest pending review, `!` Andon pull/clear, `W` simulate/refresh watch); clickable buttons inside screen-pinned HUD overlays can be layered on next.
