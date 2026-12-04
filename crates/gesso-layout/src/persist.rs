//! Zero-dependency JSON workspace layout persistence (`SPEC-010`).
//!
//! Serializes and deserializes versioned workspace snapshots (`version: 1`,
//! camera `cx`/`cy`/`zoom`, and per-card `id`/`x`/`y`/`w`/`h`) using pure Rust
//! stdlib, with atomic temp-file + rename writes on POSIX.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use gesso_core::{Camera2D, Color, WorldRect};

use crate::card::{CanvasEdge, SpatialWorkspace};
use crate::edit::{CardGroup, GROUP_DEFAULT_PADDING};

pub const LAYOUT_SNAPSHOT_VERSION: u32 = 1;
pub const MIN_PERSISTED_CARD_WIDTH: f64 = 180.0;
pub const MIN_PERSISTED_CARD_HEIGHT: f64 = 140.0;

#[derive(Debug, Clone, PartialEq)]
pub struct CameraLayoutEntry {
    pub cx: f64,
    pub cy: f64,
    pub zoom: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardLayoutEntry {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardGroupEntry {
    pub id: String,
    pub title: String,
    pub accent_hex: String,
    pub card_ids: Vec<String>,
    pub padding: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgeLayoutEntry {
    pub from_id: String,
    pub to_id: String,
    pub color_hex: String,
    pub thickness: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceLayoutSnapshot {
    pub version: u32,
    pub camera: CameraLayoutEntry,
    pub cards: Vec<CardLayoutEntry>,
    pub groups: Vec<CardGroupEntry>,
    pub edges: Vec<EdgeLayoutEntry>,
}

impl WorkspaceLayoutSnapshot {
    pub fn from_workspace(workspace: &SpatialWorkspace, camera: &Camera2D) -> Self {
        let cards = workspace
            .cards
            .iter()
            .map(|c| CardLayoutEntry {
                id: c.id.clone(),
                x: c.rect.x,
                y: c.rect.y,
                w: c.rect.w.max(MIN_PERSISTED_CARD_WIDTH),
                h: c.rect.h.max(MIN_PERSISTED_CARD_HEIGHT),
            })
            .collect();
        let groups = workspace
            .groups
            .iter()
            .map(|g| CardGroupEntry {
                id: g.id.clone(),
                title: g.title.clone(),
                accent_hex: format!("#{:02X}{:02X}{:02X}", g.accent.r, g.accent.g, g.accent.b),
                card_ids: g.card_ids.clone(),
                padding: g.padding,
            })
            .collect();
        let edges = workspace
            .edges
            .iter()
            .filter_map(|e| {
                let from_id = workspace.cards.get(e.from)?.id.clone();
                let to_id = workspace.cards.get(e.to)?.id.clone();
                Some(EdgeLayoutEntry {
                    from_id,
                    to_id,
                    color_hex: format!("#{:02X}{:02X}{:02X}", e.color.r, e.color.g, e.color.b),
                    thickness: e.thickness,
                })
            })
            .collect();
        Self {
            version: LAYOUT_SNAPSHOT_VERSION,
            camera: CameraLayoutEntry {
                cx: camera.center[0],
                cy: camera.center[1],
                zoom: camera.zoom.clamp(Camera2D::MIN_ZOOM, Camera2D::MAX_ZOOM),
            },
            cards,
            groups,
            edges,
        }
    }

    /// Encode this snapshot as formatted UTF-8 JSON.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(
            256 + self.cards.len() * 96 + self.groups.len() * 128 + self.edges.len() * 88,
        );
        let _ = writeln!(out, "{{");
        let _ = writeln!(out, "  \"version\": {},", self.version);
        let _ = writeln!(
            out,
            "  \"camera\": {{ \"cx\": {}, \"cy\": {}, \"zoom\": {} }},",
            format_json_f64(self.camera.cx),
            format_json_f64(self.camera.cy),
            format_json_f64(self.camera.zoom),
        );
        let _ = writeln!(out, "  \"cards\": [");
        for (i, card) in self.cards.iter().enumerate() {
            let comma = if i + 1 < self.cards.len() { "," } else { "" };
            let _ = writeln!(
                out,
                "    {{ \"id\": {}, \"x\": {}, \"y\": {}, \"w\": {}, \"h\": {} }}{}",
                encode_json_string(&card.id),
                format_json_f64(card.x),
                format_json_f64(card.y),
                format_json_f64(card.w),
                format_json_f64(card.h),
                comma,
            );
        }
        let has_groups = !self.groups.is_empty();
        let has_edges = !self.edges.is_empty();
        let _ = writeln!(
            out,
            "  ]{}",
            if has_groups || has_edges { "," } else { "" }
        );
        if has_groups {
            let _ = writeln!(out, "  \"groups\": [");
            for (i, g) in self.groups.iter().enumerate() {
                let comma = if i + 1 < self.groups.len() { "," } else { "" };
                let ids: Vec<String> = g.card_ids.iter().map(|s| encode_json_string(s)).collect();
                let _ = writeln!(
                    out,
                    "    {{ \"id\": {}, \"title\": {}, \"accent\": {}, \"padding\": {}, \"card_ids\": [{}] }}{}",
                    encode_json_string(&g.id),
                    encode_json_string(&g.title),
                    encode_json_string(&g.accent_hex),
                    format_json_f64(g.padding),
                    ids.join(", "),
                    comma,
                );
            }
            let _ = writeln!(out, "  ]{}", if has_edges { "," } else { "" });
        }
        if has_edges {
            let _ = writeln!(out, "  \"edges\": [");
            for (i, e) in self.edges.iter().enumerate() {
                let comma = if i + 1 < self.edges.len() { "," } else { "" };
                let _ = writeln!(
                    out,
                    "    {{ \"from_id\": {}, \"to_id\": {}, \"color\": {}, \"thickness\": {} }}{}",
                    encode_json_string(&e.from_id),
                    encode_json_string(&e.to_id),
                    encode_json_string(&e.color_hex),
                    format_json_f64(e.thickness),
                    comma,
                );
            }
            let _ = writeln!(out, "  ]");
        }
        out.push_str("}\n");
        out
    }

    /// Parse and validate a versioned layout snapshot from JSON.
    pub fn from_json(input: &str) -> Result<Self, String> {
        let mut parser = JsonParser::new(input);
        let root = parser.parse_value()?;
        parser.skip_ws();
        if !parser.is_eof() {
            return Err(format!(
                "trailing characters after JSON root at byte {}",
                parser.pos
            ));
        }

        let obj = root
            .as_object()
            .ok_or_else(|| "layout snapshot root must be a JSON object".to_string())?;

        let version_f = get_required_f64(obj, "version")?;
        if (version_f.fract()).abs() > 1e-9 || version_f < 0.0 {
            return Err(format!("invalid layout snapshot version: {version_f}"));
        }
        let version = version_f as u32;
        if version != LAYOUT_SNAPSHOT_VERSION {
            return Err(format!(
                "unsupported layout snapshot version {version} (expected {LAYOUT_SNAPSHOT_VERSION})"
            ));
        }

        let cam_obj = obj
            .get("camera")
            .and_then(JsonValue::as_object)
            .ok_or_else(|| "missing or invalid 'camera' object".to_string())?;
        let cx = get_required_f64(cam_obj, "cx")?;
        let cy = get_required_f64(cam_obj, "cy")?;
        let zoom_raw = get_required_f64(cam_obj, "zoom")?;
        if zoom_raw <= 0.0 {
            return Err(format!("camera zoom must be positive, got {zoom_raw}"));
        }
        let camera = CameraLayoutEntry {
            cx,
            cy,
            zoom: zoom_raw.clamp(Camera2D::MIN_ZOOM, Camera2D::MAX_ZOOM),
        };

        let cards_arr = obj
            .get("cards")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| "missing or invalid 'cards' array".to_string())?;
        let mut cards = Vec::with_capacity(cards_arr.len());
        for (idx, item) in cards_arr.iter().enumerate() {
            let c_obj = item
                .as_object()
                .ok_or_else(|| format!("cards[{idx}] must be a JSON object"))?;
            let id = c_obj
                .get("id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| format!("cards[{idx}] missing string 'id'"))?
                .to_string();
            let x = get_required_f64(c_obj, "x")?;
            let y = get_required_f64(c_obj, "y")?;
            let w_raw = get_required_f64(c_obj, "w")?;
            let h_raw = get_required_f64(c_obj, "h")?;
            cards.push(CardLayoutEntry {
                id,
                x,
                y,
                w: w_raw.max(MIN_PERSISTED_CARD_WIDTH),
                h: h_raw.max(MIN_PERSISTED_CARD_HEIGHT),
            });
        }

        let mut groups = Vec::new();
        if let Some(groups_arr) = obj.get("groups").and_then(JsonValue::as_array) {
            for (idx, item) in groups_arr.iter().enumerate() {
                let g_obj = item
                    .as_object()
                    .ok_or_else(|| format!("groups[{idx}] must be a JSON object"))?;
                let id = g_obj
                    .get("id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("group")
                    .to_string();
                let title = g_obj
                    .get("title")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(&id)
                    .to_string();
                let accent_hex = g_obj
                    .get("accent")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("#38BDF8")
                    .to_string();
                let padding = g_obj
                    .get("padding")
                    .and_then(JsonValue::as_f64)
                    .unwrap_or(GROUP_DEFAULT_PADDING)
                    .max(8.0);
                let card_ids = g_obj
                    .get("card_ids")
                    .and_then(JsonValue::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                groups.push(CardGroupEntry {
                    id,
                    title,
                    accent_hex,
                    card_ids,
                    padding,
                });
            }
        }

        let mut edges = Vec::new();
        if let Some(edges_arr) = obj.get("edges").and_then(JsonValue::as_array) {
            for (idx, item) in edges_arr.iter().enumerate() {
                let e_obj = item
                    .as_object()
                    .ok_or_else(|| format!("edges[{idx}] must be a JSON object"))?;
                let Some(from_id) = e_obj.get("from_id").and_then(JsonValue::as_str) else {
                    continue;
                };
                let Some(to_id) = e_obj.get("to_id").and_then(JsonValue::as_str) else {
                    continue;
                };
                let color_hex = e_obj
                    .get("color")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("#38BDF8")
                    .to_string();
                let thickness = e_obj
                    .get("thickness")
                    .and_then(JsonValue::as_f64)
                    .unwrap_or(2.5)
                    .max(0.5);
                edges.push(EdgeLayoutEntry {
                    from_id: from_id.to_string(),
                    to_id: to_id.to_string(),
                    color_hex,
                    thickness,
                });
            }
        }

        Ok(Self {
            version,
            camera,
            cards,
            groups,
            edges,
        })
    }

    /// Apply matching card positions/sizes to `workspace` (ignoring stale IDs and preserving
    /// newly added cards), returning the restored `Camera2D`.
    pub fn apply_to_workspace(&self, workspace: &mut SpatialWorkspace) -> Result<Camera2D, String> {
        if !self.camera.cx.is_finite()
            || !self.camera.cy.is_finite()
            || !self.camera.zoom.is_finite()
            || self.camera.zoom <= 0.0
        {
            return Err("snapshot camera contains non-finite or non-positive values".to_string());
        }

        let mut by_id: BTreeMap<&str, &CardLayoutEntry> = BTreeMap::new();
        for entry in &self.cards {
            if !entry.x.is_finite()
                || !entry.y.is_finite()
                || !entry.w.is_finite()
                || !entry.h.is_finite()
            {
                return Err(format!(
                    "card '{}' contains non-finite layout coordinates",
                    entry.id
                ));
            }
            by_id.insert(entry.id.as_str(), entry);
        }

        for card in &mut workspace.cards {
            if let Some(saved) = by_id.get(card.id.as_str()) {
                card.rect = WorldRect::new(
                    saved.x,
                    saved.y,
                    saved.w.max(MIN_PERSISTED_CARD_WIDTH),
                    saved.h.max(MIN_PERSISTED_CARD_HEIGHT),
                );
            }
        }

        if !self.groups.is_empty() {
            workspace.groups = self
                .groups
                .iter()
                .map(|g| {
                    let accent = parse_hex_rgb(&g.accent_hex)
                        .unwrap_or_else(|| Color::from_hex(0x38BDF8));
                    let mut group = CardGroup::new(
                        g.id.clone(),
                        g.title.clone(),
                        accent,
                        g.card_ids.clone(),
                    );
                    group.padding = g.padding.max(8.0);
                    group
                })
                .collect();
        }

        if !self.edges.is_empty() {
            let idx_by_id: BTreeMap<&str, usize> = workspace
                .cards
                .iter()
                .enumerate()
                .map(|(i, c)| (c.id.as_str(), i))
                .collect();
            let mut restored_edges = Vec::new();
            for e in &self.edges {
                if let (Some(&from), Some(&to)) = (
                    idx_by_id.get(e.from_id.as_str()),
                    idx_by_id.get(e.to_id.as_str()),
                ) {
                    if from != to {
                        restored_edges.push(CanvasEdge {
                            from,
                            to,
                            color: parse_hex_rgb(&e.color_hex)
                                .unwrap_or_else(|| Color::from_hex(0x38BDF8)),
                            thickness: e.thickness.max(0.5),
                        });
                    }
                }
            }
            workspace.edges = restored_edges;
        }

        Ok(Camera2D::new(
            [self.camera.cx, self.camera.cy],
            self.camera.zoom,
        ))
    }

    /// Atomically persist this snapshot to `path` via sibling temp file + rename.
    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!(
                        "failed to create layout directory {}: {e}",
                        parent.display()
                    )
                })?;
            }
        }
        let json = self.to_json();
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("layout.json");
        let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
        std::fs::write(&tmp_path, json.as_bytes()).map_err(|e| {
            format!(
                "failed to write temp layout file {}: {e}",
                tmp_path.display()
            )
        })?;
        std::fs::rename(&tmp_path, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!(
                "failed to atomically replace layout file {}: {e}",
                path.display()
            )
        })
    }

    /// Load and parse a layout snapshot from `path`.
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read layout file {}: {e}", path.display()))?;
        Self::from_json(&raw)
    }
}

