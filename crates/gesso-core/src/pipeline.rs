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
use crate::scene::{Color, DrawCmd, FontFamily, ImageFilter, ImageId, Scene, ShaderId};
use crate::text::{ATLAS_SIZE, TextEngine};
use crate::vector::{dash_polyline_segments, triangulate_polygon};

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

/// Per-frame culling, batching, and glyph-atlas statistics recorded by `GessoPipeline`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub total_commands: usize,
    pub culled_commands: usize,
    pub rendered_commands: usize,
    pub batch_count: usize,
    pub atlas_evictions: u64,
    pub atlas_repacks: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SdfVertex {
    pos_ndc: [f32; 2],
    local_px: [f32; 2],
    half_size_px: [f32; 2],
    /// `[corner_radius_px, border_width_px, shadow_blur_px, 0.0]`
    shape_params: [f32; 4],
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
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 40,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 56,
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
struct GradientVertex {
    pos_ndc: [f32; 2],
    local_px: [f32; 2],
    half_size_px: [f32; 2],
    /// `[corner_radius_px, border_width_px, cos_angle, sin_angle]`
    shape_params: [f32; 4],
    start_color: [f32; 4],
    end_color: [f32; 4],
    border_color: [f32; 4],
}

impl GradientVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<GradientVertex>() as wgpu::BufferAddress,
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
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 40,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 56,
                shader_location: 5,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 72,
                shader_location: 6,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ImageVertex {
    pos_ndc: [f32; 2],
    uv: [f32; 2],
    local_px: [f32; 2],
    half_size_px: [f32; 2],
    /// `[corner_radius_px, border_width_px, 0.0, 0.0]`
    shape_params: [f32; 4],
    tint: [f32; 4],
    border_color: [f32; 4],
}

impl ImageVertex {
    const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<ImageVertex>() as wgpu::BufferAddress,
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
            wgpu::VertexAttribute {
                offset: 64,
                shader_location: 6,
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
    Gradient,
    Image { image_id: ImageId },
    Area,
    Bezier,
    Glyph,
    CustomShader { shader_id: ShaderId, slot: u32 },
}

struct RegisteredImage {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    filter: ImageFilter,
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
    gradient_pipeline: wgpu::RenderPipeline,
    image_pipeline: wgpu::RenderPipeline,
    image_bgl: wgpu::BindGroupLayout,
    image_sampler_linear: wgpu::Sampler,
    image_sampler_nearest: wgpu::Sampler,
    images: Vec<RegisteredImage>,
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
    last_frame_stats: FrameStats,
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

        // 1b. Arbitrary-angle linear gradient SDF rounded-rect pipeline
        let gradient_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gesso-gradient-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/gradient_rect.wgsl").into()),
        });
        let gradient_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gesso-gradient-pipeline"),
            layout: Some(&empty_layout),
            vertex: wgpu::VertexState {
                module: &gradient_shader,
                entry_point: Some("vs_main"),
                buffers: &[GradientVertex::LAYOUT],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &gradient_shader,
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

        // 1c. GPU RGBA image / texture quad pipeline with SDF rounded corners
        let image_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gesso-image-bgl"),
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
        let image_sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gesso-image-sampler-linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let image_sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gesso-image-sampler-nearest"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let image_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gesso-image-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/image_quad.wgsl").into()),
        });
        let image_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gesso-image-layout"),
            bind_group_layouts: &[&image_bgl],
            push_constant_ranges: &[],
        });
        let image_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gesso-image-pipeline"),
            layout: Some(&image_layout),
            vertex: wgpu::VertexState {
                module: &image_shader,
                entry_point: Some("vs_main"),
                buffers: &[ImageVertex::LAYOUT],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &image_shader,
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

        // 1d. Smooth vertical-gradient area-fill & polygon-fill pipeline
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
            gradient_pipeline,
            image_pipeline,
            image_bgl,
            image_sampler_linear,
            image_sampler_nearest,
            images: Vec::new(),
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
            last_frame_stats: FrameStats::default(),
        }
    }

    pub fn text_engine(&self) -> &TextEngine {
        &self.text
    }

    pub fn last_frame_stats(&self) -> FrameStats {
        self.last_frame_stats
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

    fn upload_rgba_texture(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: ImageFilter,
    ) -> Result<RegisteredImage, String> {
        if width == 0 || height == 0 {
            return Err("Image width and height must be > 0".to_string());
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "Image dimensions overflow".to_string())?;
        if rgba.len() != expected {
            return Err(format!(
                "Image RGBA buffer length mismatch: got {}, expected {} ({width}x{height}x4)",
                rgba.len(),
                expected
            ));
        }

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gesso-user-image"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = match filter {
            ImageFilter::Linear => &self.image_sampler_linear,
            ImageFilter::Nearest => &self.image_sampler_nearest,
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gesso-user-image-bg"),
            layout: &self.image_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Ok(RegisteredImage {
            texture,
            bind_group,
            width,
            height,
            filter,
        })
    }

    /// Upload an RGBA8 image texture for single-pass rendering via `DrawCmd::ImageRect`.
    pub fn register_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: ImageFilter,
    ) -> Result<ImageId, String> {
        let entry = self.upload_rgba_texture(device, queue, width, height, rgba, filter)?;
        let id = self.images.len() as u32;
        self.images.push(entry);
        Ok(ImageId(id))
    }

    /// Update an existing GPU image texture in-place (reusing the GPU texture without reallocation
    /// when dimensions and `ImageFilter` are unchanged).
    #[allow(clippy::too_many_arguments)]
    pub fn update_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image_id: ImageId,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: ImageFilter,
    ) -> Result<(), String> {
        let idx = image_id.0 as usize;
        if idx >= self.images.len() {
            return Err(format!("Unknown ImageId({})", image_id.0));
        }
        if width == 0 || height == 0 {
            return Err("Image width and height must be > 0".to_string());
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "Image dimensions overflow".to_string())?;
        if rgba.len() != expected {
            return Err(format!(
                "Image RGBA buffer length mismatch: got {}, expected {} ({width}x{height}x4)",
                rgba.len(),
                expected
            ));
        }
        let existing = &self.images[idx];
        if existing.width == width && existing.height == height && existing.filter == filter {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &existing.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            return Ok(());
        }
        let entry = self.upload_rgba_texture(device, queue, width, height, rgba, filter)?;
        self.images[idx] = entry;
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
        let frustum_world = camera
            .visible_world_rect(viewport)
            .expand(2.0 / camera.zoom.max(Camera2D::MIN_ZOOM));

        self.text.begin_frame();

        let mut sdf_verts: Vec<SdfVertex> = Vec::new();
        let mut gradient_verts: Vec<GradientVertex> = Vec::new();
        let mut image_verts: Vec<ImageVertex> = Vec::new();
        let mut area_verts: Vec<AreaVertex> = Vec::new();
        let mut bezier_verts: Vec<BezierVertex> = Vec::new();
        let mut glyph_verts: Vec<GlyphVertex> = Vec::new();
        let mut custom_uniform_bytes: Vec<u8> = Vec::new();
        let mut batches: Vec<DrawBatch> = Vec::new();
        let mut total_commands = 0usize;
        let mut culled_commands = 0usize;
        let mut rendered_commands = 0usize;

        // Re-encode once if the glyph atlas repacks mid-frame so every glyph quad in the
        // submitted frame references consistent, uncorrupted UVs in the uploaded texture.
        for attempt in 0..2 {
            let gen_before = self.text.atlas_generation();
            let mut clip_stack: Vec<Option<ScissorRect>> = vec![Some(root_scissor)];
            sdf_verts.clear();
            gradient_verts.clear();
            image_verts.clear();
            area_verts.clear();
            bezier_verts.clear();
            glyph_verts.clear();
            custom_uniform_bytes.clear();
            let mut custom_slot_count: u32 = 0;
            batches.clear();
            total_commands = 0;
            culled_commands = 0;
            rendered_commands = 0;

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
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if !c.rect.expand(c.border_width * 0.5).intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
                        let [sx, sy, sw, sh] = camera.world_rect_to_screen_f32(c.rect, viewport);
                        if sw <= 0.0 || sh <= 0.0 {
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;
                        let half_w = sw * 0.5;
                        let half_h = sh * 0.5;
                        let radius = ((c.corner_radius * camera.zoom) as f32)
                            .clamp(0.0, half_w.min(half_h));
                        let border_w = ((c.border_width * camera.zoom) as f32).max(0.0);
                        let start = sdf_verts.len() as u32;
                        push_sdf_rect_verts(
                            &mut sdf_verts,
                            [sx, sy, sw, sh],
                            radius,
                            border_w,
                            c.fill.to_rgba_f32(),
                            c.border_color.to_rgba_f32(),
                            vp_w,
                            vp_h,
                        );
                        let end = sdf_verts.len() as u32;
                        push_batch(&mut batches, scissor, BatchKind::Sdf, start..end);
                    }
                    DrawCmd::LinearGradientRect(c) => {
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if !c.rect.expand(c.border_width * 0.5).intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
                        let [sx, sy, sw, sh] = camera.world_rect_to_screen_f32(c.rect, viewport);
                        if sw <= 0.0 || sh <= 0.0 {
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;
                        let radius = ((c.corner_radius * camera.zoom) as f32)
                            .clamp(0.0, (sw * 0.5).min(sh * 0.5));
                        let border_w = ((c.border_width * camera.zoom) as f32).max(0.0);
                        let rad = c.angle_deg.to_radians();
                        let start = gradient_verts.len() as u32;
                        push_gradient_rect_verts(
                            &mut gradient_verts,
                            [sx, sy, sw, sh],
                            radius,
                            border_w,
                            rad.cos() as f32,
                            rad.sin() as f32,
                            c.start_color.to_rgba_f32(),
                            c.end_color.to_rgba_f32(),
                            c.border_color.to_rgba_f32(),
                            vp_w,
                            vp_h,
                        );
                        let end = gradient_verts.len() as u32;
                        push_batch(&mut batches, scissor, BatchKind::Gradient, start..end);
                    }
                    DrawCmd::ImageRect(c) => {
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if (c.image_id.0 as usize) >= self.images.len() {
                            return Err(format!("Unknown ImageId({})", c.image_id.0));
                        }
                        if !c.rect.expand(c.border_width * 0.5).intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
                        let [sx, sy, sw, sh] = camera.world_rect_to_screen_f32(c.rect, viewport);
                        if sw <= 0.0 || sh <= 0.0 {
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;
                        let radius = ((c.corner_radius * camera.zoom) as f32)
                            .clamp(0.0, (sw * 0.5).min(sh * 0.5));
                        let border_w = ((c.border_width * camera.zoom) as f32).max(0.0);
                        let start = image_verts.len() as u32;
                        push_image_rect_verts(
                            &mut image_verts,
                            [sx, sy, sw, sh],
                            c.uv_rect,
                            radius,
                            border_w,
                            c.tint.to_rgba_f32(),
                            c.border_color.to_rgba_f32(),
                            vp_w,
                            vp_h,
                        );
                        let end = image_verts.len() as u32;
                        push_batch(
                            &mut batches,
                            scissor,
                            BatchKind::Image {
                                image_id: c.image_id,
                            },
                            start..end,
                        );
                    }
                    DrawCmd::VectorPath(c) => {
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if c.points.len() < 2 {
                            culled_commands += 1;
                            continue;
                        }
                        let mut min_x = f64::INFINITY;
                        let mut max_x = f64::NEG_INFINITY;
                        let mut min_y = f64::INFINITY;
                        let mut max_y = f64::NEG_INFINITY;
                        for &p in &c.points {
                            if p[0].is_finite() && p[1].is_finite() {
                                min_x = min_x.min(p[0]);
                                max_x = max_x.max(p[0]);
                                min_y = min_y.min(p[1]);
                                max_y = max_y.max(p[1]);
                            }
                        }
                        if !min_x.is_finite() {
                            culled_commands += 1;
                            continue;
                        }
                        let bounds = WorldRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
                            .expand(c.stroke_width * 0.5 + 1.0);
                        if !bounds.intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
                        let mut drew_any = false;
                        // 1. Optional solid fill for closed polygons via ear-clipping triangulation
                        if c.closed && c.fill.a > 0 && c.points.len() >= 3 {
                            let tris = triangulate_polygon(&c.points);
                            if !tris.is_empty() {
                                let col = c.fill.to_rgba_f32();
                                let start_a = area_verts.len() as u32;
                                for [i0, i1, i2] in tris {
                                    let s0 = camera.world_to_screen(c.points[i0], viewport);
                                    let s1 = camera.world_to_screen(c.points[i1], viewport);
                                    let s2 = camera.world_to_screen(c.points[i2], viewport);
                                    area_verts.extend_from_slice(&[
                                        AreaVertex {
                                            pos_ndc: screen_to_ndc(
                                                s0[0] as f32,
                                                s0[1] as f32,
                                                vp_w,
                                                vp_h,
                                            ),
                                            color: col,
                                        },
                                        AreaVertex {
                                            pos_ndc: screen_to_ndc(
                                                s1[0] as f32,
                                                s1[1] as f32,
                                                vp_w,
                                                vp_h,
                                            ),
                                            color: col,
                                        },
                                        AreaVertex {
                                            pos_ndc: screen_to_ndc(
                                                s2[0] as f32,
                                                s2[1] as f32,
                                                vp_w,
                                                vp_h,
                                            ),
                                            color: col,
                                        },
                                    ]);
                                }
                                let end_a = area_verts.len() as u32;
                                if end_a > start_a {
                                    push_batch(&mut batches, scissor, BatchKind::Area, start_a..end_a);
                                    drew_any = true;
                                }
                            }
                        }
                        // 2. Optional solid or dashed anti-aliased stroke via capsule pipeline
                        let half_w = ((c.stroke_width * camera.zoom) * 0.5) as f32;
                        if half_w > 0.0 && c.stroke_color.a > 0 {
                            let segs = dash_polyline_segments(&c.points, c.closed, &c.dash_pattern);
                            if !segs.is_empty() {
                                let col = c.stroke_color.to_rgba_f32();
                                let start_b = bezier_verts.len() as u32;
                                for (pa, pb) in segs {
                                    let sa = camera.world_to_screen(pa, viewport);
                                    let sb = camera.world_to_screen(pb, viewport);
                                    push_capsule_segment_verts(
                                        &mut bezier_verts,
                                        [sa[0] as f32, sa[1] as f32],
                                        [sb[0] as f32, sb[1] as f32],
                                        half_w,
                                        col,
                                        vp_w,
                                        vp_h,
                                    );
                                }
                                let end_b = bezier_verts.len() as u32;
                                if end_b > start_b {
                                    push_batch(
                                        &mut batches,
                                        scissor,
                                        BatchKind::Bezier,
                                        start_b..end_b,
                                    );
                                    drew_any = true;
                                }
                            }
                        }
                        if drew_any {
                            rendered_commands += 1;
                        } else {
                            culled_commands += 1;
                        }
                    }
                    DrawCmd::DropShadow(c) => {
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if c.color.a == 0 {
                            culled_commands += 1;
                            continue;
                        }
                        let shadow_world = WorldRect::new(
                            c.rect.x + c.offset[0] - c.spread,
                            c.rect.y + c.offset[1] - c.spread,
                            (c.rect.w + c.spread * 2.0).max(0.0),
                            (c.rect.h + c.spread * 2.0).max(0.0),
                        );
                        if !shadow_world
                            .expand(c.blur_radius * 2.0)
                            .intersects(frustum_world)
                        {
                            culled_commands += 1;
                            continue;
                        }
                        let [sx, sy, sw, sh] =
                            camera.world_rect_to_screen_f32(shadow_world, viewport);
                        if sw <= 0.0 || sh <= 0.0 {
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;
                        let blur_px = ((c.blur_radius * camera.zoom) as f32).max(0.5);
                        let radius = (((c.corner_radius + c.spread.max(0.0)) * camera.zoom) as f32)
                            .clamp(0.0, (sw * 0.5).min(sh * 0.5));
                        let start = sdf_verts.len() as u32;
                        push_sdf_shadow_verts(
                            &mut sdf_verts,
                            [sx, sy, sw, sh],
                            radius,
                            blur_px,
                            c.color.to_rgba_f32(),
                            vp_w,
                            vp_h,
                        );
                        let end = sdf_verts.len() as u32;
                        push_batch(&mut batches, scissor, BatchKind::Sdf, start..end);
                    }
                    DrawCmd::CubicBezier(c) => {
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        let min_x = c.p0[0].min(c.p1[0]).min(c.p2[0]).min(c.p3[0]);
                        let max_x = c.p0[0].max(c.p1[0]).max(c.p2[0]).max(c.p3[0]);
                        let min_y = c.p0[1].min(c.p1[1]).min(c.p2[1]).min(c.p3[1]);
                        let max_y = c.p0[1].max(c.p1[1]).max(c.p2[1]).max(c.p3[1]);
                        let hull = WorldRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
                            .expand(c.thickness * 0.5 + c.arrow_end);
                        if !hull.intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
                        let half_w = ((c.thickness * camera.zoom) * 0.5) as f32;
                        if half_w <= 0.0 && c.arrow_end <= 0.0 {
                            culled_commands += 1;
                            continue;
                        }
                        let sp0 = camera.world_to_screen(c.p0, viewport);
                        let sp1 = camera.world_to_screen(c.p1, viewport);
                        let sp2 = camera.world_to_screen(c.p2, viewport);
                        let sp3 = camera.world_to_screen(c.p3, viewport);
                        let mut pts = flatten_cubic_bezier(
                            sp0,
                            sp1,
                            sp2,
                            sp3,
                            BEZIER_FLATNESS_TOLERANCE_PX,
                        );
                        if pts.len() < 2 {
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;

                        let arrow_len_px = (c.arrow_end * camera.zoom) as f32;
                        let arrow_geom = if arrow_len_px >= 1.5 {
                            let dir = bezier_end_tangent(sp0, sp1, sp2, sp3, &pts);
                            let tip = [sp3[0] as f32, sp3[1] as f32];
                            let base = [
                                tip[0] - dir[0] as f32 * arrow_len_px,
                                tip[1] - dir[1] as f32 * arrow_len_px,
                            ];
                            let half_base = (arrow_len_px * 0.48).max(half_w * 1.45);
                            // Pull the round stroke cap back inside the arrowhead body so it
                            // never protrudes past the sharp arrowhead tip.
                            trim_polyline_end(&mut pts, (arrow_len_px * 0.72) as f64);
                            Some((base, tip, half_base))
                        } else {
                            None
                        };

                        let color = c.color.to_rgba_f32();
                        let start = bezier_verts.len() as u32;

                        if half_w > 0.0 && pts.len() >= 2 {
                            for seg in pts.windows(2) {
                                let a = [seg[0][0] as f32, seg[0][1] as f32];
                                let b = [seg[1][0] as f32, seg[1][1] as f32];
                                push_capsule_segment_verts(
                                    &mut bezier_verts,
                                    a,
                                    b,
                                    half_w,
                                    color,
                                    vp_w,
                                    vp_h,
                                );
                            }
                        }
                        if let Some((base, tip, half_base)) = arrow_geom {
                            push_arrow_verts(
                                &mut bezier_verts,
                                base,
                                tip,
                                half_base,
                                color,
                                vp_w,
                                vp_h,
                            );
                        }
                        let end = bezier_verts.len() as u32;
                        if end > start {
                            push_batch(&mut batches, scissor, BatchKind::Bezier, start..end);
                        }
                    }
                    DrawCmd::Text(c) => {
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if !text_conservative_world_bounds(c).intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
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
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;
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
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if (c.shader_id.0 as usize) >= self.custom_shaders.len() {
                            return Err(format!("Unknown ShaderId({})", c.shader_id.0));
                        }
                        if !c.rect.intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
                        let rect_px = camera.world_rect_to_screen_f32(c.rect, viewport);
                        if rect_px[2] <= 0.0 || rect_px[3] <= 0.0 {
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;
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
                        total_commands += 1;
                        let Some(scissor) = clip_stack.last().copied().flatten() else {
                            culled_commands += 1;
                            continue;
                        };
                        if !c.rect.intersects(frustum_world) {
                            culled_commands += 1;
                            continue;
                        }
                        let [sx, sy, sw, sh] = camera.world_rect_to_screen_f32(c.rect, viewport);
                        if sw <= 2.0 || sh <= 2.0 {
                            culled_commands += 1;
                            continue;
                        }
                        rendered_commands += 1;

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
                        let Some(plot_scissor) = project_scissor(c.rect, camera, viewport)
                            .and_then(|r| scissor.intersect(r))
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
                                        AreaVertex {
                                            pos_ndc: a_ndc,
                                            color: top_col,
                                        },
                                        AreaVertex {
                                            pos_ndc: ab_ndc,
                                            color: bot_col,
                                        },
                                        AreaVertex {
                                            pos_ndc: bb_ndc,
                                            color: bot_col,
                                        },
                                        AreaVertex {
                                            pos_ndc: a_ndc,
                                            color: top_col,
                                        },
                                        AreaVertex {
                                            pos_ndc: bb_ndc,
                                            color: bot_col,
                                        },
                                        AreaVertex {
                                            pos_ndc: b_ndc,
                                            color: top_col,
                                        },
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
                                let half_w =
                                    ((series.stroke_width * camera.zoom) * 0.5).max(0.75) as f32;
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

            if self.text.atlas_generation() == gen_before || attempt == 1 {
                break;
            }
        }

        self.last_frame_stats = FrameStats {
            total_commands,
            culled_commands,
            rendered_commands,
            batch_count: batches.len(),
            atlas_evictions: self.text.eviction_count(),
            atlas_repacks: self.text.repack_count(),
        };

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
        let gradient_vb = (!gradient_verts.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gesso-gradient-vb"),
                contents: bytemuck::cast_slice(&gradient_verts),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let image_vb = (!image_verts.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gesso-image-vb"),
                contents: bytemuck::cast_slice(&image_verts),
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
                BatchKind::Gradient => {
                    if let Some(vb) = &gradient_vb {
                        pass.set_pipeline(&self.gradient_pipeline);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.draw(batch.range.clone(), 0..1);
                    }
                }
                BatchKind::Image { image_id } => {
                    if let Some(vb) = &image_vb {
                        let img = &self.images[image_id.0 as usize];
                        pass.set_pipeline(&self.image_pipeline);
                        pass.set_bind_group(0, &img.bind_group, &[]);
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

    /// Render `scene` offscreen using an existing `device`/`queue` into an RGBA8 `RenderedFrame`
    /// (preserving all custom WGSL shaders registered on this pipeline; handles both RGBA and BGRA
    /// swapchain pipeline formats cleanly).
    #[allow(clippy::too_many_arguments)]
    pub fn render_offscreen_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        camera: &Camera2D,
        viewport: Viewport,
        time_secs: f32,
    ) -> Result<crate::headless::RenderedFrame, String> {
        if viewport.width == 0 || viewport.height == 0 {
            return Err("Viewport dimensions must be > 0".to_string());
        }

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gesso-snapshot-target"),
            size: wgpu::Extent3d {
                width: viewport.width,
                height: viewport.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let unpadded_bytes_per_row = viewport.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
        let buffer_size = (padded_bytes_per_row * viewport.height) as wgpu::BufferAddress;

        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gesso-snapshot-staging"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("gesso-snapshot-encoder"),
        });
        self.encode_scene(
            device,
            queue,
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
        queue.submit(std::iter::once(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| format!("Snapshot readback channel closed: {e}"))?
            .map_err(|e| format!("Snapshot buffer map failed: {e}"))?;

        let is_bgra = matches!(
            self.target_format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((unpadded_bytes_per_row * viewport.height) as usize);
        for row in 0..viewport.height as usize {
            let start = row * padded_bytes_per_row as usize;
            let end = start + unpadded_bytes_per_row as usize;
            if is_bgra {
                for px in mapped[start..end].chunks_exact(4) {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                }
            } else {
                rgba.extend_from_slice(&mapped[start..end]);
            }
        }
        drop(mapped);
        staging.unmap();

        Ok(crate::headless::RenderedFrame {
            width: viewport.width,
            height: viewport.height,
            rgba,
        })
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
        shape_params: [radius, border_w, 0.0, 0.0],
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
fn push_gradient_rect_verts(
    out: &mut Vec<GradientVertex>,
    rect_px: [f32; 4],
    radius: f32,
    border_w: f32,
    cos_a: f32,
    sin_a: f32,
    start_color: [f32; 4],
    end_color: [f32; 4],
    border_color: [f32; 4],
    vp_w: f32,
    vp_h: f32,
) {
    let [sx, sy, sw, sh] = rect_px;
    let half_w = sw * 0.5;
    let half_h = sh * 0.5;
    let pad = 1.0f32;
    let cx = sx + half_w;
    let cy = sy + half_h;
    let x0 = sx - pad;
    let y0 = sy - pad;
    let x1 = sx + sw + pad;
    let y1 = sy + sh + pad;

    let make_v = |px: f32, py: f32| GradientVertex {
        pos_ndc: screen_to_ndc(px, py, vp_w, vp_h),
        local_px: [px - cx, py - cy],
        half_size_px: [half_w, half_h],
        shape_params: [radius, border_w, cos_a, sin_a],
        start_color,
        end_color,
        border_color,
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
fn push_image_rect_verts(
    out: &mut Vec<ImageVertex>,
    rect_px: [f32; 4],
    uv_rect: [f32; 4],
    radius: f32,
    border_w: f32,
    tint: [f32; 4],
    border_color: [f32; 4],
    vp_w: f32,
    vp_h: f32,
) {
    let [sx, sy, sw, sh] = rect_px;
    let [u0, v0, u1, v1] = uv_rect;
    let half_w = sw * 0.5;
    let half_h = sh * 0.5;
    let pad = 1.0f32;
    let cx = sx + half_w;
    let cy = sy + half_h;
    let x0 = sx - pad;
    let y0 = sy - pad;
    let x1 = sx + sw + pad;
    let y1 = sy + sh + pad;
    let du = (u1 - u0) * (pad / sw.max(1e-4));
    let dv = (v1 - v0) * (pad / sh.max(1e-4));
    let pu0 = u0 - du;
    let pv0 = v0 - dv;
    let pu1 = u1 + du;
    let pv1 = v1 + dv;

    let make_v = |px: f32, py: f32, u: f32, v: f32| ImageVertex {
        pos_ndc: screen_to_ndc(px, py, vp_w, vp_h),
        uv: [u, v],
        local_px: [px - cx, py - cy],
        half_size_px: [half_w, half_h],
        shape_params: [radius, border_w, 0.0, 0.0],
        tint,
        border_color,
    };

    out.extend_from_slice(&[
        make_v(x0, y0, pu0, pv0),
        make_v(x0, y1, pu0, pv1),
        make_v(x1, y1, pu1, pv1),
        make_v(x0, y0, pu0, pv0),
        make_v(x1, y1, pu1, pv1),
        make_v(x1, y0, pu1, pv0),
    ]);
}

#[allow(clippy::too_many_arguments)]
fn push_sdf_shadow_verts(
    out: &mut Vec<SdfVertex>,
    rect_px: [f32; 4],
    radius: f32,
    blur_px: f32,
    color: [f32; 4],
    vp_w: f32,
    vp_h: f32,
) {
    let [sx, sy, sw, sh] = rect_px;
    let half_w = sw * 0.5;
    let half_h = sh * 0.5;
    // 1.6 * blur_px covers > 3.2 sigma (alpha < 0.001) without hard quad clipping.
    let pad = (blur_px * 1.6 + 2.0).max(2.0);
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
        shape_params: [radius, 0.0, blur_px, 0.0],
        fill_color: color,
        border_color: [0.0; 4],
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
fn push_arrow_verts(
    out: &mut Vec<BezierVertex>,
    base: [f32; 2],
    tip: [f32; 2],
    half_base: f32,
    color: [f32; 4],
    vp_w: f32,
    vp_h: f32,
) {
    let dx = tip[0] - base[0];
    let dy = tip[1] - base[1];
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 1e-4 {
        return;
    }
    let tx = dx / len;
    let ty = dy / len;
    let nx = -ty;
    let ny = tx;
    let pad_t = 2.0f32;
    let pad_n = half_base + 2.0f32;

    let p0 = [
        base[0] - tx * pad_t - nx * pad_n,
        base[1] - ty * pad_t - ny * pad_n,
    ];
    let p1 = [
        base[0] - tx * pad_t + nx * pad_n,
        base[1] - ty * pad_t + ny * pad_n,
    ];
    let p2 = [
        tip[0] + tx * pad_t + nx * pad_n,
        tip[1] + ty * pad_t + ny * pad_n,
    ];
    let p3 = [
        tip[0] + tx * pad_t - nx * pad_n,
        tip[1] + ty * pad_t - ny * pad_n,
    ];

    let make_v = |p: [f32; 2]| BezierVertex {
        pos_ndc: screen_to_ndc(p[0], p[1], vp_w, vp_h),
        p_px: p,
        a_px: base,
        b_px: tip,
        half_width_px: -half_base,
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

fn bezier_end_tangent(
    sp0: [f64; 2],
    sp1: [f64; 2],
    sp2: [f64; 2],
    sp3: [f64; 2],
    pts: &[[f64; 2]],
) -> [f64; 2] {
    for prev in [sp2, sp1, sp0] {
        let dx = sp3[0] - prev[0];
        let dy = sp3[1] - prev[1];
        let len = (dx * dx + dy * dy).sqrt();
        if len > 1e-6 {
            return [dx / len, dy / len];
        }
    }
    if pts.len() >= 2 {
        let a = pts[pts.len() - 2];
        let b = pts[pts.len() - 1];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = (dx * dx + dy * dy).sqrt();
        if len > 1e-6 {
            return [dx / len, dy / len];
        }
    }
    [1.0, 0.0]
}

fn trim_polyline_end(pts: &mut Vec<[f64; 2]>, mut trim_px: f64) {
    while pts.len() >= 2 && trim_px > 0.0 {
        let last = pts[pts.len() - 1];
        let prev = pts[pts.len() - 2];
        let dx = last[0] - prev[0];
        let dy = last[1] - prev[1];
        let seg_len = (dx * dx + dy * dy).sqrt();
        if seg_len <= trim_px {
            pts.pop();
            trim_px -= seg_len;
        } else {
            let keep = (seg_len - trim_px) / seg_len;
            let end_idx = pts.len() - 1;
            pts[end_idx] = [prev[0] + dx * keep, prev[1] + dy * keep];
            break;
        }
    }
}

/// Conservative `f64` world-space AABB for a `TextCmd` so off-screen text can be culled
/// before invoking `fontdue` shaping/rasterization with zero false culls.
fn text_conservative_world_bounds(c: &crate::scene::TextCmd) -> WorldRect {
    let mut explicit_lines = 1usize;
    let mut longest_chars = 0usize;
    let mut total_chars = 0usize;
    for line in c.text.split('\n') {
        let n = line.chars().count();
        longest_chars = longest_chars.max(n);
        total_chars += n;
    }
    explicit_lines = explicit_lines.max(c.text.split('\n').count());
    let char_adv = c.font_size * 1.15;
    let (w, est_lines) = match c.max_width {
        Some(mw) if mw > 0.0 => {
            let chars_per_line = (mw / (c.font_size * 0.45)).floor().max(1.0) as usize;
            let wrapped = total_chars.div_ceil(chars_per_line).max(1) + explicit_lines;
            (mw.max(c.font_size * 2.0), wrapped)
        }
        _ => ((longest_chars.max(1) as f64) * char_adv, explicit_lines),
    };
    let h = (est_lines as f64) * (c.font_size * 1.6) + c.font_size * 0.6;
    WorldRect::new(
        c.origin[0] - c.font_size * 0.3,
        c.origin[1] - c.font_size * 0.3,
        w + c.font_size * 0.6,
        h,
    )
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
