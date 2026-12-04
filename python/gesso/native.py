"""Zero-dependency ctypes bindings to Gesso's panic-safe C ABI (`libgesso_ffi.so`)."""

from __future__ import annotations

from contextlib import contextmanager
import ctypes
from dataclasses import dataclass
import os
from pathlib import Path
import sys
from typing import Iterator, Sequence

GESSO_OK = 0
GESSO_ERR_NULL = 1
GESSO_ERR_INVALID_ARG = 2
GESSO_ERR_RUNTIME = 3
GESSO_ERR_BUFFER_TOO_SMALL = 4
GESSO_ERR_PANIC = 5

ADAPTER_AUTO = 0
ADAPTER_SOFTWARE_FALLBACK = 1

FONT_SANS = 0
FONT_MONO = 1
FONT_SANS_BOLD = 2
FONT_MONO_BOLD = 3

IMAGE_FILTER_LINEAR = 0
IMAGE_FILTER_NEAREST = 1

_STATUS_MAP = {
    "running": 0,
    "frozen": 1,
    "stopped": 2,
    "fault": 3,
    "andon": 3,
}

_TIER_NAMES = {
    0: "macro",
    1: "meso",
    2: "micro",
}

STATUS_SHADER_WGSL = """
fn gesso_fragment(uv: vec2<f32>, _local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    let speed = u.params.w;
    let wave = 0.5 + 0.5 * sin(uv.x * 6.28318 * 1.5 - u.time * 2.2 * speed);
    let base = vec3<f32>(0.07, 0.11, 0.19);
    let accent = u.params.xyz;
    let glow = (0.28 + 0.34 * wave) * (1.0 - 0.35 * uv.y);
    return vec4<f32>(mix(base, accent, glow), 1.0);
}
""".strip()


class GessoError(RuntimeError):
    """Raised when a Gesso C ABI call returns a non-zero status code."""

    def __init__(self, code: int, message: str) -> None:
        super().__init__(f"[Gesso error {code}] {message}")
        self.code = code
        self.message = message


@dataclass(frozen=True)
class Color:
    r: int
    g: int
    b: int
    a: int = 255

    @classmethod
    def from_hex(cls, hex_rgb: int, alpha: int = 255) -> "Color":
        return cls(
            r=(hex_rgb >> 16) & 0xFF,
            g=(hex_rgb >> 8) & 0xFF,
            b=hex_rgb & 0xFF,
            a=alpha & 0xFF,
        )

    def to_hex(self) -> str:
        if self.a == 255:
            return f"#{self.r:02X}{self.g:02X}{self.b:02X}"
        return f"#{self.r:02X}{self.g:02X}{self.b:02X}{self.a:02X}"

    def pack_u32(self) -> int:
        return (
            ((self.r & 0xFF) << 24)
            | ((self.g & 0xFF) << 16)
            | ((self.b & 0xFF) << 8)
            | (self.a & 0xFF)
        )


TRANSPARENT = Color(0, 0, 0, 0)


@dataclass(frozen=True)
class Camera:
    center: tuple[float, float] = (0.0, 0.0)
    zoom: float = 1.0


@dataclass(frozen=True)
class SparklineSeries:
    label: str
    values: Sequence[float]
    stroke_color: Color
    fill_color: Color | None = None
    stroke_width: float = 2.0

    def resolved_fill(self) -> Color:
        if self.fill_color is not None:
            return self.fill_color
        return Color(self.stroke_color.r, self.stroke_color.g, self.stroke_color.b, 60)


def _default_lib_name() -> str:
    if sys.platform == "darwin":
        return "libgesso_ffi.dylib"
    if os.name == "nt":
        return "gesso_ffi.dll"
    return "libgesso_ffi.so"


def find_library_path() -> Path:
    env = os.environ.get("GESSO_FFI_LIB")
    if env:
        p = Path(env)
        if p.is_file():
            return p
        raise FileNotFoundError(f"GESSO_FFI_LIB does not exist: {p}")

    pkg_dir = Path(__file__).resolve().parent
    repo_root = pkg_dir.parent.parent
    lib_name = _default_lib_name()
    candidates = [
        pkg_dir / "_lib" / lib_name,
        repo_root / "target" / "release" / lib_name,
        repo_root / "target" / "debug" / lib_name,
    ]
    for cand in candidates:
        if cand.is_file():
            return cand
    raise FileNotFoundError(
        f"Could not locate {lib_name}; build with `cargo build --release -p gesso-ffi` "
        f"(checked: {', '.join(str(c) for c in candidates)})"
    )


_CACHED_LIB: ctypes.CDLL | None = None


def load_library(path: str | Path | None = None) -> ctypes.CDLL:
    global _CACHED_LIB
    if path is None and _CACHED_LIB is not None:
        return _CACHED_LIB

    lib_path = Path(path) if path is not None else find_library_path()
    lib = ctypes.CDLL(str(lib_path))
    _configure_signatures(lib)
    if path is None:
        _CACHED_LIB = lib
    return lib


