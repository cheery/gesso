//! Bidirectional interactive Python spatial notebook runtime (`SPEC-016` / `WRK-018`).
//!
//! Speaks newline-delimited JSON (`NDJSON`, `protocol: 2`) over generic `BufRead`/`Write`
//! streams (powering both `gesso_watch --stdio` for `gesso.show(app)` and
//! `gesso_watch --worker <script.py>` for persistent Python worker processes), renders
//! interactive SDF controls (`Slider`, `Toggle`, `Button`, `TextInput`, `Label`) inside
//! `GessoPipeline`'s single render pass, and uploads live RGBA images and WGSL shaders
//! onto the active GPU pipeline without restarting the window.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use gesso_core::{
    Camera2D, Color, DrawCmd, FontFamily, GessoPipeline, ImageFilter, ImageId, Scene, ShaderId,
    Viewport, WorldRect,
};
use gesso_layout::{
    JsonValue, MinimapLayout, MinimapPlacement, SpatialWorkspace, encode_json_string,
    format_json_f64, parse_json,
};

use crate::watch::{
    LiveCanvasDoc, apply_doc_preserving_geometry, emit_reload_error_banner, file_stamp,
    locate_repo_python_dir, parse_hex_color, parse_live_canvas_doc_value,
};
use crate::{CanvasHook, hud_bar_screen_rect};

pub const NOTEBOOK_PROTOCOL_VERSION: u32 = 2;
pub const DEFAULT_INBOUND_CAPACITY: usize = 128;
const SCRIPT_WATCH_INTERVAL: Duration = Duration::from_millis(250);

/// Interactive widget specification rendered in the Controls dock.
#[derive(Debug, Clone, PartialEq)]
pub struct NotebookWidget {
    pub id: String,
    pub label: String,
    pub kind: WidgetKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WidgetKind {
    Slider {
        min: f64,
        max: f64,
        step: f64,
        value: f64,
        precision: usize,
    },
    Toggle {
        value: bool,
    },
    Button {
        accent: Color,
    },
    TextInput {
        value: String,
        placeholder: String,
    },
    Label {
        value: String,
        accent: Color,
    },
}

/// Geometry for a single widget row in physical screen pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetItemLayout {
    pub index: usize,
    pub id: String,
    pub row_rect: [f64; 4],
    pub control_rect: [f64; 4],
}

/// Single source of truth for widget dock rendering and pointer hit-testing.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetPanelLayout {
    pub panel_rect: [f64; 4],
    pub items: Vec<WidgetItemLayout>,
}

impl WidgetPanelLayout {
    pub fn contains_panel(&self, pt: [f64; 2]) -> bool {
        rect_contains(self.panel_rect, pt)
    }

    pub fn hit_test_control(&self, pt: [f64; 2]) -> Option<&WidgetItemLayout> {
        self.items
            .iter()
            .find(|item| rect_contains(item.control_rect, pt) || rect_contains(item.row_rect, pt))
    }
}

#[inline]
fn rect_contains(r: [f64; 4], pt: [f64; 2]) -> bool {
    pt[0] >= r[0] && pt[0] <= r[0] + r[2] && pt[1] >= r[1] && pt[1] <= r[1] + r[3]
}

/// Quantize a normalized slider fraction `t in [0, 1]` to `[min, max]` with optional `step`.
pub fn quantize_slider_value(min: f64, max: f64, step: f64, t: f64) -> f64 {
    let lo = min.min(max);
    let hi = min.max(max);
    if (hi - lo).abs() < 1e-12 {
        return lo;
    }
    let raw = lo + t.clamp(0.0, 1.0) * (hi - lo);
    if step > 1e-12 {
        let steps = ((raw - lo) / step).round();
        (lo + steps * step).clamp(lo, hi)
    } else {
        raw.clamp(lo, hi)
    }
}

/// Compute screen-space layout for the left-docked Notebook Controls panel.
pub fn compute_widget_panel_layout(
    widgets: &[NotebookWidget],
    vp: Viewport,
    ui_scale: f64,
) -> Option<WidgetPanelLayout> {
    if widgets.is_empty() {
        return None;
    }
    let s = ui_scale.clamp(0.75, 3.5);
    let hud = hud_bar_screen_rect(vp, s);
    let margin = 10.0 * s;
    let x = margin;
    let y = hud[1] + hud[3] + 8.0 * s;
    let max_w = (vp.width as f64 * 0.34).max(200.0).min((vp.width as f64 - margin * 2.0).max(160.0));
    let w = (264.0 * s).clamp(200.0_f64.min(max_w), max_w);
    let header_h = 28.0 * s;
    let pad = 10.0 * s;
    let gap = 8.0 * s;
    let max_bottom = (vp.height as f64 - margin).max(y + header_h + 24.0);

    let mut cur_y = y + header_h + 6.0 * s;
    let mut items = Vec::with_capacity(widgets.len());

    for (idx, widget) in widgets.iter().enumerate() {
        let row_h = match widget.kind {
            WidgetKind::Slider { .. } => 44.0 * s,
            WidgetKind::Toggle { .. } => 30.0 * s,
            WidgetKind::Button { .. } => 32.0 * s,
            WidgetKind::TextInput { .. } => 48.0 * s,
            WidgetKind::Label { .. } => 26.0 * s,
        };
        if cur_y + row_h + pad > max_bottom && !items.is_empty() {
            break;
        }
        let row_x = x + pad;
        let row_w = (w - pad * 2.0).max(80.0);
        let row_rect = [row_x, cur_y, row_w, row_h];
        let control_rect = match widget.kind {
            WidgetKind::Slider { .. } => {
                let track_h = 18.0 * s;
                [row_x, cur_y + row_h - track_h, row_w, track_h]
            }
            WidgetKind::Toggle { .. } => {
                let pill_w = (44.0 * s).min(row_w * 0.45);
                let pill_h = (22.0 * s).min(row_h - 4.0);
                [
                    row_x + row_w - pill_w,
                    cur_y + (row_h - pill_h) * 0.5,
                    pill_w,
                    pill_h,
                ]
            }
            WidgetKind::Button { .. } => row_rect,
            WidgetKind::TextInput { .. } => {
                let box_h = 26.0 * s;
                [row_x, cur_y + row_h - box_h, row_w, box_h]
            }
            WidgetKind::Label { .. } => row_rect,
        };
        items.push(WidgetItemLayout {
            index: idx,
            id: widget.id.clone(),
            row_rect,
            control_rect,
        });
        cur_y += row_h + gap;
    }

    let h = ((cur_y - gap + pad) - y).min(max_bottom - y).max(header_h + 16.0);
    Some(WidgetPanelLayout {
        panel_rect: [x, y, w, h],
        items,
    })
}