fn parse_hex_rgb(s: &str) -> Option<Color> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() == 6 {
        u32::from_str_radix(hex, 16).ok().map(Color::from_hex)
    } else if hex.len() == 8 {
        let v = u32::from_str_radix(hex, 16).ok()?;
        Some(Color::rgba(
            ((v >> 24) & 0xFF) as u8,
            ((v >> 16) & 0xFF) as u8,
            ((v >> 8) & 0xFF) as u8,
            (v & 0xFF) as u8,
        ))
    } else {
        None
    }
}

pub fn format_json_f64(v: f64) -> String {
    if !v.is_finite() {
        return "0.0".to_string();
    }
    if v == 0.0 {
        return "0.0".to_string();
    }
    let s = format!("{v}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

pub fn encode_json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0C' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn get_required_f64(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<f64, String> {
    let v = obj
        .get(key)
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| format!("missing or non-numeric field '{key}'"))?;
    if !v.is_finite() {
        return Err(format!("field '{key}' is not finite"));
    }
    Ok(v)
}

/// Parse an arbitrary RFC 8259 UTF-8 JSON value using pure Rust stdlib.
pub fn parse_json(input: &str) -> Result<JsonValue, String> {
    let mut parser = JsonParser::new(input);
    let val = parser.parse_value()?;
    parser.skip_ws();
    if !parser.is_eof() {
        return Err(format!(
            "trailing characters after JSON root at byte {}",
            parser.pos
        ));
    }
    Ok(val)
}

