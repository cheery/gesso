//! Live-reloading Python canvas watcher & headless snapshot export (`SPEC-013`).
//!
//! `PythonWatchHook` polls a Python script's file metadata (`mtime` + size), invokes
//! `python3 -m gesso._eval_script <script.py>` on load/save, updates `SpatialWorkspace`
//! in place while preserving manually dragged/resized card geometry, and renders a crisp
//! crimson inline error overlay on Python syntax/runtime errors without losing the last-known-good canvas.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use gesso_core::{
    AdapterPreference, Camera2D, Color, DrawCmd, FontFamily, HeadlessRenderer, ImageId,
    ImageRectCmd, LinearGradientRectCmd, Scene, ShaderId, ShaderRectCmd, SparklineChartCmd,
    SparklineSeries, VectorPathCmd, Viewport, WorldRect, write_scene_svg,
};
use gesso_layout::{
    CanvasCard, CanvasEdge, CardMetric, CardStatus, DrapeLayoutEngine, JsonValue, SpatialWorkspace,
    parse_json,
};

use crate::notebook::{NotebookWidget, parse_widgets_json};
use crate::{CanvasHook, hud_bar_screen_rect};

const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Parsed live canvas document produced by `python3 -m gesso._eval_script`, a JSON snapshot,
/// or a bidirectional `NotebookHook` (`SPEC-016`).
#[derive(Debug, Clone)]
pub struct LiveCanvasDoc {
    pub title: Option<String>,
    pub background: Color,
    pub camera: Option<Camera2D>,
    pub cards: Vec<CanvasCard>,
    pub edges: Vec<CanvasEdge>,
    pub extra_commands: Vec<DrawCmd>,
    pub widgets: Vec<NotebookWidget>,
}

/// Source monitored by `PythonWatchHook`: either a live `.py` script or a static `.json` snapshot.
#[derive(Debug, Clone)]
pub enum WatchSource {
    PythonScript {
        path: PathBuf,
        python_bin: String,
        python_path: Option<PathBuf>,
    },
    JsonSnapshot {
        path: PathBuf,
    },
}

impl WatchSource {
    pub fn path(&self) -> &Path {
        match self {
            Self::PythonScript { path, .. } | Self::JsonSnapshot { path } => path.as_path(),
        }
    }
}

/// `CanvasHook` powering `gesso_watch`: live hot-reload on file save + inline error overlay.
pub struct PythonWatchHook {
    source: WatchSource,
    last_stamp: Option<(SystemTime, u64)>,
    last_poll: Instant,
    reload_count: u64,
    last_error: Option<String>,
    extra_commands: Vec<DrawCmd>,
    background: Color,
    initial_camera: Option<Camera2D>,
    window_title: Option<String>,
    force_reload: bool,
}

impl PythonWatchHook {
    /// Load a live Python script (evaluating immediately) and return `(hook, initial_workspace)`.
    pub fn from_python_script(
        script_path: impl Into<PathBuf>,
        python_bin: Option<String>,
        python_path: Option<PathBuf>,
    ) -> (Self, SpatialWorkspace) {
        let path = script_path.into();
        let source = WatchSource::PythonScript {
            path,
            python_bin: python_bin.unwrap_or_else(|| "python3".to_string()),
            python_path,
        };
        Self::from_source(source)
    }

    /// Load a pre-serialized JSON canvas snapshot (from `gesso.show(...)`) and watch it for changes.
    pub fn from_json_snapshot(json_path: impl Into<PathBuf>) -> (Self, SpatialWorkspace) {
        Self::from_source(WatchSource::JsonSnapshot {
            path: json_path.into(),
        })
    }

