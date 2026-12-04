"""Bidirectional interactive GPU spatial notebook example (`SPEC-016` / `WRK-018`).

Run interactively (live sliders, toggle, button, text input, GPU heatmap + WGSL shader):
    PYTHONPATH=python python3 python/examples/interactive_wave_notebook.py
  or:
    cargo run --release -p gesso-window --bin gesso_watch -- --worker python/examples/interactive_wave_notebook.py

Or export headless PNG + vector SVG directly:
    PYTHONPATH=python python3 python/examples/interactive_wave_notebook.py --export-dir outputs/wrk018
"""

from __future__ import annotations

import argparse
import math
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent.parent
if str(ROOT / "python") not in sys.path:
    sys.path.insert(0, str(ROOT / "python"))

import gesso  # noqa: E402

DEFAULT_FREQ = 2.5
DEFAULT_DAMPING = 0.25
DEFAULT_TAG = "harmonic-1"

WAVE_SHADER_WGSL = """\
fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let freq = max(u.params.x, 0.5);
    let damp = u.params.y;
    let speed = u.params.z;
    let dx = uv.x - 0.5;
    let dy = uv.y - 0.5;
    let r = sqrt(dx * dx + dy * dy);
    let env = exp(-r * (1.2 + damp * 4.5));
    let w = 0.5 + 0.5 * sin(r * freq * 14.0 - u.time * 2.8 * speed);
    let intensity = clamp(w * env + 0.15, 0.0, 1.0);
    let deep = vec3<f32>(0.05, 0.11, 0.24);
    let cyan = vec3<f32>(0.10, 0.76, 0.96);
    let gold = vec3<f32>(0.98, 0.72, 0.22);
    let col = mix(mix(deep, cyan, intensity), gold, smoothstep(0.65, 1.0, intensity));
    return vec4<f32>(col, 1.0);
}"""


def _viridis_rgb(t: float) -> tuple[int, int, int]:
    """Compact pure-Python perceptual colormap in [0, 1]."""
    t = max(0.0, min(1.0, t))
    stops = (
        (0.0, (16, 24, 58)),
        (0.35, (28, 92, 138)),
        (0.7, (34, 197, 148)),
        (1.0, (250, 204, 52)),
    )
    for (t0, c0), (t1, c1) in zip(stops, stops[1:]):
        if t <= t1:
            u = (t - t0) / max(1e-6, t1 - t0)
            return (
                int(c0[0] + (c1[0] - c0[0]) * u),
                int(c0[1] + (c1[1] - c0[1]) * u),
                int(c0[2] + (c1[2] - c0[2]) * u),
            )
    return stops[-1][1]


def compute_interference_rgba(freq: float, damping: float, size: int = 32) -> tuple[bytes, float]:
    """Compute a 2-source damped interference field as packed RGBA bytes + mean energy."""
    buf = bytearray(size * size * 4)
    energy_sum = 0.0
    k = freq * math.pi * 1.35
    for y in range(size):
        ny = (y + 0.5) / size * 2.0 - 1.0
        for x in range(size):
            nx = (x + 0.5) / size * 2.0 - 1.0
            r1 = math.hypot(nx + 0.36, ny)
            r2 = math.hypot(nx - 0.36, ny)
            v1 = math.sin(r1 * k) * math.exp(-r1 * (0.6 + damping * 2.4))
            v2 = math.sin(r2 * k) * math.exp(-r2 * (0.6 + damping * 2.4))
            amp = 0.5 * (v1 + v2)
            energy_sum += amp * amp
            r, g, b = _viridis_rgb(0.5 + 0.5 * amp)
            idx = (y * size + x) * 4
            buf[idx] = r
            buf[idx + 1] = g
            buf[idx + 2] = b
            buf[idx + 3] = 255
    mean_energy = energy_sum / (size * size)
    return bytes(buf), mean_energy


