//! Syntax-highlighted live code & log surface for `Micro` canvas cards (`SPEC-012`).
//!
//! Provides zero-dependency, lossless single-line lexical tokenizers for WGSL, JSON,
//! and structured Taut logs, Unicode-safe cursor math, exact `LiberationMono` click-to-caret
//! mapping, clamped vertical scrolling, and single-pass GPU rendering.

use std::sync::OnceLock;

use gesso_core::{Color, FontFamily, Scene, TextEngine, WorldRect};

pub const CODE_FONT_SIZE: f64 = 11.5;
pub const CODE_LINE_HEIGHT: f64 = 15.0;
pub const CODE_PAD_TOP: f64 = 7.0;
pub const CODE_PAD_BOTTOM: f64 = 7.0;
pub const CODE_TEXT_LEFT_GAP: f64 = 6.0;
pub const CODE_SCROLLBAR_W: f64 = 5.0;

/// Cached fixed-pitch character advance of bundled `LiberationMono-Regular.ttf` at `CODE_FONT_SIZE`.
pub fn mono_char_advance() -> f64 {
    static ADV: OnceLock<f64> = OnceLock::new();
    *ADV.get_or_init(|| {
        let te = TextEngine::new();
        let [w, _] = te.measure_text("MMMMMMMMMM", FontFamily::Mono, CODE_FONT_SIZE, None);
        if w > 1.0 { w / 10.0 } else { 6.9 }
    })
}

/// Width of the line-number gutter in world units for a buffer of `line_count` lines.
pub fn gutter_width(line_count: usize) -> f64 {
    let digits = line_count.max(1).to_string().len().max(2);
    (digits as f64) * mono_char_advance() + 12.0
}

/// Number of complete lines visible inside `pane_rect`.
pub fn visible_line_count(pane_rect: WorldRect) -> usize {
    let usable_h = (pane_rect.h - CODE_PAD_TOP - CODE_PAD_BOTTOM).max(CODE_LINE_HEIGHT);
    (usable_h / CODE_LINE_HEIGHT).floor().max(1.0) as usize
}

/// Maximum valid top scroll line index so the final page stays filled cleanly.
pub fn max_scroll_line(line_count: usize, pane_rect: Option<WorldRect>) -> usize {
    match pane_rect {
        Some(r) => line_count.saturating_sub(visible_line_count(r)),
        None => line_count.saturating_sub(1),
    }
}

/// Language mode for `Micro` card `CodePane` syntax highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodeLanguage {
    #[default]
    Auto,
    Wgsl,
    Json,
    Log,
    Plain,
}

impl CodeLanguage {
    /// Resolve `Auto` to a concrete language from card metadata and buffer content.
    pub fn resolve(self, live_shader_editor: bool, lines: &[String]) -> Self {
        if self != Self::Auto {
            return self;
        }
        if live_shader_editor {
            return Self::Wgsl;
        }
        let mut first_non_empty = "";
        let mut has_wgsl = false;
        let mut has_json_kv = false;
        let mut has_log = false;
        for line in lines.iter().take(12) {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if first_non_empty.is_empty() {
                first_non_empty = t;
            }
            if t.contains("fn gesso_fragment")
                || t.contains("-> vec4")
                || t.contains("vec2<")
                || t.contains("vec3<")
                || t.contains("vec4<")
                || t.starts_with("fn ")
            {
                has_wgsl = true;
            }
            if t.contains("\":") || t.contains("\" :") {
                has_json_kv = true;
            }
            if (t.starts_with('[') && t.contains(']'))
                || t.contains("ERROR")
                || t.contains("WARN")
                || t.contains("INFO")
                || t.contains("->")
                || t.contains("pull_")
                || t.contains("react(")
                || t.contains("===")
                || t.contains("pid ")
            {
                has_log = true;
            }
        }
        if has_wgsl {
            Self::Wgsl
        } else if (first_non_empty.starts_with('{') || first_non_empty.starts_with('['))
            && has_json_kv
        {
            Self::Json
        } else if has_log {
            Self::Log
        } else {
            Self::Plain
        }
    }
}

