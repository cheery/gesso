//! Interactive `CanvasHook` driving live `SOCK_SEQPACKET` Taut daemons or offline demo replay
//! with full clickable workbench actions (`Pin`/`Unpin`, `INSPECT`, `SNAPSHOTS`/`RESTORE`,
//! `TX`, `DIFF`/`RELOAD`, `FAULTS`, `REVIEWS`, `ANDON`).

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gesso_core::{Camera2D, Scene, ShaderId, Viewport};
use gesso_layout::SpatialWorkspace;
use gesso_window::CanvasHook;

use crate::client::TautSocketClient;
use crate::mapper::{EdgeMeta, sync_snapshot_to_workspace_full};
use crate::overlay::{
    ActiveDrawer, WorkbenchAction, WorkbenchUiState, compute_workbench_layout, emit_taut_workbench,
    hit_test_workbench, point_hits_overlay_panel,
};
use crate::protocol::{TautEvent, TautSnapshot, TautSnapshotEntry, demo_diamond_snapshot, parse_status};
use crate::telemetry::TelemetryHistory;

/// Lightweight live `STATUS` telemetry sample interval (1 Hz keeps laptop CPU quiet).
const LIVE_TELEMETRY_INTERVAL: Duration = Duration::from_secs(1);

pub enum TautBackend {
    Live {
        client: TautSocketClient,
        watch_rx: Option<mpsc::Receiver<TautEvent>>,
        canvas_path: Option<PathBuf>,
        last_telemetry_sample: Instant,
    },
    OfflineDemo {
        seq_counter: u64,
        next_snap_num: u64,
        next_tx_num: u64,
        reload_applied: bool,
    },
}

pub struct TautCanvasHook {
    backend: TautBackend,
    snapshot: TautSnapshot,
    telemetry: TelemetryHistory,
    edges: Vec<EdgeMeta>,
    ui_state: WorkbenchUiState,
    last_action_msg: String,
    selected_node_cache: Option<String>,
    workspace_ref_for_overlay: Vec<gesso_layout::CanvasCard>,
}

impl TautCanvasHook {
    pub fn live(client: TautSocketClient) -> Result<(Self, SpatialWorkspace), String> {
        Self::live_with_canvas(client, None)
    }

    pub fn live_with_canvas(
        client: TautSocketClient,
        canvas_path: Option<PathBuf>,
    ) -> Result<(Self, SpatialWorkspace), String> {
        let watch_rx = client.spawn_watch().ok();
        let snapshot = client.fetch_snapshot_with_canvas(Vec::new(), canvas_path.as_deref())?;
        let mut telemetry = TelemetryHistory::default();
        telemetry.record_snapshot(&snapshot);
        let ui_state = WorkbenchUiState::default();
        let mut ws = SpatialWorkspace::new();
        let edges = sync_snapshot_to_workspace_full(
            &snapshot,
            &mut ws,
            None,
            ui_state.micro_pane_mode,
            Some(&telemetry),
        );
        let msg = format!(
            "LIVE {} ({})",
            client.sock_path().display(),
            snapshot.status.wip
        );
        let selected_node_cache = ws
            .selected_card
            .and_then(|i| ws.cards.get(i))
            .map(|c| c.id.clone());
        let cards_clone = ws.cards.clone();
        Ok((
            Self {
                backend: TautBackend::Live {
                    client,
                    watch_rx,
                    canvas_path,
                    last_telemetry_sample: Instant::now(),
                },
                snapshot,
                telemetry,
                edges,
                ui_state,
                last_action_msg: msg,
                selected_node_cache,
                workspace_ref_for_overlay: cards_clone,
            },
            ws,
        ))
    }

