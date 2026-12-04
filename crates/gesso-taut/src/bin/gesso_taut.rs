//! Flagship Gesso spatial UI binary for Taut Canvas Supervisor.
//!
//! Usage:
//!   cargo run --release -p gesso-taut --bin gesso_taut -- --demo
//!   cargo run --release -p gesso-taut --bin gesso_taut -- --name taut-custom
//!   cargo run --release -p gesso-taut --bin gesso_taut -- --sock /tmp/taut-diamond.sock

use std::path::PathBuf;

use gesso_core::Camera2D;
use gesso_taut::{TautCanvasHook, TautSocketClient, default_socket_path, named_socket_path};
use gesso_window::{WindowOptions, run_interactive_with_options};

fn main() {
    let mut sock_override: Option<PathBuf> = None;
    let mut name_override: Option<String> = None;
    let mut canvas_override: Option<PathBuf> = None;
    let mut layout_override: Option<PathBuf> = None;
    let mut force_demo = false;
    let mut weights_path = std::env::var("GESSO_DRAPE_WEIGHTS")
        .ok()
        .or_else(|| Some("assets/drape_phase3b.drap".to_string()));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--sock=") {
            sock_override = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--name=") {
            name_override = Some(val.to_string());
            continue;
        }
        if let Some(val) = arg.strip_prefix("--canvas=") {
            canvas_override = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--layout=") {
            layout_override = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--weights=") {
            weights_path = Some(val.to_string());
            continue;
        }
        if let Some(val) = arg.strip_prefix("--ui-scale=") {
            unsafe {
                std::env::set_var("GESSO_UI_SCALE", val);
            }
            continue;
        }
        match arg.as_str() {
            "--demo" | "--replay" => force_demo = true,
            "--sock" => {
                let Some(val) = args.next() else {
                    eprintln!("--sock requires a path argument");
                    std::process::exit(2);
                };
                sock_override = Some(PathBuf::from(val));
            }
            "--name" => {
                let Some(val) = args.next() else {
                    eprintln!("--name requires an instance name");
                    std::process::exit(2);
                };
                name_override = Some(val);
            }
            "--canvas" => {
                let Some(val) = args.next() else {
                    eprintln!("--canvas requires a .canvas file path");
                    std::process::exit(2);
                };
                canvas_override = Some(PathBuf::from(val));
            }
            "--layout" => {
                let Some(val) = args.next() else {
                    eprintln!("--layout requires a JSON file path");
                    std::process::exit(2);
                };
                layout_override = Some(PathBuf::from(val));
            }
            "--weights" => {
                weights_path = args.next();
            }
            "--ui-scale" => {
                if let Some(val) = args.next() {
                    unsafe {
                        std::env::set_var("GESSO_UI_SCALE", val);
                    }
                }
            }
            "-h" | "--help" => {
                println!(
                    "gesso_taut — Spatial infinite-canvas UI for Taut Canvas Supervisor\n\n\
                     OPTIONS:\n  \
                     --name <unit>     Connect by Taut instance name ($XDG_RUNTIME_DIR/<unit>.sock or /tmp/<unit>-<uid>.sock)\n  \
                     --sock <path>     Connect to explicit Taut AF_UNIX SOCK_SEQPACKET socket path\n  \
                     --canvas <path>   Optional .canvas file path for live DIFF / RELOAD workbench preview\n  \
                     --layout <path>   Optional JSON file to restore & auto-save card geometry and camera\n  \
                     --demo            Launch offline 4-node Diamond Reactor interactive demo\n  \
                     --weights <path>  Optional DRAP weights path (default: assets/drape_phase3b.drap)\n  \
                     --ui-scale <num>  Override auxiliary overlay scale (e.g. 1.0, 1.5, 2.0)\n\n\
                     CONTROLS:\n  \
                     Drag bg / minimap: pan | Wheel: zoom to cursor | Drag card: move | Double-click header: focus Micro\n  \
                     Click card PIN pill or toolbar/drawer/review/ANDON buttons directly!\n  \
                     F: fit all | M: toggle minimap | / or Ctrl+K: search cards | 1/2/3: Macro/Meso/Micro | R: reset\n  \
                     ,/. or F1/F2 or [/]: UI scale | 0: reset UI scale | H: GNN/Heuristic | Space: pause | Esc: quit\n  \
                     P: pin/unpin | I: Inspect/Logs | S: Snapshots | T/B: TX begin-commit/rollback | D: Diff | E: Faults | O: Ops (CALL/REACT/STEP) | L: log severity | G: log search | A/X: review | !: ANDON | W: watch"
                );
                return;
            }
            other => {
                eprintln!("Unknown argument: {other} (try --help)");
                std::process::exit(2);
            }
        }
    }

    if sock_override.is_some() && name_override.is_some() {
        eprintln!("cannot combine --sock and --name; specify only one");
        std::process::exit(2);
    }

    let explicit_target = sock_override.is_some() || name_override.is_some();
    let (title, hook, workspace) = if force_demo {
        let (h, ws) = TautCanvasHook::offline_demo();
        ("Gesso × Taut — Offline Diamond Reactor Demo".to_string(), h, ws)
    } else {
        let sock = if let Some(p) = sock_override {
            p
        } else if let Some(ref name) = name_override {
            match named_socket_path(name) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(2);
                }
            }
        } else {
            default_socket_path()
        };

        match TautCanvasHook::live_with_canvas(TautSocketClient::new(&sock), canvas_override) {
            Ok((h, ws)) => {
                let label = name_override
                    .as_deref()
                    .map(|n| format!("Gesso × Taut — {n}"))
                    .unwrap_or_else(|| "Gesso × Taut — Live Canvas Supervisor".to_string());
                (label, h, ws)
            }
            Err(err) if explicit_target => {
                eprintln!(
                    "Failed to connect to Taut daemon at {}: {err}",
                    sock.display()
                );
                std::process::exit(1);
            }
            Err(err) => {
                eprintln!(
                    "No live Taut daemon at {} ({err}); falling back to --demo mode.",
                    sock.display()
                );
                let (h, ws) = TautCanvasHook::offline_demo();
                ("Gesso × Taut — Offline Demo (no live daemon)".to_string(), h, ws)
            }
        }
    };

    let options = WindowOptions {
        layout_path: layout_override,
        show_minimap: true,
        export_dir: None,
    };
    if let Err(err) = run_interactive_with_options(
        title,
        workspace,
        weights_path,
        Camera2D::new([0.0, 0.0], 0.65),
        hook,
        options,
    ) {
        eprintln!("gesso_taut exited with error: {err}");
        std::process::exit(1);
    }
}
