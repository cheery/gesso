"""Evaluator helper invoked by `gesso_watch` (`python3 -m gesso._eval_script <script.py>`).

Executes a user Python script exporting `build()` (or `build_workspace()` / `build_scene()`),
serializes the returned `Workspace`, `Scene`, `(Workspace|Scene, Camera)`, or `dict` to
the Gesso live-canvas JSON schema on stdout, and exits non-zero with a concise traceback
on any error so `gesso_watch` can display an inline error overlay while preserving the
last-known-good canvas.
"""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import sys
import traceback

from .native import Camera, Color, Scene, Workspace


def normalize_live_payload(
    obj: object,
    *,
    title: str | None = None,
    camera: Camera | None = None,
    background: Color = Color.from_hex(0x0B1020),
) -> dict[str, object]:
    """Convert a `Workspace`, `Scene`, `(target, Camera)` tuple, or dict into live-canvas JSON."""
    if isinstance(obj, tuple) and len(obj) == 2 and isinstance(obj[1], Camera):
        return normalize_live_payload(obj[0], title=title, camera=obj[1], background=background)
    if isinstance(obj, Workspace):
        return obj._to_live_doc(title=title, camera=camera, background=background)
    if isinstance(obj, Scene):
        return obj._to_live_doc(title=title, camera=camera)
    if isinstance(obj, dict):
        out = dict(obj)
        out.setdefault("version", 1)
        out.setdefault("cards", [])
        out.setdefault("edges", [])
        out.setdefault("commands", [])
        if title and "title" not in out:
            out["title"] = title
        if camera is not None and "camera" not in out:
            out["camera"] = {"cx": camera.center[0], "cy": camera.center[1], "zoom": camera.zoom}
        return out
    raise TypeError(
        f"build() must return a gesso.Workspace, gesso.Scene, (target, Camera), or dict; got {type(obj).__name__}"
    )


def evaluate_script(script_path: str | Path) -> dict[str, object]:
    """Import and execute `script_path`, calling its `build()` / `build_workspace()` / `build_scene()`."""
    path = Path(script_path).resolve()
    if not path.is_file():
        raise FileNotFoundError(f"Script not found: {path}")

    script_dir = str(path.parent)
    if script_dir not in sys.path:
        sys.path.insert(0, script_dir)

    spec = importlib.util.spec_from_file_location("_gesso_user_canvas", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Could not load Python module from {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)

    builder = (
        getattr(module, "build", None)
        or getattr(module, "build_workspace", None)
        or getattr(module, "build_scene", None)
    )
    if callable(builder):
        result = builder()
    elif hasattr(module, "WORKSPACE"):
        result = getattr(module, "WORKSPACE")
    elif hasattr(module, "SCENE"):
        result = getattr(module, "SCENE")
    else:
        raise AttributeError(
            f"{path.name} must define `def build():` returning a gesso.Workspace or gesso.Scene"
        )

    title = getattr(module, "TITLE", None)
    cam = getattr(module, "CAMERA", None)
    bg = getattr(module, "BACKGROUND", Color.from_hex(0x0B1020))
    return normalize_live_payload(
        result,
        title=title if isinstance(title, str) else f"Gesso Watch — {path.name}",
        camera=cam if isinstance(cam, Camera) else None,
        background=bg if isinstance(bg, Color) else Color.from_hex(0x0B1020),
    )


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 1:
        print("Usage: python3 -m gesso._eval_script <script.py>", file=sys.stderr)
        return 2
    try:
        payload = evaluate_script(args[0])
    except Exception:
        traceback.print_exc(file=sys.stderr)
        return 1
    sys.stdout.write(json.dumps(payload))
    sys.stdout.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
