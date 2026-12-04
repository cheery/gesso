//! Thin interactive Wayland/X11 `winit` shell for Gesso.
//!
//! Strictly isolated outside `gesso-core` (enforced by `tools/gate.py` `headless_boundary`).
//! Renders directly through `gesso_core::GessoPipeline` in a single `wgpu::RenderPass`,
//! using VSync (`PresentMode::Fifo`) and paced `ControlFlow::WaitUntil`/`Wait` to keep
//! laptop CPU usage low when idle (`BUG-002`).

pub mod clipboard;
pub mod notebook;
pub mod watch;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use clipboard::Clipboard;
pub use notebook::{
    CanvasEvent, DEFAULT_INBOUND_CAPACITY, InboundMsg, InboundQueue, InboundQueueStats,
    NOTEBOOK_PROTOCOL_VERSION, NotebookHook, NotebookWidget, WidgetItemLayout, WidgetKind,
    WidgetPanelLayout, compute_widget_panel_layout, decode_base64, emit_widget_panel,
    parse_inbound_ndjson, quantize_slider_value,
};
pub use watch::{LiveCanvasDoc, PythonWatchHook, WatchSource, export_workspace_snapshot};

use gesso_core::{
    Camera2D, CameraTween, Color, FontFamily, GessoPipeline, Scene, ShaderId, Viewport, WorldRect,
};
use gesso_layout::{
    CardHitZone, DrapeLayoutEngine, LayoutMode, MinimapLayout, MinimapPlacement,
    STATUS_SHADER_WGSL, SearchPalette, SemanticTier, ShaderCompiler, SpatialWorkspace, WirePreview,
    emit_minimap, emit_search_palette, rect_from_drag_points,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

/// Idle shader animation interval (~30 Hz keeps laptop CPU quiet while smooth).
const IDLE_ANIM_INTERVAL: Duration = Duration::from_millis(33);
/// Active camera-tween frame pacing (~60 Hz, automatically stops once tween completes).
const TWEEN_FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// Double-click window on a card header to smoothly focus into Micro detail.
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(360);

/// Optional application hook allowing downstream apps (e.g. `gesso-taut`) to reuse
/// `gesso-window`'s `winit` + `wgpu` shell with custom overlays, hotkeys, and live updates.
pub trait CanvasHook {
    /// Called before each frame; return `true` if `workspace` cards/edges changed and need re-layout.
    fn on_tick(&mut self, _workspace: &mut SpatialWorkspace, _status_shader: ShaderId) -> bool {
        false
    }

    /// Handle an application-specific key press when not editing a card's code pane.
    /// Return `true` if the key was consumed (triggers re-layout + redraw).
    fn on_key(
        &mut self,
        _key: &str,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        false
    }

    /// Return `true` while an overlay text input (e.g. Taut Ops payload or Log search) has focus
    /// so `gesso-window` routes typing, `Backspace`, `Enter`, and `Esc` directly to the hook.
    fn wants_text_input(&self) -> bool {
        false
    }

    /// Handle text-input events when `wants_text_input()` is `true`.
    /// `special` is `Some("Escape" | "Enter" | "Backspace")` or `None` for printable `text`.
    fn on_text_input(
        &mut self,
        _special: Option<&str>,
        _text: Option<&str>,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        false
    }

    /// Track pointer hover over clickable overlay buttons or card controls.
    /// Return `true` if hover highlight changed and needs a redraw.
    fn on_pointer_move(
        &mut self,
        _screen_pt: [f64; 2],
        _camera: &Camera2D,
        _viewport: Viewport,
        _ui_scale: f64,
        _workspace: &SpatialWorkspace,
    ) -> bool {
        false
    }

    /// Handle a primary mouse click before canvas pan/drag.
    /// Return `true` if the click was consumed by a clickable control (triggers re-layout + redraw).
    #[allow(clippy::too_many_arguments)]
    fn on_click(
        &mut self,
        _screen_pt: [f64; 2],
        _camera: &Camera2D,
        _viewport: Viewport,
        _ui_scale: f64,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        false
    }

    /// Notified when the user selects a different card (or clears selection).
    /// Return `true` if the workspace changed and needs re-layout.
    fn on_select_card(
        &mut self,
        _card_id: Option<&str>,
        _workspace: &mut SpatialWorkspace,
        _status_shader: ShaderId,
    ) -> bool {
        false
    }

    /// Emit optional extra world- or screen-space overlays (e.g. Andon banner, review panel, pulses).
    /// `ui_scale` combines the display HiDPI `scale_factor` and the user's live UI scale adjustment.
    fn emit_overlay(
        &self,
        _scene: &mut Scene,
        _camera: &Camera2D,
        _viewport: Viewport,
        _time_secs: f32,
        _ui_scale: f64,
    ) {
    }

    /// Optional extra status text appended to the top HUD bar.
    fn hud_suffix(&self) -> Option<String> {
        None
    }

    /// Whether the hook wants periodic wakeups even if shader animation is paused (e.g. live `WATCH`).
    fn needs_periodic_tick(&self) -> bool {
        false
    }

    /// Optional minimap placement insets so the corner minimap avoids hook-specific bottom/side panels.
    /// Returning `None` temporarily hides the minimap (e.g. when a full-width HiDPI drawer is open).
    fn minimap_placement(&self, _viewport: Viewport, _ui_scale: f64) -> Option<MinimapPlacement> {
        Some(MinimapPlacement::default())
    }

    /// Optional GPU resource synchronization hook called before rendering each frame so hooks
    /// (such as bidirectional Python notebooks) can register/update live textures & shaders.
    fn on_gpu_sync(
        &mut self,
        _pipeline: &mut GessoPipeline,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _workspace: &mut SpatialWorkspace,
    ) -> bool {
        false
    }

    /// Notified when any mouse button is released (e.g. ending a slider drag).
    fn on_pointer_release(&mut self) {}

    /// Notified when a card finishes moving or resizing on pointer release.
    fn on_card_transformed(&mut self, _card_id: &str, _rect: WorldRect, _was_resize: bool) {}

    /// Notified when a card's live code buffer is edited.
    fn on_code_edited(&mut self, _card_id: &str, _code: &str) {}

    /// Notified when the user interactively connects or removes a port-to-port Bezier edge.
    fn on_edge_changed(&mut self, _from_id: &str, _to_id: &str, _added: bool) {}

    /// Notified on a canvas left-click (world point, screen point, and hit card ID if any).
    fn on_canvas_click(
        &mut self,
        _world_pt: [f64; 2],
        _screen_pt: [f64; 2],
        _card_id: Option<&str>,
    ) {
    }

    /// Optional camera jump/tween requested programmatically by the hook (`(target, animate)`).
    fn take_camera_request(&mut self) -> Option<(Camera2D, bool)> {
        None
    }

    /// Return `true` if the hook requested clean window shutdown (e.g. `{"type": "close"}`).
    fn should_close(&self) -> bool {
        false
    }

    /// Optional scene background override supplied by the hook.
    fn background_color(&self) -> Option<Color> {
        None
    }

    /// Notified once when the interactive window is shutting down.
    fn on_close(&mut self) {}
}

pub struct NoopHook;
impl CanvasHook for NoopHook {}

/// Launch options for `run_interactive_with_options`.
#[derive(Debug, Clone)]
pub struct WindowOptions {
    /// Optional JSON file path to restore on launch and auto-save on card drag/resize/exit.
    pub layout_path: Option<PathBuf>,
    /// Whether to show the interactive corner minimap initially (toggleable via `M`).
    pub show_minimap: bool,
    /// Optional directory where `Ctrl+S` PNG + SVG snapshots are written (defaults to CWD).
    pub export_dir: Option<PathBuf>,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            layout_path: None,
            show_minimap: true,
            export_dir: None,
        }
    }
}

#[derive(Debug, Clone)]
enum DragMode {
    Pan {
        last_screen: [f64; 2],
    },
    MinimapPan,
    MoveCards {
        card_indices: Vec<usize>,
        start_world: [f64; 2],
        start_rects: Vec<WorldRect>,
    },
    ResizeCard {
        card_index: usize,
        start_world: [f64; 2],
        start_size: [f64; 2],
    },
    Marquee {
        start_world: [f64; 2],
        additive: bool,
    },
    SelectCodeText {
        card_index: usize,
    },
    ConnectEdge {
        from_card: usize,
        start_world: [f64; 2],
    },
}

struct PipelineShaderCompiler<'a> {
    pipeline: &'a mut GessoPipeline,
    device: &'a wgpu::Device,
}

impl ShaderCompiler for PipelineShaderCompiler<'_> {
    fn register_shader(&mut self, wgsl_fragment_snippet: &str) -> Result<ShaderId, String> {
        self.pipeline
            .register_shader(self.device, wgsl_fragment_snippet)
    }

    fn update_shader(
        &mut self,
        shader_id: ShaderId,
        wgsl_fragment_snippet: &str,
    ) -> Result<(), String> {
        self.pipeline
            .update_shader(self.device, shader_id, wgsl_fragment_snippet)
    }
}

struct GpuSurfaceState {
    // Drop order is critical on Wayland/Vulkan (BUG-001):
    // Rust drops struct fields top-to-bottom. GPU resources (`pipeline`, `surface`,
    // `queue`, `device`) MUST drop while `window` (and its Wayland `wl_surface`)
    // is still alive; `window` MUST be the last field.
    pipeline: GessoPipeline,
    surface: wgpu::Surface<'static>,
    queue: wgpu::Queue,
    device: wgpu::Device,
    config: wgpu::SurfaceConfiguration,
    status_shader: ShaderId,
    window: Arc<Window>,
}

impl Drop for GpuSurfaceState {
    fn drop(&mut self) {
        // Wait for any in-flight GPU work to complete before destroying VkSurfaceKHR.
        self.device.poll(wgpu::Maintain::Wait);
    }
}

impl GpuSurfaceState {
    fn new(window: Arc<Window>) -> Result<Self, String> {
        pollster::block_on(Self::new_async(window))
    }

