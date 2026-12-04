//! Gesso Taut: Spatial infinite-canvas workbench for the Taut Canvas Supervisor.

pub mod app;
pub mod client;
pub mod mapper;
pub mod overlay;
pub mod protocol;
pub mod telemetry;
pub mod watch_queue;

pub use app::{MIN_LIVE_REFRESH_INTERVAL, TautBackend, TautCanvasHook};
pub use client::{TautSocketClient, default_socket_path, named_socket_path};
pub use mapper::{
    EdgeMeta, LogFilter, LogSeverityFilter, MicroPaneMode, sync_snapshot_to_workspace,
    sync_snapshot_to_workspace_full, sync_snapshot_to_workspace_with_filter,
    sync_snapshot_to_workspace_with_mode,
};
pub use overlay::{
    ActiveDrawer, OpsInputFocus, OpsMode, OverlayButton, OverlayScreenLayout, WorkbenchAction,
    WorkbenchUiState, compute_overlay_layout, compute_workbench_layout, emit_taut_overlays,
    emit_taut_workbench, hit_test_workbench, point_hits_overlay_panel,
};
pub use protocol::{
    TautAndonState, TautDiffReport, TautEvent, TautFaultEntry, TautGraphNode, TautNodeDiff,
    TautNodeInspect, TautNodeStatus, TautReviewDetail, TautReviewItem, TautSnapshot,
    TautSnapshotEntry, TautStatusSnapshot, demo_diamond_snapshot, parse_andon, parse_cards,
    parse_diff, parse_event, parse_faults, parse_graph, parse_inspect, parse_logs,
    parse_review_detail, parse_reviews, parse_snapshots, parse_status,
};
pub use telemetry::{DEFAULT_HISTORY_CAP, NodeTelemetryBuffer, TelemetryHistory};
pub use watch_queue::{
    DEFAULT_WATCH_QUEUE_CAPACITY, MAX_WATCH_DRAIN_PER_TICK, WatchDrainBatch, WatchEventQueue,
    WatchQueueStats,
};

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::thread;

    use gesso_core::{
        AdapterPreference, Camera2D, Color, HeadlessRenderer, Scene, ShaderId, Viewport, WorldRect,
    };
    use gesso_layout::{
        DrapeLayoutEngine, STATUS_SHADER_WGSL, SemanticTier, SpatialWorkspace,
        verify_hard_invariants,
    };
    use gesso_window::CanvasHook;

    use super::*;

    fn load_drape_engine() -> DrapeLayoutEngine {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let weights = manifest_dir.join("../../assets/drape_phase3b.drap");
        DrapeLayoutEngine::from_drap_or_fallback(weights)
    }

    fn bind_test_seqpacket(tag: &str) -> (PathBuf, OwnedFd) {
        let sock_path = std::env::temp_dir().join(format!(
            "gesso-taut-{tag}-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let _ = std::fs::remove_file(&sock_path);

        let lfd = unsafe {
            libc::socket(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                0,
            )
        };
        assert!(lfd >= 0, "socket() failed");
        let listener = unsafe { OwnedFd::from_raw_fd(lfd) };
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let bytes = OsStr::new(&sock_path).as_bytes();
        for (dst, &b) in addr.sun_path.iter_mut().zip(bytes.iter()) {
            *dst = b as libc::c_char;
        }
        let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1)
            as libc::socklen_t;
        assert_eq!(
            unsafe {
                libc::bind(
                    listener.as_raw_fd(),
                    (&addr as *const libc::sockaddr_un).cast::<libc::sockaddr>(),
                    addr_len,
                )
            },
            0,
            "bind() failed"
        );
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 32) }, 0);
        (sock_path, listener)
    }

    fn rect_center(r: [f64; 4]) -> [f64; 2] {
        [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5]
    }

    fn rects_overlap(a: [f64; 4], b: [f64; 4]) -> bool {
        let eps = 0.25;
        a[0] + eps < b[0] + b[2]
            && a[0] + a[2] - eps > b[0]
            && a[1] + eps < b[1] + b[3]
            && a[1] + a[3] - eps > b[1]
    }

    /// SPEC-005 Example 1: Authentic Taut plain-text card parsing.
    #[test]
    fn spec005_example_1_parse_taut_cards() {
        let snap = demo_diamond_snapshot(false);
        assert_eq!(snap.status.backend, "cgroup-v2 (rootless)");
        assert_eq!(snap.status.wip, "2/4");
        assert_eq!(snap.status.nodes.len(), 4);
        assert_eq!(snap.status.nodes[0].node, "source");
        assert_eq!(snap.status.nodes[0].state, "running");
        assert_eq!(snap.status.nodes[0].pid, Some(4102));
        assert!(snap.status.nodes[0].pinned);

        assert_eq!(snap.graph.len(), 4);
        assert_eq!(snap.graph[0].level, 0);
        assert_eq!(snap.graph[0].declared_pulls, vec!["left", "right"]);
        assert_eq!(snap.graph[0].active_pulls, vec!["left", "right"]);
        assert_eq!(snap.graph[2].active_pulls, Vec::<String>::new()); // "none" parsed empty

        assert_eq!(snap.reviews.len(), 1);
        assert_eq!(snap.pending_reviews().len(), 1);
        assert_eq!(snap.reviews[0].review_id, 1);
        assert_eq!(snap.reviews[0].kind, "reload");

        assert!(!snap.andon.halted);
        let halted = demo_diamond_snapshot(true);
        assert!(halted.andon.halted);
        assert_eq!(halted.andon.source, "right");
        assert_eq!(halted.andon.frozen_nodes.len(), 4);
        assert_eq!(snap.logs.get("source").unwrap().len(), 3);
    }

    /// SPEC-005 Example 2: Real Linux `AF_UNIX` `SOCK_SEQPACKET` loopback integration + `WATCH`.
    #[test]
    fn spec005_example_2_real_af_unix_seqpacket_loopback_and_watch() {
        let (sock_path, listener) = bind_test_seqpacket("spec005");

        let server = thread::spawn(move || {
            let mut watch_fd: Option<OwnedFd> = None;
            // 1 WATCH + 5 top queries + 2*(LOGS+INSPECT+SNAPSHOTS) + 1 PIN = 13 connections
            for _ in 0..13 {
                let cfd = unsafe {
                    libc::accept4(
                        listener.as_raw_fd(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_CLOEXEC,
                    )
                };
                if cfd < 0 {
                    break;
                }
                let conn = unsafe { OwnedFd::from_raw_fd(cfd) };
                let mut buf = [0u8; 4096];
                let n = unsafe {
                    libc::recv(
                        conn.as_raw_fd(),
                        buf.as_mut_ptr().cast::<libc::c_void>(),
                        buf.len(),
                        0,
                    )
                };
                if n <= 0 {
                    continue;
                }
                let cmd = String::from_utf8_lossy(&buf[..n as usize]).to_string();
                let reply = match cmd.as_str() {
                    "WATCH" => {
                        let ack = b"OK watching";
                        unsafe {
                            libc::send(
                                conn.as_raw_fd(),
                                ack.as_ptr().cast::<libc::c_void>(),
                                ack.len(),
                                libc::MSG_NOSIGNAL,
                            );
                        }
                        let ev = b"seq: 7\nevent: pull_granted\nfrom: source\nto: left";
                        unsafe {
                            libc::send(
                                conn.as_raw_fd(),
                                ev.as_ptr().cast::<libc::c_void>(),
                                ev.len(),
                                libc::MSG_NOSIGNAL,
                            );
                        }
                        watch_fd = Some(conn);
                        continue;
                    }
                    "STATUS" => "\
backend: cgroup-v2
andon: clear
wip: 1/2
faults: 0
pending_reviews: 1

node: source
state: running
pid: 9001
pinned: true
leases: 0

node: left
state: running
pid: 9002
pinned: false
leases: 1"
                        .to_string(),
                    "GRAPH" => "\
node: source
level: 0
gc_root: true
gc_reachable: true
declared_pulls: left
active_pulls: left
inbound_leases: 0

node: left
level: 1
gc_root: false
gc_reachable: true
declared_pulls: none
active_pulls: none
inbound_leases: 1"
                        .to_string(),
                    "REVIEWS" => "\
reviews: 1
pending: 1

review_id: 1
status: pending
kind: decision
source: agy
summary: Confirm deployment"
                        .to_string(),
                    "ANDON" => "andon: clear".to_string(),
                    "FAULTS" => "faults: 0".to_string(),
                    "LOGS source" => "node: source\nlines: 1\n\n[ok] booted".to_string(),
                    "LOGS left" => "node: left\nlines: 1\n\n[ok] ready".to_string(),
                    "INSPECT source" => {
                        "node: source\nstate: running\nsandbox: landlock\nseccomp: baseline\nallow_tcp: false"
                            .to_string()
                    }
                    "INSPECT left" => {
                        "node: left\nstate: running\nsandbox: landlock\nseccomp: pure\nallow_tcp: false"
                            .to_string()
                    }
                    "SNAPSHOTS source" => "snapshots: 0\nnode: source".to_string(),
                    "SNAPSHOTS left" => "snapshots: 0\nnode: left".to_string(),
                    "PIN source" => "OK pinned source".to_string(),
                    other => format!("ERR unknown {other}"),
                };
                unsafe {
                    libc::send(
                        conn.as_raw_fd(),
                        reply.as_ptr().cast::<libc::c_void>(),
                        reply.len(),
                        libc::MSG_NOSIGNAL,
                    );
                }
            }
            drop(watch_fd);
        });

        let client = TautSocketClient::new(&sock_path);
        let rx = client.spawn_watch().expect("WATCH must succeed");
        let ev = rx.recv().expect("must receive live WATCH event");
        assert_eq!(ev.seq, 7);
        assert_eq!(ev.event, "pull_granted");
        assert_eq!(ev.from.as_deref(), Some("source"));
        assert_eq!(ev.to.as_deref(), Some("left"));

        let snap = client
            .fetch_snapshot(vec![ev])
            .expect("fetch_snapshot must succeed");
        assert_eq!(snap.status.nodes.len(), 2);
        assert_eq!(snap.graph.len(), 2);
        assert_eq!(snap.pending_reviews().len(), 1);
        assert_eq!(snap.logs.get("source").unwrap()[0], "[ok] booted");
        assert_eq!(snap.inspect.get("left").unwrap().seccomp, "pure");

        let pin_reply = client.send_command("PIN source").unwrap();
        assert_eq!(pin_reply, "OK pinned source");

        let _ = server.join();
        let _ = std::fs::remove_file(&sock_path);
    }

    /// SPEC-005 Example 3: Topological canvas layout, drag/resize preservation & 0 Drape violations.
    #[test]
    fn spec005_example_3_topological_mapping_and_drag_preservation() {
        let mut engine = load_drape_engine();
        let snap1 = demo_diamond_snapshot(false);
        let mut ws = SpatialWorkspace::new();
        let edges = sync_snapshot_to_workspace(&snap1, &mut ws, None);

        assert_eq!(ws.cards.len(), 4);
        assert_eq!(edges.len(), 4);
        let x_of = |name: &str| ws.cards.iter().find(|c| c.id == name).unwrap().rect.x;
        assert!(x_of("source") < x_of("left"));
        assert!((x_of("left") - x_of("right")).abs() < 1e-6);
        assert!(x_of("left") < x_of("sink"));

        assert!(
            edges
                .iter()
                .find(|e| e.from_name == "source" && e.to_name == "left")
                .unwrap()
                .active
        );
        assert!(
            !edges
                .iter()
                .find(|e| e.from_name == "right" && e.to_name == "sink")
                .unwrap()
                .active
        );

        let left_card = ws.cards.iter_mut().find(|c| c.id == "left").unwrap();
        left_card.rect = WorldRect::new(123.0, -45.0, 460.0, 350.0);

        let snap2 = demo_diamond_snapshot(true);
        let _ = sync_snapshot_to_workspace(&snap2, &mut ws, None);
        let left_after = ws.cards.iter().find(|c| c.id == "left").unwrap().rect;
        assert_eq!(left_after, WorldRect::new(123.0, -45.0, 460.0, 350.0));

        for zoom in [0.35, 0.85, 1.55] {
            let cam = Camera2D::new([0.0, 0.0], zoom);
            let _ = ws.solve_all(&mut engine, &cam);
            for card in &ws.cards {
                let solved = card.last_solved().unwrap();
                assert!(verify_hard_invariants(&solved.tree, &solved.result).is_empty());
            }
        }
    }

    /// SPEC-005 Example 4: Headless golden renders (Macro, Meso, Micro, and ANDON HALT).
    #[test]
    fn spec005_example_4_headless_golden_normal_and_andon_renders() {
        let mut engine = load_drape_engine();
        let vp = Viewport::new(960, 540);
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let shader_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();

            let snap_normal = demo_diamond_snapshot(false);
            let mut ws = SpatialWorkspace::new();
            let edges = sync_snapshot_to_workspace(&snap_normal, &mut ws, Some(shader_id));

            for (label, zoom, center, expected_tier) in [
                ("taut_macro", 0.35, [0.0, 0.0], SemanticTier::Macro),
                ("taut_meso", 0.62, [0.0, 0.0], SemanticTier::Meso),
                ("taut_micro", 1.35, [-460.0, 0.0], SemanticTier::Micro),
            ] {
                let cam = Camera2D::new(center, zoom);
                let mut scene = Scene::new(Color::from_hex(0x0B1020));
                ws.solve_and_emit(&mut engine, &cam, &mut scene);
                emit_taut_overlays(&mut scene, &ws, &snap_normal, &edges, &cam, vp, 0.85, 1.25);
                assert_eq!(ws.cards[0].last_solved().unwrap().tier, expected_tier);

                let frame = renderer.render_at_time(&scene, &cam, vp, 0.85).unwrap();
                let png = frame.encode_png().unwrap();
                assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
                if dump && pref == AdapterPreference::Auto {
                    let _ = std::fs::create_dir_all("outputs/phase4");
                    let _ = frame.write_png(format!("outputs/phase4/{label}.png"));
                }
            }

            let snap_andon = demo_diamond_snapshot(true);
            let mut ws_andon = SpatialWorkspace::new();
            let edges_andon =
                sync_snapshot_to_workspace(&snap_andon, &mut ws_andon, Some(shader_id));
            let cam_andon = Camera2D::new([0.0, 0.0], 0.62);
            let mut scene_andon = Scene::new(Color::from_hex(0x0B1020));
            ws_andon.solve_and_emit(&mut engine, &cam_andon, &mut scene_andon);
            emit_taut_overlays(
                &mut scene_andon,
                &ws_andon,
                &snap_andon,
                &edges_andon,
                &cam_andon,
                vp,
                1.4,
                1.25,
            );
            let frame_andon = renderer
                .render_at_time(&scene_andon, &cam_andon, vp, 1.4)
                .unwrap();
            let layout_andon = compute_overlay_layout(vp, 1.25);
            let ay0 = (layout_andon.andon[1] as u32 + 4).min(vp.height - 1);
            let ay1 = ((layout_andon.andon[1] + layout_andon.andon[3]) as u32).min(vp.height);
            let mut red_banner_pixels = 0usize;
            for y in ay0..ay1 {
                for x in 20..(vp.width - 20) {
                    let [r, g, b, _] = frame_andon.pixel(x, y);
                    if r > 120 && r > g.saturating_add(50) && r > b.saturating_add(50) {
                        red_banner_pixels += 1;
                    }
                }
            }
            assert!(
                red_banner_pixels > 5000,
                "expected red ANDON banner pixels, got {red_banner_pixels}"
            );
            if dump && pref == AdapterPreference::Auto {
                let _ = frame_andon.write_png("outputs/phase4/taut_andon.png");
            }
        }
    }

    /// SPEC-005 Example 5: HiDPI & live-adjustable overlay ui_scale non-overlap & scaling check.
    #[test]
    fn spec005_example_5_hidpi_overlay_ui_scale_non_overlap_and_growth() {
        let vp = Viewport::new(1280, 720);
        for scale in [1.0, 1.5, 2.0, 2.5] {
            let l = compute_overlay_layout(vp, scale);
            assert!(
                l.watch[0] + l.watch[2] < l.review[0],
                "ui_scale={scale}: WATCH ({:?}) collided horizontally with REVIEW ({:?})",
                l.watch,
                l.review
            );
            assert!(
                l.andon[1] > l.hud[1] + l.hud[3],
                "ui_scale={scale}: ANDON ({:?}) collided vertically with HUD ({:?})",
                l.andon,
                l.hud
            );
        }

        let mut renderer = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();
        let snap = demo_diamond_snapshot(true);
        let ws = SpatialWorkspace::new();
        let cam = Camera2D::new([0.0, 0.0], 1.0);
        let bg = [0x0B, 0x10, 0x20, 0xFF];

        let mut counts = Vec::new();
        for scale in [1.0, 2.0] {
            let mut scene = Scene::new(Color::from_hex(0x0B1020));
            emit_taut_overlays(&mut scene, &ws, &snap, &[], &cam, vp, 0.0, scale);
            let frame = renderer.render(&scene, &cam, vp).unwrap();
            let non_bg = frame
                .rgba
                .chunks_exact(4)
                .filter(|p| {
                    p[0].abs_diff(bg[0])
                        .max(p[1].abs_diff(bg[1]))
                        .max(p[2].abs_diff(bg[2]))
                        > 8
                })
                .count();
            counts.push(non_bg);
        }
        assert!(
            counts[1] > counts[0],
            "ui_scale=2.0 coverage ({}) must exceed ui_scale=1.0 ({})",
            counts[1],
            counts[0]
        );
    }

    #[test]
    fn taut_named_socket_path_matches_taut_contract() {
        let p = named_socket_path("taut-custom").expect("valid instance name");
        let fname = p.file_name().unwrap().to_str().unwrap();
        assert!(
            fname == "taut-custom.sock" || fname.starts_with("taut-custom-"),
            "unexpected resolved socket path: {}",
            p.display()
        );
        assert!(named_socket_path("my_unit_2").is_ok());
        for bad in ["", "../escape", "a/b", "has space", "bad.dot"] {
            assert!(
                named_socket_path(bad).is_err(),
                "expected invalid instance name error for {bad:?}"
            );
        }
    }

    /// SPEC-006 Example 1: Authentic parsing of `INSPECT`, `SNAPSHOTS`, `FAULTS`, `DIFF`, `REVIEW <id>`.
    #[test]
    fn spec006_example_1_parse_inspect_snapshots_faults_and_diff() {
        let inspect_raw = "\
node: web
state: running
pid: 5510
pinned: true
cooldown_ms: 500
cmd: /usr/bin/node server.js
sha256: 0123456789abcdef0123456789abcdef
sandbox: landlock
seccomp: pure
allow_tcp: false
tcp_bind: 8080
tcp_connect: 5432
permissions: internet: port-scoped (bind 8080; connect 5432); isolation: strict (landlock + seccomp-pure)
state_dir: /var/lib/taut/web
effective_exec_paths: /usr/bin
effective_ro_paths: /usr/lib, /etc/ssl
effective_rw_paths: /var/lib/taut/web
declared_pulls: db
inbound_leases: 1 (proxy)
in_ports: req:json
out_ports: resp:json
wires: proxy.out -> web.req; web.resp -> proxy.in
memory_max: 67108864
pids_max: 32
cpu_max: 50000 100000
andon_on_crash: true
andon_on_reject: false
tx: tx-4 (base=snap-001)
last_snapshot: snap-001
recent_faults: 0";
        let insp = parse_inspect(inspect_raw).expect("valid INSPECT");
        assert_eq!(insp.sandbox, "landlock");
        assert_eq!(insp.seccomp, "pure");
        assert_eq!(insp.tcp_bind, vec![8080]);
        assert_eq!(insp.tcp_connect, vec![5432]);
        assert_eq!(insp.effective_ro_paths, vec!["/usr/lib", "/etc/ssl"]);
        assert_eq!(insp.effective_rw_paths, vec!["/var/lib/taut/web"]);
        assert_eq!(insp.in_ports, vec!["req:json"]);
        assert_eq!(insp.out_ports, vec!["resp:json"]);
        assert_eq!(insp.wires.len(), 2);
        assert_eq!(insp.memory_max, "67108864");
        assert!(insp.net_summary().contains("bind:8080"));
        assert!(insp.net_summary().contains("conn:5432"));

        // Snapshots: empty & populated
        assert!(parse_snapshots("snapshots: 0\nnode: web").unwrap().is_empty());
        let snaps = parse_snapshots(
            "snap_id: snap-004\nnode: source\nlabel: checkpoint\nfiles: 12\nbytes: 40960",
        )
        .unwrap();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].snap_id, "snap-004");
        assert_eq!(snaps[0].files, 12);
        assert_eq!(snaps[0].bytes, 40960);

        // Faults: empty & populated with indented stderr_tail
        assert!(parse_faults("faults: 0").unwrap().is_empty());
        let faults = parse_faults(
            "fault: 3\nsource: right\nkind: oom_killed\nmessage: memory exceeded\nstderr_tail:\n  line A\n  line B",
        )
        .unwrap();
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].seq, 3);
        assert_eq!(faults[0].stderr_tail, vec!["line A", "line B"]);

        // Review detail + DIFF with MULTIPLE repeated `warning:` lines on the same node!
        let rev_raw = "\
review_id: 2
status: pending
kind: reload
source: agy
summary: Escalate web permissions
canvas_path: /tmp/app.canvas
risk_level: high
escalations: 2