/// Syntax highlight token category mapped to high-contrast dark-slate colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    Function,
    Number,
    StringLit,
    Comment,
    Punctuation,
    JsonKey,
    LogTimestamp,
    LogError,
    LogWarn,
    LogOk,
    LogAccent,
}

impl TokenKind {
    pub fn color(self) -> Color {
        match self {
            Self::Plain => Color::from_hex(0xCBD5E1),
            Self::Keyword => Color::from_hex(0xC084FC),
            Self::Type => Color::from_hex(0x38BDF8),
            Self::Function => Color::from_hex(0x60A5FA),
            Self::Number => Color::from_hex(0xF59E0B),
            Self::StringLit => Color::from_hex(0x4ADE80),
            Self::Comment => Color::from_hex(0x64748B),
            Self::Punctuation => Color::from_hex(0x94A3B8),
            Self::JsonKey => Color::from_hex(0x38BDF8),
            Self::LogTimestamp => Color::from_hex(0x64748B),
            Self::LogError => Color::from_hex(0xF87171),
            Self::LogWarn => Color::from_hex(0xFBBF24),
            Self::LogOk => Color::from_hex(0x34D399),
            Self::LogAccent => Color::from_hex(0x93C5FD),
        }
    }
}

/// A lossless highlighted text slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledSpan {
    pub text: String,
    pub kind: TokenKind,
}

/// Unicode character-indexed caret position inside `CanvasCard::code_lines`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct CodeCursor {
    pub line: usize,
    pub col: usize,
}

/// Inclusive-start / exclusive-end Unicode character selection inside `CanvasCard::code_lines`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeSelection {
    pub anchor: CodeCursor,
    pub head: CodeCursor,
}

impl CodeSelection {
    /// Return `(start, end)` ordered so `start <= end`.
    #[inline]
    pub fn ordered(self) -> (CodeCursor, CodeCursor) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// Return the selected `[col_start, col_end)` range on `line_idx`, or `None` if not covered.
    pub fn line_col_span(self, line_idx: usize, line_char_len: usize) -> Option<(usize, usize)> {
        if self.is_empty() {
            return None;
        }
        let (start, end) = self.ordered();
        if line_idx < start.line || line_idx > end.line {
            return None;
        }
        let c0 = if line_idx == start.line {
            start.col.min(line_char_len)
        } else {
            0
        };
        let c1 = if line_idx == end.line {
            end.col.min(line_char_len)
        } else {
            line_char_len
        };
        Some((c0, c1))
    }
}

/// Maximum number of snapshots kept in `CodeHistory` undo/redo stacks.
pub const MAX_UNDO_STEPS: usize = 128;

/// Immutable editor buffer + caret + selection snapshot for undo/redo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSnapshot {
    pub lines: Vec<String>,
    pub cursor: CodeCursor,
    pub selection_anchor: Option<CodeCursor>,
}

/// Bounded undo/redo stack for a `CanvasCard`'s live code buffer (`SPEC-017`).
#[derive(Debug, Clone, Default)]
pub struct CodeHistory {
    undo: Vec<CodeSnapshot>,
    redo: Vec<CodeSnapshot>,
}

impl CodeHistory {
    pub fn push_undo(&mut self, snap: CodeSnapshot) {
        if self.undo.last().is_some_and(|prev| prev == &snap) {
            return;
        }
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.remove(0);
        }
        self.undo.push(snap);
        self.redo.clear();
    }

    pub fn undo(&mut self, current: CodeSnapshot) -> Option<CodeSnapshot> {
        let prev = self.undo.pop()?;
        if self.redo.len() >= MAX_UNDO_STEPS {
            self.redo.remove(0);
        }
        self.redo.push(current);
        Some(prev)
    }

    pub fn redo(&mut self, current: CodeSnapshot) -> Option<CodeSnapshot> {
        let next = self.redo.pop()?;
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.remove(0);
        }
        self.undo.push(current);
        Some(next)
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }
}

