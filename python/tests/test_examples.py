"""Automated headless verification for curated Python spatial scripting examples (SPEC-009)."""

from __future__ import annotations

import ast
import importlib.util
from pathlib import Path
import struct
import sys
import tempfile
import unittest
import zlib

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(REPO_ROOT / "python"))

from gesso import (  # noqa: E402
    Camera,
    Color,
    GessoError,
    Renderer,
    Scene,
    SparklineSeries,
)


def _load_example_module(filename: str):
    path = REPO_ROOT / "python" / "examples" / filename
    spec = importlib.util.spec_from_file_location(path.stem, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[path.stem] = mod
    spec.loader.exec_module(mod)
    return mod


def _decode_png_rgba(png_bytes: bytes) -> tuple[int, int, bytes]:
    """Minimal pure-stdlib PNG decoder for 8-bit RGB/RGBA non-interlaced PNGs."""
    if not png_bytes.startswith(b"\x89PNG\r\n\x1a\n"):
        raise AssertionError("invalid PNG signature")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat_parts: list[bytes] = []
    while pos < len(png_bytes):
        length = struct.unpack(">I", png_bytes[pos : pos + 4])[0]
        ctype = png_bytes[pos + 4 : pos + 8]
        data = png_bytes[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, _comp, _filt, interlace = struct.unpack(
                ">IIBBBBB", data
            )
            if bit_depth != 8 or interlace != 0 or color_type not in (2, 6):
                raise AssertionError(
                    f"unsupported PNG format bit_depth={bit_depth} color_type={color_type} interlace={interlace}"
                )
        elif ctype == b"IDAT":
            idat_parts.append(data)
        elif ctype == b"IEND":
            break

    bpp = 4 if color_type == 6 else 3
    stride = width * bpp
    raw = zlib.decompress(b"".join(idat_parts))
    recon = bytearray(height * stride)
    prev = bytearray(stride)
    idx = 0
    for y in range(height):
        filt = raw[idx]
        idx += 1
        row = bytearray(raw[idx : idx + stride])
        idx += stride
        if filt == 1:  # Sub
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif filt == 2:  # Up
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif filt == 3:  # Average
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif filt == 4:  # Paeth
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                row[i] = (row[i] + pr) & 0xFF
        elif filt != 0:
            raise AssertionError(f"unsupported PNG filter type {filt}")
        recon[y * stride : (y + 1) * stride] = row
        prev = row

    if bpp == 4:
        return width, height, bytes(recon)

    rgba = bytearray(width * height * 4)
    for p_i in range(width * height):
        rgba[p_i * 4 : p_i * 4 + 3] = recon[p_i * 3 : p_i * 3 + 3]
        rgba[p_i * 4 + 3] = 255
    return width, height, bytes(rgba)


def _pixel_at(rgba: bytes, width: int, x: int, y: int) -> tuple[int, int, int, int]:
    i = (y * width + x) * 4
    return (rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3])


def _region_stats(
    rgba: bytes, width: int, x0: int, y0: int, x1: int, y1: int, step: int = 4
) -> tuple[tuple[float, float, float], float]:
    """Return ((mean_r, mean_g, mean_b), color_variance) across a sampled pixel rectangle."""
    samples: list[tuple[int, int, int]] = []
    for y in range(y0, y1, step):
        for x in range(x0, x1, step):
            r, g, b, _ = _pixel_at(rgba, width, x, y)
            samples.append((r, g, b))
    n = max(len(samples), 1)
    mr = sum(s[0] for s in samples) / n
    mg = sum(s[1] for s in samples) / n
    mb = sum(s[2] for s in samples) / n
    var = sum((s[0] - mr) ** 2 + (s[1] - mg) ** 2 + (s[2] - mb) ** 2 for s in samples) / n
    return (mr, mg, mb), var


class TestGessoPythonExamples(unittest.TestCase):
    def test_zero_third_party_imports(self) -> None:
        """All files in python/gesso/ and python/examples/ must use only stdlib + gesso."""
        allowed = set(sys.stdlib_module_names) | {"gesso", "__future__"}
        targets = sorted((REPO_ROOT / "python" / "gesso").glob("*.py")) + sorted(
            (REPO_ROOT / "python" / "examples").glob("*.py")
        )
        self.assertGreaterEqual(len(targets), 5)
        for py_file in targets:
            tree = ast.parse(py_file.read_text(encoding="utf-8"), filename=str(py_file))
            for node in ast.walk(tree):
                if isinstance(node, ast.Import):
                    for alias in node.names:
                        root = alias.name.split(".")[0]
                        self.assertIn(root, allowed, f"disallowed import `{root}` in {py_file}")
                elif isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
                    root = node.module.split(".")[0]
                    self.assertIn(root, allowed, f"disallowed import `{root}` in {py_file}")

    def test_spec009_example_1_update_shader_and_sparkline_chart_parity(self) -> None:
        """Verify live WGSL hot-swap (`update_shader`) and 2-series GPU `sparkline_chart`."""
        green_wgsl = (
            "fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> "
            "{ return vec4<f32>(0.05, 0.92, 0.15, 1.0); }"
        )
        blue_wgsl = (
            "fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> "
            "{ return vec4<f32>(0.10, 0.20, 0.95, 1.0); }"
        )
        bad_wgsl = (
            "fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> "
            "{ return NO_SUCH_SYMBOL; }"
        )

        with Renderer(software=True) as r:
            sid = r.register_shader(green_wgsl)
            with Scene(Color.from_hex(0x0B1020)) as scene:
                scene.shader_rect(16.0, 16.0, 96.0, 96.0, sid)
                cam = Camera((64.0, 64.0), zoom=1.0)

                rgba_green = r.render_rgba(scene, cam, 128, 128, time=0.0)
                px = _pixel_at(rgba_green, 128, 64, 64)
                self.assertGreater(px[1], 200)
                self.assertLess(px[2], 80)

                r.update_shader(sid, blue_wgsl)
                rgba_blue = r.render_rgba(scene, cam, 128, 128, time=0.0)
                px = _pixel_at(rgba_blue, 128, 64, 64)
                self.assertGreater(px[2], 200)
                self.assertLess(px[1], 90)

                with self.assertRaises(GessoError):
                    r.update_shader(sid, bad_wgsl)

                # Last-known-good blue pipeline must remain active after failed compile
                rgba_still_blue = r.render_rgba(scene, cam, 128, 128, time=0.0)
                px = _pixel_at(rgba_still_blue, 128, 64, 64)
                self.assertGreater(px[2], 200)
                self.assertLess(px[1], 90)

            with Scene(Color.from_hex(0x0B1020)) as chart_scene:
                chart_scene.sparkline_chart(
                    24.0,
                    24.0,
                    208.0,
                    96.0,
                    series=[
                        SparklineSeries("CPU", [1.0, 4.0, 2.5, 6.0, 5.0, 7.5], Color.from_hex(0x38BDF8)),
                        SparklineSeries("MEM", [7.0, 5.5, 6.2, 3.0, 4.2, 2.0], Color.from_hex(0x22C55E)),
                    ],
                    corner_radius=6.0,
                    grid_lines=3,
                )
                rgba = r.render_rgba(chart_scene, Camera((128.0, 72.0), zoom=1.0), 256, 144, time=0.0)
                cyan = 0
                emerald = 0
                for y in range(26, 118):
                    for x in range(26, 230):
                        cr, cg, cb, _ = _pixel_at(rgba, 256, x, y)
                        if cb > 180 and cg > 130 and cr < 100:
                            cyan += 1
                        if cg > 150 and cr < 90 and cb < 130:
                            emerald += 1
                self.assertGreater(cyan, 20, f"expected cyan sparkline pixels, got {cyan}")
                self.assertGreater(emerald, 20, f"expected emerald sparkline pixels, got {emerald}")

                # Zero bleed outside chart rect
                bg = (0x0B, 0x10, 0x20, 0xFF)
                for x, y in ((4, 4), (250, 4), (4, 140), (250, 140), (128, 8), (128, 136)):
                    self.assertEqual(_pixel_at(rgba, 256, x, y), bg)

    def test_spec009_example_2_drape_telemetry_dashboard(self) -> None:
        """Execute drape_telemetry_dashboard.py across macro/meso/micro semantic zoom tiers."""
        mod = _load_example_module("drape_telemetry_dashboard.py")
        with tempfile.TemporaryDirectory() as tmp:
            res = mod.render_dashboard(tmp, software=True)
            self.assertEqual(set(res.keys()), {"macro", "meso", "micro"})

            non_bg_counts: list[int] = []
            for label in ("macro", "meso", "micro"):
                info = res[label]
                self.assertEqual(info["tier"], label)
                self.assertLess(float(info["solve_us"]), 5000.0)
                png_path = Path(str(info["path"]))
                self.assertTrue(png_path.is_file())
                w, h, rgba = _decode_png_rgba(png_path.read_bytes())
                self.assertEqual((w, h), (1280, 720))

                non_bg = 0
                for y in range(0, h, 4):
                    for x in range(0, w, 4):
                        pr, pg, pb, _ = _pixel_at(rgba, w, x, y)
                        if max(abs(pr - 0x0B), abs(pg - 0x10), abs(pb - 0x20)) > 12:
                            non_bg += 1
                self.assertGreater(non_bg, 2000, f"{label} dashboard frame looks empty")
                non_bg_counts.append(non_bg)

            # Meso and micro views must cover more pixels than zoomed-out macro view
            self.assertGreater(non_bg_counts[1], non_bg_counts[0])

    def test_spec009_example_3_bezier_architecture_graph(self) -> None:
        """Execute bezier_architecture_graph.py and verify cards, Bezier edges, and embedded sparkline."""
        mod = _load_example_module("bezier_architecture_graph.py")
        with tempfile.TemporaryDirectory() as tmp:
            out_png = Path(tmp) / "arch_graph.png"
            written = mod.render_architecture_graph(out_png, software=True)
            self.assertEqual(written, out_png)
            self.assertTrue(out_png.is_file())

            w, h, rgba = _decode_png_rgba(out_png.read_bytes())
            self.assertEqual((w, h), (1280, 720))

            # Verify amber/cyan Bezier + node accent pixels in upper graph region
            accent_px = 0
            for y in range(110, 440, 2):
                for x in range(60, 1220, 2):
                    pr, pg, pb, _ = _pixel_at(rgba, w, x, y)
                    if (pb > 190 and pg > 140) or (pr > 200 and pg > 130 and pb < 80):
                        accent_px += 1
            self.assertGreater(accent_px, 400, f"expected Bezier/node accent pixels, got {accent_px}")

            # Verify embedded GPU sparkline pixels in bottom-right chart panel
            chart_cyan = 0
            chart_green = 0
            for y in range(470, 680, 2):
                for x in range(630, 1230, 2):
                    pr, pg, pb, _ = _pixel_at(rgba, w, x, y)
                    if pb > 180 and pg > 130 and pr < 110:
                        chart_cyan += 1
                    if pg > 150 and pr < 100 and pb < 130:
                        chart_green += 1
            self.assertGreater(chart_cyan, 40, f"expected cyan sparkline pixels, got {chart_cyan}")
            self.assertGreater(chart_green, 40, f"expected green sparkline pixels, got {chart_green}")

    def test_spec009_example_4_wgsl_shader_gallery(self) -> None:
        """Execute wgsl_shader_gallery.py via CLI and verify 4 distinct procedural WGSL shaders."""
        mod = _load_example_module("wgsl_shader_gallery.py")
        with tempfile.TemporaryDirectory() as tmp:
            out_png = Path(tmp) / "shader_gallery.png"
            rc = mod.main(["--out", str(out_png), "--time", "1.2", "--software"])
            self.assertEqual(rc, 0)
            self.assertTrue(out_png.is_file())

            w, h, rgba = _decode_png_rgba(out_png.read_bytes())
            self.assertEqual((w, h), (1280, 720))

            # Sample inner shader viewport of each of the 4 cards (camera=(0, -5), zoom=1.0 -> screen = world + (640, 365))
            quads = (
                ("plasma", 105, 180, 580, 355),
                ("ripples", 695, 180, 1170, 355),
                ("synthwave", 105, 475, 580, 650),
                ("contours", 695, 475, 1170, 650),
            )
            means: list[tuple[float, float, float]] = []
            for name, x0, y0, x1, y1 in quads:
                mean, var = _region_stats(rgba, w, x0, y0, x1, y1, step=6)
                self.assertGreater(var, 400.0, f"shader quadrant `{name}` has low variance ({var:.1f})")
                means.append(mean)

            # All 4 shaders must produce visually distinct mean RGB signatures
            for i in range(len(means)):
                for j in range(i + 1, len(means)):
                    dist = sum((means[i][c] - means[j][c]) ** 2 for c in range(3)) ** 0.5
                    self.assertGreater(
                        dist,
                        25.0,
                        f"shader quadrants {quads[i][0]} and {quads[j][0]} look too similar (dist={dist:.1f})",
                    )

            # Verify live `update_shader` hot-recompilation swaps shader output in place
            with Renderer(software=True) as r, Scene(Color.from_hex(0x0B1020)) as scene:
                sid = r.register_shader(mod.PLASMA_WGSL)
                scene.shader_rect(0.0, 0.0, 128.0, 128.0, sid)
                cam = Camera((64.0, 64.0), zoom=1.0)
                before = r.render_rgba(scene, cam, 128, 128, time=1.2)
                r.update_shader(sid, mod.CONTOUR_FIELD_WGSL)
                after = r.render_rgba(scene, cam, 128, 128, time=1.2)
                self.assertNotEqual(before, after)

    def test_spec013_example_4_svg_export_and_live_notebook_evaluator(self) -> None:
        """Verify Python C ABI SVG export XML validity and live_spatial_notebook.py evaluator."""
        import json
        import os
        import subprocess
        import xml.etree.ElementTree as ET

        # 1. Scene.export_svg & Workspace.export_svg return valid, parseable SVG XML
        with Scene(Color.from_hex(0x0B1020)) as scene:
            scene.drop_shadow(-120, -60, 240, 120, corner_radius=10, blur_radius=14)
            scene.rounded_rect(-120, -60, 240, 120, corner_radius=10, fill=Color.from_hex(0x161E2E), border_width=2.0, border_color=Color.from_hex(0x38BDF8))
            scene.directed_cubic_bezier((-120, 0), (-40, -50), (40, 50), (120, 0), thickness=3.0, color=Color.from_hex(0xF59E0B), arrow_size=12.0)
            scene.text(-100, -40, "Gesso <SVG> & Python", font_size=15.0)
            svg_scene = scene.export_svg(Camera((0.0, 0.0), zoom=1.0), 640, 360)

        root = ET.fromstring(svg_scene)
        self.assertTrue(root.tag.endswith("svg"))
        self.assertIn("Gesso &lt;SVG&gt; &amp; Python", svg_scene)
        self.assertIn("<path ", svg_scene)
        self.assertIn("<polygon ", svg_scene)

        # 2. Evaluate live_spatial_notebook.py via `python3 -m gesso._eval_script`
        notebook_path = REPO_ROOT / "python" / "examples" / "live_spatial_notebook.py"
        env = os.environ.copy()
        env["PYTHONPATH"] = str(REPO_ROOT / "python")
        proc = subprocess.run(
            [sys.executable, "-m", "gesso._eval_script", str(notebook_path)],
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, f"evaluator failed: {proc.stderr}")
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["version"], 1)
        self.assertEqual(len(payload["cards"]), 3)
        self.assertEqual(len(payload["edges"]), 2)
        self.assertTrue(payload["cards"][1]["live_shader"])

        # 3. Export both PNG and SVG from live_spatial_notebook.py --export-dir
        with tempfile.TemporaryDirectory() as tmp:
            proc_exp = subprocess.run(
                [sys.executable, str(notebook_path), "--export-dir", tmp],
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertEqual(proc_exp.returncode, 0, f"notebook export failed: {proc_exp.stderr}")
            png_path = Path(tmp) / "notebook.png"
            svg_path = Path(tmp) / "notebook.svg"
            self.assertTrue(png_path.is_file() and svg_path.is_file())
            w, h, _ = _decode_png_rgba(png_path.read_bytes())
            self.assertEqual((w, h), (1280, 720))
            svg_text = svg_path.read_text(encoding="utf-8")
            ws_root = ET.fromstring(svg_text)
            self.assertTrue(ws_root.tag.endswith("svg"))
            self.assertIn("stream::ingest", svg_text)
            self.assertIn("store::parquet", svg_text)
            self.assertIn("<polyline ", svg_text)

    def test_spec015_example_4_heatmap_and_vector_showcase(self) -> None:
        """Execute heatmap_and_vector_showcase.py and verify PNG textures, vectors, and SVG XML."""
        import xml.etree.ElementTree as ET

        mod = _load_example_module("heatmap_and_vector_showcase.py")
        for sw in (False, True):
            with tempfile.TemporaryDirectory() as tmp:
                png_path, svg_path = mod.render_showcase(tmp, software=sw)
                self.assertTrue(png_path.is_file() and svg_path.is_file())
                w, h, rgba = _decode_png_rgba(png_path.read_bytes())
                self.assertEqual((w, h), (1280, 720))

                # Verify Nearest heatmap region has high color variance (multi-color Viridis matrix)
                _, mat_var = _region_stats(rgba, w, 75, 215, 390, 400, step=4)
                self.assertGreater(mat_var, 1500.0)
                # Verify Linear spectral field region has rich color variance
                _, spec_var = _region_stats(rgba, w, 75, 465, 390, 650, step=4)
                self.assertGreater(spec_var, 1500.0)
                # Verify donut center hole (640, 388) stays dark card background (not bright wedge)
                donut_center = _pixel_at(rgba, w, 640, 388)
                self.assertLess(donut_center[0], 45)
                self.assertLess(donut_center[1], 55)
                # Verify right-panel top gradient swatch left (pink) vs right (cyan)
                grad_left = _pixel_at(rgba, w, 905, 615)
                grad_right = _pixel_at(rgba, w, 1190, 615)
                self.assertGreater(grad_left[0], 180)
                self.assertGreater(grad_right[2], 180)

                svg_text = svg_path.read_text(encoding="utf-8")
                root = ET.fromstring(svg_text)
                self.assertTrue(root.tag.endswith("svg"))
                self.assertIn("<linearGradient ", svg_text)
                self.assertIn("data-gesso-image-id=\"0\"", svg_text)
                self.assertIn("data-gesso-image-id=\"1\"", svg_text)
                self.assertIn("<polygon ", svg_text)
                self.assertIn("<polyline ", svg_text)
                self.assertIn("stroke-dasharray=", svg_text)

    def test_spec016_bidirectional_notebook_protocol_worker_and_export(self) -> None:
        """Verify Notebook NDJSON v2 loopback, persistent _worker subprocess, reload, and export."""
        import io
        import json
        import os
        import subprocess
        import xml.etree.ElementTree as ET

        from gesso import Camera, Color, Notebook, Scene

        # 1. In-process NDJSON loopback with slider, toggle, button, text_input, and error recovery
        app = Notebook(title="Unit Loopback", camera=Camera((0.0, 0.0), 1.0))
        app.slider("gain", "Gain", 0.0, 10.0, value=2.0, step=0.5)
        app.toggle("enabled", "Enabled", value=True)
        app.text_input("note", "Note", value="init")
        app.button("boom", "Trigger Error")
        clicks: list[str] = []

        @app.on_click("boom")
        def _boom(ctx: object) -> None:
            clicks.append("boom")
            raise RuntimeError("intentional callback error")

        @app.render
        def _draw(ctx: object) -> Scene:
            s = Scene(Color.from_hex(0x0B1020))
            s.rounded_rect(-50, -50, 100, 100, fill=Color.from_hex(0x38BDF8))
            return s

        in_lines = "\n".join([
            json.dumps({"type": "ready", "protocol": 2, "viewport": [1280, 720]}),
            json.dumps({"type": "widget_event", "id": "gain", "kind": "slider", "value": 7.5}),
            json.dumps({"type": "widget_event", "id": "enabled", "kind": "toggle", "value": False}),
            json.dumps({"type": "widget_event", "id": "note", "kind": "text_input", "value": "hi", "submitted": True}),
            json.dumps({"type": "widget_event", "id": "boom", "kind": "button", "value": True}),
            json.dumps({"type": "close"}),
        ]) + "\n"
        out_buf = io.StringIO()
        rc = app.serve_stdio(io.StringIO(in_lines), out_buf)
        self.assertEqual(rc, 0)
        self.assertEqual(app.value("gain"), 7.5)
        self.assertEqual(app.value("enabled"), False)
        self.assertEqual(app.value("note"), "hi")
        self.assertEqual(clicks, ["boom"])

        out_msgs = [json.loads(line) for line in out_buf.getvalue().splitlines() if line.strip()]
        types = [m["type"] for m in out_msgs]
        self.assertEqual(types.count("scene_update"), 4)
        self.assertIn("error", types)
        err_msg = next(m for m in out_msgs if m["type"] == "error")
        self.assertIn("intentional callback error", err_msg["message"])

        # 2. Persistent subprocess worker (`python3 -u -m gesso._worker interactive_wave_notebook.py`)
        script_path = REPO_ROOT / "python" / "examples" / "interactive_wave_notebook.py"
        env = os.environ.copy()
        env["PYTHONPATH"] = str(REPO_ROOT / "python")
        worker_in = "\n".join([
            json.dumps({"type": "ready", "protocol": 2, "viewport": [1280, 720]}),
            json.dumps({"type": "widget_event", "id": "freq", "kind": "slider", "value": 6.0}),
            json.dumps({"type": "reload_script"}),
            json.dumps({"type": "close"}),
        ]) + "\n"
        proc = subprocess.run(
            [sys.executable, "-u", "-m", "gesso._worker", str(script_path)],
            input=worker_in,
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, f"worker failed: {proc.stderr}")
        w_msgs = [json.loads(l) for l in proc.stdout.splitlines() if l.strip()]
        scene_updates = [m for m in w_msgs if m["type"] == "scene_update"]
        image_updates = [m for m in w_msgs if m["type"] == "update_image"]
        shader_updates = [m for m in w_msgs if m["type"] == "update_shader"]
        self.assertGreaterEqual(len(scene_updates), 3)
        self.assertGreaterEqual(len(image_updates), 3)
        # Shader is uploaded on initial ready + reload_script, skipping redundant recompile on slider drag!
        self.assertEqual(len(shader_updates), 2)
        # Reload must preserve live slider value `6.0`!
        last_widgets = {w["id"]: w for w in scene_updates[-1]["doc"]["widgets"]}
        self.assertAlmostEqual(float(last_widgets["freq"]["value"]), 6.0, places=5)
        self.assertIn("6.00 Hz", scene_updates[-1]["doc"]["cards"][0]["subtitle"])

        # 3. Export PNG + SVG directly from interactive_wave_notebook.py --export-dir
        with tempfile.TemporaryDirectory() as tmp:
            proc_exp = subprocess.run(
                [sys.executable, str(script_path), "--export-dir", tmp],
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertEqual(proc_exp.returncode, 0, f"export failed: {proc_exp.stderr}")
            png_path = Path(tmp) / "interactive_wave.png"
            svg_path = Path(tmp) / "interactive_wave.svg"
            self.assertTrue(png_path.is_file() and svg_path.is_file())
            w, h, rgba = _decode_png_rgba(png_path.read_bytes())
            self.assertEqual((w, h), (1280, 720))
            _, var = _region_stats(rgba, w, 120, 120, 1160, 660, step=8)
            self.assertGreater(var, 400.0)
            root = ET.fromstring(svg_path.read_text(encoding="utf-8"))
            self.assertTrue(root.tag.endswith("svg"))

    def test_spec018_example_4_python_packaging_metadata(self) -> None:
        """Validate python/pyproject.toml via stdlib tomllib and verify gesso-watch entry point."""
        import importlib
        import tomllib

        pyproject_path = REPO_ROOT / "python" / "pyproject.toml"
        self.assertTrue(pyproject_path.is_file(), "python/pyproject.toml must exist")
        data = tomllib.loads(pyproject_path.read_text(encoding="utf-8"))
        project = data["project"]
        self.assertEqual(project["name"], "gesso")
        self.assertEqual(project["dependencies"], [])
        self.assertEqual(project["scripts"]["gesso-watch"], "gesso.live:main")

        mod_name, attr_name = project["scripts"]["gesso-watch"].split(":", 1)
        mod = importlib.import_module(mod_name)
        entry = getattr(mod, attr_name)
        self.assertTrue(callable(entry))
        self.assertEqual(entry(["--help"]), 0)

    def test_spec019_example_4_bold_unicode_and_wire_events(self) -> None:
        """Verify Python bold text + Unicode fallback symbols + Notebook edge_add/edge_remove events."""
        import xml.etree.ElementTree as ET
        from gesso import Camera, Color, Notebook, Renderer, Scene

        with Renderer(software=True) as r, Scene(Color.from_hex(0x0B1020)) as scene:
            scene.text(20, 30, "Gesso Bold → ✓ ⚠", font_size=26.0, bold=True)
            scene.text(20, 80, "0.2.0 ∑ ≈ ≤ ≥", font_size=20.0, mono=True, bold=True)
            cam = Camera((220.0, 70.0), 1.0)
            png = r.render_png(scene, cam, 440, 140)
            w, h, rgba = _decode_png_rgba(png)
            self.assertEqual((w, h), (440, 140))
            _, var = _region_stats(rgba, w, 15, 20, 380, 120, step=3)
            self.assertGreater(var, 150.0)

            svg = scene.export_svg(cam, 440, 140)
            ET.fromstring(svg)
            self.assertIn('font-weight="bold"', svg)

        # Verify Notebook dispatches edge_add / edge_remove events cleanly
        app = Notebook(title="Wire Test")
        seen_edges: list[tuple[str, str, str]] = []

        @app.on_event("edge_add")
        def _on_add(_ctx: object, ev: dict[str, object]) -> None:
            seen_edges.append(("add", str(ev["from_id"]), str(ev["to_id"])))

        @app.on_event("edge_remove")
        def _on_rem(_ctx: object, ev: dict[str, object]) -> None:
            seen_edges.append(("remove", str(ev["from_id"]), str(ev["to_id"])))

        app.handle_event({"type": "edge_add", "from_id": "a", "to_id": "b"})
        app.handle_event({"type": "edge_remove", "from_id": "a", "to_id": "b"})
        self.assertEqual(seen_edges, [("add", "a", "b"), ("remove", "a", "b")])


if __name__ == "__main__":
    unittest.main(verbosity=2)