def _configure_signatures(lib: ctypes.CDLL) -> None:
    c_vp = ctypes.c_void_p
    c_cp = ctypes.c_char_p
    c_u8p = ctypes.POINTER(ctypes.c_uint8)
    c_u32 = ctypes.c_uint32
    c_i32 = ctypes.c_int32
    c_f32 = ctypes.c_float
    c_f64 = ctypes.c_double
    c_sz = ctypes.c_size_t

    lib.gesso_last_error.argtypes = []
    lib.gesso_last_error.restype = c_cp

    lib.gesso_bytes_free.argtypes = [c_u8p, c_sz]
    lib.gesso_bytes_free.restype = None

    lib.gesso_renderer_create.argtypes = [c_u32, ctypes.POINTER(c_vp)]
    lib.gesso_renderer_create.restype = c_i32
    lib.gesso_renderer_destroy.argtypes = [c_vp]
    lib.gesso_renderer_destroy.restype = None

    lib.gesso_renderer_register_shader.argtypes = [c_vp, c_cp, ctypes.POINTER(c_u32)]
    lib.gesso_renderer_register_shader.restype = c_i32

    lib.gesso_renderer_update_shader.argtypes = [c_vp, c_u32, c_cp]
    lib.gesso_renderer_update_shader.restype = c_i32

    lib.gesso_renderer_register_image.argtypes = [
        c_vp, c_u32, c_u32, c_u8p, c_sz, c_u32, ctypes.POINTER(c_u32)
    ]
    lib.gesso_renderer_register_image.restype = c_i32

    lib.gesso_renderer_update_image.argtypes = [
        c_vp, c_u32, c_u32, c_u32, c_u8p, c_sz, c_u32
    ]
    lib.gesso_renderer_update_image.restype = c_i32

    lib.gesso_renderer_measure_text.argtypes = [
        c_vp, c_cp, c_u32, c_f64, c_f64, ctypes.POINTER(c_f64), ctypes.POINTER(c_f64)
    ]
    lib.gesso_renderer_measure_text.restype = c_i32

    lib.gesso_renderer_render_rgba.argtypes = [
        c_vp, c_vp, c_f64, c_f64, c_f64, c_u32, c_u32, c_f32, c_u8p, c_sz
    ]
    lib.gesso_renderer_render_rgba.restype = c_i32

    lib.gesso_renderer_render_png.argtypes = [
        c_vp, c_vp, c_f64, c_f64, c_f64, c_u32, c_u32, c_f32,
        ctypes.POINTER(c_u8p), ctypes.POINTER(c_sz),
    ]
    lib.gesso_renderer_render_png.restype = c_i32

    lib.gesso_scene_create.argtypes = [c_u32]
    lib.gesso_scene_create.restype = c_vp
    lib.gesso_scene_destroy.argtypes = [c_vp]
    lib.gesso_scene_destroy.restype = None
    lib.gesso_scene_clear.argtypes = [c_vp]
    lib.gesso_scene_clear.restype = c_i32

    lib.gesso_scene_push_rounded_rect.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32, c_f64, c_u32
    ]
    lib.gesso_scene_push_rounded_rect.restype = c_i32

    lib.gesso_scene_push_circle.argtypes = [c_vp, c_f64, c_f64, c_f64, c_u32, c_f64, c_u32]
    lib.gesso_scene_push_circle.restype = c_i32

    lib.gesso_scene_push_drop_shadow.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32
    ]
    lib.gesso_scene_push_drop_shadow.restype = c_i32

    lib.gesso_scene_push_cubic_bezier.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32
    ]
    lib.gesso_scene_push_cubic_bezier.restype = c_i32

    lib.gesso_scene_push_directed_cubic_bezier.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32, c_f64
    ]
    lib.gesso_scene_push_directed_cubic_bezier.restype = c_i32

    lib.gesso_scene_push_text.argtypes = [c_vp, c_f64, c_f64, c_cp, c_u32, c_f64, c_u32, c_f64]
    lib.gesso_scene_push_text.restype = c_i32

    lib.gesso_scene_push_shader_rect.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32, c_f32, c_f32, c_f32, c_f32
    ]
    lib.gesso_scene_push_shader_rect.restype = c_i32

    lib.gesso_scene_push_sparkline_chart.argtypes = [
        c_vp,
        c_f64, c_f64, c_f64, c_f64, c_f64,
        c_u32, c_u32, c_u32, c_u32,
        c_sz,
        ctypes.POINTER(c_cp),
        ctypes.POINTER(c_sz),
        ctypes.POINTER(c_f64),
        ctypes.POINTER(c_u32),
        ctypes.POINTER(c_u32),
        ctypes.POINTER(c_f64),
    ]
    lib.gesso_scene_push_sparkline_chart.restype = c_i32

    lib.gesso_scene_push_image_rect.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32,
        c_f32, c_f32, c_f32, c_f32, c_u32, c_f64, c_u32,
    ]
    lib.gesso_scene_push_image_rect.restype = c_i32

    lib.gesso_scene_push_linear_gradient_rect.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32, c_u32, c_f64, c_f64, c_u32,
    ]
    lib.gesso_scene_push_linear_gradient_rect.restype = c_i32

    lib.gesso_scene_push_vector_path.argtypes = [
        c_vp, ctypes.POINTER(c_f64), c_sz, c_u32, c_u32, c_f64, c_u32,
        ctypes.POINTER(c_f64), c_sz,
    ]
    lib.gesso_scene_push_vector_path.restype = c_i32

    lib.gesso_scene_push_arc.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32,
        ctypes.POINTER(c_f64), c_sz,
    ]
    lib.gesso_scene_push_arc.restype = c_i32

    lib.gesso_scene_push_ring_sector.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_f64, c_f64, c_f64, c_u32, c_f64, c_u32,
    ]
    lib.gesso_scene_push_ring_sector.restype = c_i32

    lib.gesso_scene_push_clip.argtypes = [c_vp, c_f64, c_f64, c_f64, c_f64]
    lib.gesso_scene_push_clip.restype = c_i32
    lib.gesso_scene_pop_clip.argtypes = [c_vp]
    lib.gesso_scene_pop_clip.restype = c_i32

    lib.gesso_scene_export_svg.argtypes = [
        c_vp, c_f64, c_f64, c_f64, c_u32, c_u32,
        ctypes.POINTER(c_u8p), ctypes.POINTER(c_sz),
    ]
    lib.gesso_scene_export_svg.restype = c_i32

    lib.gesso_workspace_create.argtypes = [c_cp]
    lib.gesso_workspace_create.restype = c_vp
    lib.gesso_workspace_destroy.argtypes = [c_vp]
    lib.gesso_workspace_destroy.restype = None

    lib.gesso_workspace_add_card.argtypes = [
        c_vp, c_cp, c_cp, c_cp, c_f64, c_f64, c_f64, c_f64, c_u32, c_i32, ctypes.POINTER(c_u32)
    ]
    lib.gesso_workspace_add_card.restype = c_i32

    lib.gesso_workspace_card_add_badge.argtypes = [c_vp, c_u32, c_cp]
    lib.gesso_workspace_card_add_badge.restype = c_i32

    lib.gesso_workspace_card_add_metric.argtypes = [c_vp, c_u32, c_cp, c_cp, c_u32]
    lib.gesso_workspace_card_add_metric.restype = c_i32

    lib.gesso_workspace_card_set_code.argtypes = [c_vp, c_u32, c_cp]
    lib.gesso_workspace_card_set_code.restype = c_i32

    lib.gesso_workspace_card_add_sparkline.argtypes = [
        c_vp, c_u32, c_cp, ctypes.POINTER(c_f64), c_sz, c_u32, c_u32, c_f64
    ]
    lib.gesso_workspace_card_add_sparkline.restype = c_i32

    lib.gesso_workspace_add_edge.argtypes = [c_vp, c_u32, c_u32, c_u32, c_f64]
    lib.gesso_workspace_add_edge.restype = c_i32

    lib.gesso_workspace_solve_and_emit.argtypes = [
        c_vp, c_vp, c_f64, c_f64, c_f64, ctypes.POINTER(c_f64)
    ]
    lib.gesso_workspace_solve_and_emit.restype = c_i32

    lib.gesso_workspace_card_tier.argtypes = [c_vp, c_u32, ctypes.POINTER(c_u32)]
    lib.gesso_workspace_card_tier.restype = c_i32


