"""Bidirectional interactive Python spatial notebooks (`SPEC-016` / `WRK-018`).

Zero-dependency stdlib runtime speaking NDJSON (`protocol: 2`) with `gesso_watch --stdio`
or `gesso_watch --worker <script.py>`. Supports interactive SDF controls (`Slider`,
`Toggle`, `Button`, `TextInput`, `Label`), live GPU RGBA texture updates (`set_image`),
live WGSL shader updates (`set_shader`), structured canvas events, and headless PNG/SVG
rendering from the exact same `Notebook` definition.
"""

from __future__ import annotations

import base64
from dataclasses import dataclass
import json
from pathlib import Path
import sys
import traceback
from typing import Any, Callable, TextIO

from ._eval_script import normalize_live_payload
from .native import (
    IMAGE_FILTER_LINEAR,
    IMAGE_FILTER_NEAREST,
    STATUS_SHADER_WGSL,
    Camera,
    Color,
    Renderer,
    Scene,
    Workspace,
)

NOTEBOOK_PROTOCOL_VERSION = 2


@dataclass
class _WidgetEntry:
    id: str
    label: str
    kind: str
    value: Any = None
    min_val: float = 0.0
    max_val: float = 1.0
    step: float = 0.0
    precision: int | None = None
    placeholder: str = "Type..."
    accent: Color = Color.from_hex(0x38BDF8)

    def to_dict(self) -> dict[str, object]:
        out: dict[str, object] = {
            "id": self.id,
            "label": self.label,
            "kind": self.kind,
        }
        if self.kind == "slider":
            out["min"] = float(self.min_val)
            out["max"] = float(self.max_val)
            out["step"] = float(self.step)
            out["value"] = float(self.value)
            if self.precision is not None:
                out["precision"] = int(self.precision)
        elif self.kind == "toggle":
            out["value"] = bool(self.value)
        elif self.kind == "button":
            out["accent"] = self.accent.to_hex()
        elif self.kind == "text_input":
            out["value"] = str(self.value)
            out["placeholder"] = str(self.placeholder)
        else:
            out["value"] = str(self.value)
            out["accent"] = self.accent.to_hex()
        return out


class WidgetRef:
    """Ergonomic handle to a registered notebook widget whose `.value` stays live."""

    def __init__(self, notebook: "Notebook", widget_id: str) -> None:
        self._notebook = notebook
        self.id = widget_id

    @property
    def value(self) -> Any:
        return self._notebook.value(self.id)

    @value.setter
    def value(self, val: Any) -> None:
        self._notebook.set_value(self.id, val)