    fn from_source(source: WatchSource) -> (Self, SpatialWorkspace) {
        let stamp = file_stamp(source.path());
        let mut hook = Self {
            source,
            last_stamp: stamp,
            last_poll: Instant::now(),
            reload_count: 0,
            last_error: None,
            extra_commands: Vec::new(),
            background: Color::from_hex(0x0B1020),
            initial_camera: None,
            window_title: None,
            force_reload: false,
        };
        let mut ws = SpatialWorkspace::new();
        let _ = hook.reload_now(&mut ws, None);
        (hook, ws)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn reload_count(&self) -> u64 {
        self.reload_count
    }

    pub fn initial_camera(&self) -> Option<Camera2D> {
        self.initial_camera
    }

    pub fn window_title(&self) -> Option<&str> {
        self.window_title.as_deref()
    }

    pub fn background(&self) -> Color {
        self.background
    }

    /// Immediately re-evaluate the watched Python script or JSON file, updating `workspace`
    /// while preserving manually dragged/resized card geometry on matching card IDs.
    /// Returns `Ok(true)` on successful reload or `Err(msg)` while preserving last-known-good state.
    pub fn reload_now(
        &mut self,
        workspace: &mut SpatialWorkspace,
        status_shader: Option<ShaderId>,
    ) -> Result<bool, String> {
        self.last_stamp = file_stamp(self.source.path());
        self.force_reload = false;
        match eval_watch_source(&self.source) {
            Ok(doc) => {
                apply_doc_preserving_geometry(workspace, doc, status_shader, &mut self.extra_commands, &mut self.background, &mut self.initial_camera, &mut self.window_title);
                self.reload_count += 1;
                self.last_error = None;
                Ok(true)
            }
            Err(err) => {
                self.last_error = Some(err.clone());
                Err(err)
            }
        }
    }
}

impl CanvasHook for PythonWatchHook {
    fn on_tick(&mut self, workspace: &mut SpatialWorkspace, status_shader: ShaderId) -> bool {
        let now = Instant::now();
        if !self.force_reload && now.duration_since(self.last_poll) < WATCH_POLL_INTERVAL {
            return false;
        }
        self.last_poll = now;
        let current_stamp = file_stamp(self.source.path());
        if self.force_reload || (current_stamp.is_some() && current_stamp != self.last_stamp) {
            let _ = self.reload_now(workspace, Some(status_shader));
            return true;
        }
        false
    }

    fn on_key(
        &mut self,
        key: &str,
        workspace: &mut SpatialWorkspace,
        status_shader: ShaderId,
    ) -> bool {
        // `U` triggers an immediate manual reload of the watched script.
        if matches!(key, "u" | "U") {
            let _ = self.reload_now(workspace, Some(status_shader));
            return true;
        }
        false
    }

    fn emit_overlay(
        &self,
        scene: &mut Scene,
        camera: &Camera2D,
        viewport: Viewport,
        _time_secs: f32,
        ui_scale: f64,
    ) {
        // Emit any custom raw Scene commands exported by the Python script
        for cmd in &self.extra_commands {
            scene.commands.push(cmd.clone());
        }

        // If the most recent reload failed, render a crisp crimson inline error banner
        // while preserving the last-known-good canvas underneath.
        if let Some(ref err) = self.last_error {
            emit_reload_error_banner(scene, camera, viewport, ui_scale, self.source.path(), err);
        }
    }

    fn hud_suffix(&self) -> Option<String> {
        let name = self
            .source
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("script.py");
        if self.last_error.is_some() {
            Some(format!("WATCH {name} [RELOAD ERR · U:retry · Ctrl+S:export]"))
        } else {
            Some(format!(
                "WATCH {name} (#{} · U:reload · Ctrl+S:PNG+SVG)",
                self.reload_count
            ))
        }
    }

    fn needs_periodic_tick(&self) -> bool {
        true
    }