def _check(lib: ctypes.CDLL, rc: int) -> None:
    if rc != GESSO_OK:
        raw = lib.gesso_last_error()
        msg = raw.decode("utf-8", errors="replace") if raw else "unknown error"
        raise GessoError(rc, msg)


class Scene:
    """Ordered Gesso scene graph executed in one GPU render pass."""

    def __init__(self, background: Color = Color.from_hex(0x12161E)) -> None:
        self._lib = load_library()
        ptr = self._lib.gesso_scene_create(background.pack_u32())
        if not ptr:
            raise GessoError(GESSO_ERR_RUNTIME, "gesso_scene_create returned null")
        self._ptr: ctypes.c_void_p | None = ctypes.c_void_p(ptr)
        self._background = background
        self._live_commands: list[dict[str, object]] = []

    def close(self) -> None:
        if getattr(self, "_ptr", None):
            self._lib.gesso_scene_destroy(self._ptr)
            self._ptr = None

    def __enter__(self) -> "Scene":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()

    def __del__(self) -> None:
        self.close()

    def _handle(self) -> ctypes.c_void_p:
        if not self._ptr:
            raise GessoError(GESSO_ERR_NULL, "Scene has been closed")
        return self._ptr

    def clear(self) -> None:
        _check(self._lib, self._lib.gesso_scene_clear(self._handle()))
        self._live_commands.clear()

    def rounded_rect(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        *,
        corner_radius: float = 0.0,
        fill: Color = Color.from_hex(0x1E293B),
        border_width: float = 0.0,
        border_color: Color = TRANSPARENT,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_rounded_rect(
                self._handle(),
                x, y, w, h, corner_radius,
                fill.pack_u32(), border_width, border_color.pack_u32(),
            ),
        )
        self._live_commands.append({
            "type": "rounded_rect",
            "x": float(x), "y": float(y), "w": float(w), "h": float(h),
            "r": float(corner_radius), "fill": fill.to_hex(),
            "bw": float(border_width), "border": border_color.to_hex(),
        })

    def drop_shadow(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        *,
        corner_radius: float = 12.0,
        offset: tuple[float, float] = (0.0, 8.0),
        blur_radius: float = 16.0,
        spread: float = 0.0,
        color: Color = Color(0, 0, 0, 128),
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_drop_shadow(
                self._handle(),
                x, y, w, h, corner_radius,
                offset[0], offset[1], blur_radius, spread, color.pack_u32(),
            ),
        )
        self._live_commands.append({
            "type": "drop_shadow",
            "x": float(x), "y": float(y), "w": float(w), "h": float(h),
            "r": float(corner_radius), "ox": float(offset[0]), "oy": float(offset[1]),
            "blur": float(blur_radius), "spread": float(spread), "color": color.to_hex(),
        })

    def circle(
        self,
        cx: float,
        cy: float,
        radius: float,
        *,
        fill: Color,
        border_width: float = 0.0,
        border_color: Color = TRANSPARENT,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_circle(
                self._handle(),
                cx, cy, radius,
                fill.pack_u32(), border_width, border_color.pack_u32(),
            ),
        )
        self._live_commands.append({
            "type": "rounded_rect",
            "x": float(cx - radius), "y": float(cy - radius),
            "w": float(radius * 2.0), "h": float(radius * 2.0),
            "r": float(radius), "fill": fill.to_hex(),
            "bw": float(border_width), "border": border_color.to_hex(),
        })

    def cubic_bezier(
        self,
        p0: tuple[float, float],
        p1: tuple[float, float],
        p2: tuple[float, float],
        p3: tuple[float, float],
        *,
        thickness: float,
        color: Color,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_cubic_bezier(
                self._handle(),
                p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], p3[0], p3[1],
                thickness, color.pack_u32(),
            ),
        )
        self._live_commands.append({
            "type": "bezier",
            "p0": [float(p0[0]), float(p0[1])],
            "p1": [float(p1[0]), float(p1[1])],
            "p2": [float(p2[0]), float(p2[1])],
            "p3": [float(p3[0]), float(p3[1])],
            "thickness": float(thickness), "color": color.to_hex(), "arrow": 0.0,
        })

    def directed_cubic_bezier(
        self,
        p0: tuple[float, float],
        p1: tuple[float, float],
        p2: tuple[float, float],
        p3: tuple[float, float],
        *,
        thickness: float,
        color: Color,
        arrow_size: float = 12.0,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_directed_cubic_bezier(
                self._handle(),
                p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], p3[0], p3[1],
                thickness, color.pack_u32(), arrow_size,
            ),
        )
        self._live_commands.append({
            "type": "bezier",
            "p0": [float(p0[0]), float(p0[1])],
            "p1": [float(p1[0]), float(p1[1])],
            "p2": [float(p2[0]), float(p2[1])],
            "p3": [float(p3[0]), float(p3[1])],
            "thickness": float(thickness), "color": color.to_hex(), "arrow": float(arrow_size),
        })

    def text(
        self,
        x: float,
        y: float,
        text: str,
        *,
        font_size: float = 14.0,
        color: Color = Color.from_hex(0xF8FAFC),
        mono: bool = False,
        bold: bool = False,
        max_width: float | None = None,
    ) -> None:
        if mono and bold:
            fam, fam_name = FONT_MONO_BOLD, "mono_bold"
        elif mono:
            fam, fam_name = FONT_MONO, "mono"
        elif bold:
            fam, fam_name = FONT_SANS_BOLD, "sans_bold"
        else:
            fam, fam_name = FONT_SANS, "sans"
        mw = float(max_width) if max_width is not None else 0.0
        _check(
            self._lib,
            self._lib.gesso_scene_push_text(
                self._handle(),
                x, y, text.encode("utf-8"), fam, font_size, color.pack_u32(), mw,
            ),
        )
        self._live_commands.append({
            "type": "text",
            "x": float(x), "y": float(y), "text": text,
            "family": fam_name,
            "size": float(font_size), "color": color.to_hex(), "max_width": mw,
        })

    def export_svg(self, camera: Camera, width: int, height: int) -> str:
        """Export this Scene to a deterministic vector SVG 1.1 string."""
        out_ptr = ctypes.POINTER(ctypes.c_uint8)()
        out_len = ctypes.c_size_t()
        _check(
            self._lib,
            self._lib.gesso_scene_export_svg(
                self._handle(),
                camera.center[0],
                camera.center[1],
                camera.zoom,
                width,
                height,
                ctypes.byref(out_ptr),
                ctypes.byref(out_len),
            ),
        )
        try:
            return ctypes.string_at(out_ptr, out_len.value).decode("utf-8")
        finally:
            self._lib.gesso_bytes_free(out_ptr, out_len.value)

    def save_svg(self, path: str | Path, camera: Camera, width: int, height: int) -> None:
        """Write deterministic vector SVG 1.1 output to `path`."""
        Path(path).write_text(self.export_svg(camera, width, height), encoding="utf-8")

    def _to_live_doc(self, *, title: str | None = None, camera: Camera | None = None) -> dict[str, object]:
        doc: dict[str, object] = {
            "version": 1,
            "background": self._background.to_hex(),
            "cards": [],
            "edges": [],
            "commands": list(self._live_commands),
        }
        if title:
            doc["title"] = title
        if camera is not None:
            doc["camera"] = {"cx": camera.center[0], "cy": camera.center[1], "zoom": camera.zoom}
        return doc

    def shader_rect(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        shader_id: int,
        *,
        corner_radius: float = 0.0,
        params: tuple[float, float, float, float] = (0.0, 0.0, 0.0, 0.0),
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_shader_rect(
                self._handle(),
                x, y, w, h, corner_radius, shader_id,
                params[0], params[1], params[2], params[3],
            ),
        )
        self._live_commands.append({
            "type": "shader_rect",
            "x": float(x), "y": float(y), "w": float(w), "h": float(h),
            "r": float(corner_radius), "shader_id": int(shader_id),
            "params": [float(params[0]), float(params[1]), float(params[2]), float(params[3])],
        })

    def sparkline_chart(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        series: Sequence[SparklineSeries],
        *,
        corner_radius: float = 8.0,
        background: Color = Color.from_hex(0x0D1526),
        border_color: Color = Color.from_hex(0x263449),
        grid_color: Color = Color(148, 163, 184, 38),
        grid_lines: int = 3,
    ) -> None:
        n = len(series)
        live_series = [
            {
                "label": s.label,
                "values": [float(v) for v in s.values],
                "stroke": s.stroke_color.to_hex(),
                "fill": s.resolved_fill().to_hex(),
                "width": float(s.stroke_width),
            }
            for s in series
        ]
        if n == 0:
            _check(
                self._lib,
                self._lib.gesso_scene_push_sparkline_chart(
                    self._handle(),
                    x, y, w, h, corner_radius,
                    background.pack_u32(), border_color.pack_u32(), grid_color.pack_u32(), grid_lines,
                    0, None, None, None, None, None, None,
                ),
            )
            self._live_commands.append({
                "type": "sparkline_chart",
                "x": float(x), "y": float(y), "w": float(w), "h": float(h),
                "r": float(corner_radius),
                "background": background.to_hex(), "border": border_color.to_hex(),
                "grid": grid_color.to_hex(), "grid_lines": int(grid_lines),
                "series": [],
            })
            return

        labels_bytes = [s.label.encode("utf-8") for s in series]
        labels_arr = (ctypes.c_char_p * n)(*labels_bytes)
        counts_arr = (ctypes.c_size_t * n)(*(len(s.values) for s in series))
        flat_vals = [float(v) for s in series for v in s.values]
        vals_arr = (ctypes.c_double * len(flat_vals))(*flat_vals) if flat_vals else None
        strokes_arr = (ctypes.c_uint32 * n)(*(s.stroke_color.pack_u32() for s in series))
        fills_arr = (ctypes.c_uint32 * n)(*(s.resolved_fill().pack_u32() for s in series))
        widths_arr = (ctypes.c_double * n)(*(float(s.stroke_width) for s in series))

        _check(
            self._lib,
            self._lib.gesso_scene_push_sparkline_chart(
                self._handle(),
                x, y, w, h, corner_radius,
                background.pack_u32(), border_color.pack_u32(), grid_color.pack_u32(), grid_lines,
                n, labels_arr, counts_arr, vals_arr, strokes_arr, fills_arr, widths_arr,
            ),
        )
        self._live_commands.append({
            "type": "sparkline_chart",
            "x": float(x), "y": float(y), "w": float(w), "h": float(h),
            "r": float(corner_radius),
            "background": background.to_hex(), "border": border_color.to_hex(),
            "grid": grid_color.to_hex(), "grid_lines": int(grid_lines),
            "series": live_series,
        })

    def image_rect(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        image_id: int,
        *,
        corner_radius: float = 0.0,
        uv_rect: tuple[float, float, float, float] = (0.0, 0.0, 1.0, 1.0),
        tint: Color = Color(255, 255, 255, 255),
        border_width: float = 0.0,
        border_color: Color = TRANSPARENT,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_image_rect(
                self._handle(),
                x, y, w, h, corner_radius, int(image_id),
                uv_rect[0], uv_rect[1], uv_rect[2], uv_rect[3],
                tint.pack_u32(), border_width, border_color.pack_u32(),
            ),
        )
        self._live_commands.append({
            "type": "image_rect",
            "x": float(x), "y": float(y), "w": float(w), "h": float(h),
            "r": float(corner_radius), "image_id": int(image_id),
            "uv_rect": [float(uv_rect[0]), float(uv_rect[1]), float(uv_rect[2]), float(uv_rect[3])],
            "tint": tint.to_hex(), "bw": float(border_width), "border": border_color.to_hex(),
        })

    def linear_gradient_rect(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        *,
        start_color: Color,
        end_color: Color,
        angle_deg: float = 0.0,
        corner_radius: float = 0.0,
        border_width: float = 0.0,
        border_color: Color = TRANSPARENT,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_linear_gradient_rect(
                self._handle(),
                x, y, w, h, corner_radius,
                start_color.pack_u32(), end_color.pack_u32(), angle_deg,
                border_width, border_color.pack_u32(),
            ),
        )
        self._live_commands.append({
            "type": "linear_gradient_rect",
            "x": float(x), "y": float(y), "w": float(w), "h": float(h),
            "r": float(corner_radius),
            "start": start_color.to_hex(), "end": end_color.to_hex(),
            "angle_deg": float(angle_deg),
            "bw": float(border_width), "border": border_color.to_hex(),
        })

    def polyline(
        self,
        points: Sequence[tuple[float, float]],
        *,
        stroke_width: float = 2.0,
        color: Color = Color.from_hex(0x38BDF8),
        dash_pattern: Sequence[float] = (),
    ) -> None:
        n = len(points)
        flat = [float(c) for pt in points for c in pt]
        xy_arr = (ctypes.c_double * len(flat))(*flat) if flat else None
        dash_arr = (ctypes.c_double * len(dash_pattern))(*[float(d) for d in dash_pattern]) if dash_pattern else None
        _check(
            self._lib,
            self._lib.gesso_scene_push_vector_path(
                self._handle(),
                xy_arr, n, 0, TRANSPARENT.pack_u32(),
                stroke_width, color.pack_u32(), dash_arr, len(dash_pattern),
            ),
        )
        self._live_commands.append({
            "type": "vector_path",
            "points": [[float(pt[0]), float(pt[1])] for pt in points],
            "closed": False,
            "fill": TRANSPARENT.to_hex(),
            "stroke": color.to_hex(),
            "stroke_width": float(stroke_width),
            "dash": [float(d) for d in dash_pattern],
        })

    def polygon(
        self,
        points: Sequence[tuple[float, float]],
        *,
        fill: Color = TRANSPARENT,
        stroke_width: float = 0.0,
        stroke_color: Color = TRANSPARENT,
        dash_pattern: Sequence[float] = (),
    ) -> None:
        n = len(points)
        flat = [float(c) for pt in points for c in pt]
        xy_arr = (ctypes.c_double * len(flat))(*flat) if flat else None
        dash_arr = (ctypes.c_double * len(dash_pattern))(*[float(d) for d in dash_pattern]) if dash_pattern else None
        _check(
            self._lib,
            self._lib.gesso_scene_push_vector_path(
                self._handle(),
                xy_arr, n, 1, fill.pack_u32(),
                stroke_width, stroke_color.pack_u32(), dash_arr, len(dash_pattern),
            ),
        )
        self._live_commands.append({
            "type": "vector_path",
            "points": [[float(pt[0]), float(pt[1])] for pt in points],
            "closed": True,
            "fill": fill.to_hex(),
            "stroke": stroke_color.to_hex(),
            "stroke_width": float(stroke_width),
            "dash": [float(d) for d in dash_pattern],
        })

    def arc(
        self,
        cx: float,
        cy: float,
        radius: float,
        start_angle_rad: float,
        sweep_angle_rad: float,
        *,
        stroke_width: float = 2.0,
        color: Color = Color.from_hex(0x38BDF8),
        dash_pattern: Sequence[float] = (),
    ) -> None:
        dash_arr = (ctypes.c_double * len(dash_pattern))(*[float(d) for d in dash_pattern]) if dash_pattern else None
        _check(
            self._lib,
            self._lib.gesso_scene_push_arc(
                self._handle(),
                cx, cy, radius, start_angle_rad, sweep_angle_rad,
                stroke_width, color.pack_u32(), dash_arr, len(dash_pattern),
            ),
        )
        self._live_commands.append({
            "type": "arc",
            "cx": float(cx), "cy": float(cy), "radius": float(radius),
            "start": float(start_angle_rad), "sweep": float(sweep_angle_rad),
            "stroke_width": float(stroke_width), "color": color.to_hex(),
            "dash": [float(d) for d in dash_pattern],
        })

    def ring_sector(
        self,
        cx: float,
        cy: float,
        inner_radius: float,
        outer_radius: float,
        start_angle_rad: float,
        sweep_angle_rad: float,
        *,
        fill: Color,
        stroke_width: float = 0.0,
        stroke_color: Color = TRANSPARENT,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_scene_push_ring_sector(
                self._handle(),
                cx, cy, inner_radius, outer_radius, start_angle_rad, sweep_angle_rad,
                fill.pack_u32(), stroke_width, stroke_color.pack_u32(),
            ),
        )
        self._live_commands.append({
            "type": "ring_sector",
            "cx": float(cx), "cy": float(cy),
            "inner_radius": float(inner_radius), "outer_radius": float(outer_radius),
            "start": float(start_angle_rad), "sweep": float(sweep_angle_rad),
            "fill": fill.to_hex(), "stroke_width": float(stroke_width),
            "stroke": stroke_color.to_hex(),
        })

    @contextmanager
    def clip(self, x: float, y: float, w: float, h: float) -> Iterator[None]:
        _check(self._lib, self._lib.gesso_scene_push_clip(self._handle(), x, y, w, h))
        self._live_commands.append({
            "type": "push_clip", "x": float(x), "y": float(y), "w": float(w), "h": float(h),
        })
        try:
            yield
        finally:
            _check(self._lib, self._lib.gesso_scene_pop_clip(self._handle()))
            self._live_commands.append({"type": "pop_clip"})