    async fn new_async(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,
            ..Default::default()
        });
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("Failed to create wgpu surface: {e}"))?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| "No compatible wgpu adapter found for window surface".to_string())?;

        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("gesso-window-device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                        .using_resolution(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            )
            .await
            .map_err(|e| format!("wgpu request_device failed: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);

        // Always use VSync-paced Fifo (guaranteed by WebGPU/Vulkan) instead of uncapped
        // Mailbox so laptop fans and CPU do not spin at 1000+ FPS (BUG-002).
        let present_mode = wgpu::PresentMode::Fifo;

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let mut pipeline = GessoPipeline::new(&device, format);
        let status_shader = pipeline.register_shader(&device, STATUS_SHADER_WGSL)?;

        Ok(Self {
            pipeline,
            surface,
            queue,
            device,
            config,
            status_shader,
            window,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }
}

pub struct InteractiveCanvasApp<H: CanvasHook = NoopHook> {
    title: String,
    weights_path: Option<String>,
    layout_path: Option<PathBuf>,
    export_dir: Option<PathBuf>,
    export_toast: Option<(String, Instant)>,
    gpu: Option<GpuSurfaceState>,
    camera: Camera2D,
    default_camera: Camera2D,
    camera_tween: Option<CameraTween>,
    workspace: SpatialWorkspace,
    engine: DrapeLayoutEngine,
    hook: H,
    use_gnn: bool,
    animate_shaders: bool,
    show_minimap: bool,
    search_palette: SearchPalette,
    clipboard: Clipboard,
    modifiers: ModifiersState,
    last_header_click: Option<(Instant, usize)>,
    last_group_click: Option<(Instant, usize)>,
    display_scale: f64,
    user_ui_scale: f64,
    user_ui_scale_override: Option<f64>,
    layout_dirty: bool,
    needs_redraw: bool,
    next_anim_frame: Instant,
    cursor_screen: [f64; 2],
    drag: Option<DragMode>,
    start_time: Instant,
    last_frame: Instant,
    fps_ema: f64,
    last_drape_us: f64,
}

impl<H: CanvasHook> InteractiveCanvasApp<H> {
    pub fn new(
        title: impl Into<String>,
        workspace: SpatialWorkspace,
        weights_path: Option<String>,
        initial_camera: Camera2D,
        hook: H,
    ) -> Self {
        Self::with_options(
            title,
            workspace,
            weights_path,
            initial_camera,
            hook,
            WindowOptions::default(),
        )
    }

    pub fn with_options(
        title: impl Into<String>,
        mut workspace: SpatialWorkspace,
        weights_path: Option<String>,
        initial_camera: Camera2D,
        hook: H,
        options: WindowOptions,
    ) -> Self {
        let mut camera = initial_camera;
        if let Some(ref lp) = options.layout_path {
            if lp.is_file() {
                match workspace.load_layout_file(lp) {
                    Ok(restored_cam) => {
                        camera = restored_cam;
                    }
                    Err(err) => {
                        eprintln!(
                            "Warning: failed to load layout {}: {err}",
                            lp.display()
                        );
                    }
                }
            }
        }
        let engine = match &weights_path {
            Some(p) if Path::new(p).is_file() => DrapeLayoutEngine::from_drap_or_fallback(p),
            _ => DrapeLayoutEngine::heuristic_only(),
        };
        let use_gnn = engine.mode() == LayoutMode::TrainedGnn;
        let env_ui_scale = std::env::var("GESSO_UI_SCALE")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(0.5, 3.0));
        let now = Instant::now();
        Self {
            title: title.into(),
            weights_path,
            layout_path: options.layout_path,
            export_dir: options.export_dir,
            export_toast: None,
            gpu: None,
            camera,
            default_camera: initial_camera,
            camera_tween: None,
            workspace,
            engine,
            hook,
            use_gnn,
            animate_shaders: true,
            show_minimap: options.show_minimap,
            search_palette: SearchPalette::new(),
            clipboard: Clipboard::new(),
            modifiers: ModifiersState::empty(),
            last_header_click: None,
            last_group_click: None,
            display_scale: 1.0,
            user_ui_scale: env_ui_scale.unwrap_or(1.25),
            user_ui_scale_override: env_ui_scale,
            layout_dirty: true,
            needs_redraw: true,
            next_anim_frame: now + IDLE_ANIM_INTERVAL,
            cursor_screen: [640.0, 360.0],
            drag: None,
            start_time: now,
            last_frame: now,
            fps_ema: 30.0,
            last_drape_us: 0.0,
        }
    }

    fn save_layout_if_configured(&self) {
        if let Some(ref lp) = self.layout_path {
            if let Err(err) = self.workspace.save_layout_file(lp, &self.camera) {
                eprintln!("Warning: failed to save layout {}: {err}", lp.display());
            }
        }
    }

    /// Export the current viewport as deterministic HiDPI PNG + vector SVG (`Ctrl+S`).
    fn export_snapshot_png_and_svg(&mut self) {
        let dir = self
            .export_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        if let Err(err) = std::fs::create_dir_all(&dir) {
            self.export_toast = Some((format!("Export error: {err}"), Instant::now() + Duration::from_secs(4)));
            return;
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let stem = format!("gesso-snapshot-{ts}");
        let png_path = dir.join(format!("{stem}.png"));
        let svg_path = dir.join(format!("{stem}.svg"));

        let time_secs = Instant::now().duration_since(self.start_time).as_secs_f32();
        let ui_scale = self.effective_ui_scale();
        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let vp = Viewport::new(gpu.config.width, gpu.config.height);
        let mut scene = Scene::new(Color::from_hex(0x0B1020));
        if self.layout_dirty {
            self.last_drape_us = self.workspace.solve_all(&mut self.engine, &self.camera);
            self.layout_dirty = false;
        }
        self.workspace.emit_cached(&mut scene);
        self.hook
            .emit_overlay(&mut scene, &self.camera, vp, time_secs, ui_scale);

        let png_res = gpu
            .pipeline
            .render_offscreen_rgba(&gpu.device, &gpu.queue, &scene, &self.camera, vp, time_secs)
            .and_then(|frame| frame.write_png(&png_path));
        let svg_res = gesso_core::write_scene_svg(&svg_path, &scene, &self.camera, vp);

        let msg = match (png_res, svg_res) {
            (Ok(()), Ok(())) => format!("Saved {stem}.png + .svg"),
            (Err(e), _) => format!("PNG export failed: {e}"),
            (_, Err(e)) => format!("SVG export failed: {e}"),
        };
        eprintln!("{msg}");
        self.export_toast = Some((msg, Instant::now() + Duration::from_secs(4)));
        self.needs_redraw = true;
    }

    fn start_camera_tween(&mut self, target: Camera2D, duration_s: f64) {
        self.camera_tween = Some(CameraTween::new(self.camera, target, duration_s));
        self.last_frame = Instant::now();
        self.needs_redraw = true;
    }

    fn fit_all_cards(&mut self) {
        let Some(bounds) = self.workspace.bounds() else {
            return;
        };
        let vp = self.viewport();
        let pad = 64.0 * self.effective_ui_scale().min(1.5);
        let target = Camera2D::fit_bounds(bounds, vp, pad, 1.5);
        self.start_camera_tween(target, 0.28);
    }

    fn focus_card(&mut self, card_index: usize) {
        let Some(card) = self.workspace.cards.get(card_index) else {
            return;
        };
        let rect = card.rect;
        let card_id = card.id.clone();
        let prev_selected = self.workspace.selected_card;
        self.workspace.selected_card = Some(card_index);
        self.workspace.editing_code_card = None;
        if prev_selected != self.workspace.selected_card {
            if let Some(gpu) = &self.gpu {
                if self
                    .hook
                    .on_select_card(Some(&card_id), &mut self.workspace, gpu.status_shader)
                {
                    self.layout_dirty = true;
                }
            }
        }
        let vp = self.viewport();
        let pad = 72.0 * self.effective_ui_scale().min(1.5);
        let mut target = Camera2D::fit_bounds(rect, vp, pad, 1.85);
        // Ensure zoom reaches Micro detail cleanly when card width is modest
        let micro_min_zoom = (444.0 / rect.w.max(180.0)).min(1.85);
        if target.zoom < micro_min_zoom {
            target.zoom = micro_min_zoom;
        }
        self.start_camera_tween(target, 0.28);
    }

    fn effective_ui_scale(&self) -> f64 {
        (self.display_scale * self.user_ui_scale).clamp(0.75, 3.5)
    }

    fn default_user_scale_for_dpi(display_scale: f64) -> f64 {
        // Keep auxiliary overlay text ~2x larger than unscaled 10-12 px across both 1x and HiDPI.
        if display_scale <= 1.25 { 1.35 } else { 1.05 }
    }

    fn adjust_ui_scale(&mut self, delta: f64) {
        self.user_ui_scale = (self.user_ui_scale + delta).clamp(0.5, 2.5);
        self.needs_redraw = true;
    }

    fn toggle_layout_mode(&mut self) {
        if self.use_gnn {
            self.engine = DrapeLayoutEngine::heuristic_only();
            self.use_gnn = false;
        } else if let Some(p) = &self.weights_path {
            self.engine = DrapeLayoutEngine::from_drap_or_fallback(p);
            self.use_gnn = self.engine.mode() == LayoutMode::TrainedGnn;
        }
        self.layout_dirty = true;
        self.needs_redraw = true;
    }

    fn compile_dirty_shaders(&mut self) -> bool {
        let Some(gpu) = &mut self.gpu else {
            return false;
        };
        let mut compiler = PipelineShaderCompiler {
            pipeline: &mut gpu.pipeline,
            device: &gpu.device,
        };
        let outcomes = self.workspace.compile_dirty_shaders(&mut compiler);
        !outcomes.is_empty()
    }

    fn viewport(&self) -> Viewport {
        if let Some(gpu) = &self.gpu {
            Viewport::new(gpu.config.width, gpu.config.height)
        } else {
            Viewport::new(1280, 720)
        }
    }

    fn render_frame(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f64().max(1e-5);
        self.last_frame = now;
        let inst_fps = (1.0 / dt).clamp(1.0, 240.0);
        self.fps_ema = self.fps_ema * 0.85 + inst_fps * 0.15;

        let mut tween_active = false;
        if let Some(mut tween) = self.camera_tween {
            self.camera = tween.advance(dt.min(0.05));
            self.layout_dirty = true;
            if tween.is_finished() {
                self.camera_tween = None;
            } else {
                self.camera_tween = Some(tween);
                tween_active = true;
            }
        }

        let ui_scale = self.effective_ui_scale();
        if let Some((target_cam, animate)) = self.hook.take_camera_request() {
            if animate {
                self.start_camera_tween(target_cam, 0.25);
                tween_active = true;
            } else {
                self.camera_tween = None;
                self.camera = target_cam;
                self.layout_dirty = true;
            }
        }
        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let status_shader = gpu.status_shader;
        if self.hook.on_tick(&mut self.workspace, status_shader) {
            self.layout_dirty = true;
            // Compile any live WGSL shader cards introduced or updated during hot-reload.
            let mut compiler = PipelineShaderCompiler {
                pipeline: &mut gpu.pipeline,
                device: &gpu.device,
            };
            let _ = self.workspace.compile_dirty_shaders(&mut compiler);
        }
        if self.hook.on_gpu_sync(
            &mut gpu.pipeline,
            &gpu.device,
            &gpu.queue,
            &mut self.workspace,
        ) {
            self.layout_dirty = true;
        }

        let vp = Viewport::new(gpu.config.width, gpu.config.height);
        let time_secs = now.duration_since(self.start_time).as_secs_f32();

        let bg = self
            .hook
            .background_color()
            .unwrap_or_else(|| Color::from_hex(0x0B1020));
        let mut scene = Scene::new(bg);
        if self.workspace.cards.len() >= 64 {
            if self.layout_dirty {
                let (solve_us, _) =
                    self.workspace.solve_visible(&mut self.engine, &self.camera, vp);
                self.last_drape_us = solve_us;
                self.layout_dirty = false;
            }
            let _ = self.workspace.emit_visible(&self.camera, vp, &mut scene);
        } else {
            if self.layout_dirty {
                self.last_drape_us = self.workspace.solve_all(&mut self.engine, &self.camera);
                self.layout_dirty = false;
            }
            self.workspace.emit_cached(&mut scene);
        }
        self.hook
            .emit_overlay(&mut scene, &self.camera, vp, time_secs, ui_scale);

        if self.show_minimap {
            if let Some(placement) = self.hook.minimap_placement(vp, ui_scale) {
                let _ =
                    emit_minimap(&mut scene, &self.workspace, &self.camera, vp, ui_scale, placement);
            }
        }
        if self.search_palette.open {
            let _ = emit_search_palette(
                &mut scene,
                &self.search_palette,
                &self.workspace.cards,
                &self.camera,
                vp,
                ui_scale,
            );
        }

        let active_toast = self
            .export_toast
            .as_ref()
            .filter(|(_, until)| Instant::now() < *until)
            .map(|(msg, _)| msg.clone());
        let extra_hud = active_toast.or_else(|| self.hook.hud_suffix());
        emit_hud(
            &mut scene,
            &self.camera,
            vp,
            self.fps_ema,
            self.last_drape_us,
            self.engine.mode(),
            self.animate_shaders,
            ui_scale,
            &self.workspace,
            extra_hud.as_deref(),
        );

        let frame = match gpu.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(wgpu::SurfaceError::Timeout) => return,
            Err(wgpu::SurfaceError::OutOfMemory) => {
                eprintln!("wgpu surface out of memory");
                return;
            }
            Err(wgpu::SurfaceError::Other) => return,
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gesso-window-encoder"),
            });

        if let Err(err) = gpu.pipeline.encode_scene(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &view,
            &scene,
            &self.camera,
            vp,
            time_secs,
        ) {
            eprintln!("Gesso encode_scene error: {err}");
            return;
        }

        gpu.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
        self.needs_redraw = tween_active;
        self.next_anim_frame = Instant::now()
            + if tween_active {
                TWEEN_FRAME_INTERVAL
            } else {
                IDLE_ANIM_INTERVAL
            };
    }
}

impl<H: CanvasHook> ApplicationHandler for InteractiveCanvasApp<H> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create winit window"),
        );
        self.display_scale = window.scale_factor().clamp(1.0, 4.0);
        if let Some(ov) = self.user_ui_scale_override {
            self.user_ui_scale = ov;
        } else {
            self.user_ui_scale = Self::default_user_scale_for_dpi(self.display_scale);
        }
        let gpu = GpuSurfaceState::new(window.clone()).expect("failed to init wgpu surface");
        let shader_id = gpu.status_shader;
        for card in &mut self.workspace.cards {
            if !card.live_shader_editor && card.shader_id.is_none() {
                card.shader_id = Some(shader_id);
            }
        }
        self.gpu = Some(gpu);
        self.compile_dirty_shaders();
        self.layout_dirty = true;
        self.needs_redraw = true;
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                self.save_layout_if_configured();
                self.hook.on_close();
                // Release Vulkan surface before winit tears down the Wayland display (BUG-001).
                self.gpu = None;
                event_loop.exit();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.needs_redraw = true;
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.display_scale = scale_factor.clamp(1.0, 4.0);
                self.needs_redraw = true;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let new_screen = [position.x, position.y];
                let vp = self.viewport();
                if let Some(drag) = self.drag.as_mut() {
                    match drag {
                        DragMode::Pan { last_screen } => {
                            self.camera_tween = None;
                            let delta = [
                                new_screen[0] - last_screen[0],
                                new_screen[1] - last_screen[1],
                            ];
                            self.camera.pan_screen(delta);
                            *last_screen = new_screen;
                            self.needs_redraw = true;
                        }
                        DragMode::MinimapPan => {
                            self.camera_tween = None;
                            let ui_scale = self.effective_ui_scale();
                            if let Some(placement) = self.hook.minimap_placement(vp, ui_scale) {
                                let minimap = MinimapLayout::compute(
                                    &self.workspace,
                                    &self.camera,
                                    vp,
                                    ui_scale,
                                    placement,
                                );
                                self.camera.center =
                                    minimap.screen_to_world_clamped(new_screen[0], new_screen[1]);
                                self.needs_redraw = true;
                            }
                        }
                        DragMode::MoveCards {
                            card_indices,
                            start_world,
                            start_rects,
                        } => {
                            let cur_world = self.camera.screen_to_world(new_screen, vp);
                            let raw_dx = cur_world[0] - start_world[0];
                            let raw_dy = cur_world[1] - start_world[1];

                            // Compute collective unsnapped bounding box so snapping stays drift-free
                            let raw_bounds = start_rects.iter().copied().map(|r| {
                                WorldRect::new(r.x + raw_dx, r.y + raw_dy, r.w, r.h)
                            }).reduce(|a, b| a.union(b));

                            let (snap_dx, snap_dy) = if !self.modifiers.alt_key() {
                                if let Some(rb) = raw_bounds {
                                    let snap = self.workspace.compute_snap_for_indices(
                                        card_indices,
                                        rb,
                                        self.camera.zoom,
                                    );
                                    self.workspace.active_snap_guides = snap.guides;
                                    (snap.dx, snap.dy)
                                } else {
                                    self.workspace.active_snap_guides.clear();
                                    (0.0, 0.0)
                                }
                            } else {
                                self.workspace.active_snap_guides.clear();
                                (0.0, 0.0)
                            };

                            for (&idx, &orig) in card_indices.iter().zip(start_rects.iter()) {
                                if let Some(card) = self.workspace.cards.get_mut(idx) {
                                    card.rect.x = orig.x + raw_dx + snap_dx;
                                    card.rect.y = orig.y + raw_dy + snap_dy;
                                }
                            }
                            self.layout_dirty = true;
                            self.needs_redraw = true;
                        }
                        DragMode::ResizeCard {
                            card_index,
                            start_world,
                            start_size,
                        } => {
                            let cur_world = self.camera.screen_to_world(new_screen, vp);
                            if let Some(card) = self.workspace.cards.get_mut(*card_index) {
                                card.resize_to(
                                    start_size[0] + (cur_world[0] - start_world[0]),
                                    start_size[1] + (cur_world[1] - start_world[1]),
                                );
                            }
                            self.layout_dirty = true;
                            self.needs_redraw = true;
                        }
                        DragMode::Marquee {
                            start_world,
                            additive,
                        } => {
                            let cur_world = self.camera.screen_to_world(new_screen, vp);
                            let rect = rect_from_drag_points(*start_world, cur_world);
                            self.workspace.active_marquee = Some(rect);
                            let _ = self.workspace.select_in_marquee(rect, *additive);
                            self.needs_redraw = true;
                        }
                        DragMode::SelectCodeText { card_index } => {
                            let cur_world = self.camera.screen_to_world(new_screen, vp);
                            if let Some(card) = self.workspace.cards.get_mut(*card_index) {
                                let _ = card.extend_selection_to_world_point(cur_world);
                            }
                            self.needs_redraw = true;
                        }
                        DragMode::ConnectEdge {
                            from_card,
                            start_world,
                        } => {
                            let cur_world = self.camera.screen_to_world(new_screen, vp);
                            let snapped_target =
                                self.workspace.hit_test_input_port(cur_world, *from_card);
                            let end = snapped_target
                                .and_then(|ti| self.workspace.cards.get(ti))
                                .map(|c| c.input_port_world())
                                .unwrap_or(cur_world);
                            self.workspace.active_wire_preview = Some(WirePreview {
                                from_card: *from_card,
                                start: *start_world,
                                end,
                                snapped_target,
                            });
                            self.needs_redraw = true;
                        }
                    }
                } else {
                    let ui_scale = self.effective_ui_scale();
                    if self.hook.on_pointer_move(
                        new_screen,
                        &self.camera,
                        vp,
                        ui_scale,
                        &self.workspace,
                    ) {
                        self.needs_redraw = true;
                    }
                }
                self.cursor_screen = new_screen;
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => {
                    let vp = self.viewport();
                    let ui_scale = self.effective_ui_scale();
                    let status_shader = self.gpu.as_ref().map(|g| g.status_shader);

                    // 1. If search palette is open, handle row click or click-outside dismiss
                    if self.search_palette.open {
                        let mut dummy = Scene::default();
                        let pal_layout = emit_search_palette(
                            &mut dummy,
                            &self.search_palette,
                            &self.workspace.cards,
                            &self.camera,
                            vp,
                            ui_scale,
                        );
                        if let Some(card_idx) = pal_layout.hit_test_row(self.cursor_screen) {
                            self.search_palette.close();
                            self.focus_card(card_idx);
                        } else if !pal_layout.contains_modal(self.cursor_screen) {
                            self.search_palette.close();
                        }
                        self.drag = None;
                        self.needs_redraw = true;
                        return;
                    }

                    // 2. Minimap click-to-pan / drag-to-pan
                    if self.show_minimap {
                        if let Some(placement) = self.hook.minimap_placement(vp, ui_scale) {
                            let minimap = MinimapLayout::compute(
                                &self.workspace,
                                &self.camera,
                                vp,
                                ui_scale,
                                placement,
                            );
                            if let Some(world_pt) =
                                minimap.screen_to_world(self.cursor_screen[0], self.cursor_screen[1])
                            {
                                self.camera_tween = None;
                                self.camera.center = world_pt;
                                self.drag = Some(DragMode::MinimapPan);
                                self.needs_redraw = true;
                                return;
                            }
                        }
                    }

                    // 3. Hook overlay / card pill clicks
                    if let Some(shader) = status_shader {
                        if self.hook.on_click(
                            self.cursor_screen,
                            &self.camera,
                            vp,
                            ui_scale,
                            &mut self.workspace,
                            shader,
                        ) {
                            self.drag = None;
                            self.layout_dirty = true;
                            self.needs_redraw = true;
                            return;
                        }
                    }

                    let prev_selected = self.workspace.selected_card;
                    let world_pt = self.camera.screen_to_world(self.cursor_screen, vp);
                    let shift = self.modifiers.shift_key();
                    let mut clicked_card_id: Option<String> = None;
                    if let Some(hit) = self.workspace.hit_test(world_pt) {
                        clicked_card_id = self
                            .workspace
                            .cards
                            .get(hit.card_index)
                            .map(|c| c.id.clone());
                        match hit.zone {
                            CardHitZone::ResizeHandle => {
                                self.last_header_click = None;
                                self.workspace.select_single(hit.card_index);
                                self.workspace.editing_code_card = None;
                                let r = self.workspace.cards[hit.card_index].rect;
                                self.drag = Some(DragMode::ResizeCard {
                                    card_index: hit.card_index,
                                    start_world: world_pt,
                                    start_size: [r.w, r.h],
                                });
                            }
                            CardHitZone::CodePane
                                if !self.workspace.cards[hit.card_index].read_only_code =>
                            {
                                self.last_header_click = None;
                                let was_editing = self.workspace.editing_code_card == Some(hit.card_index);
                                self.workspace.select_single(hit.card_index);
                                self.workspace.editing_code_card = Some(hit.card_index);
                                if shift && was_editing {
                                    let _ = self.workspace.cards[hit.card_index]
                                        .extend_selection_to_world_point(world_pt);
                                } else {
                                    let _ = self.workspace.cards[hit.card_index]
                                        .place_cursor_at_world_point(world_pt);
                                }
                                self.drag = Some(DragMode::SelectCodeText {
                                    card_index: hit.card_index,
                                });
                            }
                            CardHitZone::Header => {
                                self.workspace.editing_code_card = None;
                                if shift {
                                    self.last_header_click = None;
                                    self.workspace.toggle_select(hit.card_index);
                                    let sel = self.workspace.selected_indices();
                                    if sel.contains(&hit.card_index) {
                                        let rects = sel.iter().map(|&i| self.workspace.cards[i].rect).collect();
                                        self.drag = Some(DragMode::MoveCards {
                                            card_indices: sel,
                                            start_world: world_pt,
                                            start_rects: rects,
                                        });
                                    } else {
                                        self.drag = None;
                                    }
                                } else {
                                    if !self.workspace.is_card_selected(hit.card_index) {
                                        self.workspace.select_single(hit.card_index);
                                    } else {
                                        self.workspace.selected_card = Some(hit.card_index);
                                    }
                                    let now = Instant::now();
                                    let is_double = self
                                        .last_header_click
                                        .is_some_and(|(t, idx)| {
                                            idx == hit.card_index
                                                && now.duration_since(t) <= DOUBLE_CLICK_WINDOW
                                        });
                                    if is_double {
                                        self.last_header_click = None;
                                        self.drag = None;
                                        self.focus_card(hit.card_index);
                                    } else {
                                        self.last_header_click = Some((now, hit.card_index));
                                        let sel = self.workspace.selected_indices();
                                        let rects = sel.iter().map(|&i| self.workspace.cards[i].rect).collect();
                                        self.drag = Some(DragMode::MoveCards {
                                            card_indices: sel,
                                            start_world: world_pt,
                                            start_rects: rects,
                                        });
                                    }
                                }
                            }
                            CardHitZone::OutputPort => {
                                self.last_header_click = None;
                                self.workspace.editing_code_card = None;
                                let start_world = self.workspace.cards[hit.card_index].output_port_world();
                                self.workspace.active_wire_preview = Some(WirePreview {
                                    from_card: hit.card_index,
                                    start: start_world,
                                    end: world_pt,
                                    snapped_target: None,
                                });
                                self.drag = Some(DragMode::ConnectEdge {
                                    from_card: hit.card_index,
                                    start_world,
                                });
                            }
                            CardHitZone::CodePane | CardHitZone::Body | CardHitZone::InputPort => {
                                self.last_header_click = None;
                                self.workspace.editing_code_card = None;
                                if shift {
                                    self.workspace.toggle_select(hit.card_index);
                                } else if !self.workspace.is_card_selected(hit.card_index) {
                                    self.workspace.select_single(hit.card_index);
                                } else {
                                    self.workspace.selected_card = Some(hit.card_index);
                                }
                                let sel = self.workspace.selected_indices();
                                if sel.contains(&hit.card_index) {
                                    let rects = sel.iter().map(|&i| self.workspace.cards[i].rect).collect();
                                    self.drag = Some(DragMode::MoveCards {
                                        card_indices: sel,
                                        start_world: world_pt,
                                        start_rects: rects,
                                    });
                                } else {
                                    self.drag = None;
                                }
                            }
                        }
                    } else if let Some(group_idx) = self.workspace.hit_test_group_header(world_pt) {
                        self.last_header_click = None;
                        self.workspace.editing_code_card = None;
                        let now = Instant::now();
                        let is_double = self.last_group_click.is_some_and(|(t, idx)| {
                            idx == group_idx && now.duration_since(t) <= DOUBLE_CLICK_WINDOW
                        });
                        if is_double {
                            self.last_group_click = None;
                            self.drag = None;
                            if let Some(gb) = self.workspace.group_bounds(group_idx) {
                                let target = Camera2D::fit_bounds(gb, vp, 48.0, 1.4);
                                self.start_camera_tween(target, 0.25);
                            }
                        } else {
                            self.last_group_click = Some((now, group_idx));
                            let members = self.workspace.group_member_indices(group_idx);
                            self.workspace.selected_cards = members.clone();
                            self.workspace.selected_card = members.last().copied();
                            let rects = members
                                .iter()
                                .map(|&i| self.workspace.cards[i].rect)
                                .collect();
                            self.drag = Some(DragMode::MoveCards {
                                card_indices: members,
                                start_world: world_pt,
                                start_rects: rects,
                            });
                        }
                    } else if shift {
                        self.last_header_click = None;
                        self.last_group_click = None;
                        self.camera_tween = None;
                        self.workspace.editing_code_card = None;
                        let additive = self.modifiers.control_key() || self.modifiers.super_key();
                        if !additive {
                            self.workspace.clear_selection();
                        }
                        self.workspace.active_marquee =
                            Some(WorldRect::new(world_pt[0], world_pt[1], 0.0, 0.0));
                        self.drag = Some(DragMode::Marquee {
                            start_world: world_pt,
                            additive,
                        });
                    } else {
                        self.last_header_click = None;
                        self.last_group_click = None;
                        self.camera_tween = None;
                        self.workspace.clear_selection();
                        self.workspace.editing_code_card = None;
                        self.drag = Some(DragMode::Pan {
                            last_screen: self.cursor_screen,
                        });
                    }
                    self.hook.on_canvas_click(
                        world_pt,
                        self.cursor_screen,
                        clicked_card_id.as_deref(),
                    );
                    if self.workspace.selected_card != prev_selected {
                        if let Some(shader) = status_shader {
                            let selected_id = self
                                .workspace
                                .selected_card
                                .and_then(|i| self.workspace.cards.get(i))
                                .map(|c| c.id.clone());
                            if self.hook.on_select_card(
                                selected_id.as_deref(),
                                &mut self.workspace,
                                shader,
                            ) {
                                self.layout_dirty = true;
                            }
                        }
                    }
                    self.needs_redraw = true;
                }
                (MouseButton::Middle, ElementState::Pressed) => {
                    self.camera_tween = None;
                    self.drag = Some(DragMode::Pan {
                        last_screen: self.cursor_screen,
                    });
                }
                (_, ElementState::Released) => {
                    self.hook.on_pointer_release();
                    self.workspace.active_snap_guides.clear();
                    self.workspace.active_marquee = None;
                    let preview = self.workspace.active_wire_preview.take();
                    if let Some(drag) = self.drag.take() {
                        match drag {
                            DragMode::MoveCards { card_indices, .. } => {
                                for idx in card_indices {
                                    if let Some(c) = self.workspace.cards.get(idx) {
                                        self.hook.on_card_transformed(&c.id, c.rect, false);
                                    }
                                }
                                self.save_layout_if_configured();
                                self.needs_redraw = true;
                            }
                            DragMode::ResizeCard { card_index, .. } => {
                                if let Some(c) = self.workspace.cards.get(card_index) {
                                    self.hook.on_card_transformed(&c.id, c.rect, true);
                                }
                                self.save_layout_if_configured();
                                self.needs_redraw = true;
                            }
                            DragMode::ConnectEdge { from_card, .. } => {
                                let vp = self.viewport();
                                let world_pt = self.camera.screen_to_world(self.cursor_screen, vp);
                                let target = preview
                                    .and_then(|p| p.snapped_target)
                                    .or_else(|| {
                                        self.workspace
                                            .hit_test(world_pt)
                                            .map(|h| h.card_index)
                                            .filter(|&ti| ti != from_card)
                                    });
                                if let Some(to_card) = target {
                                    if let Some(added) = self.workspace.connect_or_toggle_edge(
                                        from_card,
                                        to_card,
                                        Color::from_hex(0x38BDF8),
                                        3.0,
                                    ) {
                                        let from_id = self.workspace.cards[from_card].id.clone();
                                        let to_id = self.workspace.cards[to_card].id.clone();
                                        self.hook.on_edge_changed(&from_id, &to_id, added);
                                        self.save_layout_if_configured();
                                    }
                                }
                                self.needs_redraw = true;
                            }
                            DragMode::Marquee { .. } => {
                                self.needs_redraw = true;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let scroll_y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(pos) => pos.y / 60.0,
                };
                if scroll_y.abs() > 1e-6 {
                    let vp = self.viewport();
                    // Scroll overflowing Micro CodePanes vertically when hovered (unless Ctrl is held to zoom).
                    if !self.modifiers.control_key() && !self.modifiers.super_key() {
                        let world_pt = self.camera.screen_to_world(self.cursor_screen, vp);
                        if let Some(hit) = self.workspace.hit_test(world_pt) {
                            if hit.zone == CardHitZone::CodePane
                                && self.workspace.cards[hit.card_index].code_has_vertical_overflow()
                            {
                                let step = if scroll_y > 0.0 {
                                    -(scroll_y.ceil().max(1.0) as isize)
                                } else {
                                    (-scroll_y).ceil().max(1.0) as isize
                                };
                                self.workspace.cards[hit.card_index].scroll_code_by(step * 2);
                                self.needs_redraw = true;
                                return;
                            }
                        }
                    }
                    self.camera_tween = None;
                    let factor = 1.12_f64.powf(scroll_y);
                    self.camera.zoom_at(self.cursor_screen, factor, vp);
                    self.layout_dirty = true;
                    self.needs_redraw = true;
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        text,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => {
                // Ctrl+S / Super+S exports a deterministic PNG + vector SVG snapshot globally
                if (self.modifiers.control_key() || self.modifiers.super_key())
                    && matches!(logical_key.as_ref(), Key::Character("s") | Key::Character("S"))
                    && !self.search_palette.open
                {
                    self.export_snapshot_png_and_svg();
                    return;
                }

                // Ctrl+K / Super+K toggles the card search/jump palette globally
                if (self.modifiers.control_key() || self.modifiers.super_key())
                    && matches!(logical_key.as_ref(), Key::Character("k") | Key::Character("K"))
                {
                    if self.search_palette.open {
                        self.search_palette.close();
                    } else {
                        self.workspace.editing_code_card = None;
                        self.search_palette.open();
                    }
                    self.needs_redraw = true;
                    return;
                }

                // Route all keystrokes into the Search Palette while it is open
                if self.search_palette.open {
                    match &logical_key {
                        Key::Named(NamedKey::Escape) => {
                            self.search_palette.close();
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            let n =
                                SearchPalette::filter(&self.workspace.cards, &self.search_palette.query)
                                    .len();
                            self.search_palette.move_selection(-1, n);
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            let n =
                                SearchPalette::filter(&self.workspace.cards, &self.search_palette.query)
                                    .len();
                            self.search_palette.move_selection(1, n);
                        }
                        Key::Named(NamedKey::Enter) => {
                            if let Some(card_idx) =
                                self.search_palette.selected_card_index(&self.workspace.cards)
                            {
                                self.search_palette.close();
                                self.focus_card(card_idx);
                            } else {
                                self.search_palette.close();
                            }
                        }
                        Key::Named(NamedKey::Backspace) => {
                            self.search_palette.backspace(&self.workspace.cards);
                        }
                        _ => {
                            if let Some(txt) = text {
                                for ch in txt.chars() {
                                    if !ch.is_control() {
                                        self.search_palette.push_char(ch, &self.workspace.cards);
                                    }
                                }
                            }
                        }
                    }
                    self.needs_redraw = true;
                    return;
                }

                // Route typing/Backspace/Enter/Esc into hook overlay input (e.g. Taut Ops/Log filter) when focused
                if self.hook.wants_text_input() {
                    let special = match &logical_key {
                        Key::Named(NamedKey::Escape) => Some("Escape"),
                        Key::Named(NamedKey::Enter) => Some("Enter"),
                        Key::Named(NamedKey::Backspace) => Some("Backspace"),
                        _ => None,
                    };
                    if let Some(gpu) = &self.gpu {
                        if self.hook.on_text_input(
                            special,
                            text.as_deref(),
                            &mut self.workspace,
                            gpu.status_shader,
                        ) {
                            self.layout_dirty = true;
                            self.needs_redraw = true;
                            return;
                        }
                    }
                }

                if logical_key == Key::Named(NamedKey::Escape) {
                    if self.workspace.editing_code_card.is_some() {
                        self.workspace.editing_code_card = None;
                        self.needs_redraw = true;
                    } else {
                        self.save_layout_if_configured();
                        self.hook.on_close();
                        self.gpu = None;
                        event_loop.exit();
                    }
                    return;
                }

                // If editing a Micro card's live code pane, route cursor/clipboard/typing into it.
                if let Some(idx) = self.workspace.editing_code_card {
                    let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
                    let shift = self.modifiers.shift_key();
                    let mut edited = false;
                    let mut handled = false;
                    if let Some(card) = self.workspace.cards.get_mut(idx) {
                        if ctrl {
                            match logical_key.as_ref() {
                                Key::Character("a") | Key::Character("A") => {
                                    card.select_all_code();
                                    handled = true;
                                }
                                Key::Character("z") | Key::Character("Z") => {
                                    edited = if shift {
                                        card.edit_redo()
                                    } else {
                                        card.edit_undo()
                                    };
                                    handled = true;
                                }
                                Key::Character("y") | Key::Character("Y") => {
                                    edited = card.edit_redo();
                                    handled = true;
                                }
                                Key::Character("c") | Key::Character("C") => {
                                    let clip = if shift {
                                        card.code_copy_line()
                                    } else {
                                        card.code_copy_selection_or_all()
                                    };
                                    self.clipboard.set_text(clip);
                                    handled = true;
                                }
                                Key::Character("x") | Key::Character("X") => {
                                    let cut = card.edit_cut_selection_or_line();
                                    self.clipboard.set_text(cut);
                                    edited = true;
                                    handled = true;
                                }
                                Key::Character("v") | Key::Character("V") => {
                                    if let Some(pasted) = self.clipboard.get_text() {
                                        card.edit_insert_str(&pasted);
                                        edited = true;
                                    }
                                    handled = true;
                                }
                                _ => {}
                            }
                        } else {
                            match &logical_key {
                                Key::Named(NamedKey::ArrowLeft) => {
                                    card.move_cursor_left_ext(shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::ArrowRight) => {
                                    card.move_cursor_right_ext(shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::ArrowUp) => {
                                    card.move_cursor_up_ext(shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::ArrowDown) => {
                                    card.move_cursor_down_ext(shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::Home) => {
                                    card.move_cursor_home_ext(shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::End) => {
                                    card.move_cursor_end_ext(shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::PageUp) => {
                                    card.move_cursor_page_ext(-1, shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::PageDown) => {
                                    card.move_cursor_page_ext(1, shift);
                                    handled = true;
                                }
                                Key::Named(NamedKey::Backspace) => {
                                    card.edit_backspace();
                                    edited = true;
                                    handled = true;
                                }
                                Key::Named(NamedKey::Delete) => {
                                    card.edit_delete();
                                    edited = true;
                                    handled = true;
                                }
                                Key::Named(NamedKey::Enter) => {
                                    card.edit_newline();
                                    edited = true;
                                    handled = true;
                                }
                                Key::Named(NamedKey::Tab) => {
                                    card.edit_insert_str("    ");
                                    edited = true;
                                    handled = true;
                                }
                                _ => {
                                    if let Some(txt) = text {
                                        for ch in txt.chars() {
                                            if !ch.is_control() {
                                                card.edit_insert_char(ch);
                                                edited = true;
                                                handled = true;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if edited {
                        if let Some(card) = self.workspace.cards.get(idx) {
                            let id = card.id.clone();
                            let code_joined = card.code_lines.join("\n");
                            self.hook.on_code_edited(&id, &code_joined);
                        }
                        if self.compile_dirty_shaders() {
                            self.layout_dirty = true;
                        }
                    }
                    if handled {
                        self.needs_redraw = true;
                        return;
                    }
                }

                // Canvas multi-select & card grouping shortcuts (`Ctrl+A`, `Ctrl+G`, `Ctrl+Shift+G`)
                if self.modifiers.control_key() || self.modifiers.super_key() {
                    let shift = self.modifiers.shift_key();
                    match logical_key.as_ref() {
                        Key::Character("a") | Key::Character("A") => {
                            self.workspace.select_all();
                            self.needs_redraw = true;
                            return;
                        }
                        Key::Character("g") | Key::Character("G") => {
                            if shift {
                                if self.workspace.ungroup_selected() > 0 {
                                    self.save_layout_if_configured();
                                    self.needs_redraw = true;
                                }
                            } else if self.workspace.group_selected(None, None).is_some() {
                                self.save_layout_if_configured();
                                self.needs_redraw = true;
                            }
                            return;
                        }
                        _ => {}
                    }
                }

                // Space toggles live shader animation (paused = 0% idle CPU).
                if logical_key == Key::Named(NamedKey::Space) {
                    self.animate_shaders = !self.animate_shaders;
                    self.needs_redraw = true;
                    return;
                }

                // Spatial navigation shortcuts shared across all apps (`/`, `M`, `F`)
                match logical_key.as_ref() {
                    Key::Character("/") => {
                        self.search_palette.open();
                        self.needs_redraw = true;
                        return;
                    }
                    Key::Character("m") | Key::Character("M") => {
                        self.show_minimap = !self.show_minimap;
                        self.needs_redraw = true;
                        return;
                    }
                    Key::Character("f") | Key::Character("F") => {
                        self.fit_all_cards();
                        return;
                    }
                    _ => {}
                }

                // Delegate application-specific hotkeys to hook.
                if let Key::Character(ch) = logical_key.as_ref() {
                    if let Some(gpu) = &self.gpu {
                        if self.hook.on_key(ch, &mut self.workspace, gpu.status_shader) {
                            self.layout_dirty = true;
                            self.needs_redraw = true;
                            return;
                        }
                    }
                }

                // Built-in UI scale hotkeys (Nordic/US-friendly: ,/. or F1/F2 or [/], 0 reset)
                match logical_key.as_ref() {
                    Key::Named(NamedKey::F1)
                    | Key::Character(",")
                    | Key::Character("[") => {
                        self.adjust_ui_scale(-0.15);
                        return;
                    }
                    Key::Named(NamedKey::F2)
                    | Key::Character(".")
                    | Key::Character("]") => {
                        self.adjust_ui_scale(0.15);
                        return;
                    }
                    Key::Character("0") => {
                        self.user_ui_scale = Self::default_user_scale_for_dpi(self.display_scale);
                        self.needs_redraw = true;
                        return;
                    }
                    _ => {}
                }

                // Built-in canvas shortcuts
                match logical_key.as_ref() {
                    Key::Character("r") | Key::Character("R") => {
                        self.start_camera_tween(self.default_camera, 0.25);
                    }
                    Key::Character("1") => {
                        self.camera_tween = None;
                        self.camera.zoom = 0.35;
                        self.layout_dirty = true;
                        self.needs_redraw = true;
                    }
                    Key::Character("2") => {
                        self.camera_tween = None;
                        self.camera.zoom = 0.85;
                        self.layout_dirty = true;
                        self.needs_redraw = true;
                    }
                    Key::Character("3") => {
                        self.camera_tween = None;
                        self.camera.zoom = 1.55;
                        self.layout_dirty = true;
                        self.needs_redraw = true;
                    }
                    Key::Character("+") | Key::Character("=") => {
                        self.camera_tween = None;
                        let vp = self.viewport();
                        self.camera.zoom_at(self.cursor_screen, 1.2, vp);
                        self.layout_dirty = true;
                        self.needs_redraw = true;
                    }
                    Key::Character("-") => {
                        self.camera_tween = None;
                        let vp = self.viewport();
                        self.camera.zoom_at(self.cursor_screen, 1.0 / 1.2, vp);
                        self.layout_dirty = true;
                        self.needs_redraw = true;
                    }
                    Key::Character("h") | Key::Character("H") => {
                        self.toggle_layout_mode();
                    }
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.hook.should_close() {
            self.save_layout_if_configured();
            self.hook.on_close();
            self.gpu = None;
            event_loop.exit();
            return;
        }
        let Some(gpu) = &self.gpu else {
            return;
        };
        let now = Instant::now();
        let tweening = self.camera_tween.is_some();
        let periodic = self.animate_shaders || self.hook.needs_periodic_tick();
        if tweening {
            if now >= self.next_anim_frame || self.needs_redraw {
                gpu.window.request_redraw();
                event_loop.set_control_flow(ControlFlow::WaitUntil(now + TWEEN_FRAME_INTERVAL));
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_anim_frame));
            }
        } else if self.needs_redraw || (periodic && now >= self.next_anim_frame) {
            gpu.window.request_redraw();
            event_loop.set_control_flow(ControlFlow::WaitUntil(now + IDLE_ANIM_INTERVAL));
        } else if periodic {
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_anim_frame));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.save_layout_if_configured();
        self.hook.on_close();
        // Guarantee wgpu::Surface is destroyed before EventLoop disconnects wl_display (BUG-001).
        self.gpu = None;
    }
}

/// Launch the interactive Gesso window shell on Wayland/X11.
pub fn run_interactive(
    title: impl Into<String>,
    workspace: SpatialWorkspace,
    weights_path: Option<String>,
) -> Result<(), String> {
    run_interactive_with_options(
        title,
        workspace,
        weights_path,
        Camera2D::new([20.0, 0.0], 0.95),
        NoopHook,
        WindowOptions::default(),
    )
}

/// Launch the interactive Gesso window shell with a custom `CanvasHook`.
pub fn run_interactive_with_hook<H: CanvasHook>(
    title: impl Into<String>,
    workspace: SpatialWorkspace,
    weights_path: Option<String>,
    initial_camera: Camera2D,
    hook: H,
) -> Result<(), String> {
    run_interactive_with_options(
        title,
        workspace,
        weights_path,
        initial_camera,
        hook,
        WindowOptions::default(),
    )
}

/// Launch the interactive Gesso window shell with a custom `CanvasHook` and `WindowOptions`.
pub fn run_interactive_with_options<H: CanvasHook>(
    title: impl Into<String>,
    workspace: SpatialWorkspace,
    weights_path: Option<String>,
    initial_camera: Camera2D,
    hook: H,
    options: WindowOptions,
) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| format!("EventLoop error: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = InteractiveCanvasApp::with_options(
        title,
        workspace,
        weights_path,
        initial_camera,
        hook,
        options,
    );
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("winit run_app error: {e}"))
}

/// Compute the top HUD bar screen-space rectangle `[x, y, w, h]` for a given `ui_scale`.
pub fn hud_bar_screen_rect(vp: Viewport, ui_scale: f64) -> [f64; 4] {
    let s = ui_scale.clamp(0.75, 3.5);
    let pad = 10.0 * s;
    let bar_w = (vp.width as f64 - pad * 2.0).max(200.0);
    let bar_h = 36.0 * s;
    [pad, pad, bar_w, bar_h]
}

/// Draw a crisp screen-pinned HUD overlay in the same single render pass.
#[allow(clippy::too_many_arguments)]
fn emit_hud(
    scene: &mut Scene,
    camera: &Camera2D,
    vp: Viewport,
    fps: f64,
    drape_us: f64,
    mode: LayoutMode,
    animating: bool,
    ui_scale: f64,
    workspace: &SpatialWorkspace,
    extra_suffix: Option<&str>,
) {
    let mut n_macro = 0usize;
    let mut n_meso = 0usize;
    let mut n_micro = 0usize;
    for card in &workspace.cards {
        match card.current_tier() {
            Some(SemanticTier::Macro) => n_macro += 1,
            Some(SemanticTier::Meso) => n_meso += 1,
            Some(SemanticTier::Micro) => n_micro += 1,
            None => {}
        }
    }
    let mode_str = match mode {
        LayoutMode::TrainedGnn => "GNN",
        LayoutMode::TunedHeuristicFallback => "Heur",
    };
    let anim_str = if animating { "live" } else { "paused" };
    let mut hud_text = format!(
        "GESSO | {:.0}% | {:.0}fps ({}) | {} {:.0}us | M:{}/m:{}/u:{} | UI {:.0}% (,/. 0)",
        camera.zoom * 100.0,
        fps,
        anim_str,
        mode_str,
        drape_us,
        n_macro,
        n_meso,
        n_micro,
        ui_scale * 100.0,
    );
    if let Some(extra) = extra_suffix {
        hud_text.push_str(" | ");
        hud_text.push_str(extra);
    }

    let s = ui_scale.clamp(0.75, 3.5);
    let inv_z = 1.0 / camera.zoom;
    let [bx, by, bw, bh] = hud_bar_screen_rect(vp, s);
    let tl = camera.screen_to_world([bx, by], vp);
    let bar_world = WorldRect::new(tl[0], tl[1], bw * inv_z, bh * inv_z);
    scene.push_rounded_rect(
        bar_world,
        8.0 * s * inv_z,
        Color::rgba(15, 23, 42, 230),
        (1.2 * s).max(1.0) * inv_z,
        Color::from_hex(0x334155),
    );
    let font_px = 16.0 * s;
    let text_y = by + ((bh - font_px) * 0.5).max(3.0 * s);
    let text_origin = camera.screen_to_world([bx + 12.0 * s, text_y], vp);
    scene.push_clip(bar_world);
    scene.push_text(
        text_origin,
        hud_text,
        FontFamily::Mono,
        font_px * inv_z,
        Color::from_hex(0xE2E8F0),
        None,
    );
    scene.pop_clip();
}

#[cfg(test)]
mod tests {
    /// BUG-001 regression guard: verify `GpuSurfaceState` declares `surface` before `window`
    /// and `ApplicationHandler::exiting` releases GPU state before `wl_display` teardown.
    #[test]
    fn bug_001_surface_drops_before_window() {
        let src = include_str!("lib.rs");
        let struct_start = src
            .find("struct GpuSurfaceState {")
            .expect("GpuSurfaceState must exist");
        let struct_end = src[struct_start..]
            .find("\n}")
            .expect("GpuSurfaceState closing brace");
        let body = &src[struct_start..struct_start + struct_end];
        let surface_pos = body.find("surface:").expect("surface field");
        let window_pos = body.find("window:").expect("window field");
        assert!(
            surface_pos < window_pos,
            "BUG-001: GpuSurfaceState.surface MUST be declared before window so VkSurfaceKHR drops before wl_surface"
        );
        assert!(
            src.contains("fn exiting(&mut self") && src.contains("self.gpu = None;"),
            "BUG-001: ApplicationHandler::exiting must drop self.gpu before EventLoop closes wl_display"
        );
    }

    /// BUG-002 regression guard: verify `gesso-window` uses VSync `PresentMode::Fifo` and
    /// `ControlFlow::Wait`/`WaitUntil` rather than busy-spinning `ControlFlow::Poll` or `Mailbox`.
    #[test]
    fn bug_002_no_busy_poll_or_uncapped_mailbox() {
        let src = include_str!("lib.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert!(
            !code.contains("ControlFlow::Poll"),
            "BUG-002: never use ControlFlow::Poll (causes 100%+ busy-loop CPU usage)"
        );
        assert!(
            !code.contains("PresentMode::Mailbox"),
            "BUG-002: avoid uncapped PresentMode::Mailbox (spins laptop GPU/CPU at 1000+ FPS)"
        );
        assert!(
            code.contains("PresentMode::Fifo") && code.contains("ControlFlow::WaitUntil"),
            "BUG-002: expected VSync PresentMode::Fifo and paced ControlFlow::WaitUntil"
        );
    }

    /// SPEC-012 clipboard round-trip & multi-line paste integration with `CanvasCard`.
    #[test]
    fn spec012_clipboard_copy_paste_round_trip() {
        let mut cb = super::Clipboard::in_memory();
        assert_eq!(cb.get_text(), None);

        let mut card = gesso_layout::CanvasCard::new(
            "wgsl",
            "wgsl::live",
            "sub",
            gesso_core::WorldRect::new(0.0, 0.0, 440.0, 400.0),
            gesso_layout::CardStatus::Running,
        );
        card.code_lines = vec!["let a = 1;".into(), "let b = 2;".into()];
        cb.set_text(card.code_copy_all());
        assert_eq!(cb.get_text().as_deref(), Some("let a = 1;\nlet b = 2;"));

        card.set_cursor(1, 0);
        if let Some(pasted) = cb.get_text() {
            card.edit_insert_str(&pasted);
        }
        assert_eq!(card.code_lines.len(), 3);
        assert_eq!(card.code_lines[1], "let a = 1;");
        assert_eq!(card.code_lines[2], "let b = 2;let b = 2;");
    }

    /// SPEC-013 Example 2: Live-reload Python runner lifecycle (load -> drag -> hot-reload ->
    /// syntax error inline banner preserving last-known-good -> recovery).
    #[test]
    fn spec013_example_2_python_watch_hot_reload_and_error_recovery() {
        use gesso_core::{AdapterPreference, HeadlessRenderer};
        use gesso_layout::DrapeLayoutEngine;
        use crate::CanvasHook;

        let tmp = std::env::temp_dir().join(format!(
            "gesso-spec013-watch-{}.py",
            std::process::id()
        ));

        let v1 = r#"
import gesso

def build():
    ws = gesso.Workspace()
    c0 = ws.add_card("api", "API Gateway", "v1 edge", -280, -140, 360, 260, status="running")
    c1 = ws.add_card("db", "Postgres", "primary", 160, -140, 360, 260, status="running")
    ws.add_edge(c0, c1, gesso.Color.from_hex(0x38BDF8), 2.5)
    return ws
"#;
        std::fs::write(&tmp, v1).unwrap();

        let (mut hook, mut ws) = super::PythonWatchHook::from_python_script(&tmp, None, None);
        assert!(
            hook.last_error().is_none(),
            "v1 initial load failed: {:?}",
            hook.last_error()
        );
        assert_eq!(ws.cards.len(), 2);
        assert_eq!(ws.edges.len(), 1);
        assert_eq!(ws.cards[0].id, "api");

        // User drags "api" card manually
        ws.cards[0].rect.x = 123.0;
        ws.cards[0].rect.y = -45.0;

        // Hot-reload v2: adds "cache" card & updates "api" subtitle -> must preserve dragged (123, -45)!
        let v2 = r#"
import gesso

def build():
    ws = gesso.Workspace()
    c0 = ws.add_card("api", "API Gateway", "v2 hot-reloaded", -280, -140, 360, 260, status="running")
    c1 = ws.add_card("db", "Postgres", "primary", 160, -140, 360, 260, status="running")
    c2 = ws.add_card("cache", "Redis", "hot cache", -60, 180, 340, 240, status="frozen")
    ws.add_edge(c0, c1, gesso.Color.from_hex(0x38BDF8), 2.5)
    ws.add_edge(c0, c2, gesso.Color.from_hex(0x22C55E), 2.5)
    return ws
"#;
        std::fs::write(&tmp, v2).unwrap();
        hook.reload_now(&mut ws, Some(gesso_core::ShaderId(0)))
            .expect("v2 reload must succeed");
        assert!(hook.last_error().is_none());
        assert_eq!(ws.cards.len(), 3);
        assert_eq!(ws.cards[0].subtitle, "v2 hot-reloaded");
        assert!((ws.cards[0].rect.x - 123.0).abs() < 1e-9);
        assert!((ws.cards[0].rect.y + 45.0).abs() < 1e-9);

        // Introduce Python syntax error -> retains all 3 cards + renders crimson error overlay
        std::fs::write(&tmp, "def build(:\n    return broken\n").unwrap();
        let err = hook
            .reload_now(&mut ws, Some(gesso_core::ShaderId(0)))
            .expect_err("syntax error must fail cleanly");
        assert!(!err.is_empty());
        assert!(hook.last_error().is_some());
        assert_eq!(ws.cards.len(), 3, "last-known-good cards must be preserved on error");

        // Render error overlay headlessly to confirm crimson banner appears cleanly
        let mut renderer = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();
        let shader_id = renderer.register_shader(gesso_layout::STATUS_SHADER_WGSL).unwrap();
        for c in &mut ws.cards {
            c.shader_id = Some(shader_id);
        }
        let mut engine = DrapeLayoutEngine::heuristic_only();
        let vp = gesso_core::Viewport::new(960, 540);
        let cam = gesso_core::Camera2D::new([0.0, 0.0], 0.75);
        let mut scene = gesso_core::Scene::new(gesso_core::Color::from_hex(0x0B1020));
        ws.solve_and_emit(&mut engine, &cam, &mut scene);
        hook.emit_overlay(&mut scene, &cam, vp, 0.5, 1.0);
        let frame = renderer.render(&scene, &cam, vp).unwrap();
        let mut crimson_px = 0usize;
        for y in 48..140 {
            for x in 20..940 {
                let [r, g, b, _] = frame.pixel(x, y);
                if r > 90 && r > g.saturating_add(45) && r > b.saturating_add(45) {
                    crimson_px += 1;
                }
            }
        }
        assert!(
            crimson_px > 2000,
            "expected crimson inline reload error banner pixels, got {crimson_px}"
        );

        // Fix script -> error clears cleanly
        std::fs::write(&tmp, v2).unwrap();
        hook.reload_now(&mut ws, Some(shader_id))
            .expect("fixed script must recover");
        assert!(hook.last_error().is_none());
        let _ = std::fs::remove_file(&tmp);
    }

    /// SPEC-013 Example 3: Deterministic headless PNG + SVG workspace snapshot export.
    #[test]
    fn spec013_example_3_workspace_png_and_svg_snapshot_export() {
        let out_dir = std::env::temp_dir().join(format!("gesso-spec013-exp-{}", std::process::id()));
        let mut ws = gesso_layout::SpatialWorkspace::demo_taut_workspace(None);
        let mut engine = gesso_layout::DrapeLayoutEngine::heuristic_only();
        let vp = gesso_core::Viewport::new(960, 540);
        let cam = gesso_core::Camera2D::fit_bounds(ws.bounds().unwrap(), vp, 48.0, 1.0);

        let (png_path, svg_path) = super::export_workspace_snapshot(
            &out_dir,
            "demo_snap",
            &mut ws,
            &mut engine,
            &cam,
            vp,
            gesso_core::Color::from_hex(0x0B1020),
        )
        .expect("snapshot export must succeed");

        let png_bytes = std::fs::read(&png_path).unwrap();
        assert!(png_bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        assert!(png_bytes.len() > 2000);

        let svg_text = std::fs::read_to_string(&svg_path).unwrap();
        assert!(svg_text.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg_text.contains("taut::source"));
        assert!(svg_text.contains("<path d=\"M "));
        assert!(svg_text.contains("<polygon points=\""));
        assert!(svg_text.trim_end().ends_with("</svg>"));

        let _ = std::fs::remove_dir_all(&out_dir);
    }

    /// SPEC-016 Example 1: Pure-Rust RFC 4648 base64 decoding, NDJSON parsing, and bounded
    /// coalescing `InboundQueue` backpressure (preserving `UpdateImage` while dropping stale updates).
    #[test]
    fn spec016_example_1_base64_ndjson_and_bounded_coalescing_queue() {
        use super::{
            DEFAULT_INBOUND_CAPACITY, InboundMsg, InboundQueue, decode_base64, parse_inbound_ndjson,
        };

        // 1. Base64 RFC 4648 test vectors + 4x4 RGBA payload
        assert_eq!(decode_base64("").unwrap(), Vec::<u8>::new());
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("Zm9vYg==").unwrap(), b"foob");
        assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
        assert!(decode_base64("abc").is_err(), "non-multiple-of-4 length must fail");
        assert!(decode_base64("@@@@").is_err(), "invalid chars must fail");

        // 2. Parse update_image (1x1 RGBA [255, 0, 128, 255] = "/wCA/w==")
        let img_msg = parse_inbound_ndjson(
            r#"{"type":"update_image","key":7,"width":1,"height":1,"filter":"nearest","rgba_b64":"/wCA/w=="}"#,
        )
        .expect("valid update_image must parse");
        match &img_msg {
            InboundMsg::UpdateImage {
                key,
                width,
                height,
                filter,
                rgba,
            } => {
                assert_eq!(*key, 7);
                assert_eq!((*width, *height), (1, 1));
                assert_eq!(*filter, gesso_core::ImageFilter::Nearest);
                assert_eq!(rgba, &[255, 0, 128, 255]);
            }
            other => panic!("expected UpdateImage, got {other:?}"),
        }

        // Reject mismatched RGBA byte length cleanly
        assert!(
            parse_inbound_ndjson(
                r#"{"type":"update_image","key":1,"width":2,"height":2,"rgba_b64":"/wCA/w=="}"#
            )
            .is_err()
        );

        // 3. Bounded coalescing queue: 300 scene updates + 1 update_image -> never exceeds cap,
        // preserves update_image and newest seq=300!
        let mut q = InboundQueue::new(DEFAULT_INBOUND_CAPACITY);
        q.push(img_msg);
        for seq in 1..=300u64 {
            let line = format!(
                r#"{{"type":"scene_update","seq":{seq},"doc":{{"version":2,"cards":[],"edges":[],"commands":[]}}}}"#
            );
            q.push(parse_inbound_ndjson(&line).unwrap());
        }
        let stats = q.stats();
        assert_eq!(stats.total_received, 301);
        assert!(stats.high_water_mark <= DEFAULT_INBOUND_CAPACITY);
        assert!(stats.dropped_updates >= 172, "got dropped={}", stats.dropped_updates);
        let drained = q.drain_all();
        assert!(
            drained.iter().any(|m| matches!(m, InboundMsg::UpdateImage { key: 7, .. })),
            "UpdateImage must never be evicted by SceneUpdate bursts"
        );
        let max_seq = drained
            .iter()
            .filter_map(|m| match m {
                InboundMsg::SceneUpdate { seq, .. } => Some(*seq),
                _ => None,
            })
            .max();
        assert_eq!(max_seq, Some(300), "newest SceneUpdate seq=300 must be preserved");
    }

    /// SPEC-016 Example 2: Widget panel single-source layout, slider quantization, hit-testing,
    /// text-input focus routing, and non-overlap with HUD & minimap across `ui_scale in [1.0..2.5]`.
    #[test]
    fn spec016_example_2_widget_layout_hit_testing_and_non_overlap() {
        use std::io::Cursor;
        use std::sync::{Arc, Mutex};
        use crate::CanvasHook;
        use super::{
            NotebookHook, NotebookWidget, WidgetKind, compute_widget_panel_layout,
            hud_bar_screen_rect, quantize_slider_value,
        };

        // Shared capture buffer for emitted NDJSON events
        #[derive(Clone, Default)]
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        // 1. Exact slider quantization
        assert!((quantize_slider_value(0.5, 8.0, 0.25, 0.0) - 0.5).abs() < 1e-9);
        assert!((quantize_slider_value(0.5, 8.0, 0.25, 0.5) - 4.25).abs() < 1e-9);
        assert!((quantize_slider_value(0.5, 8.0, 0.25, 1.0) - 8.0).abs() < 1e-9);

        // 2. Build 5 widgets and check non-overlap across ui_scale in [1.0, 1.5, 2.0, 2.5]
        let widgets = vec![
            NotebookWidget {
                id: "freq".into(),
                label: "Frequency".into(),
                kind: WidgetKind::Slider {
                    min: 0.5,
                    max: 8.0,
                    step: 0.25,
                    value: 2.5,
                    precision: 2,
                },
            },
            NotebookWidget {
                id: "anim".into(),
                label: "Animate".into(),
                kind: WidgetKind::Toggle { value: true },
            },
            NotebookWidget {
                id: "tag".into(),
                label: "Tag".into(),
                kind: WidgetKind::TextInput {
                    value: "v1".into(),
                    placeholder: "tag...".into(),
                },
            },
            NotebookWidget {
                id: "reset".into(),
                label: "Reset".into(),
                kind: WidgetKind::Button {
                    accent: gesso_core::Color::from_hex(0x38BDF8),
                },
            },
            NotebookWidget {
                id: "energy".into(),
                label: "Energy".into(),
                kind: WidgetKind::Label {
                    value: "0.42".into(),
                    accent: gesso_core::Color::from_hex(0x22C55E),
                },
            },
        ];

        let vp = gesso_core::Viewport::new(1280, 720);
        let cam = gesso_core::Camera2D::default();
        let probe_ws = gesso_layout::SpatialWorkspace::new();
        for ui_scale in [1.0_f64, 1.5, 2.0, 2.5] {
            let hud = hud_bar_screen_rect(vp, ui_scale);
            let layout = compute_widget_panel_layout(&widgets, vp, ui_scale)
                .expect("panel layout must exist");
            assert!(
                !crate::notebook::rects_overlap(hud, layout.panel_rect),
                "widget panel overlapped HUD at ui_scale={ui_scale}"
            );
            for pair in layout.items.windows(2) {
                assert!(
                    !crate::notebook::rects_overlap(pair[0].row_rect, pair[1].row_rect),
                    "sibling widget rows overlapped at ui_scale={ui_scale}"
                );
            }
        }

        // 3. Drive real click/drag/text interactions through NotebookHook
        let scene_line = r#"{"type":"scene_update","seq":1,"doc":{"version":2,"cards":[],"edges":[],"commands":[],"widgets":[{"id":"freq","label":"Frequency","kind":"slider","min":0.5,"max":8.0,"step":0.25,"value":2.5},{"id":"anim","label":"Animate","kind":"toggle","value":true},{"id":"tag","label":"Tag","kind":"text_input","value":"v1"},{"id":"reset","label":"Reset","kind":"button"}]}}"#;
        let out_buf = SharedBuf::default();
        let (mut hook, mut ws) = NotebookHook::from_streams(
            Box::new(Cursor::new(format!("{scene_line}\n").into_bytes())),
            Box::new(out_buf.clone()),
            "test",
        );
        assert!(hook.wait_for_initial_doc(&mut ws, std::time::Duration::from_millis(500)));
        assert_eq!(hook.widgets().len(), 4);

        // Verify minimap_placement never overlaps widget panel across all HiDPI scales
        for ui_scale in [1.0_f64, 1.5, 2.0, 2.5] {
            let panel = compute_widget_panel_layout(hook.widgets(), vp, ui_scale).unwrap();
            if let Some(place) = hook.minimap_placement(vp, ui_scale) {
                let mm = gesso_layout::MinimapLayout::compute(&probe_ws, &cam, vp, ui_scale, place);
                assert!(
                    !crate::notebook::rects_overlap(panel.panel_rect, mm.outer_rect),
                    "minimap overlapped widget panel at ui_scale={ui_scale}"
                );
            }
        }

        let layout = compute_widget_panel_layout(hook.widgets(), vp, 1.0).unwrap();
        let shader = gesso_core::ShaderId(0);

        // Click slider midpoint -> 4.25, then drag to right edge -> 8.0, then release
        let sl = &layout.items[0].control_rect;
        assert!(hook.on_click([sl[0] + sl[2] * 0.5, sl[1] + sl[3] * 0.5], &cam, vp, 1.0, &mut ws, shader));
        assert!(hook.on_pointer_move([sl[0] + sl[2], sl[1] + sl[3] * 0.5], &cam, vp, 1.0, &ws));
        hook.on_pointer_release();

        // Click toggle -> false
        let tg = &layout.items[1].control_rect;
        assert!(hook.on_click([tg[0] + tg[2] * 0.5, tg[1] + tg[3] * 0.5], &cam, vp, 1.0, &mut ws, shader));

        // Click text input -> wants_text_input() == true, type "!" + Enter
        let ti = &layout.items[2].control_rect;
        assert!(hook.on_click([ti[0] + 10.0, ti[1] + ti[3] * 0.5], &cam, vp, 1.0, &mut ws, shader));
        assert!(hook.wants_text_input());
        assert!(hook.on_text_input(None, Some("!"), &mut ws, shader));
        assert!(hook.on_text_input(Some("Enter"), None, &mut ws, shader));
        assert!(!hook.wants_text_input());

        // Click button -> reset event
        let btn = &layout.items[3].control_rect;
        assert!(hook.on_click([btn[0] + btn[2] * 0.5, btn[1] + btn[3] * 0.5], &cam, vp, 1.0, &mut ws, shader));

        let emitted = String::from_utf8(out_buf.0.lock().unwrap().clone()).unwrap();
        assert!(emitted.contains(r#""type":"ready","protocol":2"#));
        assert!(emitted.contains(r#""id":"freq","kind":"slider","value":4.25"#));
        assert!(emitted.contains(r#""id":"freq","kind":"slider","value":8.0"#));
        assert!(emitted.contains(r#""id":"anim","kind":"toggle","value":false"#));
        assert!(emitted.contains(r#""id":"tag","kind":"text_input","value":"v1!","submitted":true"#));
        assert!(emitted.contains(r#""id":"reset","kind":"button","value":true"#));
    }

    /// SPEC-016 Examples 3 & 4: Real bidirectional Rust <-> Python persistent worker loopback
    /// (`python3 -u -m gesso._worker python/examples/interactive_wave_notebook.py`) + headless
    /// GPU rendering (Intel Arc Vulkan + Mesa `llvmpipe`) + shader_error recovery + golden PNG.
    #[test]
    fn spec016_examples_3_and_4_bidirectional_python_worker_loopback_and_golden_render() {
        use std::path::PathBuf;
        use std::time::{Duration, Instant};
        use gesso_core::{AdapterPreference, HeadlessRenderer, Scene, Viewport};
        use gesso_layout::DrapeLayoutEngine;
        use crate::CanvasHook;
        use super::{NotebookHook, compute_widget_panel_layout};

        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../python/examples/interactive_wave_notebook.py");
        assert!(script.is_file(), "missing example script: {}", script.display());

        let (mut hook, mut ws) = NotebookHook::spawn_worker(&script, None, None)
            .expect("persistent Python worker must spawn cleanly");
        assert!(
            hook.update_count() >= 1,
            "initial scene_update must arrive from persistent worker (err={:?})",
            hook.last_error()
        );
        assert_eq!(ws.cards.len(), 2);
        assert_eq!(hook.widgets().len(), 7);

        let vp = Viewport::new(1280, 720);
        let cam = hook
            .initial_camera()
            .unwrap_or_else(|| gesso_core::Camera2D::new([60.0, 10.0], 0.80));
        let dump = std::env::var("GESSO_DUMP_PNG").is_ok();

        // 1. Upload initial live GPU image + shader onto HeadlessRenderer and render initial frame
        let mut renderer = HeadlessRenderer::new(AdapterPreference::Auto)
            .expect("Auto headless adapter must succeed");
        let status_shader = renderer.register_shader(gesso_layout::STATUS_SHADER_WGSL).unwrap();
        for c in &mut ws.cards {
            if !c.live_shader_editor && c.shader_id.is_none() {
                c.shader_id = Some(status_shader);
            }
        }
        {
            let (pipeline, device, queue) = renderer.pipeline_parts_mut();
            assert!(hook.on_gpu_sync(pipeline, device, queue, &mut ws));
        }
        assert!(hook.mapped_image_id(1).is_some(), "live heatmap ImageId must be registered");
        assert!(hook.mapped_shader_id(1).is_some(), "live wave ShaderId must be registered");

        let weights_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/drape_phase3b.drap");
        let mut engine = DrapeLayoutEngine::from_drap_file(&weights_path)
            .unwrap_or_else(|_| DrapeLayoutEngine::heuristic_only());
        let _ = ws.compile_dirty_shaders(&mut renderer);

        let render_notebook_frame = |r: &mut HeadlessRenderer,
                                     eng: &mut DrapeLayoutEngine,
                                     hook: &NotebookHook,
                                     ws: &mut gesso_layout::SpatialWorkspace| {
            let mut scene = Scene::new(
                hook.background_color()
                    .unwrap_or_else(|| gesso_core::Color::from_hex(0x0B1020)),
            );
            ws.solve_and_emit(eng, &cam, &mut scene);
            hook.emit_overlay(&mut scene, &cam, vp, 1.25, 1.0);
            if let Some(place) = hook.minimap_placement(vp, 1.0) {
                let _ = gesso_layout::emit_minimap(&mut scene, ws, &cam, vp, 1.0, place);
            }
            super::emit_hud(
                &mut scene,
                &cam,
                vp,
                60.0,
                120.0,
                eng.mode(),
                true,
                1.0,
                ws,
                hook.hud_suffix().as_deref(),
            );
            r.render_at_time(&scene, &cam, vp, 1.25).unwrap()
        };

        let frame_initial = render_notebook_frame(&mut renderer, &mut engine, &hook, &mut ws);
        assert!(frame_initial.encode_png().unwrap().starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        if dump {
            let _ = std::fs::create_dir_all("outputs/wrk018");
            let _ = frame_initial.write_png("outputs/wrk018/interactive_notebook_initial.png");
        }

        // Helper to wait for worker's next scene_update after sending an interaction
        let wait_update = |hook: &mut NotebookHook,
                           ws: &mut gesso_layout::SpatialWorkspace,
                           prev: u64| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                let _ = hook.on_tick(ws, status_shader);
                if hook.update_count() > prev {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };

        // 2. Scrub `freq` slider to right edge (8.0 Hz) -> persistent worker updates card metrics & heatmap!
        let layout = compute_widget_panel_layout(hook.widgets(), vp, 1.0).unwrap();
        let prev = hook.update_count();
        let sl = &layout.items[0].control_rect;
        assert!(hook.on_click([sl[0] + sl[2], sl[1] + sl[3] * 0.5], &cam, vp, 1.0, &mut ws, status_shader));
        hook.on_pointer_release();
        assert!(wait_update(&mut hook, &mut ws, prev), "worker must reply to slider event");
        assert!(
            ws.cards[0].subtitle.contains("8.00 Hz"),
            "card subtitle must reflect new 8.00 Hz frequency: {}",
            ws.cards[0].subtitle
        );
        {
            let (pipeline, device, queue) = renderer.pipeline_parts_mut();
            let _ = hook.on_gpu_sync(pipeline, device, queue, &mut ws);
        }
        let frame_high_freq = render_notebook_frame(&mut renderer, &mut engine, &hook, &mut ws);
        assert_ne!(
            frame_initial.rgba, frame_high_freq.rgba,
            "live GPU heatmap & vector waveform must visually change after slider event"
        );
        if dump {
            let _ = frame_high_freq.write_png("outputs/wrk018/interactive_notebook_8hz.png");
        }

        // 3. Edit text input `"tag"` -> card title updates dynamically!
        let prev = hook.update_count();
        let ti = &layout.items[3].control_rect;
        assert!(hook.on_click([ti[0] + 10.0, ti[1] + ti[3] * 0.5], &cam, vp, 1.0, &mut ws, status_shader));
        assert!(hook.on_text_input(None, Some("X"), &mut ws, status_shader));
        assert!(wait_update(&mut hook, &mut ws, prev), "worker must reply to text_input char");
        let prev2 = hook.update_count();
        assert!(hook.on_text_input(Some("Enter"), None, &mut ws, status_shader));
        assert!(wait_update(&mut hook, &mut ws, prev2), "worker must reply to text_input Enter");
        assert!(
            ws.cards[0].title.contains("harmonic-1X"),
            "card title must reflect edited tag: {}",
            ws.cards[0].title
        );

        // 4. Send broken live WGSL via `code_edit` -> worker pushes update_shader -> GPU reports shader_error
        //    while keeping the last-known-good ShaderId alive!
        let prev = hook.update_count();
        hook.on_code_edited("shader_card", "fn gesso_fragment(BROKEN");
        assert!(wait_update(&mut hook, &mut ws, prev), "worker must reply to code_edit");
        {
            let (pipeline, device, queue) = renderer.pipeline_parts_mut();
            let _ = hook.on_gpu_sync(pipeline, device, queue, &mut ws);
        }
        assert!(
            hook.last_error().is_some(),
            "invalid WGSL update_shader must surface inline error without crashing"
        );
        assert!(hook.mapped_shader_id(1).is_some(), "previous valid ShaderId must stay mapped");

        // 5. Click `"reset"` button -> persistent worker resets freq back to 2.50 Hz & increments resets=1!
        let prev = hook.update_count();
        let btn = &layout.items[4].control_rect;
        assert!(hook.on_click([btn[0] + btn[2] * 0.5, btn[1] + btn[3] * 0.5], &cam, vp, 1.0, &mut ws, status_shader));
        assert!(wait_update(&mut hook, &mut ws, prev), "worker must reply to reset button click");
        assert!(
            ws.cards[0].subtitle.contains("2.50 Hz"),
            "reset button must restore 2.50 Hz, got: {}",
            ws.cards[0].subtitle
        );

        // 6. Verify SoftwareFallback (llvmpipe) renders the exact live notebook cleanly too
        if let Ok(mut sw_renderer) = HeadlessRenderer::new(AdapterPreference::SoftwareFallback) {
            let sw_status = sw_renderer.register_shader(gesso_layout::STATUS_SHADER_WGSL).unwrap();
            let (mut sw_hook, mut sw_ws) = NotebookHook::spawn_worker(&script, None, None).unwrap();
            for c in &mut sw_ws.cards {
                if !c.live_shader_editor && c.shader_id.is_none() {
                    c.shader_id = Some(sw_status);
                }
            }
            {
                let (pipeline, device, queue) = sw_renderer.pipeline_parts_mut();
                let _ = sw_hook.on_gpu_sync(pipeline, device, queue, &mut sw_ws);
            }
            let _ = sw_ws.compile_dirty_shaders(&mut sw_renderer);
            let f_sw = render_notebook_frame(&mut sw_renderer, &mut engine, &sw_hook, &mut sw_ws);
            assert!(f_sw.encode_png().unwrap().starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            sw_hook.on_close();
        }

        // Clean shutdown
        hook.on_close();
    }
}
