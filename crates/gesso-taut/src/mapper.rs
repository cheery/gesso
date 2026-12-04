//! Topological mapper projecting a `TautSnapshot` into a `gesso-layout` `SpatialWorkspace`.

use std::collections::{BTreeMap, HashMap, HashSet};

use gesso_core::{Color, ShaderId, WorldRect};
use gesso_layout::{CanvasCard, CanvasEdge, CardMetric, CardStatus, CodeLanguage, SpatialWorkspace};

use crate::protocol::{TautGraphNode, TautNodeStatus, TautSnapshot};
use crate::telemetry::TelemetryHistory;

const DEFAULT_CARD_W: f64 = 380.0;
const DEFAULT_CARD_H: f64 = 365.0;
const LEVEL_COL_STEP: f64 = 480.0;
const LEVEL_ROW_STEP: f64 = 415.0;

/// Controls what `Micro`-tier node cards display inside their Drape-solved detail pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MicroPaneMode {
    /// Compact `INSPECT` security/Landlock/port header followed by recent `LOGS` lines.
    #[default]
    Combined,
    /// Full `INSPECT` permission, Landlock RO/RW/exec, port/wire, budget, and TX details.
    Inspect,
    /// Live `LOGS <node>` stderr ring buffer only.
    Logs,
}

impl MicroPaneMode {
    pub fn next(self) -> Self {
        match self {
            Self::Combined => Self::Inspect,
            Self::Inspect => Self::Logs,
            Self::Logs => Self::Combined,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Combined => "All",
            Self::Inspect => "Insp",
            Self::Logs => "Logs",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EdgeMeta {
    pub from_name: String,
    pub to_name: String,
    pub from_idx: usize,
    pub to_idx: usize,
    pub active: bool,
}

/// Apply `snapshot` into `workspace` using default `MicroPaneMode::Combined`, preserving
/// any user-dragged card positions and sizes.
pub fn sync_snapshot_to_workspace(
    snapshot: &TautSnapshot,
    workspace: &mut SpatialWorkspace,
    status_shader: Option<ShaderId>,
) -> Vec<EdgeMeta> {
    sync_snapshot_to_workspace_with_mode(snapshot, workspace, status_shader, MicroPaneMode::Combined)
}

/// Apply `snapshot` into `workspace` with an explicit `MicroPaneMode`, preserving any
/// user-dragged card positions and sizes for nodes that already exist in `workspace`.
pub fn sync_snapshot_to_workspace_with_mode(
    snapshot: &TautSnapshot,
    workspace: &mut SpatialWorkspace,
    status_shader: Option<ShaderId>,
    pane_mode: MicroPaneMode,
) -> Vec<EdgeMeta> {
    sync_snapshot_to_workspace_full(snapshot, workspace, status_shader, pane_mode, None)
}

/// Severity threshold for live filtering in `Micro` node log panes (`SPEC-014`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogSeverityFilter {
    #[default]
    All,
    WarnPlus,
    ErrorOnly,
}

impl LogSeverityFilter {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::WarnPlus,
            Self::WarnPlus => Self::ErrorOnly,
            Self::ErrorOnly => Self::All,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::WarnPlus => "Warn+",
            Self::ErrorOnly => "Err",
        }
    }
}

/// Live substring + severity filter applied to `Micro` log panes across Taut cards.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogFilter {
    pub query: String,
    pub severity: LogSeverityFilter,
}

impl LogFilter {
    pub fn is_active(&self) -> bool {
        self.severity != LogSeverityFilter::All || !self.query.trim().is_empty()
    }

    pub fn matches(&self, line: &str) -> bool {
        let upper = line.to_ascii_uppercase();
        let sev_ok = match self.severity {
            LogSeverityFilter::All => true,
            LogSeverityFilter::WarnPlus => is_error_line(&upper) || is_warn_line(&upper),
            LogSeverityFilter::ErrorOnly => is_error_line(&upper),
        };
        if !sev_ok {
            return false;
        }
        let q = self.query.trim();
        if q.is_empty() {
            return true;
        }
        upper.contains(&q.to_ascii_uppercase())
    }

    /// Filter `lines` and return `(matching_lines, total_input_lines)`.
    pub fn filter_lines(&self, lines: &[String]) -> (Vec<String>, usize) {
        let total = lines.len();
        if !self.is_active() {
            return (lines.to_vec(), total);
        }
        let matched = lines
            .iter()
            .filter(|l| self.matches(l))
            .cloned()
            .collect();
        (matched, total)
    }

    pub fn badge_summary(&self) -> String {
        let q = self.query.trim();
        if q.is_empty() {
            self.severity.short_label().to_string()
        } else {
            format!("{} \"{}\"", self.severity.short_label(), q)
        }
    }
}

fn is_error_line(upper: &str) -> bool {
    upper.contains("ERROR")
        || upper.contains("ERR:")
        || upper.contains("[ERR")
        || upper.contains("FATAL")
        || upper.contains("FAULT")
        || upper.contains("ANDON")
        || upper.contains("DENIED")
        || upper.contains("FAIL")
        || upper.contains("[HIGH]")
        || upper.contains("REJECTED")
}

fn is_warn_line(upper: &str) -> bool {
    upper.contains("WARN")
        || upper.contains("RETRY")
        || upper.contains("STALE")
        || upper.contains("FROZEN")
}

