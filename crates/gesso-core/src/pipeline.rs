//! Unified single-pass `wgpu` rendering pipeline for Gesso.
//!
//! Renders analytic SDF rounded shapes, anti-aliased cubic Bezier curves,
//! zoom-aware glyph-atlas text, nested scissor clips, and inline custom WGSL
//! shader cards in strict painter's order inside a single `wgpu::RenderPass`.

use std::num::NonZeroU64;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::bezier::flatten_cubic_bezier;
use crate::camera::{Camera2D, Viewport, WorldRect};
use crate::scene::{Color, DrawCmd, FontFamily, Scene, ShaderId};
use crate::text::{ATLAS_SIZE, TextEngine};

const CUSTOM_SHADER_TEMPLATE: &str = include_str!("shaders/custom_shader_template.wgsl");
const BEZIER_FLATNESS_TOLERANCE_PX: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScissorRect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl ScissorRect {
    fn full(vp: Viewport) -> Self {
        Self {
            x: 0,
            y: 0,
            w: vp.width,
            h: vp.height,
        }
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.w).min(other.x + other.w);
        let y1 = (self.y + self.h).min(other.y + other.h);
        if x1 > x0 && y1 > y0 {
            Some(Self {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            })
        } else {
            None
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SdfVertex {
    pos_ndc: [f32; 2],
    local_px: [f32; 2],
    half_size_px: [f32; 2],
    radius_border: [f32; 2],
    fill_color: [f32; 4],
    border_color: [f32; 4],
}

impl SdfVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<SdfVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 48,
                shader_location: 5,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BezierVertex {
    pos_ndc: [f32; 2],
    p_px: [f32; 2],
    a_px: [f32; 2],
    b_px: [f32; 2],
    half_width_px: f32,
    color: [f32; 4],
}

impl BezierVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<BezierVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32,
            },
            wgpu::VertexAttribute {
                offset: 36,
                shader_location: 5,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GlyphVertex {
    pos_ndc: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

impl GlyphVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<GlyphVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct AreaVertex {
    pos_ndc: [f32; 2],
    color: [f32; 4],
}

impl AreaVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<AreaVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GessoUniforms {
    viewport_size: [f32; 2],
    time: f32,
    zoom: f32,
    rect_px: [f32; 4],
    corner_radius_px: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
    params: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchKind {
    Sdf,
    Area,
    Bezier,
    Glyph,
    CustomShader { shader_id: ShaderId, slot: u32 },
}

#[derive(Debug, Clone)]
struct DrawBatch {
    scissor: ScissorRect,
    kind: BatchKind,
    range: Range<u32>,
}

/// Target-agnostic unified `wgpu` pipeline reusable by headless and windowed renderers.
pub struct GessoPipeline {
    target_format: wgpu::TextureFormat,
    sdf_pipeline: wgpu::RenderPipeline,
    area_pipeline: wgpu::RenderPipeline,
    bezier_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    atlas_texture: wgpu::Texture,
    glyph_bind_group: wgpu::BindGroup,
    custom_bgl: wgpu::BindGroupLayout,
    custom_pipeline_layout: wgpu::PipelineLayout,
    custom_shaders: Vec<wgpu::RenderPipeline>,
    uniform_slot_stride: usize,
    text: TextEngine,
}

impl GessoPipeline {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let blend_target = [Some(wgpu::ColorTargetState {
            format: target_format,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];

        // 1. Analytic SDF shape pipeline
        let sdf_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gesso-sdf-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sdf_shape.wgsl").into()),
        });
        let empty_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gesso-empty-layout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let sdf_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gesso-sdf-pipeline"),
            layout: Some(&empty_layout),
            vertex: wgpu::VertexState {
                module: &sdf_shader,
                entry_point: Some("vs_main"),
                buffers: &[SdfVertex::LAYOUT],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &sdf_shader,
                entry_point: Some("fs_main"),
                targets: &blend_target,
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // 1b. Smooth vertical-gradient area-fill pipeline (for sparklines & time-series charts)
        let area_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gesso-area-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/area_fill.wgsl").into()),
        });
        let area_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gesso-area-pipeline"),
            layout: Some(&empty_layout),
            vertex: wgpu::VertexState {
                module: &area_shader,
                entry_point: Some("vs_main"),
                buffers: &[AreaVertex::LAYOUT],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &area_shader,
                entry_point: Some("fs_main"),
                targets: &blend_target,
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // 2. Anti-aliased cubic Bezier capsule pipeline
        let bezier_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gesso-bezier-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/bezier_edge.wgsl").into()),
        });
        let bezier_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gesso-bezier-pipeline"),
            layout: Some(&empty_layout),
            vertex: wgpu::VertexState {
                module: &bezier_shader,
                entry_point: Some("vs_main"),
                buffers: &[BezierVertex::LAYOUT],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &bezier_shader,
                entry_point: Some("fs_main"),
                targets: &blend_target,
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // 3. Zoom-aware glyph atlas texture + text pipeline
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gesso-glyph-atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gesso-glyph-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let glyph_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gesso-glyph-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let glyph_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gesso-glyph-bg"),
            layout: &glyph_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&atlas_sampler),
                },
            ],
        });
        let glyph_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gesso-glyph-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/glyph_text.wgsl").into()),
        });
        let glyph_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gesso-glyph-layout"),
            bind_group_layouts: &[&glyph_bgl],
            push_constant_ranges: &[],
        });
        let glyph_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gesso-glyph-pipeline"),
            layout: Some(&glyph_layout),
            vertex: wgpu::VertexState {
                module: &glyph_shader,
                entry_point: Some("vs_main"),
                buffers: &[GlyphVertex::LAYOUT],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &glyph_shader,
                entry_point: Some("fs_main"),
                targets: &blend_target,
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // 4. First-class custom WGSL shader contract layout (dynamic uniform offsets)
        let custom_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gesso-custom-shader-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(
                        std::mem::size_of::<GessoUniforms>() as u64,
                    ),
                },
                count: None,
            }],
        });
        let custom_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("gesso-custom-shader-layout"),
                bind_group_layouts: &[&custom_bgl],
                push_constant_ranges: &[],
            });

        let align = device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(64) as usize;
        let uniform_slot_stride = std::mem::size_of::<GessoUniforms>().div_ceil(align) * align;

        Self {
            target_format,
            sdf_pipeline,
            area_pipeline,
            bezier_pipeline,
            glyph_pipeline,
            atlas_texture,
            glyph_bind_group,
            custom_bgl,
            custom_pipeline_layout,
            custom_shaders: Vec::new(),
            uniform_slot_stride,
            text: TextEngine::new(),
        }
    }

    pub fn text_engine(&self) -> &TextEngine {
        &self.text
    }

    pub fn measure_text(
        &self,
        text: &str,
        family: FontFamily,
        world_font_size: f64,
        max_width: Option<f64>,
    ) -> [f64; 2] {
        self.text.measure_text(text, family, world_font_size, max_width)
    }

    fn compile_custom_shader(
        &self,
        device: &wgpu::Device,
        slot_id: u32,
        wgsl_fragment_snippet: &str,
    ) -> Result<wgpu::RenderPipeline, String> {
        if !wgsl_fragment_snippet.contains("gesso_fragment") {
            return Err(
                "Custom WGSL shader must define `fn gesso_fragment(uv: vec2<f32>, local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32>`"
                    .to_string(),
            );
        }

        let user_line_offset = CUSTOM_SHADER_TEMPLATE
            .split("__GESSO_USER_FRAGMENT__")
            .next()
            .unwrap_or("")
            .lines()
            .count();
        let full_source =
            CUSTOM_SHADER_TEMPLATE.replace("__GESSO_USER_FRAGMENT__", wgsl_fragment_snippet);

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&format!("gesso-custom-shader-{slot_id}")),
            source: wgpu::ShaderSource::Wgsl(full_source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(&format!("gesso-custom-pipeline-{slot_id}")),
            layout: Some(&self.custom_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_gesso_custom"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_gesso_custom"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let validation_err = pollster::block_on(device.pop_error_scope());
        if let Some(err) = validation_err {
            return Err(format_wgsl_validation_error(&err.to_string(), user_line_offset));
        }

        Ok(pipeline)
    }

    /// Compile and register a custom WGSL fragment shader snippet implementing:
    /// `fn gesso_fragment(uv: vec2<f32>, local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32>`
    ///
    /// Invalid WGSL returns `Err(...)` cleanly via a `wgpu` validation error scope.
    pub fn register_shader(
        &mut self,
        device: &wgpu::Device,
        wgsl_fragment_snippet: &str,
    ) -> Result<ShaderId, String> {
        let id = self.custom_shaders.len() as u32;
        let pipeline = self.compile_custom_shader(device, id, wgsl_fragment_snippet)?;
        self.custom_shaders.push(pipeline);
        Ok(ShaderId(id))
    }

    /// Hot-recompile an existing custom WGSL shader in place at `shader_id`.
    ///
    /// On validation error, returns `Err(...)` and preserves the last-known-good pipeline
    /// at `shader_id` so rendering never crashes or flashes blank.
    pub fn update_shader(
        &mut self,
        device: &wgpu::Device,
        shader_id: ShaderId,
        wgsl_fragment_snippet: &str,
    ) -> Result<(), String> {
        let idx = shader_id.0 as usize;
        if idx >= self.custom_shaders.len() {
            return Err(format!("Unknown ShaderId({})", shader_id.0));
        }
        let pipeline = self.compile_custom_shader(device, shader_id.0, wgsl_fragment_snippet)?;
        self.custom_shaders[idx] = pipeline;
        Ok(())
    }

    /// Encode the entire `Scene` into `target_view` inside ONE single `wgpu::RenderPass`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        scene: &Scene,
        camera: &Camera2D,
        viewport: Viewport,
        time_secs: f32,
    ) -> Result<(), String> {
        let vp_w = viewport.width as f32;
        let vp_h = viewport.height as f32;
        let root_scissor = ScissorRect::full(viewport);
        let mut clip_stack: Vec<Option<ScissorRect>> = vec![Some(root_scissor)];

        let mut sdf_verts: Vec<SdfVertex> = Vec::new();
        let mut area_verts: Vec<AreaVertex> = Vec::new();
        let mut bezier_verts: Vec<BezierVertex> = Vec::new();
        let mut glyph_verts: Vec<GlyphVertex> = Vec::new();
        let mut custom_uniform_bytes: Vec<u8> = Vec::new();
        let mut custom_slot_count: u32 = 0;
        let mut batches: Vec<DrawBatch> = Vec::new();

        for cmd in &scene.commands {
            match cmd {
                DrawCmd::PushClip(world_rect) => {
                    let next = match clip_stack.last().copied().flatten() {
                        None => None,
                        Some(parent) => project_scissor(*world_rect, camera, viewport)
                            .and_then(|r| parent.intersect(r)),
                    };
                    clip_stack.push(next);
                }
                DrawCmd::PopClip => {
                    if clip_stack.len() > 1 {
                        clip_stack.pop();
                    }
                }
                DrawCmd::RoundedRect(c) => {
                    let Some(scissor) = clip_stack.last().copied().flatten() else {
                        continue;
                    };
                    let [sx, sy, sw, sh] = camera.world_rect_to_screen_f32(c.rect, viewport);
                    if sw <= 0.0 || sh <= 0.0 {
                        continue;
                    }
                    let half_w = sw * 0.5;
                    let half_h = sh * 0.5;
                    let radius = ((c.corner_radius * camera.zoom) as f32)
                        .clamp(0.0, half_w.min(half_h));
                    let border_w = ((c.border_width * camera.zoom) as f32).max(0.0);
                    let fill = c.fill.to_rgba_f32();
                    let border = c.border_color.to_rgba_f32();

                    let pad = 1.5f32;
                    let cx = sx + half_w;
                    let cy = sy + half_h;
                    let x0 = sx - pad;
                    let y0 = sy - pad;
                    let x1 = sx + sw + pad;
                    let y1 = sy + sh + pad;

                    let make_v = |px: f32, py: f32| SdfVertex {
                        pos_ndc: screen_to_ndc(px, py, vp_w, vp_h),
                        local_px: [px - cx, py - cy],
                        half_size_px: [half_w, half_h],
                        radius_border: [radius, border_w],
                        fill_color: fill,
                        border_color: border,
                    };

                    let start = sdf_verts.len() as u32;
                    sdf_verts.extend_from_slice(&[
                        make_v(x0, y0),
                        make_v(x0, y1),
                        make_v(x1, y1),
                        make_v(x0, y0),
                        make_v(x1, y1),
                        make_v(x1, y0),
                    ]);
                    let end = sdf_verts.len() as u32;
                    push_batch(&mut batches, scissor, BatchKind::Sdf, start..end);
                }
                DrawCmd::CubicBezier(c) => {
                    let Some(scissor) = clip_stack.last().copied().flatten() else {
                        continue;
                    };
                    let half_w = ((c.thickness * camera.zoom) * 0.5) as f32;
                    if half_w <= 0.0 {
                        continue;
                    }
                    let sp0 = camera.world_to_screen(c.p0, viewport);
                    let sp1 = camera.world_to_screen(c.p1, viewport);
                    let sp2 = camera.world_to_screen(c.p2, viewport);
                    let sp3 = camera.world_to_screen(c.p3, viewport);
                    let pts = flatten_cubic_bezier(
                        sp0,
                        sp1,
                        sp2,
                        sp3,
                        BEZIER_FLATNESS_TOLERANCE_PX,
                    );
                    if pts.len() < 2 {
                        continue;
                    }

                    let color = c.color.to_rgba_f32();
                    let pad = half_w + 1.5;
                    let start = bezier_verts.len() as u32;

                    for seg in pts.windows(2) {
                        let a = [seg[0][0] as f32, seg[0][1] as f32];
                        let b = [seg[1][0] as f32, seg[1][1] as f32];
                        let dx = b[0] - a[0];
                        let dy = b[1] - a[1];
                        let len = (dx * dx + dy * dy).sqrt();
                        let (tx, ty) = if len > 1e-4 {
                            (dx / len, dy / len)
                        } else {
                            (1.0, 0.0)
                        };
                        let nx = -ty;
                        let ny = tx;

                        let p0 = [a[0] - tx * pad - nx * pad, a[1] - ty * pad - ny * pad];
                        let p1 = [a[0] - tx * pad + nx * pad, a[1] - ty * pad + ny * pad];
                        let p2 = [b[0] + tx * pad + nx * pad, b[1] + ty * pad + ny * pad];
                        let p3 = [b[0] + tx * pad - nx * pad, b[1] + ty * pad - ny * pad];

                        let make_v = |p: [f32; 2]| BezierVertex {
                            pos_ndc: screen_to_ndc(p[0], p[1], vp_w, vp_h),
                            p_px: p,
                            a_px: a,
                            b_px: b,
                            half_width_px: half_w,
                            color,
                        };
                        bezier_verts.extend_from_slice(&[
                            make_v(p0),
                            make_v(p1),
                            make_v(p2),
                            make_v(p0),
                            make_v(p2),
                            make_v(p3),
                        ]);
                    }
                    let end = bezier_verts.len() as u32;
                    if end > start {
                        push_batch(&mut batches, scissor, BatchKind::Bezier, start..end);
                    }
                }
                DrawCmd::Text(c) => {
                    let Some(scissor) = clip_stack.last().copied().flatten() else {
                        continue;
                    };
                    let screen_origin = camera.world_to_screen(c.origin, viewport);
                    let quads = self.text.layout_screen_glyphs(
                        &c.text,
                        c.family,
                        screen_origin,
                        c.font_size,
                        camera.zoom,
                        c.max_width,
                    );
                    if quads.is_empty() {
                        continue;
                    }
                    let color = c.color.to_rgba_f32();
                    let start = glyph_verts.len() as u32;
                    for q in quads {
                        let x0 = q.x;
                        let y0 = q.y;
                        let x1 = q.x + q.w;
                        let y1 = q.y + q.h;
                        let [u0, v0, u1, v1] = q.uv;
                        glyph_verts.extend_from_slice(&[
                            GlyphVertex {
                                pos_ndc: screen_to_ndc(x0, y0, vp_w, vp_h),
                                uv: [u0, v0],
                                color,
                            },
                            GlyphVertex {
                                pos_ndc: screen_to_ndc(x0, y1, vp_w, vp_h),
                                uv: [u0, v1],
                                color,
                            },
                            GlyphVertex {
                                pos_ndc: screen_to_ndc(x1, y1, vp_w, vp_h),
                                uv: [u1, v1],
                                color,
                            },
                            GlyphVertex {
                                pos_ndc: screen_to_ndc(x0, y0, vp_w, vp_h),
                                uv: [u0, v0],
                                color,
                            },
                            GlyphVertex {
                                pos_ndc: screen_to_ndc(x1, y1, vp_w, vp_h),
                                uv: [u1, v1],
                                color,
                            },
                            GlyphVertex {
                                pos_ndc: screen_to_ndc(x1, y0, vp_w, vp_h),
                                uv: [u1, v0],
                                color,
                            },
                        ]);
                    }
                    let end = glyph_verts.len() as u32;
                    push_batch(&mut batches, scissor, BatchKind::Glyph, start..end);
                }
                DrawCmd::ShaderRect(c) => {
                    let Some(scissor) = clip_stack.last().copied().flatten() else {
                        continue;
                    };
                    if (c.shader_id.0 as usize) >= self.custom_shaders.len() {
                        return Err(format!("Unknown ShaderId({})", c.shader_id.0));
                    }
                    let rect_px = camera.world_rect_to_screen_f32(c.rect, viewport);
                    if rect_px[2] <= 0.0 || rect_px[3] <= 0.0 {
                        continue;
                    }
                    let uniforms = GessoUniforms {
                        viewport_size: [vp_w, vp_h],
                        time: time_secs,
                        zoom: camera.zoom as f32,
                        rect_px,
                        corner_radius_px: (c.corner_radius * camera.zoom) as f32,
                        _pad0: 0.0,
                        _pad1: 0.0,
                        _pad2: 0.0,
                        params: c.params,
                    };
                    let slot = custom_slot_count;
                    custom_slot_count += 1;
                    let base = custom_uniform_bytes.len();
                    custom_uniform_bytes.resize(base + self.uniform_slot_stride, 0);
                    let raw = bytemuck::bytes_of(&uniforms);
                    custom_uniform_bytes[base..base + raw.len()].copy_from_slice(raw);
                    batches.push(DrawBatch {
                        scissor,
                        kind: BatchKind::CustomShader {
                            shader_id: c.shader_id,
                            slot,
                        },
                        range: 0..6,
                    });
                }
                DrawCmd::SparklineChart(c) => {
                    let Some(scissor) = clip_stack.last().copied().flatten() else {
                        continue;
                    };
                    let [sx, sy, sw, sh] = camera.world_rect_to_screen_f32(c.rect, viewport);
                    if sw <= 2.0 || sh <= 2.0 {
                        continue;
                    }

                    // 1. Rounded chart shell via SDF batch
                    let radius = ((c.corner_radius * camera.zoom) as f32)
                        .clamp(0.0, (sw * 0.5).min(sh * 0.5));
                    let border_w = (1.0 * camera.zoom as f32).max(0.75);
                    let start_bg = sdf_verts.len() as u32;
                    push_sdf_rect_verts(
                        &mut sdf_verts,
                        [sx, sy, sw, sh],
                        radius,
                        border_w,
                        c.background.to_rgba_f32(),
                        c.border_color.to_rgba_f32(),
                        vp_w,
                        vp_h,
                    );
                    push_batch(
                        &mut batches,
                        scissor,
                        BatchKind::Sdf,
                        start_bg..sdf_verts.len() as u32,
                    );

                    // Clip all chart internals tightly inside chart rect
                    let Some(plot_scissor) =
                        project_scissor(c.rect, camera, viewport).and_then(|r| scissor.intersect(r))
                    else {
                        continue;
                    };

                    let pad_x = (6.0 * camera.zoom as f32).clamp(2.0, sw * 0.12);
                    let pad_top = (15.0 * camera.zoom as f32).clamp(4.0, sh * 0.32);
                    let pad_bot = (6.0 * camera.zoom as f32).clamp(2.0, sh * 0.16);
                    let plot_x0 = sx + pad_x;
                    let plot_w = (sw - pad_x * 2.0).max(2.0);
                    let plot_y0 = sy + pad_top;
                    let plot_h = (sh - pad_top - pad_bot).max(2.0);
                    let plot_y1 = plot_y0 + plot_h;

                    // 2. Subtle horizontal gridlines
                    if c.grid_lines > 0 && c.grid_color.a > 0 {
                        let gc = c.grid_color.to_rgba_f32();
                        let start_g = bezier_verts.len() as u32;
                        for gi in 1..=c.grid_lines {
                            let t = gi as f32 / (c.grid_lines + 1) as f32;
                            let gy = plot_y0 + t * plot_h;
                            push_capsule_segment_verts(
                                &mut bezier_verts,
                                [plot_x0, gy],
                                [plot_x0 + plot_w, gy],
                                0.5,
                                gc,
                                vp_w,
                                vp_h,
                            );
                        }
                        if bezier_verts.len() as u32 > start_g {
                            push_batch(
                                &mut batches,
                                plot_scissor,
                                BatchKind::Bezier,
                                start_g..bezier_verts.len() as u32,
                            );
                        }
                    }

                    // 3. Per-series smooth gradient area fills, AA polylines, and terminal dots
                    for series in &c.series {
                        let finite: Vec<f64> = series
                            .values
                            .iter()
                            .copied()
                            .filter(|v| v.is_finite())
                            .collect();
                        if finite.is_empty() {
                            continue;
                        }

                        let (lo, hi) = match series.domain {
                            Some([d_lo, d_hi])
                                if d_lo.is_finite() && d_hi.is_finite() && d_hi > d_lo =>
                            {
                                (d_lo, d_hi)
                            }
                            _ => {
                                let mut min_v = f64::INFINITY;
                                let mut max_v = f64::NEG_INFINITY;
                                for &v in &finite {
                                    min_v = min_v.min(v);
                                    max_v = max_v.max(v);
                                }
                                let span = max_v - min_v;
                                if span.abs() < 1e-9 {
                                    (min_v - 1.0, max_v + 1.0)
                                } else {
                                    (min_v - span * 0.08, max_v + span * 0.08)
                                }
                            }
                        };
                        let inv_span = 1.0 / (hi - lo);

                        let n = finite.len();
                        let mut pts: Vec<[f32; 2]> = Vec::with_capacity(n);
                        for (i, &val) in finite.iter().enumerate() {
                            let tx = if n == 1 {
                                0.5
                            } else {
                                i as f32 / (n - 1) as f32
                            };
                            let norm = ((val - lo) * inv_span).clamp(0.0, 1.0) as f32;
                            pts.push([plot_x0 + tx * plot_w, plot_y1 - norm * plot_h]);
                        }

                        // 3a. Smooth vertical-gradient area fill beneath polyline
                        if series.fill_color.a > 0 && pts.len() >= 2 {
                            let top_col = series.fill_color.to_rgba_f32();
                            let bot_col = [top_col[0], top_col[1], top_col[2], 0.0];
                            let start_a = area_verts.len() as u32;
                            for seg in pts.windows(2) {
                                let a = seg[0];
                                let b = seg[1];
                                let a_ndc = screen_to_ndc(a[0], a[1], vp_w, vp_h);
                                let b_ndc = screen_to_ndc(b[0], b[1], vp_w, vp_h);
                                let ab_ndc = screen_to_ndc(a[0], plot_y1, vp_w, vp_h);
                                let bb_ndc = screen_to_ndc(b[0], plot_y1, vp_w, vp_h);
                                area_verts.extend_from_slice(&[
                                    AreaVertex { pos_ndc: a_ndc, color: top_col },
                                    AreaVertex { pos_ndc: ab_ndc, color: bot_col },
                                    AreaVertex { pos_ndc: bb_ndc, color: bot_col },
                                    AreaVertex { pos_ndc: a_ndc, color: top_col },
                                    AreaVertex { pos_ndc: bb_ndc, color: bot_col },
                                    AreaVertex { pos_ndc: b_ndc, color: top_col },
                                ]);
                            }
                            if area_verts.len() as u32 > start_a {
                                push_batch(
                                    &mut batches,
                                    plot_scissor,
                                    BatchKind::Area,
                                    start_a..area_verts.len() as u32,
                                );
                            }
                        }

                        // 3b. Anti-aliased SDF capsule polyline
                        if pts.len() >= 2 {
                            let stroke_col = series.stroke_color.to_rgba_f32();
                            let half_w = ((series.stroke_width * camera.zoom) * 0.5).max(0.75) as f32;
                            let start_b = bezier_verts.len() as u32;
                            for seg in pts.windows(2) {
                                push_capsule_segment_verts(
                                    &mut bezier_verts,
                                    seg[0],
                                    seg[1],
                                    half_w,
                                    stroke_col,
                                    vp_w,
                                    vp_h,
                                );
                            }
                            if bezier_verts.len() as u32 > start_b {
                                push_batch(
                                    &mut batches,
                                    plot_scissor,
                                    BatchKind::Bezier,
                                    start_b..bezier_verts.len() as u32,
                                );
                            }
                        }

                        // 3c. Terminal reading dot at latest sample
                        if let Some(&last) = pts.last() {
                            let dot_r = ((series.stroke_width * 1.45) * camera.zoom)
                                .clamp(2.2, 5.5) as f32;
                            let start_d = sdf_verts.len() as u32;
                            push_sdf_rect_verts(
                                &mut sdf_verts,
                                [last[0] - dot_r, last[1] - dot_r, dot_r * 2.0, dot_r * 2.0],
                                dot_r,
                                1.0,
                                series.stroke_color.to_rgba_f32(),
                                Color::from_hex(0x0F172A).to_rgba_f32(),
                                vp_w,
                                vp_h,
                            );
                            push_batch(
                                &mut batches,
                                plot_scissor,
                                BatchKind::Sdf,
                                start_d..sdf_verts.len() as u32,
                            );
                        }
                    }
                }
            }
        }

        // Upload dirty glyph atlas before starting the single render pass.
        if self.text.is_dirty() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                self.text.atlas_pixels(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS_SIZE),
                    rows_per_image: Some(ATLAS_SIZE),
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: ATLAS_SIZE,
                    depth_or_array_layers: 1,
                },
            );
            self.text.clear_dirty();
        }

        let sdf_vb = (!sdf_verts.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gesso-sdf-vb"),
                contents: bytemuck::cast_slice(&sdf_verts),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let area_vb = (!area_verts.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gesso-area-vb"),
                contents: bytemuck::cast_slice(&area_verts),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let bezier_vb = (!bezier_verts.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gesso-bezier-vb"),
                contents: bytemuck::cast_slice(&bezier_verts),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let glyph_vb = (!glyph_verts.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gesso-glyph-vb"),
                contents: bytemuck::cast_slice(&glyph_verts),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let custom_bg = (!custom_uniform_bytes.is_empty()).then(|| {
            let ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gesso-custom-uniforms"),
                contents: &custom_uniform_bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gesso-custom-shader-bg"),
                layout: &self.custom_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &ub,
                        offset: 0,
                        size: NonZeroU64::new(std::mem::size_of::<GessoUniforms>() as u64),
                    }),
                }],
            })
        });

        // Execute ALL primitives in ONE single wgpu::RenderPass in strict painter's order.
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("gesso-unified-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(scene.background.to_wgpu_color()),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });

        let mut active_scissor: Option<ScissorRect> = None;
        for batch in &batches {
            if active_scissor != Some(batch.scissor) {
                pass.set_scissor_rect(
                    batch.scissor.x,
                    batch.scissor.y,
                    batch.scissor.w,
                    batch.scissor.h,
                );
                active_scissor = Some(batch.scissor);
            }

            match batch.kind {
                BatchKind::Sdf => {
                    if let Some(vb) = &sdf_vb {
                        pass.set_pipeline(&self.sdf_pipeline);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.draw(batch.range.clone(), 0..1);
                    }
                }
                BatchKind::Area => {
                    if let Some(vb) = &area_vb {
                        pass.set_pipeline(&self.area_pipeline);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.draw(batch.range.clone(), 0..1);
                    }
                }
                BatchKind::Bezier => {
                    if let Some(vb) = &bezier_vb {
                        pass.set_pipeline(&self.bezier_pipeline);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.draw(batch.range.clone(), 0..1);
                    }
                }
                BatchKind::Glyph => {
                    if let Some(vb) = &glyph_vb {
                        pass.set_pipeline(&self.glyph_pipeline);
                        pass.set_bind_group(0, &self.glyph_bind_group, &[]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.draw(batch.range.clone(), 0..1);
                    }
                }
                BatchKind::CustomShader { shader_id, slot } => {
                    if let Some(bg) = &custom_bg {
                        let offset = (slot as usize * self.uniform_slot_stride) as u32;
                        pass.set_pipeline(&self.custom_shaders[shader_id.0 as usize]);
                        pass.set_bind_group(0, bg, &[offset]);
                        pass.draw(0..6, 0..1);
                    }
                }
            }
        }

        Ok(())
    }
}