/// Map a world-space click point inside `pane_rect` to the nearest valid `(line, col)` caret.
pub fn cursor_from_world_point(
    pane_rect: WorldRect,
    world_pt: [f64; 2],
    lines: &[String],
    scroll_line: usize,
) -> CodeCursor {
    if lines.is_empty() {
        return CodeCursor::default();
    }
    let rel_y = (world_pt[1] - (pane_rect.y + CODE_PAD_TOP)).max(0.0);
    let row_off = (rel_y / CODE_LINE_HEIGHT).floor() as usize;
    let line = (scroll_line + row_off).min(lines.len() - 1);

    let text_x = pane_rect.x + gutter_width(lines.len()) + CODE_TEXT_LEFT_GAP;
    let rel_x = (world_pt[0] - text_x).max(0.0);
    let adv = mono_char_advance();
    let max_col = lines[line].chars().count();
    let col = ((rel_x / adv).round() as usize).min(max_col);
    CodeCursor { line, col }
}

/// Convert a Unicode character index `col` on `line` into a safe UTF-8 byte offset.
pub fn char_to_byte_idx(line: &str, col: usize) -> usize {
    line.char_indices()
        .nth(col)
        .map(|(b, _)| b)
        .unwrap_or(line.len())
}

/// Tokenize a single line into lossless `StyledSpan`s (`concat(spans) == line`).
pub fn tokenize_line(line: &str, lang: CodeLanguage) -> Vec<StyledSpan> {
    if line.is_empty() {
        return Vec::new();
    }
    match lang {
        CodeLanguage::Wgsl => tokenize_wgsl(line),
        CodeLanguage::Json => tokenize_json(line),
        CodeLanguage::Log => tokenize_log(line),
        CodeLanguage::Plain | CodeLanguage::Auto => vec![StyledSpan {
            text: line.to_string(),
            kind: TokenKind::Plain,
        }],
    }
}

