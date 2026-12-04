//! Interactive live-reloading Python canvas runner for Gesso (`SPEC-013`).
//!
//! Usage:
//!   cargo run --release -p gesso-window --bin gesso_watch -- python/examples/live_spatial_notebook.py
//!   cargo run --release -p gesso-window --bin gesso_watch -- --snapshot /tmp/canvas.json

use std::path::PathBuf;

use gesso_core::Camera2D;
use gesso_window::{PythonWatchHook, WindowOptions, run_interactive_with_options};

fn main() {
    let mut script_path: Option<PathBuf> = None;
    let mut snapshot_path: Option<PathBuf> = None;
    let mut layout_path: Option<PathBuf> = None;
    let mut export_dir: Option<PathBuf> = None;
    let mut python_bin: Option<String> = None;
    let mut weights_path = std::env::var("GESSO_DRAPE_WEIGHTS")
        .ok()
        .or_else(|| Some("assets/drape_phase3b.drap".to_string()));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--snapshot=") {
            snapshot_path = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--layout=") {
            layout_path = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--export-dir=") {
            export_dir = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--python=") {
            python_bin = Some(val.to_string());
            continue;
        }
        if let Some(val) = arg.strip_prefix("--weights=") {
            weights_path = Some(val.to_string());
            continue;
        }
        match arg.as_str() {
            "--snapshot" => {
                let Some(val) = args.next() else {
                    eprintln!("--snapshot requires a JSON file path");
                    std::process::exit(2);
                };
                snapshot_path = Some(PathBuf::from(val));
            }
            "--layout" => {
                let Some(val) = args.next() else {
                    eprintln!("--layout requires a JSON file path");
                    std::process::exit(2);
                };
                layout_path = Some(PathBuf::from(val));
            }
            "--export-dir" => {
                let Some(val) = args.next() else {
                    eprintln!("--export-dir requires a directory path");
                    std::process::exit(2);
                };
                export_dir = Some(PathBuf::from(val));
            }
            "--python" => {
                python_bin = args.next();
            }
            "--weights" => {
                weights_path = args.next();
            }
            "-h" | "--help" => {
                println!(
                    "gesso_watch — Live-reloading interactive Python canvas runner\n\n\
                     USAGE:\n  \
                     gesso_watch <script.py> [--layout <file.json>] [--export-dir <dir>]\n  \
                     gesso_watch --snapshot <canvas.json>\n\n\
                     CONTROLS:\n  \
                     Save <script.py> to hot-reload live (preserves dragged cards; shows inline errors on failure)\n  \
                     U: force reload | Ctrl+S: export PNG + SVG snapshot | F: fit all | M: minimap | / or Ctrl+K: search"
                );
                return;
            }
            other if !other.starts_with('-') && script_path.is_none() => {
                script_path = Some(PathBuf::from(other));
            }
            other => {
                eprintln!("Unknown argument: {other} (try --help)");
                std::process::exit(2);
            }
        }
    }

    let (hook, workspace) = if let Some(snap) = snapshot_path {
        PythonWatchHook::from_json_snapshot(snap)
    } else if let Some(script) = script_path {
        PythonWatchHook::from_python_script(script, python_bin, None)
    } else {
        eprintln!("Missing <script.py> or --snapshot <file.json> (try --help)");
        std::process::exit(2);
    };

    let title = hook
        .window_title()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| "Gesso Watch — Live Python Spatial Canvas".to_string());
    let initial_cam = hook.initial_camera().unwrap_or_else(|| {
        workspace
            .bounds()
            .map(|b| Camera2D::fit_bounds(b, gesso_core::Viewport::new(1280, 720), 64.0, 1.1))
            .unwrap_or_else(|| Camera2D::new([0.0, 0.0], 0.85))
    });

    let options = WindowOptions {
        layout_path,
        show_minimap: true,
        export_dir,
    };
    if let Err(err) = run_interactive_with_options(
        title,
        workspace,
        weights_path,
        initial_cam,
        hook,
        options,
    ) {
        eprintln!("gesso_watch exited with error: {err}");
        std::process::exit(1);
    }
}