class Renderer:
    """Headless wgpu renderer accessible from Python with zero display dependency."""

    def __init__(self, *, software: bool = False) -> None:
        self._lib = load_library()
        out = ctypes.c_void_p()
        pref = ADAPTER_SOFTWARE_FALLBACK if software else ADAPTER_AUTO
        _check(self._lib, self._lib.gesso_renderer_create(pref, ctypes.byref(out)))
        self._ptr: ctypes.c_void_p | None = out

    def close(self) -> None:
        if getattr(self, "_ptr", None):
            self._lib.gesso_renderer_destroy(self._ptr)
            self._ptr = None

    def __enter__(self) -> "Renderer":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()

    def __del__(self) -> None:
        self.close()

    def _handle(self) -> ctypes.c_void_p:
        if not self._ptr:
            raise GessoError(GESSO_ERR_NULL, "Renderer has been closed")
        return self._ptr

    def register_shader(self, wgsl_fragment: str) -> int:
        out_id = ctypes.c_uint32()
        _check(
            self._lib,
            self._lib.gesso_renderer_register_shader(
                self._handle(), wgsl_fragment.encode("utf-8"), ctypes.byref(out_id)
            ),
        )
        return int(out_id.value)

    def update_shader(self, shader_id: int, wgsl_fragment: str) -> None:
        _check(
            self._lib,
            self._lib.gesso_renderer_update_shader(
                self._handle(), int(shader_id), wgsl_fragment.encode("utf-8")
            ),
        )

    def register_image(
        self,
        width: int,
        height: int,
        rgba: bytes | bytearray | memoryview,
        *,
        filter_mode: int = IMAGE_FILTER_LINEAR,
    ) -> int:
        raw = bytes(rgba)
        buf = (ctypes.c_uint8 * len(raw)).from_buffer_copy(raw) if raw else None
        out_id = ctypes.c_uint32()
        _check(
            self._lib,
            self._lib.gesso_renderer_register_image(
                self._handle(), int(width), int(height), buf, len(raw), int(filter_mode), ctypes.byref(out_id)
            ),
        )
        return int(out_id.value)

    def update_image(
        self,
        image_id: int,
        width: int,
        height: int,
        rgba: bytes | bytearray | memoryview,
        *,
        filter_mode: int = IMAGE_FILTER_LINEAR,
    ) -> None:
        raw = bytes(rgba)
        buf = (ctypes.c_uint8 * len(raw)).from_buffer_copy(raw) if raw else None
        _check(
            self._lib,
            self._lib.gesso_renderer_update_image(
                self._handle(), int(image_id), int(width), int(height), buf, len(raw), int(filter_mode)
            ),
        )

    def measure_text(
        self,
        text: str,
        *,
        font_size: float = 14.0,
        mono: bool = False,
        bold: bool = False,
        max_width: float | None = None,
    ) -> tuple[float, float]:
        if mono and bold:
            fam = FONT_MONO_BOLD
        elif mono:
            fam = FONT_MONO
        elif bold:
            fam = FONT_SANS_BOLD
        else:
            fam = FONT_SANS
        mw = float(max_width) if max_width is not None else 0.0
        w = ctypes.c_double()
        h = ctypes.c_double()
        _check(
            self._lib,
            self._lib.gesso_renderer_measure_text(
                self._handle(),
                text.encode("utf-8"),
                fam,
                font_size,
                mw,
                ctypes.byref(w),
                ctypes.byref(h),
            ),
        )
        return (float(w.value), float(h.value))

    def render_rgba(
        self,
        scene: Scene,
        camera: Camera,
        width: int,
        height: int,
        *,
        time: float = 0.0,
    ) -> bytes:
        nbytes = width * height * 4
        buf = (ctypes.c_uint8 * nbytes)()
        _check(
            self._lib,
            self._lib.gesso_renderer_render_rgba(
                self._handle(),
                scene._handle(),
                camera.center[0],
                camera.center[1],
                camera.zoom,
                width,
                height,
                time,
                buf,
                nbytes,
            ),
        )
        return bytes(buf)

    def render_png(
        self,
        scene: Scene,
        camera: Camera,
        width: int,
        height: int,
        *,
        time: float = 0.0,
    ) -> bytes:
        out_ptr = ctypes.POINTER(ctypes.c_uint8)()
        out_len = ctypes.c_size_t()
        _check(
            self._lib,
            self._lib.gesso_renderer_render_png(
                self._handle(),
                scene._handle(),
                camera.center[0],
                camera.center[1],
                camera.zoom,
                width,
                height,
                time,
                ctypes.byref(out_ptr),
                ctypes.byref(out_len),
            ),
        )
        try:
            return ctypes.string_at(out_ptr, out_len.value)
        finally:
            self._lib.gesso_bytes_free(out_ptr, out_len.value)

    def save_png(
        self,
        path: str | Path,
        scene: Scene,
        camera: Camera,
        width: int,
        height: int,
        *,
        time: float = 0.0,
    ) -> None:
        png_bytes = self.render_png(scene, camera, width, height, time=time)
        Path(path).write_bytes(png_bytes)


