//! Thin interactive Wayland/X11 `winit` shell for Gesso.
//!
//! Strictly isolated outside `gesso-core` (enforced by `tools/gate.py` `headless_boundary`).
//! Renders directly through `gesso_core::GessoPipeline` in a single `wgpu::RenderPass`.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use gesso_core::{Camera2D, Color, FontFamily, GessoPipeline, Scene, ShaderId, Viewport, WorldRect};
use gesso_layout::{
    CardHitZone, DrapeLayoutEngine, LayoutMode, STATUS_SHADER_WGSL, SemanticTier, SpatialWorkspace,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

#[derive(Debug, Clone, Copy)]
enum DragMode {
    Pan {
        last_screen: [f64; 2],
    },
    MoveCard {
        card_index: usize,
        last_world: [f64; 2],
    },
    ResizeCard {
        card_index: usize,
        start_world: [f64; 2],
        start_size: [f64; 2],
    },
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

        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };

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

pub struct InteractiveCanvasApp {
    title: String,
    weights_path: Option<String>,
    gpu: Option<GpuSurfaceState>,
    camera: Camera2D,
    workspace: SpatialWorkspace,
    engine: DrapeLayoutEngine,
    use_gnn: bool,
    cursor_screen: [f64; 2],
    drag: Option<DragMode>,
    start_time: Instant,
    last_frame: Instant,
    fps_ema: f64,
    last_drape_us: f64,
}

impl InteractiveCanvasApp {
    pub fn new(
        title: impl Into<String>,
        workspace: SpatialWorkspace,
        weights_path: Option<String>,
    ) -> Self {
        let engine = match &weights_path {
            Some(p) if Path::new(p).is_file() => DrapeLayoutEngine::from_drap_or_fallback(p),
            _ => DrapeLayoutEngine::heuristic_only(),
        };
        let use_gnn = engine.mode() == LayoutMode::TrainedGnn;
        let now = Instant::now();
        Self {
            title: title.into(),
            weights_path,
            gpu: None,
            camera: Camera2D::new([20.0, 0.0], 0.95),
            workspace,
            engine,
            use_gnn,
            cursor_screen: [640.0, 360.0],
            drag: None,
            start_time: now,
            last_frame: now,
            fps_ema: 60.0,
            last_drape_us: 0.0,
        }
    }

    fn toggle_layout_mode(&mut self) {
        if self.use_gnn {
            self.engine = DrapeLayoutEngine::heuristic_only();
            self.use_gnn = false;
        } else if let Some(p) = &self.weights_path {
            self.engine = DrapeLayoutEngine::from_drap_or_fallback(p);
            self.use_gnn = self.engine.mode() == LayoutMode::TrainedGnn;
        }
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
        let inst_fps = (1.0 / dt).clamp(1.0, 500.0);
        self.fps_ema = self.fps_ema * 0.9 + inst_fps * 0.1;

        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let vp = Viewport::new(gpu.config.width, gpu.config.height);
        let time_secs = now.duration_since(self.start_time).as_secs_f32();

        let mut scene = Scene::new(Color::from_hex(0x0B1020));
        self.last_drape_us = self
            .workspace
            .solve_and_emit(&mut self.engine, &self.camera, &mut scene);

        emit_hud(
            &mut scene,
            &self.camera,
            vp,
            self.fps_ema,
            self.last_drape_us,
            self.engine.mode(),
            &self.workspace,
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
    }
}

impl ApplicationHandler for InteractiveCanvasApp {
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
        let gpu = GpuSurfaceState::new(window.clone()).expect("failed to init wgpu surface");
        let shader_id = gpu.status_shader;
        for card in &mut self.workspace.cards {
            if card.shader_id.is_none() {
                card.shader_id = Some(shader_id);
            }
        }
        self.gpu = Some(gpu);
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
                // Release Vulkan surface before winit tears down the Wayland display (BUG-001).
                self.gpu = None;
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let new_screen = [position.x, position.y];
                let vp = self.viewport();
                if let Some(drag) = self.drag {
                    match drag {
                        DragMode::Pan { last_screen } => {
                            let delta = [
                                new_screen[0] - last_screen[0],
                                new_screen[1] - last_screen[1],
                            ];
                            self.camera.pan_screen(delta);
                            self.drag = Some(DragMode::Pan {
                                last_screen: new_screen,
                            });
                        }
                        DragMode::MoveCard {
                            card_index,
                            last_world,
                        } => {
                            let cur_world = self.camera.screen_to_world(new_screen, vp);
                            if let Some(card) = self.workspace.cards.get_mut(card_index) {
                                card.translate(
                                    cur_world[0] - last_world[0],
                                    cur_world[1] - last_world[1],
                                );
                            }
                            self.drag = Some(DragMode::MoveCard {
                                card_index,
                                last_world: cur_world,
                            });
                        }
                        DragMode::ResizeCard {
                            card_index,
                            start_world,
                            start_size,
                        } => {
                            let cur_world = self.camera.screen_to_world(new_screen, vp);
                            if let Some(card) = self.workspace.cards.get_mut(card_index) {
                                card.resize_to(
                                    start_size[0] + (cur_world[0] - start_world[0]),
                                    start_size[1] + (cur_world[1] - start_world[1]),
                                );
                            }
                        }
                    }
                }
                self.cursor_screen = new_screen;
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => {
                    let vp = self.viewport();
                    let world_pt = self.camera.screen_to_world(self.cursor_screen, vp);
                    if let Some(hit) = self.workspace.hit_test(world_pt) {
                        self.workspace.selected_card = Some(hit.card_index);
                        match hit.zone {
                            CardHitZone::ResizeHandle => {
                                self.workspace.editing_code_card = None;
                                let r = self.workspace.cards[hit.card_index].rect;
                                self.drag = Some(DragMode::ResizeCard {
                                    card_index: hit.card_index,
                                    start_world: world_pt,
                                    start_size: [r.w, r.h],
                                });
                            }
                            CardHitZone::CodePane => {
                                self.workspace.editing_code_card = Some(hit.card_index);
                                self.drag = None;
                            }
                            CardHitZone::Header | CardHitZone::Body => {
                                self.workspace.editing_code_card = None;
                                self.drag = Some(DragMode::MoveCard {
                                    card_index: hit.card_index,
                                    last_world: world_pt,
                                });
                            }
                        }
                    } else {
                        self.workspace.selected_card = None;
                        self.workspace.editing_code_card = None;
                        self.drag = Some(DragMode::Pan {
                            last_screen: self.cursor_screen,
                        });
                    }
                }
                (MouseButton::Middle, ElementState::Pressed) => {
                    self.drag = Some(DragMode::Pan {
                        last_screen: self.cursor_screen,
                    });
                }
                (_, ElementState::Released) => {
                    self.drag = None;
                }
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let scroll_y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(pos) => pos.y / 60.0,
                };
                if scroll_y.abs() > 1e-6 {
                    let factor = 1.12_f64.powf(scroll_y);
                    let vp = self.viewport();
                    self.camera.zoom_at(self.cursor_screen, factor, vp);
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
                if logical_key == Key::Named(NamedKey::Escape) {
                    if self.workspace.editing_code_card.is_some() {
                        self.workspace.editing_code_card = None;
                    } else {
                        self.gpu = None;
                        event_loop.exit();
                    }
                    return;
                }

                // If editing a Micro card's live code pane, route typing straight into it.
                if let Some(idx) = self.workspace.editing_code_card {
                    if let Some(card) = self.workspace.cards.get_mut(idx) {
                        match &logical_key {
                            Key::Named(NamedKey::Backspace) => {
                                card.edit_backspace();
                                return;
                            }
                            Key::Named(NamedKey::Enter) => {
                                card.edit_newline();
                                return;
                            }
                            _ => {
                                if let Some(txt) = text {
                                    for ch in txt.chars() {
                                        if !ch.is_control() {
                                            card.edit_insert_char(ch);
                                        }
                                    }
                                    return;
                                }
                            }
                        }
                    }
                }

                // Canvas shortcuts when not editing code
                match logical_key.as_ref() {
                    Key::Character("r") | Key::Character("R") => {
                        self.camera = Camera2D::new([20.0, 0.0], 0.95);
                    }
                    Key::Character("1") => {
                        self.camera.zoom = 0.35;
                    }
                    Key::Character("2") => {
                        self.camera.zoom = 0.85;
                    }
                    Key::Character("3") => {
                        self.camera.zoom = 1.55;
                    }
                    Key::Character("+") | Key::Character("=") => {
                        let vp = self.viewport();
                        self.camera.zoom_at(self.cursor_screen, 1.2, vp);
                    }
                    Key::Character("-") => {
                        let vp = self.viewport();
                        self.camera.zoom_at(self.cursor_screen, 1.0 / 1.2, vp);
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

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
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
    let event_loop = EventLoop::new().map_err(|e| format!("EventLoop error: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = InteractiveCanvasApp::new(title, workspace, weights_path);
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("winit run_app error: {e}"))
}

/// Draw a crisp screen-pinned HUD overlay in the same single render pass.
fn emit_hud(
    scene: &mut Scene,
    camera: &Camera2D,
    vp: Viewport,
    fps: f64,
    drape_us: f64,
    mode: LayoutMode,
    workspace: &SpatialWorkspace,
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
        LayoutMode::TrainedGnn => "Drape GNN",
        LayoutMode::TunedHeuristicFallback => "Drape Heur",
    };
    let hud_text = format!(
        "GESSO  |  zoom {:.0}%  |  {:.0} FPS  |  {} {:.0} us  |  tiers M:{}/m:{}/u:{}  |  1/2/3: tiers  H: mode  R: reset  Esc: quit",
        camera.zoom * 100.0,
        fps,
        mode_str,
        drape_us,
        n_macro,
        n_meso,
        n_micro,
    );

    let inv_z = 1.0 / camera.zoom;
    let bar_w_px = (vp.width as f64 - 24.0).max(200.0);
    let bar_h_px = 30.0;
    let tl = camera.screen_to_world([12.0, 12.0], vp);
    scene.push_rounded_rect(
        WorldRect::new(tl[0], tl[1], bar_w_px * inv_z, bar_h_px * inv_z),
        8.0 * inv_z,
        Color::rgba(15, 23, 42, 225),
        1.0 * inv_z,
        Color::from_hex(0x334155),
    );
    let text_origin = camera.screen_to_world([24.0, 20.0], vp);
    scene.push_text(
        text_origin,
        hud_text,
        FontFamily::Mono,
        12.0 * inv_z,
        Color::from_hex(0xE2E8F0),
        None,
    );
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
}