    pub fn offline_demo() -> (Self, SpatialWorkspace) {
        let snapshot = demo_diamond_snapshot(false);
        let telemetry = TelemetryHistory::seeded_for_demo(&snapshot);
        let ui_state = WorkbenchUiState::default();
        let mut ws = SpatialWorkspace::new();
        let edges = sync_snapshot_to_workspace_full(
            &snapshot,
            &mut ws,
            None,
            ui_state.micro_pane_mode,
            Some(&telemetry),
        );
        let selected_node_cache = ws
            .selected_card
            .and_then(|i| ws.cards.get(i))
            .map(|c| c.id.clone());
        let cards_clone = ws.cards.clone();
        (
            Self {
                backend: TautBackend::OfflineDemo {
                    seq_counter: 21,
                    next_snap_num: 10,
                    next_tx_num: 13,
                    reload_applied: false,
                },
                snapshot,
                telemetry,
                edges,
                ui_state,
                last_action_msg: "DEMO | Click controls or P/I/S/T/D/F/A/X/!".to_string(),
                selected_node_cache,
                workspace_ref_for_overlay: cards_clone,
            },
            ws,
        )
    }

    pub fn snapshot(&self) -> &TautSnapshot {
        &self.snapshot
    }

    pub fn telemetry(&self) -> &TelemetryHistory {
        &self.telemetry
    }

    pub fn ui_state(&self) -> &WorkbenchUiState {
        &self.ui_state
    }

    pub fn edges(&self) -> &[EdgeMeta] {
        &self.edges
    }

    pub fn last_action_msg(&self) -> &str {
        &self.last_action_msg
    }

    fn sync_workspace_cache(&mut self, workspace: &SpatialWorkspace) {
        self.workspace_ref_for_overlay = workspace.cards.clone();
        self.selected_node_cache = workspace
            .selected_card
            .and_then(|i| workspace.cards.get(i))
            .map(|c| c.id.clone());
    }

    fn resync_workspace(&mut self, workspace: &mut SpatialWorkspace, status_shader: ShaderId) {
        self.edges = sync_snapshot_to_workspace_full(
            &self.snapshot,
            workspace,
            Some(status_shader),
            self.ui_state.micro_pane_mode,
            Some(&self.telemetry),
        );
        self.sync_workspace_cache(workspace);
    }

    fn refresh_live(&mut self, workspace: &mut SpatialWorkspace, status_shader: ShaderId) -> bool {
        if let TautBackend::Live {
            client,
            canvas_path,
            last_telemetry_sample,
            ..
        } = &mut self.backend
        {
            let events = self.snapshot.recent_events.clone();
            match client.fetch_snapshot_with_canvas(events, canvas_path.as_deref()) {
                Ok(snap) => {
                    *last_telemetry_sample = Instant::now();
                    self.snapshot = snap;
                    self.telemetry.record_snapshot(&self.snapshot);
                    self.resync_workspace(workspace, status_shader);
                    return true;
                }
                Err(e) => {
                    self.last_action_msg = format!("refresh err: {e}");
                }
            }
        }
        false
    }

    fn refresh_live_telemetry(
        &mut self,
        workspace: &mut SpatialWorkspace,
        status_shader: ShaderId,
    ) -> bool {
        if let TautBackend::Live {
            client,
            last_telemetry_sample,
            ..
        } = &mut self.backend
        {
            if last_telemetry_sample.elapsed() < LIVE_TELEMETRY_INTERVAL {
                return false;
            }
            *last_telemetry_sample = Instant::now();
            if let Ok(raw) = client.send_command("STATUS") {
                if let Ok(status) = parse_status(&raw) {
                    self.snapshot.status = status;
                    self.telemetry.record_snapshot(&self.snapshot);
                    self.resync_workspace(workspace, status_shader);
                    return true;
                }
            }
        }
        false
    }

    fn push_event(&mut self, ev: TautEvent) {
        self.snapshot.recent_events.push(ev);
        if self.snapshot.recent_events.len() > 16 {
            let drain = self.snapshot.recent_events.len() - 16;
            self.snapshot.recent_events.drain(0..drain);
        }
    }