diff: changes_detected
added: 0
updated: 1
removed: 0
unchanged: 3
risk_level: high
escalations: 2

node: web
change: updated
changes: allow_tcp: false -> true; rw_path: +/etc
permissions: internet: allowed (TCP); writes: host paths (/etc)
warning: [HIGH] enables unrestricted outbound TCP
warning: [WARN] grants host write access to /etc";
        let detail = parse_review_detail(rev_raw).expect("valid REVIEW detail");
        assert_eq!(detail.review.review_id, 2);
        assert_eq!(detail.review.canvas_path.as_deref(), Some("/tmp/app.canvas"));
        let diff = detail.diff.expect("must include parsed DIFF");
        assert_eq!(diff.risk_level, "high");
        assert_eq!(diff.escalations, 2);
        assert_eq!(diff.nodes.len(), 1);
        assert_eq!(
            diff.nodes[0].warnings,
            vec![
                "[HIGH] enables unrestricted outbound TCP",
                "[WARN] grants host write access to /etc",
            ]
        );
    }

    /// SPEC-006 Example 2: Real Linux `AF_UNIX` `SOCK_SEQPACKET` loopback for workbench protocol.
    #[test]
    fn spec006_example_2_real_af_unix_workbench_loopback() {
        let (sock_path, listener) = bind_test_seqpacket("spec006");

        let server = thread::spawn(move || {
            // 12 snapshot fetch calls + 7 workbench commands = 19 connections
            for _ in 0..19 {
                let cfd = unsafe {
                    libc::accept4(
                        listener.as_raw_fd(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_CLOEXEC,
                    )
                };
                if cfd < 0 {
                    break;
                }
                let conn = unsafe { OwnedFd::from_raw_fd(cfd) };
                let mut buf = [0u8; 4096];
                let n = unsafe {
                    libc::recv(
                        conn.as_raw_fd(),
                        buf.as_mut_ptr().cast::<libc::c_void>(),
                        buf.len(),
                        0,
                    )
                };
                if n <= 0 {
                    continue;
                }
                let cmd = String::from_utf8_lossy(&buf[..n as usize]).to_string();
                let reply = match cmd.as_str() {
                    "STATUS" => "backend: cgroup-v2\nandon: clear\nwip: 1/2\nfaults: 1\npending_reviews: 1\n\nnode: source\nstate: running\npid: 101\npinned: true\nleases: 0\n\nnode: left\nstate: running\npid: 102\npinned: false\nleases: 1".to_string(),
                    "GRAPH" => "node: source\nlevel: 0\ngc_root: true\ngc_reachable: true\ndeclared_pulls: left\nactive_pulls: left\ninbound_leases: 0\n\nnode: left\nlevel: 1\ngc_root: false\ngc_reachable: true\ndeclared_pulls: none\nactive_pulls: none\ninbound_leases: 1".to_string(),
                    "REVIEWS" => "reviews: 1\npending: 1\n\nreview_id: 1\nstatus: pending\nkind: reload\nsource: agy\nsummary: Raise memory\ncanvas_path: /tmp/demo.canvas\nrisk_level: warn\nescalations: 1".to_string(),
                    "REVIEW 1" => "review_id: 1\nstatus: pending\nkind: reload\nsource: agy\nsummary: Raise memory\ncanvas_path: /tmp/demo.canvas\nrisk_level: warn\nescalations: 1\n\ndiff: changes_detected\nadded: 0\nupdated: 1\nremoved: 0\nunchanged: 1\nrisk_level: warn\nescalations: 1\n\nnode: left\nchange: updated\nchanges: memory_max: 16M -> 64M\nwarning: [WARN] memory_max increased".to_string(),
                    "ANDON" => "andon: clear".to_string(),
                    "FAULTS" => "fault: 1\nsource: left\nkind: exit\nmessage: non-zero exit 1".to_string(),
                    "LOGS source" => "node: source\nlines: 1\n\n[ok] running".to_string(),
                    "LOGS left" => "node: left\nlines: 1\n\n[ok] ready".to_string(),
                    "INSPECT source" => "node: source\nstate: running\nsandbox: landlock\nseccomp: baseline\nallow_tcp: false\ntcp_bind: 8080\neffective_rw_paths: /tmp/state/source".to_string(),
                    "INSPECT left" => "node: left\nstate: running\nsandbox: landlock\nseccomp: pure\nallow_tcp: false\neffective_rw_paths: /tmp/state/left".to_string(),
                    "SNAPSHOTS source" => "snap_id: snap-001\nnode: source\nlabel: init\nfiles: 4\nbytes: 8192".to_string(),
                    "SNAPSHOTS left" => "snapshots: 0\nnode: left".to_string(),
                    "SNAPSHOT source gesso" => "OK snapshot\nsnap_id: snap-002\nnode: source\nfiles: 4\nbytes: 8192".to_string(),
                    "RESTORE source snap-001" => "OK restored source snap-001".to_string(),
                    "TX_BEGIN left" => "OK tx_begin\nnode: left\ntx_id: 5\nbase_snap: snap-003".to_string(),
                    "TX_COMMIT left" => "OK tx_commit\nnode: left\ntx_id: 5\ncommit_snap: snap-004".to_string(),
                    "DIFF /tmp/demo.canvas" => "diff: changes_detected\nadded: 0\nupdated: 1\nremoved: 0\nunchanged: 1\nrisk_level: none\nescalations: 0\n\nnode: left\nchange: updated\nchanges: cooldown_ms: 250 -> 500".to_string(),
                    "RELOAD /tmp/demo.canvas" => "OK reloaded\nadded: 0\nupdated: 1\nremoved: 0\nescalations: 0\nundo_available: true".to_string(),
                    "RELOAD_UNDO" => "OK reload_undone\nadded: 0\nupdated: 1\nremoved: 0\nhistory_remaining: 0".to_string(),
                    other => format!("ERR unexpected {other}"),
                };
                unsafe {
                    libc::send(
                        conn.as_raw_fd(),
                        reply.as_ptr().cast::<libc::c_void>(),
                        reply.len(),
                        libc::MSG_NOSIGNAL,
                    );
                }
            }
        });

        let client = TautSocketClient::new(&sock_path);
        let snap = client
            .fetch_snapshot(Vec::new())
            .expect("fetch_snapshot must succeed");
        assert_eq!(snap.inspect.get("source").unwrap().tcp_bind, vec![8080]);
        assert_eq!(snap.snapshots.get("source").unwrap()[0].snap_id, "snap-001");
        assert_eq!(snap.faults.len(), 1);
        assert_eq!(snap.active_diff.as_ref().unwrap().updated, 1);

        assert!(client.send_command("SNAPSHOT source gesso").unwrap().starts_with("OK snapshot"));
        assert_eq!(
            client.send_command("RESTORE source snap-001").unwrap(),
            "OK restored source snap-001"
        );
        assert!(client.send_command("TX_BEGIN left").unwrap().starts_with("OK tx_begin"));
        assert!(client.send_command("TX_COMMIT left").unwrap().starts_with("OK tx_commit"));
        let diff = client.fetch_diff("/tmp/demo.canvas").unwrap();
        assert_eq!(diff.nodes[0].node, "left");
        assert!(client.send_command("RELOAD /tmp/demo.canvas").unwrap().starts_with("OK reloaded"));
        assert!(client.send_command("RELOAD_UNDO").unwrap().starts_with("OK reload_undone"));

        let _ = server.join();
        let _ = std::fs::remove_file(&sock_path);
    }

    /// SPEC-006 Example 3: Deterministic clickable hit-testing parity & zero overlap across `ui_scale`.
    #[test]
    fn spec006_example_3_clickable_hit_parity_and_non_overlap() {
        let vp = Viewport::new(1280, 720);
        let snap = demo_diamond_snapshot(true);
        let cam = Camera2D::new([0.0, 0.0], 0.85);
        let ws = SpatialWorkspace::new();

        for scale in [1.0, 1.5, 2.0, 2.5] {
            for drawer in [
                ActiveDrawer::None,
                ActiveDrawer::Diff,
                ActiveDrawer::Snapshots,
                ActiveDrawer::Faults,
                ActiveDrawer::Ops,
            ] {
                let ui = WorkbenchUiState {
                    active_drawer: drawer,
                    micro_pane_mode: MicroPaneMode::Combined,
                    hovered_action: None,
                    ..Default::default()
                };
                let l = compute_workbench_layout(vp, scale, &snap, Some("source"), &ui);

                // Vertical non-overlap invariants
                assert!(l.hud[1] + l.hud[3] < l.toolbar[1]);
                assert!(l.toolbar[1] + l.toolbar[3] < l.andon[1]);
                assert!(l.watch[0] + l.watch[2] < l.review[0]);
                if let Some(dr) = l.drawer {
                    assert!(
                        l.andon[1] + l.andon[3] < dr[1],
                        "scale={scale} drawer={drawer:?}: ANDON collided with drawer"
                    );
                    assert!(
                        dr[1] + dr[3] < l.review[1].min(l.watch[1]),
                        "scale={scale} drawer={drawer:?}: drawer collided with bottom row"
                    );
                }

                // Every button stays inside viewport, never overlaps another button, and hit-tests cleanly
                for (i, btn) in l.buttons.iter().enumerate() {
                    assert!(btn.rect[0] >= 0.0 && btn.rect[1] >= 0.0);
                    assert!(
                        btn.rect[0] + btn.rect[2] <= vp.width as f64 + 0.5,
                        "button '{}' exceeded viewport width at scale={scale}: {:?}",
                        btn.label,
                        btn.rect
                    );
                    assert!(
                        btn.rect[1] + btn.rect[3] <= vp.height as f64 + 0.5,
                        "button '{}' exceeded viewport height at scale={scale}: {:?}",
                        btn.label,
                        btn.rect
                    );
                    for (j, other) in l.buttons.iter().enumerate() {
                        if i < j {
                            assert!(
                                !rects_overlap(btn.rect, other.rect),
                                "scale={scale} drawer={drawer:?}: buttons '{}' and '{}' overlapped: {:?} vs {:?}",
                                btn.label,
                                other.label,
                                btn.rect,
                                other.rect
                            );
                        }
                    }
                    let hit = hit_test_workbench(
                        rect_center(btn.rect),
                        &cam,
                        vp,
                        scale,
                        &ws,
                        &snap,
                        Some("source"),
                        &ui,
                    );
                    assert_eq!(
                        hit,
                        Some(btn.action.clone()),
                        "hit-test mismatch for button '{}' at scale={scale}",
                        btn.label
                    );
                }
            }
        }
    }

    /// SPEC-006 Example 4: End-to-end click-driven offline workbench state machine.
    #[test]
    fn spec006_example_4_click_driven_workbench_state_machine() {
        let mut engine = load_drape_engine();
        let vp = Viewport::new(1280, 720);
        let cam = Camera2D::new([0.0, 0.0], 0.85);
        let ui_scale = 1.25;
        let dummy_shader = ShaderId(0);

        let (mut hook, mut ws) = TautCanvasHook::offline_demo();
        ws.solve_all(&mut engine, &cam);

        // 1. Click directly on `source` card's Drape-solved "PINNED" header pill -> unpins source!
        let src_card = ws.cards.iter().find(|c| c.id == "source").unwrap();
        let badge_world = src_card
            .last_solved()
            .unwrap()
            .extra_badge_rect
            .expect("Meso card must expose extra_badge_rect");
        let badge_center_screen = cam.world_to_screen(
            [
                badge_world.x + badge_world.w * 0.5,
                badge_world.y + badge_world.h * 0.5,
            ],
            vp,
        );
        assert!(hook.snapshot().status.nodes[0].pinned);
        assert!(hook.on_click(
            badge_center_screen,
            &cam,
            vp,
            ui_scale,
            &mut ws,
            dummy_shader
        ));
        assert!(!hook.snapshot().status.nodes[0].pinned);
        assert_eq!(
            hook.snapshot().recent_events.last().unwrap().event,
            "unpinned"
        );

        let click_action = |hook: &mut TautCanvasHook,
                            ws: &mut SpatialWorkspace,
                            target: &WorkbenchAction| {
            let selected = ws
                .selected_card
                .and_then(|i| ws.cards.get(i))
                .map(|c| c.id.as_str());
            let l = compute_workbench_layout(vp, ui_scale, hook.snapshot(), selected, hook.ui_state());
            let btn = l
                .buttons
                .iter()
                .find(|b| &b.action == target)
                .unwrap_or_else(|| panic!("expected button for {target:?}"));
            let consumed = hook.on_click(
                rect_center(btn.rect),
                &cam,
                vp,
                ui_scale,
                ws,
                dummy_shader,
            );
            assert!(consumed, "click on {target:?} must be consumed");
        };

        // 2. Click toolbar `TX Begin` on `source` -> active TX appears -> click `TX Rollback`
        click_action(&mut hook, &mut ws, &WorkbenchAction::TxBegin("source".into()));
        assert!(hook.snapshot().status.nodes[0].tx.is_some());
        click_action(&mut hook, &mut ws, &WorkbenchAction::TxRollback("source".into()));
        assert!(hook.snapshot().status.nodes[0].tx.is_none());
        assert_eq!(
            hook.snapshot().recent_events.last().unwrap().event,
            "tx_rolled_back"
        );

        // 3. Open Snapshots drawer, create new snapshot, then click its Restore button
        click_action(&mut hook, &mut ws, &WorkbenchAction::ToggleSnapshotsDrawer);
        assert_eq!(hook.ui_state().active_drawer, ActiveDrawer::Snapshots);
        let prev_snaps = hook.snapshot().snapshots.get("source").unwrap().len();
        click_action(
            &mut hook,
            &mut ws,
            &WorkbenchAction::TakeSnapshot("source".into()),
        );
        let new_snaps = hook.snapshot().snapshots.get("source").unwrap();
        assert_eq!(new_snaps.len(), prev_snaps + 1);
        let newest_id = new_snaps[0].snap_id.clone();
        click_action(
            &mut hook,
            &mut ws,
            &WorkbenchAction::RestoreSnapshot {
                node: "source".into(),
                snap_id: newest_id,
            },
        );
        assert_eq!(
            hook.snapshot().recent_events.last().unwrap().event,
            "state_restored"
        );

        // 4. Open Diff preview via Review card's Diff button, then Approve review #1
        click_action(&mut hook, &mut ws, &WorkbenchAction::ToggleDiffDrawer);
        assert_eq!(hook.ui_state().active_drawer, ActiveDrawer::Diff);
        click_action(&mut hook, &mut ws, &WorkbenchAction::ApproveReview(1));
        assert!(hook.snapshot().pending_reviews().is_empty());
        assert_eq!(
            hook.snapshot().inspect.get("right").unwrap().memory_max,
            "67108864"
        );

        // 5. Click ANDON to halt, then click Clear Andon to resume
        click_action(&mut hook, &mut ws, &WorkbenchAction::ToggleAndon);
        assert!(hook.snapshot().andon.halted);
        click_action(&mut hook, &mut ws, &WorkbenchAction::ToggleAndon);
        assert!(!hook.snapshot().andon.halted);
    }

    /// SPEC-006 Example 5: Headless golden renders of `Micro` INSPECT, `Diff` preview, and `Snapshots` drawer.
    #[test]
    fn spec006_example_5_headless_golden_workbench_drawers_and_inspect() {
        let mut engine = load_drape_engine();
        let vp = Viewport::new(1280, 720);
        let ui_scale = 1.35;
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let shader_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let snap = demo_diamond_snapshot(false);

            // 1. Micro zoom with full INSPECT Landlock/port details (0 Drape violations)
            let mut ws_insp = SpatialWorkspace::new();
            let edges_insp = sync_snapshot_to_workspace_with_mode(
                &snap,
                &mut ws_insp,
                Some(shader_id),
                MicroPaneMode::Inspect,
            );
            let cam_micro = Camera2D::new([-420.0, 0.0], 1.4);
            let mut scene_micro = Scene::new(Color::from_hex(0x0B1020));
            ws_insp.solve_and_emit(&mut engine, &cam_micro, &mut scene_micro);
            for card in &ws_insp.cards {
                let solved = card.last_solved().unwrap();
                assert!(verify_hard_invariants(&solved.tree, &solved.result).is_empty());
            }
            assert!(
                ws_insp.cards[0]
                    .code_lines
                    .iter()
                    .any(|l| l.contains("landlock"))
            );
            let ui_insp = WorkbenchUiState {
                active_drawer: ActiveDrawer::None,
                micro_pane_mode: MicroPaneMode::Inspect,
                hovered_action: None,
                ..Default::default()
            };
            emit_taut_workbench(
                &mut scene_micro,
                &ws_insp,
                &snap,
                &edges_insp,
                &cam_micro,
                vp,
                0.7,
                ui_scale,
                Some("source"),
                &ui_insp,
            );
            let frame_micro = renderer
                .render_at_time(&scene_micro, &cam_micro, vp, 0.7)
                .unwrap();
            assert!(frame_micro
                .encode_png()
                .unwrap()
                .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // 2. Meso zoom with DIFF / RELOAD preview drawer open -> amber border/risk pixels
            let mut ws_meso = SpatialWorkspace::new();
            let edges_meso = sync_snapshot_to_workspace(&snap, &mut ws_meso, Some(shader_id));
            let cam_meso = Camera2D::new([0.0, 0.0], 0.72);
            let ui_diff = WorkbenchUiState {
                active_drawer: ActiveDrawer::Diff,
                micro_pane_mode: MicroPaneMode::Combined,
                hovered_action: Some(WorkbenchAction::ApproveReview(1)),
                ..Default::default()
            };
            let mut scene_diff = Scene::new(Color::from_hex(0x0B1020));
            ws_meso.solve_and_emit(&mut engine, &cam_meso, &mut scene_diff);
            emit_taut_workbench(
                &mut scene_diff,
                &ws_meso,
                &snap,
                &edges_meso,
                &cam_meso,
                vp,
                0.9,
                ui_scale,
                Some("source"),
                &ui_diff,
            );
            let frame_diff = renderer
                .render_at_time(&scene_diff, &cam_meso, vp, 0.9)
                .unwrap();
            let layout_diff =
                compute_workbench_layout(vp, ui_scale, &snap, Some("source"), &ui_diff);
            let dr = layout_diff.drawer.expect("Diff drawer must be present");
            let mut amber_px = 0usize;
            for y in (dr[1] as u32)..((dr[1] + dr[3]) as u32).min(vp.height) {
                for x in (dr[0] as u32)..((dr[0] + dr[2]) as u32).min(vp.width) {
                    let [r, g, b, _] = frame_diff.pixel(x, y);
                    if r > 180 && g > 120 && b < 120 {
                        amber_px += 1;
                    }
                }
            }
            assert!(
                amber_px > 400,
                "expected amber risk/border pixels in DIFF drawer, got {amber_px}"
            );

            // 3. Meso zoom with Snapshots & TX drawer open
            let ui_snaps = WorkbenchUiState {
                active_drawer: ActiveDrawer::Snapshots,
                micro_pane_mode: MicroPaneMode::Combined,
                hovered_action: None,
                ..Default::default()
            };
            let mut scene_snaps = Scene::new(Color::from_hex(0x0B1020));
            ws_meso.emit_cached(&mut scene_snaps);
            emit_taut_workbench(
                &mut scene_snaps,
                &ws_meso,
                &snap,
                &edges_meso,
                &cam_meso,
                vp,
                1.1,
                ui_scale,
                Some("source"),
                &ui_snaps,
            );
            let frame_snaps = renderer
                .render_at_time(&scene_snaps, &cam_meso, vp, 1.1)
                .unwrap();
            assert!(frame_snaps
                .encode_png()
                .unwrap()
                .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk008");
                let _ = frame_micro.write_png("outputs/wrk008/micro_inspect.png");
                let _ = frame_diff.write_png("outputs/wrk008/diff_drawer.png");
                let _ = frame_snaps.write_png("outputs/wrk008/snapshots_drawer.png");
            }
        }
    }

    /// SPEC-008 Example 3: Bounded `TelemetryHistory` ring buffer & `drape-core` mapping.
    #[test]
    fn spec008_example_3_telemetry_history_ring_buffer_and_mapping() {
        let mut engine = load_drape_engine();
        let mut hist = TelemetryHistory::new(48);

        for step in 1..=60u64 {
            let mut snap = demo_diamond_snapshot(false);
            for st in &mut snap.status.nodes {
                st.cpu_usage_usec = Some(step * 100);
                st.memory_current = Some(step * 1024 * 1024);
            }
            hist.record_snapshot(&snap);
        }

        let src_buf = hist.get("source").expect("source telemetry recorded");
        assert_eq!(src_buf.cpu_ms.len(), 48);
        assert_eq!(src_buf.mem_mb.len(), 48);
        assert!((src_buf.cpu_ms.back().copied().unwrap() - 6.0).abs() < 1e-6);
        assert!((src_buf.mem_mb.back().copied().unwrap() - 60.0).abs() < 1e-6);

        let snap = demo_diamond_snapshot(false);
        let mut ws = SpatialWorkspace::new();
        let _ = sync_snapshot_to_workspace_full(
            &snap,
            &mut ws,
            None,
            MicroPaneMode::Combined,
            Some(&hist),
        );
        for card in &ws.cards {
            assert_eq!(card.sparklines.len(), 2);
            assert_eq!(card.sparklines[0].label, "CPU");
            assert_eq!(card.sparklines[1].label, "MEM");
        }
        for zoom in [0.68, 1.35] {
            let cam = Camera2D::new([0.0, 0.0], zoom);
            let _ = ws.solve_all(&mut engine, &cam);
            for card in &ws.cards {
                let s = card.last_solved().unwrap();
                assert!(verify_hard_invariants(&s.tree, &s.result).is_empty());
                assert!(s.sparkline_rect.is_some());
            }
        }
    }

    /// SPEC-008 Example 4: Headless golden renders of Taut Meso/Micro telemetry sparkline cards.
    #[test]
    fn spec008_example_4_headless_golden_taut_sparkline_cards() {
        let mut engine = load_drape_engine();
        let vp = Viewport::new(1280, 720);
        let ui_scale = 1.25;
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let shader_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let snap = demo_diamond_snapshot(false);
            let hist = TelemetryHistory::seeded_for_demo(&snap);

            let mut ws = SpatialWorkspace::new();
            let edges = sync_snapshot_to_workspace_full(
                &snap,
                &mut ws,
                Some(shader_id),
                MicroPaneMode::Combined,
                Some(&hist),
            );
            let ui = WorkbenchUiState::default();

            for (label, zoom, center, expected_tier) in [
                ("taut_sparkline_meso", 0.65, [0.0, 0.0], SemanticTier::Meso),
                ("taut_sparkline_micro", 1.32, [-450.0, 0.0], SemanticTier::Micro),
            ] {
                let cam = Camera2D::new(center, zoom);
                let mut scene = Scene::new(Color::from_hex(0x0B1020));
                ws.solve_and_emit(&mut engine, &cam, &mut scene);
                emit_taut_workbench(
                    &mut scene,
                    &ws,
                    &snap,
                    &edges,
                    &cam,
                    vp,
                    0.9,
                    ui_scale,
                    Some("source"),
                    &ui,
                );
                assert_eq!(ws.cards[0].last_solved().unwrap().tier, expected_tier);

                let frame = renderer.render_at_time(&scene, &cam, vp, 0.9).unwrap();
                assert!(frame
                    .encode_png()
                    .unwrap()
                    .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

                // Confirm distinct cyan (CPU) & emerald (MEM) sparkline pixels inside source card's sparkline_rect
                let sr = ws.cards[0].last_solved().unwrap().sparkline_rect.unwrap();
                let tl = cam.world_to_screen([sr.x, sr.y], vp);
                let br = cam.world_to_screen([sr.x + sr.w, sr.y + sr.h], vp);
                let x0 = (tl[0].max(0.0) as u32).min(vp.width - 1);
                let y0 = (tl[1].max(0.0) as u32).min(vp.height - 1);
                let x1 = (br[0].max(0.0) as u32).min(vp.width);
                let y1 = (br[1].max(0.0) as u32).min(vp.height);
                let mut cyan_px = 0usize;
                let mut green_px = 0usize;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let [r, g, b, _] = frame.pixel(x, y);
                        if b > 140 && g > 110 && r < 110 {
                            cyan_px += 1;
                        }
                        if g > 130 && r < 100 && b < 130 {
                            green_px += 1;
                        }
                    }
                }
                assert!(
                    cyan_px > 40 && green_px > 40,
                    "{label}: expected cyan ({cyan_px}) and green ({green_px}) sparkline pixels inside {sr:?}"
                );

                if dump && pref == AdapterPreference::Auto {
                    let _ = std::fs::create_dir_all("outputs/wrk010");
                    let _ = frame.write_png(format!("outputs/wrk010/{label}.png"));
                }
            }
        }
    }

    /// SPEC-010 Taut integration: verify minimap sits cleanly above Taut's bottom Watch/Review
    /// row (and dodges open right drawers) with zero overlap across `ui_scale in [1.0, 2.5]`.
    #[test]
    fn spec010_taut_minimap_non_overlap_across_ui_scales() {
        let (mut hook, ws) = TautCanvasHook::offline_demo();
        let vp = Viewport::new(1280, 720);
        let cam = Camera2D::new([0.0, 0.0], 0.65);

        for ui_scale in [1.0, 1.5, 2.0, 2.5] {
            // 1. Default state (review visible bottom-right, no drawer)
            let placement = hook
                .minimap_placement(vp, ui_scale)
                .expect("minimap must be visible when no drawer is open");
            let mm = gesso_layout::MinimapLayout::compute(&ws, &cam, vp, ui_scale, placement);
            let layout = compute_workbench_layout(
                vp,
                ui_scale,
                hook.snapshot(),
                Some("source"),
                hook.ui_state(),
            );
            assert!(
                !rects_overlap(mm.outer_rect, layout.hud),
                "ui_scale={ui_scale}: minimap overlaps HUD"
            );
            assert!(
                !rects_overlap(mm.outer_rect, layout.toolbar),
                "ui_scale={ui_scale}: minimap overlaps toolbar"
            );
            assert!(
                !rects_overlap(mm.outer_rect, layout.watch),
                "ui_scale={ui_scale}: minimap overlaps watch"
            );
            assert!(
                !rects_overlap(mm.outer_rect, layout.review),
                "ui_scale={ui_scale}: minimap overlaps review"
            );

            // 2. Active DIFF drawer on right -> minimap anchors left above WATCH (or yields on full-width HiDPI drawer)
            let mut ws_clone = SpatialWorkspace::new();
            ws_clone.cards = ws.cards.clone();
            ws_clone.edges = ws.edges.clone();
            hook.on_key("d", &mut ws_clone, ShaderId(0));
            if let Some(placement_d) = hook.minimap_placement(vp, ui_scale) {
                assert!(placement_d.align_left);
                let mm_d = gesso_layout::MinimapLayout::compute(
                    &ws_clone,
                    &cam,
                    vp,
                    ui_scale,
                    placement_d,
                );
                let layout_d = compute_workbench_layout(
                    vp,
                    ui_scale,
                    hook.snapshot(),
                    Some("source"),
                    hook.ui_state(),
                );
                assert!(!rects_overlap(mm_d.outer_rect, layout_d.watch));
                assert!(!rects_overlap(mm_d.outer_rect, layout_d.review));
                if let Some(dr) = layout_d.drawer {
                    assert!(
                        !rects_overlap(mm_d.outer_rect, dr),
                        "ui_scale={ui_scale}: minimap overlaps open drawer"
                    );
                }
            }
            // Close drawer for next iteration
            hook.on_key("d", &mut ws_clone, ShaderId(0));
        }

        // Also dump a golden Taut + Minimap PNG when GESSO_DUMP_PNG is set
        if std::env::var("GESSO_DUMP_PNG").is_ok() {
            let mut engine = load_drape_engine();
            let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto).unwrap();
            let status_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();
            let (taut_hook, mut taut_ws) = TautCanvasHook::offline_demo();
            for c in &mut taut_ws.cards {
                c.shader_id = Some(status_id);
            }
            let fit_cam = Camera2D::fit_bounds(taut_ws.bounds().unwrap(), vp, 96.0, 1.0);
            let mut scene = Scene::new(Color::from_hex(0x0B1020));
            taut_ws.solve_and_emit(&mut engine, &fit_cam, &mut scene);
            taut_hook.emit_overlay(&mut scene, &fit_cam, vp, 0.8, 1.35);
            if let Some(placement) = taut_hook.minimap_placement(vp, 1.35) {
                let _ = gesso_layout::emit_minimap(&mut scene, &taut_ws, &fit_cam, vp, 1.35, placement);
            }
            let frame = renderer.render_at_time(&scene, &fit_cam, vp, 0.8).unwrap();
            let _ = std::fs::create_dir_all("outputs/wrk012");
            let _ = frame.write_png("outputs/wrk012/taut_with_minimap.png");
        }
    }

    /// SPEC-014 Example 1: Bounded `WatchEventQueue` ring invariants + 2,500-packet real kernel
    /// `AF_UNIX` `SOCK_SEQPACKET` storm stress test with refresh coalescing.
    #[test]
    fn spec014_example_1_bounded_watch_queue_and_seqpacket_storm() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use std::time::{Duration, Instant};

        // Part 1: Deterministic unit ring-queue invariants (capacity = 64, push 2000)
        let q = WatchEventQueue::new(64);
        for seq in 1..=2000u64 {
            q.push(TautEvent {
                seq,
                event: "reactor_reaction".into(),
                node: Some("source".into()),
                from: None,
                to: None,
                detail: None,
            });
        }
        let stats = q.stats();
        assert_eq!(stats.capacity, 64);
        assert_eq!(stats.current_len, 64);
        assert_eq!(stats.high_water_mark, 64);
        assert_eq!(stats.total_received, 2000);
        assert_eq!(stats.total_dropped, 1936);

        let batch = q.drain_batch(32);
        assert!(batch.needs_refresh);
        assert_eq!(batch.total_dropped, 1968);
        assert_eq!(
            batch.total_dropped + batch.events.len() as u64,
            batch.total_received
        );
        assert_eq!(batch.events.len(), 32);
        assert_eq!(batch.events.first().unwrap().seq, 1969);
        assert_eq!(batch.events.last().unwrap().seq, 2000);
        for w in batch.events.windows(2) {
            assert_eq!(w[0].seq + 1, w[1].seq);
        }
        assert_eq!(q.stats().current_len, 0);

        // Part 2: Real kernel AF_UNIX SOCK_SEQPACKET 2,500-event storm into TautCanvasHook
        let (sock_path, listener) = bind_test_seqpacket("spec014_storm");
        let start_storm = Arc::new(AtomicBool::new(false));
        let stop_server = Arc::new(AtomicBool::new(false));
        let start_storm_srv = Arc::clone(&start_storm);
        let stop_server_srv = Arc::clone(&stop_server);

        let server = thread::spawn(move || {
            let mut storm_handle: Option<thread::JoinHandle<()>> = None;
            loop {
                if stop_server_srv.load(Ordering::Acquire) {
                    break;
                }
                let mut pfd = libc::pollfd {
                    fd: listener.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut pfd, 1, 20) };
                if ready <= 0 {
                    continue;
                }
                let cfd = unsafe {
                    libc::accept4(
                        listener.as_raw_fd(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_CLOEXEC,
                    )
                };
                if cfd < 0 {
                    continue;
                }
                let conn = unsafe { OwnedFd::from_raw_fd(cfd) };
                let mut buf = [0u8; 4096];
                let n = unsafe {
                    libc::recv(
                        conn.as_raw_fd(),
                        buf.as_mut_ptr().cast::<libc::c_void>(),
                        buf.len(),
                        0,
                    )
                };
                if n <= 0 {
                    continue;
                }
                let cmd = String::from_utf8_lossy(&buf[..n as usize]).to_string();
                if cmd == "WATCH" {
                    let ack = b"OK watching";
                    unsafe {
                        libc::send(
                            conn.as_raw_fd(),
                            ack.as_ptr().cast::<libc::c_void>(),
                            ack.len(),
                            libc::MSG_NOSIGNAL,
                        );
                    }
                    let start_flag = Arc::clone(&start_storm_srv);
                    storm_handle = Some(thread::spawn(move || {
                        while !start_flag.load(Ordering::Acquire) {
                            thread::sleep(Duration::from_millis(1));
                        }
                        for seq in 1..=2500u64 {
                            let pkt = format!(
                                "seq: {seq}\nevent: reactor_reaction\nfrom: source\nto: left"
                            );
                            let rc = unsafe {
                                libc::send(
                                    conn.as_raw_fd(),
                                    pkt.as_ptr().cast::<libc::c_void>(),
                                    pkt.len(),
                                    libc::MSG_NOSIGNAL,
                                )
                            };
                            if rc < 0 {
                                break;
                            }
                        }
                        // Keep socket open briefly so reader finishes draining kernel buffer
                        thread::sleep(Duration::from_millis(30));
                        drop(conn);
                    }));
                    continue;
                }
                let reply = match cmd.as_str() {
                    "STATUS" => "backend: cgroup-v2\nandon: clear\nwip: 1/2\nfaults: 0\npending_reviews: 0\n\nnode: source\nstate: running\npid: 7001\npinned: true\nleases: 0".to_string(),
                    "GRAPH" => "node: source\nlevel: 0\ngc_root: true\ngc_reachable: true\ndeclared_pulls: none\nactive_pulls: none\ninbound_leases: 0".to_string(),
                    "REVIEWS" => "reviews: 0\npending: 0".to_string(),
                    "ANDON" => "andon: clear".to_string(),
                    "FAULTS" => "faults: 0".to_string(),
                    "LOGS source" => "node: source\nlines: 1\n\n[ok] storm test ready".to_string(),
                    "INSPECT source" => "node: source\nstate: running\nsandbox: landlock\nseccomp: baseline\nallow_tcp: false".to_string(),
                    "SNAPSHOTS source" => "snapshots: 0\nnode: source".to_string(),
                    other => format!("ERR unknown {other}"),
                };
                unsafe {
                    libc::send(
                        conn.as_raw_fd(),
                        reply.as_ptr().cast::<libc::c_void>(),
                        reply.len(),
                        libc::MSG_NOSIGNAL,
                    );
                }
            }
            if let Some(h) = storm_handle {
                let _ = h.join();
            }
        });

        let client = TautSocketClient::new(&sock_path);
        let (mut hook, mut ws) = TautCanvasHook::live_with_watch_capacity(client, None, 128)
            .expect("live_with_watch_capacity must connect");
        assert_eq!(hook.live_refresh_count(), 0);

        // Release the 2,500-packet WATCH storm and tick the UI hook repeatedly
        start_storm.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut max_drain_tick = Duration::ZERO;
        while Instant::now() < deadline {
            let prev_refreshes = hook.live_refresh_count();
            let t0 = Instant::now();
            let _ = hook.on_tick(&mut ws, ShaderId(0));
            let dt = t0.elapsed();
            if hook.live_refresh_count() == prev_refreshes {
                max_drain_tick = max_drain_tick.max(dt);
            }
            if let Some(st) = hook.watch_queue_stats() {
                if st.total_received >= 2500 && st.current_len == 0 {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }

        let final_stats = hook.watch_queue_stats().expect("bounded watch queue active");
        assert_eq!(final_stats.total_received, 2500);
        assert!(
            final_stats.high_water_mark <= 128,
            "queue exceeded bound 128: {}",
            final_stats.high_water_mark
        );
        assert!(
            hook.live_refresh_count() <= 2,
            "refresh coalescing failed under 2500-event storm: {} refreshes",
            hook.live_refresh_count()
        );
        assert!(
            max_drain_tick < Duration::from_millis(5),
            "on_tick drain exceeded 5ms: {max_drain_tick:?}"
        );
        assert_eq!(
            hook.snapshot().recent_events.last().map(|e| e.seq),
            Some(2500),
            "newest event seq=2500 must survive coalescing"
        );

        stop_server.store(true, Ordering::Release);
        drop(hook);
        let _ = server.join();
        let _ = std::fs::remove_file(&sock_path);
    }

    /// SPEC-014 Example 2: Live `AF_UNIX` `SOCK_SEQPACKET` loopback & offline `CALL`/`REACT`/`STEP`
    /// RPC execution + `ActiveDrawer::Ops` zero-overlap check across `ui_scale`.
    #[test]
    fn spec014_example_2_call_react_step_loopback_and_offline_ops_drawer() {
        // Part 1: Real AF_UNIX SOCK_SEQPACKET loopback verifying exact wire payloads
        let (sock_path, listener) = bind_test_seqpacket("spec014_ops");
        let server = thread::spawn(move || {
            for _ in 0..4 {
                let cfd = unsafe {
                    libc::accept4(
                        listener.as_raw_fd(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_CLOEXEC,
                    )
                };
                if cfd < 0 {
                    break;
                }
                let conn = unsafe { OwnedFd::from_raw_fd(cfd) };
                let mut buf = [0u8; 4096];
                let n = unsafe {
                    libc::recv(
                        conn.as_raw_fd(),
                        buf.as_mut_ptr().cast::<libc::c_void>(),
                        buf.len(),
                        0,
                    )
                };
                if n <= 0 {
                    continue;
                }
                let cmd = String::from_utf8_lossy(&buf[..n as usize]).to_string();
                let reply = match cmd.as_str() {
                    "CALL source\nping" => "OK call\nnode: source\npong: true".to_string(),
                    "REACT 0,0 until=10 source.x=42" => {
                        "OK reacted\nwaves: 2\nfired: source, left".to_string()
                    }
                    "STEP left commit=true\nmigrate" => {
                        "OK step_committed\nnode: left\ncommit_snap: snap-020".to_string()
                    }
                    "STEP left commit=false\ndry" => {
                        "OK step_rolled_back\nnode: left\ncommit: false".to_string()
                    }
                    other => format!("ERR unexpected: {other:?}"),
                };
                unsafe {
                    libc::send(
                        conn.as_raw_fd(),
                        reply.as_ptr().cast::<libc::c_void>(),
                        reply.len(),
                        libc::MSG_NOSIGNAL,
                    );
                }
            }
        });

        let client = TautSocketClient::new(&sock_path);
        let call_r = client.call_node("source", "ping").expect("CALL loopback");
        assert!(call_r.contains("pong: true"), "got {call_r}");
        let react_r = client
            .react("0,0 until=10 source.x=42")
            .expect("REACT loopback");
        assert!(react_r.contains("waves: 2"), "got {react_r}");
        let step_c = client
            .step_node("left", "migrate", true)
            .expect("STEP commit loopback");
        assert!(step_c.contains("snap-020"), "got {step_c}");
        let step_d = client
            .step_node("left", "dry", false)
            .expect("STEP dry loopback");
        assert!(step_d.contains("step_rolled_back"), "got {step_d}");

        let _ = server.join();
        let _ = std::fs::remove_file(&sock_path);

        // Part 2: Offline Ops drawer end-to-end state machine + keyboard text input
        let (mut hook, mut ws) = TautCanvasHook::offline_demo();
        let vp = Viewport::new(1280, 720);
        let shader = ShaderId(0);

        assert!(hook.on_key("o", &mut ws, shader));
        assert_eq!(hook.ui_state().active_drawer, ActiveDrawer::Ops);

        // Type into OpsPayload and execute via Enter
        assert!(hook.dispatch_action(WorkbenchAction::FocusOpsPayload, &mut ws, shader));
        assert!(hook.wants_text_input());
        // Clear default "status" and type "ping"
        for _ in 0..8 {
            assert!(hook.on_text_input(Some("Backspace"), None, &mut ws, shader));
        }
        assert!(hook.on_text_input(None, Some("ping"), &mut ws, shader));
        assert_eq!(hook.ui_state().ops_payload, "ping");
        assert!(hook.on_text_input(Some("Enter"), None, &mut ws, shader));
        assert!(!hook.wants_text_input());
        assert!(hook.ui_state().ops_last_ok);
        assert!(
            hook.ui_state()
                .ops_last_reply
                .iter()
                .any(|l| l.contains("echo: ping"))
        );
        assert_eq!(
            hook.snapshot().recent_events.last().unwrap().event,
            "call_ok"
        );

        // Execute React, StepCommit, StepDryRun via actions
        for (mode, expected_ev) in [
            (OpsMode::React, "reactor_reaction"),
            (OpsMode::StepCommit, "step_committed"),
            (OpsMode::StepDryRun, "step_rolled_back"),
        ] {
            assert!(hook.dispatch_action(WorkbenchAction::SetOpsMode(mode), &mut ws, shader));
            assert!(hook.dispatch_action(WorkbenchAction::ExecuteOps, &mut ws, shader));
            assert_eq!(
                hook.snapshot().recent_events.last().unwrap().event,
                expected_ev
            );
            assert!(hook.ui_state().ops_last_ok);
            assert!(!hook.ui_state().ops_last_reply.is_empty());
        }

        // Verify zero button overlap across ui_scale in [1.0, 1.5, 2.0, 2.5] with Ops drawer open
        for scale in [1.0, 1.5, 2.0, 2.5] {
            let l = compute_workbench_layout(vp, scale, hook.snapshot(), Some("source"), hook.ui_state());
            assert!(l.drawer.is_some());
            for (i, a) in l.buttons.iter().enumerate() {
                for (j, b) in l.buttons.iter().enumerate() {
                    if i < j {
                        assert!(
                            !rects_overlap(a.rect, b.rect),
                            "Ops drawer button overlap at scale={scale}: '{}' vs '{}'",
                            a.label,
                            b.label
                        );
                    }
                }
            }
        }
    }

    /// SPEC-014 Example 3: `Micro` log severity + substring filtering with 0 `drape-core` violations.
    #[test]
    fn spec014_example_3_micro_log_severity_and_substring_filtering() {
        let mut engine = load_drape_engine();
        let sample_lines = vec![
            "[00:01] INFO booted landlock ABI 8".to_string(),
            "[00:02] OK pull_granted lease #11".to_string(),
            "[00:03] WARN rss 15.1M / 16.0M".to_string(),
            "[00:04] WARN retry backoff 250ms".to_string(),
            "[00:05] ERROR lease_denied for right".to_string(),
            "[00:06] ANDON: cgroup memory.max exceeded".to_string(),
        ];

        // All
        let f_all = LogFilter {
            query: String::new(),
            severity: LogSeverityFilter::All,
        };
        let (all_out, all_total) = f_all.filter_lines(&sample_lines);
        assert_eq!(all_total, 6);
        assert_eq!(all_out.len(), 6);

        // WarnPlus
        let f_warn = LogFilter {
            query: String::new(),
            severity: LogSeverityFilter::WarnPlus,
        };
        let (warn_out, warn_total) = f_warn.filter_lines(&sample_lines);
        assert_eq!(warn_total, 6);
        assert_eq!(warn_out.len(), 4);
        assert!(warn_out.iter().all(|l| !l.contains("INFO") && !l.contains("OK ")));

        // ErrorOnly
        let f_err = LogFilter {
            query: String::new(),
            severity: LogSeverityFilter::ErrorOnly,
        };
        let (err_out, err_total) = f_err.filter_lines(&sample_lines);
        assert_eq!(err_total, 6);
        assert_eq!(err_out.len(), 2);
        assert!(err_out[0].contains("lease_denied"));
        assert!(err_out[1].contains("ANDON"));

        // Case-insensitive substring + ErrorOnly
        let f_lease = LogFilter {
            query: "LEASE".to_string(),
            severity: LogSeverityFilter::ErrorOnly,
        };
        let (lease_out, lease_total) = f_lease.filter_lines(&sample_lines);
        assert_eq!(lease_total, 6);
        assert_eq!(lease_out, vec!["[00:05] ERROR lease_denied for right"]);

        // Sync into SpatialWorkspace & verify Micro header + non-matching diagnostic + 0 Drape violations
        let mut snap = demo_diamond_snapshot(false);
        snap.logs.insert("source".to_string(), sample_lines);
        let mut ws = SpatialWorkspace::new();
        let _ = sync_snapshot_to_workspace_with_filter(
            &snap,
            &mut ws,
            None,
            MicroPaneMode::Logs,
            None,
            Some(&f_lease),
        );
        let src_card = ws.cards.iter().find(|c| c.id == "source").unwrap();
        assert_eq!(src_card.code_language, gesso_layout::CodeLanguage::Log);
        assert!(src_card.code_lines[0].contains("(1/6)"));
        assert!(src_card.code_lines[1].contains("lease_denied"));

        let f_none = LogFilter {
            query: "does_not_exist_xyz".to_string(),
            severity: LogSeverityFilter::All,
        };
        let _ = sync_snapshot_to_workspace_with_filter(
            &snap,
            &mut ws,
            None,
            MicroPaneMode::Logs,
            None,
            Some(&f_none),
        );
        let src_empty = ws.cards.iter().find(|c| c.id == "source").unwrap();
        assert!(
            src_empty
                .code_lines
                .iter()
                .any(|l| l.contains("(0/6 matching lines)")),
            "expected explicit 0/6 diagnostic, got {:?}",
            src_empty.code_lines
        );

        let cam = Camera2D::new([-450.0, 0.0], 1.4);
        let _ = ws.solve_all(&mut engine, &cam);
        for card in &ws.cards {
            let solved = card.last_solved().unwrap();
            assert!(verify_hard_invariants(&solved.tree, &solved.result).is_empty());
        }
    }

    /// SPEC-014 Example 4: Headless golden render of `ActiveDrawer::Ops` + filtered `Micro` logs
    /// on both `AdapterPreference::Auto` and `AdapterPreference::SoftwareFallback`.
    #[test]
    fn spec014_example_4_headless_golden_ops_drawer_and_filtered_logs() {
        let mut engine = load_drape_engine();
        let vp = Viewport::new(1280, 720);
        let ui_scale = 1.25;
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        for pref in [AdapterPreference::Auto, AdapterPreference::SoftwareFallback] {
            let Ok(mut renderer) = HeadlessRenderer::new(pref) else {
                assert_ne!(pref, AdapterPreference::Auto);
                continue;
            };
            let shader_id = renderer.register_shader(STATUS_SHADER_WGSL).unwrap();

            let mut snap = demo_diamond_snapshot(false);
            snap.logs.insert(
                "source".to_string(),
                vec![
                    "[00:01] INFO landlock ABI 8 + seccomp armed".to_string(),
                    "[00:02] OK react(0,0) -> emit x=42".to_string(),
                    "[00:03] WARN rss 14.8M / 16.0M approaching cap".to_string(),
                    "[00:04] ERROR lease_denied timeout on right".to_string(),
                    "[00:05] WARN retry backoff 250ms succeeded".to_string(),
                ],
            );
            let hist = TelemetryHistory::seeded_for_demo(&snap);

            let ui = WorkbenchUiState {
                active_drawer: ActiveDrawer::Ops,
                micro_pane_mode: MicroPaneMode::Logs,
                hovered_action: Some(WorkbenchAction::ExecuteOps),
                ops_mode: OpsMode::React,
                ops_payload: "0,0 until=10 source.x=42".to_string(),
                ops_focus: OpsInputFocus::OpsPayload,
                ops_last_command: Some("REACT 0,0 until=10 source.x=42".to_string()),
                ops_last_reply: vec![
                    "OK reacted".to_string(),
                    "spec: 0,0 until=10 source.x=42".to_string(),
                    "waves: 3".to_string(),
                    "fired: source, left, right, sink".to_string(),
                ],
                ops_last_ok: true,
                log_filter: LogFilter {
                    query: String::new(),
                    severity: LogSeverityFilter::WarnPlus,
                },
                watch_dropped_total: 412,
            };

            let mut ws = SpatialWorkspace::new();
            let edges = sync_snapshot_to_workspace_with_filter(
                &snap,
                &mut ws,
                Some(shader_id),
                ui.micro_pane_mode,
                Some(&hist),
                Some(&ui.log_filter),
            );
            // Give `source` card slightly taller Micro inspection height so all filtered log lines
            // (header + WARN + ERROR + WARN) render clearly between toolbar and WATCH stream.
            if let Some(src) = ws.cards.iter_mut().find(|c| c.id == "source") {
                src.rect.h = 440.0;
            }
            let cam = Camera2D::new([-215.0, 62.0], 1.14);
            let mut scene = Scene::new(Color::from_hex(0x0B1020));
            ws.solve_and_emit(&mut engine, &cam, &mut scene);
            for card in &ws.cards {
                let solved = card.last_solved().unwrap();
                assert!(verify_hard_invariants(&solved.tree, &solved.result).is_empty());
            }
            assert_eq!(ws.cards[0].last_solved().unwrap().tier, SemanticTier::Micro);
            assert!(ws.cards[0].code_lines[0].contains("(3/5)"));

            emit_taut_workbench(
                &mut scene,
                &ws,
                &snap,
                &edges,
                &cam,
                vp,
                0.9,
                ui_scale,
                Some("source"),
                &ui,
            );

            let layout = compute_workbench_layout(vp, ui_scale, &snap, Some("source"), &ui);
            let dr = layout.drawer.expect("Ops drawer must be present");
            for (i, a) in layout.buttons.iter().enumerate() {
                for (j, b) in layout.buttons.iter().enumerate() {
                    if i < j {
                        assert!(!rects_overlap(a.rect, b.rect));
                    }
                }
            }

            let frame = renderer.render_at_time(&scene, &cam, vp, 0.9).unwrap();
            assert!(frame
                .encode_png()
                .unwrap()
                .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

            // Confirm Ops drawer rendered distinct cyan/emerald border & control pixels
            let mut accent_px = 0usize;
            for y in (dr[1] as u32)..((dr[1] + dr[3]) as u32).min(vp.height) {
                for x in (dr[0] as u32)..((dr[0] + dr[2]) as u32).min(vp.width) {
                    let [r, g, b, _] = frame.pixel(x, y);
                    if (b > 130 && g > 110 && r < 140) || (g > 140 && r < 110) {
                        accent_px += 1;
                    }
                }
            }
            assert!(
                accent_px > 400,
                "expected accent pixels inside Ops drawer, got {accent_px}"
            );

            if dump && pref == AdapterPreference::Auto {
                let _ = std::fs::create_dir_all("outputs/wrk016");
                let _ = frame.write_png("outputs/wrk016/taut_ops_and_log_filter.png");
            }
        }
    }
}