/// Emit the interactive Controls dock in screen-pinned world coordinates inside `GessoPipeline`.
#[allow(clippy::too_many_arguments)]
pub fn emit_widget_panel(
    scene: &mut Scene,
    widgets: &[NotebookWidget],
    layout: &WidgetPanelLayout,
    camera: &Camera2D,
    vp: Viewport,
    ui_scale: f64,
    hovered_id: Option<&str>,
    focused_text_id: Option<&str>,
    dragging_slider_id: Option<&str>,
) {
    let s = ui_scale.clamp(0.75, 3.5);
    let inv_z = 1.0 / camera.zoom;
    let [px, py, pw, _ph] = layout.panel_rect;
    let to_world_rect = |r: [f64; 4]| {
        let tl = camera.screen_to_world([r[0], r[1]], vp);
        WorldRect::new(tl[0], tl[1], r[2] * inv_z, r[3] * inv_z)
    };

    let panel_world = to_world_rect(layout.panel_rect);
    scene.push_drop_shadow(
        panel_world,
        10.0 * s * inv_z,
        [0.0, 6.0 * s * inv_z],
        14.0 * s * inv_z,
        0.0,
        Color::rgba(0, 0, 0, 120),
    );
    scene.push_rounded_rect(
        panel_world,
        10.0 * s * inv_z,
        Color::rgba(15, 23, 42, 238),
        (1.3 * s).max(1.0) * inv_z,
        Color::from_hex(0x334155),
    );
    scene.push_clip(panel_world);

    // Header strip
    let hdr_h = 26.0 * s;
    scene.push_rounded_rect(
        to_world_rect([px, py, pw, hdr_h]),
        0.0,
        Color::rgba(30, 41, 59, 180),
        0.0,
        Color::TRANSPARENT,
    );
    let hdr_font = (11.5 * s).clamp(10.0, 20.0);
    scene.push_text(
        camera.screen_to_world([px + 10.0 * s, py + 6.0 * s], vp),
        "CONTROLS",
        FontFamily::Mono,
        hdr_font * inv_z,
        Color::from_hex(0x94A3B8),
        Some((pw - 20.0 * s) * inv_z),
    );

    let label_font = (12.0 * s).clamp(10.5, 20.0);
    let mono_font = (11.5 * s).clamp(10.0, 19.0);

    for item in &layout.items {
        let Some(widget) = widgets.get(item.index) else {
            continue;
        };
        let is_hovered = hovered_id == Some(widget.id.as_str());
        let is_focused = focused_text_id == Some(widget.id.as_str());
        let is_dragging = dragging_slider_id == Some(widget.id.as_str());
        let [rx, ry, rw, rh] = item.row_rect;
        let [cx, cy, cw, ch] = item.control_rect;

        match &widget.kind {
            WidgetKind::Slider {
                min,
                max,
                value,
                precision,
                ..
            } => {
                let val_str = format!("{value:.precision$}");
                scene.push_text(
                    camera.screen_to_world([rx, ry + 1.0 * s], vp),
                    &widget.label,
                    FontFamily::Sans,
                    label_font * inv_z,
                    Color::from_hex(0xE2E8F0),
                    Some((rw * 0.68) * inv_z),
                );
                let val_x = (rx + rw - (val_str.len() as f64 * mono_font * 0.62)).max(rx + rw * 0.55);
                scene.push_text(
                    camera.screen_to_world([val_x, ry + 2.0 * s], vp),
                    val_str,
                    FontFamily::Mono,
                    mono_font * inv_z,
                    Color::from_hex(0x38BDF8),
                    None,
                );

                // Track background
                let track_h = (6.0 * s).max(4.0);
                let track_y = cy + (ch - track_h) * 0.5;
                scene.push_rounded_rect(
                    to_world_rect([cx, track_y, cw, track_h]),
                    track_h * 0.5 * inv_z,
                    Color::from_hex(0x1E293B),
                    (1.0 * s) * inv_z,
                    Color::from_hex(0x334155),
                );

                let span = (max - min).abs();
                let frac = if span > 1e-12 {
                    ((value - min) / (max - min)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let fill_w = (cw * frac).max(track_h);
                scene.push_rounded_rect(
                    to_world_rect([cx, track_y, fill_w.min(cw), track_h]),
                    track_h * 0.5 * inv_z,
                    if is_dragging || is_hovered {
                        Color::from_hex(0x38BDF8)
                    } else {
                        Color::from_hex(0x0284C7)
                    },
                    0.0,
                    Color::TRANSPARENT,
                );

                // Draggable circular thumb
                let thumb_r = if is_dragging { 7.5 * s } else { 6.5 * s };
                let thumb_cx = cx + frac * cw;
                let thumb_cy = cy + ch * 0.5;
                scene.push_circle(
                    camera.screen_to_world([thumb_cx, thumb_cy], vp),
                    thumb_r * inv_z,
                    Color::from_hex(0xF8FAFC),
                    (1.8 * s) * inv_z,
                    Color::from_hex(0x38BDF8),
                );
            }
            WidgetKind::Toggle { value } => {
                scene.push_text(
                    camera.screen_to_world([rx, ry + (rh - label_font) * 0.42], vp),
                    &widget.label,
                    FontFamily::Sans,
                    label_font * inv_z,
                    Color::from_hex(0xE2E8F0),
                    Some((rw - cw - 8.0 * s).max(40.0) * inv_z),
                );
                let pill_fill = if *value {
                    Color::from_hex(0x16A34A)
                } else if is_hovered {
                    Color::from_hex(0x475569)
                } else {
                    Color::from_hex(0x334155)
                };
                scene.push_rounded_rect(
                    to_world_rect([cx, cy, cw, ch]),
                    ch * 0.5 * inv_z,
                    pill_fill,
                    (1.1 * s) * inv_z,
                    if *value {
                        Color::from_hex(0x4ADE80)
                    } else {
                        Color::from_hex(0x64748B)
                    },
                );
                let knob_r = (ch * 0.38).max(4.0);
                let knob_x = if *value {
                    cx + cw - ch * 0.5
                } else {
                    cx + ch * 0.5
                };
                scene.push_circle(
                    camera.screen_to_world([knob_x, cy + ch * 0.5], vp),
                    knob_r * inv_z,
                    Color::from_hex(0xF8FAFC),
                    0.0,
                    Color::TRANSPARENT,
                );
            }
            WidgetKind::Button { accent } => {
                let fill = if is_hovered {
                    accent.with_alpha(95)
                } else {
                    accent.with_alpha(52)
                };
                scene.push_rounded_rect(
                    to_world_rect([cx, cy, cw, ch]),
                    6.0 * s * inv_z,
                    fill,
                    (1.3 * s).max(1.0) * inv_z,
                    *accent,
                );
                let approx_w = widget.label.chars().count() as f64 * label_font * 0.54;
                let tx = (cx + (cw - approx_w) * 0.5).max(cx + 8.0 * s);
                scene.push_text(
                    camera.screen_to_world([tx, cy + (ch - label_font) * 0.42], vp),
                    &widget.label,
                    FontFamily::Sans,
                    label_font * inv_z,
                    Color::from_hex(0xF8FAFC),
                    Some((cw - 14.0 * s) * inv_z),
                );
            }
            WidgetKind::TextInput { value, placeholder } => {
                scene.push_text(
                    camera.screen_to_world([rx, ry + 1.0 * s], vp),
                    &widget.label,
                    FontFamily::Sans,
                    label_font * inv_z,
                    if is_focused {
                        Color::from_hex(0x38BDF8)
                    } else {
                        Color::from_hex(0xCBD5E1)
                    },
                    Some(rw * inv_z),
                );
                let box_world = to_world_rect([cx, cy, cw, ch]);
                scene.push_rounded_rect(
                    box_world,
                    5.0 * s * inv_z,
                    Color::from_hex(0x090E1A),
                    (if is_focused { 1.6 } else { 1.1 } * s) * inv_z,
                    if is_focused {
                        Color::from_hex(0x38BDF8)
                    } else if is_hovered {
                        Color::from_hex(0x64748B)
                    } else {
                        Color::from_hex(0x334155)
                    },
                );
                scene.push_clip(box_world);
                let (shown, text_color) = if value.is_empty() && !is_focused {
                    (placeholder.clone(), Color::from_hex(0x64748B))
                } else if is_focused {
                    (format!("{value}|"), Color::from_hex(0xF8FAFC))
                } else {
                    (value.clone(), Color::from_hex(0xE2E8F0))
                };
                scene.push_text(
                    camera.screen_to_world([cx + 7.0 * s, cy + (ch - mono_font) * 0.42], vp),
                    shown,
                    FontFamily::Mono,
                    mono_font * inv_z,
                    text_color,
                    None,
                );
                scene.pop_clip();
            }
            WidgetKind::Label { value, accent } => {
                scene.push_rounded_rect(
                    to_world_rect([rx, ry, rw, rh]),
                    5.0 * s * inv_z,
                    Color::rgba(30, 41, 59, 130),
                    0.0,
                    Color::TRANSPARENT,
                );
                scene.push_text(
                    camera.screen_to_world([rx + 7.0 * s, ry + (rh - mono_font) * 0.42], vp),
                    &widget.label,
                    FontFamily::Mono,
                    mono_font * inv_z,
                    Color::from_hex(0x94A3B8),
                    Some((rw * 0.55) * inv_z),
                );
                let vx = (rx + rw - (value.len() as f64 * mono_font * 0.62) - 7.0 * s)
                    .max(rx + rw * 0.45);
                scene.push_text(
                    camera.screen_to_world([vx, ry + (rh - mono_font) * 0.42], vp),
                    value,
                    FontFamily::Mono,
                    mono_font * inv_z,
                    *accent,
                    None,
                );
            }
        }
    }

    scene.pop_clip();
}

/// Parse an array of widget objects from a `LiveCanvasDoc` JSON value.
pub(crate) fn parse_widgets_json(arr: &[JsonValue]) -> Vec<NotebookWidget> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(o) = item.as_object() else { continue };
        let Some(id) = o.get("id").and_then(JsonValue::as_str) else {
            continue;
        };
        let label = o
            .get("label")
            .and_then(JsonValue::as_str)
            .unwrap_or(id)
            .to_string();
        let kind_str = o
            .get("kind")
            .and_then(JsonValue::as_str)
            .unwrap_or("label");
        let kind = match kind_str {
            "slider" => {
                let min = o.get("min").and_then(JsonValue::as_f64).unwrap_or(0.0);
                let max = o.get("max").and_then(JsonValue::as_f64).unwrap_or(1.0);
                let step = o
                    .get("step")
                    .and_then(JsonValue::as_f64)
                    .unwrap_or(0.0)
                    .max(0.0);
                let value = o
                    .get("value")
                    .and_then(JsonValue::as_f64)
                    .unwrap_or(min)
                    .clamp(min.min(max), min.max(max));
                let precision = o
                    .get("precision")
                    .and_then(JsonValue::as_f64)
                    .map(|p| (p.max(0.0) as usize).min(6))
                    .unwrap_or_else(|| {
                        if step >= 1.0 {
                            0
                        } else if step >= 0.1 {
                            1
                        } else {
                            2
                        }
                    });
                WidgetKind::Slider {
                    min,
                    max,
                    step,
                    value,
                    precision,
                }
            }
            "toggle" => WidgetKind::Toggle {
                value: o.get("value").and_then(JsonValue::as_bool).unwrap_or(false),
            },
            "button" => WidgetKind::Button {
                accent: o
                    .get("accent")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x38BDF8)),
            },
            "text_input" => WidgetKind::TextInput {
                value: o
                    .get("value")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_string(),
                placeholder: o
                    .get("placeholder")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("Type...")
                    .to_string(),
            },
            _ => WidgetKind::Label {
                value: o
                    .get("value")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_string(),
                accent: o
                    .get("accent")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x38BDF8)),
            },
        };
        out.push(NotebookWidget {
            id: id.to_string(),
            label,
            kind,
        });
    }
    out
}

