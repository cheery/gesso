//! Flagship Gesso spatial UI binary for Taut Canvas Supervisor.
//!
//! Usage:
//!   cargo run --release -p gesso-taut --bin gesso_taut -- --demo
//!   cargo run --release -p gesso-taut --bin gesso_taut -- --sock /tmp/taut-diamond.sock

use std::path::PathBuf;

use gesso_core::Camera2D;
use gesso_taut::{TautCanvasHook, TautSocketClient, default_socket_path};
use gesso_window::run_interactive_with_hook;

fn main() {
    let mut sock_override: Option<PathBuf> = None;
    let mut force_demo = false;
    let mut weights_path = std::env::var("GESSO_DRAPE_WEIGHTS")
        .ok()
        .or_else(|| Some("assets/drape_phase3b.drap".to_string()));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" | "--replay" => force_demo = true,
            "--sock" => {
                sock_override = args.next().map(PathBuf::from);
            }
            "--weights" => {
                weights_path = args.next();
            }
            "--ui-scale" => {
                if let Some(val) = args.next() {
                    // Propagate explicit CLI UI scale override into gesso-window
                    unsafe {
                        std::env::set_var("GESSO_UI_SCALE", val);
                    }
                }
            }
            "-h" | "--help" => {
                println!(
                    "gesso_taut — Spatial infinite-canvas UI for Taut Canvas Supervisor\n\n\
                     OPTIONS:\n  \
                     --sock <path>     Connect to live Taut AF_UNIX SOCK_SEQPACKET socket\n  \
                     --demo            Launch offline 4-node Diamond Reactor interactive demo\n  \
                     --weights <path>  Optional DRAP weights path (default: assets/drape_phase3b.drap)\n  \
                     --ui-scale <num>  Override auxiliary overlay scale (e.g. 1.0, 1.5, 2.0)\n\n\
                     CONTROLS:\n  \
                     Drag bg: pan | Wheel: zoom to cursor | Drag card: move | Bottom-right grip: Drape resize\n  \
                     1/2/3: Macro/Meso/Micro | ,/. or F1/F2 or [/]: UI scale | 0: reset UI scale\n  \
                     H: GNN/Heuristic | Space: pause shaders (0% idle CPU) | R: reset camera | Esc: quit\n  \
                     P: pin/unpin selected | A/X: approve/reject pending review | !: ANDON pull/clear | W: watch/pulse"
                );
                return;
            }
            other => {
                eprintln!("Unknown argument: {other} (try --help)");
                std::process::exit(2);
            }
        }
    }

    let (title, hook, workspace) = if force_demo {
        let (h, ws) = TautCanvasHook::offline_demo();
        ("Gesso × Taut — Offline Diamond Reactor Demo", h, ws)
    } else {
        let sock = sock_override.unwrap_or_else(default_socket_path);
        match TautCanvasHook::live(TautSocketClient::new(&sock)) {
            Ok((h, ws)) => ("Gesso × Taut — Live Canvas Supervisor", h, ws),
            Err(err) => {
                eprintln!(
                    "No live Taut daemon at {} ({err}); falling back to --demo mode.",
                    sock.display()
                );
                let (h, ws) = TautCanvasHook::offline_demo();
                ("Gesso × Taut — Offline Demo (no live daemon)", h, ws)
            }
        }
    };

    if let Err(err) = run_interactive_with_hook(
        title,
        workspace,
        weights_path,
        Camera2D::new([0.0, 0.0], 0.65),
        hook,
    ) {
        eprintln!("gesso_taut exited with error: {err}");
        std::process::exit(1);
    }
}