class NotebookContext:
    """Mutable session context passed to `@app.render` and interaction callbacks."""

    def __init__(self, notebook: "Notebook") -> None:
        self._notebook = notebook
        self.state: dict[str, Any] = {}
        self.card_rects: dict[str, tuple[float, float, float, float]] = {}
        self.selected_card: str | None = None
        self.last_event: dict[str, Any] | None = None
        self.event_count: int = 0
        self.viewport: tuple[int, int] = (1280, 720)
        self._pending_messages: list[dict[str, object]] = []

    def value(self, widget_id: str) -> Any:
        return self._notebook.value(widget_id)

    def set_value(self, widget_id: str, val: Any) -> None:
        self._notebook.set_value(widget_id, val)

    def set_label(
        self,
        widget_id: str,
        value: str,
        *,
        accent: Color | None = None,
    ) -> None:
        self._notebook.set_label(widget_id, value, accent=accent)

    def set_image(
        self,
        name: str,
        width: int,
        height: int,
        rgba: bytes | bytearray | memoryview,
        *,
        filter_mode: int = IMAGE_FILTER_LINEAR,
    ) -> int:
        """Upload or update a named GPU RGBA texture and return its numeric image key."""
        raw = bytes(rgba)
        key, changed = self._notebook._register_or_update_image(
            name, width, height, raw, filter_mode
        )
        if changed:
            filt_str = "nearest" if filter_mode == IMAGE_FILTER_NEAREST else "linear"
            self._pending_messages.append({
                "type": "update_image",
                "key": key,
                "width": int(width),
                "height": int(height),
                "filter": filt_str,
                "rgba_b64": base64.b64encode(raw).decode("ascii"),
            })
        return key

    def set_shader(self, name: str, wgsl: str) -> int:
        """Register or hot-swap a named WGSL fragment snippet and return its numeric shader key."""
        key, changed = self._notebook._register_or_update_shader(name, wgsl)
        if changed:
            self._pending_messages.append({
                "type": "update_shader",
                "key": key,
                "wgsl": wgsl,
            })
        return key

    def set_camera(self, camera: Camera, *, animate: bool = True) -> None:
        self._pending_messages.append({
            "type": "set_camera",
            "cx": float(camera.center[0]),
            "cy": float(camera.center[1]),
            "zoom": float(camera.zoom),
            "animate": bool(animate),
        })

    def toast(self, message: str) -> None:
        self._pending_messages.append({
            "type": "toast",
            "message": str(message),
        })

    def error(self, message: str | None) -> None:
        self._pending_messages.append({
            "type": "error",
            "message": "" if message is None else str(message),
        })

    def close(self) -> None:
        self._pending_messages.append({"type": "close"})

    def _drain_pending(self) -> list[dict[str, object]]:
        out = list(self._pending_messages)
        self._pending_messages.clear()
        return out


