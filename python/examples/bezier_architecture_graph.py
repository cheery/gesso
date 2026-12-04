#!/usr/bin/env python3
"""Data-driven Bezier architecture graph & embedded GPU chart rendered headlessly from Python.

Demonstrates pure-Python scripting over Gesso's unified single-pass Scene primitives:
- Analytic SDF rounded cards, badges, and endpoint ports
- Exact `Renderer.measure_text` centering & label sizing
- Smooth cubic Bezier dataflow and control-plane arcs
- Scissor-clipped specification notes and an embedded multi-series GPU area chart

Usage:
    python3 python/examples/bezier_architecture_graph.py --out outputs/py_examples/arch_graph.png
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import sys

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(REPO_ROOT / "python"))

from gesso import (  # noqa: E402
    Camera,
    Color,
    Renderer,
    Scene,
    SparklineSeries,
)


@dataclass(frozen=True)
class ArchNode:
    key: str
    title: str
    subtitle: str
    x: float
    y: float
    w: float
    h: float
    accent: Color
    tag: str


@dataclass(frozen=True)
class ArchEdge:
    src: str
    dst: str
    color: Color
    thickness: float = 3.2


def _eval_cubic(
    p0: tuple[float, float],
    p1: tuple[float, float],
    p2: tuple[float, float],
    p3: tuple[float, float],
    t: float,
) -> tuple[float, float]:
    u = 1.0 - t
    x = u**3 * p0[0] + 3 * u**2 * t * p1[0] + 3 * u * t**2 * p2[0] + t**3 * p3[0]
    y = u**3 * p0[1] + 3 * u**2 * t * p1[1] + 3 * u * t**2 * p2[1] + t**3 * p3[1]
    return (x, y)


def render_architecture_graph(
    out_path: str | Path,
    *,
    width: int = 1280,
    height: int = 720,
    software: bool = False,
) -> Path:
    """Generate a publication-grade Gesso Bezier architecture diagram PNG."""
    out = Path(out_path)
    out.parent.mkdir(parents=True, exist_ok=True)

    nodes = [
        ArchNode("py", "Python Script", "zero-dep ctypes API", -570, -190, 220, 96, Color.from_hex(0x38BDF8), "CLI / CI"),
        ArchNode("taut", "Taut Supervisor", "AF_UNIX SEQPACKET", -570, -50, 220, 96, Color.from_hex(0x22C55E), "LINUX"),
        ArchNode("drape", "Drape Layout", "TreeGNN < 0.1 ms", -240, -190, 230, 96, Color.from_hex(0xA78BFA), "CPU SOLVE"),
        ArchNode("scene", "Gesso Scene", "f64 -> f32 camera", -240, -50, 230, 96, Color.from_hex(0xF59E0B), "UNIFIED"),
        ArchNode("pass", "Single RenderPass", "SDF + Bezier + WGSL + Area", 95, -130, 265, 116, Color.from_hex(0xEC4899), "WGPU"),
        ArchNode("png", "Headless PNG", "Intel Arc / Lavapipe", 435, -190, 175, 90, Color.from_hex(0x34D399), "OFFSCREEN"),
        ArchNode("wayland", "Wayland Shell", "winit VSync Fifo", 435, -50, 175, 90, Color.from_hex(0x60A5FA), "60 FPS"),
    ]
    by_key = {n.key: n for n in nodes}

    edges = [
        ArchEdge("py", "drape", Color.from_hex(0x38BDF8)),
        ArchEdge("py", "scene", Color.from_hex(0x38BDF8), 2.4),
        ArchEdge("taut", "drape", Color.from_hex(0x22C55E), 2.6),
        ArchEdge("taut", "scene", Color.from_hex(0x22C55E)),
        ArchEdge("drape", "pass", Color.from_hex(0xA78BFA)),
        ArchEdge("scene", "pass", Color.from_hex(0xF59E0B)),
        ArchEdge("pass", "png", Color.from_hex(0x34D399)),
        ArchEdge("pass", "wayland", Color.from_hex(0x60A5FA)),
    ]

    with Renderer(software=software) as renderer, Scene(Color.from_hex(0x0B1020)) as scene:
        # Top title banner (aligned with layer columns: x = -590 .. +630)
        scene.rounded_rect(
            -590, -325, 1220, 62,
            corner_radius=12.0,
            fill=Color.from_hex(0x111A2E),
            border_width=1.5,
            border_color=Color.from_hex(0x24344D),
        )
        scene.text(-568, -310, "GESSO UNIFIED GRAPHICS PIPELINE", font_size=21.0, color=Color.from_hex(0xF8FAFC))
        scene.text(
            -568, -284,
            "Headless architecture diagram generated directly from Python (stdlib ctypes + wgpu)",
            font_size=12.5,
            color=Color.from_hex(0x94A3B8),
            mono=True,
        )

        # Layer column guide bands
        layers = (
            (-590, "INPUTS", 260),
            (-260, "SCENE & LAYOUT", 270),
            (75, "GPU EXECUTION", 305),
            (415, "TARGETS", 215),
        )
        for lx, label, lw in layers:
            scene.rounded_rect(
                lx, -245, lw, 330,
                corner_radius=12.0,
                fill=Color(15, 23, 42, 140),
                border_width=1.0,
                border_color=Color.from_hex(0x1E293B),
            )
            scene.text(lx + 14, -233, label, font_size=11.0, color=Color.from_hex(0x64748B), mono=True)

        # Cubic Bezier edges + flow beads behind nodes
        for idx, edge in enumerate(edges):
            s = by_key[edge.src]
            d = by_key[edge.dst]
            p0 = (s.x + s.w, s.y + s.h * 0.5)
            p3 = (d.x, d.y + d.h * 0.5)
            dx = max(abs(p3[0] - p0[0]) * 0.48, 45.0)
            p1 = (p0[0] + dx, p0[1])
            p2 = (p3[0] - dx, p3[1])
            scene.cubic_bezier(p0, p1, p2, p3, thickness=edge.thickness, color=edge.color)
            scene.circle(p0[0], p0[1], 4.5, fill=edge.color, border_width=1.5, border_color=Color.from_hex(0x0B1020))
            scene.circle(p3[0], p3[1], 4.5, fill=edge.color, border_width=1.5, border_color=Color.from_hex(0x0B1020))
            bead = _eval_cubic(p0, p1, p2, p3, 0.35 + (idx % 3) * 0.16)
            scene.circle(bead[0], bead[1], 4.0, fill=Color.from_hex(0xF8FAFC), border_width=1.5, border_color=edge.color)

        # Draw SDF cards with exact measure_text badge sizing
        for n in nodes:
            scene.rounded_rect(
                n.x, n.y, n.w, n.h,
                corner_radius=11.0,
                fill=Color.from_hex(0x161E2E),
                border_width=2.0,
                border_color=n.accent,
            )
            tag_w, _ = renderer.measure_text(n.tag, font_size=10.0, mono=True)
            pill_w = tag_w + 16.0
            pill_x = n.x + n.w - pill_w - 10.0
            scene.rounded_rect(
                pill_x, n.y + 10.0, pill_w, 20.0,
                corner_radius=9.0,
                fill=Color(n.accent.r, n.accent.g, n.accent.b, 48),
                border_width=1.0,
                border_color=n.accent,
            )
            scene.text(pill_x + 8.0, n.y + 14.5, n.tag, font_size=10.0, color=Color.from_hex(0xF8FAFC), mono=True)

            with scene.clip(n.x + 8.0, n.y + 6.0, n.w - 16.0, n.h - 12.0):
                scene.text(n.x + 14.0, n.y + 38.0, n.title, font_size=16.5, color=Color.from_hex(0xF8FAFC))
                scene.text(n.x + 14.0, n.y + 64.0, n.subtitle, font_size=11.5, color=Color.from_hex(0x94A3B8), mono=True)

        # Bottom-left clipped invariant notes panel
        scene.rounded_rect(
            -590, 110, 560, 215,
            corner_radius=12.0,
            fill=Color.from_hex(0x111827),
            border_width=1.5,
            border_color=Color.from_hex(0x2A384D),
        )
        with scene.clip(-578, 120, 536, 195):
            scene.text(-572, 126, "ARCHITECTURAL INVARIANTS", font_size=13.0, color=Color.from_hex(0x38BDF8), mono=True)
            scene.text(
                -572, 154,
                "1. Single wgpu::RenderPass executes SDF vectors, Bezier curves,\n"
                "   glyph-atlas text, WGSL shaders, and GPU area sparklines.\n"
                "2. Headless-first: gesso-core never imports windowing crates.\n"
                "3. World coordinates stay f64 and convert camera-relative to f32.\n"
                "4. Drape TreeGNN + real fontdue metrics solve cards in < 0.1 ms.",
                font_size=12.5,
                color=Color.from_hex(0xCBD5E1),
                mono=True,
                max_width=524.0,
            )

        # Bottom-right embedded standalone GPU telemetry sparkline chart (aligned right edge +630)
        scene.rounded_rect(
            -10, 110, 640, 215,
            corner_radius=12.0,
            fill=Color.from_hex(0x111827),
            border_width=1.5,
            border_color=Color.from_hex(0x2A384D),
        )
        scene.text(8, 122, "EMBEDDED GPU TELEMETRY  ·  Frame (cyan)  ·  Drape (green)", font_size=11.5, color=Color.from_hex(0xE2E8F0), mono=True)
        scene.sparkline_chart(
            2, 146, 616, 167,
            series=[
                SparklineSeries(
                    "Frame Time (ms)",
                    [1.8, 1.5, 1.4, 1.6, 1.3, 1.2, 1.4, 1.1, 1.2, 1.0, 1.1, 0.95, 1.05, 0.92],
                    Color.from_hex(0x38BDF8),
                ),
                SparklineSeries(
                    "Drape Solve (us x0.02)",
                    [1.6, 1.5, 1.45, 1.55, 1.4, 1.38, 1.42, 1.35, 1.32, 1.30, 1.28, 1.26, 1.25, 1.24],
                    Color.from_hex(0x22C55E),
                ),
            ],
            corner_radius=8.0,
            background=Color.from_hex(0x0D1424),
            border_color=Color.from_hex(0x1E293B),
            grid_lines=4,
        )

        cam = Camera((20.0, 0.0), zoom=0.98)
        renderer.save_png(out, scene, cam, width, height, time=0.5)
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Render a Gesso Bezier architecture graph PNG.")
    parser.add_argument(
        "--out",
        type=Path,
        default=REPO_ROOT / "outputs" / "py_examples" / "arch_graph.png",
        help="Destination PNG file path.",
    )
    parser.add_argument("--software", action="store_true", help="Force software Vulkan adapter.")
    args = parser.parse_args(argv)

    written = render_architecture_graph(args.out, software=args.software)
    print(f"Wrote architecture diagram -> {written}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
