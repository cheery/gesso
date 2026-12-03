"""Headless parity and FFI safety tests for Gesso Python bindings (SPEC-004)."""

from __future__ import annotations

import ctypes
import os
from pathlib import Path
import sys
import unittest

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(REPO_ROOT / "python"))

from gesso import (  # noqa: E402
    STATUS_SHADER_WGSL,
    Camera,
    Color,
    GessoError,
    Renderer,
    Scene,
    Workspace,
    load_library,
)


def pixel_at(rgba: bytes, width: int, x: int, y: int) -> tuple[int, int, int, int]:
    idx = (y * width + x) * 4
    return (rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3])


def count_non_bg(rgba: bytes, bg: tuple[int, int, int, int], threshold: int = 8) -> int:
    count = 0
    for i in range(0, len(rgba), 4):
        d = max(abs(rgba[i] - bg[0]), abs(rgba[i + 1] - bg[1]), abs(rgba[i + 2] - bg[2]))
        if d > threshold:
            count += 1
    return count


class TestGessoPythonBindings(unittest.TestCase):
    def assertPixelNear(
        self,
        actual: tuple[int, int, int, int],
        expected: tuple[int, int, int, int],
        tol: int = 2,
    ) -> None:
        for ch in range(4):
            self.assertLessEqual(
                abs(actual[ch] - expected[ch]),
                tol,
                f"channel {ch}: got {actual}, expected {expected} (tol {tol})",
            )

    def test_spec004_example_1_headless_scene_and_adapter_parity(self) -> None:
        """Render the SPEC-004 Example 1 multi-primitive scene on both Auto and SoftwareFallback."""
        grad_wgsl = """
fn gesso_fragment(uv: vec2<f32>, _local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(uv.x, uv.y, u.params.x, 1.0);
}
"""
        frames: list[bytes] = []
        for software in (False, True):
            with Renderer(software=software) as r, Scene(Color.from_hex(0x12161E)) as scene:
                sid = r.register_shader(grad_wgsl)
                tw, th = r.measure_text("GESSO PY", font_size=14.0, mono=True)
                self.assertGreater(tw, 40.0)
                self.assertGreaterEqual(th, 12.0)

                scene.rounded_rect(
                    12.0,
                    12.0,
                    110.0,
                    80.0,
                    corner_radius=12.0,
                    fill=Color.from_hex(0x1E293B),
                    border_width=3.0,
                    border_color=Color.from_hex(0x38BDF8),
                )
                scene.cubic_bezier(
                    (16.0, 140.0),
                    (70.0, 96.0),
                    (140.0, 184.0),
                    (236.0, 140.0),
                    thickness=5.0,
                    color=Color.from_hex(0xF59E0B),
                )
                scene.text(
                    24.0,
                    38.0,
                    "GESSO PY",
                    font_size=14.0,
                    color=Color.from_hex(0xE2E8F0),
                    mono=True,
                )
                with scene.clip(20.0, 155.0, 80.0, 24.0):
                    scene.rounded_rect(
                        0.0,
                        160.0,
                        256.0,
                        14.0,
                        fill=Color.from_hex(0xEF4444),
                    )
                scene.shader_rect(
                    140.0,
                    16.0,
                    100.0,
                    100.0,
                    sid,
                    corner_radius=14.0,
                    params=(0.5, 0.0, 0.0, 0.0),
                )

                cam = Camera((128.0, 96.0), zoom=1.0)
                rgba = r.render_rgba(scene, cam, 256, 192, time=0.25)
                self.assertEqual(len(rgba), 256 * 192 * 4)
                frames.append(rgba)

                # Verify SDF corner, border, fill, clipped bar, and WGSL shader UV samples
                self.assertPixelNear(pixel_at(rgba, 256, 12, 12), (0x12, 0x16, 0x1E, 0xFF), 1)
                self.assertPixelNear(pixel_at(rgba, 256, 66, 13), (0x38, 0xBD, 0xF8, 0xFF), 2)
                self.assertPixelNear(pixel_at(rgba, 256, 66, 70), (0x1E, 0x29, 0x3B, 0xFF), 2)
                self.assertPixelNear(pixel_at(rgba, 256, 60, 166), (0xEF, 0x44, 0x44, 0xFF), 2)
                self.assertPixelNear(pixel_at(rgba, 256, 10, 166), (0x12, 0x16, 0x1E, 0xFF), 1)
                self.assertPixelNear(pixel_at(rgba, 256, 140, 16), (0x12, 0x16, 0x1E, 0xFF), 1)
                self.assertPixelNear(pixel_at(rgba, 256, 165, 41), (64, 64, 128, 255), 4)
                self.assertPixelNear(pixel_at(rgba, 256, 215, 91), (191, 191, 128, 255), 4)

                png = r.render_png(scene, cam, 256, 192, time=0.25)
                self.assertTrue(png.startswith(b"\x89PNG\r\n\x1a\n"))

        # Hardware Vulkan (Intel Arc) and Software Vulkan (llvmpipe) match tightly
        max_diff = max(abs(a - b) for a, b in zip(frames[0], frames[1]))
        self.assertLessEqual(max_diff, 4, f"Auto vs Lavapipe max channel diff={max_diff}")

    def test_spec004_example_2_panic_safe_error_handling(self) -> None:
        with Renderer(software=True) as r:
            with self.assertRaises(GessoError) as ctx:
                r.register_shader("fn bad() {}")
            self.assertTrue(len(ctx.exception.message) > 0)

            with self.assertRaises(GessoError):
                r.register_shader(
                    "fn gesso_fragment(uv: vec2<f32>, p: vec2<f32>, u: GessoUniforms) -> vec4<f32> { return NOPE; }"
                )

        # Direct C ABI null-pointer safety check
        lib = load_library()
        tiny = (ctypes.c_uint8 * 4)()
        rc = lib.gesso_renderer_render_rgba(None, None, 0.0, 0.0, 1.0, 16, 16, 0.0, tiny, 4)
        self.assertEqual(rc, 1)  # GESSO_ERR_NULL

    def test_spec004_example_3_drape_semantic_zoom_workspace_from_python(self) -> None:
        weights = REPO_ROOT / "assets" / "drape_phase3b.drap"
        bg = (0x0B, 0x10, 0x20, 0xFF)
        dump = os.environ.get("GESSO_DUMP_PNG") == "1"

        with (
            Renderer(software=False) as r,
            Workspace(weights) as ws,
        ):
            sid = r.register_shader(STATUS_SHADER_WGSL)
            c0 = ws.add_card(
                "py_src",
                "taut::py_source",
                "python ctypes · drape gnn",
                -410.0,
                -155.0,
                380.0,
                310.0,
                status="running",
                shader_id=sid,
            )
            ws.add_badge(c0, "py 3.14")
            ws.add_metric(c0, "CPU", "0.9 ms", Color.from_hex(0x38BDF8))
            ws.add_metric(c0, "MEM", "10.4 MB", Color.from_hex(0x22C55E))
            ws.add_metric(c0, "LEASES", "1 active", Color.from_hex(0xF59E0B))
            ws.set_code(c0, "import gesso\n# rendered from Python!\nws.solve_and_emit(scene, cam)")

            c1 = ws.add_card(
                "py_sink",
                "taut::py_sink",
                "frozen · zero-dep ctypes",
                30.0,
                -155.0,
                380.0,
                310.0,
                status="frozen",
                shader_id=sid,
            )
            ws.add_badge(c1, "frozen")
            ws.add_metric(c1, "CPU", "0.0 ms", Color.from_hex(0x94A3B8))
            ws.add_metric(c1, "SNAPS", "3 dedup", Color.from_hex(0x34D399))
            ws.set_code(c1, "[quiesce] idle\n[freeze] cgroup.freeze=1")
            ws.add_edge(c0, c1, color=Color.from_hex(0x38BDF8), thickness=3.5)

            coverages: list[int] = []
            for label, zoom, expected_tier in (
                ("macro", 0.35, "macro"),
                ("meso", 0.85, "meso"),
                ("micro", 1.55, "micro"),
            ):
                cam = Camera((-200.0 if label == "micro" else 0.0, 0.0), zoom=zoom)
                with Scene(Color.from_hex(0x0B1020)) as scene:
                    solve_us = ws.solve_and_emit(scene, cam)
                    self.assertEqual(ws.card_tier(c0), expected_tier)
                    self.assertLess(solve_us, 5000.0)
                    rgba = r.render_rgba(scene, cam, 800, 480, time=1.0)
                    coverages.append(count_non_bg(rgba, bg))
                    png = r.render_png(scene, cam, 800, 480, time=1.0)
                    self.assertTrue(png.startswith(b"\x89PNG\r\n\x1a\n"))
                    if dump:
                        out_dir = REPO_ROOT / "outputs" / "phase3"
                        out_dir.mkdir(parents=True, exist_ok=True)
                        (out_dir / f"py_{label}.png").write_bytes(png)

            self.assertGreater(coverages[0], 500)
            self.assertGreater(coverages[1], coverages[0])
            self.assertGreater(coverages[2], coverages[1])


if __name__ == "__main__":
    unittest.main(verbosity=2)