class Notebook:
    """Bidirectional GPU-native spatial notebook application (`gesso.show` v2)."""

    def __init__(
        self,
        *,
        title: str = "Gesso Notebook",
        camera: Camera | None = None,
        background: Color = Color.from_hex(0x0B1020),
        preserve_geometry: bool = True,
    ) -> None:
        self.title = title
        self.camera = camera
        self.background = background
        self.preserve_geometry = preserve_geometry

        self._widgets: list[_WidgetEntry] = []
        self._widget_index: dict[str, int] = {}
        self._render_fn: Callable[[NotebookContext], object] | None = None
        self._change_handlers: list[tuple[str | None, Callable[..., Any]]] = []
        self._click_handlers: list[tuple[str | None, Callable[..., Any]]] = []
        self._event_handlers: list[tuple[str | None, Callable[..., Any]]] = []

        self._image_keys: dict[str, int] = {}
        self._image_data: dict[int, tuple[int, int, bytes, int]] = {}
        self._shader_keys: dict[str, int] = {}
        self._shader_sources: dict[int, str] = {}
        self._seq: int = 0
        self.ctx = NotebookContext(self)

    # --- Widget Registration ---

    def _upsert_widget(self, entry: _WidgetEntry) -> WidgetRef:
        if entry.id in self._widget_index:
            self._widgets[self._widget_index[entry.id]] = entry
        else:
            self._widget_index[entry.id] = len(self._widgets)
            self._widgets.append(entry)
        return WidgetRef(self, entry.id)

    def slider(
        self,
        widget_id: str,
        label: str,
        min_val: float,
        max_val: float,
        *,
        value: float | None = None,
        step: float = 0.0,
        precision: int | None = None,
    ) -> WidgetRef:
        lo, hi = (min_val, max_val) if min_val <= max_val else (max_val, min_val)
        v = float(lo if value is None else max(lo, min(hi, value)))
        return self._upsert_widget(
            _WidgetEntry(
                id=widget_id,
                label=label,
                kind="slider",
                value=v,
                min_val=float(lo),
                max_val=float(hi),
                step=max(0.0, float(step)),
                precision=precision,
            )
        )

    def toggle(self, widget_id: str, label: str, *, value: bool = False) -> WidgetRef:
        return self._upsert_widget(
            _WidgetEntry(id=widget_id, label=label, kind="toggle", value=bool(value))
        )

    def button(
        self,
        widget_id: str,
        label: str,
        *,
        accent: Color = Color.from_hex(0x38BDF8),
    ) -> WidgetRef:
        return self._upsert_widget(
            _WidgetEntry(id=widget_id, label=label, kind="button", value=False, accent=accent)
        )

    def text_input(
        self,
        widget_id: str,
        label: str,
        *,
        value: str = "",
        placeholder: str = "Type...",
    ) -> WidgetRef:
        return self._upsert_widget(
            _WidgetEntry(
                id=widget_id,
                label=label,
                kind="text_input",
                value=str(value),
                placeholder=placeholder,
            )
        )

    def label(
        self,
        widget_id: str,
        label: str,
        value: str = "",
        *,
        accent: Color = Color.from_hex(0x38BDF8),
    ) -> WidgetRef:
        return self._upsert_widget(
            _WidgetEntry(
                id=widget_id,
                label=label,
                kind="label",
                value=str(value),
                accent=accent,
            )
        )

    def value(self, widget_id: str) -> Any:
        idx = self._widget_index.get(widget_id)
        if idx is None:
            raise KeyError(f"Unknown widget id: {widget_id!r}")
        return self._widgets[idx].value

    def set_value(self, widget_id: str, val: Any) -> None:
        idx = self._widget_index.get(widget_id)
        if idx is None:
            raise KeyError(f"Unknown widget id: {widget_id!r}")
        w = self._widgets[idx]
        if w.kind == "slider":
            f = float(val)
            w.value = max(w.min_val, min(w.max_val, f))
        elif w.kind == "toggle":
            w.value = bool(val)
        elif w.kind in ("text_input", "label"):
            w.value = str(val)
        else:
            w.value = val

    def set_label(self, widget_id: str, value: str, *, accent: Color | None = None) -> None:
        idx = self._widget_index.get(widget_id)
        if idx is None:
            self.label(widget_id, widget_id, value, accent=accent or Color.from_hex(0x38BDF8))
            return
        w = self._widgets[idx]
        w.value = str(value)
        if accent is not None:
            w.accent = accent

    def widget_snapshot(self) -> dict[str, Any]:
        """Return `{widget_id: value}` for preserving values across live script reloads."""
        return {
            w.id: w.value
            for w in self._widgets
            if w.kind in ("slider", "toggle", "text_input")
        }

    def restore_widget_snapshot(self, snap: dict[str, Any]) -> None:
        for wid, val in snap.items():
            if wid in self._widget_index:
                self.set_value(wid, val)

    # --- Resource Tracking ---

    def _register_or_update_image(
        self, name: str, width: int, height: int, rgba: bytes, filter_mode: int
    ) -> tuple[int, bool]:
        key = self._image_keys.get(name)
        is_new = key is None
        if key is None:
            key = len(self._image_keys) + 1
            self._image_keys[name] = key
        payload = (int(width), int(height), rgba, int(filter_mode))
        changed = is_new or self._image_data.get(key) != payload
        self._image_data[key] = payload
        return key, changed

    def _register_or_update_shader(self, name: str, wgsl: str) -> tuple[int, bool]:
        key = self._shader_keys.get(name)
        is_new = key is None
        if key is None:
            key = len(self._shader_keys) + 1
            self._shader_keys[name] = key
        changed = is_new or self._shader_sources.get(key) != wgsl
        self._shader_sources[key] = wgsl
        return key, changed

    # --- Callback Decorators ---

    def render(self, fn: Callable[[NotebookContext], object]) -> Callable[[NotebookContext], object]:
        """Register the scene/workspace builder called on initial load and after every event."""
        self._render_fn = fn
        return fn

    def on_change(
        self, widget_id_or_fn: str | Callable[..., Any] | None = None
    ) -> Callable[..., Any]:
        """Register a callback for slider/toggle/text_input changes."""
        if callable(widget_id_or_fn):
            self._change_handlers.append((None, widget_id_or_fn))
            return widget_id_or_fn

        def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
            self._change_handlers.append((widget_id_or_fn, fn))
            return fn

        return decorator

    def on_click(
        self, button_id_or_fn: str | Callable[..., Any] | None = None
    ) -> Callable[..., Any]:
        """Register a callback for button clicks."""
        if callable(button_id_or_fn):
            self._click_handlers.append((None, button_id_or_fn))
            return button_id_or_fn

        def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
            self._click_handlers.append((button_id_or_fn, fn))
            return fn

        return decorator

    def on_event(
        self, event_type_or_fn: str | Callable[..., Any] | None = None
    ) -> Callable[..., Any]:
        """Register a callback for canvas events (`card_move`, `code_edit`, `canvas_click`, etc.)."""
        if callable(event_type_or_fn):
            self._event_handlers.append((None, event_type_or_fn))
            return event_type_or_fn

        def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
            self._event_handlers.append((event_type_or_fn, fn))
            return fn

        return decorator

    # --- Execution & Protocol ---

    def _invoke_handler(self, fn: Callable[..., Any], event: dict[str, Any]) -> None:
        try:
            code = fn.__code__
            nargs = code.co_argcount
        except AttributeError:
            nargs = 2
        if nargs <= 1:
            fn(self.ctx)
        else:
            fn(self.ctx, event)

    def _normalize_render_output(self, result: object) -> dict[str, object]:
        # Support `(Workspace, Scene)` combined returns seamlessly!
        if isinstance(result, tuple) and len(result) == 2:
            a, b = result
            if isinstance(a, Workspace) and isinstance(b, Scene):
                doc = a._to_live_doc(
                    title=self.title, camera=self.camera, background=self.background
                )
                doc["commands"] = list(b._live_commands)
                doc["background"] = b._background.to_hex()
                return doc
            if isinstance(a, Scene) and isinstance(b, Workspace):
                doc = b._to_live_doc(
                    title=self.title, camera=self.camera, background=self.background
                )
                doc["commands"] = list(a._live_commands)
                doc["background"] = a._background.to_hex()
                return doc
        return normalize_live_payload(
            result, title=self.title, camera=self.camera, background=self.background
        )

    def build_update_messages(self) -> list[dict[str, object]]:
        """Execute `@app.render` and return outbound NDJSON messages (`update_image`, `update_shader`, `scene_update`)."""
        if self._render_fn is None:
            doc: dict[str, object] = {
                "version": NOTEBOOK_PROTOCOL_VERSION,
                "title": self.title,
                "background": self.background.to_hex(),
                "cards": [],
                "edges": [],
                "commands": [],
            }
            if self.camera is not None:
                doc["camera"] = {
                    "cx": self.camera.center[0],
                    "cy": self.camera.center[1],
                    "zoom": self.camera.zoom,
                }
        else:
            result = self._render_fn(self.ctx)
            doc = self._normalize_render_output(result)

        doc["version"] = NOTEBOOK_PROTOCOL_VERSION
        doc["widgets"] = [w.to_dict() for w in self._widgets]

        messages = self.ctx._drain_pending()
        self._seq += 1
        messages.append({
            "type": "scene_update",
            "seq": self._seq,
            "preserve_geometry": bool(self.preserve_geometry),
            "doc": doc,
        })
        return messages

    def handle_event(self, event: dict[str, Any]) -> list[dict[str, object]]:
        """Process one incoming `CanvasEvent` dict and return outbound NDJSON message dicts."""
        self.ctx.last_event = event
        etype = str(event.get("type", ""))
        if etype == "close":
            return []

        try:
            if etype == "ready":
                vp = event.get("viewport")
                if isinstance(vp, list) and len(vp) >= 2:
                    self.ctx.viewport = (int(vp[0]), int(vp[1]))
                for target_type, fn in self._event_handlers:
                    if target_type in (None, "ready"):
                        self._invoke_handler(fn, event)
                return self.build_update_messages()

            self.ctx.event_count += 1

            if etype == "widget_event":
                wid = str(event.get("id", ""))
                wkind = str(event.get("kind", ""))
                if wkind in ("slider", "toggle", "text_input") and wid in self._widget_index:
                    self.set_value(wid, event.get("value"))
                    for target_id, fn in self._change_handlers:
                        if target_id is None or target_id == wid:
                            self._invoke_handler(fn, event)
                elif wkind == "button":
                    for target_id, fn in self._click_handlers:
                        if target_id is None or target_id == wid:
                            self._invoke_handler(fn, event)
            elif etype == "card_select":
                cid = event.get("card_id")
                self.ctx.selected_card = str(cid) if cid is not None else None
            elif etype in ("card_move", "card_resize"):
                cid = str(event.get("card_id", ""))
                if cid:
                    self.ctx.card_rects[cid] = (
                        float(event.get("x", 0.0)),
                        float(event.get("y", 0.0)),
                        float(event.get("w", 360.0)),
                        float(event.get("h", 280.0)),
                    )

            if etype == "shader_error":
                for target_type, fn in self._event_handlers:
                    if target_type in (None, "shader_error"):
                        self._invoke_handler(fn, event)
                # Do not automatically re-push the broken shader (avoids error ping-pong loop).
                return self.ctx._drain_pending()

            for target_type, fn in self._event_handlers:
                if target_type is None or target_type == etype:
                    self._invoke_handler(fn, event)

            return self.build_update_messages()
        except Exception:
            tb = traceback.format_exc().strip().splitlines()
            concise = "\n".join(tb[-6:])
            out = self.ctx._drain_pending()
            out.append({"type": "error", "message": concise})
            return out

    def serve_stdio(
        self,
        in_stream: TextIO | None = None,
        out_stream: TextIO | None = None,
    ) -> int:
        """Run the persistent NDJSON event loop reading from `in_stream` and writing to `out_stream`."""
        inp = sys.stdin if in_stream is None else in_stream
        out = sys.stdout if out_stream is None else out_stream
        for raw_line in inp:
            line = raw_line.strip()
            if not line:
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError as exc:
                self._write_messages(out, [{"type": "error", "message": f"Invalid event JSON: {exc}"}])
                continue
            if not isinstance(event, dict):
                continue
            if event.get("type") == "close":
                break
            msgs = self.handle_event(event)
            self._write_messages(out, msgs)
        return 0

    @staticmethod
    def _write_messages(out: TextIO, messages: list[dict[str, object]]) -> None:
        for msg in messages:
            out.write(json.dumps(msg, separators=(",", ":")) + "\n")
        out.flush()

    def render_headless(
        self,
        width: int = 1280,
        height: int = 720,
        *,
        time: float = 0.0,
        software: bool = False,
    ) -> tuple[bytes, str]:
        """Render this notebook headlessly to `(png_bytes, svg_string)` using `gesso.Renderer`."""
        # Execute render function once so ctx.set_image / ctx.set_shader populate caches
        result = self._render_fn(self.ctx) if self._render_fn is not None else None
        self.ctx._drain_pending()

        cam = self.camera or Camera((0.0, 0.0), 0.85)
        with Renderer(software=software) as renderer:
            status_sid = renderer.register_shader(STATUS_SHADER_WGSL)
            img_map: dict[int, int] = {}
            for key, (iw, ih, rgba, filt) in self._image_data.items():
                img_map[key] = renderer.register_image(iw, ih, rgba, filter_mode=filt)
            shd_map: dict[int, int] = {}
            for key, wgsl in self._shader_sources.items():
                shd_map[key] = renderer.register_shader(wgsl)

            with Scene(background=self.background) as scene:
                # Re-emit workspace cards (if present) and scene commands with remapped GPU IDs
                ws_obj: Workspace | None = None
                sc_obj: Scene | None = None
                if isinstance(result, tuple) and len(result) == 2:
                    if isinstance(result[0], Workspace) and isinstance(result[1], Scene):
                        ws_obj, sc_obj = result
                    elif isinstance(result[0], Scene) and isinstance(result[1], Workspace):
                        sc_obj, ws_obj = result
                elif isinstance(result, Workspace):
                    ws_obj = result
                elif isinstance(result, Scene):
                    sc_obj = result

                if ws_obj is not None:
                    # Recreate cards with valid status_sid so Drape renders status banners cleanly
                    weights = Path(__file__).resolve().parent.parent.parent / "assets" / "drape_phase3b.drap"
                    with Workspace(weights if weights.is_file() else None) as tmp_ws:
                        for c in ws_obj._live_cards:
                            idx = tmp_ws.add_card(
                                str(c["id"]),
                                str(c["title"]),
                                str(c["subtitle"]),
                                float(c["x"]),  # type: ignore[arg-type]
                                float(c["y"]),  # type: ignore[arg-type]
                                float(c["w"]),  # type: ignore[arg-type]
                                float(c["h"]),  # type: ignore[arg-type]
                                status=str(c["status"]),
                                shader_id=status_sid,
                            )
                            for b in c["badges"]:  # type: ignore[attr-defined]
                                tmp_ws.add_badge(idx, str(b))
                            for m in c["metrics"]:  # type: ignore[attr-defined]
                                tmp_ws.add_metric(
                                    idx,
                                    str(m["label"]),
                                    str(m["value"]),
                                    _parse_hex(str(m["accent"])),
                                )
                            for sp in c["sparklines"]:  # type: ignore[attr-defined]
                                tmp_ws.add_sparkline(
                                    idx,
                                    str(sp["label"]),
                                    sp["values"],
                                    stroke_color=_parse_hex(str(sp["stroke"])),
                                    fill_color=_parse_hex(str(sp["fill"])),
                                    stroke_width=float(sp["width"]),
                                )
                            if c["code"]:
                                tmp_ws.set_code(idx, str(c["code"]), live_shader=bool(c["live_shader"]))
                        for e in ws_obj._live_edges:
                            tmp_ws.add_edge(
                                int(e["from"]),  # type: ignore[arg-type]
                                int(e["to"]),  # type: ignore[arg-type]
                                _parse_hex(str(e["color"])),
                                float(e["thickness"]),  # type: ignore[arg-type]
                            )
                        tmp_ws.solve_and_emit(scene, cam)

                if sc_obj is not None:
                    _replay_live_commands(scene, sc_obj._live_commands, img_map, shd_map)

                png_bytes = renderer.render_png(scene, cam, width, height, time=time)
                svg_text = scene.export_svg(cam, width, height)
                return png_bytes, svg_text

    def show(
        self,
        *,
        layout_path: str | Path | None = None,
        export_dir: str | Path | None = None,
    ) -> int:
        from .live import show

        return show(self, layout_path=layout_path, export_dir=export_dir)


