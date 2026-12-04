#!/usr/bin/env python3
"""Gesso SPEC-015 showcase: GPU RGBA image/heatmap textures & rich 2D vector primitives.

Demonstrates zero-dependency Python rendering of:
  - Linear gradient rounded banner (`Scene.linear_gradient_rect`)
  - Nearest-filtered discrete matrix heatmap (`IMAGE_FILTER_NEAREST`)
  - Linear-filtered smooth spectral field (`IMAGE_FILTER_LINEAR`)
  - Multi-segment donut gauge (`Scene.ring_sector` + dashed `Scene.arc`)
  - Concave polygons (`Scene.polygon`) & dashed polylines (`Scene.polyline`)
  - Companion vector SVG 1.1 export (`Scene.save_svg`)
"""

from __future__ import annotations

import argparse
import math
from pathlib import Path
import sys

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
if str(REPO_ROOT / "python") not in sys.path:
    sys.path.insert(0, str(REPO_ROOT / "python"))

from gesso import (  # noqa: E402
    Camera,
    Color,
    IMAGE_FILTER_LINEAR,
    IMAGE_FILTER_NEAREST,
    Renderer,
    Scene,
    TRANSPARENT,
)


def _viridis_rgb(t: float) -> tuple[int, int, int]:
    """Compact 5-stop Viridis-inspired colormap in pure Python."""
    stops = [
        (0.00, (68, 1, 84)),
        (0.25, (59, 82, 139)),
        (0.50, (33, 145, 140)),
        (0.75, (94, 201, 98)),
        (1.00, (253, 231, 37)),
    ]
    v = max(0.0, min(1.0, t))
    for i in range(len(stops) - 1):
        t0, c0 = stops[i]
        t1, c1 = stops[i + 1]
        if v <= t1:
            u = (v - t0) / max(t1 - t0, 1e-6)
            return (
                int(round(c0[0] + (c1[0] - c0[0]) * u)),
                int(round(c0[1] + (c1[1] - c0[1]) * u)),
                int(round(c0[2] + (c1[2] - c0[2]) * u)),
            )
    return stops[-1][1]


def build_matrix_heatmap_rgba(size: int = 12) -> bytes:
    """Generate a discrete `size x size` diagonally-dominant correlation matrix."""
    out = bytearray(size * size * 4)
    idx = 0
    for y in range(size):
        for x in range(size):
            diag = math.exp(-((x - y) ** 2) / 6.5)
            ripple = 0.22 * math.sin(x * 0.7) * math.cos(y * 0.6)
            val = max(0.0, min(1.0, 0.15 + 0.78 * diag + ripple))
            r, g, b = _viridis_rgb(val)
            out[idx : idx + 4] = bytes((r, g, b, 255))
            idx += 4
    return bytes(out)


def build_spectral_field_rgba(size: int = 64) -> bytes:
    """Generate a smooth 2D interference heatmap for linear texture filtering."""
    out = bytearray(size * size * 4)
    idx = 0
    for y in range(size):
        ny = (y / max(size - 1, 1)) * 2.0 - 1.0
        for x in range(size):
            nx = (x / max(size - 1, 1)) * 2.0 - 1.0
            r1 = math.hypot(nx - 0.35, ny + 0.25)
            r2 = math.hypot(nx + 0.40, ny - 0.30)
            wave = 0.5 + 0.28 * math.sin(r1 * 11.0) + 0.22 * math.cos(r2 * 9.0)
            r, g, b = _viridis_rgb(wave)
            out[idx : idx + 4] = bytes((r, g, b, 255))
            idx += 4
    return bytes(out)


def _star_points(cx: float, cy: float, r_outer: float, r_inner: float, n: int = 5) -> list[tuple[float, float]]:
    pts: list[tuple[float, float]] = []
    for i in range(n * 2):
        ang = -math.pi * 0.5 + i * math.pi / n
        r = r_outer if i % 2 == 0 else r_inner
        pts.append((cx + math.cos(ang) * r, cy + math.sin(ang) * r))
    return pts