    /// Execute a typed `WorkbenchAction` (from either a mouse click or keyboard shortcut).
    pub fn dispatch_action(
        &mut self,
        action: WorkbenchAction,
        workspace: &mut SpatialWorkspace,
        status_shader: ShaderId,
    ) -> bool {
        match action {
            WorkbenchAction::TogglePin(node_name) => {
                let is_pinned = self
                    .snapshot
                    .status
                    .nodes
                    .iter()
                    .find(|n| n.node == node_name)
                    .is_some_and(|n| n.pinned);
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        let cmd = if is_pinned {
                            format!("UNPIN {node_name}")
                        } else {
                            format!("PIN {node_name}")
                        };
                        match client.send_command(&cmd) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo { seq_counter, .. } => {
                        if let Some(n) = self
                            .snapshot
                            .status
                            .nodes
                            .iter_mut()
                            .find(|n| n.node == node_name)
                        {
                            n.pinned = !n.pinned;
                            if n.pinned && n.state == "frozen" {
                                n.state = "running".to_string();
                            }
                        }
                        if let Some(insp) = self.snapshot.inspect.get_mut(&node_name) {
                            insp.pinned = !is_pinned;
                        }
                        if let Some(g) = self
                            .snapshot
                            .graph
                            .iter_mut()
                            .find(|g| g.node == node_name)
                        {
                            g.gc_root = !g.gc_root;
                        }
                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: if is_pinned { "unpinned" } else { "pinned" }.into(),
                            node: Some(node_name.clone()),
                            from: None,
                            to: None,
                            detail: None,
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = format!(
                            "{} {node_name}",
                            if is_pinned { "unpinned" } else { "pinned" }
                        );
                    }
                }
                true
            }
            WorkbenchAction::ApproveReview(rev_id) | WorkbenchAction::RejectReview(rev_id) => {
                let approve = matches!(action, WorkbenchAction::ApproveReview(_));
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        let cmd = if approve {
                            format!("APPROVE {rev_id} approved in gesso")
                        } else {
                            format!("REJECT {rev_id} rejected in gesso")
                        };
                        match client.send_command(&cmd) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo {
                        seq_counter,
                        reload_applied,
                        ..
                    } => {
                        let mut was_reload = false;
                        if let Some(r) = self
                            .snapshot
                            .reviews
                            .iter_mut()
                            .find(|r| r.review_id == rev_id)
                        {
                            was_reload = r.kind == "reload";
                            r.status = if approve { "approved" } else { "rejected" }.to_string();
                        }
                        if approve && was_reload {
                            *reload_applied = true;
                            apply_demo_reload_effect(&mut self.snapshot);
                        }
                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: "review_resolved".into(),
                            node: None,
                            from: None,
                            to: None,
                            detail: Some(format!(
                                "#{rev_id} {}",
                                if approve { "approved" } else { "rejected" }
                            )),
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = format!(
                            "review #{rev_id} {}",
                            if approve { "approved" } else { "rejected" }
                        );
                    }
                }
                true
            }
            WorkbenchAction::ToggleAndon => {
                let was_halted = self.snapshot.andon.halted;
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        let cmd = if was_halted {
                            "ANDON_CLEAR"
                        } else {
                            "ANDON_PULL operator halt from gesso_taut"
                        };
                        match client.send_command(cmd) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo { .. } => {
                        let events = self.snapshot.recent_events.clone();
                        let mut next = demo_diamond_snapshot(!was_halted);
                        next.recent_events = events;
                        let seq = next.recent_events.last().map(|e| e.seq + 1).unwrap_or(1);
                        next.recent_events.push(TautEvent {
                            seq,
                            event: if was_halted {
                                "andon_cleared"
                            } else {
                                "andon_pulled"
                            }
                            .into(),
                            node: Some("right".into()),
                            from: None,
                            to: None,
                            detail: Some(if was_halted {
                                "resumed".into()
                            } else {
                                "memory_max OOM".into()
                            }),
                        });
                        self.snapshot = next;
                        self.telemetry = TelemetryHistory::seeded_for_demo(&self.snapshot);
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = if was_halted {
                            "ANDON cleared".to_string()
                        } else {
                            "ANDON HALTED (click CLEAR or !)".to_string()
                        };
                    }
                }
                true
            }
            WorkbenchAction::CycleMicroPane => {
                self.ui_state.micro_pane_mode = self.ui_state.micro_pane_mode.next();
                self.resync_workspace(workspace, status_shader);
                self.last_action_msg = format!(
                    "Micro pane: {}",
                    self.ui_state.micro_pane_mode.short_label()
                );
                true
            }
            WorkbenchAction::TakeSnapshot(node_name) => {
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        match client.send_command(&format!("SNAPSHOT {node_name} gesso")) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK snapshot").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo {
                        seq_counter,
                        next_snap_num,
                        ..
                    } => {
                        let snap_id = format!("snap-{:03}", *next_snap_num);
                        *next_snap_num += 1;
                        self.snapshot
                            .snapshots
                            .entry(node_name.clone())
                            .or_default()
                            .insert(
                                0,
                                TautSnapshotEntry {
                                    snap_id: snap_id.clone(),
                                    node: node_name.clone(),
                                    label: "gesso".to_string(),
                                    files: 14,
                                    bytes: 49152,
                                },
                            );
                        if let Some(st) = self
                            .snapshot
                            .status
                            .nodes
                            .iter_mut()
                            .find(|n| n.node == node_name)
                        {
                            st.last_snapshot = Some(snap_id.clone());
                        }
                        if let Some(insp) = self.snapshot.inspect.get_mut(&node_name) {
                            insp.last_snapshot = Some(snap_id.clone());
                        }
                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: "snapshot_created".into(),
                            node: Some(node_name.clone()),
                            from: None,
                            to: None,
                            detail: Some(snap_id.clone()),
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = format!("snapshot {snap_id} on {node_name}");
                    }
                }
                true
            }
            WorkbenchAction::RestoreSnapshot { node, snap_id } => {
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        match client.send_command(&format!("RESTORE {node} {snap_id}")) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK restored").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo { seq_counter, .. } => {
                        if let Some(st) = self
                            .snapshot
                            .status
                            .nodes
                            .iter_mut()
                            .find(|n| n.node == node)
                        {
                            st.last_snapshot = Some(snap_id.clone());
                            st.last_error = None;
                        }
                        if let Some(insp) = self.snapshot.inspect.get_mut(&node) {
                            insp.last_snapshot = Some(snap_id.clone());
                        }
                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: "state_restored".into(),
                            node: Some(node.clone()),
                            from: None,
                            to: None,
                            detail: Some(snap_id.clone()),
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = format!("restored {node} -> {snap_id}");
                    }
                }
                true
            }
            WorkbenchAction::TxBegin(ref node_name)
            | WorkbenchAction::TxBeginSubgraph(ref node_name) => {
                let is_subgraph = matches!(action, WorkbenchAction::TxBeginSubgraph(_));
                let node_name = node_name.clone();
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        let cmd = if is_subgraph {
                            format!("TX_BEGIN_SUBGRAPH {node_name}")
                        } else {
                            format!("TX_BEGIN {node_name}")
                        };
                        match client.send_command(&cmd) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK tx_begin").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo {
                        seq_counter,
                        next_snap_num,
                        next_tx_num,
                        ..
                    } => {
                        let tx_id = format!("tx-{}", *next_tx_num);
                        *next_tx_num += 1;

                        let mut targets = vec![node_name.clone()];
                        if is_subgraph {
                            if let Some(g) = self.snapshot.graph.iter().find(|g| g.node == node_name)
                            {
                                for dep in &g.declared_pulls {
                                    if !targets.contains(dep) {
                                        targets.push(dep.clone());
                                    }
                                }
                            }
                        }

                        for target in &targets {
                            let base_snap = format!("snap-{:03}", *next_snap_num);
                            *next_snap_num += 1;
                            let tx_str = format!("{tx_id} (base={base_snap})");
                            if let Some(st) = self
                                .snapshot
                                .status
                                .nodes
                                .iter_mut()
                                .find(|n| &n.node == target)
                            {
                                st.tx = Some(tx_str.clone());
                                st.last_snapshot = Some(base_snap.clone());
                            }
                            if let Some(insp) = self.snapshot.inspect.get_mut(target) {
                                insp.tx = Some(tx_str);
                                insp.last_snapshot = Some(base_snap.clone());
                            }
                            self.snapshot
                                .snapshots
                                .entry(target.clone())
                                .or_default()
                                .insert(
                                    0,
                                    TautSnapshotEntry {
                                        snap_id: base_snap,
                                        node: target.clone(),
                                        label: format!("{tx_id}-base"),
                                        files: 12,
                                        bytes: 40960,
                                    },
                                );
                        }

                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: "tx_started".into(),
                            node: Some(node_name.clone()),
                            from: None,
                            to: None,
                            detail: Some(tx_id.clone()),
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = format!(
                            "tx_begin {tx_id} ({})",
                            targets.join(", ")
                        );
                    }
                }
                true
            }
            WorkbenchAction::TxCommit(ref node_name)
            | WorkbenchAction::TxRollback(ref node_name) => {
                let commit = matches!(action, WorkbenchAction::TxCommit(_));
                let node_name = node_name.clone();
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        let cmd = if commit {
                            format!("TX_COMMIT {node_name}")
                        } else {
                            format!("TX_ROLLBACK {node_name}")
                        };
                        match client.send_command(&cmd) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK tx").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo {
                        seq_counter,
                        next_snap_num,
                        ..
                    } => {
                        let active_tx_prefix = self
                            .snapshot
                            .status
                            .nodes
                            .iter()
                            .find(|n| n.node == node_name)
                            .and_then(|n| n.tx.as_deref())
                            .and_then(|t| t.split_whitespace().next())
                            .map(ToOwned::to_owned);
                        let Some(tx_id) = active_tx_prefix else {
                            self.last_action_msg = format!("no active tx on {node_name}");
                            return false;
                        };

                        for st in &mut self.snapshot.status.nodes {
                            if st
                                .tx
                                .as_deref()
                                .is_some_and(|t| t.starts_with(&tx_id))
                            {
                                st.tx = None;
                                if commit {
                                    let snap_id = format!("snap-{:03}", *next_snap_num);
                                    *next_snap_num += 1;
                                    st.last_snapshot = Some(snap_id.clone());
                                    self.snapshot
                                        .snapshots
                                        .entry(st.node.clone())
                                        .or_default()
                                        .insert(
                                            0,
                                            TautSnapshotEntry {
                                                snap_id,
                                                node: st.node.clone(),
                                                label: format!("{tx_id}-commit"),
                                                files: 13,
                                                bytes: 45056,
                                            },
                                        );
                                }
                            }
                        }
                        for insp in self.snapshot.inspect.values_mut() {
                            if insp
                                .tx
                                .as_deref()
                                .is_some_and(|t| t.starts_with(&tx_id))
                            {
                                insp.tx = None;
                            }
                        }

                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: if commit {
                                "tx_committed"
                            } else {
                                "tx_rolled_back"
                            }
                            .into(),
                            node: Some(node_name.clone()),
                            from: None,
                            to: None,
                            detail: Some(tx_id.clone()),
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = format!(
                            "{} {tx_id}",
                            if commit { "tx_commit" } else { "tx_rollback" }
                        );
                    }
                }
                true
            }
            WorkbenchAction::ToggleDiffDrawer => {
                self.ui_state.active_drawer = if self.ui_state.active_drawer == ActiveDrawer::Diff {
                    ActiveDrawer::None
                } else {
                    ActiveDrawer::Diff
                };
                if self.ui_state.active_drawer == ActiveDrawer::Diff {
                    self.refresh_live(workspace, status_shader);
                }
                true
            }
            WorkbenchAction::ToggleSnapshotsDrawer => {
                self.ui_state.active_drawer =
                    if self.ui_state.active_drawer == ActiveDrawer::Snapshots {
                        ActiveDrawer::None
                    } else {
                        ActiveDrawer::Snapshots
                    };
                true
            }
            WorkbenchAction::ToggleFaultsDrawer => {
                self.ui_state.active_drawer = if self.ui_state.active_drawer == ActiveDrawer::Faults
                {
                    ActiveDrawer::None
                } else {
                    ActiveDrawer::Faults
                };
                true
            }
            WorkbenchAction::CloseDrawer => {
                self.ui_state.active_drawer = ActiveDrawer::None;
                true
            }
            WorkbenchAction::ApplyReload => {
                match &mut self.backend {
                    TautBackend::Live {
                        client,
                        canvas_path,
                        ..
                    } => {
                        let target = self
                            .snapshot
                            .diff_canvas_path
                            .clone()
                            .or_else(|| canvas_path.as_ref().map(|p| p.display().to_string()));
                        let Some(path) = target else {
                            self.last_action_msg =
                                "no canvas path (launch with --canvas <file>)".to_string();
                            return false;
                        };
                        match client.send_command(&format!("RELOAD {path}")) {
                            Ok(reply) => {
                                self.last_action_msg =
                                    reply.lines().next().unwrap_or("OK reloaded").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo {
                        seq_counter,
                        reload_applied,
                        ..
                    } => {
                        *reload_applied = true;
                        apply_demo_reload_effect(&mut self.snapshot);
                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: "reloaded".into(),
                            node: None,
                            from: None,
                            to: None,
                            detail: Some("diamond.canvas".into()),
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = "OK reloaded diamond.canvas".to_string();
                    }
                }
                true
            }
            WorkbenchAction::UndoReload => {
                match &mut self.backend {
                    TautBackend::Live { client, .. } => match client.send_command("RELOAD_UNDO") {
                        Ok(reply) => {
                            self.last_action_msg = reply
                                .lines()
                                .next()
                                .unwrap_or("OK reload_undone")
                                .to_string();
                            self.refresh_live(workspace, status_shader);
                        }
                        Err(e) => self.last_action_msg = e,
                    },
                    TautBackend::OfflineDemo {
                        seq_counter,
                        reload_applied,
                        ..
                    } => {
                        let was_halted = self.snapshot.andon.halted;
                        let events = self.snapshot.recent_events.clone();
                        let mut restored = demo_diamond_snapshot(was_halted);
                        restored.recent_events = events;
                        self.snapshot = restored;
                        *reload_applied = false;
                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: "reload_undone".into(),
                            node: None,
                            from: None,
                            to: None,
                            detail: Some("previous generation".into()),
                        });
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = "OK reload_undone".to_string();
                    }
                }
                true
            }
            WorkbenchAction::RefreshDiff => {
                match &self.backend {
                    TautBackend::Live { .. } => {
                        self.refresh_live(workspace, status_shader);
                        self.last_action_msg = "refreshed DIFF".to_string();
                    }
                    TautBackend::OfflineDemo { .. } => {
                        self.last_action_msg = "DIFF preview up to date".to_string();
                    }
                }
                true
            }
        }
    }
}

