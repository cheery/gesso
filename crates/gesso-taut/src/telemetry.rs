//! Bounded per-node telemetry ring buffer (`cpu_usage_usec` & `memory_current`)
//! projecting live and offline Taut metrics into Gesso GPU `SparklineSeries`.

use std::collections::{BTreeMap, VecDeque};

use gesso_core::{Color, SparklineSeries};

use crate::protocol::TautSnapshot;

pub const DEFAULT_HISTORY_CAP: usize = 48;

#[derive(Debug, Clone)]
pub struct NodeTelemetryBuffer {
    pub cpu_ms: VecDeque<f64>,
    pub mem_mb: VecDeque<f64>,
}

impl NodeTelemetryBuffer {
    fn new(cap: usize) -> Self {
        Self {
            cpu_ms: VecDeque::with_capacity(cap),
            mem_mb: VecDeque::with_capacity(cap),
        }
    }

    fn push(&mut self, cap: usize, cpu: f64, mem: f64) {
        if self.cpu_ms.len() >= cap {
            self.cpu_ms.pop_front();
        }
        if self.mem_mb.len() >= cap {
            self.mem_mb.pop_front();
        }
        self.cpu_ms.push_back(cpu);
        self.mem_mb.push_back(mem);
    }
}

/// Bounded ring-buffer telemetry history per Taut node.
#[derive(Debug, Clone)]
pub struct TelemetryHistory {
    capacity: usize,
    nodes: BTreeMap<String, NodeTelemetryBuffer>,
}

impl Default for TelemetryHistory {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_CAP)
    }
}

impl TelemetryHistory {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(2),
            nodes: BTreeMap::new(),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn get(&self, node: &str) -> Option<&NodeTelemetryBuffer> {
        self.nodes.get(node)
    }

    /// Append one telemetry reading per node from `snapshot`.
    pub fn record_snapshot(&mut self, snapshot: &TautSnapshot) {
        let cap = self.capacity;
        for st in &snapshot.status.nodes {
            let cpu_ms = st.cpu_usage_usec.unwrap_or(0) as f64 / 1000.0;
            let mem_mb = st.memory_current.unwrap_or(0) as f64 / (1024.0 * 1024.0);
            let entry = self
                .nodes
                .entry(st.node.clone())
                .or_insert_with(|| NodeTelemetryBuffer::new(cap));
            entry.push(cap, cpu_ms, mem_mb);
        }
    }

    /// Append a synthetic live-feel demo tick for offline `--demo` playback (`W` pulse).
    pub fn record_demo_pulse(&mut self, snapshot: &TautSnapshot, step: u64) {
        let cap = self.capacity;
        for (idx, st) in snapshot.status.nodes.iter().enumerate() {
            let base_cpu = st.cpu_usage_usec.unwrap_or(0) as f64 / 1000.0;
            let base_mem = st.memory_current.unwrap_or(0) as f64 / (1024.0 * 1024.0);
            let phase = (step as f64) * 0.65 + (idx as f64) * 1.1;
            let cpu = (base_cpu * (0.85 + 0.25 * phase.sin())).max(0.0);
            let mem = (base_mem * (0.94 + 0.08 * (phase * 0.5).cos())).max(0.1);
            let entry = self
                .nodes
                .entry(st.node.clone())
                .or_insert_with(|| NodeTelemetryBuffer::new(cap));
            entry.push(cap, cpu, mem);
        }
    }

    /// Seed 20 deterministic historical samples ending at `snapshot`'s exact current values
    /// so offline `--demo` and headless golden renders immediately show rich telemetry curves.
    pub fn seeded_for_demo(snapshot: &TautSnapshot) -> Self {
        let mut hist = Self::new(DEFAULT_HISTORY_CAP);
        let samples = 20usize;
        for (idx, st) in snapshot.status.nodes.iter().enumerate() {
            let cur_cpu = st.cpu_usage_usec.unwrap_or(0) as f64 / 1000.0;
            let cur_mem = st.memory_current.unwrap_or(0) as f64 / (1024.0 * 1024.0);
            let is_oom_ramp = snapshot.andon.halted && st.node == "right";
            let buf = hist
                .nodes
                .entry(st.node.clone())
                .or_insert_with(|| NodeTelemetryBuffer::new(hist.capacity));

            for i in 0..samples {
                let t = i as f64 / (samples - 1) as f64;
                if i + 1 == samples {
                    buf.push(hist.capacity, cur_cpu, cur_mem);
                    continue;
                }
                let wave = ((i as f64) * 0.55 + (idx as f64) * 1.3).sin();
                let cpu = if is_oom_ramp {
                    cur_cpu * (0.25 + 0.72 * t * t + 0.06 * wave).clamp(0.05, 1.0)
                } else {
                    (cur_cpu * (0.58 + 0.36 * t + 0.16 * wave)).max(0.05)
                };
                let mem = if is_oom_ramp {
                    cur_mem * (0.48 + 0.50 * t.powf(1.6)).clamp(0.1, 1.0)
                } else {
                    (cur_mem * (0.82 + 0.16 * t + 0.05 * (wave * 0.7))).max(0.2)
                };
                buf.push(hist.capacity, cpu, mem);
            }
        }
        hist
    }

    /// Build dual-series GPU `SparklineSeries` (`CPU` cyan + `MEM` emerald/crimson) for `node`.
    pub fn sparkline_series_for(&self, node: &str, is_fault: bool) -> Vec<SparklineSeries> {
        let Some(buf) = self.nodes.get(node) else {
            return Vec::new();
        };
        if buf.cpu_ms.is_empty() && buf.mem_mb.is_empty() {
            return Vec::new();
        }
        let cpu_color = Color::from_hex(0x38BDF8);
        let mem_color = if is_fault {
            Color::from_hex(0xEF4444)
        } else {
            Color::from_hex(0x22C55E)
        };
        vec![
            SparklineSeries {
                label: "CPU".to_string(),
                values: buf.cpu_ms.iter().copied().collect(),
                stroke_color: cpu_color,
                fill_color: cpu_color.with_alpha(58),
                stroke_width: 1.9,
                domain: None,
            },
            SparklineSeries {
                label: "MEM".to_string(),
                values: buf.mem_mb.iter().copied().collect(),
                stroke_color: mem_color,
                fill_color: mem_color.with_alpha(52),
                stroke_width: 1.9,
                domain: None,
            },
        ]
    }
}