class Workspace:
    """Drape-backed semantic-zoom multi-card spatial canvas."""

    def __init__(self, weights_path: str | Path | None = None) -> None:
        self._lib = load_library()
        raw_path = str(weights_path).encode("utf-8") if weights_path is not None else None
        ptr = self._lib.gesso_workspace_create(raw_path)
        if not ptr:
            raise GessoError(GESSO_ERR_RUNTIME, "gesso_workspace_create returned null")
        self._ptr: ctypes.c_void_p | None = ctypes.c_void_p(ptr)
        self._live_cards: list[dict[str, object]] = []
        self._live_edges: list[dict[str, object]] = []

    def close(self) -> None:
        if getattr(self, "_ptr", None):
            self._lib.gesso_workspace_destroy(self._ptr)
            self._ptr = None

    def __enter__(self) -> "Workspace":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()

    def __del__(self) -> None:
        self.close()

    def _handle(self) -> ctypes.c_void_p:
        if not self._ptr:
            raise GessoError(GESSO_ERR_NULL, "Workspace has been closed")
        return self._ptr

    def add_card(
        self,
        card_id: str,
        title: str,
        subtitle: str,
        x: float,
        y: float,
        w: float,
        h: float,
        *,
        status: str = "running",
        shader_id: int | None = None,
    ) -> int:
        st_code = _STATUS_MAP.get(status.lower())
        if st_code is None:
            raise ValueError(f"Unknown card status {status!r}")
        out_idx = ctypes.c_uint32()
        _check(
            self._lib,
            self._lib.gesso_workspace_add_card(
                self._handle(),
                card_id.encode("utf-8"),
                title.encode("utf-8"),
                subtitle.encode("utf-8"),
                x, y, w, h,
                st_code,
                -1 if shader_id is None else int(shader_id),
                ctypes.byref(out_idx),
            ),
        )
        idx = int(out_idx.value)
        self._live_cards.append({
            "id": card_id,
            "title": title,
            "subtitle": subtitle,
            "x": float(x),
            "y": float(y),
            "w": float(w),
            "h": float(h),
            "status": status.lower(),
            "badges": [],
            "metrics": [],
            "sparklines": [],
            "code": "",
            "live_shader": False,
        })
        return idx

    def add_badge(self, card_index: int, label: str) -> None:
        _check(
            self._lib,
            self._lib.gesso_workspace_card_add_badge(
                self._handle(), card_index, label.encode("utf-8")
            ),
        )
        if 0 <= card_index < len(self._live_cards):
            self._live_cards[card_index]["badges"].append(label)  # type: ignore[union-attr]

    def add_metric(
        self,
        card_index: int,
        label: str,
        value: str,
        accent: Color = Color.from_hex(0x38BDF8),
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_workspace_card_add_metric(
                self._handle(),
                card_index,
                label.encode("utf-8"),
                value.encode("utf-8"),
                accent.pack_u32(),
            ),
        )
        if 0 <= card_index < len(self._live_cards):
            self._live_cards[card_index]["metrics"].append({  # type: ignore[union-attr]
                "label": label,
                "value": value,
                "accent": accent.to_hex(),
            })

    def set_code(self, card_index: int, code: str, *, live_shader: bool = False) -> None:
        _check(
            self._lib,
            self._lib.gesso_workspace_card_set_code(
                self._handle(), card_index, code.encode("utf-8")
            ),
        )
        if 0 <= card_index < len(self._live_cards):
            self._live_cards[card_index]["code"] = code
            self._live_cards[card_index]["live_shader"] = bool(live_shader)

    def add_sparkline(
        self,
        card_index: int,
        label: str,
        values: Sequence[float],
        *,
        stroke_color: Color = Color.from_hex(0x38BDF8),
        fill_color: Color | None = None,
        stroke_width: float = 2.0,
    ) -> None:
        resolved_fill = (
            fill_color
            if fill_color is not None
            else Color(stroke_color.r, stroke_color.g, stroke_color.b, 58)
        )
        n = len(values)
        vals_arr = (ctypes.c_double * n)(*(float(v) for v in values)) if n > 0 else None
        _check(
            self._lib,
            self._lib.gesso_workspace_card_add_sparkline(
                self._handle(),
                card_index,
                label.encode("utf-8"),
                vals_arr,
                n,
                stroke_color.pack_u32(),
                resolved_fill.pack_u32(),
                float(stroke_width),
            ),
        )
        if 0 <= card_index < len(self._live_cards):
            self._live_cards[card_index]["sparklines"].append({  # type: ignore[union-attr]
                "label": label,
                "values": [float(v) for v in values],
                "stroke": stroke_color.to_hex(),
                "fill": resolved_fill.to_hex(),
                "width": float(stroke_width),
            })

    def add_edge(
        self,
        from_card: int,
        to_card: int,
        color: Color = Color.from_hex(0xF59E0B),
        thickness: float = 3.5,
    ) -> None:
        _check(
            self._lib,
            self._lib.gesso_workspace_add_edge(
                self._handle(), from_card, to_card, color.pack_u32(), thickness
            ),
        )
        self._live_edges.append({
            "from": int(from_card),
            "to": int(to_card),
            "color": color.to_hex(),
            "thickness": float(thickness),
        })

    def solve_and_emit(self, scene: Scene, camera: Camera) -> float:
        out_us = ctypes.c_double()
        _check(
            self._lib,
            self._lib.gesso_workspace_solve_and_emit(
                self._handle(),
                scene._handle(),
                camera.center[0],
                camera.center[1],
                camera.zoom,
                ctypes.byref(out_us),
            ),
        )
        return float(out_us.value)

    def export_svg(
        self,
        camera: Camera,
        width: int,
        height: int,
        *,
        background: Color = Color.from_hex(0x0B1020),
    ) -> str:
        """Solve this workspace with Drape at `camera` and export deterministic vector SVG."""
        with Scene(background=background) as scene:
            self.solve_and_emit(scene, camera)
            return scene.export_svg(camera, width, height)

    def save_svg(
        self,
        path: str | Path,
        camera: Camera,
        width: int,
        height: int,
        *,
        background: Color = Color.from_hex(0x0B1020),
    ) -> None:
        """Write deterministic vector SVG output for this Drape workspace to `path`."""
        Path(path).write_text(
            self.export_svg(camera, width, height, background=background),
            encoding="utf-8",
        )

    def _to_live_doc(
        self,
        *,
        title: str | None = None,
        camera: Camera | None = None,
        background: Color = Color.from_hex(0x0B1020),
    ) -> dict[str, object]:
        doc: dict[str, object] = {
            "version": 1,
            "background": background.to_hex(),
            "cards": list(self._live_cards),
            "edges": list(self._live_edges),
            "commands": [],
        }
        if title:
            doc["title"] = title
        if camera is not None:
            doc["camera"] = {"cx": camera.center[0], "cy": camera.center[1], "zoom": camera.zoom}
        return doc

    def card_tier(self, card_index: int) -> str:
        out_tier = ctypes.c_uint32()
        _check(
            self._lib,
            self._lib.gesso_workspace_card_tier(
                self._handle(), card_index, ctypes.byref(out_tier)
            ),
        )
        return _TIER_NAMES[int(out_tier.value)]
