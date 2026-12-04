# SPEC-012: Live-Code Surface (Syntax Highlighting, Caret Navigation, Scrolling & Clipboard)

- **Status:** verified

## Problem & Scope

`WRK-009` proved live WGSL shader editing inside `Micro` cards, and `gesso-taut` renders live logs and inspect details inside `Micro` panes, but monochrome end-of-buffer-only text entry limits genuine authoring and log inspection. This spec upgrades `Micro` card `CodePane`s into a first-class spatial code & log surface inside Gesso's unified single-pass GPU pipeline:

1. **Zero-Dependency Token-Level Syntax Highlighter (`crates/gesso-layout/src/code.rs`)**:
   - `CodeLanguage` (`Auto`, `Wgsl`, `Json`, `Log`, `Plain`) automatically detects WGSL (when `live_shader_editor == true` or WGSL syntax is present), JSON, or structured Taut logs, and supports explicit override per card.
   - `tokenize_line(line, lang) -> Vec<StyledSpan>` produces deterministic, lossless token spans (`Keyword`, `Type`, `Function`, `Number`, `StringLit`, `Comment`, `Punctuation`, `JsonKey`, `LogTimestamp`, `LogError`, `LogWarn`, `LogOk`, `LogAccent`, `Plain`) whose concatenated text equals the exact input line byte-for-byte.
2. **Unicode-Safe Movable Caret, Click Placement & Clamped Vertical Scrolling (`crates/gesso-layout/src/code.rs`, `crates/gesso-layout/src/card.rs`)**:
   - `CodeCursor { line, col }` uses Unicode character indices (never panicking on multi-byte UTF-8) and defaults to end-of-buffer when unset (`Option<CodeCursor>`) so existing append-style APIs remain 100% backwards-compatible.
   - Full cursor navigation (`Left`/`Right` with line wrap, `Up`/`Down` with column clamping, `Home`/`End`, `PageUp`/`PageDown`), mid-line `edit_insert_char`/`edit_insert_str`/`edit_newline`/`edit_backspace`/`edit_delete`, and `place_cursor_at_world_point(world_pt)` aligned to `LiberationMono`'s measured glyph advance.
   - Clamped vertical scrolling (`code_scroll_line` strictly within `0..=max_scroll`) with automatic `ensure_cursor_visible()` on caret movement/typing and a visual scrollbar thumb when lines overflow the pane height.
3. **Single-Pass Code Pane Rendering (`crates/gesso-layout/src/card.rs`)**:
   - Renders a subtle line-number gutter, active-line highlight (when editing), per-token syntax-colored `LiberationMono` text, crisp vertical cyan caret bar, and proportional vertical scrollbar—all inside `GessoPipeline`'s single `wgpu::RenderPass` and clipped strictly to `drape-core`'s solved `code_pane_rect`.
4. **Interactive Editor Controls & Zero-Dep Clipboard (`crates/gesso-window/src/clipboard.rs`, `crates/gesso-window/src/lib.rs`)**:
   - Clicking an editable `Micro` `CodePane` places the caret at the clicked `(line, col)`.
   - Scrolling the mouse wheel over an overflowing `CodePane` (without `Ctrl`) scrolls lines vertically; non-overflowing panes or `Ctrl+Wheel` zoom the canvas normally.
   - `Clipboard` provides zero-dependency copy/paste (`Ctrl+C`, `Ctrl+Shift+C`, `Ctrl+V`, `Ctrl+X`) backed by an in-process buffer plus optional Wayland (`wl-copy`/`wl-paste`) / X11 (`xclip`/`xsel`) interop when available.

## Invariants & Worked Examples

All worked examples below become automated headless tests in `crates/gesso-layout` (and clipboard tests in `crates/gesso-window`).

### Example 1 — Lossless WGSL, JSON, and Log Syntax Tokenization

- **WGSL**: Tokenizing `"fn gesso_fragment(uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(0.5); } // hi"` classifies:
  - `"fn"`, `"return"` as `TokenKind::Keyword`
  - `"vec2"`, `"f32"`, `"vec4"` as `TokenKind::Type`
  - `"gesso_fragment"` as `TokenKind::Function`
  - `"0.5"` as `TokenKind::Number`
  - `"// hi"` as `TokenKind::Comment`
