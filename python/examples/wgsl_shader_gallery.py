#!/usr/bin/env python3
"""Custom WGSL fragment shader gallery & live `update_shader` showcase rendered from Python.

Compiles 4 distinct procedural WGSL fragment shaders directly inside Gesso's unified
single-pass render pipeline and renders them in a 2x2 spatial gallery with rounded SDF
frames, clipped monospace titles, and Bezier connector arcs.

Usage:
    python3 python/examples/wgsl_shader_gallery.py --out outputs/py_examples/shader_gallery.png
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(REPO_ROOT / "python"))

from gesso import (  # noqa: E402
    Camera,
    Color,
    Renderer,
    Scene,
)

PLASMA_WGSL = """
fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let w1 = sin(uv.x * 10.0 + u.time * 1.8);
    let w2 = cos(uv.y * 8.0 - u.time * 1.4);
    let g = 0.5 + 0.5 * sin((w1 + w2) * 1.8);
    let col = mix(vec3<f32>(0.05, 0.55, 0.90), vec3<f32>(0.85, 0.22, 0.92), g);
    return vec4<f32>(col, 1.0);
}
""".strip()

SDF_RIPPLES_WGSL = """
fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let p = (uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(2.4, 1.6);
    let d = length(p);
    let rings = 0.5 + 0.5 * cos(d * 26.0 - u.time * 4.0);
    let core = smoothstep(0.65, 0.0, d);
    let c = mix(vec3<f32>(0.04, 0.14, 0.22), vec3<f32>(0.15, 0.92, 0.62), rings * (0.35 + 0.65 * core));
    return vec4<f32>(c, 1.0);
}
""".strip()

SYNTHWAVE_GRID_WGSL = """
fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let horizon = 0.45;
    if (uv.y < horizon) {
        let sky = mix(vec3<f32>(0.08, 0.04, 0.22), vec3<f32>(0.92, 0.34, 0.24), uv.y / horizon);
        let sun_d = length((uv - vec2<f32>(0.5, 0.28)) * vec2<f32>(1.8, 1.0));
        let sun = smoothstep(0.24, 0.21, sun_d);
        return vec4<f32>(mix(sky, vec3<f32>(1.0, 0.86, 0.32), sun), 1.0);
    }
    let z = max(uv.y - horizon, 0.02);
    let gx = abs(fract((uv.x - 0.5) / z * 1.4) - 0.5);
    let gy = abs(fract(0.35 / z + u.time * 0.4) - 0.5);
    let line = max(smoothstep(0.08, 0.0, gx), smoothstep(0.08, 0.0, gy));
    let ground = mix(vec3<f32>(0.05, 0.04, 0.14), vec3<f32>(0.98, 0.24, 0.68), line * clamp(z * 2.2, 0.0, 1.0));
    return vec4<f32>(ground, 1.0);
}
""".strip()

CONTOUR_FIELD_WGSL = """
fn gesso_fragment(uv: vec2<f32>, _p: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let v = sin(uv.x * 7.5 + cos(uv.y * 6.0 + u.time)) + cos(uv.y * 9.0 - uv.x * 4.0);
    let band = abs(fract(v * 2.5) - 0.5);
    let contour = smoothstep(0.09, 0.01, band);
    let bg = mix(vec3<f32>(0.07, 0.09, 0.17), vec3<f32>(0.16, 0.24, 0.38), uv.y);
    let col = mix(bg, vec3<f32>(0.98, 0.76, 0.22), contour);
    return vec4<f32>(col, 1.0);
}
""".strip()


def render_shader_gallery(
    out_path: str | Path,
    *,
    width: int = 1280,
    height: int = 720,
    time: float = 1.2,
    software: bool = False,
) -> Path:
    """Render a 2x2 custom WGSL fragment shader gallery to PNG headlessly."""
    out = Path(out_path)
    out.parent.mkdir(parents=True, exist_ok=True)

    cards = (
        ("01 // DOMAIN-WARPED PLASMA", "harmonic sin/cos interference", PLASMA_WGSL, -560.0, -250.0, Color.from_hex(0x38BDF8)),
        ("02 // ANALYTIC SDF RIPPLES", "concentric cosine rings", SDF_RIPPLES_WGSL, 30.0, -250.0, Color.from_hex(0x22C55E)),
        ("03 // SYNTHWAVE HORIZON", "perspective WGSL grid + sun", SYNTHWAVE_GRID_WGSL, -560.0, 45.0, Color.from_hex(0xEC4899)),
        ("04 // FIELD CONTOURS", "procedural iso-line bands", CONTOUR_FIELD_WGSL, 30.0, 45.0, Color.from_hex(0xF59E0B)),
    )

    with Renderer(software=software) as renderer, Scene(Color.from_hex(0x0B1020)) as scene:
        shader_ids = [renderer.register_shader(wgsl) for _, _, wgsl, _, _, _ in cards]

        # Header
        scene.text(-560.0, -320.0, "GESSO CUSTOM WGSL SHADER GALLERY", font_size=22.0, color=Color.from_hex(0xF8FAFC))
        scene.text(
            -560.0, -292.0,
            "4 inline fragment shaders + analytic SDF borders + typography in ONE wgpu::RenderPass",
            font_size=12.5,
            color=Color.from_hex(0x94A3B8),
            mono=True,
        )

        # Subtle Bezier connectors tying the 2x2 gallery together
        scene.cubic_bezier((-30.0, -120.0), (0.0, -120.0), (0.0, -120.0), (30.0, -120.0), thickness=3.0, color=Color.from_hex(0x38BDF8))
        scene.cubic_bezier((-30.0, 175.0), (0.0, 175.0), (0.0, 175.0), (30.0, 175.0), thickness=3.0, color=Color.from_hex(0xF59E0B))
        scene.cubic_bezier((-295.0, 10.0), (-295.0, 28.0), (-295.0, 28.0), (-295.0, 45.0), thickness=3.0, color=Color.from_hex(0xEC4899))
        scene.cubic_bezier((295.0, 10.0), (295.0, 28.0), (295.0, 28.0), (295.0, 45.0), thickness=3.0, color=Color.from_hex(0x22C55E))

        card_w, card_h = 530.0, 260.0
        for (title, sub, _wgsl, x, y, accent), sid in zip(cards, shader_ids):
            scene.rounded_rect(
                x, y, card_w, card_h,
                corner_radius=14.0,
                fill=Color.from_hex(0x161E2E),
                border_width=2.0,
                border_color=accent,
            )
            scene.shader_rect(
                x + 12.0, y + 48.0, card_w - 24.0, card_h - 60.0,
                sid,
                corner_radius=10.0,
                params=(0.8, 0.4, 0.9, 1.0),
            )
            with scene.clip(x + 12.0, y + 8.0, card_w - 24.0, 34.0):
                scene.text(x + 16.0, y + 12.0, title, font_size=14.0, color=Color.from_hex(0xF8FAFC), mono=True)
                sub_w, _ = renderer.measure_text(sub, font_size=11.0, mono=True)
                scene.text(x + card_w - sub_w - 16.0, y + 15.0, sub, font_size=11.0, color=accent, mono=True)

        cam = Camera((0.0, -5.0), zoom=1.0)
        renderer.save_png(out, scene, cam, width, height, time=time)
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Render Gesso custom WGSL shader gallery PNG.")
    parser.add_argument(
        "--out",
        type=Path,
        default=REPO_ROOT / "outputs" / "py_examples" / "shader_gallery.png",
        help="Destination PNG file path.",
    )
    parser.add_argument("--time", type=float, default=1.2, help="Shader animation timestamp (s).")
    parser.add_argument("--software", action="store_true", help="Force software Vulkan adapter.")
    args = parser.parse_args(argv)

    written = render_shader_gallery(args.out, time=args.time, software=args.software)
    print(f"Wrote WGSL shader gallery -> {written}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
