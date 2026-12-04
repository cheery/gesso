//! Native Linux `AF_UNIX` `SOCK_SEQPACKET` client and `WATCH` event subscriber for Taut.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

use crate::protocol::{
    TautDiffReport, TautEvent, TautFaultEntry, TautNodeInspect, TautReviewDetail, TautSnapshot,
    TautSnapshotEntry, parse_andon, parse_diff, parse_event, parse_faults, parse_graph,
    parse_inspect, parse_logs, parse_review_detail, parse_reviews, parse_snapshots, parse_status,
};

const MAX_PACKET_BYTES: usize = 256 * 1024;

/// Resolve the rootless control socket path for a named Taut instance
/// (`$XDG_RUNTIME_DIR/<name>.sock` or `/tmp/<name>-<uid>.sock`), matching `taut`'s
/// `named_socket_path` and `systemd --user` `%t/<name>.sock`.
pub fn named_socket_path(name: &str) -> Result<PathBuf, String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "invalid instance name '{name}' (expected ASCII alphanumeric, '-', or '_')"
        ));
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(dir);
        if p.is_dir() {
            return Ok(p.join(format!("{name}.sock")));
        }
    }
    let uid = unsafe { libc::geteuid() };
    Ok(std::env::temp_dir().join(format!("{name}-{uid}.sock")))
}

/// Resolve Taut's default rootless control socket path (`$TAUT_SOCK`, `$XDG_RUNTIME_DIR/taut.sock`,
/// or `/tmp/taut-<uid>.sock`).
pub fn default_socket_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("TAUT_SOCK") {
        if !explicit.is_empty() {
            return PathBuf::from(explicit);
        }
    }
    named_socket_path("taut").expect("valid default instance name")
}

