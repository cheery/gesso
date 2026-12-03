//! Gesso Taut: Spatial infinite-canvas UI for the Taut Canvas Supervisor.

pub mod app;
pub mod client;
pub mod mapper;
pub mod overlay;
pub mod protocol;

pub use app::{TautBackend, TautCanvasHook};
pub use client::{TautSocketClient, default_socket_path, named_socket_path};
pub use mapper::{EdgeMeta, sync_snapshot_to_workspace};
pub use overlay::{OverlayScreenLayout, compute_overlay_layout, emit_taut_overlays};
pub use protocol::{
    TautAndonState, TautEvent, TautGraphNode, TautNodeStatus, TautReviewItem, TautSnapshot,
    TautStatusSnapshot, demo_diamond_snapshot, parse_andon, parse_cards, parse_event, parse_graph,
    parse_logs, parse_reviews, parse_status,
};

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::thread;

    use gesso_core::{
        AdapterPreference, Camera2D, Color, HeadlessRenderer, Scene, Viewport, WorldRect,
    };
    use gesso_layout::{
        DrapeLayoutEngine, STATUS_SHADER_WGSL, SemanticTier, SpatialWorkspace,
        verify_hard_invariants,
    };

    use super::*;

    fn load_drape_engine() -> DrapeLayoutEngine {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let weights = manifest_dir.join("../../assets/drape_phase3b.drap");
        DrapeLayoutEngine::from_drap_or_fallback(weights)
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
        let sock_path = std::env::temp_dir().join(format!(
            "gesso-taut-test-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let _ = std::fs::remove_file(&sock_path);

        // Bind a real kernel AF_UNIX SOCK_SEQPACKET listener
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
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 16) }, 0);

        let server = thread::spawn(move || {
            let mut watch_fd: Option<OwnedFd> = None;
            // Handle 1 WATCH + 4 snapshot queries + 2 LOGS + 1 PIN = 8 connections
            for _ in 0..8 {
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
                    "LOGS source" => "node: source\nlines: 1\n\n[ok] booted".to_string(),
                    "LOGS left" => "node: left\nlines: 1\n\n[ok] ready".to_string(),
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

        let snap = client.fetch_snapshot(vec![ev]).expect("fetch_snapshot must succeed");
        assert_eq!(snap.status.nodes.len(), 2);
        assert_eq!(snap.graph.len(), 2);
        assert_eq!(snap.pending_reviews().len(), 1);
        assert_eq!(snap.logs.get("source").unwrap()[0], "[ok] booted");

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

        // Active edges vs inactive declared edge (right -> sink)
        assert!(edges.iter().find(|e| e.from_name == "source" && e.to_name == "left").unwrap().active);
        assert!(!edges.iter().find(|e| e.from_name == "right" && e.to_name == "sink").unwrap().active);

        // Manually move and resize `left`, then refresh snapshot -> geometry MUST survive!
        let left_card = ws.cards.iter_mut().find(|c| c.id == "left").unwrap();
        left_card.rect = WorldRect::new(123.0, -45.0, 460.0, 350.0);

        let snap2 = demo_diamond_snapshot(true);
        let _ = sync_snapshot_to_workspace(&snap2, &mut ws, None);
        let left_after = ws.cards.iter().find(|c| c.id == "left").unwrap().rect;
        assert_eq!(left_after, WorldRect::new(123.0, -45.0, 460.0, 350.0));

        // Solve all 4 cards across Macro, Meso, Micro -> 0 Drape hard violations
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

            // 1. Normal Diamond Reactor across Macro, Meso, Micro with review card + pull pulses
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

            // 2. ANDON HALTED state -> verify unmistakable red top Andon banner pixels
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
            let frame_andon = renderer.render_at_time(&scene_andon, &cam_andon, vp, 1.4).unwrap();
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

        // Verify larger ui_scale renders strictly more auxiliary overlay foreground pixels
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
}