fn push_span(out: &mut Vec<StyledSpan>, text: &str, kind: TokenKind) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.kind == kind {
            last.text.push_str(text);
            return;
        }
    }
    out.push(StyledSpan {
        text: text.to_string(),
        kind,
    });
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_ident_cont(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn tokenize_wgsl(line: &str) -> Vec<StyledSpan> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let rest = &line[i..];
        let ch = rest.chars().next().unwrap();

        // Line comment `// ...`
        if rest.starts_with("//") {
            push_span(&mut out, rest, TokenKind::Comment);
            break;
        }

        // Whitespace
        if ch.is_whitespace() {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if c.is_whitespace() {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut out, &line[start..i], TokenKind::Plain);
            continue;
        }

        // String literal
        if ch == '"' {
            let start = i;
            i += 1;
            let mut esc = false;
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                i += c.len_utf8();
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    break;
                }
            }
            push_span(&mut out, &line[start..i], TokenKind::StringLit);
            continue;
        }

        // Number literal (int, float, hex, optional WGSL suffix f/u/i/h)
        if ch.is_ascii_digit()
            || (ch == '.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let start = i;
            if rest.starts_with("0x") || rest.starts_with("0X") {
                i += 2;
                while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                    let save = i;
                    i += 1;
                    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i].is_ascii_digit() {
                        while i < bytes.len() && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                    } else {
                        i = save;
                    }
                }
            }
            if i < bytes.len() && matches!(bytes[i], b'f' | b'u' | b'i' | b'h') {
                i += 1;
            }
            push_span(&mut out, &line[start..i], TokenKind::Number);
            continue;
        }

        // Identifier / keyword / type / function call
        if is_ident_start(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if is_ident_cont(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[start..i];
            let next_non_ws = line[i..].chars().find(|c| !c.is_whitespace());
            let kind = if matches!(
                word,
                "fn" | "let"
                    | "var"
                    | "const"
                    | "return"
                    | "if"
                    | "else"
                    | "for"
                    | "while"
                    | "loop"
                    | "break"
                    | "continue"
                    | "switch"
                    | "case"
                    | "default"
                    | "struct"
                    | "override"
                    | "alias"
                    | "discard"
                    | "true"
                    | "false"
            ) {
                TokenKind::Keyword
            } else if matches!(
                word,
                "f32"
                    | "f16"
                    | "u32"
                    | "i32"
                    | "bool"
                    | "vec2"
                    | "vec3"
                    | "vec4"
                    | "vec2f"
                    | "vec3f"
                    | "vec4f"
                    | "mat2x2"
                    | "mat3x3"
                    | "mat4x4"
                    | "GessoUniforms"
            ) {
                TokenKind::Type
            } else if next_non_ws == Some('(')
                || matches!(
                    word,
                    "sin"
                        | "cos"
                        | "tan"
                        | "mix"
                        | "clamp"
                        | "length"
                        | "dot"
                        | "cross"
                        | "normalize"
                        | "smoothstep"
                        | "step"
                        | "fract"
                        | "floor"
                        | "ceil"
                        | "abs"
                        | "sqrt"
                        | "pow"
                        | "exp"
                        | "log"
                        | "min"
                        | "max"
                        | "select"
                )
            {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            push_span(&mut out, word, kind);
            continue;
        }

        // Attribute `@vertex`, `@fragment`, `@location`
        if ch == '@' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if is_ident_cont(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut out, &line[start..i], TokenKind::Keyword);
            continue;
        }

        // Punctuation / operator
        let start = i;
        i += ch.len_utf8();
        push_span(&mut out, &line[start..i], TokenKind::Punctuation);
    }

    out
}

fn tokenize_json(line: &str) -> Vec<StyledSpan> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let rest = &line[i..];
        let ch = rest.chars().next().unwrap();

        if ch.is_whitespace() {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if c.is_whitespace() {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut out, &line[start..i], TokenKind::Plain);
            continue;
        }

        if ch == '"' {
            let start = i;
            i += 1;
            let mut esc = false;
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                i += c.len_utf8();
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    break;
                }
            }
            let is_key = line[i..].chars().find(|c| !c.is_whitespace()) == Some(':');
            push_span(
                &mut out,
                &line[start..i],
                if is_key {
                    TokenKind::JsonKey
                } else {
                    TokenKind::StringLit
                },
            );
            continue;
        }

        if ch.is_ascii_digit()
            || (ch == '-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let start = i;
            if ch == '-' {
                i += 1;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                i += 1;
                if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                    i += 1;
                }
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            push_span(&mut out, &line[start..i], TokenKind::Number);
            continue;
        }

        if is_ident_start(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if is_ident_cont(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[start..i];
            let kind = if matches!(word, "true" | "false" | "null") {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            };
            push_span(&mut out, word, kind);
            continue;
        }

        let start = i;
        i += ch.len_utf8();
        push_span(&mut out, &line[start..i], TokenKind::Punctuation);
    }

    out
}