#[inline]
fn screen_to_ndc(px: f32, py: f32, vp_w: f32, vp_h: f32) -> [f32; 2] {
    [(px / vp_w) * 2.0 - 1.0, 1.0 - (py / vp_h) * 2.0]
}

#[allow(clippy::too_many_arguments)]
fn push_sdf_rect_verts(
    out: &mut Vec<SdfVertex>,
    rect_px: [f32; 4],
    radius: f32,
    border_w: f32,
    fill: [f32; 4],
    border: [f32; 4],
    vp_w: f32,
    vp_h: f32,
) {
    let [sx, sy, sw, sh] = rect_px;
    let half_w = sw * 0.5;
    let half_h = sh * 0.5;
    let pad = 1.5f32;
    let cx = sx + half_w;
    let cy = sy + half_h;
    let x0 = sx - pad;
    let y0 = sy - pad;
    let x1 = sx + sw + pad;
    let y1 = sy + sh + pad;

    let make_v = |px: f32, py: f32| SdfVertex {
        pos_ndc: screen_to_ndc(px, py, vp_w, vp_h),
        local_px: [px - cx, py - cy],
        half_size_px: [half_w, half_h],
        radius_border: [radius, border_w],
        fill_color: fill,
        border_color: border,
    };

    out.extend_from_slice(&[
        make_v(x0, y0),
        make_v(x0, y1),
        make_v(x1, y1),
        make_v(x0, y0),
        make_v(x1, y1),
        make_v(x1, y0),
    ]);
}

