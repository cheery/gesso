//! Headless offscreen `wgpu` renderer with RGBA and PNG readback.
//!
//! Strictly decoupled from OS windowing/event loops (enforced by `tools/gate.py`).

use std::path::Path;

use crate::camera::{Camera2D, Viewport};
use crate::pipeline::GessoPipeline;
use crate::scene::{FontFamily, ImageFilter, ImageId, Scene, ShaderId};
use crate::text::TextEngine;

const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterPreference {
    /// Prefer hardware GPU if available, falling back to software rasterizer (Lavapipe).
    Auto,
    /// Explicitly request a software fallback adapter (e.g., Mesa Lavapipe for headless CI).
    SoftwareFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterSummary {
    pub name: String,
    pub backend: String,
    pub device_type: String,
}

#[derive(Debug, Clone)]
pub struct RenderedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl RenderedFrame {
    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) out of bounds"
        );
        let idx = ((y * self.width + x) * 4) as usize;
        [
            self.rgba[idx],
            self.rgba[idx + 1],
            self.rgba[idx + 2],
            self.rgba[idx + 3],
        ]
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|e| format!("PNG header error: {e}"))?;
            writer
                .write_image_data(&self.rgba)
                .map_err(|e| format!("PNG write error: {e}"))?;
        }
        Ok(out)
    }

    pub fn write_png(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let bytes = self.encode_png()?;
        std::fs::write(path.as_ref(), bytes)
            .map_err(|e| format!("Failed to write {}: {e}", path.as_ref().display()))
    }
}

pub struct HeadlessRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: GessoPipeline,
    adapter_summary: AdapterSummary,
}

impl HeadlessRenderer {
    /// Initialize a headless `wgpu` renderer without any display connection.
    pub fn new(preference: AdapterPreference) -> Result<Self, String> {
        pollster::block_on(Self::new_async(preference))
    }

    async fn new_async(preference: AdapterPreference) -> Result<Self, String> {
        let adapter = match Self::request_adapter_on_backends(wgpu::Backends::VULKAN, preference).await
        {
            Some(a) => a,
            None => Self::request_adapter_on_backends(wgpu::Backends::GL, preference)
                .await
                .ok_or_else(|| "No wgpu adapter found (Vulkan or GL)".to_string())?,
        };

        let info = adapter.get_info();
        let adapter_summary = AdapterSummary {
            name: info.name,
            backend: format!("{:?}", info.backend),
            device_type: format!("{:?}", info.device_type),
        };

        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("gesso-headless-device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                        .using_resolution(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            )
            .await
            .map_err(|e| format!("wgpu request_device failed: {e}"))?;

        let pipeline = GessoPipeline::new(&device, TARGET_FORMAT);

        Ok(Self {
            device,
            queue,
            pipeline,
            adapter_summary,
        })
    }

    async fn request_adapter_on_backends(
        backends: wgpu::Backends,
        preference: AdapterPreference,
    ) -> Option<wgpu::Adapter> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            ..Default::default()
        });
        match preference {
            AdapterPreference::SoftwareFallback => {
                instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::LowPower,
                        compatible_surface: None,
                        force_fallback_adapter: true,
                    })
                    .await
            }
            AdapterPreference::Auto => {
                if let Some(hw) = instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: None,
                        force_fallback_adapter: false,
                    })
                    .await
                {
                    Some(hw)
                } else {
                    instance
                        .request_adapter(&wgpu::RequestAdapterOptions {
                            power_preference: wgpu::PowerPreference::LowPower,
                            compatible_surface: None,
                            force_fallback_adapter: true,
                        })
                        .await
                }
            }
        }
    }

    pub fn adapter_summary(&self) -> &AdapterSummary {
        &self.adapter_summary
    }

    pub fn text_engine(&self) -> &TextEngine {
        self.pipeline.text_engine()
    }

    pub fn last_frame_stats(&self) -> crate::pipeline::FrameStats {
        self.pipeline.last_frame_stats()
    }

    /// Expose mutable pipeline, device, and queue handles for hooks that upload live GPU resources.
    pub fn pipeline_parts_mut(&mut self) -> (&mut GessoPipeline, &wgpu::Device, &wgpu::Queue) {
        (&mut self.pipeline, &self.device, &self.queue)
    }

    pub fn measure_text(
        &self,
        text: &str,
        family: FontFamily,
        world_font_size: f64,
        max_width: Option<f64>,
    ) -> [f64; 2] {
        self.pipeline
            .measure_text(text, family, world_font_size, max_width)
    }

    pub fn register_shader(&mut self, wgsl_fragment_snippet: &str) -> Result<ShaderId, String> {
        self.pipeline
            .register_shader(&self.device, wgsl_fragment_snippet)
    }

    pub fn update_shader(
        &mut self,
        shader_id: ShaderId,
        wgsl_fragment_snippet: &str,
    ) -> Result<(), String> {
        self.pipeline
            .update_shader(&self.device, shader_id, wgsl_fragment_snippet)
    }

    pub fn register_image(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: ImageFilter,
    ) -> Result<ImageId, String> {
        self.pipeline
            .register_image(&self.device, &self.queue, width, height, rgba, filter)
    }

    pub fn update_image(
        &mut self,
        image_id: ImageId,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: ImageFilter,
    ) -> Result<(), String> {
        self.pipeline.update_image(
            &self.device,
            &self.queue,
            image_id,
            width,
            height,
            rgba,
            filter,
        )
    }

    /// Render `scene` through `camera` at `time_secs = 0.0` into an offscreen RGBA8 frame.
    pub fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera2D,
        viewport: Viewport,
    ) -> Result<RenderedFrame, String> {
        self.render_at_time(scene, camera, viewport, 0.0)
    }

    /// Render `scene` through `camera` at an explicit animation timestamp `time_secs`.
    pub fn render_at_time(
        &mut self,
        scene: &Scene,
        camera: &Camera2D,
        viewport: Viewport,
        time_secs: f32,
    ) -> Result<RenderedFrame, String> {
        if viewport.width == 0 || viewport.height == 0 {
            return Err("Viewport dimensions must be > 0".to_string());
        }

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gesso-offscreen-target"),
            size: wgpu::Extent3d {
                width: viewport.width,
                height: viewport.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let unpadded_bytes_per_row = viewport.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
        let buffer_size = (padded_bytes_per_row * viewport.height) as wgpu::BufferAddress;

        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gesso-readback-staging"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gesso-headless-encoder"),
            });

        self.pipeline.encode_scene(
            &self.device,
            &self.queue,
            &mut encoder,
            &view,
            scene,
            camera,
            viewport,
            time_secs,
        )?;

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(viewport.height),
                },
            },
            wgpu::Extent3d {
                width: viewport.width,
                height: viewport.height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(std::iter::once(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| format!("Readback channel closed: {e}"))?
            .map_err(|e| format!("Buffer map failed: {e}"))?;

        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((unpadded_bytes_per_row * viewport.height) as usize);
        for row in 0..viewport.height as usize {
            let start = row * padded_bytes_per_row as usize;
            let end = start + unpadded_bytes_per_row as usize;
            rgba.extend_from_slice(&mapped[start..end]);
        }
        drop(mapped);
        staging.unmap();

        Ok(RenderedFrame {
            width: viewport.width,
            height: viewport.height,
            rgba,
        })
    }
}
