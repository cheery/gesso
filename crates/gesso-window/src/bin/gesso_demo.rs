//! Interactive Gesso spatial canvas demo (Wayland/X11).
//!
//! Run: `cargo run --release -p gesso-window --bin gesso_demo`
//! Optional layout persistence: `... -- --layout /tmp/gesso-demo-layout.json`

use std::path::PathBuf;

use gesso_core::Camera2D;
use gesso_layout::SpatialWorkspace;
use gesso_window::{NoopHook, WindowOptions, run_interactive_with_options};

fn main() {
    let mut layout_path: Option<PathBuf> = None;
    let mut weights_path = std::env::var("GESSO_DRAPE_WEIGHTS")
        .ok()
        .or_else(|| Some("assets/drape_phase3b.drap".to_string()));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--layout=") {
            layout_path = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--weights=") {
            weights_path = Some(val.to_string());
            continue;
        }
        match arg.as_str() {
            "--layout" => {
                let Some(val) = args.next() else {
                    eprintln!("--layout requires a JSON file path");
                    std::process::exit(2);
                };
                layout_path = Some(PathBuf::from(val));
            }
            "--weights" => {
                weights_path = args.next();
            }
            "-h" | "--help" => {
                println!(
                    "gesso_demo — Interactive Gesso spatial canvas & Drape demo\n\n\
                     OPTIONS:\n  \
                     --layout <path>   Load & auto-save card geometry + camera JSON\n  \
                     --weights <path>  Optional DRAP weights path (default: assets/drape_phase3b.drap)\n\n\
                     CONTROLS:\n  \
                     Drag bg / minimap: pan | Wheel: zoom to cursor | Drag card: move | Double-click header: focus Micro\n  \
                     F: fit all | M: toggle minimap | / or Ctrl+K: search cards | 1/2/3: Macro/Meso/Micro | R: reset | Esc: quit"
                );
                return;
            }
            other => {
                eprintln!("Unknown argument: {other} (try --help)");
                std::process::exit(2);
            }
        }
    }

    let workspace = SpatialWorkspace::demo_taut_workspace(None);
    let options = WindowOptions {
        layout_path,
        show_minimap: true,
        export_dir: None,
    };
    if let Err(err) = run_interactive_with_options(
        "Gesso — Spatial Canvas + Drape Demo",
        workspace,
        weights_path,
        Camera2D::new([20.0, 0.0], 0.95),
        NoopHook,
        options,
    ) {
        eprintln!("gesso_demo exited with error: {err}");
        std::process::exit(1);
    }
}