#[allow(clippy::too_many_arguments)]
fn push_capsule_segment_verts(
    out: &mut Vec<BezierVertex>,
    a: [f32; 2],
    b: [f32; 2],
    half_w: f32,
    color: [f32; 4],
    vp_w: f32,
    vp_h: f32,
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = (dx * dx + dy * dy).sqrt();
    let (tx, ty) = if len > 1e-4 {
        (dx / len, dy / len)
    } else {
        (1.0, 0.0)
    };
    let nx = -ty;
    let ny = tx;
    let pad = half_w + 1.5;

    let p0 = [a[0] - tx * pad - nx * pad, a[1] - ty * pad - ny * pad];
    let p1 = [a[0] - tx * pad + nx * pad, a[1] - ty * pad + ny * pad];
    let p2 = [b[0] + tx * pad + nx * pad, b[1] + ty * pad + ny * pad];
    let p3 = [b[0] + tx * pad - nx * pad, b[1] + ty * pad - ny * pad];

    let make_v = |p: [f32; 2]| BezierVertex {
        pos_ndc: screen_to_ndc(p[0], p[1], vp_w, vp_h),
        p_px: p,
        a_px: a,
        b_px: b,
        half_width_px: half_w,
        color,
    };
    out.extend_from_slice(&[
        make_v(p0),
        make_v(p1),
        make_v(p2),
        make_v(p0),
        make_v(p2),
        make_v(p3),
    ]);
}