    fn background_color(&self) -> Option<Color> {
        Some(self.background)
    }
}

pub(crate) fn emit_reload_error_banner(
    scene: &mut Scene,
    camera: &Camera2D,
    vp: Viewport,
    ui_scale: f64,
    script_path: &Path,
    err: &str,
) {
    let s = ui_scale.clamp(0.75, 3.5);
    let inv_z = 1.0 / camera.zoom;
    let hud = hud_bar_screen_rect(vp, s);
    let margin = 10.0 * s;
    let bx = margin;
    let by = hud[1] + hud[3] + 8.0 * s;
    let bw = (vp.width as f64 - margin * 2.0).max(260.0);
    let lines: Vec<&str> = err.lines().take(6).collect();
    let line_h = 16.0 * s;
    let bh = ((32.0 * s) + (lines.len().max(1) as f64) * line_h + 10.0 * s)
        .min(vp.height as f64 * 0.42);

    let tl = camera.screen_to_world([bx, by], vp);
    let rect = WorldRect::new(tl[0], tl[1], bw * inv_z, bh * inv_z);
    scene.push_rounded_rect(
        rect,
        8.0 * s * inv_z,
        Color::rgba(127, 29, 29, 240),
        (1.6 * s).max(1.2) * inv_z,
        Color::from_hex(0xF87171),
    );
    scene.push_clip(rect);
    let hdr_font = (13.5 * s).min(22.0);
    let title = format!(
        "LIVE RELOAD ERROR — {} (keeping last-known-good canvas)",
        script_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("script.py")
    );
    scene.push_text(
        camera.screen_to_world([bx + 12.0 * s, by + 8.0 * s], vp),
        title,
        FontFamily::Mono,
        hdr_font * inv_z,
        Color::from_hex(0xFEF2F2),
        None,
    );
    let body_font = (12.0 * s).min(19.0);
    for (i, line) in lines.iter().enumerate() {
        let ly = by + 30.0 * s + (i as f64) * line_h;
        scene.push_text(
            camera.screen_to_world([bx + 12.0 * s, ly], vp),
            *line,
            FontFamily::Mono,
            body_font * inv_z,
            Color::from_hex(0xFECACA),
            None,
        );
    }
    scene.pop_clip();
}

pub(crate) fn apply_doc_preserving_geometry(
    workspace: &mut SpatialWorkspace,
    doc: LiveCanvasDoc,
    status_shader: Option<ShaderId>,
    extra_commands_out: &mut Vec<DrawCmd>,
    bg_out: &mut Color,
    initial_camera_out: &mut Option<Camera2D>,
    title_out: &mut Option<String>,
) {
    let prev_cards: HashMap<String, CanvasCard> = workspace
        .cards
        .iter()
        .map(|c| (c.id.clone(), c.clone()))
        .collect();
    let prev_selected_id = workspace
        .selected_card
        .and_then(|i| workspace.cards.get(i))
        .map(|c| c.id.clone());

    let mut new_cards = doc.cards;
    for card in &mut new_cards {
        if let Some(prev) = prev_cards.get(&card.id) {
            card.rect = prev.rect;
            card.preserve_compiled_shader_from(prev);
        }
        if !card.live_shader_editor && card.shader_id.is_none() {
            card.shader_id = status_shader;
        }
    }

    workspace.cards = new_cards;
    workspace.edges = doc.edges;
    workspace.selected_card = prev_selected_id
        .as_deref()
        .and_then(|id| workspace.cards.iter().position(|c| c.id == id));
    workspace.editing_code_card = None;
    *extra_commands_out = doc.extra_commands;
    *bg_out = doc.background;
    if initial_camera_out.is_none() {
        *initial_camera_out = doc.camera;
    }
    if doc.title.is_some() {
        *title_out = doc.title;
    }
}

pub(crate) fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?;
    Some((mtime, meta.len()))
}

fn eval_watch_source(source: &WatchSource) -> Result<LiveCanvasDoc, String> {
    let json_text = match source {
        WatchSource::JsonSnapshot { path } => std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read snapshot {}: {e}", path.display()))?,
        WatchSource::PythonScript {
            path,
            python_bin,
            python_path,
        } => {
            let mut cmd = Command::new(python_bin);
            cmd.arg("-m").arg("gesso._eval_script").arg(path);
            let py_dir = python_path
                .clone()
                .or_else(locate_repo_python_dir);
            if let Some(dir) = py_dir {
                let mut combined = dir.as_os_str().to_os_string();
                if let Ok(existing) = std::env::var("PYTHONPATH") {
                    if !existing.is_empty() {
                        combined.push(":");
                        combined.push(existing);
                    }
                }
                cmd.env("PYTHONPATH", combined);
            }
            let out = cmd
                .output()
                .map_err(|e| format!("Failed to launch '{python_bin}': {e}"))?;
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let detail = if !stderr.is_empty() {
                    stderr
                } else if !stdout.is_empty() {
                    stdout
                } else {
                    format!("python exited with status {}", out.status)
                };
                return Err(condense_python_error(&detail));
            }
            String::from_utf8(out.stdout)
                .map_err(|e| format!("Invalid UTF-8 from python evaluator: {e}"))?
        }
    };

    parse_live_canvas_doc(&json_text)
}