/// Pure-Rust RFC 4648 base64 decoder (zero external crates).
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        .collect();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.len() % 4 != 0 {
        return Err(format!("invalid base64 length {}", bytes.len()));
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for (chunk_idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let is_last = (chunk_idx + 1) * 4 == bytes.len();
        let a = b64_val(chunk[0])?;
        let b = b64_val(chunk[1])?;
        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return Err("misplaced '=' padding in base64".to_string());
            }
            out.push((a << 2) | (b >> 4));
        } else if chunk[3] == b'=' {
            if !is_last {
                return Err("misplaced '=' padding in base64".to_string());
            }
            let c = b64_val(chunk[2])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = b64_val(chunk[2])?;
            let d = b64_val(chunk[3])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Ok(out)
}

#[inline]
fn b64_val(b: u8) -> Result<u8, String> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(format!("invalid base64 byte 0x{b:02X}")),
    }
}

/// Inbound message pushed from Python to Gesso over NDJSON.
#[derive(Debug, Clone)]
pub enum InboundMsg {
    SceneUpdate {
        seq: u64,
        preserve_geometry: bool,
        doc: LiveCanvasDoc,
    },
    UpdateImage {
        key: u32,
        width: u32,
        height: u32,
        filter: ImageFilter,
        rgba: Vec<u8>,
    },
    UpdateShader {
        key: u32,
        wgsl: String,
    },
    SetCamera {
        camera: Camera2D,
        animate: bool,
    },
    Toast {
        message: String,
    },
    Error {
        message: Option<String>,
    },
    Close,
}

