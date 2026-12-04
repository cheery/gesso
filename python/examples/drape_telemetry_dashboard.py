#!/usr/bin/env python3
"""Multi-card Drape semantic-zoom telemetry dashboard rendered headlessly from Python.

Demonstrates Gesso's unified pipeline via zero-dependency `ctypes`:
- `drape-core` TreeGNN card layout (`assets/drape_phase3b.drap`)
- Semantic zoom (`macro` -> `meso` -> `micro`)
- Custom animated WGSL status shaders + dual-series GPU sparklines + Bezier edges

Usage:
    python3 python/examples/drape_telemetry_dashboard.py --out-dir outputs/py_examples
"""

from __future__ import annotations

import argparse
import math
from pathlib import Path
import sys

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(REPO_ROOT / "python"))

from gesso import (  # noqa: E402
    STATUS_SHADER_WGSL,
    Camera,
    Color,
    Renderer,
    Scene,
    Workspace,
)


def _wave(n: int, base: float, amp: float, phase: float, slope: float = 0.0) -> list[float]:
    return [
        max(0.1, base + slope * i + amp * math.sin(i * 0.45 + phase))
        for i in range(n)
    ]


def render_dashboard(
    out_dir: str | Path,
    *,
    width: int = 1280,
    height: int = 720,
    software: bool = False,
) -> dict[str, dict[str, object]]:
    """Render macro, meso, and micro views of a 4-node Drape telemetry dashboard to PNG."""
    out_path = Path(out_dir)
    out_path.mkdir(parents=True, exist_ok=True)
    weights = REPO_ROOT / "assets" / "drape_phase3b.drap"
    results: dict[str, dict[str, object]] = {}

    with Renderer(software=software) as renderer, Workspace(weights) as ws:
        shader_id = renderer.register_shader(STATUS_SHADER_WGSL)

        ingress = ws.add_card(
            "ingress",
            "edge::ingress",
            "lvl 0 · tcp(bind:443) · pinned",
            -670.0,
            -200.0,
            380.0,
            400.0,
            status="running",
            shader_id=shader_id,
        )
        ws.add_badge(ingress, "PINNED")
        ws.add_metric(ingress, "RPS", "4.2k/s", Color.from_hex(0x38BDF8))
        ws.add_metric(ingress, "P99", "6.4 ms", Color.from_hex(0x22C55E))
        ws.add_metric(ingress, "LEASES", "2 out", Color.from_hex(0xF59E0B))
        ws.add_sparkline(ingress, "RPS", _wave(24, 3.4, 0.7, 0.2, 0.04), stroke_color=Color.from_hex(0x38BDF8))
        ws.add_sparkline(ingress, "P99", _wave(24, 5.8, 0.9, 1.4, 0.02), stroke_color=Color.from_hex(0x22C55E))
        ws.set_code(
            ingress,
            "sec: landlock+baseline | tcp(bind:443)\n"
            "[00:01] tls1.3 handshakes ok\n"
            "[00:02] pull_granted -> auth, compute",
        )

        auth = ws.add_card(
            "auth",
            "svc::auth",
            "lvl 1 · seccomp pure · offline",
            -190.0,
            -420.0,
            380.0,
            400.0,
            status="running",
            shader_id=shader_id,
        )
        ws.add_badge(auth, "pure")
        ws.add_metric(auth, "CPU", "1.9 ms", Color.from_hex(0x38BDF8))
        ws.add_metric(auth, "MEM", "11.2 MB", Color.from_hex(0x22C55E))
        ws.add_metric(auth, "TX", "tx-08", Color.from_hex(0xA78BFA))
        ws.add_sparkline(auth, "CPU", _wave(24, 1.5, 0.45, 0.9, 0.02), stroke_color=Color.from_hex(0x38BDF8))
        ws.add_sparkline(auth, "MEM", _wave(24, 10.2, 0.35, 2.0, 0.04), stroke_color=Color.from_hex(0x22C55E))
        ws.set_code(
            auth,
            "sec: landlock+pure | offline\n"
            "[00:01] verify_ed25519(token) ok\n"
            "[00:02] tx_begin tx-08 (base=snap-011)",
        )

        compute = ws.add_card(
            "compute",
            "svc::compute",
            "lvl 1 · gpu worker · 16M cap",
            -190.0,
            20.0,
            380.0,
            400.0,
            status="running",
            shader_id=shader_id,
        )
        ws.add_badge(compute, "gpu")
        ws.add_metric(compute, "CPU", "4.8 ms", Color.from_hex(0x38BDF8))
        ws.add_metric(compute, "MEM", "14.9 MB", Color.from_hex(0xF59E0B))
        ws.add_metric(compute, "BATCH", "64 req", Color.from_hex(0xA78BFA))
        ws.add_sparkline(compute, "CPU", _wave(24, 3.2, 1.1, 0.4, 0.07), stroke_color=Color.from_hex(0x38BDF8))
        ws.add_sparkline(compute, "MEM", _wave(24, 11.4, 0.6, 0.1, 0.16), stroke_color=Color.from_hex(0xF59E0B))
        ws.set_code(
            compute,
            "sec: landlock+pure | offline\n"
            "[00:01] batch_eval(64) = 4.8ms\n"
            "[00:02] pull_granted -> ledger",
        )

        ledger = ws.add_card(
            "ledger",
            "db::ledger",
            "lvl 2 · cgroup.freeze · snap-024",
            290.0,
            -200.0,
            380.0,
            400.0,
            status="frozen",
            shader_id=shader_id,
        )
        ws.add_badge(ledger, "PINNED")
        ws.add_metric(ledger, "CPU", "0.4 ms", Color.from_hex(0x38BDF8))
        ws.add_metric(ledger, "MEM", "8.6 MB", Color.from_hex(0x22C55E))
        ws.add_metric(ledger, "SNAPS", "6 dedup", Color.from_hex(0x34D399))
        ws.add_sparkline(ledger, "CPU", _wave(24, 0.6, 0.25, 2.2, -0.01), stroke_color=Color.from_hex(0x38BDF8))
        ws.add_sparkline(ledger, "MEM", _wave(24, 8.2, 0.18, 0.7, 0.02), stroke_color=Color.from_hex(0x22C55E))
        ws.set_code(
            ledger,
            "sec: landlock+baseline | tcp(conn:5432)\n"
            "[00:02] quiesced after 250ms cooldown\n"
            "[00:03] cgroup.freeze = 1 (snap-024)",
        )

        ws.add_edge(ingress, auth, color=Color.from_hex(0xF59E0B), thickness=3.5)
        ws.add_edge(ingress, compute, color=Color.from_hex(0xF59E0B), thickness=3.5)
        ws.add_edge(auth, ledger, color=Color.from_hex(0x38BDF8), thickness=3.0)
        ws.add_edge(compute, ledger, color=Color.from_hex(0x38BDF8), thickness=3.0)

        views = (
            ("macro", Camera((0.0, 0.0), zoom=0.38), "dashboard_macro.png"),
            ("meso", Camera((0.0, 0.0), zoom=0.68), "dashboard_meso.png"),
            ("micro", Camera((-480.0, 0.0), zoom=1.35), "dashboard_micro.png"),
        )
        for label, cam, filename in views:
            with Scene(Color.from_hex(0x0B1020)) as scene:
                solve_us = ws.solve_and_emit(scene, cam)
                tier = ws.card_tier(ingress)
                file_path = out_path / filename
                renderer.save_png(file_path, scene, cam, width, height, time=1.2)
                results[label] = {
                    "path": file_path,
                    "tier": tier,
                    "solve_us": solve_us,
                }

    return results


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Render a multi-card Drape telemetry dashboard.")
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=REPO_ROOT / "outputs" / "py_examples",
        help="Output directory for generated PNGs.",
    )
    parser.add_argument(
        "--software",
        action="store_true",
        help="Force Mesa Lavapipe software Vulkan adapter.",
    )
    args = parser.parse_args(argv)

    res = render_dashboard(args.out_dir, software=args.software)
    for label, info in res.items():
        print(f"[{label}] tier={info['tier']} solve={info['solve_us']:.1f}us -> {info['path']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