pub(crate) fn locate_repo_python_dir() -> Option<PathBuf> {
    let cwd_py = PathBuf::from("python");
    if cwd_py.join("gesso").is_dir() {
        return Some(cwd_py);
    }
    let manifest_py = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../python");
    if manifest_py.join("gesso").is_dir() {
        return Some(manifest_py);
    }
    None
}

fn condense_python_error(raw: &str) -> String {
    let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() <= 6 {
        lines.join("\n")
    } else {
        lines[lines.len() - 6..].join("\n")
    }
}

/// Parse a `LiveCanvasDoc` from JSON emitted by `python3 -m gesso._eval_script` or a live notebook.
pub fn parse_live_canvas_doc(json_str: &str) -> Result<LiveCanvasDoc, String> {
    let root = parse_json(json_str)?;
    parse_live_canvas_doc_value(&root)
}

pub(crate) fn parse_live_canvas_doc_value(root: &JsonValue) -> Result<LiveCanvasDoc, String> {
    let obj = root
        .as_object()
        .ok_or_else(|| "live canvas payload must be a JSON object".to_string())?;

    let title = obj
        .get("title")
        .and_then(JsonValue::as_str)
        .map(ToOwned::to_owned);
    let background = obj
        .get("background")
        .and_then(JsonValue::as_str)
        .and_then(parse_hex_color)
        .unwrap_or_else(|| Color::from_hex(0x0B1020));

    let camera = obj.get("camera").and_then(JsonValue::as_object).and_then(|c| {
        let cx = c.get("cx")?.as_f64()?;
        let cy = c.get("cy")?.as_f64()?;
        let zoom = c.get("zoom")?.as_f64()?;
        if cx.is_finite() && cy.is_finite() && zoom.is_finite() && zoom > 0.0 {
            Some(Camera2D::new([cx, cy], zoom))
        } else {
            None
        }
    });

    let mut cards = Vec::new();
    if let Some(arr) = obj.get("cards").and_then(JsonValue::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            let co = item
                .as_object()
                .ok_or_else(|| format!("cards[{idx}] must be an object"))?;
            let id = co
                .get("id")
                .and_then(JsonValue::as_str)
                .unwrap_or("card")
                .to_string();
            let c_title = co
                .get("title")
                .and_then(JsonValue::as_str)
                .unwrap_or(&id)
                .to_string();
            let subtitle = co
                .get("subtitle")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            let x = co.get("x").and_then(JsonValue::as_f64).unwrap_or(0.0);
            let y = co.get("y").and_then(JsonValue::as_f64).unwrap_or(0.0);
            let w = co.get("w").and_then(JsonValue::as_f64).unwrap_or(360.0);
            let h = co.get("h").and_then(JsonValue::as_f64).unwrap_or(280.0);
            let status = match co
                .get("status")
                .and_then(JsonValue::as_str)
                .unwrap_or("running")
                .to_ascii_lowercase()
                .as_str()
            {
                "frozen" => CardStatus::Frozen,
                "stopped" => CardStatus::Stopped,
                "fault" | "andon" => CardStatus::Fault,
                _ => CardStatus::Running,
            };

            let mut card = CanvasCard::new(id, c_title, subtitle, WorldRect::new(x, y, w, h), status);

            if let Some(badges) = co.get("badges").and_then(JsonValue::as_array) {
                for b in badges {
                    if let Some(s) = b.as_str() {
                        card.badges.push(s.to_string());
                    }
                }
            }
            if let Some(metrics) = co.get("metrics").and_then(JsonValue::as_array) {
                for m in metrics {
                    if let Some(mo) = m.as_object() {
                        let ml = mo.get("label").and_then(JsonValue::as_str).unwrap_or("");
                        let mv = mo.get("value").and_then(JsonValue::as_str).unwrap_or("");
                        let ma = mo
                            .get("accent")
                            .and_then(JsonValue::as_str)
                            .and_then(parse_hex_color)
                            .unwrap_or_else(|| Color::from_hex(0x38BDF8));
                        card.metrics.push(CardMetric::new(ml, mv, ma));
                    }
                }
            }
            if let Some(sparks) = co.get("sparklines").and_then(JsonValue::as_array) {
                for sp in sparks {
                    if let Some(so) = sp.as_object() {
                        let sl = so.get("label").and_then(JsonValue::as_str).unwrap_or("");
                        let vals: Vec<f64> = so
                            .get("values")
                            .and_then(JsonValue::as_array)
                            .map(|a| a.iter().filter_map(JsonValue::as_f64).collect())
                            .unwrap_or_default();
                        let stroke = so
                            .get("stroke")
                            .and_then(JsonValue::as_str)
                            .and_then(parse_hex_color)
                            .unwrap_or_else(|| Color::from_hex(0x38BDF8));
                        let mut series = SparklineSeries::new(sl, vals, stroke);
                        if let Some(fill) = so
                            .get("fill")
                            .and_then(JsonValue::as_str)
                            .and_then(parse_hex_color)
                        {
                            series.fill_color = fill;
                        }
                        if let Some(sw) = so.get("width").and_then(JsonValue::as_f64) {
                            series.stroke_width = sw.max(0.5);
                        }
                        card.sparklines.push(series);
                    }
                }
            }
            if let Some(code_str) = co.get("code").and_then(JsonValue::as_str) {
                if co.get("live_shader").and_then(JsonValue::as_bool) == Some(true) {
                    card.set_shader_source(code_str);
                } else {
                    card.code_lines = code_str.lines().map(ToOwned::to_owned).collect();
                    if card.code_lines.is_empty() {
                        card.code_lines.push(String::new());
                    }
                }
            }
            cards.push(card);
        }
    }

    let mut edges = Vec::new();
    if let Some(arr) = obj.get("edges").and_then(JsonValue::as_array) {
        for item in arr {
            if let Some(eo) = item.as_object() {
                let from = eo.get("from").and_then(JsonValue::as_f64).unwrap_or(0.0) as usize;
                let to = eo.get("to").and_then(JsonValue::as_f64).unwrap_or(0.0) as usize;
                let color = eo
                    .get("color")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x38BDF8));
                let thickness = eo
                    .get("thickness")
                    .and_then(JsonValue::as_f64)
                    .unwrap_or(2.5)
                    .max(0.5);
                edges.push(CanvasEdge {
                    from,
                    to,
                    color,
                    thickness,
                });
            }
        }
    }

    let mut temp_scene = Scene::new(background);
    if let Some(arr) = obj.get("commands").and_then(JsonValue::as_array) {
        for item in arr {
            parse_scene_cmd_into(item, &mut temp_scene);
        }
    }
    let extra_commands = temp_scene.commands;

    let widgets = obj
        .get("widgets")
        .and_then(JsonValue::as_array)
        .map(|arr| parse_widgets_json(arr))
        .unwrap_or_default();

    Ok(LiveCanvasDoc {
        title,
        background,
        camera,
        cards,
        edges,
        extra_commands,
        widgets,
    })
}