/// Parse one NDJSON line from Python into an `InboundMsg`.
pub fn parse_inbound_ndjson(line: &str) -> Result<InboundMsg, String> {
    let root = parse_json(line)?;
    let obj = root
        .as_object()
        .ok_or_else(|| "inbound message must be a JSON object".to_string())?;
    let ty = obj
        .get("type")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| "inbound message missing 'type'".to_string())?;
    match ty {
        "scene_update" => {
            let seq = obj.get("seq").and_then(JsonValue::as_f64).unwrap_or(0.0) as u64;
            let preserve_geometry = obj
                .get("preserve_geometry")
                .and_then(JsonValue::as_bool)
                .unwrap_or(true);
            let doc_val = obj.get("doc").unwrap_or(&root);
            let doc = parse_live_canvas_doc_value(doc_val)?;
            Ok(InboundMsg::SceneUpdate {
                seq,
                preserve_geometry,
                doc,
            })
        }
        "update_image" => {
            let key = obj
                .get("key")
                .and_then(JsonValue::as_f64)
                .ok_or_else(|| "update_image missing numeric 'key'".to_string())?
                as u32;
            let width = obj
                .get("width")
                .and_then(JsonValue::as_f64)
                .ok_or_else(|| "update_image missing 'width'".to_string())?
                as u32;
            let height = obj
                .get("height")
                .and_then(JsonValue::as_f64)
                .ok_or_else(|| "update_image missing 'height'".to_string())?
                as u32;
            let filter = match obj
                .get("filter")
                .and_then(JsonValue::as_str)
                .unwrap_or("linear")
                .to_ascii_lowercase()
                .as_str()
            {
                "nearest" => ImageFilter::Nearest,
                _ => ImageFilter::Linear,
            };
            let b64 = obj
                .get("rgba_b64")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "update_image missing 'rgba_b64'".to_string())?;
            let rgba = decode_base64(b64)?;
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|p| p.checked_mul(4))
                .ok_or_else(|| "update_image dimensions overflow".to_string())?;
            if rgba.len() != expected {
                return Err(format!(
                    "update_image key={key} byte length {} != expected {expected}",
                    rgba.len()
                ));
            }
            Ok(InboundMsg::UpdateImage {
                key,
                width,
                height,
                filter,
                rgba,
            })
        }
        "update_shader" => {
            let key = obj
                .get("key")
                .and_then(JsonValue::as_f64)
                .ok_or_else(|| "update_shader missing numeric 'key'".to_string())?
                as u32;
            let wgsl = obj
                .get("wgsl")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "update_shader missing 'wgsl'".to_string())?
                .to_string();
            Ok(InboundMsg::UpdateShader { key, wgsl })
        }
        "set_camera" => {
            let cx = obj.get("cx").and_then(JsonValue::as_f64).unwrap_or(0.0);
            let cy = obj.get("cy").and_then(JsonValue::as_f64).unwrap_or(0.0);
            let zoom = obj
                .get("zoom")
                .and_then(JsonValue::as_f64)
                .unwrap_or(1.0)
                .clamp(Camera2D::MIN_ZOOM, Camera2D::MAX_ZOOM);
            let animate = obj
                .get("animate")
                .and_then(JsonValue::as_bool)
                .unwrap_or(true);
            Ok(InboundMsg::SetCamera {
                camera: Camera2D::new([cx, cy], zoom),
                animate,
            })
        }
        "toast" => Ok(InboundMsg::Toast {
            message: obj
                .get("message")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string(),
        }),
        "error" => {
            let msg = obj
                .get("message")
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            Ok(InboundMsg::Error { message: msg })
        }
        "close" => Ok(InboundMsg::Close),
        other => Err(format!("unknown inbound message type '{other}'")),
    }
}

/// Statistics for `InboundQueue` backpressure accounting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InboundQueueStats {
    pub total_received: u64,
    pub dropped_updates: u64,
    pub high_water_mark: usize,
}

/// Bounded coalescing inbound queue: drops oldest stale `SceneUpdate`s when full while
/// preserving resource uploads (`UpdateImage`/`UpdateShader`) and `Close`.
#[derive(Debug)]
pub struct InboundQueue {
    capacity: usize,
    buf: VecDeque<InboundMsg>,
    stats: InboundQueueStats,
    eof: bool,
}

impl InboundQueue {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(4);
        Self {
            capacity: cap,
            buf: VecDeque::with_capacity(cap),
            stats: InboundQueueStats::default(),
            eof: false,
        }
    }

    pub fn push(&mut self, msg: InboundMsg) {
        self.stats.total_received += 1;
        if self.buf.len() >= self.capacity {
            if let Some(pos) = self
                .buf
                .iter()
                .position(|m| matches!(m, InboundMsg::SceneUpdate { .. }))
            {
                self.buf.remove(pos);
                self.stats.dropped_updates += 1;
            } else if matches!(msg, InboundMsg::SceneUpdate { .. }) {
                self.stats.dropped_updates += 1;
                return;
            } else if let Some(pos) = self
                .buf
                .iter()
                .position(|m| !matches!(m, InboundMsg::Close))
            {
                self.buf.remove(pos);
                self.stats.dropped_updates += 1;
            } else {
                return;
            }
        }
        self.buf.push_back(msg);
        if self.buf.len() > self.stats.high_water_mark {
            self.stats.high_water_mark = self.buf.len();
        }
    }

    pub fn drain_all(&mut self) -> Vec<InboundMsg> {
        self.buf.drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn stats(&self) -> InboundQueueStats {
        self.stats
    }

    pub fn set_eof(&mut self) {
        self.eof = true;
    }

    pub fn is_eof(&self) -> bool {
        self.eof
    }
}

/// Structured canvas event streamed from Gesso to Python over NDJSON.
#[derive(Debug, Clone, PartialEq)]
pub enum CanvasEvent {
    Ready {
        viewport: [u32; 2],
    },
    SliderChanged {
        id: String,
        value: f64,
    },
    ToggleChanged {
        id: String,
        value: bool,
    },
    ButtonClicked {
        id: String,
    },
    TextInputChanged {
        id: String,
        value: String,
        submitted: bool,
    },
    CardSelect {
        card_id: Option<String>,
    },
    CardMove {
        card_id: String,
        rect: WorldRect,
    },
    CardResize {
        card_id: String,
        rect: WorldRect,
    },
    CodeEdit {
        card_id: String,
        code: String,
    },
    EdgeChanged {
        from_id: String,
        to_id: String,
        added: bool,
    },
    CanvasClick {
        world: [f64; 2],
        screen: [f64; 2],
        card_id: Option<String>,
    },
    Key {
        key: String,
    },
    ShaderError {
        key: u32,
        error: String,
    },
    ReloadScript,
    Close,
}

