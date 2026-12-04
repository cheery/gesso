//! Interactive live-reloading & bidirectional Python spatial notebook runner (`SPEC-013` / `SPEC-016`).
//!
//! Usage:
//!   gesso_watch <script.py>                      # Auto-detects one-way build() vs bidirectional Notebook
//!   gesso_watch --worker <notebook.py>           # Persistent bidirectional Python worker process
//!   gesso_watch --stdio                          # NDJSON v2 over stdin/stdout (used by `gesso.show(app)`)
//!   gesso_watch --snapshot <canvas.json>         # Static/file-watched JSON snapshot

use std::path::{Path, PathBuf};

use gesso_core::{Camera2D, Viewport};
use gesso_window::{NotebookHook, PythonWatchHook, WindowOptions, run_interactive_with_options};

fn looks_like_notebook_script(path: &Path) -> bool {
    let Ok(src) = std::fs::read_to_string(path) else {
        return false;
    };
    let has_notebook = src.contains("gesso.Notebook(")
        || src.contains("Notebook(")
        || src.contains("def create_app(")
        || src.contains("def create_notebook(");
    let has_one_way_build = src.contains("def build(")
        || src.contains("def build_workspace(")
        || src.contains("def build_scene(");
    has_notebook && !has_one_way_build
}

fn main() {
    let mut script_path: Option<PathBuf> = None;
    let mut worker_path: Option<PathBuf> = None;
    let mut stdio_mode = false;
    let mut snapshot_path: Option<PathBuf> = None;
    let mut layout_path: Option<PathBuf> = None;
    let mut export_dir: Option<PathBuf> = None;
    let mut python_bin: Option<String> = None;
    let mut weights_path = std::env::var("GESSO_DRAPE_WEIGHTS")
        .ok()
        .or_else(|| Some("assets/drape_phase3b.drap".to_string()));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--worker=") {
            worker_path = Some(PathBuf::from(val));
            continue;
        }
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
            "--stdio" => {
                stdio_mode = true;
            }
            "--worker" => {
                let Some(val) = args.next() else {
                    eprintln!("--worker requires a Python script path");
                    std::process::exit(2);
                };
                worker_path = Some(PathBuf::from(val));
            }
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
                    "gesso_watch — Live-reloading & bidirectional Python spatial notebook runner\n\n\
                     USAGE:\n  \
                     gesso_watch <script.py> [--layout <file.json>] [--export-dir <dir>]\n  \
                     gesso_watch --worker <notebook.py> [--python <bin>] [--layout <file.json>]\n  \
                     gesso_watch --stdio [--layout <file.json>] [--export-dir <dir>]\n  \
                     gesso_watch --snapshot <canvas.json>\n\n\
                     CONTROLS:\n  \
                     Save <script.py> to hot-reload live | Interact with sliders/toggles/buttons/inputs\n  \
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

    let options = WindowOptions {
        layout_path,
        show_minimap: true,
        export_dir,
    };

    // Promote `<script.py>` automatically to bidirectional worker mode if it defines a Notebook app.
    if !stdio_mode && worker_path.is_none() && snapshot_path.is_none() {
        if let Some(ref script) = script_path {
            if looks_like_notebook_script(script) {
                worker_path = Some(script.clone());
            }
        }
    }

    if stdio_mode {
        let (hook, workspace) = NotebookHook::from_stdio();
        let title = hook
            .window_title()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "Gesso Notebook — Interactive Python Canvas".to_string());
        let initial_cam = hook.initial_camera().unwrap_or_else(|| {
            workspace
                .bounds()
                .map(|b| Camera2D::fit_bounds(b, Viewport::new(1280, 720), 64.0, 1.1))
                .unwrap_or_else(|| Camera2D::new([0.0, 0.0], 0.85))
        });
        if let Err(err) = run_interactive_with_options(
            title,
            workspace,
            weights_path,
            initial_cam,
            hook,
            options,
        ) {
            eprintln!("gesso_watch --stdio exited with error: {err}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(worker_script) = worker_path {
        let (hook, workspace) = match NotebookHook::spawn_worker(worker_script, python_bin, None) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        };
        let title = hook
            .window_title()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "Gesso Notebook — Interactive Python Canvas".to_string());
        let initial_cam = hook.initial_camera().unwrap_or_else(|| {
            workspace
                .bounds()
                .map(|b| Camera2D::fit_bounds(b, Viewport::new(1280, 720), 64.0, 1.1))
                .unwrap_or_else(|| Camera2D::new([0.0, 0.0], 0.85))
        });
        if let Err(err) = run_interactive_with_options(
            title,
            workspace,
            weights_path,
            initial_cam,
            hook,
            options,
        ) {
            eprintln!("gesso_watch --worker exited with error: {err}");
            std::process::exit(1);
        }
        return;
    }

    let (hook, workspace) = if let Some(snap) = snapshot_path {
        PythonWatchHook::from_json_snapshot(snap)
    } else if let Some(script) = script_path {
        PythonWatchHook::from_python_script(script, python_bin, None)
    } else {
        eprintln!("Missing <script.py>, --worker <notebook.py>, --stdio, or --snapshot <file.json> (try --help)");
        std::process::exit(2);
    };

    let title = hook
        .window_title()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| "Gesso Watch — Live Python Spatial Canvas".to_string());
    let initial_cam = hook.initial_camera().unwrap_or_else(|| {
        workspace
            .bounds()
            .map(|b| Camera2D::fit_bounds(b, Viewport::new(1280, 720), 64.0, 1.1))
            .unwrap_or_else(|| Camera2D::new([0.0, 0.0], 0.85))
    });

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