fn parse_scene_cmd_into(val: &JsonValue, scene: &mut Scene) {
    let Some(o) = val.as_object() else { return };
    let Some(ty) = o.get("type").and_then(JsonValue::as_str) else {
        return;
    };
    let req_f64 = |k: &str| o.get(k).and_then(JsonValue::as_f64);
    match ty {
        "rounded_rect" => {
            let (Some(x), Some(y), Some(w), Some(h)) =
                (req_f64("x"), req_f64("y"), req_f64("w"), req_f64("h"))
            else {
                return;
            };
            scene.commands.push(DrawCmd::RoundedRect(gesso_core::RoundedRectCmd {
                rect: WorldRect::new(x, y, w, h),
                corner_radius: req_f64("r").unwrap_or(0.0).max(0.0),
                fill: o
                    .get("fill")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or(Color::TRANSPARENT),
                border_width: req_f64("bw").unwrap_or(0.0).max(0.0),
                border_color: o
                    .get("border")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or(Color::TRANSPARENT),
            }));
        }
        "drop_shadow" => {
            let (Some(x), Some(y), Some(w), Some(h)) =
                (req_f64("x"), req_f64("y"), req_f64("w"), req_f64("h"))
            else {
                return;
            };
            scene.commands.push(DrawCmd::DropShadow(gesso_core::DropShadowCmd {
                rect: WorldRect::new(x, y, w, h),
                corner_radius: req_f64("r").unwrap_or(0.0).max(0.0),
                offset: [req_f64("ox").unwrap_or(0.0), req_f64("oy").unwrap_or(8.0)],
                blur_radius: req_f64("blur").unwrap_or(16.0).max(0.0),
                spread: req_f64("spread").unwrap_or(0.0),
                color: o
                    .get("color")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::rgba(0, 0, 0, 128)),
            }));
        }
        "bezier" => {
            let pt = |k: &str| -> Option<[f64; 2]> {
                let a = o.get(k)?.as_array()?;
                Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
            };
            let (Some(p0), Some(p1), Some(p2), Some(p3)) =
                (pt("p0"), pt("p1"), pt("p2"), pt("p3"))
            else {
                return;
            };
            scene.commands.push(DrawCmd::CubicBezier(gesso_core::CubicBezierCmd {
                p0,
                p1,
                p2,
                p3,
                thickness: req_f64("thickness").unwrap_or(2.5).max(0.5),
                color: o
                    .get("color")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x38BDF8)),
                arrow_end: req_f64("arrow").unwrap_or(0.0).max(0.0),
            }));
        }
        "text" => {
            let (Some(x), Some(y), Some(text)) = (
                req_f64("x"),
                req_f64("y"),
                o.get("text").and_then(JsonValue::as_str),
            ) else {
                return;
            };
            let fam = match o.get("family").and_then(JsonValue::as_str).unwrap_or("sans") {
                "mono" => FontFamily::Mono,
                "sans_bold" => FontFamily::SansBold,
                "mono_bold" => FontFamily::MonoBold,
                _ => FontFamily::Sans,
            };
            let mw = req_f64("max_width").filter(|v| *v > 0.0);
            scene.commands.push(DrawCmd::Text(gesso_core::TextCmd {
                origin: [x, y],
                text: text.to_string(),
                family: fam,
                font_size: req_f64("size").unwrap_or(14.0).max(1.0),
                color: o
                    .get("color")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0xF8FAFC)),
                max_width: mw,
            }));
        }
        "linear_gradient_rect" => {
            let (Some(x), Some(y), Some(w), Some(h)) =
                (req_f64("x"), req_f64("y"), req_f64("w"), req_f64("h"))
            else {
                return;
            };
            scene.commands.push(DrawCmd::LinearGradientRect(LinearGradientRectCmd {
                rect: WorldRect::new(x, y, w, h),
                corner_radius: req_f64("r").unwrap_or(0.0).max(0.0),
                start_color: o
                    .get("start")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x0284C7)),
                end_color: o
                    .get("end")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x22C55E)),
                angle_deg: req_f64("angle_deg").unwrap_or(0.0),
                border_width: req_f64("bw").unwrap_or(0.0).max(0.0),
                border_color: o
                    .get("border")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or(Color::TRANSPARENT),
            }));
        }
        "image_rect" => {
            let (Some(x), Some(y), Some(w), Some(h), Some(img_id)) = (
                req_f64("x"),
                req_f64("y"),
                req_f64("w"),
                req_f64("h"),
                req_f64("image_id"),
            ) else {
                return;
            };
            let uv_rect = o
                .get("uv_rect")
                .and_then(JsonValue::as_array)
                .filter(|a| a.len() >= 4)
                .map(|a| {
                    [
                        a[0].as_f64().unwrap_or(0.0) as f32,
                        a[1].as_f64().unwrap_or(0.0) as f32,
                        a[2].as_f64().unwrap_or(1.0) as f32,
                        a[3].as_f64().unwrap_or(1.0) as f32,
                    ]
                })
                .unwrap_or([0.0, 0.0, 1.0, 1.0]);
            scene.commands.push(DrawCmd::ImageRect(ImageRectCmd {
                rect: WorldRect::new(x, y, w, h),
                corner_radius: req_f64("r").unwrap_or(0.0).max(0.0),
                image_id: ImageId(img_id as u32),
                uv_rect,
                tint: o
                    .get("tint")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::rgba(255, 255, 255, 255)),
                border_width: req_f64("bw").unwrap_or(0.0).max(0.0),
                border_color: o
                    .get("border")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or(Color::TRANSPARENT),
            }));
        }
        "shader_rect" => {
            let (Some(x), Some(y), Some(w), Some(h), Some(sid)) = (
                req_f64("x"),
                req_f64("y"),
                req_f64("w"),
                req_f64("h"),
                req_f64("shader_id"),
            ) else {
                return;
            };
            let params = o
                .get("params")
                .and_then(JsonValue::as_array)
                .filter(|a| a.len() >= 4)
                .map(|a| {
                    [
                        a[0].as_f64().unwrap_or(0.0) as f32,
                        a[1].as_f64().unwrap_or(0.0) as f32,
                        a[2].as_f64().unwrap_or(0.0) as f32,
                        a[3].as_f64().unwrap_or(0.0) as f32,
                    ]
                })
                .unwrap_or([0.0; 4]);
            scene.commands.push(DrawCmd::ShaderRect(ShaderRectCmd {
                rect: WorldRect::new(x, y, w, h),
                corner_radius: req_f64("r").unwrap_or(0.0).max(0.0),
                shader_id: ShaderId(sid as u32),
                params,
            }));
        }
        "vector_path" => {
            let points: Vec<[f64; 2]> = o
                .get("points")
                .and_then(JsonValue::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            let pa = p.as_array()?;
                            Some([pa.first()?.as_f64()?, pa.get(1)?.as_f64()?])
                        })
                        .collect()
                })
                .unwrap_or_default();
            if points.len() < 2 {
                return;
            }
            let dash_pattern: Vec<f64> = o
                .get("dash")
                .and_then(JsonValue::as_array)
                .map(|a| a.iter().filter_map(JsonValue::as_f64).collect())
                .unwrap_or_default();
            scene.commands.push(DrawCmd::VectorPath(VectorPathCmd {
                points,
                closed: o.get("closed").and_then(JsonValue::as_bool).unwrap_or(false),
                fill: o
                    .get("fill")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or(Color::TRANSPARENT),
                stroke_color: o
                    .get("stroke")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or(Color::TRANSPARENT),
                stroke_width: req_f64("stroke_width").unwrap_or(0.0).max(0.0),
                dash_pattern,
            }));
        }
        "arc" => {
            let (Some(cx), Some(cy), Some(radius), Some(start), Some(sweep)) = (
                req_f64("cx"),
                req_f64("cy"),
                req_f64("radius"),
                req_f64("start"),
                req_f64("sweep"),
            ) else {
                return;
            };
            let dash: Vec<f64> = o
                .get("dash")
                .and_then(JsonValue::as_array)
                .map(|a| a.iter().filter_map(JsonValue::as_f64).collect())
                .unwrap_or_default();
            let color = o
                .get("color")
                .and_then(JsonValue::as_str)
                .and_then(parse_hex_color)
                .unwrap_or_else(|| Color::from_hex(0x38BDF8));
            scene.push_arc(
                [cx, cy],
                radius,
                start,
                sweep,
                req_f64("stroke_width").unwrap_or(2.0).max(0.5),
                color,
                dash,
            );
        }
        "ring_sector" => {
            let (Some(cx), Some(cy), Some(inner), Some(outer), Some(start), Some(sweep)) = (
                req_f64("cx"),
                req_f64("cy"),
                req_f64("inner_radius"),
                req_f64("outer_radius"),
                req_f64("start"),
                req_f64("sweep"),
            ) else {
                return;
            };
            let fill = o
                .get("fill")
                .and_then(JsonValue::as_str)
                .and_then(parse_hex_color)
                .unwrap_or_else(|| Color::from_hex(0x38BDF8));
            let stroke = o
                .get("stroke")
                .and_then(JsonValue::as_str)
                .and_then(parse_hex_color)
                .unwrap_or(Color::TRANSPARENT);
            scene.push_ring_sector(
                [cx, cy],
                inner,
                outer,
                start,
                sweep,
                fill,
                req_f64("stroke_width").unwrap_or(0.0).max(0.0),
                stroke,
            );
        }
        "sparkline_chart" => {
            let (Some(x), Some(y), Some(w), Some(h)) =
                (req_f64("x"), req_f64("y"), req_f64("w"), req_f64("h"))
            else {
                return;
            };
            let mut series_vec = Vec::new();
            if let Some(arr) = o.get("series").and_then(JsonValue::as_array) {
                for sp in arr {
                    if let Some(so) = sp.as_object() {
                        let sl = so.get("label").and_then(JsonValue::as_str).unwrap_or("");
                        let vals: Vec<f64> = so
                            .get("values")
                            .and_then(JsonValue::as_array)
                            .map(|a| a.iter().filter_map(JsonValue::as_f64).collect())
                            .unwrap_or_default();
                        let stroke = so
                            .get("stroke")
                            .and_then(JsonValue::as_str)
                            .and_then(parse_hex_color)
                            .unwrap_or_else(|| Color::from_hex(0x38BDF8));
                        let mut s = SparklineSeries::new(sl, vals, stroke);
                        if let Some(fill) = so
                            .get("fill")
                            .and_then(JsonValue::as_str)
                            .and_then(parse_hex_color)
                        {
                            s.fill_color = fill;
                        }
                        if let Some(sw) = so.get("width").and_then(JsonValue::as_f64) {
                            s.stroke_width = sw.max(0.5);
                        }
                        series_vec.push(s);
                    }
                }
            }
            scene.commands.push(DrawCmd::SparklineChart(SparklineChartCmd {
                rect: WorldRect::new(x, y, w, h),
                corner_radius: req_f64("r").unwrap_or(8.0).max(0.0),
                background: o
                    .get("background")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x0D1526)),
                border_color: o
                    .get("border")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::from_hex(0x263449)),
                grid_color: o
                    .get("grid")
                    .and_then(JsonValue::as_str)
                    .and_then(parse_hex_color)
                    .unwrap_or_else(|| Color::rgba(148, 163, 184, 38)),
                grid_lines: req_f64("grid_lines").unwrap_or(3.0).max(0.0) as u32,
                series: series_vec,
            }));
        }
        "push_clip" => {
            let (Some(x), Some(y), Some(w), Some(h)) =
                (req_f64("x"), req_f64("y"), req_f64("w"), req_f64("h"))
            else {
                return;
            };
            scene.push_clip(WorldRect::new(x, y, w, h));
        }
        "pop_clip" => {
            scene.pop_clip();
        }
        _ => {}
    }
}

