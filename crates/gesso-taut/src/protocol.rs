//! Plain-text card protocol parser and deterministic offline fixtures for Taut.
//!
//! Mirrors Taut's `AF_UNIX` `SOCK_SEQPACKET` `key: value` card wire format
//! (`STATUS`, `GRAPH`, `INSPECT`, `REVIEWS`, `REVIEW <id>`, `DIFF`, `SNAPSHOTS`,
//! `FAULTS`, `ANDON`, `LOGS`, and live `WATCH` events).

use std::collections::BTreeMap;

/// Parse `\n\n`-separated Taut plain-text cards into ordered `key -> value` maps.
/// Indented continuation lines (e.g. `stderr_tail:`) are joined with `\n`.
pub fn parse_cards(raw: &str) -> Vec<BTreeMap<String, String>> {
    let mut cards = Vec::new();
    for chunk in raw.trim().split("\n\n") {
        let trimmed = chunk.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        let mut last_key: Option<String> = None;
        for line in trimmed.lines() {
            if line.starts_with("  ") {
                if let Some(ref k) = last_key {
                    let entry = map.entry(k.clone()).or_default();
                    if !entry.is_empty() {
                        entry.push('\n');
                    }
                    entry.push_str(line.trim());
                }
                continue;
            }
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_string();
                let val = v.trim().to_string();
                map.insert(key.clone(), val);
                last_key = Some(key);
            }
        }
        if !map.is_empty() {
            cards.push(map);
        }
    }
    cards
}