def render_showcase(out_dir: str | Path, *, software: bool = False) -> tuple[Path, Path]:
    out_path = Path(out_dir)
    out_path.mkdir(parents=True, exist_ok=True)
    png_path = out_path / "heatmap_and_vector.png"
    svg_path = out_path / "heatmap_and_vector.svg"

    width, height = 1280, 720
    camera = Camera((0.0, 0.0), zoom=1.0)

    with Renderer(software=software) as renderer:
        mat_id = renderer.register_image(12, 12, build_matrix_heatmap_rgba(12), filter_mode=IMAGE_FILTER_NEAREST)
        spec_id = renderer.register_image(64, 64, build_spectral_field_rgba(64), filter_mode=IMAGE_FILTER_LINEAR)

        with Scene(Color.from_hex(0x0B1020)) as scene:
            # 1. Linear-gradient top banner
            scene.drop_shadow(-600, -330, 1200, 78, corner_radius=14, blur_radius=18)
            scene.linear_gradient_rect(
                -600, -330, 1200, 78,
                start_color=Color.from_hex(0x0E7490),
                end_color=Color.from_hex(0x4338CA),
                angle_deg=12.0,
                corner_radius=14.0,
                border_width=1.5,
                border_color=Color.from_hex(0x38BDF8),
            )
            scene.text(-574, -312, "Gesso v0.2 — GPU RGBA Textures & Rich 2D Vector Primitives", font_size=22.0)
            scene.text(
                -574, -280,
                "Single-pass wgpu pipeline: Nearest/Linear RGBA heatmaps, linear gradients, ring sectors, concave polygons & dashed strokes",
                font_size=13.0,
                color=Color.from_hex(0xE0F2FE),
            )

            # 2. Left card: GPU RGBA Image Quads (Nearest vs Linear)
            scene.drop_shadow(-600, -228, 384, 558, corner_radius=14, blur_radius=16)
            scene.rounded_rect(
                -600, -228, 384, 558,
                corner_radius=14.0,
                fill=Color.from_hex(0x131B2E),
                border_width=1.5,
                border_color=Color.from_hex(0x28354D),
            )
            scene.text(-578, -206, "GPU RGBA Texture Quads", font_size=16.0)
            scene.text(-578, -182, "IMAGE_FILTER_NEAREST (12x12 matrix)", font_size=12.0, color=Color.from_hex(0x94A3B8), mono=True)
            scene.image_rect(
                -578, -158, 340, 210, mat_id,
                corner_radius=12.0,
                border_width=1.5,
                border_color=Color.from_hex(0x38BDF8),
            )
            scene.text(-578, 72, "IMAGE_FILTER_LINEAR (64x64 field)", font_size=12.0, color=Color.from_hex(0x94A3B8), mono=True)
            scene.image_rect(
                -578, 96, 340, 210, spec_id,
                corner_radius=12.0,
                border_width=1.5,
                border_color=Color.from_hex(0x34D399),
            )

            # 3. Center card: Multi-segment Donut Gauge & Dashed Orbital Arcs
            scene.drop_shadow(-192, -228, 384, 558, corner_radius=14, blur_radius=16)
            scene.rounded_rect(
                -192, -228, 384, 558,
                corner_radius=14.0,
                fill=Color.from_hex(0x131B2E),
                border_width=1.5,
                border_color=Color.from_hex(0x28354D),
            )
            scene.text(-170, -206, "Ring Sectors & Dashed Arcs", font_size=16.0)
            scene.text(-170, -182, "Ear-clipped concave donut wedges", font_size=12.0, color=Color.from_hex(0x94A3B8), mono=True)

            cx, cy = 0.0, 28.0
            scene.arc(cx, cy, 148.0, 0.0, math.tau, stroke_width=2.0, color=Color(56, 189, 248, 120), dash_pattern=(10.0, 8.0))
            sectors = [
                (-math.pi * 0.5, math.tau * 0.36, Color.from_hex(0x38BDF8), "GPU 36%"),
                (-math.pi * 0.5 + math.tau * 0.37, math.tau * 0.27, Color.from_hex(0x34D399), "Drape 27%"),
                (-math.pi * 0.5 + math.tau * 0.65, math.tau * 0.20, Color.from_hex(0xF59E0B), "FFI 20%"),
                (-math.pi * 0.5 + math.tau * 0.86, math.tau * 0.13, Color.from_hex(0xA78BFA), "Idle 13%"),
            ]
            for start_a, sweep_a, col, _ in sectors:
                scene.ring_sector(
                    cx, cy, 78.0, 128.0, start_a, sweep_a,
                    fill=col, stroke_width=1.5, stroke_color=Color.from_hex(0x0B1020),
                )
            scene.text(-36, 10, "99.4%", font_size=26.0, color=Color.from_hex(0xF8FAFC), mono=True)
            scene.text(-42, 42, "60 FPS OK", font_size=12.0, color=Color.from_hex(0x34D399), mono=True)

            # Legend chips at bottom of center card
            for idx, (_, _, col, label) in enumerate(sectors):
                lx = -168.0 + (idx % 2) * 176.0
                ly = 216.0 + (idx // 2) * 38.0
                scene.rounded_rect(lx, ly, 160, 28, corner_radius=6.0, fill=Color.from_hex(0x0D1526), border_width=1.0, border_color=col)
                scene.circle(lx + 14.0, ly + 14.0, 5.0, fill=col)
                scene.text(lx + 26.0, ly + 7.0, label, font_size=12.5, color=Color.from_hex(0xE2E8F0), mono=True)

            # 4. Right card: Concave Polygons, Linear Gradients & Dashed Polylines
            scene.drop_shadow(216, -228, 384, 558, corner_radius=14, blur_radius=16)
            scene.rounded_rect(
                216, -228, 384, 558,
                corner_radius=14.0,
                fill=Color.from_hex(0x131B2E),
                border_width=1.5,
                border_color=Color.from_hex(0x28354D),
            )
            scene.text(238, -206, "Concave Polygons & Paths", font_size=16.0)
            scene.text(238, -182, "Zero-dep ear clipping + f64 dashing", font_size=12.0, color=Color.from_hex(0x94A3B8), mono=True)

            # Subtle dashed coordinate grid inside right card
            for gy in (-120.0, -40.0, 40.0, 120.0, 200.0):
                scene.polyline([(240.0, gy), (576.0, gy)], stroke_width=1.0, color=Color(148, 163, 184, 55), dash_pattern=(6.0, 6.0))

            # 5-point concave star
            scene.polygon(
                _star_points(330.0, -56.0, 74.0, 31.0, 5),
                fill=Color.from_hex(0xF59E0B, 210),
                stroke_width=2.5,
                stroke_color=Color.from_hex(0xFEF3C7),
            )

            # Concave L-bracket polygon with dashed outline
            scene.polygon(
                [
                    (442.0, -126.0), (496.0, -126.0), (496.0, -48.0),
                    (566.0, -48.0), (566.0, 8.0), (442.0, 8.0),
                ],
                fill=Color.from_hex(0x22C55E, 180),
                stroke_width=2.2,
                stroke_color=Color.from_hex(0x86EFAC),
                dash_pattern=(10.0, 6.0),
            )

            # Multi-segment dashed signal waveform polyline
            wave_pts = [
                (244.0 + i * 16.0, 118.0 + math.sin(i * 0.55) * 42.0)
                for i in range(21)
            ]
            scene.polyline(wave_pts, stroke_width=3.0, color=Color.from_hex(0x38BDF8), dash_pattern=(14.0, 7.0))

            # Vertical gradient bar swatch at bottom right
            scene.linear_gradient_rect(
                244, 214, 326, 86,
                start_color=Color.from_hex(0xEC4899),
                end_color=Color.from_hex(0x38BDF8),
                angle_deg=0.0,
                corner_radius=10.0,
                border_width=1.2,
                border_color=Color.from_hex(0xF8FAFC, 140),
            )
            scene.text(262, 246, "LinearGradientRect (0 deg)", font_size=14.0, color=Color.from_hex(0xFFFFFF), mono=True)

            renderer.save_png(png_path, scene, camera, width, height)
            scene.save_svg(svg_path, camera, width, height)

    return png_path, svg_path


def main() -> None:
    parser = argparse.ArgumentParser(description="Render Gesso SPEC-015 heatmap & vector showcase.")
    parser.add_argument("--out-dir", default="outputs/wrk017", help="Output directory for PNG and SVG.")
    parser.add_argument("--software", action="store_true", help="Force software fallback adapter.")
    args = parser.parse_args()
    png_path, svg_path = render_showcase(args.out_dir, software=args.software)
    print(f"Wrote {png_path} and {svg_path}")


if __name__ == "__main__":
    main()
