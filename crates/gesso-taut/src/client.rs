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
    TautEvent, TautSnapshot, parse_andon, parse_event, parse_graph, parse_logs, parse_reviews,
    parse_status,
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

    /// Fetch a coherent snapshot (`STATUS`, `GRAPH`, `REVIEWS`, `ANDON`, and per-node `LOGS`).
    pub fn fetch_snapshot(&self, recent_events: Vec<TautEvent>) -> Result<TautSnapshot, String> {
        let status_raw = self.send_command("STATUS")?;
        let graph_raw = self.send_command("GRAPH")?;
        let reviews_raw = self.send_command("REVIEWS")?;
        let andon_raw = self.send_command("ANDON")?;

        let status = parse_status(&status_raw)?;
        let graph = parse_graph(&graph_raw)?;
        let reviews = parse_reviews(&reviews_raw)?;
        let andon = parse_andon(&andon_raw)?;

        let mut logs = BTreeMap::new();
        for node in &status.nodes {
            if let Ok(raw) = self.send_command(&format!("LOGS {}", node.node)) {
                let lines = parse_logs(&raw);
                if !lines.is_empty() {
                    logs.insert(node.node.clone(), lines);
                }
            }
        }

        Ok(TautSnapshot {
            status,
            graph,
            reviews,
            andon,
            logs,
            recent_events,
        })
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
