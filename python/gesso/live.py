"""Interactive Wayland/X11 live-reload launcher (`gesso.show`) for Python workflows (`SPEC-013`)."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from ._eval_script import normalize_live_payload
from .native import Camera, Color, Scene, Workspace


def find_watch_binary() -> Path:
    """Locate the compiled `gesso_watch` binary (`GESSO_WATCH_BIN` or `target/{release,debug}`)."""
    env = os.environ.get("GESSO_WATCH_BIN")
    if env:
        p = Path(env)
        if p.is_file():
            return p
        raise FileNotFoundError(f"GESSO_WATCH_BIN does not exist: {p}")

    repo_root = Path(__file__).resolve().parent.parent.parent
    exe_name = "gesso_watch.exe" if os.name == "nt" else "gesso_watch"
    for profile in ("release", "debug"):
        cand = repo_root / "target" / profile / exe_name
        if cand.is_file():
            return cand
    raise FileNotFoundError(
        "Could not locate `gesso_watch`; build with "
        "`cargo build --release -p gesso-window --bin gesso_watch`"
    )


def show(
    target: Workspace | Scene | str | Path | object,
    *,
    camera: Camera | None = None,
    title: str | None = None,
    background: Color = Color.from_hex(0x0B1020),
    layout_path: str | Path | None = None,
    export_dir: str | Path | None = None,
) -> int:
    """Open `target` in Gesso's interactive `gesso_watch` Wayland/X11 canvas window.

    - Pass a `.py` script path (defining `def build():`) for live hot-reload on file save.
    - Pass a `gesso.Workspace`, `gesso.Scene`, or callable returning one to inspect interactively
      (with pan, zoom, card dragging, minimap, search palette, and `Ctrl+S` PNG+SVG export).
    """
    watch_bin = find_watch_binary()
    cmd = [str(watch_bin)]
    tmp_path: Path | None = None

    if isinstance(target, (str, Path)):
        cmd.append(str(Path(target).resolve()))
    else:
        resolved = target() if callable(target) else target
        payload = normalize_live_payload(
            resolved, title=title, camera=camera, background=background
        )
        fd, raw_tmp = tempfile.mkstemp(prefix="gesso-live-", suffix=".json")
        os.close(fd)
        tmp_path = Path(raw_tmp)
        tmp_path.write_text(json.dumps(payload), encoding="utf-8")
        cmd.extend(["--snapshot", str(tmp_path)])

    if layout_path is not None:
        cmd.extend(["--layout", str(layout_path)])
    if export_dir is not None:
        cmd.extend(["--export-dir", str(export_dir)])

    env = os.environ.copy()
    py_root = str(Path(__file__).resolve().parent.parent)
    existing = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = f"{py_root}:{existing}" if existing else py_root

    try:
        proc = subprocess.run(cmd, env=env, check=False)
        return int(proc.returncode)
    finally:
        if tmp_path is not None:
            try:
                tmp_path.unlink(missing_ok=True)
            except OSError:
                pass


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print("Usage: python3 -m gesso.live <script.py>", file=sys.stderr)
        raise SystemExit(2)
    raise SystemExit(show(sys.argv[1]))