fn connect_seqpacket(path: &Path) -> io::Result<OwnedFd> {
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };

    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let bytes = OsStr::new(path).as_bytes();
    if bytes.len() >= addr.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("socket path too long: {}", path.display()),
        ));
    }
    for (dst, &b) in addr.sun_path.iter_mut().zip(bytes.iter()) {
        *dst = b as libc::c_char;
    }

    let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1)
        as libc::socklen_t;
    let rc = unsafe {
        libc::connect(
            owned.as_raw_fd(),
            (&addr as *const libc::sockaddr_un).cast::<libc::sockaddr>(),
            addr_len,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(owned)
}

fn send_packet(fd: &OwnedFd, text: &str) -> io::Result<()> {
    let bytes = text.as_bytes();
    let rc = unsafe {
        libc::send(
            fd.as_raw_fd(),
            bytes.as_ptr().cast::<libc::c_void>(),
            bytes.len(),
            libc::MSG_NOSIGNAL,
        )
    };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn recv_packet(fd: &OwnedFd) -> io::Result<Option<String>> {
    let mut buf = vec![0u8; MAX_PACKET_BYTES];
    let rc = unsafe {
        libc::recv(
            fd.as_raw_fd(),
            buf.as_mut_ptr().cast::<libc::c_void>(),
            buf.len(),
            0,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    if rc == 0 {
        return Ok(None);
    }
    buf.truncate(rc as usize);
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[derive(Debug, Clone)]
pub struct TautSocketClient {
    sock_path: PathBuf,
}

impl TautSocketClient {
    pub fn new(sock_path: impl Into<PathBuf>) -> Self {
        Self {
            sock_path: sock_path.into(),
        }
    }

    pub fn sock_path(&self) -> &Path {
        &self.sock_path
    }

    /// Execute one request/reply command packet over `AF_UNIX` `SOCK_SEQPACKET`.
    pub fn send_command(&self, cmd: &str) -> Result<String, String> {
        let fd = connect_seqpacket(&self.sock_path)
            .map_err(|e| format!("connect {}: {e}", self.sock_path.display()))?;
        send_packet(&fd, cmd).map_err(|e| format!("send '{cmd}': {e}"))?;
        let reply = recv_packet(&fd)
            .map_err(|e| format!("recv '{cmd}': {e}"))?
            .ok_or_else(|| format!("EOF on '{cmd}'"))?;
        Ok(reply)
    }

    pub fn fetch_inspect(&self, node: &str) -> Result<TautNodeInspect, String> {
        let raw = self.send_command(&format!("INSPECT {node}"))?;
        parse_inspect(&raw)
    }

    pub fn fetch_snapshots(&self, node: &str) -> Result<Vec<TautSnapshotEntry>, String> {
        let raw = self.send_command(&format!("SNAPSHOTS {node}"))?;
        parse_snapshots(&raw)
    }

    pub fn fetch_faults(&self) -> Result<Vec<TautFaultEntry>, String> {
        let raw = self.send_command("FAULTS")?;
        parse_faults(&raw)
    }

    pub fn fetch_review_detail(&self, review_id: u64) -> Result<TautReviewDetail, String> {
        let raw = self.send_command(&format!("REVIEW {review_id}"))?;
        parse_review_detail(&raw)
    }

    pub fn fetch_diff(&self, canvas_path: &str) -> Result<TautDiffReport, String> {
        let raw = self.send_command(&format!("DIFF {canvas_path}"))?;
        parse_diff(&raw)
    }

    /// Invoke `CALL <node>` with `card` payload text and return the daemon reply.
    pub fn call_node(&self, node: &str, card: &str) -> Result<String, String> {
        let trimmed = card.trim();
        let cmd = if trimmed.is_empty() {
            format!("CALL {node}")
        } else {
            format!("CALL {node}\n{trimmed}")
        };
        self.send_command(&cmd)
    }

    /// Invoke `REACT <spec>` deterministic multi-node reactor wave.
    pub fn react(&self, spec: &str) -> Result<String, String> {
        let trimmed = spec.trim();
        let cmd = if trimmed.is_empty() {
            "REACT 0,0".to_string()
        } else {
            format!("REACT {trimmed}")
        };
        self.send_command(&cmd)
    }

    /// Invoke `STEP <node> commit=<bool>` with automatic snapshot/rollback semantics.
    pub fn step_node(&self, node: &str, card: &str, commit_on_ok: bool) -> Result<String, String> {
        let trimmed = card.trim();
        let cmd = if trimmed.is_empty() {
            format!("STEP {node} commit={commit_on_ok}")
        } else {
            format!("STEP {node} commit={commit_on_ok}\n{trimmed}")
        };
        self.send_command(&cmd)
    }

    /// Fetch a coherent workbench snapshot (`STATUS`, `GRAPH`, `REVIEWS`, `ANDON`, `FAULTS`,
    /// per-node `LOGS`/`INSPECT`/`SNAPSHOTS`, and optional pending reload `REVIEW`/`DIFF`).
    pub fn fetch_snapshot(&self, recent_events: Vec<TautEvent>) -> Result<TautSnapshot, String> {
        self.fetch_snapshot_with_canvas(recent_events, None)
    }

    /// Fetch a coherent workbench snapshot, optionally previewing `DIFF <canvas_path>` when no
    /// pending reload review is active.
    pub fn fetch_snapshot_with_canvas(
        &self,
        recent_events: Vec<TautEvent>,
        canvas_path: Option<&Path>,
    ) -> Result<TautSnapshot, String> {
        let status_raw = self.send_command("STATUS")?;
        let graph_raw = self.send_command("GRAPH")?;
        let reviews_raw = self.send_command("REVIEWS")?;
        let andon_raw = self.send_command("ANDON")?;

        let status = parse_status(&status_raw)?;
        let graph = parse_graph(&graph_raw)?;
        let reviews = parse_reviews(&reviews_raw)?;
        let andon = parse_andon(&andon_raw)?;
        let faults = self.fetch_faults().unwrap_or_default();

        let mut logs = BTreeMap::new();
        let mut inspect = BTreeMap::new();
        let mut snapshots = BTreeMap::new();
        for node in &status.nodes {
            if let Ok(raw) = self.send_command(&format!("LOGS {}", node.node)) {
                let lines = parse_logs(&raw);
                if !lines.is_empty() {
                    logs.insert(node.node.clone(), lines);
                }
            }
            if let Ok(insp) = self.fetch_inspect(&node.node) {
                inspect.insert(node.node.clone(), insp);
            }
            if let Ok(snaps) = self.fetch_snapshots(&node.node) {
                snapshots.insert(node.node.clone(), snaps);
            }
        }

        // Populate active DIFF preview from the oldest pending reload review, or explicit --canvas path.
        let mut active_diff = None;
        let mut diff_source_label = None;
        let mut diff_canvas_path = canvas_path.map(|p| p.display().to_string());

        if let Some(pending_reload) = reviews
            .iter()
            .find(|r| r.status == "pending" && r.kind == "reload")
        {
            if let Ok(detail) = self.fetch_review_detail(pending_reload.review_id) {
                if detail.diff.is_some() {
                    active_diff = detail.diff;
                    let fname = detail
                        .review
                        .canvas_path
                        .as_deref()
                        .and_then(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
                        .unwrap_or("reload");
                    diff_source_label =
                        Some(format!("review #{} ({fname})", pending_reload.review_id));
                    if let Some(cp) = detail.review.canvas_path {
                        diff_canvas_path = Some(cp);
                    }
                }
            }
        } else if let Some(cp) = canvas_path {
            let abs = std::fs::canonicalize(cp).unwrap_or_else(|_| cp.to_path_buf());
            let abs_str = abs.display().to_string();
            if let Ok(diff) = self.fetch_diff(&abs_str) {
                active_diff = Some(diff);
                let fname = abs
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&abs_str);
                diff_source_label = Some(format!("DIFF {fname}"));
                diff_canvas_path = Some(abs_str);
            }
        }

        Ok(TautSnapshot {
            status,
            graph,
            inspect,
            snapshots,
            faults,
            reviews,
            active_diff,
            diff_source_label,
            diff_canvas_path,
            andon,
            logs,
            recent_events,
        })
    }

    /// Spawn a zero-polling background thread subscribed to Taut's live `WATCH` event stream,
    /// feeding a bounded coalescing `WatchEventQueue` (`SPEC-014`) with zero UI-stall risk.
    pub fn spawn_watch_bounded(
        &self,
        capacity: usize,
    ) -> Result<crate::watch_queue::WatchEventQueue, String> {
        let fd = connect_seqpacket(&self.sock_path)
            .map_err(|e| format!("WATCH connect {}: {e}", self.sock_path.display()))?;
        send_packet(&fd, "WATCH").map_err(|e| format!("send WATCH: {e}"))?;
        let ack = recv_packet(&fd)
            .map_err(|e| format!("recv WATCH ack: {e}"))?
            .ok_or_else(|| "EOF waiting for WATCH ack".to_string())?;
        if !ack.starts_with("OK") {
            return Err(format!("WATCH rejected: {ack}"));
        }

        let queue = crate::watch_queue::WatchEventQueue::new(capacity);
        let q_clone = queue.clone();
        thread::spawn(move || {
            while let Ok(Some(packet)) = recv_packet(&fd) {
                if let Some(ev) = parse_event(&packet) {
                    q_clone.push(ev);
                }
            }
        });
        Ok(queue)
    }

    /// Spawn a zero-polling background thread subscribed to Taut's live `WATCH` event stream.
    pub fn spawn_watch(&self) -> Result<mpsc::Receiver<TautEvent>, String> {
        let fd = connect_seqpacket(&self.sock_path)
            .map_err(|e| format!("WATCH connect {}: {e}", self.sock_path.display()))?;
        send_packet(&fd, "WATCH").map_err(|e| format!("send WATCH: {e}"))?;
        let ack = recv_packet(&fd)
            .map_err(|e| format!("recv WATCH ack: {e}"))?
            .ok_or_else(|| "EOF waiting for WATCH ack".to_string())?;
        if !ack.starts_with("OK") {
            return Err(format!("WATCH rejected: {ack}"));
        }

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(packet)) = recv_packet(&fd) {
                if let Some(ev) = parse_event(&packet) {
                    if tx.send(ev).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(rx)
    }
}