fn apply_demo_reload_effect(snapshot: &mut TautSnapshot) {
    if let Some(st) = snapshot.status.nodes.iter_mut().find(|n| n.node == "right") {
        st.memory_max = Some(67_108_864);
    }
    if let Some(insp) = snapshot.inspect.get_mut("right") {
        insp.memory_max = "67108864".to_string();
    }
    if let Some(insp) = snapshot.inspect.get_mut("source") {
        if !insp.tcp_bind.contains(&8080) {
            insp.tcp_bind.push(8080);
        }
    }
    if let Some(diff) = snapshot.active_diff.as_mut() {
        diff.status = "no_changes".to_string();
        diff.added = 0;
        diff.updated = 0;
        diff.removed = 0;
        diff.unchanged = 4;
        diff.risk_level = "none".to_string();
        diff.escalations = 0;
        diff.nodes.clear();
    }
}

impl CanvasHook for TautCanvasHook {
    fn on_tick(&mut self, workspace: &mut SpatialWorkspace, status_shader: ShaderId) -> bool {
        self.sync_workspace_cache(workspace);

        let mut got_events = Vec::new();
        if let TautBackend::Live {
            watch_rx: Some(rx), ..
        } = &self.backend
        {
            while let Ok(ev) = rx.try_recv() {
                got_events.push(ev);
            }
        }
        if !got_events.is_empty() {
            for ev in got_events {
                self.push_event(ev);
            }
            return self.refresh_live(workspace, status_shader);
        }
        self.refresh_live_telemetry(workspace, status_shader)
    }

