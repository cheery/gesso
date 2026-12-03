//! Interactive Gesso spatial canvas demo (Wayland/X11).
//!
//! Run: `cargo run --release -p gesso-window --bin gesso_demo`

use gesso_layout::SpatialWorkspace;
use gesso_window::run_interactive;

fn main() {
    let weights_path = std::env::var("GESSO_DRAPE_WEIGHTS")
        .ok()
        .or_else(|| Some("assets/drape_phase3b.drap".to_string()));
    let workspace = SpatialWorkspace::demo_taut_workspace(None);
    if let Err(err) = run_interactive("Gesso — Spatial Canvas + Drape Demo", workspace, weights_path)
    {
        eprintln!("gesso_demo exited with error: {err}");
        std::process::exit(1);
    }
}
