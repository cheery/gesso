"""Interactive Wayland/X11 live-reload & bidirectional notebook launcher (`SPEC-013` / `SPEC-016`)."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from ._eval_script import normalize_live_payload
from .native import Camera, Color, Scene, Workspace
from .notebook import Notebook


def find_watch_binary() -> Path:
    """Locate the compiled `gesso_watch` binary (`GESSO_WATCH_BIN`, bundled `_bin/`, `target/`, or `PATH`)."""
    env = os.environ.get("GESSO_WATCH_BIN")
    if env:
        p = Path(env)
        if p.is_file():
            return p
        raise FileNotFoundError(f"GESSO_WATCH_BIN does not exist: {p}")

    pkg_dir = Path(__file__).resolve().parent
    repo_root = pkg_dir.parent.parent
    exe_name = "gesso_watch.exe" if os.name == "nt" else "gesso_watch"
    candidates = [
        pkg_dir / "_bin" / exe_name,
        repo_root / "target" / "release" / exe_name,
        repo_root / "target" / "debug" / exe_name,
    ]
    for cand in candidates:
        if cand.is_file():
            return cand
    on_path = shutil.which(exe_name)
    if on_path:
        return Path(on_path)
    raise FileNotFoundError(
        "Could not locate `gesso_watch`; build with "
        "`cargo build --release -p gesso-window --bin gesso_watch`"
    )


def show(
    target: Notebook | Workspace | Scene | str | Path | object,
    *,
    camera: Camera | None = None,
    title: str | None = None,
    background: Color = Color.from_hex(0x0B1020),
    layout_path: str | Path | None = None,
    export_dir: str | Path | None = None,
    worker: bool = False,
) -> int:
    """Open `target` in Gesso's interactive `gesso_watch` Wayland/X11 canvas window.

    - Pass a `gesso.Notebook` for full bidirectional interactive sessions (`gesso.show` v2):
      spawns `gesso_watch --stdio` and streams structured NDJSON canvas/widget events back into
      this live Python process while pushing scene, image, and WGSL shader updates smoothly.
    - Pass a `.py` script path for live hot-reload on file save (auto-detects `Notebook` scripts
      into persistent `--worker` mode, or pass `worker=True` explicitly).
    - Pass a `gesso.Workspace`, `gesso.Scene`, or callable returning one to inspect interactively
      (with pan, zoom, card dragging, minimap, search palette, and `Ctrl+S` PNG+SVG export).
    """
    watch_bin = find_watch_binary()
    env = os.environ.copy()
    py_root = str(Path(__file__).resolve().parent.parent)
    existing = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = f"{py_root}:{existing}" if existing else py_root

    # Bidirectional in-process Python Notebook via `gesso_watch --stdio`
    if isinstance(target, Notebook):
        if title is not None:
            target.title = title
        if camera is not None:
            target.camera = camera
        cmd = [str(watch_bin), "--stdio"]
        if layout_path is not None:
            cmd.extend(["--layout", str(layout_path)])
        if export_dir is not None:
            cmd.extend(["--export-dir", str(export_dir)])

        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            bufsize=1,
            env=env,
        )
        assert proc.stdin is not None and proc.stdout is not None
        try:
            target.serve_stdio(in_stream=proc.stdout, out_stream=proc.stdin)
        finally:
            try:
                proc.stdin.close()
            except OSError:
                pass
            try:
                proc.stdout.close()
            except OSError:
                pass
            proc.wait()
        return int(proc.returncode or 0)

    cmd = [str(watch_bin)]
    tmp_path: Path | None = None

    if isinstance(target, (str, Path)):
        if worker:
            cmd.append("--worker")
        cmd.append(str(Path(target).resolve()))
    else:
        resolved = target() if callable(target) else target
        if isinstance(resolved, Notebook):
            return show(
                resolved,
                camera=camera,
                title=title,
                background=background,
                layout_path=layout_path,
                export_dir=export_dir,
            )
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

    try:
        proc_done = subprocess.run(cmd, env=env, check=False)
        return int(proc_done.returncode)
    finally:
        if tmp_path is not None:
            try:
                tmp_path.unlink(missing_ok=True)
            except OSError:
                pass


def main(argv: list[str] | None = None) -> int:
    """Console entry point for `gesso-watch <script.py>`."""
    args = sys.argv[1:] if argv is None else argv
    if len(args) < 1 or args[0] in ("-h", "--help"):
        print("Usage: gesso-watch <script.py> [--worker]", file=sys.stderr)
        return 0 if args and args[0] in ("-h", "--help") else 2
    worker = "--worker" in args[1:]
    return show(args[0], worker=worker)


if __name__ == "__main__":
    raise SystemExit(main())