    fn on_pointer_move(
        &mut self,
        screen_pt: [f64; 2],
        camera: &Camera2D,
        viewport: Viewport,
        ui_scale: f64,
        workspace: &SpatialWorkspace,
    ) -> bool {
        self.sync_workspace_cache(workspace);
        let hovered = hit_test_workbench(
            screen_pt,
            camera,
            viewport,
            ui_scale,
            workspace,
            &self.snapshot,
            self.selected_node_cache.as_deref(),
            &self.ui_state,
        );
        if hovered != self.ui_state.hovered_action {
            self.ui_state.hovered_action = hovered;
            true
        } else {
            false
        }
    }

    fn on_click(
        &mut self,
        screen_pt: [f64; 2],
        camera: &Camera2D,
        viewport: Viewport,
        ui_scale: f64,
        workspace: &mut SpatialWorkspace,
        status_shader: ShaderId,
    ) -> bool {
        self.sync_workspace_cache(workspace);
        if let Some(action) = hit_test_workbench(
            screen_pt,
            camera,
            viewport,
            ui_scale,
            workspace,
            &self.snapshot,
            self.selected_node_cache.as_deref(),
            &self.ui_state,
        ) {
            return self.dispatch_action(action, workspace, status_shader);
        }
        point_hits_overlay_panel(
            screen_pt,
            viewport,
            ui_scale,
            &self.snapshot,
            self.selected_node_cache.as_deref(),
            &self.ui_state,
        )
    }

