# SPEC-006: Deep Taut Spatial Workbench (`gesso-taut`)

- **Status:** verified

## Problem & Scope

Phase 4 (`specs/005-taut-spatial-ui.md`) proved native `AF_UNIX` `SOCK_SEQPACKET` connectivity, topological `drape-core` card layout, and HiDPI-scaled governance overlays against live `taut-custom` daemons. However, all governance actions required keyboard hotkeys, `Micro` cards showed only stderr logs, and Taut's deeper state/safety primitives (`INSPECT`, `SNAPSHOTS`/`RESTORE`, `TX_BEGIN`/`TX_COMMIT`/`TX_ROLLBACK`, `DIFF`/`RELOAD`/`RELOAD_UNDO`, `FAULTS`) were not surfaced on the canvas.

`WRK-008` promotes `crates/gesso-taut/` into a complete daily-driver spatial workbench while preserving all Gesso architectural invariants (single `wgpu::RenderPass`, 100% headless-testable layout/hit-testing, zero `winit` imports in `gesso-core` or `gesso-layout`):

1. **Mouse-clickable controls across cards and overlays** (`crates/gesso-window/src/lib.rs`, `crates/gesso-layout/src/card.rs`, `crates/gesso-taut/src/overlay.rs`):
   - Extend `CanvasHook` with `on_pointer_move`, `on_click`, and `on_select_card` so screen-pinned overlay buttons and card action pills respond to direct mouse hover and clicks without starting a canvas pan/drag.
   - Expose `drape-core`-solved `extra_badge_rect` on `SolvedCardLayout` so every `Meso` and `Micro` Taut node card renders a clickable `PINNED` / `PIN +` pill directly in its header.
   - Add a HiDPI-scaled top **Workbench Toolbar** below the HUD with clickable `Pin`/`Unpin`, `Pane` (`All`/`Inspect`/`Logs`), `Snap`, `TX` (`Begin`/`Subgraph` or `Commit`/`Rollback`), `Diff`, `Faults`, and `ANDON`/`Clear Andon` controls, plus clickable `[Approve]`/`[Reject]`/`[Diff]` buttons inside the `REVIEW` card and `[Clear Andon]` inside the red `ANDON HALTED` banner.
2. **Full `INSPECT` permission, Landlock, and port details in `Micro` cards** (`crates/gesso-taut/src/protocol.rs`, `crates/gesso-taut/src/mapper.rs`):
   - Parse Taut's `INSPECT <node>` card (`sandbox`, `seccomp`, `allow_tcp`, `tcp_bind`, `tcp_connect`, `permissions`, `state_dir`, `effective_exec_paths`, `effective_ro_paths`, `effective_rw_paths`, `in_ports`, `out_ports`, `wires`, `memory_max`, `pids_max`, `cpu_max`, `tx`, `last_snapshot`, `recent_faults`).
   - Display concise security/Landlock/port/wire summaries directly inside `Micro` cards (`MicroPaneMode::Combined`, `MicroPaneMode::Inspect`, `MicroPaneMode::Logs`, switchable via toolbar button or `I` key) while setting `CanvasCard::read_only_code = true` on Taut cards so clicking a `Micro` pane never hijacks workbench hotkeys.
3. **`SNAPSHOTS`/`RESTORE` and `TX` controls** (`crates/gesso-taut/src/client.rs`, `crates/gesso-taut/src/app.rs`, `crates/gesso-taut/src/overlay.rs`):
   - Parse `SNAPSHOTS <node>` (`snap_id`, `node`, `label`, `files`, `bytes`) and issue live `SNAPSHOT`, `RESTORE`, `TX_BEGIN`, `TX_BEGIN_SUBGRAPH`, `TX_COMMIT`, and `TX_ROLLBACK` commands (with full stateful parity in offline `--demo` mode).
   - Provide both 1-click toolbar actions and a toggleable **Snapshots & TX Drawer** (`ActiveDrawer::Snapshots`) listing every snapshot of the selected node with per-snapshot clickable `[Restore]` buttons.
4. **Live `DIFF`/`RELOAD` preview cards and `FAULTS` drawer** (`crates/gesso-taut/src/protocol.rs`, `crates/gesso-taut/src/overlay.rs`):
   - Parse multi-card `DIFF <canvas_path>`, `REVIEW <id>` (preserving all repeated `warning:` escalation lines per node), and `FAULTS` responses.
   - Render a toggleable **DIFF / RELOAD Preview Card** (`ActiveDrawer::Diff`) highlighting `added`/`updated`/`removed` counts, `risk_level`, per-node changes, plain-language `permissions`, and `[HIGH]`/`[WARN]` escalation badges alongside clickable `[Approve & Reload]` / `[Apply Reload]` and `[Undo Reload]` (`RELOAD_UNDO`) buttons.
   - Support `--canvas <path>` in `gesso_taut` so live users can diff and reload an edited `.canvas` file directly from the workbench.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `gesso-taut` (and `gesso-layout`).

### Example 1 — Authentic Protocol Parsing for `INSPECT`, `SNAPSHOTS`, `FAULTS`, `DIFF`, and `REVIEW <id>`

Given authentic Taut control-plane responses matching Taut's `format_inspect_card`, `SNAPSHOTS`, `format_faults_cards`, `CanvasDiff::format_cards`, and `format_review_detail_card`:

