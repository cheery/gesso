//! Bounded coalescing ring queue for Taut `WATCH` event-storm backpressure (`SPEC-014`).
//!
//! Guarantees `O(capacity)` memory usage and non-blocking `O(1)` ingestion on the
//! background `SOCK_SEQPACKET` reader thread even under 10,000+ events/sec bursts,
//! while coalescing arbitrarily many burst events into a single refresh dirty bit.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::protocol::TautEvent;

pub const DEFAULT_WATCH_QUEUE_CAPACITY: usize = 256;
pub const MAX_WATCH_DRAIN_PER_TICK: usize = 64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WatchQueueStats {
    pub capacity: usize,
    pub current_len: usize,
    pub high_water_mark: usize,
    pub total_received: u64,
    pub total_dropped: u64,
}

#[derive(Debug, Clone, Default)]
pub struct WatchDrainBatch {
    pub events: Vec<TautEvent>,
    pub dropped_since_last: u64,
    pub total_received: u64,
    pub total_dropped: u64,
    pub needs_refresh: bool,
}

#[derive(Debug)]
struct WatchQueueInner {
    capacity: usize,
    ring: VecDeque<TautEvent>,
    high_water_mark: usize,
    total_received: u64,
    total_dropped: u64,
    dropped_since_last: u64,
    needs_refresh: bool,
}

/// Thread-safe bounded coalescing event queue shared between the `WATCH` socket thread
/// and the UI thread.
#[derive(Debug, Clone)]
pub struct WatchEventQueue {
    inner: Arc<Mutex<WatchQueueInner>>,
}

impl WatchEventQueue {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            inner: Arc::new(Mutex::new(WatchQueueInner {
                capacity: cap,
                ring: VecDeque::with_capacity(cap),
                high_water_mark: 0,
                total_received: 0,
                total_dropped: 0,
                dropped_since_last: 0,
                needs_refresh: false,
            })),
        }
    }

    /// Push an incoming `TautEvent` in `O(1)` without ever blocking or exceeding `capacity`.
    /// When full, drops the oldest event to retain the freshest state.
    pub fn push(&self, event: TautEvent) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        guard.total_received += 1;
        guard.needs_refresh = true;
        if guard.ring.len() >= guard.capacity {
            let _ = guard.ring.pop_front();
            guard.total_dropped += 1;
            guard.dropped_since_last += 1;
        }
        guard.ring.push_back(event);
        let len = guard.ring.len();
        if len > guard.high_water_mark {
            guard.high_water_mark = len;
        }
    }

    /// Drain at most `max_events` newest events in `O(1)` bounded work per UI frame.
    /// If more than `max_events` are queued, drops older intermediate events to keep
    /// the freshest tail and clears the queue so the UI never falls behind.
    pub fn drain_batch(&self, max_events: usize) -> WatchDrainBatch {
        let Ok(mut guard) = self.inner.lock() else {
            return WatchDrainBatch::default();
        };
        let keep = max_events.max(1);
        if guard.ring.len() > keep {
            let skip = guard.ring.len() - keep;
            for _ in 0..skip {
                let _ = guard.ring.pop_front();
            }
            guard.total_dropped += skip as u64;
            guard.dropped_since_last += skip as u64;
        }
        let events: Vec<TautEvent> = guard.ring.drain(..).collect();
        let dropped_since_last = guard.dropped_since_last;
        guard.dropped_since_last = 0;
        let needs_refresh = guard.needs_refresh;
        guard.needs_refresh = false;
        WatchDrainBatch {
            events,
            dropped_since_last,
            total_received: guard.total_received,
            total_dropped: guard.total_dropped,
            needs_refresh,
        }
    }

    /// Snapshot current queue utilization and drop counters.
    pub fn stats(&self) -> WatchQueueStats {
        let Ok(guard) = self.inner.lock() else {
            return WatchQueueStats::default();
        };
        WatchQueueStats {
            capacity: guard.capacity,
            current_len: guard.ring.len(),
            high_water_mark: guard.high_water_mark,
            total_received: guard.total_received,
            total_dropped: guard.total_dropped,
        }
    }
}