def _parse_hex(s: str) -> Color:
    h = s.strip().lstrip("#")
    if len(h) == 8:
        v = int(h, 16)
        return Color((v >> 24) & 0xFF, (v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF)
    if len(h) == 6:
        return Color.from_hex(int(h, 16))
    return Color.from_hex(0x38BDF8)


def _replay_live_commands(
    scene: Scene,
    commands: list[dict[str, object]],
    img_map: dict[int, int],
    shd_map: dict[int, int],
) -> None:
    from .native import SparklineSeries

    for cmd in commands:
        ty = cmd.get("type")
        if ty == "rounded_rect":
            scene.rounded_rect(
                float(cmd["x"]), float(cmd["y"]), float(cmd["w"]), float(cmd["h"]),  # type: ignore[arg-type]
                corner_radius=float(cmd.get("r", 0.0)),  # type: ignore[arg-type]
                fill=_parse_hex(str(cmd.get("fill", "#00000000"))),
                border_width=float(cmd.get("bw", 0.0)),  # type: ignore[arg-type]
                border_color=_parse_hex(str(cmd.get("border", "#00000000"))),
            )
        elif ty == "drop_shadow":
            scene.drop_shadow(
                float(cmd["x"]), float(cmd["y"]), float(cmd["w"]), float(cmd["h"]),  # type: ignore[arg-type]
                corner_radius=float(cmd.get("r", 0.0)),  # type: ignore[arg-type]
                offset=(float(cmd.get("ox", 0.0)), float(cmd.get("oy", 8.0))),  # type: ignore[arg-type]
                blur_radius=float(cmd.get("blur", 16.0)),  # type: ignore[arg-type]
                spread=float(cmd.get("spread", 0.0)),  # type: ignore[arg-type]
                color=_parse_hex(str(cmd.get("color", "#00000080"))),
            )
        elif ty == "linear_gradient_rect":
            scene.linear_gradient_rect(
                float(cmd["x"]), float(cmd["y"]), float(cmd["w"]), float(cmd["h"]),  # type: ignore[arg-type]
                start_color=_parse_hex(str(cmd.get("start", "#0284C7"))),
                end_color=_parse_hex(str(cmd.get("end", "#22C55E"))),
                angle_deg=float(cmd.get("angle_deg", 0.0)),  # type: ignore[arg-type]
                corner_radius=float(cmd.get("r", 0.0)),  # type: ignore[arg-type]
                border_width=float(cmd.get("bw", 0.0)),  # type: ignore[arg-type]
                border_color=_parse_hex(str(cmd.get("border", "#00000000"))),
            )
        elif ty == "image_rect":
            key = int(cmd["image_id"])  # type: ignore[arg-type]
            if key in img_map:
                uv = cmd.get("uv_rect", [0.0, 0.0, 1.0, 1.0])
                scene.image_rect(
                    float(cmd["x"]), float(cmd["y"]), float(cmd["w"]), float(cmd["h"]),  # type: ignore[arg-type]
                    img_map[key],
                    corner_radius=float(cmd.get("r", 0.0)),  # type: ignore[arg-type]
                    uv_rect=(float(uv[0]), float(uv[1]), float(uv[2]), float(uv[3])),  # type: ignore[index]
                    tint=_parse_hex(str(cmd.get("tint", "#FFFFFFFF"))),
                    border_width=float(cmd.get("bw", 0.0)),  # type: ignore[arg-type]
                    border_color=_parse_hex(str(cmd.get("border", "#00000000"))),
                )
        elif ty == "shader_rect":
            key = int(cmd["shader_id"])  # type: ignore[arg-type]
            if key in shd_map:
                pr = cmd.get("params", [0.0, 0.0, 0.0, 0.0])
                scene.shader_rect(
                    float(cmd["x"]), float(cmd["y"]), float(cmd["w"]), float(cmd["h"]),  # type: ignore[arg-type]
                    shd_map[key],
                    corner_radius=float(cmd.get("r", 0.0)),  # type: ignore[arg-type]
                    params=(float(pr[0]), float(pr[1]), float(pr[2]), float(pr[3])),  # type: ignore[index]
                )
        elif ty == "bezier":
            p0, p1, p2, p3 = cmd["p0"], cmd["p1"], cmd["p2"], cmd["p3"]
            arrow = float(cmd.get("arrow", 0.0))  # type: ignore[arg-type]
            if arrow > 0.0:
                scene.directed_cubic_bezier(
                    (p0[0], p0[1]), (p1[0], p1[1]), (p2[0], p2[1]), (p3[0], p3[1]),  # type: ignore[index]
                    thickness=float(cmd.get("thickness", 2.5)),  # type: ignore[arg-type]
                    color=_parse_hex(str(cmd.get("color", "#38BDF8"))),
                    arrow_size=arrow,
                )
            else:
                scene.cubic_bezier(
                    (p0[0], p0[1]), (p1[0], p1[1]), (p2[0], p2[1]), (p3[0], p3[1]),  # type: ignore[index]
                    thickness=float(cmd.get("thickness", 2.5)),  # type: ignore[arg-type]
                    color=_parse_hex(str(cmd.get("color", "#38BDF8"))),
                )
        elif ty == "vector_path":
            pts = [(float(p[0]), float(p[1])) for p in cmd.get("points", [])]  # type: ignore[union-attr]
            dash = [float(d) for d in cmd.get("dash", [])]  # type: ignore[union-attr]
            if cmd.get("closed"):
                scene.polygon(
                    pts,
                    fill=_parse_hex(str(cmd.get("fill", "#00000000"))),
                    stroke_width=float(cmd.get("stroke_width", 0.0)),  # type: ignore[arg-type]
                    stroke_color=_parse_hex(str(cmd.get("stroke", "#00000000"))),
                    dash_pattern=dash,
                )
            else:
                scene.polyline(
                    pts,
                    stroke_width=float(cmd.get("stroke_width", 2.0)),  # type: ignore[arg-type]
                    color=_parse_hex(str(cmd.get("stroke", "#38BDF8"))),
                    dash_pattern=dash,
                )
        elif ty == "arc":
            scene.arc(
                float(cmd["cx"]), float(cmd["cy"]), float(cmd["radius"]),  # type: ignore[arg-type]
                float(cmd["start"]), float(cmd["sweep"]),  # type: ignore[arg-type]
                stroke_width=float(cmd.get("stroke_width", 2.0)),  # type: ignore[arg-type]
                color=_parse_hex(str(cmd.get("color", "#38BDF8"))),
                dash_pattern=[float(d) for d in cmd.get("dash", [])],  # type: ignore[union-attr]
            )
        elif ty == "ring_sector":
            scene.ring_sector(
                float(cmd["cx"]), float(cmd["cy"]),  # type: ignore[arg-type]
                float(cmd["inner_radius"]), float(cmd["outer_radius"]),  # type: ignore[arg-type]
                float(cmd["start"]), float(cmd["sweep"]),  # type: ignore[arg-type]
                fill=_parse_hex(str(cmd.get("fill", "#38BDF8"))),
                stroke_width=float(cmd.get("stroke_width", 0.0)),  # type: ignore[arg-type]
                stroke_color=_parse_hex(str(cmd.get("stroke", "#00000000"))),
            )
        elif ty == "sparkline_chart":
            series_list = [
                SparklineSeries(
                    label=str(sp.get("label", "")),
                    values=[float(v) for v in sp.get("values", [])],
                    stroke_color=_parse_hex(str(sp.get("stroke", "#38BDF8"))),
                    fill_color=_parse_hex(str(sp.get("fill", "#38BDF840"))),
                    stroke_width=float(sp.get("width", 2.0)),
                )
                for sp in cmd.get("series", [])  # type: ignore[union-attr]
            ]
            scene.sparkline_chart(
                float(cmd["x"]), float(cmd["y"]), float(cmd["w"]), float(cmd["h"]),  # type: ignore[arg-type]
                series_list,
                corner_radius=float(cmd.get("r", 8.0)),  # type: ignore[arg-type]
                background=_parse_hex(str(cmd.get("background", "#0D1526"))),
                border_color=_parse_hex(str(cmd.get("border", "#263449"))),
                grid_color=_parse_hex(str(cmd.get("grid", "#94A3B826"))),
                grid_lines=int(cmd.get("grid_lines", 3)),  # type: ignore[arg-type]
            )
        elif ty == "text":
            mw_raw = float(cmd.get("max_width", 0.0))  # type: ignore[arg-type]
            fam = str(cmd.get("family", "sans"))
            scene.text(
                float(cmd["x"]), float(cmd["y"]), str(cmd["text"]),  # type: ignore[arg-type]
                font_size=float(cmd.get("size", 14.0)),  # type: ignore[arg-type]
                color=_parse_hex(str(cmd.get("color", "#F8FAFC"))),
                mono=fam in ("mono", "mono_bold"),
                bold=fam in ("sans_bold", "mono_bold"),
                max_width=mw_raw if mw_raw > 0.0 else None,
            )