#[derive(Debug, Clone)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            Self::Object(o) => Some(o),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err(format!("unexpected end of JSON at byte {}", self.pos));
        };
        match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.expect_literal(b"true").map(|_| JsonValue::Bool(true)),
            b'f' => self.expect_literal(b"false").map(|_| JsonValue::Bool(false)),
            b'n' => self.expect_literal(b"null").map(|_| JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number().map(JsonValue::Number),
            other => Err(format!(
                "unexpected byte '{}' at byte {}",
                other as char, self.pos
            )),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid JSON literal at byte {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected string key in object at byte {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' after key '{key}' at byte {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => {
                    return Err(format!(
                        "expected ',' or '}}' in object at byte {}",
                        self.pos
                    ));
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => {
                    return Err(format!(
                        "expected ',' or ']' in array at byte {}",
                        self.pos
                    ));
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // '"'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let Some(&esc) = self.bytes.get(self.pos) else {
                    return Err("unterminated escape sequence in JSON string".to_string());
                };
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0C'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("invalid UTF-16 surrogate pair in JSON string".to_string());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low UTF-16 surrogate in JSON string".to_string());
                            }
                            let cp = 0x10000
                                + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            let ch = char::from_u32(cp)
                                .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| "invalid Unicode escape".to_string())?;
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(format!(
                            "invalid escape '\\{}' at byte {}",
                            other as char, self.pos
                        ));
                    }
                }
            } else if b < 0x20 {
                return Err(format!(
                    "unescaped control character in JSON string at byte {}",
                    self.pos
                ));
            } else {
                // Copy full UTF-8 character safely
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
                let ch = rest
                    .chars()
                    .next()
                    .ok_or_else(|| "unexpected EOF in JSON string".to_string())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let Some(slice) = self.bytes.get(self.pos..self.pos + 4) else {
            return Err("truncated \\uXXXX escape in JSON string".to_string());
        };
        let s = std::str::from_utf8(slice).map_err(|_| "invalid hex escape".to_string())?;
        let val = u16::from_str_radix(s, 16)
            .map_err(|_| format!("invalid hex escape '\\u{s}'"))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => {
                return Err(format!("invalid JSON number at byte {start}"));
            }
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("missing fractional digits at byte {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("missing exponent digits at byte {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in number".to_string())?;
        let val = s
            .parse::<f64>()
            .map_err(|_| format!("failed to parse number '{s}'"))?;
        if !val.is_finite() {
            return Err(format!("non-finite number '{s}'"));
        }
        Ok(val)
    }
}