- `parse_inspect` extracts `sandbox = "landlock"`, `seccomp = "pure"`, `tcp_bind = [8080]`, `tcp_connect = [5432]`, `permissions`, `effective_ro_paths`, `effective_rw_paths`, `in_ports`, `out_ports`, `wires`, and `memory_max`.
- `parse_snapshots` handles both empty (`snapshots: 0\nnode: source` -> `vec![]`) and multi-snapshot responses (`snap-004`, `files = 12`, `bytes = 40960`).
- `parse_faults` extracts fault sequence, `source`, `kind`, `message`, and indented `stderr_tail` lines, and returns `vec![]` for `faults: 0`.
- `parse_diff` / `parse_review_detail` preserves **all** repeated `warning:` lines on a single changed node (e.g., both a `[HIGH]` and a `[WARN]` escalation on the same node) rather than overwriting earlier warnings.

### Example 2 — Real Linux `AF_UNIX` `SOCK_SEQPACKET` Workbench Loopback

Bind a real temporary `AF_UNIX` `SOCK_SEQPACKET` listener serving `STATUS`, `GRAPH`, `REVIEWS`, `REVIEW 1`, `ANDON`, `FAULTS`, `INSPECT <node>`, `SNAPSHOTS <node>`, `LOGS <node>`, `SNAPSHOT source`, `RESTORE source snap-001`, `TX_BEGIN left`, `TX_COMMIT left`, `DIFF /tmp/demo.canvas`, `RELOAD /tmp/demo.canvas`, and `RELOAD_UNDO`:

- `TautSocketClient::fetch_snapshot` populates `inspect`, `snapshots`, `faults`, and `active_diff` (from pending reload `REVIEW 1`).
- Executing `SNAPSHOT`, `RESTORE`, `TX_BEGIN`, `TX_COMMIT`, `DIFF`, `RELOAD`, and `RELOAD_UNDO` through `TautSocketClient` succeeds with typed/validated replies.

### Example 3 — Deterministic Clickable Hit-Testing Parity & Zero Overlap Across `ui_scale`

Compute workbench overlay geometry (`compute_overlay_layout_with_state`) for `viewport = 1280 x 720` across `ui_scale in [1.0, 1.5, 2.0, 2.5]` with `ANDON` halted and each drawer (`Diff`, `Snapshots`, `Faults`) active:

- Vertical stack is strictly non-overlapping: `hud.bottom < toolbar.top`, `toolbar.bottom < andon.top`, `andon.bottom < drawer.top`, and `drawer.bottom < review.top`.
- Horizontal bottom partition remains collision-free: `watch.right < review.left`.
- Every `OverlayButton` lies strictly within viewport bounds, no two buttons overlap, and clicking the center of any button via `hit_test_overlay` returns its exact `WorkbenchAction`.
- Clicking the center of a `Meso` or `Micro` card's `drape-core`-solved `extra_badge_rect` dispatches `WorkbenchAction::TogglePin(node_name)`, toggling the node's pinned state in `TautCanvasHook` without clobbering card geometry.

### Example 4 — Interactive Offline Workbench State Machine (Click-Driven Governance, Snapshots, TX, and Diff/Reload)

Drive `TautCanvasHook::offline_demo()` headlessly through simulated pointer clicks (`on_click`) at the exact centers of rendered buttons:

1. Click `source` card's `PINNED` header pill -> `source` unpins (`pinned = false`) and a `WATCH` event is logged.
2. Click toolbar `TX Begin` on `source` -> `tx` becomes active; toolbar switches to `TX Commit` / `TX Rollback`; clicking `TX Rollback` clears `tx` and logs `tx_rolled_back`.
3. Click toolbar `Snaps` -> `ActiveDrawer::Snapshots` opens; clicking `+ Snap` creates a new snapshot entry; clicking `Restore` restores it and logs `state_restored`.
4. Click `REVIEW` card's `Diff` button -> `ActiveDrawer::Diff` opens showing the pending reload diff; clicking `Approve` resolves review `#1` and updates the canvas; clicking `ANDON` halts all nodes and clicking `Clear Andon` on the red banner resumes them.

### Example 5 — Headless Visual Golden Composition (`Micro` INSPECT, `Diff` Preview, `Snapshots` Drawer)

Render the 4-node Diamond Reactor workbench headlessly (`1280 x 720`, `ui_scale = 1.35`) on both `Auto` (Intel Arc Vulkan) and `SoftwareFallback` (`llvmpipe`):

1. `Micro` zoom centered on `source`/`left` with `MicroPaneMode::Inspect` active -> `0` `drape-core` hard violations and valid PNG output showing Landlock/seccomp/port lines inside the card.
2. `Meso` zoom with `ActiveDrawer::Diff` open -> unmistakable amber/red risk highlight pixels inside the diff drawer bounds.
3. `Meso` zoom with `ActiveDrawer::Snapshots` open -> distinct drawer foreground pixels with per-snapshot restore buttons.

## Blind Spots

- **Multi-node manual selection for `TX_BEGIN n1 n2`**: Clicking `TX Begin` starts a single-node transaction on the selected node and `TX Subgraph` runs `TX_BEGIN_SUBGRAPH <selected>`, covering Taut's primary workflows; arbitrary multi-card marquee selection for custom `TX_BEGIN` sets is deferred.
- **File picker for arbitrary `.canvas` paths**: Live `DIFF`/`RELOAD` uses either the pending reload review's `canvas_path` or a CLI-supplied `--canvas <path>`; interactive OS file-dialog browsing is out of scope for the headless-first `wgpu` shell.
- **Scrollable long lists inside drawers**: Drawers display the most recent snapshots, faults, and changed diff nodes clipped cleanly to drawer bounds; mouse-wheel scrolling inside screen-pinned drawers (distinct from canvas zoom) is not yet implemented.