fn tokenize_log(line: &str) -> Vec<StyledSpan> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;

    // Section header like `=== INSPECT: source ===`
    let trimmed = line.trim();
    if trimmed.starts_with("===") && trimmed.ends_with("===") {
        push_span(&mut out, line, TokenKind::Type);
        return out;
    }

    while i < bytes.len() {
        let rest = &line[i..];
        let ch = rest.chars().next().unwrap();

        if ch.is_whitespace() {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if c.is_whitespace() {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut out, &line[start..i], TokenKind::Plain);
            continue;
        }

        // Bracketed tag or timestamp `[00:01]`, `[HIGH]`, `[WARN]`
        if ch == '[' {
            if let Some(rel_end) = rest.find(']') {
                let seg = &rest[..=rel_end];
                let upper = seg.to_ascii_uppercase();
                let kind = if upper.contains("ERR")
                    || upper.contains("HIGH")
                    || upper.contains("FATAL")
                    || upper.contains("FAULT")
                {
                    TokenKind::LogError
                } else if upper.contains("WARN") {
                    TokenKind::LogWarn
                } else if upper.contains("OK") || upper.contains("INFO") {
                    TokenKind::LogOk
                } else {
                    TokenKind::LogTimestamp
                };
                push_span(&mut out, seg, kind);
                i += seg.len();
                continue;
            }
        }

        // Arrow `->`
        if rest.starts_with("->") {
            push_span(&mut out, "->", TokenKind::LogAccent);
            i += 2;
            continue;
        }

        // Quoted string inside log
        if ch == '"' {
            let start = i;
            i += 1;
            let mut esc = false;
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                i += c.len_utf8();
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    break;
                }
            }
            push_span(&mut out, &line[start..i], TokenKind::StringLit);
            continue;
        }

        // Hash sequence ID `#18`
        if ch == '#' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            push_span(&mut out, &line[start..i], TokenKind::Number);
            continue;
        }

        // Numeric literal
        if ch.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'.' | b':' | b'-'))
            {
                i += 1;
            }
            let tok = &line[start..i];
            let kind = if tok.contains(':') {
                TokenKind::LogTimestamp
            } else {
                TokenKind::Number
            };
            push_span(&mut out, tok, kind);
            continue;
        }

        // Word token
        if is_ident_start(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if is_ident_cont(c) || c == '-' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[start..i];
            let upper = word.to_ascii_uppercase();
            let kind = if matches!(
                upper.as_str(),
                "ERROR"
                    | "ERR"
                    | "FATAL"
                    | "FAULT"
                    | "ANDON"
                    | "DENIED"
                    | "FAILED"
                    | "FAIL"
                    | "HIGH"
                    | "REJECTED"
            ) {
                TokenKind::LogError
            } else if matches!(
                upper.as_str(),
                "WARN" | "WARNING" | "FROZEN" | "PENDING" | "RETRY" | "STALE"
            ) {
                TokenKind::LogWarn
            } else if matches!(
                upper.as_str(),
                "OK" | "RUNNING" | "GRANTED" | "COMMITTED" | "PASSED" | "SAVED" | "VERIFIED"
            ) {
                TokenKind::LogOk
            } else if line[i..].starts_with(':') || line[i..].starts_with('=') {
                TokenKind::LogAccent
            } else {
                TokenKind::Plain
            };
            push_span(&mut out, word, kind);
            continue;
        }

        let start = i;
        i += ch.len_utf8();
        push_span(&mut out, &line[start..i], TokenKind::Punctuation);
    }

    out
}

/// Emit a syntax-highlighted, scrollable, caret-aware `Micro` code pane into `scene`.
#[allow(clippy::too_many_arguments)]
pub fn emit_code_pane(
    scene: &mut Scene,
    pane_rect: WorldRect,
    lines: &[String],
    lang: CodeLanguage,
    cursor: CodeCursor,
    scroll_line: usize,
    is_editing: bool,
    has_shader_error: bool,
) {
    emit_code_pane_with_selection(
        scene,
        pane_rect,
        lines,
        lang,
        cursor,
        None,
        scroll_line,
        is_editing,
        has_shader_error,
    );
}

