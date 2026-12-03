//! Topological mapper projecting a `TautSnapshot` into a `gesso-layout` `SpatialWorkspace`.

use std::collections::{BTreeMap, HashMap, HashSet};

use gesso_core::{Color, ShaderId, WorldRect};
use gesso_layout::{CanvasCard, CanvasEdge, CardMetric, CardStatus, SpatialWorkspace};

use crate::protocol::{TautGraphNode, TautNodeStatus, TautSnapshot};

const DEFAULT_CARD_W: f64 = 380.0;
const DEFAULT_CARD_H: f64 = 310.0;
const LEVEL_COL_STEP: f64 = 480.0;
const LEVEL_ROW_STEP: f64 = 370.0;

#[derive(Debug, Clone)]
pub struct EdgeMeta {
    pub from_name: String,
    pub to_name: String,
    pub from_idx: usize,
    pub to_idx: usize,
    pub active: bool,
}

/// Apply `snapshot` into `workspace`, preserving any user-dragged card positions and sizes
/// for nodes that already exist in `workspace`. Returns edge metadata for pulse animation.
pub fn sync_snapshot_to_workspace(
    snapshot: &TautSnapshot,
    workspace: &mut SpatialWorkspace,
    status_shader: Option<ShaderId>,
) -> Vec<EdgeMeta> {
    // Preserve existing user-positioned WorldRects by node id
    let prev_rects: HashMap<String, WorldRect> = workspace
        .cards
        .iter()
        .map(|c| (c.id.clone(), c.rect))
        .collect();
    let prev_selected_id = workspace
        .selected_card
        .and_then(|i| workspace.cards.get(i))
        .map(|c| c.id.clone());

    let status_by_name: HashMap<&str, &TautNodeStatus> = snapshot
        .status
        .nodes
        .iter()
        .map(|n| (n.node.as_str(), n))
        .collect();

    // Group graph nodes by topological level so columns flow left-to-right.
    let mut by_level: BTreeMap<usize, Vec<&TautGraphNode>> = BTreeMap::new();
    for g in &snapshot.graph {
        by_level.entry(g.level).or_default().push(g);
    }
    let max_level = by_level.keys().copied().max().unwrap_or(0);
    let x_center_offset = (max_level as f64 * LEVEL_COL_STEP) * 0.5;

    let mut cards = Vec::with_capacity(snapshot.graph.len());
    let mut index_by_name: HashMap<String, usize> = HashMap::new();

    for (level, level_nodes) in &by_level {
        let count = level_nodes.len();
        let y_start = -((count.saturating_sub(1) as f64) * LEVEL_ROW_STEP) * 0.5 - DEFAULT_CARD_H * 0.5;
        let x = (*level as f64) * LEVEL_COL_STEP - x_center_offset - DEFAULT_CARD_W * 0.5;

        for (row, g) in level_nodes.iter().enumerate() {
            let default_rect = WorldRect::new(
                x,
                y_start + (row as f64) * LEVEL_ROW_STEP,
                DEFAULT_CARD_W,
                DEFAULT_CARD_H,
            );
            let rect = prev_rects.get(&g.node).copied().unwrap_or(default_rect);
            let st = status_by_name.get(g.node.as_str()).copied();

            let card_status = map_status(st, snapshot.andon.halted);
            let subtitle = format_subtitle(g, st);

            let mut card = CanvasCard::new(
                g.node.clone(),
                format!("taut::{}", g.node),
                subtitle,
                rect,
                card_status,
            );
            card.shader_id = status_shader;

            if let Some(s) = st {
                if let Some(pid) = s.pid {
                    card.badges.push(format!("pid {pid}"));
                } else if s.pinned {
                    card.badges.push("pinned".to_string());
                } else {
                    card.badges.push(format!("lvl {}", g.level));
                }
            } else {
                card.badges.push(format!("lvl {}", g.level));
            }

            // KPI Metrics (3 cards -> clean horizontal Row in Drape!)
            let cpu_str = st
                .and_then(|s| s.cpu_usage_usec)
                .map(format_cpu_usec)
                .unwrap_or_else(|| "0.0 ms".to_string());
            let mem_str = st
                .and_then(|s| s.memory_current)
                .map(format_bytes_mb)
                .unwrap_or_else(|| "0.0 MB".to_string());
            let lease_str = if let Some(tx) = st.and_then(|s| s.tx.as_deref()) {
                tx.split_whitespace().next().unwrap_or(tx).to_string()
            } else {
                format!("{} in", g.inbound_leases)
            };

            card.metrics = vec![
                CardMetric::new("CPU", cpu_str, Color::from_hex(0x38BDF8)),
                CardMetric::new("MEM", mem_str, Color::from_hex(0x22C55E)),
                CardMetric::new(
                    if st.and_then(|s| s.tx.as_ref()).is_some() {
                        "TX"
                    } else {
                        "LEASES"
                    },
                    lease_str,
                    Color::from_hex(0xF59E0B),
                ),
            ];

            // Live stderr / status lines inside the Micro code/log pane
            if let Some(lines) = snapshot.logs.get(&g.node) {
                card.code_lines = lines.clone();
            } else if let Some(err) = st.and_then(|s| s.last_error.as_ref()) {
                card.code_lines = vec![format!("ERROR: {err}")];
            } else if let Some(last) = st.and_then(|s| s.last_stderr.as_ref()) {
                card.code_lines = vec![last.clone()];
            } else {
                card.code_lines = vec![
                    format!("state: {}", st.map(|s| s.state.as_str()).unwrap_or("stopped")),
                    format!("gc_root: {}  reachable: {}", g.gc_root, g.gc_reachable),
                ];
            }

            let idx = cards.len();
            index_by_name.insert(g.node.clone(), idx);
            cards.push(card);
        }
    }

    // Build Bezier pull edges (active pulls bright amber/cyan; inactive declared pulls muted slate)
    let mut edges = Vec::new();
    let mut edge_meta = Vec::new();
    for g in &snapshot.graph {
        let Some(&from_idx) = index_by_name.get(&g.node) else {
            continue;
        };
        let active_set: HashSet<&str> = g.active_pulls.iter().map(String::as_str).collect();
        let mut all_targets: Vec<&str> = g.declared_pulls.iter().map(String::as_str).collect();
        for a in &g.active_pulls {
            if !all_targets.contains(&a.as_str()) {
                all_targets.push(a.as_str());
            }
        }
        for target in all_targets {
            let Some(&to_idx) = index_by_name.get(target) else {
                continue;
            };
            let is_active = active_set.contains(target);
            let color = if snapshot.andon.halted {
                Color::from_hex(0xEF4444)
            } else if is_active {
                Color::from_hex(0xF59E0B)
            } else {
                Color::from_hex(0x475569)
            };
            let thickness = if is_active { 3.5 } else { 1.8 };
            edges.push(CanvasEdge {
                from: from_idx,
                to: to_idx,
                color,
                thickness,
            });
            edge_meta.push(EdgeMeta {
                from_name: g.node.clone(),
                to_name: target.to_string(),
                from_idx,
                to_idx,
                active: is_active,
            });
        }
    }

    workspace.cards = cards;
    workspace.edges = edges;
    workspace.selected_card = prev_selected_id
        .and_then(|id| index_by_name.get(&id).copied())
        .or_else(|| (!workspace.cards.is_empty()).then_some(0));

    edge_meta
}

fn map_status(st: Option<&TautNodeStatus>, andon_halted: bool) -> CardStatus {
    if let Some(s) = st {
        if s.last_error.is_some() {
            return CardStatus::Fault;
        }
        if andon_halted {
            return CardStatus::Fault;
        }
        match s.state.as_str() {
            "running" => CardStatus::Running,
            "frozen" => CardStatus::Frozen,
            _ => CardStatus::Stopped,
        }
    } else if andon_halted {
        CardStatus::Fault
    } else {
        CardStatus::Stopped
    }
}

fn format_subtitle(g: &TautGraphNode, st: Option<&TautNodeStatus>) -> String {
    let root_tag = if g.gc_root { "gc root" } else if g.gc_reachable { "gc live" } else { "gc idle" };
    if let Some(snap) = st.and_then(|s| s.last_snapshot.as_deref()) {
        format!("lvl {} · {} · {}", g.level, root_tag, snap)
    } else {
        format!("lvl {} · {}", g.level, root_tag)
    }
}

fn format_cpu_usec(usec: u64) -> String {
    format!("{:.1} ms", usec as f64 / 1000.0)
}

fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}