fn project_scissor(rect: WorldRect, camera: &Camera2D, vp: Viewport) -> Option<ScissorRect> {
    let tl = camera.world_to_screen([rect.x, rect.y], vp);
    let br = camera.world_to_screen([rect.x + rect.w, rect.y + rect.h], vp);
    let x0 = tl[0].floor().clamp(0.0, vp.width as f64) as u32;
    let y0 = tl[1].floor().clamp(0.0, vp.height as f64) as u32;
    let x1 = br[0].ceil().clamp(0.0, vp.width as f64) as u32;
    let y1 = br[1].ceil().clamp(0.0, vp.height as f64) as u32;
    if x1 > x0 && y1 > y0 {
        Some(ScissorRect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    } else {
        None
    }
}

fn push_batch(
    batches: &mut Vec<DrawBatch>,
    scissor: ScissorRect,
    kind: BatchKind,
    range: Range<u32>,
) {
    if let Some(last) = batches.last_mut() {
        if last.scissor == scissor && last.kind == kind && last.range.end == range.start {
            last.range.end = range.end;
            return;
        }
    }
    batches.push(DrawBatch {
        scissor,
        kind,
        range,
    });
}

/// Condense verbose `wgpu`/`naga` validation output into a readable inline diagnostic
/// with line numbers adjusted relative to the user's `gesso_fragment` snippet.
fn format_wgsl_validation_error(raw: &str, user_line_offset: usize) -> String {
    let mut reason: Option<String> = None;
    let mut loc: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if reason.is_none() {
            if let Some((_, rhs)) = trimmed.split_once("parsing error:") {
                let m = rhs.trim();
                if !m.is_empty() {
                    reason = Some(m.to_string());
                }
            } else if let Some((_, rhs)) = trimmed.split_once("validation error:") {
                let m = rhs.trim();
                if !m.is_empty() {
                    reason = Some(m.to_string());
                }
            } else if let Some(msg) = trimmed.strip_prefix("error:") {
                let m = msg.trim();
                if !m.is_empty() {
                    reason = Some(m.to_string());
                }
            }
        }
        if loc.is_none() {
            if let Some(pos) = trimmed.find("wgsl:") {
                let tail = &trimmed[pos + 5..];
                let mut parts = tail.split(':');
                if let (Some(l_str), Some(c_str)) = (parts.next(), parts.next()) {
                    if let Ok(raw_line) = l_str.parse::<usize>() {
                        let col: String = c_str
                            .chars()
                            .take_while(|ch| ch.is_ascii_digit())
                            .collect();
                        let user_line = raw_line.saturating_sub(user_line_offset).max(1);
                        if col.is_empty() {
                            loc = Some(format!("line {user_line}"));
                        } else {
                            loc = Some(format!("line {user_line}:{col}"));
                        }
                    }
                }
            }
        }
    }

    if reason.is_none() {
        for line in raw.lines() {
            let t = line.trim();
            if t.is_empty()
                || t.starts_with("Validation Error")
                || t.starts_with("Caused by")
                || t.starts_with("In Device::")
                || t.starts_with("In ShaderModule")
                || t.starts_with("┌")
                || t.starts_with("│")
                || t.starts_with("└")
                || t.chars().all(|c| c.is_ascii_digit() || c == ' ' || c == '│' || c == '^')
            {
                continue;
            }
            reason = Some(t.to_string());
            break;
        }
    }

    match (loc, reason) {
        (Some(l), Some(r)) => format!("WGSL {l}: {r}"),
        (None, Some(r)) => format!("WGSL error: {r}"),
        _ => "WGSL shader validation failed".to_string(),
    }
}