    fn on_select_card(
        &mut self,
        card_id: Option<&str>,
        workspace: &mut SpatialWorkspace,
        status_shader: ShaderId,
    ) -> bool {
        self.selected_node_cache = card_id.map(ToOwned::to_owned);
        if let (Some(node_name), TautBackend::Live { client, .. }) = (card_id, &self.backend) {
            let mut changed = false;
            if let Ok(insp) = client.fetch_inspect(node_name) {
                self.snapshot.inspect.insert(node_name.to_string(), insp);
                changed = true;
            }
            if let Ok(snaps) = client.fetch_snapshots(node_name) {
                self.snapshot.snapshots.insert(node_name.to_string(), snaps);
                changed = true;
            }
            if changed {
                self.resync_workspace(workspace, status_shader);
                return true;
            }
        }
        false
    }

    fn on_key(
        &mut self,
        key: &str,
        workspace: &mut SpatialWorkspace,
        status_shader: ShaderId,
    ) -> bool {
        self.sync_workspace_cache(workspace);
        let selected_node = self.selected_node_cache.clone();

        match key {
            "p" | "P" => {
                let Some(node_name) = selected_node else {
                    return false;
                };
                self.dispatch_action(WorkbenchAction::TogglePin(node_name), workspace, status_shader)
            }
            "i" | "I" => {
                self.dispatch_action(WorkbenchAction::CycleMicroPane, workspace, status_shader)
            }
            "s" | "S" => self.dispatch_action(
                WorkbenchAction::ToggleSnapshotsDrawer,
                workspace,
                status_shader,
            ),
            "d" | "D" => {
                self.dispatch_action(WorkbenchAction::ToggleDiffDrawer, workspace, status_shader)
            }
            "e" | "E" => {
                self.dispatch_action(WorkbenchAction::ToggleFaultsDrawer, workspace, status_shader)
            }
            "t" | "T" => {
                let Some(node_name) = selected_node else {
                    return false;
                };
                let has_tx = self
                    .snapshot
                    .status
                    .nodes
                    .iter()
                    .find(|n| n.node == node_name)
                    .and_then(|n| n.tx.as_ref())
                    .is_some();
                let act = if has_tx {
                    WorkbenchAction::TxCommit(node_name)
                } else {
                    WorkbenchAction::TxBegin(node_name)
                };
                self.dispatch_action(act, workspace, status_shader)
            }
            "b" | "B" => {
                let Some(node_name) = selected_node else {
                    return false;
                };
                self.dispatch_action(
                    WorkbenchAction::TxRollback(node_name),
                    workspace,
                    status_shader,
                )
            }
            "a" | "A" | "x" | "X" => {
                let Some(rev_id) = self
                    .snapshot
                    .pending_reviews()
                    .first()
                    .map(|r| r.review_id)
                else {
                    return false;
                };
                let act = if matches!(key, "a" | "A") {
                    WorkbenchAction::ApproveReview(rev_id)
                } else {
                    WorkbenchAction::RejectReview(rev_id)
                };
                self.dispatch_action(act, workspace, status_shader)
            }
            "!" => self.dispatch_action(WorkbenchAction::ToggleAndon, workspace, status_shader),
            "w" | "W" => {
                match &mut self.backend {
                    TautBackend::Live { .. } => {
                        self.refresh_live(workspace, status_shader);
                    }
                    TautBackend::OfflineDemo { seq_counter, .. } => {
                        let seq = *seq_counter;
                        *seq_counter += 1;
                        self.push_event(TautEvent {
                            seq,
                            event: "reactor_reaction".into(),
                            node: None,
                            from: Some("source".into()),
                            to: Some("left".into()),
                            detail: Some("x=42".into()),
                        });
                        self.telemetry.record_demo_pulse(&self.snapshot, seq);
                        self.resync_workspace(workspace, status_shader);
                        self.last_action_msg = format!("WATCH pulse #{seq}");
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn emit_overlay(
        &self,
        scene: &mut Scene,
        camera: &Camera2D,
        viewport: Viewport,
        time_secs: f32,
        ui_scale: f64,
    ) {
        let mut temp_ws = SpatialWorkspace::new();
        temp_ws.cards = self.workspace_ref_for_overlay.clone();
        emit_taut_workbench(
            scene,
            &temp_ws,
            &self.snapshot,
            &self.edges,
            camera,
            viewport,
            time_secs,
            ui_scale,
            self.selected_node_cache.as_deref(),
            &self.ui_state,
        );
    }

    fn hud_suffix(&self) -> Option<String> {
        Some(self.last_action_msg.clone())
    }

    fn needs_periodic_tick(&self) -> bool {
        matches!(self.backend, TautBackend::Live { watch_rx: Some(_), .. })
    }

    fn minimap_placement(
        &self,
        viewport: Viewport,
        ui_scale: f64,
    ) -> Option<gesso_layout::MinimapPlacement> {
        let s = ui_scale.clamp(0.75, 3.5);
        let gap = 7.0 * s;
        let margin = 10.0 * s;
        let layout = compute_workbench_layout(
            viewport,
            s,
            &self.snapshot,
            self.selected_node_cache.as_deref(),
            &self.ui_state,
        );
        if let Some(dr) = layout.drawer {
            // Right side hosts the active drawer -> anchor minimap bottom-left above WATCH if room permits.
            let left_room = dr[0] - margin - gap;
            if left_room < 124.0 {
                return None;
            }
            let inset = (viewport.height as f64 - layout.watch[1]).max(0.0) + gap;
            Some(gesso_layout::MinimapPlacement {
                bottom_inset_px: inset,
                align_left: true,
                max_width_px: Some(left_room),
            })
        } else if !self.snapshot.pending_reviews().is_empty() {
            // Bottom-right hosts the REVIEW card -> stack minimap cleanly above REVIEW.
            let inset = (viewport.height as f64 - layout.review[1]).max(0.0) + gap;
            Some(gesso_layout::MinimapPlacement {
                bottom_inset_px: inset,
                align_left: false,
                max_width_px: None,
            })
        } else {
            Some(gesso_layout::MinimapPlacement::default())
        }
    }
}