impl CanvasEvent {
    /// Encode this event as a single-line UTF-8 JSON object (without trailing newline).
    pub fn to_ndjson_line(&self) -> String {
        match self {
            Self::Ready { viewport } => format!(
                "{{\"type\":\"ready\",\"protocol\":{},\"viewport\":[{},{}]}}",
                NOTEBOOK_PROTOCOL_VERSION, viewport[0], viewport[1]
            ),
            Self::SliderChanged { id, value } => format!(
                "{{\"type\":\"widget_event\",\"id\":{},\"kind\":\"slider\",\"value\":{}}}",
                encode_json_string(id),
                format_json_f64(*value)
            ),
            Self::ToggleChanged { id, value } => format!(
                "{{\"type\":\"widget_event\",\"id\":{},\"kind\":\"toggle\",\"value\":{}}}",
                encode_json_string(id),
                if *value { "true" } else { "false" }
            ),
            Self::ButtonClicked { id } => format!(
                "{{\"type\":\"widget_event\",\"id\":{},\"kind\":\"button\",\"value\":true}}",
                encode_json_string(id)
            ),
            Self::TextInputChanged {
                id,
                value,
                submitted,
            } => format!(
                "{{\"type\":\"widget_event\",\"id\":{},\"kind\":\"text_input\",\"value\":{},\"submitted\":{}}}",
                encode_json_string(id),
                encode_json_string(value),
                if *submitted { "true" } else { "false" }
            ),
            Self::CardSelect { card_id } => match card_id {
                Some(id) => format!(
                    "{{\"type\":\"card_select\",\"card_id\":{}}}",
                    encode_json_string(id)
                ),
                None => "{\"type\":\"card_select\",\"card_id\":null}".to_string(),
            },
            Self::CardMove { card_id, rect } => format!(
                "{{\"type\":\"card_move\",\"card_id\":{},\"x\":{},\"y\":{},\"w\":{},\"h\":{}}}",
                encode_json_string(card_id),
                format_json_f64(rect.x),
                format_json_f64(rect.y),
                format_json_f64(rect.w),
                format_json_f64(rect.h)
            ),
            Self::CardResize { card_id, rect } => format!(
                "{{\"type\":\"card_resize\",\"card_id\":{},\"x\":{},\"y\":{},\"w\":{},\"h\":{}}}",
                encode_json_string(card_id),
                format_json_f64(rect.x),
                format_json_f64(rect.y),
                format_json_f64(rect.w),
                format_json_f64(rect.h)
            ),
            Self::CodeEdit { card_id, code } => format!(
                "{{\"type\":\"code_edit\",\"card_id\":{},\"code\":{}}}",
                encode_json_string(card_id),
                encode_json_string(code)
            ),
            Self::EdgeChanged {
                from_id,
                to_id,
                added,
            } => format!(
                "{{\"type\":{},\"from_id\":{},\"to_id\":{}}}",
                if *added { "\"edge_add\"" } else { "\"edge_remove\"" },
                encode_json_string(from_id),
                encode_json_string(to_id)
            ),
            Self::CanvasClick {
                world,
                screen,
                card_id,
            } => {
                let cid = match card_id {
                    Some(id) => encode_json_string(id),
                    None => "null".to_string(),
                };
                format!(
                    "{{\"type\":\"canvas_click\",\"world\":[{},{}],\"screen\":[{},{}],\"card_id\":{}}}",
                    format_json_f64(world[0]),
                    format_json_f64(world[1]),
                    format_json_f64(screen[0]),
                    format_json_f64(screen[1]),
                    cid
                )
            }
            Self::Key { key } => format!(
                "{{\"type\":\"key\",\"key\":{}}}",
                encode_json_string(key)
            ),
            Self::ShaderError { key, error } => format!(
                "{{\"type\":\"shader_error\",\"key\":{},\"error\":{}}}",
                key,
                encode_json_string(error)
            ),
            Self::ReloadScript => "{\"type\":\"reload_script\"}".to_string(),
            Self::Close => "{\"type\":\"close\"}".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
struct PendingImageUpload {
    key: u32,
    width: u32,
    height: u32,
    filter: ImageFilter,
    rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
struct PendingShaderUpload {
    key: u32,
    wgsl: String,
}

/// Bidirectional interactive Python spatial notebook hook (`SPEC-016`).
pub struct NotebookHook {
    inbound: Arc<Mutex<InboundQueue>>,
    writer: Box<dyn Write + Send>,
    worker_child: Option<Child>,
    watched_script: Option<PathBuf>,
    last_script_stamp: Option<(SystemTime, u64)>,
    last_script_poll: Instant,

    widgets: Vec<NotebookWidget>,
    hovered_widget_id: Option<String>,
    focused_text_id: Option<String>,
    dragging_slider_id: Option<String>,

    extra_commands: Vec<DrawCmd>,
    image_map: HashMap<u32, ImageId>,
    shader_map: HashMap<u32, ShaderId>,
    pending_images: Vec<PendingImageUpload>,
    pending_shaders: Vec<PendingShaderUpload>,

    background: Color,
    initial_camera: Option<Camera2D>,
    pending_camera_req: Option<(Camera2D, bool)>,
    window_title: Option<String>,
    toast_message: Option<(String, Instant)>,
    last_error: Option<String>,
    update_count: u64,
    close_requested: bool,
    closed_sent: bool,
    label_name: String,
}

impl Drop for NotebookHook {
    fn drop(&mut self) {
        self.send_close_once();
        if let Some(mut child) = self.worker_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl NotebookHook {
    /// Create a bidirectional notebook hook backed by arbitrary `BufRead` + `Write` streams.
    /// Spawns a non-blocking background reader thread feeding a bounded coalescing `InboundQueue`.
    pub fn from_streams(
        reader: Box<dyn BufRead + Send>,
        writer: Box<dyn Write + Send>,
        label_name: impl Into<String>,
    ) -> (Self, SpatialWorkspace) {
        let inbound = Arc::new(Mutex::new(InboundQueue::new(DEFAULT_INBOUND_CAPACITY)));
        let inbound_bg = Arc::clone(&inbound);
        let _ = thread::Builder::new()
            .name("gesso-notebook-rx".to_string())
            .spawn(move || {
                let mut reader = reader;
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            if let Ok(mut q) = inbound_bg.lock() {
                                q.set_eof();
                            }
                            break;
                        }
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let parsed = match parse_inbound_ndjson(trimmed) {
                                Ok(msg) => msg,
                                Err(err) => InboundMsg::Error {
                                    message: Some(format!("Protocol error: {err}")),
                                },
                            };
                            if let Ok(mut q) = inbound_bg.lock() {
                                q.push(parsed);
                            }
                        }
                        Err(_) => {
                            if let Ok(mut q) = inbound_bg.lock() {
                                q.set_eof();
                            }
                            break;
                        }
                    }
                }
            });

        let mut hook = Self {
            inbound,
            writer,
            worker_child: None,
            watched_script: None,
            last_script_stamp: None,
            last_script_poll: Instant::now(),
            widgets: Vec::new(),
            hovered_widget_id: None,
            focused_text_id: None,
            dragging_slider_id: None,
            extra_commands: Vec::new(),
            image_map: HashMap::new(),
            shader_map: HashMap::new(),
            pending_images: Vec::new(),
            pending_shaders: Vec::new(),
            background: Color::from_hex(0x0B1020),
            initial_camera: None,
            pending_camera_req: None,
            window_title: None,
            toast_message: None,
            last_error: None,
            update_count: 0,
            close_requested: false,
            closed_sent: false,
            label_name: label_name.into(),
        };
        hook.send_event(&CanvasEvent::Ready {
            viewport: [1280, 720],
        });
        (hook, SpatialWorkspace::new())
    }

    /// Connect directly to this process's `stdin`/`stdout` (used by `gesso_watch --stdio` / `gesso.show(app)`).
    pub fn from_stdio() -> (Self, SpatialWorkspace) {
        let reader = Box::new(BufReader::new(std::io::stdin()));
        let writer = Box::new(std::io::stdout());
        let (mut hook, mut ws) = Self::from_streams(reader, writer, "stdio");
        let _ = hook.wait_for_initial_doc(&mut ws, Duration::from_millis(1500));
        (hook, ws)
    }

    /// Spawn a persistent Python worker (`python3 -u -m gesso._worker <script.py>`) over pipes.
    pub fn spawn_worker(
        script_path: impl Into<PathBuf>,
        python_bin: Option<String>,
        python_path: Option<PathBuf>,
    ) -> Result<(Self, SpatialWorkspace), String> {
        let script = script_path.into();
        let py = python_bin.unwrap_or_else(|| "python3".to_string());
        let mut cmd = Command::new(&py);
        cmd.arg("-u")
            .arg("-m")
            .arg("gesso._worker")
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        if let Some(dir) = python_path.or_else(locate_repo_python_dir) {
            let mut combined = dir.as_os_str().to_os_string();
            if let Ok(existing) = std::env::var("PYTHONPATH") {
                if !existing.is_empty() {
                    combined.push(":");
                    combined.push(existing);
                }
            }
            cmd.env("PYTHONPATH", combined);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn Python notebook worker '{py}': {e}"))?;
        let child_stdin = child
            .stdin
            .take()
            .ok_or_else(|| "worker missing stdin pipe".to_string())?;
        let child_stdout = child
            .stdout
            .take()
            .ok_or_else(|| "worker missing stdout pipe".to_string())?;

        let label = script
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("notebook.py")
            .to_string();
        let (mut hook, mut ws) = Self::from_streams(
            Box::new(BufReader::new(child_stdout)),
            Box::new(child_stdin),
            label,
        );
        hook.worker_child = Some(child);
        hook.last_script_stamp = file_stamp(&script);
        hook.watched_script = Some(script);
        let _ = hook.wait_for_initial_doc(&mut ws, Duration::from_millis(2000));
        Ok((hook, ws))
    }

    /// Wait up to `timeout` for the initial `SceneUpdate` from Python so title, camera, and
    /// initial cards are populated before the first frame renders.
    pub fn wait_for_initial_doc(
        &mut self,
        workspace: &mut SpatialWorkspace,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.drain_inbound(workspace, None) && self.update_count > 0 {
                return true;
            }
            if let Ok(q) = self.inbound.lock() {
                if q.is_eof() && q.is_empty() {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.update_count > 0
    }

    pub fn widgets(&self) -> &[NotebookWidget] {
        &self.widgets
    }

    pub fn update_count(&self) -> u64 {
        self.update_count
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn initial_camera(&self) -> Option<Camera2D> {
        self.initial_camera
    }

    pub fn window_title(&self) -> Option<&str> {
        self.window_title.as_deref()
    }

    pub fn inbound_stats(&self) -> InboundQueueStats {
        self.inbound
            .lock()
            .map(|q| q.stats())
            .unwrap_or_default()
    }

    pub fn mapped_image_id(&self, key: u32) -> Option<ImageId> {
        self.image_map.get(&key).copied()
    }

    pub fn mapped_shader_id(&self, key: u32) -> Option<ShaderId> {
        self.shader_map.get(&key).copied()
    }

    /// Send one structured NDJSON event line to Python.
    pub fn send_event(&mut self, event: &CanvasEvent) {
        let line = event.to_ndjson_line();
        let _ = self.writer.write_all(line.as_bytes());
        let _ = self.writer.write_all(b"\n");
        let _ = self.writer.flush();
    }

    fn send_close_once(&mut self) {
        if !self.closed_sent {
            self.closed_sent = true;
            self.send_event(&CanvasEvent::Close);
        }
    }

    /// Drain all queued inbound messages from Python and apply them to `workspace` and hook state.
    pub fn drain_inbound(
        &mut self,
        workspace: &mut SpatialWorkspace,
        status_shader: Option<ShaderId>,
    ) -> bool {
        let msgs = match self.inbound.lock() {
            Ok(mut q) => q.drain_all(),
            Err(_) => Vec::new(),
        };
        if msgs.is_empty() {
            return false;
        }
        let mut changed = false;
        for msg in msgs {
            match msg {
                InboundMsg::SceneUpdate {
                    preserve_geometry,
                    doc,
                    ..
                } => {
                    let widgets = doc.widgets.clone();
                    if preserve_geometry {
                        apply_doc_preserving_geometry(
                            workspace,
                            doc,
                            status_shader,
                            &mut self.extra_commands,
                            &mut self.background,
                            &mut self.initial_camera,
                            &mut self.window_title,
                        );
                    } else {
                        let mut new_cards = doc.cards;
                        for card in &mut new_cards {
                            if !card.live_shader_editor && card.shader_id.is_none() {
                                card.shader_id = status_shader;
                            }
                        }
                        workspace.cards = new_cards;
                        workspace.edges = doc.edges;
                        self.extra_commands = doc.extra_commands;
                        self.background = doc.background;
                        if self.initial_camera.is_none() {
                            self.initial_camera = doc.camera;
                        }
                        if doc.title.is_some() {
                            self.window_title = doc.title;
                        }
                    }
                    // Preserve active local slider/text focus cleanly while refreshing widget metadata
                    self.merge_widgets(widgets);
                    self.update_count += 1;
                    self.last_error = None;
                    changed = true;
                }
                InboundMsg::UpdateImage {
                    key,
                    width,
                    height,
                    filter,
                    rgba,
                } => {
                    // Coalesce duplicate pending uploads for the same key within one tick
                    if let Some(slot) = self.pending_images.iter_mut().find(|p| p.key == key) {
                        slot.width = width;
                        slot.height = height;
                        slot.filter = filter;
                        slot.rgba = rgba;
                    } else {
                        self.pending_images.push(PendingImageUpload {
                            key,
                            width,
                            height,
                            filter,
                            rgba,
                        });
                    }
                    changed = true;
                }
                InboundMsg::UpdateShader { key, wgsl } => {
                    if let Some(slot) = self.pending_shaders.iter_mut().find(|p| p.key == key) {
                        slot.wgsl = wgsl;
                    } else {
                        self.pending_shaders.push(PendingShaderUpload { key, wgsl });
                    }
                    changed = true;
                }
                InboundMsg::SetCamera { camera, animate } => {
                    self.pending_camera_req = Some((camera, animate));
                    changed = true;
                }
                InboundMsg::Toast { message } => {
                    if message.is_empty() {
                        self.toast_message = None;
                    } else {
                        self.toast_message =
                            Some((message, Instant::now() + Duration::from_secs(4)));
                    }
                    changed = true;
                }
                InboundMsg::Error { message } => {
                    self.last_error = message;
                    changed = true;
                }
                InboundMsg::Close => {
                    self.close_requested = true;
                    changed = true;
                }
            }
        }
        changed
    }

    fn merge_widgets(&mut self, incoming: Vec<NotebookWidget>) {
        let focused_id = self.focused_text_id.clone();
        let focused_val = focused_id.as_deref().and_then(|fid| {
            self.widgets.iter().find_map(|w| {
                if w.id == fid {
                    if let WidgetKind::TextInput { value, .. } = &w.kind {
                        return Some(value.clone());
                    }
                }
                None
            })
        });
        let dragging_id = self.dragging_slider_id.clone();
        let dragging_val = dragging_id.as_deref().and_then(|did| {
            self.widgets.iter().find_map(|w| {
                if w.id == did {
                    if let WidgetKind::Slider { value, .. } = &w.kind {
                        return Some(*value);
                    }
                }
                None
            })
        });

        self.widgets = incoming;
        if let (Some(fid), Some(val)) = (focused_id, focused_val) {
            if let Some(w) = self.widgets.iter_mut().find(|w| w.id == fid) {
                if let WidgetKind::TextInput { value, .. } = &mut w.kind {
                    *value = val;
                }
            } else {
                self.focused_text_id = None;
            }
        }
        if let (Some(did), Some(val)) = (dragging_id, dragging_val) {
            if let Some(w) = self.widgets.iter_mut().find(|w| w.id == did) {
                if let WidgetKind::Slider { value, .. } = &mut w.kind {
                    *value = val;
                }
            } else {
                self.dragging_slider_id = None;
            }
        }
    }

    /// Remap Python-assigned numeric keys in `extra_commands` onto real `GessoPipeline` IDs.
    fn remap_draw_cmd(&self, cmd: &DrawCmd) -> Option<DrawCmd> {
        match cmd {
            DrawCmd::ImageRect(ic) => {
                let real_id = self.image_map.get(&ic.image_id.0).copied()?;
                let mut cloned = *ic;
                cloned.image_id = real_id;
                Some(DrawCmd::ImageRect(cloned))
            }
            DrawCmd::ShaderRect(sc) => {
                let real_id = self.shader_map.get(&sc.shader_id.0).copied()?;
                let mut cloned = *sc;
                cloned.shader_id = real_id;
                Some(DrawCmd::ShaderRect(cloned))
            }
            other => Some(other.clone()),
        }
    }

    fn apply_slider_pointer(
        &mut self,
        widget_id: &str,
        screen_x: f64,
        vp: Viewport,
        ui_scale: f64,
    ) -> bool {
        let Some(layout) = compute_widget_panel_layout(&self.widgets, vp, ui_scale) else {
            return false;
        };
        let Some(item) = layout.items.iter().find(|it| it.id == widget_id) else {
            return false;
        };
        let [tx, _, tw, _] = item.control_rect;
        let t = if tw > 1e-6 {
            ((screen_x - tx) / tw).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let Some(widget) = self.widgets.get_mut(item.index) else {
            return false;
        };
        if let WidgetKind::Slider {
            min,
            max,
            step,
            value,
            ..
        } = &mut widget.kind
        {
            let next = quantize_slider_value(*min, *max, *step, t);
            if (next - *value).abs() > 1e-12 {
                *value = next;
                let id = widget.id.clone();
                self.send_event(&CanvasEvent::SliderChanged { id, value: next });
                return true;
            }
        }
        false
    }
}

impl CanvasHook for NotebookHook {
    fn on_tick(&mut self, workspace: &mut SpatialWorkspace, status_shader: ShaderId) -> bool {
        let mut dirty = self.drain_inbound(workspace, Some(status_shader));
        // If running a watched worker script, notify Python on file save without restarting window.
        if let Some(ref script_path) = self.watched_script {
            let now = Instant::now();
            if now.duration_since(self.last_script_poll) >= SCRIPT_WATCH_INTERVAL {
                self.last_script_poll = now;
                let cur = file_stamp(script_path);
                if cur.is_some() && cur != self.last_script_stamp {
                    self.last_script_stamp = cur;
                    self.send_event(&CanvasEvent::ReloadScript);
                    dirty = true;
                }
            }
        }
        dirty
    }

    fn on_gpu_sync(
        &mut self,
        pipeline: &mut GessoPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        workspace: &mut SpatialWorkspace,
    ) -> bool {
        let mut dirty = false;

        let images = std::mem::take(&mut self.pending_images);
        for img in images {
            let res = if let Some(&existing) = self.image_map.get(&img.key) {
                pipeline
                    .update_image(device, queue, existing, img.width, img.height, &img.rgba, img.filter)
                    .map(|()| existing)
            } else {
                pipeline.register_image(device, queue, img.width, img.height, &img.rgba, img.filter)
            };
            match res {
                Ok(id) => {
                    self.image_map.insert(img.key, id);
                    dirty = true;
                }
                Err(err) => {
                    self.last_error = Some(format!("Image #{}: {err}", img.key));
                    dirty = true;
                }
            }
        }

        let shaders = std::mem::take(&mut self.pending_shaders);
        for sh in shaders {
            let res = if let Some(&existing) = self.shader_map.get(&sh.key) {
                pipeline
                    .update_shader(device, existing, &sh.wgsl)
                    .map(|()| existing)
            } else {
                pipeline.register_shader(device, &sh.wgsl)
            };
            match res {
                Ok(id) => {
                    self.shader_map.insert(sh.key, id);
                    // Also bind any card whose live shader references this key? Cards handle their own
                    // live_shader_editor compilation, while extra_commands ShaderRects use shader_map.
                    let _ = workspace;
                    dirty = true;
                }
                Err(err) => {
                    self.last_error = Some(format!("Shader #{}: {err}", sh.key));
                    self.send_event(&CanvasEvent::ShaderError {
                        key: sh.key,
                        error: err,
                    });
                    dirty = true;
                }
            }
        }

        dirty
    }

    fn on_key(
        &mut self,
        key: &str,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        if matches!(key, "u" | "U") && self.watched_script.is_some() {
            self.send_event(&CanvasEvent::ReloadScript);
            return true;
        }
        // Forward non-reserved single-character keys to Python notebook handlers
        if !matches!(
            key,
            "r" | "R" | "1" | "2" | "3" | "+" | "=" | "-" | "h" | "H" | "," | "." | "[" | "]" | "0"
        ) {
            self.send_event(&CanvasEvent::Key {
                key: key.to_string(),
            });
            return true;
        }
        false
    }

    fn wants_text_input(&self) -> bool {
        self.focused_text_id.is_some()
    }

    fn on_text_input(
        &mut self,
        special: Option<&str>,
        text: Option<&str>,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        let Some(focused_id) = self.focused_text_id.clone() else {
            return false;
        };
        let Some(widget) = self.widgets.iter_mut().find(|w| w.id == focused_id) else {
            self.focused_text_id = None;
            return false;
        };
        let WidgetKind::TextInput { value, .. } = &mut widget.kind else {
            self.focused_text_id = None;
            return false;
        };
        match special {
            Some("Escape") => {
                self.focused_text_id = None;
                return true;
            }
            Some("Enter") => {
                let val = value.clone();
                self.focused_text_id = None;
                self.send_event(&CanvasEvent::TextInputChanged {
                    id: focused_id,
                    value: val,
                    submitted: true,
                });
                return true;
            }
            Some("Backspace") => {
                if value.pop().is_some() {
                    let val = value.clone();
                    self.send_event(&CanvasEvent::TextInputChanged {
                        id: focused_id,
                        value: val,
                        submitted: false,
                    });
                }
                return true;
            }
            _ => {}
        }
        if let Some(txt) = text {
            let mut pushed = false;
            for ch in txt.chars() {
                if !ch.is_control() {
                    value.push(ch);
                    pushed = true;
                }
            }
            if pushed {
                let val = value.clone();
                self.send_event(&CanvasEvent::TextInputChanged {
                    id: focused_id,
                    value: val,
                    submitted: false,
                });
                return true;
            }
        }
        true
    }

    fn on_pointer_move(
        &mut self,
        screen_pt: [f64; 2],
        _camera: &Camera2D,
        viewport: Viewport,
        ui_scale: f64,
        _workspace: &SpatialWorkspace,
    ) -> bool {
        if let Some(slider_id) = self.dragging_slider_id.clone() {
            return self.apply_slider_pointer(&slider_id, screen_pt[0], viewport, ui_scale);
        }
        let next_hover = compute_widget_panel_layout(&self.widgets, viewport, ui_scale)
            .and_then(|layout| layout.hit_test_control(screen_pt).map(|it| it.id.clone()));
        if next_hover != self.hovered_widget_id {
            self.hovered_widget_id = next_hover;
            return true;
        }
        false
    }

    fn on_pointer_release(&mut self) {
        self.dragging_slider_id = None;
    }

    fn on_click(
        &mut self,
        screen_pt: [f64; 2],
        _camera: &Camera2D,
        viewport: Viewport,
        ui_scale: f64,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        let Some(layout) = compute_widget_panel_layout(&self.widgets, viewport, ui_scale) else {
            self.focused_text_id = None;
            return false;
        };
        if !layout.contains_panel(screen_pt) {
            if self.focused_text_id.is_some() {
                self.focused_text_id = None;
            }
            return false;
        }
        let Some(item) = layout.hit_test_control(screen_pt).cloned() else {
            self.focused_text_id = None;
            return true;
        };
        let Some(widget) = self.widgets.get_mut(item.index) else {
            return true;
        };
        match &mut widget.kind {
            WidgetKind::Slider { .. } => {
                self.focused_text_id = None;
                let id = widget.id.clone();
                self.dragging_slider_id = Some(id.clone());
                let _ = self.apply_slider_pointer(&id, screen_pt[0], viewport, ui_scale);
            }
            WidgetKind::Toggle { value } => {
                self.focused_text_id = None;
                *value = !*value;
                let new_val = *value;
                let id = widget.id.clone();
                self.send_event(&CanvasEvent::ToggleChanged { id, value: new_val });
            }
            WidgetKind::Button { .. } => {
                self.focused_text_id = None;
                let id = widget.id.clone();
                self.send_event(&CanvasEvent::ButtonClicked { id });
            }
            WidgetKind::TextInput { .. } => {
                self.focused_text_id = Some(widget.id.clone());
            }
            WidgetKind::Label { .. } => {
                self.focused_text_id = None;
            }
        }
        true
    }

    fn on_select_card(
        &mut self,
        card_id: Option<&str>,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        self.send_event(&CanvasEvent::CardSelect {
            card_id: card_id.map(ToOwned::to_owned),
        });
        false
    }

    fn on_card_transformed(&mut self, card_id: &str, rect: WorldRect, was_resize: bool) {
        if was_resize {
            self.send_event(&CanvasEvent::CardResize {
                card_id: card_id.to_string(),
                rect,
            });
        } else {
            self.send_event(&CanvasEvent::CardMove {
                card_id: card_id.to_string(),
                rect,
            });
        }
    }

    fn on_code_edited(&mut self, card_id: &str, code: &str) {
        self.send_event(&CanvasEvent::CodeEdit {
            card_id: card_id.to_string(),
            code: code.to_string(),
        });
    }

    fn on_edge_changed(&mut self, from_id: &str, to_id: &str, added: bool) {
        self.send_event(&CanvasEvent::EdgeChanged {
            from_id: from_id.to_string(),
            to_id: to_id.to_string(),
            added,
        });
    }

    fn on_canvas_click(&mut self, world_pt: [f64; 2], screen_pt: [f64; 2], card_id: Option<&str>) {
        self.send_event(&CanvasEvent::CanvasClick {
            world: world_pt,
            screen: screen_pt,
            card_id: card_id.map(ToOwned::to_owned),
        });
    }

    fn emit_overlay(
        &self,
        scene: &mut Scene,
        camera: &Camera2D,
        viewport: Viewport,
        _time_secs: f32,
        ui_scale: f64,
    ) {
        // 1. Emit live Python extra world-space commands (with remapped GPU image/shader IDs)
        for cmd in &self.extra_commands {
            if let Some(mapped) = self.remap_draw_cmd(cmd) {
                scene.commands.push(mapped);
            }
        }

        // 2. Emit interactive Controls widget dock (screen-pinned top-left)
        if let Some(layout) = compute_widget_panel_layout(&self.widgets, viewport, ui_scale) {
            emit_widget_panel(
                scene,
                &self.widgets,
                &layout,
                camera,
                viewport,
                ui_scale,
                self.hovered_widget_id.as_deref(),
                self.focused_text_id.as_deref(),
                self.dragging_slider_id.as_deref(),
            );
        }

        // 3. Inline crimson error banner if Python callback or WGSL update reported an error
        if let Some(ref err) = self.last_error {
            let path = self
                .watched_script
                .as_deref()
                .unwrap_or_else(|| Path::new(&self.label_name));
            emit_reload_error_banner(scene, camera, viewport, ui_scale, path, err);
        }
    }

    fn hud_suffix(&self) -> Option<String> {
        if let Some((ref msg, until)) = self.toast_message {
            if Instant::now() < until {
                return Some(format!("NB · {msg}"));
            }
        }
        if self.last_error.is_some() {
            Some(format!("NB {} [ERR]", self.label_name))
        } else {
            Some(format!("NB {} #{}", self.label_name, self.update_count))
        }
    }

    fn needs_periodic_tick(&self) -> bool {
        true
    }

    fn minimap_placement(&self, viewport: Viewport, ui_scale: f64) -> Option<MinimapPlacement> {
        let Some(panel) = compute_widget_panel_layout(&self.widgets, viewport, ui_scale) else {
            return Some(MinimapPlacement::default());
        };
        let s = ui_scale.clamp(0.75, 3.5);
        let right_of_panel = panel.panel_rect[0] + panel.panel_rect[2] + 10.0 * s;
        let available_w = viewport.width as f64 - right_of_panel - 10.0 * s;
        if available_w < 130.0 {
            return None;
        }
        let max_w = (available_w).min(240.0 * s);
        let placement = MinimapPlacement {
            align_left: false,
            bottom_inset_px: 0.0,
            max_width_px: Some(max_w),
        };
        // Double-check computed minimap rect never intersects widget panel
        let probe_ws = SpatialWorkspace::new();
        let probe_cam = Camera2D::default();
        let mm = MinimapLayout::compute(&probe_ws, &probe_cam, viewport, ui_scale, placement);
        if rects_overlap(panel.panel_rect, mm.outer_rect) {
            return None;
        }
        Some(placement)
    }

    fn take_camera_request(&mut self) -> Option<(Camera2D, bool)> {
        self.pending_camera_req.take()
    }

    fn should_close(&self) -> bool {
        self.close_requested
    }

    fn background_color(&self) -> Option<Color> {
        Some(self.background)
    }

    fn on_close(&mut self) {
        self.send_close_once();
    }
}

pub(crate) fn rects_overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[0] + b[2] && a[0] + a[2] > b[0] && a[1] < b[1] + b[3] && a[1] + a[3] > b[1]
}