/// Apply `snapshot` + optional `TelemetryHistory` sparklines into `workspace`.
pub fn sync_snapshot_to_workspace_full(
    snapshot: &TautSnapshot,
    workspace: &mut SpatialWorkspace,
    status_shader: Option<ShaderId>,
    pane_mode: MicroPaneMode,
    telemetry: Option<&TelemetryHistory>,
) -> Vec<EdgeMeta> {
    sync_snapshot_to_workspace_with_filter(
        snapshot,
        workspace,
        status_shader,
        pane_mode,
        telemetry,
        None,
    )
}

/// Apply `snapshot` + optional `TelemetryHistory` + optional `LogFilter` into `workspace`.
pub fn sync_snapshot_to_workspace_with_filter(
    snapshot: &TautSnapshot,
    workspace: &mut SpatialWorkspace,
    status_shader: Option<ShaderId>,
    pane_mode: MicroPaneMode,
    telemetry: Option<&TelemetryHistory>,
    log_filter: Option<&LogFilter>,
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
        let y_start =
            -((count.saturating_sub(1) as f64) * LEVEL_ROW_STEP) * 0.5 - DEFAULT_CARD_H * 0.5;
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
            let insp = snapshot.inspect.get(&g.node);

            let card_status = map_status(st, snapshot.andon.halted);
            let subtitle = format_subtitle(g, st, insp);

            let mut card = CanvasCard::new(
                g.node.clone(),
                format!("taut::{}", g.node),
                subtitle,
                rect,
                card_status,
            );
            card.shader_id = status_shader;
            card.read_only_code = true;
            card.code_language = CodeLanguage::Log;

            // ExtraBadge(0) is a clickable PIN / PINNED pill in Meso & Micro card headers!
            let is_pinned = st.is_some_and(|s| s.pinned) || g.gc_root;
            if is_pinned {
                card.badges.push("PINNED".to_string());
                card.extra_badge_accent = Some(Color::from_hex(0x38BDF8));
            } else {
                card.badges.push("PIN +".to_string());
                card.extra_badge_accent = Some(Color::from_hex(0x64748B));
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

            if let Some(hist) = telemetry {
                card.sparklines =
                    hist.sparkline_series_for(&g.node, card_status == CardStatus::Fault);
            }

            // Build Micro detail pane lines according to MicroPaneMode (INSPECT + LOGS)
            let log_lines: Vec<String> = if let Some(lines) = snapshot.logs.get(&g.node) {
                lines.clone()
            } else if let Some(err) = st.and_then(|s| s.last_error.as_ref()) {
                vec![format!("ERROR: {err}")]
            } else if let Some(last) = st.and_then(|s| s.last_stderr.as_ref()) {
                vec![last.clone()]
            } else {
                vec![format!(
                    "state: {} | gc_root: {} reachable: {}",
                    st.map(|s| s.state.as_str()).unwrap_or("stopped"),
                    g.gc_root,
                    g.gc_reachable
                )]
            };

            let active_filter = log_filter.filter(|f| f.is_active());
            let display_logs: Vec<String> = if let Some(filter) = active_filter {
                let (matched, total) = filter.filter_lines(&log_lines);
                let mut out = Vec::with_capacity(matched.len() + 2);
                out.push(format!(
                    "=== LOG FILTER [{}] ({}/{total}) ===",
                    filter.badge_summary(),
                    matched.len()
                ));
                if matched.is_empty() {
                    out.push(format!("(0/{total} matching lines)"));
                } else {
                    out.extend(matched);
                }
                out
            } else {
                log_lines
            };

            card.code_lines = match pane_mode {
                MicroPaneMode::Logs => display_logs,
                MicroPaneMode::Inspect => {
                    if let Some(info) = insp {
                        info.format_micro_lines(false)
                    } else {
                        vec![
                            format!("INSPECT unavailable for {}", g.node),
                            format!("gc_root: {} | leases: {}", g.gc_root, g.inbound_leases),
                        ]
                    }
                }
                MicroPaneMode::Combined => {
                    let mut lines = Vec::new();
                    if let Some(info) = insp {
                        lines.extend(info.format_micro_lines(true));
                    }
                    if active_filter.is_some() {
                        for l in display_logs.iter().take(5) {
                            lines.push(l.clone());
                        }
                    } else {
                        let tail_start = display_logs.len().saturating_sub(3);
                        for l in &display_logs[tail_start..] {
                            lines.push(l.clone());
                        }
                    }
                    if lines.is_empty() {
                        lines.push("idle".to_string());
                    }
                    lines
                }
            };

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

fn format_subtitle(
    g: &TautGraphNode,
    st: Option<&TautNodeStatus>,
    insp: Option<&crate::protocol::TautNodeInspect>,
) -> String {
    let mut parts = vec![format!("lvl {}", g.level)];
    if let Some(pid) = st.and_then(|s| s.pid) {
        parts.push(format!("pid {pid}"));
    }
    if let Some(info) = insp {
        parts.push(info.net_summary());
    } else if g.gc_root {
        parts.push("gc root".to_string());
    }
    if let Some(snap) = st.and_then(|s| s.last_snapshot.as_deref()) {
        parts.push(snap.to_string());
    }
    parts.join(" · ")
}

fn format_cpu_usec(usec: u64) -> String {
    format!("{:.1} ms", usec as f64 / 1000.0)
}

fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}