- **JSON**: Tokenizing `"  \"version\": 1, \"ok\": true, \"name\": \"taut\""` classifies `"\"version\""`, `"\"ok\""`, `"\"name\""` as `TokenKind::JsonKey`, `"1"` as `TokenKind::Number`, `"true"` as `TokenKind::Keyword`, and `"\"taut\""` as `TokenKind::StringLit`.
- **Log**: Tokenizing `"[00:02] ERROR pull_denied -> WARN retry OK"` classifies `"[00:02]"` as `TokenKind::LogTimestamp`, `"ERROR"` as `TokenKind::LogError`, `"WARN"` as `TokenKind::LogWarn`, and `"OK"` as `TokenKind::LogOk`.
- **Lossless invariant**: For every sample line across all languages, `spans.iter().map(|s| s.text.as_str()).collect::<String>() == line`.

### Example 2 — Mid-Buffer Cursor Navigation, Multi-Byte UTF-8 Editing & Click Placement

Given a `Micro` card (`440 x 400`) with 3 lines `["let a = 1;", "let b = 2;", "return a + b;"]`:
- `set_cursor(0, 4)` + `edit_insert_str("mut ")` -> line 0 becomes `"let mut a = 1;"`, cursor at `(0, 8)`.
- `move_cursor_end()` -> `(0, 14)`; `move_cursor_right()` wraps to `(1, 0)`; `move_cursor_left()` wraps back to `(0, 14)`.
- `move_cursor_down()` -> `(1, 10)` (clamped to line 1 length); `move_cursor_home()` -> `(1, 0)`; `edit_delete()` removes `'l'` -> `"et b = 2;"`.
- Inserting `"αβ"` (multi-byte UTF-8) then `move_cursor_left()` + `edit_insert_char('!')` produces `"α!β"` without byte-boundary panics.
- Clicking at `(code_pane_rect.x + gutter_w + 6.0 + 3.0 * char_adv, code_pane_rect.y + 7.0 + 1.5 * line_h)` places the cursor cleanly at `(1, 3)`.

### Example 3 — Clamped Vertical Scrolling & Caret Auto-Follow

Given a 25-line `Micro` card whose solved `code_pane_rect` displays `V` visible lines (`V < 25`):
- `scroll_code_by(1000)` clamps `code_scroll_line` strictly to `25 - V` (never past the final page).
- `scroll_code_by(-1000)` clamps `code_scroll_line` strictly to `0`.
- Moving the cursor via `move_cursor_down()` past `code_scroll_line + V - 1` advances `code_scroll_line` automatically so the caret remains inside `[code_scroll_line, code_scroll_line + V)`.

### Example 4 — Headless Golden Render of Syntax-Highlighted WGSL, JSON & Log Micro Cards

Render 3 side-by-side `Micro` cards at `1440 x 560` on both `AdapterPreference::Auto` (Intel Arc Vulkan) and `AdapterPreference::SoftwareFallback` (`llvmpipe`):
1. Live editable `wgsl::plasma` card with active caret mid-buffer and syntax-highlighted WGSL keywords/types/numbers/comments.
2. Scrollable 24-line `taut::logs` card scrolled to line 6 showing timestamp/error/warn/ok coloring and the right-edge scrollbar thumb.
3. JSON snapshot card showing cyan JSON keys, emerald strings, and amber numbers.
- Verify multiple distinct syntax hue classes (violet keywords, cyan types/keys, amber numbers, emerald strings/ok, coral errors) appear inside the rendered code panes on both backends, and visually inspect the dumped PNG.

## Blind Spots

- **No horizontal scrolling or soft-wrap inside `CodePane`**: Very long lines clip cleanly at the right edge of `code_pane_rect`; horizontal scrolling and text-selection ranges (click-drag highlight) are deferred beyond `WRK-014`.
- **OS clipboard bridge relies on standard Linux CLI tools (`wl-copy`/`wl-paste`/`xclip`/`xsel`) with in-process fallback**: On systems without those binaries installed, copy/paste works seamlessly within the Gesso window via the in-process clipboard buffer, though cross-application paste requires one of the standard Wayland/X11 clipboard utilities.
- **Keyword/heuristic tokenizer, not a full AST parser**: The WGSL/JSON/Log tokenizers are single-line lexical scanners (`O(n)` per visible line, zero allocations outside visible rows), so multi-line `/* ... */` block comments across lines are not tracked across scroll boundaries.
