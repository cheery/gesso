"""Live-reloading interactive Python spatial notebook example (SPEC-013).

Run interactively with live reload on save:
    cargo run --release -p gesso-window --bin gesso_watch -- python/examples/live_spatial_notebook.py

Or export headless PNG + vector SVG directly from Python:
    PYTHONPATH=python python3 python/examples/live_spatial_notebook.py --export-dir outputs/notebook
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent.parent
if str(ROOT / "python") not in sys.path:
    sys.path.insert(0, str(ROOT / "python"))

import gesso  # noqa: E402

TITLE = "Gesso Live Notebook — Spatial Architecture & WGSL"
CAMERA = gesso.Camera((0.0, 0.0), 0.78)

LIVE_WGSL = """\
// Edit this WGSL or Python file and save to hot-reload!
fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let w = 0.5 + 0.5 * sin(uv.x * 9.0 + u.time * 2.4);
    let c = mix(vec3<f32>(0.07, 0.22, 0.58), vec3<f32>(0.15, 0.80, 0.65), w);
    return vec4<f32>(c, 1.0);
}"""


def build(
    *,
    status_shader_id: int | None = None,
    wave_shader_id: int | None = None,
) -> gesso.Workspace:
    """Return a Drape-backed spatial workspace rendered live by `gesso_watch`."""
    weights = ROOT / "assets" / "drape_phase3b.drap"
    ws = gesso.Workspace(weights if weights.is_file() else None)

    c_in = ws.add_card(
        "ingest",
        "stream::ingest",
        "kafka · 14.2k msg/s",
        -590.0,
        -190.0,
        360.0,
        360.0,
        status="running",
        shader_id=status_shader_id,
    )
    ws.add_badge(c_in, "live")
    ws.add_metric(c_in, "RATE", "14.2k/s", gesso.Color.from_hex(0x38BDF8))
    ws.add_metric(c_in, "LAG", "1.1 ms", gesso.Color.from_hex(0x22C55E))
    ws.add_sparkline(
        c_in,
        "MSG",
        [8.4, 9.2, 11.0, 12.8, 12.1, 13.6, 14.5, 14.2],
        stroke_color=gesso.Color.from_hex(0x38BDF8),
    )
    ws.set_code(
        c_in,
        "[00:01] OK consumer connected\n[00:02] RUNNING offset=#48120\n[00:03] WARN burst lag=2.8ms",
    )

    c_shader = ws.add_card(
        "shader",
        "wgsl::wave",
        "live GPU shader · click code to edit",
        -180.0,
        -200.0,
        400.0,
        380.0,
        status="running",
        shader_id=wave_shader_id,
    )
    ws.add_badge(c_shader, "WGSL")
    ws.add_metric(c_shader, "PASS", "single", gesso.Color.from_hex(0xC084FC))
    ws.add_metric(c_shader, "RELOAD", "hot", gesso.Color.from_hex(0x22C55E))
    ws.set_code(c_shader, LIVE_WGSL, live_shader=True)

    c_sink = ws.add_card(
        "sink",
        "store::parquet",
        "object store · zstd",
        270.0,
        -190.0,
        360.0,
        360.0,
        status="frozen",
        shader_id=status_shader_id,
    )
    ws.add_badge(c_sink, "zstd")
    ws.add_metric(c_sink, "FILES", "128", gesso.Color.from_hex(0xF59E0B))
    ws.add_metric(c_sink, "RATIO", "4.8x", gesso.Color.from_hex(0x38BDF8))
    ws.add_sparkline(
        c_sink,
        "MB/S",
        [42.0, 46.0, 51.0, 49.0, 55.0, 58.0, 61.0, 60.0],
        stroke_color=gesso.Color.from_hex(0x22C55E),
    )
    ws.set_code(
        c_sink,
        '{\n  "compression": "zstd",\n  "row_group_mb": 64,\n  "verified": true\n}',
    )

    ws.add_edge(c_in, c_shader, gesso.Color.from_hex(0x38BDF8), 3.0)
    ws.add_edge(c_shader, c_sink, gesso.Color.from_hex(0x22C55E), 3.0)
    return ws


def main() -> None:
    parser = argparse.ArgumentParser(description="Live spatial notebook example")
    parser.add_argument(
        "--export-dir",
        type=Path,
        default=None,
        help="Export headless PNG + SVG to this directory instead of opening a window",
    )
    args = parser.parse_args()
    if args.export_dir is not None:
        args.export_dir.mkdir(parents=True, exist_ok=True)
        with gesso.Renderer() as renderer:
            status_sid = renderer.register_shader(gesso.STATUS_SHADER_WGSL)
            wave_sid = renderer.register_shader(LIVE_WGSL)
            with build(status_shader_id=status_sid, wave_shader_id=wave_sid) as ws:
                with gesso.Scene(gesso.Color.from_hex(0x0B1020)) as scene:
                    ws.solve_and_emit(scene, CAMERA)
                    renderer.save_png(
                        args.export_dir / "notebook.png", scene, CAMERA, 1280, 720, time=1.2
                    )
                    scene.save_svg(args.export_dir / "notebook.svg", CAMERA, 1280, 720)
        print(f"Exported PNG + SVG -> {args.export_dir}")
    else:
        raise SystemExit(gesso.show(Path(__file__)))


if __name__ == "__main__":
    main()