pub(crate) fn parse_hex_color(s: &str) -> Option<Color> {
    let hex = s.trim().strip_prefix('#')?;
    match hex.len() {
        6 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            Some(Color::from_hex(v))
        }
        8 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            Some(Color::rgba(
                ((v >> 24) & 0xFF) as u8,
                ((v >> 16) & 0xFF) as u8,
                ((v >> 8) & 0xFF) as u8,
                (v & 0xFF) as u8,
            ))
        }
        _ => None,
    }
}

/// Export deterministic `<stem>.png` and `<stem>.svg` snapshots headlessly into `dir`.
pub fn export_workspace_snapshot(
    dir: impl AsRef<Path>,
    stem: &str,
    workspace: &mut SpatialWorkspace,
    engine: &mut DrapeLayoutEngine,
    camera: &Camera2D,
    viewport: Viewport,
    background: Color,
) -> Result<(PathBuf, PathBuf), String> {
    let dir = dir.as_ref();
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create export dir {}: {e}", dir.display()))?;

    let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto)?;
    let status_shader = renderer.register_shader(gesso_layout::STATUS_SHADER_WGSL)?;
    for c in &mut workspace.cards {
        if !c.live_shader_editor && c.shader_id.is_none() {
            c.shader_id = Some(status_shader);
        }
    }
    let _ = workspace.compile_dirty_shaders(&mut renderer);

    let mut scene = Scene::new(background);
    workspace.solve_and_emit(engine, camera, &mut scene);

    let png_path = dir.join(format!("{stem}.png"));
    let svg_path = dir.join(format!("{stem}.svg"));
    let frame = renderer.render(&scene, camera, viewport)?;
    frame.write_png(&png_path)?;
    write_scene_svg(&svg_path, &scene, camera, viewport)?;
    Ok((png_path, svg_path))
}