/// Emit a syntax-highlighted, scrollable, caret- and selection-aware `Micro` code pane into `scene`.
#[allow(clippy::too_many_arguments)]
pub fn emit_code_pane_with_selection(
    scene: &mut Scene,
    pane_rect: WorldRect,
    lines: &[String],
    lang: CodeLanguage,
    cursor: CodeCursor,
    selection: Option<CodeSelection>,
    scroll_line: usize,
    is_editing: bool,
    has_shader_error: bool,
) {
    let pane_border = if has_shader_error {
        Color::from_hex(0xF87171)
    } else if is_editing {
        Color::from_hex(0x38BDF8)
    } else {
        Color::from_hex(0x2A384D)
    };
    // 0. Rounded dark background (crisp border is stroked on top after inner clip)
    scene.push_rounded_rect(
        pane_rect,
        8.0,
        Color::from_hex(0x0B1120),
        0.0,
        Color::TRANSPARENT,
    );

    let inner_clip = WorldRect::new(
        pane_rect.x + 1.5,
        pane_rect.y + 1.5,
        (pane_rect.w - 3.0).max(1.0),
        (pane_rect.h - 3.0).max(1.0),
    );
    scene.push_clip(inner_clip);

    let line_count = lines.len().max(1);
    let vis_lines = visible_line_count(pane_rect);
    let max_scroll = line_count.saturating_sub(vis_lines);
    let top_line = scroll_line.min(max_scroll);
    let end_line = (top_line + vis_lines + 1).min(lines.len());

    let gw = gutter_width(line_count);
    let adv = mono_char_advance();
    let text_x = pane_rect.x + gw + CODE_TEXT_LEFT_GAP;

    // 1. Subtle recessed line-number gutter (inset & softly rounded inside corners) + divider
    scene.push_rounded_rect(
        WorldRect::new(
            pane_rect.x + 1.5,
            pane_rect.y + 1.5,
            (gw - 1.5).max(1.0),
            (pane_rect.h - 3.0).max(1.0),
        ),
        6.5,
        Color::from_hex(0x080D19),
        0.0,
        Color::TRANSPARENT,
    );
    scene.push_rect(
        WorldRect::new(pane_rect.x + gw, pane_rect.y + 1.5, 1.0, (pane_rect.h - 3.0).max(1.0)),
        Color::from_hex(0x1E293B),
    );

    // 2. Highlighted active row behind cursor when editing
    if is_editing && cursor.line >= top_line && cursor.line < end_line {
        let row_y = pane_rect.y + CODE_PAD_TOP + (cursor.line - top_line) as f64 * CODE_LINE_HEIGHT;
        scene.push_rect(
            WorldRect::new(
                pane_rect.x + gw + 1.0,
                row_y - 1.5,
                (pane_rect.w - gw - 1.0).max(1.0),
                CODE_LINE_HEIGHT,
            ),
            Color::rgba(56, 189, 248, 22),
        );
    }

    // 2b. Multi-line text selection highlight rectangles behind syntax-colored tokens
    if let Some(sel) = selection.filter(|s| !s.is_empty()) {
        let (_, sel_end) = sel.ordered();
        for (vis_idx, li) in (top_line..end_line).enumerate() {
            let line_len = lines[li].chars().count();
            let Some((c0, c1)) = sel.line_col_span(li, line_len) else {
                continue;
            };
            let row_y = pane_rect.y + CODE_PAD_TOP + vis_idx as f64 * CODE_LINE_HEIGHT;
            if row_y > pane_rect.bottom() {
                break;
            }
            let x0 = text_x + (c0 as f64) * adv;
            // Include a small visual newline width when selection continues to the next line
            let trailing_nl = if li < sel_end.line { adv * 0.65 } else { 0.0 };
            let width = ((c1.saturating_sub(c0) as f64) * adv + trailing_nl).max(2.0);
            let max_w = (pane_rect.right() - x0 - 4.0).max(0.0);
            if max_w > 0.5 {
                scene.push_rounded_rect(
                    WorldRect::new(x0, row_y - 1.5, width.min(max_w), CODE_LINE_HEIGHT - 0.5),
                    2.5,
                    Color::rgba(56, 189, 248, 88),
                    0.0,
                    Color::TRANSPARENT,
                );
            }
        }
    }

    // 3. Line numbers and syntax-colored token spans
    let digits = line_count.to_string().len().max(2);
    for (vis_idx, li) in (top_line..end_line).enumerate() {
        let row_y = pane_rect.y + CODE_PAD_TOP + vis_idx as f64 * CODE_LINE_HEIGHT;
        if row_y > pane_rect.bottom() {
            break;
        }

        // Right-aligned 1-based line number in gutter
        let num_str = format!("{:>width$}", li + 1, width = digits);
        let num_col = if is_editing && li == cursor.line {
            Color::from_hex(0x94A3B8)
        } else {
            Color::from_hex(0x475569)
        };
        scene.push_text(
            [pane_rect.x + 6.0, row_y],
            num_str,
            FontFamily::Mono,
            CODE_FONT_SIZE,
            num_col,
            None,
        );

        let line = &lines[li];
        if !line.is_empty() {
            let spans = tokenize_line(line, lang);
            let mut col_chars = 0usize;
            for span in spans {
                let span_chars = span.text.chars().count();
                if !span.text.chars().all(char::is_whitespace) {
                    let sx = text_x + (col_chars as f64) * adv;
                    if sx < pane_rect.right() {
                        scene.push_text(
                            [sx, row_y],
                            span.text,
                            FontFamily::Mono,
                            CODE_FONT_SIZE,
                            span.kind.color(),
                            None,
                        );
                    }
                }
                col_chars += span_chars;
            }
        }
    }

    // 4. Crisp vertical cyan caret bar at `(cursor.line, cursor.col)` when editing
    if is_editing && cursor.line >= top_line && cursor.line < end_line {
        let row_y = pane_rect.y + CODE_PAD_TOP + (cursor.line - top_line) as f64 * CODE_LINE_HEIGHT;
        let line_len = lines
            .get(cursor.line)
            .map(|l| l.chars().count())
            .unwrap_or(0);
        let clamped_col = cursor.col.min(line_len);
        let caret_x = text_x + (clamped_col as f64) * adv;
        if caret_x < pane_rect.right() - 2.0 {
            scene.push_rounded_rect(
                WorldRect::new(caret_x - 0.5, row_y - 1.0, 2.0, CODE_LINE_HEIGHT - 1.5),
                1.0,
                Color::from_hex(0x38BDF8),
                0.0,
                Color::TRANSPARENT,
            );
        }
    }

    // 5. Proportional vertical scrollbar when lines overflow the pane height
    if lines.len() > vis_lines && pane_rect.h > 24.0 {
        let track_x = pane_rect.right() - CODE_SCROLLBAR_W - 3.0;
        let track_y = pane_rect.y + 4.0;
        let track_h = (pane_rect.h - 8.0).max(12.0);
        scene.push_rounded_rect(
            WorldRect::new(track_x, track_y, CODE_SCROLLBAR_W, track_h),
            CODE_SCROLLBAR_W * 0.5,
            Color::rgba(30, 41, 59, 150),
            0.0,
            Color::TRANSPARENT,
        );
        let frac_vis = (vis_lines as f64 / lines.len() as f64).clamp(0.12, 1.0);
        let thumb_h = (track_h * frac_vis).max(14.0).min(track_h);
        let scroll_t = if max_scroll > 0 {
            top_line as f64 / max_scroll as f64
        } else {
            0.0
        };
        let thumb_y = track_y + scroll_t * (track_h - thumb_h);
        scene.push_rounded_rect(
            WorldRect::new(track_x, thumb_y, CODE_SCROLLBAR_W, thumb_h),
            CODE_SCROLLBAR_W * 0.5,
            Color::rgba(100, 116, 139, 225),
            0.0,
            Color::TRANSPARENT,
        );
    }

    scene.pop_clip();

    // 6. Stroke crisp rounded border cleanly on top of inner gutter & highlight
    scene.push_rounded_rect(
        pane_rect,
        8.0,
        Color::TRANSPARENT,
        if is_editing { 1.5 } else { 1.0 },
        pane_border,
    );
}
