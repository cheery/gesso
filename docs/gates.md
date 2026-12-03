# Mechanical Gates & Blind Spots

> Core rule: no memory-only rule survives across sessions. Every structural or architectural rule has a `< 1s` mechanical gate in `tools/gate.py` that reads **only** repository files (no network, no subprocesses), and every gate explicitly states what it **cannot see**.

Run manually at any time:

```bash
python3 tools/gate.py
python3 tools/gate.py --explain
```

Run automatically on every `git commit` via `.githooks/pre-commit` (wired with `git config core.hooksPath .githooks`).

## Registered Gates

| Gate ID | Enforced Rule | Blind Spots (What It Cannot See) |
| --- | --- | --- |
| `agents_map_budget` | `AGENTS.md` exists, stays `<= 80` lines, and contains non-empty `## Map`, `## Commands`, `## Architectural Invariants`, and `## Traps`. | Cannot verify that listed commands still succeed, that invariants are obeyed in code, or that obsolete traps were pruned and new ones recorded. |
| `path_references` | Every repo-relative path referenced in markdown links or backticks (outside fenced code blocks) resolves to an existing file or directory in the repo. | Cannot detect semantic drift when a file exists but contradicts the prose; ignores paths inside fenced code blocks or plain unquoted text; does not flag orphaned unreferenced files. |
| `work_queue_schema` | `WORK.md` has `## Now`, `## Next`, `## Done`; `## Now` holds at most 1 `WRK-NNN` card; all `WRK-NNN` IDs are unique; `Now`/`Next` cards have non-empty `Because:`, `Postcondition:`, and `Spec:` fields; `Done` cards have `Result:` or `Postcondition:`. | Cannot judge whether `Because:` is worthwhile, whether `Postcondition:` was actually verified before moving a card to `Done`, or whether a single card bundles unrelated work. |
| `defect_ledger_schema` | `FIXME.md` assigns unique `BUG-NNN` IDs with `Status:` in `{open, fixed, wontfix}` and non-empty `Symptom:`; `fixed` entries require non-empty, non-TBD `Root cause:` and `Verification:` fields. | Cannot catch bugs fixed silently without being logged, nor execute the cited regression test to prove it reproduces and prevents recurrence. |
| `journal_kaizen_schema` | `JOURNAL.md` has at least one dated session heading (`## YYYY-MM-DD — ...`), unique `DEC-NNN` decisions (each with `Why:` and `Rejected:`), and non-empty `Learned:`, `Mistakes & mechanism:`, and `Next:` Kaizen answers. | Cannot distinguish honest engineering reflection from boilerplate, or verify that a proposed mechanism was actually implemented in code, tests, or gates. |
| `spec_contract_schema` | Every `specs/NNN-*.md` file declares `Status:` in `{draft, active, verified, rejected, superseded}` and includes non-empty `## Problem & Scope`, `## Invariants & Worked Examples`, and `## Blind Spots`. | Cannot prove the math or GPU design is sound, verify that worked examples became automated tests, or catch non-trivial code written without a preceding spec. |
| `headless_boundary` | Scans the core renderer crate directory (when present) and rejects any manifest dependency or Rust `use`/`extern crate` import of windowing/event-loop crates (`winit`, `glutin`, `glfw`, `sdl2`, `tao`, `eframe`). | Cannot detect windowing dependencies pulled transitively by another crate, nor catch runtime assumptions (like requiring a Wayland surface or hardware-only Vulkan feature) that break headless Lavapipe execution. |
| `gate_self_honesty` | No stranded root "origin.md"; every registered gate declares a non-trivial `blind_spots` string (`>= 20` chars); every gate ID in `tools/gate.py` is documented in `docs/gates.md` (and vice versa). | Cannot verify prose is idiomatic English, nor guarantee that a gate's declared blind spots are complete. |

## Adding or Retiring a Gate

- When a mistake recurs or costs real time, add it to `AGENTS.md` (`## Traps`). If it is checkable from repository files alone in `< 1s`, add a gate to `tools/gate.py` and document it in the table above.
- Keep `tools/gate.py` strictly Python-stdlib-only and read-only so pre-commit stays instant (`< 100 ms`) and deterministic.