def create_app() -> gesso.Notebook:
    app = gesso.Notebook(
        title="Gesso Bidirectional Spatial Notebook — Harmonic Field Lab",
        camera=gesso.Camera((85.0, 28.0), 0.78),
        background=gesso.Color.from_hex(0x0B1020),
    )

    app.slider("freq", "Frequency (Hz)", 0.5, 8.0, value=DEFAULT_FREQ, step=0.25, precision=2)
    app.slider("damping", "Damping", 0.0, 1.0, value=DEFAULT_DAMPING, step=0.05, precision=2)
    app.toggle("animate", "Animate Shader", value=True)
    app.text_input("tag", "Experiment Tag", value=DEFAULT_TAG, placeholder="label...")
    app.button("reset", "Reset Defaults", accent=gesso.Color.from_hex(0x38BDF8))
    app.label("energy", "Mean Energy", "0.000", accent=gesso.Color.from_hex(0x22C55E))
    app.label("events", "Live Events", "0", accent=gesso.Color.from_hex(0xF59E0B))

    app.ctx.state["shader_wgsl"] = WAVE_SHADER_WGSL
    app.ctx.state["resets"] = 0

    @app.on_click("reset")
    def _on_reset(ctx: gesso.NotebookContext) -> None:
        ctx.set_value("freq", DEFAULT_FREQ)
        ctx.set_value("damping", DEFAULT_DAMPING)
        ctx.set_value("animate", True)
        ctx.set_value("tag", DEFAULT_TAG)
        ctx.state["resets"] = int(ctx.state.get("resets", 0)) + 1
        ctx.toast(f"Reset #{ctx.state['resets']} applied")

    @app.on_event("code_edit")
    def _on_code_edit(ctx: gesso.NotebookContext, event: dict[str, object]) -> None:
        if event.get("card_id") == "shader_card":
            code = str(event.get("code", ""))
            if code.strip():
                ctx.state["shader_wgsl"] = code

    @app.render
    def _render(ctx: gesso.NotebookContext) -> tuple[gesso.Workspace, gesso.Scene]:
        freq = float(ctx.value("freq"))
        damping = float(ctx.value("damping"))
        animate = bool(ctx.value("animate"))
        tag = str(ctx.value("tag"))

        rgba, mean_energy = compute_interference_rgba(freq, damping, size=32)
        img_key = ctx.set_image("field", 32, 32, rgba, filter_mode=gesso.IMAGE_FILTER_LINEAR)
        shader_key = ctx.set_shader("wave_shader", str(ctx.state["shader_wgsl"]))

        ctx.set_label("energy", f"{mean_energy:.3f}", accent=gesso.Color.from_hex(0x22C55E))
        ctx.set_label("events", str(ctx.event_count), accent=gesso.Color.from_hex(0xF59E0B))

        # Build Drape-backed spatial cards on the right side (leaving left clear for Controls dock)
        weights = ROOT / "assets" / "drape_phase3b.drap"
        ws = gesso.Workspace(weights if weights.is_file() else None)

        samples = [
            math.sin(i * 0.25 * freq) * math.exp(-i * 0.04 * (0.4 + damping * 2.0))
            for i in range(28)
        ]

        c_sim = ws.add_card(
            "sim_card",
            f"field::{tag or 'untitled'}",
            f"f={freq:.2f} Hz · damp={damping:.2f}",
            -250.0,
            -290.0,
            405.0,
            300.0,
            status="running" if animate else "frozen",
        )
        ws.add_badge(c_sim, "live")
        ws.add_metric(c_sim, "FREQ", f"{freq:.2f} Hz", gesso.Color.from_hex(0x38BDF8))
        ws.add_metric(c_sim, "ENERGY", f"{mean_energy:.3f}", gesso.Color.from_hex(0x22C55E))
        ws.add_sparkline(
            c_sim,
            "WAVE",
            samples,
            stroke_color=gesso.Color.from_hex(0x38BDF8),
        )
        ws.set_code(
            c_sim,
            f"tag = {tag!r}\nfreq = {freq:.2f}\ndamping = {damping:.2f}\nevents = {ctx.event_count}",
        )

        c_shader = ws.add_card(
            "shader_card",
            "wgsl::harmonic",
            "editable WGSL · live GPU sync",
            205.0,
            -290.0,
            395.0,
            300.0,
            status="running",
        )
        ws.add_badge(c_shader, "WGSL")
        ws.add_metric(c_shader, "ANIM", "ON" if animate else "PAUSED", gesso.Color.from_hex(0xC084FC))
        ws.add_metric(c_shader, "RESETS", str(ctx.state.get("resets", 0)), gesso.Color.from_hex(0xF59E0B))
        ws.set_code(c_shader, str(ctx.state["shader_wgsl"]), live_shader=True)

        ws.add_edge(c_sim, c_shader, gesso.Color.from_hex(0x38BDF8), 3.0)

        # Build live GPU extra visual stage below cards: Heatmap ImageRect + ShaderRect + Vector waveform
        scene = gesso.Scene(gesso.Color.from_hex(0x0B1020))

        # Left stage card: live 32x32 GPU RGBA interference heatmap
        scene.drop_shadow(-250.0, 42.0, 300.0, 246.0, corner_radius=12.0)
        scene.rounded_rect(
            -250.0,
            42.0,
            300.0,
            246.0,
            corner_radius=12.0,
            fill=gesso.Color.from_hex(0x111A2E),
            border_width=1.4,
            border_color=gesso.Color.from_hex(0x263449),
        )
        scene.text(
            -234.0,
            54.0,
            f"GPU INTERFERENCE HEATMAP ({tag})",
            font_size=12.0,
            color=gesso.Color.from_hex(0x94A3B8),
            mono=True,
        )
        scene.image_rect(
            -234.0,
            78.0,
            268.0,
            194.0,
            img_key,
            corner_radius=8.0,
            border_width=1.2,
            border_color=gesso.Color.from_hex(0x38BDF8),
        )

        # Right stage card: live custom WGSL shader + vector waveform overlay
        scene.drop_shadow(80.0, 42.0, 520.0, 246.0, corner_radius=12.0)
        scene.rounded_rect(
            80.0,
            42.0,
            520.0,
            246.0,
            corner_radius=12.0,
            fill=gesso.Color.from_hex(0x111A2E),
            border_width=1.4,
            border_color=gesso.Color.from_hex(0x263449),
        )
        scene.text(
            96.0,
            54.0,
            "LIVE WGSL SHADER + VECTOR HARMONIC TRACE",
            font_size=12.0,
            color=gesso.Color.from_hex(0x94A3B8),
            mono=True,
        )
        scene.shader_rect(
            96.0,
            78.0,
            216.0,
            194.0,
            shader_key,
            corner_radius=8.0,
            params=(freq, damping, 1.0 if animate else 0.0, 1.0),
        )

        # Vector waveform plot next to the shader
        plot_x, plot_y, plot_w, plot_h = 328.0, 78.0, 256.0, 194.0
        scene.linear_gradient_rect(
            plot_x,
            plot_y,
            plot_w,
            plot_h,
            start_color=gesso.Color.from_hex(0x0D1526),
            end_color=gesso.Color.from_hex(0x132238),
            angle_deg=90.0,
            corner_radius=8.0,
            border_width=1.0,
            border_color=gesso.Color.from_hex(0x263449),
        )
        mid_y = plot_y + plot_h * 0.5
        scene.polyline(
            [(plot_x + 10.0, mid_y), (plot_x + plot_w - 10.0, mid_y)],
            stroke_width=1.2,
            color=gesso.Color(148, 163, 184, 110),
            dash_pattern=(6.0, 6.0),
        )
        wave_pts = [
            (
                plot_x + 12.0 + (i / 63.0) * (plot_w - 24.0),
                mid_y - math.sin((i / 63.0) * freq * math.tau)
                * math.exp(-(i / 63.0) * (0.4 + damping * 2.6))
                * (plot_h * 0.40),
            )
            for i in range(64)
        ]
        scene.polyline(wave_pts, stroke_width=2.6, color=gesso.Color.from_hex(0x38BDF8))

        return ws, scene

    return app


APP = create_app()


def main() -> None:
    parser = argparse.ArgumentParser(description="Interactive bidirectional wave spatial notebook")
    parser.add_argument(
        "--export-dir",
        type=Path,
        default=None,
        help="Export headless PNG + SVG instead of opening a live interactive window",
    )
    args = parser.parse_args()
    if args.export_dir is not None:
        args.export_dir.mkdir(parents=True, exist_ok=True)
        png_bytes, svg_text = APP.render_headless(1280, 720, time=1.2)
        (args.export_dir / "interactive_wave.png").write_bytes(png_bytes)
        (args.export_dir / "interactive_wave.svg").write_text(svg_text, encoding="utf-8")
        print(f"Exported PNG + SVG -> {args.export_dir}")
    else:
        raise SystemExit(gesso.show(APP))


if __name__ == "__main__":
    main()
