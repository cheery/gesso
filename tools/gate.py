#!/usr/bin/env python3
"""Gesso sub-second mechanical repository & architecture gate.

Reads ONLY repository files (stdlib only, no network, no subprocesses).
Every structural and architectural rule is enforced here, and every gate
explicitly declares its own blind_spots (what the check CANNOT see).
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import re
import sys
import time
from typing import Callable


@dataclass(frozen=True)
class Gate:
    gate_id: str
    rule: str
    blind_spots: str
    check: Callable[[Path], list[str]]


KNOWN_EXTENSIONS = (
    ".md",
    ".py",
    ".rs",
    ".toml",
    ".wgsl",
    ".json",
    ".yaml",
    ".yml",
    ".sh",
    ".txt",
    ".lock",
    ".svg",
    ".png",
    ".drap",
)

KNOWN_TOP_DIRS = (
    "docs",
    "specs",
    "tools",
    "crates",
    "python",
    "tests",
    ".githooks",
)

IGNORED_DIRS = {
    ".git",
    ".venv",
    "target",
    "__pycache__",
    ".pytest_cache",
    ".ruff_cache",
    "outputs",
}

FORBIDDEN_WINDOWING_CRATES = (
    "winit",
    "glutin",
    "glfw",
    "sdl2",
    "tao",
    "eframe",
)


def _strip_comments_and_fences(text: str) -> str:
    """Remove HTML comments and fenced code blocks while preserving line numbers."""
    text = re.sub(r"<!--.*?-->", "", text, flags=re.DOTALL)
    out_lines: list[str] = []
    in_fence = False
    for line in text.splitlines():
        if line.lstrip().startswith("```"):
            in_fence = not in_fence
            out_lines.append("")
            continue
        out_lines.append("" if in_fence else line)
    return "\n".join(out_lines)


def _split_h2_sections(text: str) -> dict[str, str]:
    sections: dict[str, str] = {}
    current: str | None = None
    buf: list[str] = []
    for line in text.splitlines():
        m = re.match(r"^##\s+(.+?)\s*$", line)
        if m:
            if current is not None:
                sections[current] = "\n".join(buf)
            current = m.group(1)
            buf = []
        elif current is not None:
            buf.append(line)
    if current is not None:
        sections[current] = "\n".join(buf)
    return sections


def _split_h3_blocks(text: str) -> list[tuple[str, str]]:
    blocks: list[tuple[str, str]] = []
    current: str | None = None
    buf: list[str] = []
    for line in text.splitlines():
        m = re.match(r"^###\s+(.+?)\s*$", line)
        if m:
            if current is not None:
                blocks.append((current, "\n".join(buf)))
            current = m.group(1)
            buf = []
        elif current is not None:
            buf.append(line)
    if current is not None:
        blocks.append((current, "\n".join(buf)))
    return blocks


def _extract_field(block: str, labels: tuple[str, ...]) -> str | None:
    for label in labels:
        pattern = rf"^\s*-\s+\*\*{re.escape(label)}:\*\*\s*(.+?)\s*$"
        m = re.search(pattern, block, flags=re.MULTILINE)
        if m:
            return m.group(1).strip()
    return None


def _is_repo_path_token(token: str) -> bool:
    if not token or any(ch.isspace() for ch in token):
        return False
    if any(ch in token for ch in "*{}<>()=:$!|"):
        return False
    if token.startswith(("/", "-", "http://", "https://", "mailto:", "#", "../")):
        return False
    if token.endswith("/"):
        return True
    if any(token.endswith(ext) for ext in KNOWN_EXTENSIONS):
        return True
    if "/" in token:
        first = token.split("/", 1)[0]
        if first.startswith(".") or first in KNOWN_TOP_DIRS:
            return True
    return False


def _iter_repo_markdown_files(root: Path) -> list[Path]:
    md_files: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d not in IGNORED_DIRS)
        for fname in sorted(filenames):
            if fname.endswith(".md"):
                md_files.append(Path(dirpath) / fname)
    return md_files


def check_agents_map_budget(root: Path) -> list[str]:
    agents = root / "AGENTS.md"
    if not agents.is_file():
        return ["Missing AGENTS.md at repository root."]
    text = agents.read_text(encoding="utf-8")
    lines = text.splitlines()
    errors: list[str] = []
    if len(lines) > 80:
        errors.append(f"AGENTS.md has {len(lines)} lines (budget: <= 80 lines).")
    sections = _split_h2_sections(text)
    for required in ("Map", "Commands", "Architectural Invariants", "Traps"):
        if required not in sections or not sections[required].strip():
            errors.append(f"AGENTS.md missing non-empty '## {required}' section.")
    return errors


def check_path_references(root: Path) -> list[str]:
    errors: list[str] = []
    link_re = re.compile(r"\[[^\]]+\]\(([^)]+)\)")
    backtick_re = re.compile(r"`([^`\n]+)`")

    for md_path in _iter_repo_markdown_files(root):
        rel_md = md_path.relative_to(root)
        cleaned = _strip_comments_and_fences(md_path.read_text(encoding="utf-8"))

        for lineno, line in enumerate(cleaned.splitlines(), start=1):
            for match in link_re.finditer(line):
                raw_target = match.group(1).strip()
                if raw_target.startswith(("http://", "https://", "mailto:", "#")):
                    continue
                target_path = raw_target.split("#", 1)[0]
                if not target_path:
                    continue
                resolved = (md_path.parent / target_path).resolve()
                if not resolved.exists():
                    errors.append(
                        f"{rel_md}:{lineno}: broken markdown link target '{raw_target}'"
                    )

            for match in backtick_re.finditer(line):
                token = match.group(1).strip()
                if not _is_repo_path_token(token):
                    continue
                candidate = root / token.rstrip("/")
                if not candidate.exists():
                    errors.append(
                        f"{rel_md}:{lineno}: referenced path `{token}` does not exist"
                    )
    return errors


def check_work_queue_schema(root: Path) -> list[str]:
    work = root / "WORK.md"
    if not work.is_file():
        return ["Missing WORK.md at repository root."]
    text = _strip_comments_and_fences(work.read_text(encoding="utf-8"))
    sections = _split_h2_sections(text)
    errors: list[str] = []

    for required in ("Now", "Next", "Done"):
        if required not in sections:
            errors.append(f"WORK.md missing '## {required}' section.")
    if errors:
        return errors

    now_cards = _split_h3_blocks(sections["Now"])
    if len(now_cards) > 1:
        errors.append(
            f"WORK.md '## Now' has {len(now_cards)} cards (maximum allowed: 1)."
        )

    seen_ids: set[str] = set()
    for sec_name in ("Now", "Next", "Done"):
        for heading, body in _split_h3_blocks(sections[sec_name]):
            m = re.match(r"^(WRK-\d{3})\s+—\s+\S+", heading)
            if not m:
                errors.append(
                    f"WORK.md ({sec_name}): invalid card heading '### {heading}' "
                    "(expected '### WRK-NNN — Title')."
                )
                continue
            card_id = m.group(1)
            if card_id in seen_ids:
                errors.append(f"WORK.md: duplicate card ID '{card_id}'.")
            seen_ids.add(card_id)

            if sec_name in ("Now", "Next"):
                for req_field in ("Because", "Postcondition", "Spec"):
                    if not _extract_field(body, (req_field,)):
                        errors.append(
                            f"WORK.md ({card_id}): missing non-empty '- **{req_field}:**' field."
                        )
            else:
                if not _extract_field(body, ("Result", "Postcondition")):
                    errors.append(
                        f"WORK.md ({card_id}): completed card missing '- **Result:**' or '- **Postcondition:**'."
                    )
    return errors


def check_defect_ledger_schema(root: Path) -> list[str]:
    fixme = root / "FIXME.md"
    if not fixme.is_file():
        return ["Missing FIXME.md at repository root."]
    text = _strip_comments_and_fences(fixme.read_text(encoding="utf-8"))
    errors: list[str] = []
    seen_ids: set[str] = set()

    for heading, body in _split_h3_blocks(text):
        m = re.match(r"^(BUG-\d{3})\s+—\s+\S+", heading)
        if not m:
            errors.append(
                f"FIXME.md: invalid bug heading '### {heading}' "
                "(expected '### BUG-NNN — Title')."
            )
            continue
        bug_id = m.group(1)
        if bug_id in seen_ids:
            errors.append(f"FIXME.md: duplicate bug ID '{bug_id}'.")
        seen_ids.add(bug_id)

        status = _extract_field(body, ("Status",))
        if status not in ("open", "fixed", "wontfix"):
            errors.append(
                f"FIXME.md ({bug_id}): invalid or missing '- **Status:**' "
                f"(got {status!r}; expected open|fixed|wontfix)."
            )
        if not _extract_field(body, ("Symptom",)):
            errors.append(
                f"FIXME.md ({bug_id}): missing non-empty '- **Symptom:**' field."
            )
        if status == "fixed":
            rc = _extract_field(body, ("Root cause",))
            ver = _extract_field(body, ("Verification",))
            if not rc or rc.upper().startswith("TBD"):
                errors.append(
                    f"FIXME.md ({bug_id}): fixed bug requires concrete '- **Root cause:**' (not TBD)."
                )
            if not ver or ver.upper().startswith("TBD"):
                errors.append(
                    f"FIXME.md ({bug_id}): fixed bug requires concrete '- **Verification:**' (not TBD)."
                )
    return errors


def check_journal_kaizen_schema(root: Path) -> list[str]:
    journal = root / "JOURNAL.md"
    if not journal.is_file():
        return ["Missing JOURNAL.md at repository root."]
    text = _strip_comments_and_fences(journal.read_text(encoding="utf-8"))
    sections = _split_h2_sections(text)
    errors: list[str] = []

    session_sections = [
        (title, body)
        for title, body in sections.items()
        if re.match(r"^\d{4}-\d{2}-\d{2}\s+—\s+\S+", title)
    ]
    if not session_sections:
        return ["JOURNAL.md must contain at least one '## YYYY-MM-DD — Title' entry."]

    seen_decs: set[str] = set()
    dec_re = re.compile(r"^\s*-\s+\*\*(DEC-\d{3})\s+—\s+(.+?)\*\*\s*$")

    for title, body in session_sections:
        lines = body.splitlines()
        for idx, line in enumerate(lines):
            dm = dec_re.match(line)
            if dm:
                dec_id = dm.group(1)
                if dec_id in seen_decs:
                    errors.append(f"JOURNAL.md: duplicate decision ID '{dec_id}'.")
                seen_decs.add(dec_id)
                next_window = "\n".join(lines[idx + 1 : idx + 6])
                if not _extract_field(next_window, ("Why",)):
                    errors.append(
                        f"JOURNAL.md ({dec_id}): missing indented '- **Why:**' explanation."
                    )
                if not _extract_field(next_window, ("Rejected",)):
                    errors.append(
                        f"JOURNAL.md ({dec_id}): missing indented '- **Rejected:**' alternatives."
                    )

        for field in ("Learned", "Mistakes & mechanism", "Next"):
            if not _extract_field(body, (field,)):
                errors.append(
                    f"JOURNAL.md ('{title}'): missing non-empty '- **{field}:**' Kaizen answer."
                )
    return errors


def check_spec_contract_schema(root: Path) -> list[str]:
    specs_dir = root / "specs"
    if not specs_dir.is_dir():
        return ["Missing 'specs/' directory."]
    spec_files = sorted(specs_dir.glob("*.md"))
    if not spec_files:
        return ["'specs/' must contain at least one numbered spec file (NNN-slug.md)."]

    errors: list[str] = []
    valid_statuses = {"draft", "active", "verified", "rejected", "superseded"}
    required_sections = (
        "Problem & Scope",
        "Invariants & Worked Examples",
        "Blind Spots",
    )

    for spec in spec_files:
        if not re.match(r"^\d{3}-[a-z0-9-]+\.md$", spec.name):
            errors.append(
                f"specs/{spec.name}: filename must match 'NNN-kebab-slug.md'."
            )
        text = _strip_comments_and_fences(spec.read_text(encoding="utf-8"))
        status = _extract_field(text, ("Status",))
        if status not in valid_statuses:
            errors.append(
                f"specs/{spec.name}: invalid or missing '- **Status:**' "
                f"(got {status!r}; expected one of {sorted(valid_statuses)})."
            )
        sections = _split_h2_sections(text)
        for req in required_sections:
            if req not in sections or not sections[req].strip():
                errors.append(
                    f"specs/{spec.name}: missing non-empty '## {req}' section."
                )
    return errors


def check_headless_boundary(root: Path) -> list[str]:
    core_dir = root / "crates" / "gesso-core"
    if not core_dir.exists():
        return []

    errors: list[str] = []
    forbidden_pat = "|".join(re.escape(c) for c in FORBIDDEN_WINDOWING_CRATES)
    dep_re = re.compile(rf"^\s*({forbidden_pat})\s*=", flags=re.MULTILINE)
    rust_import_re = re.compile(
        rf"^\s*(?:pub\s+)?(?:use|extern\s+crate)\s+(?:::)?({forbidden_pat})\b",
        flags=re.MULTILINE,
    )

    manifest = core_dir / "Cargo.toml"
    if manifest.is_file():
        m_text = manifest.read_text(encoding="utf-8")
        for match in dep_re.finditer(m_text):
            errors.append(
                f"crates/gesso-core/Cargo.toml: forbidden windowing dependency '{match.group(1)}' "
                "(gesso-core must remain headless)."
            )

    src_dir = core_dir / "src"
    if src_dir.is_dir():
        for rs_path in sorted(src_dir.rglob("*.rs")):
            rs_text = rs_path.read_text(encoding="utf-8")
            rel = rs_path.relative_to(root)
            for match in rust_import_re.finditer(rs_text):
                errors.append(
                    f"{rel}: forbidden windowing import '{match.group(1)}' "
                    "(gesso-core must remain headless)."
                )
    return errors


def check_gate_self_honesty(root: Path) -> list[str]:
    errors: list[str] = []
    if (root / "origin.md").exists():
        errors.append(
            "Stranded 'origin.md' found at repo root; archive under docs/ or remove it."
        )
    gates_doc = root / "docs" / "gates.md"
    if not gates_doc.is_file():
        return errors + ["Missing 'docs/gates.md'."]

    gates_doc_text = gates_doc.read_text(encoding="utf-8")
    documented_ids = set(
        re.findall(r"^\|\s*`([a-z0-9_]+)`\s*\|", gates_doc_text, flags=re.MULTILINE)
    )
    registered_ids = {g.gate_id for g in GATES}

    for gate in GATES:
        if len(gate.blind_spots.strip()) < 20:
            errors.append(
                f"Gate '{gate.gate_id}' must declare a non-trivial 'blind_spots' description."
            )
        if gate.gate_id not in documented_ids:
            errors.append(
                f"Gate '{gate.gate_id}' is not documented in docs/gates.md table."
            )

    for doc_id in sorted(documented_ids - registered_ids):
        errors.append(
            f"docs/gates.md lists unknown/retired gate '{doc_id}' not registered in tools/gate.py."
        )
    return errors


GATES: tuple[Gate, ...] = (
    Gate(
        gate_id="agents_map_budget",
        rule="AGENTS.md exists, stays <= 80 lines, and has Map, Commands, Architectural Invariants, and Traps.",
        blind_spots=(
            "Cannot verify that listed commands still succeed, that invariants are obeyed in code, "
            "or that obsolete traps were pruned and painful new traps recorded."
        ),
        check=check_agents_map_budget,
    ),
    Gate(
        gate_id="path_references",
        rule="Every repo-relative path in markdown links or backticks (outside fenced code blocks) exists.",
        blind_spots=(
            "Cannot detect semantic drift when a file exists but contradicts prose; ignores paths "
            "inside fenced blocks or unquoted prose; does not detect orphaned unreferenced files."
        ),
        check=check_path_references,
    ),
    Gate(
        gate_id="work_queue_schema",
        rule="WORK.md enforces <= 1 card in Now and unique WRK-NNN cards with Because, Postcondition, and Spec.",
        blind_spots=(
            "Cannot judge whether Because is worthwhile, whether Postcondition was truly verified "
            "before completion, or whether a single card bundles unrelated tasks."
        ),
        check=check_work_queue_schema,
    ),
    Gate(
        gate_id="defect_ledger_schema",
        rule="FIXME.md enforces unique BUG-NNN IDs, valid Status, Symptom, and concrete Root cause + Verification when fixed.",
        blind_spots=(
            "Cannot catch bugs fixed silently without logging, nor execute cited verification "
            "tests to prove they reproduce and prevent regressions."
        ),
        check=check_defect_ledger_schema,
    ),
    Gate(
        gate_id="journal_kaizen_schema",
        rule="JOURNAL.md enforces dated session entries, unique DEC-NNN with Why + Rejected, and 3-question Kaizen.",
        blind_spots=(
            "Cannot distinguish honest engineering reflection from boilerplate platitudes, or "
            "confirm that a proposed mechanism was actually turned into code, tests, or gates."
        ),
        check=check_journal_kaizen_schema,
    ),
    Gate(
        gate_id="spec_contract_schema",
        rule="Every specs/NNN-*.md file declares Status plus Problem & Scope, Invariants & Worked Examples, and Blind Spots.",
        blind_spots=(
            "Cannot prove math or GPU architecture soundness, verify worked examples became "
            "automated tests, or detect non-trivial code written without a preceding spec."
        ),
        check=check_spec_contract_schema,
    ),
    Gate(
        gate_id="headless_boundary",
        rule="crates/gesso-core (when present) must never depend on or import windowing crates (winit, glutin, glfw, sdl2, tao, eframe).",
        blind_spots=(
            "Cannot detect windowing dependencies pulled transitively by another crate, nor catch "
            "runtime GPU/Wayland assumptions that fail under headless Lavapipe execution."
        ),
        check=check_headless_boundary,
    ),
    Gate(
        gate_id="gate_self_honesty",
        rule="No stranded root origin.md; every gate declares blind_spots and stays in bidirectional sync with docs/gates.md.",
        blind_spots=(
            "Cannot verify prose is idiomatic English, nor guarantee that any gate's declared "
            "blind spots list is exhaustive."
        ),
        check=check_gate_self_honesty,
    ),
)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Gesso sub-second repository & architecture gate."
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="Repository root directory (defaults to parent of tools/).",
    )
    parser.add_argument(
        "--explain",
        action="store_true",
        help="Print every registered gate alongside its declared blind spots and exit.",
    )
    args = parser.parse_args(argv)

    if args.explain:
        for gate in GATES:
            print(f"[{gate.gate_id}]")
            print(f"  Rule:        {gate.rule}")
            print(f"  Blind spots: {gate.blind_spots}")
        return 0

    t0 = time.perf_counter()
    root = args.root.resolve()
    failures: list[tuple[str, str]] = []

    for gate in GATES:
        for err in gate.check(root):
            failures.append((gate.gate_id, err))

    elapsed_ms = (time.perf_counter() - t0) * 1000.0

    if failures:
        print(
            f"GATE FAILED ({len(failures)} issue(s), {elapsed_ms:.1f} ms):",
            file=sys.stderr,
        )
        for gate_id, err in failures:
            print(f"  [{gate_id}] {err}", file=sys.stderr)
        return 1

    print(f"GATE OK ({len(GATES)} gates passed in {elapsed_ms:.1f} ms)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
