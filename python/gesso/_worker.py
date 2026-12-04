"""Persistent Python notebook worker (`python3 -u -m gesso._worker <script.py>`).

Spawned by `gesso_watch --worker <script.py>`. Keeps user state, widgets, and callbacks
alive in-memory across interactive NDJSON canvas events (`SPEC-016`), and supports hot
reloading `<script.py>` on `{"type": "reload_script"}` while preserving live widget values.
"""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import sys
import traceback
from typing import TextIO

from ._eval_script import evaluate_script
from .notebook import Notebook


def load_notebook_from_script(script_path: str | Path) -> Notebook:
    """Import `script_path` and return its `Notebook` instance (or wrap one-way `build()`)."""
    path = Path(script_path).resolve()
    if not path.is_file():
        raise FileNotFoundError(f"Script not found: {path}")

    script_dir = str(path.parent)
    if script_dir not in sys.path:
        sys.path.insert(0, script_dir)

    spec = importlib.util.spec_from_file_location("_gesso_notebook_user", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Could not load module from {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)

    for attr in ("APP", "NOTEBOOK", "app", "notebook"):
        cand = getattr(module, attr, None)
        if isinstance(cand, Notebook):
            return cand

    for fn_name in ("create_app", "create_notebook"):
        fn = getattr(module, fn_name, None)
        if callable(fn):
            cand = fn()
            if isinstance(cand, Notebook):
                return cand
            raise TypeError(f"{fn_name}() must return a gesso.Notebook; got {type(cand).__name__}")

    # Graceful fallback: wrap a one-way `def build():` script inside a read-only Notebook
    wrapped = Notebook(title=f"Gesso Notebook — {path.name}")

    @wrapped.render
    def _build_one_way(_ctx: object) -> dict[str, object]:
        return evaluate_script(path)

    return wrapped


def _emit_messages(out: TextIO, messages: list[dict[str, object]]) -> None:
    for msg in messages:
        out.write(json.dumps(msg, separators=(",", ":")) + "\n")
    out.flush()


def _format_exc() -> str:
    lines = traceback.format_exc().strip().splitlines()
    return "\n".join(lines[-6:])


def serve_worker(
    script_path: str | Path,
    in_stream: TextIO | None = None,
    out_stream: TextIO | None = None,
) -> int:
    """Serve `script_path` persistently over NDJSON streams until `close` or EOF."""
    inp = sys.stdin if in_stream is None else in_stream
    out = sys.stdout if out_stream is None else out_stream
    path = Path(script_path).resolve()

    app: Notebook | None = None
    initial_err: str | None = None
    try:
        app = load_notebook_from_script(path)
    except Exception:
        initial_err = _format_exc()

    for raw_line in inp:
        line = raw_line.strip()
        if not line:
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError as exc:
            _emit_messages(out, [{"type": "error", "message": f"Invalid event JSON: {exc}"}])
            continue
        if not isinstance(event, dict):
            continue

        etype = event.get("type")
        if etype == "close":
            break

        if etype == "reload_script":
            prev_snap = app.widget_snapshot() if app is not None else {}
            try:
                reloaded = load_notebook_from_script(path)
                reloaded.restore_widget_snapshot(prev_snap)
                app = reloaded
                initial_err = None
                msgs = app.build_update_messages()
                msgs.append({"type": "toast", "message": f"Reloaded {path.name}"})
                _emit_messages(out, msgs)
            except Exception:
                _emit_messages(out, [{"type": "error", "message": _format_exc()}])
            continue

        if app is None:
            _emit_messages(
                out,
                [{"type": "error", "message": initial_err or f"Failed to load {path.name}"}],
            )
            continue

        msgs = app.handle_event(event)
        _emit_messages(out, msgs)

    return 0


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 1:
        print("Usage: python3 -u -m gesso._worker <notebook.py>", file=sys.stderr)
        return 2
    return serve_worker(args[0])


if __name__ == "__main__":
    raise SystemExit(main())