/// Parse `\n\n`-separated cards preserving repeated keys (such as multiple `warning:` lines in `DIFF`).
fn parse_card_pairs(chunk: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for line in chunk.trim().lines() {
        if line.starts_with("  ") {
            if let Some((_, val)) = pairs.last_mut() {
                if !val.is_empty() {
                    val.push('\n');
                }
                val.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            pairs.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    pairs
}

fn parse_csv_list(raw: Option<&String>) -> Vec<String> {
    let Some(s) = raw else {
        return Vec::new();
    };
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("any") {
        return Vec::new();
    }
    t.split(',')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn parse_semicolon_list(raw: Option<&String>) -> Vec<String> {
    let Some(s) = raw else {
        return Vec::new();
    };
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    t.split(';')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn parse_u16_list(raw: Option<&String>) -> Vec<u16> {
    parse_csv_list(raw)
        .into_iter()
        .filter_map(|s| s.parse::<u16>().ok())
        .collect()
}

fn opt_non_none(raw: Option<&String>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(s.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautNodeStatus {
    pub node: String,
    pub state: String,
    pub pid: Option<u32>,
    pub pinned: bool,
    pub leases: usize,
    pub memory_current: Option<u64>,
    pub memory_max: Option<u64>,
    pub cpu_usage_usec: Option<u64>,
    pub tx: Option<String>,
    pub last_snapshot: Option<String>,
    pub stderr_lines: usize,
    pub last_stderr: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautStatusSnapshot {
    pub backend: String,
    pub andon_summary: String,
    pub wip: String,
    pub faults: usize,
    pub pending_reviews: usize,
    pub last_fault: Option<String>,
    pub nodes: Vec<TautNodeStatus>,
}

pub fn parse_status(raw: &str) -> Result<TautStatusSnapshot, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let cards = parse_cards(raw);
    let header = cards
        .first()
        .ok_or_else(|| "Empty STATUS response".to_string())?;

    let backend = header
        .get("backend")
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let andon_summary = header
        .get("andon")
        .cloned()
        .unwrap_or_else(|| "clear".to_string());
    let wip = header
        .get("wip")
        .cloned()
        .unwrap_or_else(|| "0/unlimited".to_string());
    let faults = header
        .get("faults")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let pending_reviews = header
        .get("pending_reviews")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let last_fault = header.get("last_fault").cloned();

    let mut nodes = Vec::new();
    for card in cards.iter().skip(1) {
        let Some(name) = card.get("node") else {
            continue;
        };
        nodes.push(TautNodeStatus {
            node: name.clone(),
            state: card
                .get("state")
                .cloned()
                .unwrap_or_else(|| "stopped".to_string()),
            pid: card.get("pid").and_then(|s| s.parse().ok()),
            pinned: card.get("pinned").is_some_and(|s| s == "true"),
            leases: card.get("leases").and_then(|s| s.parse().ok()).unwrap_or(0),
            memory_current: card.get("memory_current").and_then(|s| s.parse().ok()),
            memory_max: card.get("memory_max").and_then(|s| s.parse().ok()),
            cpu_usage_usec: card.get("cpu_usage_usec").and_then(|s| s.parse().ok()),
            tx: card.get("tx").cloned(),
            last_snapshot: card.get("last_snapshot").cloned(),
            stderr_lines: card
                .get("stderr_lines")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            last_stderr: card.get("last_stderr").cloned(),
            last_error: card.get("last_error").cloned(),
        });
    }

    Ok(TautStatusSnapshot {
        backend,
        andon_summary,
        wip,
        faults,
        pending_reviews,
        last_fault,
        nodes,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautGraphNode {
    pub node: String,
    pub level: usize,
    pub gc_root: bool,
    pub gc_reachable: bool,
    pub declared_pulls: Vec<String>,
    pub active_pulls: Vec<String>,
    pub inbound_leases: usize,
}

pub fn parse_graph(raw: &str) -> Result<Vec<TautGraphNode>, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let mut out = Vec::new();
    for card in parse_cards(raw) {
        let Some(name) = card.get("node") else {
            continue;
        };
        out.push(TautGraphNode {
            node: name.clone(),
            level: card.get("level").and_then(|s| s.parse().ok()).unwrap_or(0),
            gc_root: card.get("gc_root").is_some_and(|s| s == "true"),
            gc_reachable: card.get("gc_reachable").is_some_and(|s| s == "true"),
            declared_pulls: parse_csv_list(card.get("declared_pulls")),
            active_pulls: parse_csv_list(card.get("active_pulls")),
            inbound_leases: card
                .get("inbound_leases")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautNodeInspect {
    pub node: String,
    pub state: String,
    pub pid: Option<u32>,
    pub pinned: bool,
    pub cooldown_ms: Option<u64>,
    pub cmd: String,
    pub sha256: String,
    pub bundle: Option<String>,
    pub sandbox: String,
    pub seccomp: String,
    pub allow_tcp: bool,
    pub tcp_bind: Vec<u16>,
    pub tcp_connect: Vec<u16>,
    pub permissions: String,
    pub state_dir: Option<String>,
    pub snapshot_exclude: Vec<String>,
    pub effective_exec_paths: Vec<String>,
    pub effective_ro_paths: Vec<String>,
    pub effective_rw_paths: Vec<String>,
    pub declared_pulls: Vec<String>,
    pub inbound_leases: String,
    pub in_ports: Vec<String>,
    pub out_ports: Vec<String>,
    pub wires: Vec<String>,
    pub memory_max: String,
    pub pids_max: String,
    pub cpu_max: String,
    pub andon_on_crash: bool,
    pub andon_on_reject: bool,
    pub tx: Option<String>,
    pub last_snapshot: Option<String>,
    pub recent_faults: usize,
    pub latest_fault: Option<String>,
}

impl TautNodeInspect {
    /// Concise network access label (`tcp:ALL`, `tcp:bind 8080`, or `offline`).
    pub fn net_summary(&self) -> String {
        if self.allow_tcp {
            "tcp:ALL".to_string()
        } else if !self.tcp_bind.is_empty() || !self.tcp_connect.is_empty() {
            let mut bits = Vec::new();
            if !self.tcp_bind.is_empty() {
                let p: Vec<String> = self.tcp_bind.iter().map(u16::to_string).collect();
                bits.push(format!("bind:{}", p.join(",")));
            }
            if !self.tcp_connect.is_empty() {
                let p: Vec<String> = self.tcp_connect.iter().map(u16::to_string).collect();
                bits.push(format!("conn:{}", p.join(",")));
            }
            format!("tcp({})", bits.join(" "))
        } else {
            "offline".to_string()
        }
    }

    /// Format permission, Landlock, port, and budget lines for `Micro` canvas cards.
    pub fn format_micro_lines(&self, compact: bool) -> Vec<String> {
        let mut lines = Vec::new();
        lines.push(format!(
            "sec: {}+{} | {}",
            self.sandbox,
            self.seccomp,
            self.net_summary()
        ));

        let rw_short = if self.effective_rw_paths.is_empty() {
            "RO-only".to_string()
        } else {
            self.effective_rw_paths
                .iter()
                .map(|p| shorten_path(p))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let ro_short = if self.effective_ro_paths.is_empty() {
            "none".to_string()
        } else if compact && self.effective_ro_paths.len() > 2 {
            format!("{} paths", self.effective_ro_paths.len())
        } else {
            self.effective_ro_paths
                .iter()
                .map(|p| shorten_path(p))
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!("landlock rw:[{rw_short}] ro:[{ro_short}]"));

        if !self.in_ports.is_empty() || !self.out_ports.is_empty() {
            let inp = if self.in_ports.is_empty() {
                "-".to_string()
            } else {
                self.in_ports.join(",")
            };
            let outp = if self.out_ports.is_empty() {
                "-".to_string()
            } else {
                self.out_ports.join(",")
            };
            lines.push(format!(
                "ports: in[{inp}] out[{outp}] | mem:{}",
                format_limit_short(&self.memory_max)
            ));
        } else {
            lines.push(format!(
                "limits: mem={} pids={} cpu={}",
                format_limit_short(&self.memory_max),
                self.pids_max,
                self.cpu_max
            ));
        }

        if compact {
            return lines;
        }

        if !self.wires.is_empty() {
            lines.push(format!("wires: {}", self.wires.join("; ")));
        }
        if !self.effective_exec_paths.is_empty() {
            let execs = self
                .effective_exec_paths
                .iter()
                .map(|p| shorten_path(p))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("exec: [{execs}]"));
        }
        if !self.permissions.is_empty() {
            lines.push(format!("perm: {}", self.permissions));
        }
        let sha_short = if self.sha256.len() > 14 && self.sha256 != "unpinned" {
            format!("{}..", &self.sha256[..12])
        } else {
            self.sha256.clone()
        };
        lines.push(format!("cmd: {} ({sha_short})", self.cmd));
        if let Some(ref sd) = self.state_dir {
            lines.push(format!("state_dir: {}", shorten_path(sd)));
        }
        let tx_s = self.tx.as_deref().unwrap_or("none");
        let snap_s = self.last_snapshot.as_deref().unwrap_or("none");
        lines.push(format!(
            "tx: {tx_s} | snap: {snap_s} | faults: {}",
            self.recent_faults
        ));
        if let Some(ref lf) = self.latest_fault {
            lines.push(format!("latest_fault: {lf}"));
        }
        lines
    }
}

fn shorten_path(p: &str) -> String {
    if p.len() <= 16 {
        return p.to_string();
    }
    let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        format!("../{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        p.to_string()
    }
}

fn format_limit_short(raw: &str) -> String {
    if let Ok(bytes) = raw.parse::<u64>() {
        if bytes >= 1024 * 1024 {
            return format!("{}M", bytes / (1024 * 1024));
        }
        if bytes >= 1024 {
            return format!("{}K", bytes / 1024);
        }
    }
    raw.to_string()
}

pub fn parse_inspect(raw: &str) -> Result<TautNodeInspect, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let cards = parse_cards(raw);
    let card = cards
        .first()
        .ok_or_else(|| "Empty INSPECT response".to_string())?;
    let node = card
        .get("node")
        .cloned()
        .ok_or_else(|| "INSPECT response missing 'node'".to_string())?;

    Ok(TautNodeInspect {
        node,
        state: card
            .get("state")
            .cloned()
            .unwrap_or_else(|| "stopped".to_string()),
        pid: card.get("pid").and_then(|s| s.parse().ok()),
        pinned: card.get("pinned").is_some_and(|s| s == "true"),
        cooldown_ms: card.get("cooldown_ms").and_then(|s| s.parse().ok()),
        cmd: card.get("cmd").cloned().unwrap_or_default(),
        sha256: card
            .get("sha256")
            .cloned()
            .unwrap_or_else(|| "unpinned".to_string()),
        bundle: opt_non_none(card.get("bundle")),
        sandbox: card
            .get("sandbox")
            .cloned()
            .unwrap_or_else(|| "landlock".to_string()),
        seccomp: card
            .get("seccomp")
            .cloned()
            .unwrap_or_else(|| "baseline".to_string()),
        allow_tcp: card.get("allow_tcp").is_some_and(|s| s == "true"),
        tcp_bind: parse_u16_list(card.get("tcp_bind")),
        tcp_connect: parse_u16_list(card.get("tcp_connect")),
        permissions: card.get("permissions").cloned().unwrap_or_default(),
        state_dir: opt_non_none(card.get("state_dir")),
        snapshot_exclude: parse_csv_list(card.get("snapshot_exclude")),
        effective_exec_paths: parse_csv_list(card.get("effective_exec_paths")),
        effective_ro_paths: parse_csv_list(card.get("effective_ro_paths")),
        effective_rw_paths: parse_csv_list(card.get("effective_rw_paths")),
        declared_pulls: parse_csv_list(card.get("declared_pulls")),
        inbound_leases: card
            .get("inbound_leases")
            .cloned()
            .unwrap_or_else(|| "0 (none)".to_string()),
        in_ports: parse_csv_list(card.get("in_ports")),
        out_ports: parse_csv_list(card.get("out_ports")),
        wires: parse_semicolon_list(card.get("wires")),
        memory_max: card
            .get("memory_max")
            .cloned()
            .unwrap_or_else(|| "unlimited".to_string()),
        pids_max: card
            .get("pids_max")
            .cloned()
            .unwrap_or_else(|| "unlimited".to_string()),
        cpu_max: card
            .get("cpu_max")
            .cloned()
            .unwrap_or_else(|| "unlimited".to_string()),
        andon_on_crash: card.get("andon_on_crash").is_some_and(|s| s == "true"),
        andon_on_reject: card.get("andon_on_reject").is_some_and(|s| s == "true"),
        tx: opt_non_none(card.get("tx").or_else(|| card.get("active_tx"))),
        last_snapshot: opt_non_none(card.get("last_snapshot")),
        recent_faults: card
            .get("recent_faults")
            .or_else(|| card.get("fault_count"))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        latest_fault: opt_non_none(card.get("latest_fault").or_else(|| card.get("last_fault"))),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautSnapshotEntry {
    pub snap_id: String,
    pub node: String,
    pub label: String,
    pub files: usize,
    pub bytes: u64,
}

pub fn parse_snapshots(raw: &str) -> Result<Vec<TautSnapshotEntry>, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let mut out = Vec::new();
    for card in parse_cards(raw) {
        let Some(snap_id) = card.get("snap_id") else {
            continue;
        };
        out.push(TautSnapshotEntry {
            snap_id: snap_id.clone(),
            node: card.get("node").cloned().unwrap_or_default(),
            label: card
                .get("label")
                .cloned()
                .unwrap_or_else(|| "manual".to_string()),
            files: card.get("files").and_then(|s| s.parse().ok()).unwrap_or(0),
            bytes: card.get("bytes").and_then(|s| s.parse().ok()).unwrap_or(0),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautFaultEntry {
    pub seq: u64,
    pub source: String,
    pub kind: String,
    pub message: String,
    pub stderr_tail: Vec<String>,
}

pub fn parse_faults(raw: &str) -> Result<Vec<TautFaultEntry>, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let mut out = Vec::new();
    for card in parse_cards(raw) {
        let Some(seq_str) = card.get("fault") else {
            continue;
        };
        let Ok(seq) = seq_str.parse::<u64>() else {
            continue;
        };
        let stderr_tail = card
            .get("stderr_tail")
            .map(|s| {
                s.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        out.push(TautFaultEntry {
            seq,
            source: card
                .get("source")
                .cloned()
                .unwrap_or_else(|| "supervisor".to_string()),
            kind: card
                .get("kind")
                .cloned()
                .unwrap_or_else(|| "error".to_string()),
            message: card.get("message").cloned().unwrap_or_default(),
            stderr_tail,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautNodeDiff {
    pub node: String,
    pub change: String,
    pub changes: String,
    pub permissions: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautDiffReport {
    pub status: String,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub risk_level: String,
    pub escalations: usize,
    pub wip_limit: Option<String>,
    pub wip_check: Option<String>,
    pub wires_added: Vec<String>,
    pub wires_removed: Vec<String>,
    pub unchanged_nodes: Vec<String>,
    pub nodes: Vec<TautNodeDiff>,
}

pub fn parse_diff(raw: &str) -> Result<TautDiffReport, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let chunks: Vec<&str> = raw
        .trim()
        .split("\n\n")
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect();
    let Some(first_chunk) = chunks.first() else {
        return Err("Empty DIFF response".to_string());
    };
    let header_pairs = parse_card_pairs(first_chunk);
    let mut header: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in header_pairs {
        header.insert(k, v);
    }
    let status = header
        .get("diff")
        .cloned()
        .ok_or_else(|| "DIFF response missing 'diff' header".to_string())?;

    let mut nodes = Vec::new();
    for chunk in chunks.iter().skip(1) {
        let pairs = parse_card_pairs(chunk);
        let mut node_name = None;
        let mut change = String::new();
        let mut changes = String::new();
        let mut permissions = String::new();
        let mut warnings = Vec::new();
        for (k, v) in pairs {
            match k.as_str() {
                "node" => node_name = Some(v),
                "change" => change = v,
                "changes" => changes = v,
                "permissions" => permissions = v,
                "warning" => warnings.push(v),
                _ => {}
            }
        }
        if let Some(node) = node_name {
            nodes.push(TautNodeDiff {
                node,
                change,
                changes,
                permissions,
                warnings,
            });
        }
    }

    Ok(TautDiffReport {
        status,
        added: header.get("added").and_then(|s| s.parse().ok()).unwrap_or(0),
        updated: header
            .get("updated")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        removed: header
            .get("removed")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        unchanged: header
            .get("unchanged")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        risk_level: header
            .get("risk_level")
            .cloned()
            .unwrap_or_else(|| "none".to_string()),
        escalations: header
            .get("escalations")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        wip_limit: header.get("wip_limit").cloned(),
        wip_check: header.get("wip_check").cloned(),
        wires_added: parse_csv_list(header.get("wires_added")),
        wires_removed: parse_csv_list(header.get("wires_removed")),
        unchanged_nodes: parse_csv_list(header.get("unchanged_nodes")),
        nodes,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautReviewItem {
    pub review_id: u64,
    pub status: String,
    pub kind: String,
    pub source: String,
    pub summary: String,
    pub risk_level: Option<String>,
    pub canvas_path: Option<String>,
    pub escalations: usize,
    pub detail: Option<String>,
    pub resolution: Option<String>,
}

fn parse_review_map(card: &BTreeMap<String, String>) -> Option<TautReviewItem> {
    let review_id = card.get("review_id")?.parse::<u64>().ok()?;
    Some(TautReviewItem {
        review_id,
        status: card
            .get("status")
            .cloned()
            .unwrap_or_else(|| "pending".to_string()),
        kind: card
            .get("kind")
            .cloned()
            .unwrap_or_else(|| "decision".to_string()),
        source: card
            .get("source")
            .cloned()
            .unwrap_or_else(|| "agent".to_string()),
        summary: card.get("summary").cloned().unwrap_or_default(),
        risk_level: card.get("risk_level").cloned(),
        canvas_path: card.get("canvas_path").cloned(),
        escalations: card
            .get("escalations")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        detail: card.get("detail").cloned(),
        resolution: card.get("resolution").cloned(),
    })
}

pub fn parse_reviews(raw: &str) -> Result<Vec<TautReviewItem>, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let mut out = Vec::new();
    for card in parse_cards(raw) {
        if let Some(item) = parse_review_map(&card) {
            out.push(item);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautReviewDetail {
    pub review: TautReviewItem,
    pub diff: Option<TautDiffReport>,
}

pub fn parse_review_detail(raw: &str) -> Result<TautReviewDetail, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let trimmed = raw.trim();
    let (head, tail) = match trimmed.split_once("\n\n") {
        Some((h, t)) => (h, Some(t.trim())),
        None => (trimmed, None),
    };
    let head_cards = parse_cards(head);
    let review = head_cards
        .first()
        .and_then(parse_review_map)
        .ok_or_else(|| "REVIEW response missing review_id".to_string())?;
    let diff = match tail {
        Some(t) if t.starts_with("diff:") => Some(parse_diff(t)?),
        _ => None,
    };
    Ok(TautReviewDetail { review, diff })
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TautAndonState {
    pub halted: bool,
    pub source: String,
    pub reason: String,
    pub frozen_nodes: Vec<String>,
}

pub fn parse_andon(raw: &str) -> Result<TautAndonState, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let cards = parse_cards(raw);
    let Some(card) = cards.first() else {
        return Ok(TautAndonState::default());
    };
    let halted = card
        .get("andon")
        .is_some_and(|v| v.starts_with("halted"));
    Ok(TautAndonState {
        halted,
        source: card.get("source").cloned().unwrap_or_default(),
        reason: card.get("reason").cloned().unwrap_or_default(),
        frozen_nodes: parse_csv_list(card.get("frozen_nodes")),
    })
}

pub fn parse_logs(raw: &str) -> Vec<String> {
    if raw.starts_with("ERR ") {
        return Vec::new();
    }
    if let Some((_header, body)) = raw.split_once("\n\n") {
        body.lines()
            .map(ToOwned::to_owned)
            .filter(|l| !l.trim().is_empty())
            .collect()
    } else {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TautEvent {
    pub seq: u64,
    pub event: String,
    pub node: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub detail: Option<String>,
}

impl TautEvent {
    pub fn short_line(&self) -> String {
        if let (Some(f), Some(t)) = (&self.from, &self.to) {
            format!("#{} {} {} -> {}", self.seq, self.event, f, t)
        } else if let Some(n) = &self.node {
            if let Some(d) = &self.detail {
                format!("#{} {} {} ({})", self.seq, self.event, n, d)
            } else {
                format!("#{} {} {}", self.seq, self.event, n)
            }
        } else if let Some(d) = &self.detail {
            format!("#{} {} {}", self.seq, self.event, d)
        } else {
            format!("#{} {}", self.seq, self.event)
        }
    }
}

pub fn parse_event(raw: &str) -> Option<TautEvent> {
    let cards = parse_cards(raw);
    let card = cards.first()?;
    let event = card.get("event")?.clone();
    let seq = card.get("seq").and_then(|s| s.parse().ok()).unwrap_or(0);
    let detail = card
        .get("reason")
        .or_else(|| card.get("summary"))
        .or_else(|| card.get("tx_id"))
        .or_else(|| card.get("snap_id"))
        .cloned();
    Some(TautEvent {
        seq,
        event,
        node: card.get("node").cloned(),
        from: card.get("from").cloned(),
        to: card.get("to").cloned(),
        detail,
    })
}

/// Complete coherent Taut supervisor snapshot rendered on the Gesso canvas.
#[derive(Debug, Clone)]
pub struct TautSnapshot {
    pub status: TautStatusSnapshot,
    pub graph: Vec<TautGraphNode>,
    pub inspect: BTreeMap<String, TautNodeInspect>,
    pub snapshots: BTreeMap<String, Vec<TautSnapshotEntry>>,
    pub faults: Vec<TautFaultEntry>,
    pub reviews: Vec<TautReviewItem>,
    pub active_diff: Option<TautDiffReport>,
    pub diff_source_label: Option<String>,
    pub diff_canvas_path: Option<String>,
    pub andon: TautAndonState,
    pub logs: BTreeMap<String, Vec<String>>,
    pub recent_events: Vec<TautEvent>,
}

impl TautSnapshot {
    pub fn pending_reviews(&self) -> Vec<&TautReviewItem> {
        self.reviews
            .iter()
            .filter(|r| r.status == "pending")
            .collect()
    }
}

/// Authentic 4-node Lingua Franca Diamond Reactor fixture (`source -> left, right -> sink`)
/// parsed through the exact same `parse_*` routines as live Taut sockets.
pub fn demo_diamond_snapshot(andon_halted: bool) -> TautSnapshot {
    let status_raw = if andon_halted {
        "\
backend: cgroup-v2 (rootless)
andon: halted (right: memory_max OOM threshold exceeded)
wip: 2/4
faults: 1
pending_reviews: 1
last_fault: [right/oom_killed] memory.max 16777216 exceeded

node: source
state: frozen
pid: 4102
pinned: true
leases: 0
memory_current: 9437184
memory_max: 33554432
cpu_usage_usec: 1840
last_snapshot: snap-004

node: left
state: frozen
pid: 4109
pinned: false
leases: 1
memory_current: 11534336
memory_max: 33554432
cpu_usage_usec: 3120
tx: tx-12 (base=snap-003)

node: right
state: frozen
pid: 4114
pinned: false
leases: 1
memory_current: 16711680
memory_max: 16777216
cpu_usage_usec: 9850
last_error: oom_killed (cgroup memory.max)

node: sink
state: frozen
pid: 4121
pinned: true
leases: 2
memory_current: 7340032
memory_max: 33554432
cpu_usage_usec: 940
last_snapshot: snap-009"
    } else {
        "\
backend: cgroup-v2 (rootless)
andon: clear
wip: 2/4
faults: 0
pending_reviews: 1

node: source
state: running
pid: 4102
pinned: true
leases: 0
memory_current: 9437184
memory_max: 33554432
cpu_usage_usec: 1840
last_snapshot: snap-004

node: left
state: running
pid: 4109
pinned: false
leases: 1
memory_current: 11534336
memory_max: 33554432
cpu_usage_usec: 3120
tx: tx-12 (base=snap-003)

node: right
state: running
pid: 4114
pinned: false
leases: 1
memory_current: 8388608
memory_max: 16777216
cpu_usage_usec: 2460

node: sink
state: frozen
pid: 4121
pinned: true
leases: 2
memory_current: 7340032
memory_max: 33554432
cpu_usage_usec: 940
last_snapshot: snap-009"
    };

    let graph_raw = "\
node: source
level: 0
gc_root: true
gc_reachable: true
declared_pulls: left, right
active_pulls: left, right
inbound_leases: 0

node: left
level: 1
gc_root: false
gc_reachable: true
declared_pulls: sink
active_pulls: sink
inbound_leases: 1

node: right
level: 1
gc_root: false
gc_reachable: true
declared_pulls: sink
active_pulls: none
inbound_leases: 1

node: sink
level: 2
gc_root: true
gc_reachable: true
declared_pulls: none
active_pulls: none
inbound_leases: 2";

    let reviews_raw = "\
reviews: 1
pending: 1

review_id: 1
status: pending
kind: reload
source: agy
summary: Raise right memory_max 16M -> 64M & bind localhost:8080 on source
canvas_path: /home/henri/taut/examples/diamond.canvas
risk_level: warn
escalations: 2";

    let review_detail_raw = "\
review_id: 1
status: pending
kind: reload
source: agy
summary: Raise right memory_max 16M -> 64M & bind localhost:8080 on source
canvas_path: /home/henri/taut/examples/diamond.canvas
risk_level: warn
escalations: 2

diff: changes_detected
added: 0
updated: 2
removed: 0
unchanged: 2
risk_level: warn
escalations: 2
unchanged_nodes: left, sink

node: right
change: updated
changes: memory_max: 16777216 -> 67108864
permissions: internet: blocked; isolation: strict (landlock + seccomp-pure); writes: private folder only (/var/lib/taut/right); can_call: sink; integrity: pinned sha256:9f2a10c4..
warning: [WARN] memory_max raised 4x (16M -> 64M)

node: source
change: updated
changes: tcp_bind: none -> 8080
permissions: internet: port-scoped (bind 8080; other TCP blocked); isolation: standard (landlock + seccomp-baseline); writes: private folder only (/var/lib/taut/source); can_call: left, right; integrity: pinned sha256:4a8d02e1..
warning: [WARN] opens localhost TCP bind port 8080";

    let andon_raw = if andon_halted {
        "\
andon: halted
source: right
reason: memory_max OOM threshold exceeded
frozen_nodes: source, left, right, sink"
    } else {
        "andon: clear"
    };

    let faults_raw = if andon_halted {
        "\
fault: 1
source: right
kind: oom_killed
message: cgroup memory.max 16777216 exceeded during react(0,0)
stderr_tail:
  [00:02] WARN rss 15.9M / 16.0M
  [00:03] ANDON: cgroup memory.max exceeded -> frozen"
    } else {
        "faults: 0"
    };

    let mut inspect = BTreeMap::new();
    for raw in [
        "\
node: source
state: running
pid: 4102
pinned: true
cooldown_ms: 250
cmd: /usr/local/bin/diamond_source --rate 10
sha256: 4a8d02e1f91b33c48a77e12d
sandbox: landlock
seccomp: baseline
allow_tcp: false
tcp_bind: 8080
permissions: internet: port-scoped (bind 8080; other TCP blocked); isolation: standard (landlock + seccomp-baseline); writes: private folder only (/var/lib/taut/source)
state_dir: /var/lib/taut/source
effective_exec_paths: /usr/local/bin, /usr/lib
effective_ro_paths: /etc/ld.so.cache, /usr/lib
effective_rw_paths: /var/lib/taut/source
declared_pulls: left, right
inbound_leases: 0 (none)
out_ports: x:int
wires: source.x -> left.in; source.x -> right.in
memory_max: 33554432
pids_max: 16
cpu_max: 50000 100000
andon_on_crash: true
andon_on_reject: false
last_snapshot: snap-004
recent_faults: 0",
        "\
node: left
state: running
pid: 4109
pinned: false
cooldown_ms: 250
cmd: /usr/local/bin/diamond_left
sha256: 7b11c0a3e20944dd18bc9012
sandbox: landlock
seccomp: pure
allow_tcp: false
permissions: internet: blocked; isolation: strict (landlock + seccomp-pure); writes: private folder only (/var/lib/taut/left)
state_dir: /var/lib/taut/left
effective_exec_paths: /usr/local/bin
effective_ro_paths: /usr/lib
effective_rw_paths: /var/lib/taut/left
declared_pulls: sink
inbound_leases: 1 (source)
in_ports: in:int
out_ports: out:int
wires: source.x -> left.in; left.out -> sink.a
memory_max: 33554432
pids_max: 8
cpu_max: 40000 100000
andon_on_crash: true
andon_on_reject: false
tx: tx-12 (base=snap-003)
last_snapshot: snap-003
recent_faults: 0",
        "\
node: right
state: running
pid: 4114
pinned: false
cooldown_ms: 250
cmd: /usr/local/bin/diamond_right
sha256: 9f2a10c4d77b2101a08e5120
sandbox: landlock
seccomp: pure
allow_tcp: false
permissions: internet: blocked; isolation: strict (landlock + seccomp-pure); writes: private folder only (/var/lib/taut/right)
state_dir: /var/lib/taut/right
effective_exec_paths: /usr/local/bin
effective_ro_paths: /usr/lib
effective_rw_paths: /var/lib/taut/right
declared_pulls: sink
inbound_leases: 1 (source)
in_ports: in:int
out_ports: out:int
wires: source.x -> right.in; right.out -> sink.b
memory_max: 16777216
pids_max: 8
cpu_max: 40000 100000
andon_on_crash: true
andon_on_reject: true
recent_faults: 0",
        "\
node: sink
state: frozen
pid: 4121
pinned: true
cooldown_ms: 250
cmd: /usr/local/bin/diamond_sink
sha256: 1e54cc90ab4211fe39da7710
sandbox: landlock
seccomp: baseline
allow_tcp: false
tcp_connect: 5432
permissions: internet: port-scoped (connect 5432; other TCP blocked); isolation: standard (landlock + seccomp-baseline); writes: private folder only (/var/lib/taut/sink)
state_dir: /var/lib/taut/sink
effective_exec_paths: /usr/local/bin
effective_ro_paths: /usr/lib
effective_rw_paths: /var/lib/taut/sink
declared_pulls: none
inbound_leases: 2 (left, right)
in_ports: a:int, b:int
wires: left.out -> sink.a; right.out -> sink.b
memory_max: 33554432
pids_max: 16
cpu_max: 50000 100000
andon_on_crash: true
andon_on_reject: false
last_snapshot: snap-009
recent_faults: 0",
    ] {
        let mut parsed = parse_inspect(raw).expect("valid fixture INSPECT");
        if andon_halted {
            parsed.state = "frozen".to_string();
            if parsed.node == "right" {
                parsed.recent_faults = 1;
                parsed.latest_fault =
                    Some("[oom_killed] cgroup memory.max 16777216 exceeded".to_string());
            }
        }
        inspect.insert(parsed.node.clone(), parsed);
    }

    let mut snapshots = BTreeMap::new();
    snapshots.insert(
        "source".to_string(),
        parse_snapshots(
            "\
snap_id: snap-004
node: source
label: checkpoint
files: 12
bytes: 40960

snap_id: snap-002
node: source
label: baseline
files: 10
bytes: 32768",
        )
        .expect("valid fixture SNAPSHOTS"),
    );
    snapshots.insert(
        "left".to_string(),
        parse_snapshots(
            "\
snap_id: snap-003
node: left
label: tx-12-base
files: 8
bytes: 24576",
        )
        .expect("valid fixture SNAPSHOTS"),
    );
    snapshots.insert(
        "right".to_string(),
        parse_snapshots("snapshots: 0\nnode: right").expect("valid empty SNAPSHOTS"),
    );
    snapshots.insert(
        "sink".to_string(),
        parse_snapshots(
            "\
snap_id: snap-009
node: sink
label: quiesce-dedup
files: 19
bytes: 81920

snap_id: snap-007
node: sink
label: manual
files: 17
bytes: 73728",
        )
        .expect("valid fixture SNAPSHOTS"),
    );

    let mut logs = BTreeMap::new();
    logs.insert(
        "source".to_string(),
        parse_logs(
            "node: source\nlines: 3\n\n\
[00:01] landlock ABI 8 + seccomp baseline armed\n\
[00:02] react(0,0) -> emit x=10 to left, right\n\
[00:03] pull_granted lease #11 -> left",
        ),
    );
    logs.insert(
        "left".to_string(),
        parse_logs(
            "node: left\nlines: 3\n\n\
[00:01] tx_begin tx-12 (base=snap-003)\n\
[00:02] transform(10) = 21\n\
[00:03] pull_granted lease #14 -> sink",
        ),
    );
    logs.insert(
        "right".to_string(),
        parse_logs(if andon_halted {
            "node: right\nlines: 3\n\n\
[00:01] transform(10) = 15\n\
[00:02] WARN rss 15.9M / 16.0M\n\
[00:03] ANDON: cgroup memory.max exceeded -> frozen"
        } else {
            "node: right\nlines: 2\n\n\
[00:01] seccomp pure profile active\n\
[00:02] transform(10) = 15 (idle)"
        }),
    );
    logs.insert(
        "sink".to_string(),
        parse_logs(
            "node: sink\nlines: 2\n\n\
[00:02] quiesced after cooldown 250ms\n\
[00:03] cgroup.freeze = 1 (snap-009 dedup)",
        ),
    );

    let recent_events = vec![
        TautEvent {
            seq: 18,
            event: "pull_granted".into(),
            node: None,
            from: Some("source".into()),
            to: Some("left".into()),
            detail: None,
        },
        TautEvent {
            seq: 19,
            event: "tx_started".into(),
            node: Some("left".into()),
            from: None,
            to: None,
            detail: Some("tx-12".into()),
        },
        TautEvent {
            seq: 20,
            event: if andon_halted {
                "andon_pulled".into()
            } else {
                "review_proposed".into()
            },
            node: if andon_halted {
                Some("right".into())
            } else {
                None
            },
            from: None,
            to: None,
            detail: Some(if andon_halted {
                "memory_max OOM".into()
            } else {
                "review #1 reload".into()
            }),
        },
    ];

    let review_detail = parse_review_detail(review_detail_raw).expect("valid fixture REVIEW 1");
    let diff_canvas_path = review_detail.review.canvas_path.clone();

    TautSnapshot {
        status: parse_status(status_raw).expect("valid fixture STATUS"),
        graph: parse_graph(graph_raw).expect("valid fixture GRAPH"),
        inspect,
        snapshots,
        faults: parse_faults(faults_raw).expect("valid fixture FAULTS"),
        reviews: parse_reviews(reviews_raw).expect("valid fixture REVIEWS"),
        active_diff: review_detail.diff,
        diff_source_label: Some("review #1 (diamond.canvas)".to_string()),
        diff_canvas_path,
        andon: parse_andon(andon_raw).expect("valid fixture ANDON"),
        logs,
        recent_events,
    }
}
