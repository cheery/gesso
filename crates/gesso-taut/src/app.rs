//! Interactive `CanvasHook` driving live `SOCK_SEQPACKET` Taut daemons or offline demo replay.

use std::sync::mpsc;

use gesso_core::{Camera2D, Scene, ShaderId, Viewport};
use gesso_layout::SpatialWorkspace;
use gesso_window::CanvasHook;

use crate::client::TautSocketClient;
use crate::mapper::{EdgeMeta, sync_snapshot_to_workspace};
use crate::overlay::emit_taut_overlays;
use crate::protocol::{TautEvent, TautSnapshot, demo_diamond_snapshot};

pub enum TautBackend {
    Live {
        client: TautSocketClient,
        watch_rx: Option<mpsc::Receiver<TautEvent>>,
    },
    OfflineDemo {
        seq_counter: u64,
    },
}

pub struct TautCanvasHook {
    backend: TautBackend,
    snapshot: TautSnapshot,
    edges: Vec<EdgeMeta>,
    last_action_msg: String,
    workspace_ref_for_overlay: Vec<gesso_layout::CanvasCard>,
}

impl TautCanvasHook {
    pub fn live(client: TautSocketClient) -> Result<(Self, SpatialWorkspace), String> {
        let watch_rx = client.spawn_watch().ok();
        let snapshot = client.fetch_snapshot(Vec::new())?;
        let mut ws = SpatialWorkspace::new();
        let edges = sync_snapshot_to_workspace(&snapshot, &mut ws, None);
        let msg = format!(
            "LIVE {} ({})",
            client.sock_path().display(),
            snapshot.status.wip
        );
        let cards_clone = ws.cards.clone();
        Ok((
            Self {
                backend: TautBackend::Live { client, watch_rx },
                snapshot,
                edges,
                last_action_msg: msg,
                workspace_ref_for_overlay: cards_clone,
            },
            ws,
        ))
    }

    pub fn offline_demo() -> (Self, SpatialWorkspace) {
        let snapshot = demo_diamond_snapshot(false);
        let mut ws = SpatialWorkspace::new();
        let edges = sync_snapshot_to_workspace(&snapshot, &mut ws, None);
        let cards_clone = ws.cards.clone();
        (
            Self {
                backend: TautBackend::OfflineDemo { seq_counter: 21 },
                snapshot,
                edges,
                last_action_msg: "DEMO | P:pin A/X:review !:andon W:pulse".to_string(),
                workspace_ref_for_overlay: cards_clone,
            },
            ws,
        )
    }

    fn refresh_live(&mut self, workspace: &mut SpatialWorkspace, status_shader: ShaderId) -> bool {
        if let TautBackend::Live { client, .. } = &self.backend {
            let events = self.snapshot.recent_events.clone();
            match client.fetch_snapshot(events) {
                Ok(snap) => {
                    self.snapshot = snap;
                    self.edges =
                        sync_snapshot_to_workspace(&self.snapshot, workspace, Some(status_shader));
                    self.workspace_ref_for_overlay = workspace.cards.clone();
                    return true;
                }
                Err(e) => {
                    self.last_action_msg = format!("refresh err: {e}");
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
}

impl CanvasHook for TautCanvasHook {
    fn on_tick(&mut self, workspace: &mut SpatialWorkspace, status_shader: ShaderId) -> bool {
        self.workspace_ref_for_overlay = workspace.cards.clone();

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
        false
    }

    fn on_key(
        &mut self,
        key: &str,
        workspace: &mut SpatialWorkspace,
        status_shader: ShaderId,
    ) -> bool {
        let selected_node = workspace
            .selected_card
            .and_then(|i| workspace.cards.get(i))
            .map(|c| c.id.clone());

        match key {
            "p" | "P" => {
                let Some(node_name) = selected_node else {
                    return false;
                };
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
                                self.last_action_msg = reply.lines().next().unwrap_or("OK").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo { seq_counter } => {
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
                        self.edges = sync_snapshot_to_workspace(
                            &self.snapshot,
                            workspace,
                            Some(status_shader),
                        );
                        self.workspace_ref_for_overlay = workspace.cards.clone();
                        self.last_action_msg = format!(
                            "{} {node_name}",
                            if is_pinned { "unpinned" } else { "pinned" }
                        );
                    }
                }
                true
            }
            "a" | "A" | "x" | "X" => {
                let approve = matches!(key, "a" | "A");
                let Some(rev_id) = self
                    .snapshot
                    .pending_reviews()
                    .first()
                    .map(|r| r.review_id)
                else {
                    return false;
                };
                match &mut self.backend {
                    TautBackend::Live { client, .. } => {
                        let cmd = if approve {
                            format!("APPROVE {rev_id} approved in gesso")
                        } else {
                            format!("REJECT {rev_id} rejected in gesso")
                        };
                        match client.send_command(&cmd) {
                            Ok(reply) => {
                                self.last_action_msg = reply.lines().next().unwrap_or("OK").to_string();
                                self.refresh_live(workspace, status_shader);
                            }
                            Err(e) => self.last_action_msg = e,
                        }
                    }
                    TautBackend::OfflineDemo { seq_counter } => {
                        if let Some(r) = self
                            .snapshot
                            .reviews
                            .iter_mut()
                            .find(|r| r.review_id == rev_id)
                        {
                            r.status = if approve { "approved" } else { "rejected" }.to_string();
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
                        self.last_action_msg = format!(
                            "review #{rev_id} {}",
                            if approve { "approved" } else { "rejected" }
                        );
                    }
                }
                true
            }
            "!" => {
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
                                self.last_action_msg = reply.lines().next().unwrap_or("OK").to_string();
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
                        self.edges = sync_snapshot_to_workspace(
                            &self.snapshot,
                            workspace,
                            Some(status_shader),
                        );
                        self.workspace_ref_for_overlay = workspace.cards.clone();
                        self.last_action_msg = if was_halted {
                            "ANDON cleared".to_string()
                        } else {
                            "ANDON HALTED (press ! to clear)".to_string()
                        };
                    }
                }
                true
            }
            "w" | "W" => {
                match &mut self.backend {
                    TautBackend::Live { .. } => {
                        self.refresh_live(workspace, status_shader);
                    }
                    TautBackend::OfflineDemo { seq_counter } => {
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
        emit_taut_overlays(
            scene,
            &temp_ws,
            &self.snapshot,
            &self.edges,
            camera,
            viewport,
            time_secs,
            ui_scale,
        );
    }

    fn hud_suffix(&self) -> Option<String> {
        Some(self.last_action_msg.clone())
    }

    fn needs_periodic_tick(&self) -> bool {
        matches!(self.backend, TautBackend::Live { watch_rx: Some(_), .. })
    }
}
