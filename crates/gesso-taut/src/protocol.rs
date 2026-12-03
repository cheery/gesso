//! Plain-text card protocol parser and deterministic offline fixtures for Taut.
//!
//! Mirrors Taut's `AF_UNIX` `SOCK_SEQPACKET` `key: value` card wire format
//! (`STATUS`, `GRAPH`, `REVIEWS`, `ANDON`, `LOGS`, `WATCH` events).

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
pub struct TautReviewItem {
    pub review_id: u64,
    pub status: String,
    pub kind: String,
    pub source: String,
    pub summary: String,
    pub risk_level: Option<String>,
}

pub fn parse_reviews(raw: &str) -> Result<Vec<TautReviewItem>, String> {
    if raw.starts_with("ERR ") {
        return Err(raw.trim().to_string());
    }
    let mut out = Vec::new();
    for card in parse_cards(raw) {
        let Some(id_str) = card.get("review_id") else {
            continue;
        };
        let Ok(review_id) = id_str.parse::<u64>() else {
            continue;
        };
        out.push(TautReviewItem {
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
        });
    }
    Ok(out)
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
    pub reviews: Vec<TautReviewItem>,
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
summary: Raise right memory_max 16M -> 64M in diamond.canvas
risk_level: medium";

    let andon_raw = if andon_halted {
        "\
andon: halted
source: right
reason: memory_max OOM threshold exceeded
frozen_nodes: source, left, right, sink"
    } else {
        "andon: clear"
    };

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

    TautSnapshot {
        status: parse_status(status_raw).expect("valid fixture STATUS"),
        graph: parse_graph(graph_raw).expect("valid fixture GRAPH"),
        reviews: parse_reviews(reviews_raw).expect("valid fixture REVIEWS"),
        andon: parse_andon(andon_raw).expect("valid fixture ANDON"),
        logs,
        recent_events,
    }
}
