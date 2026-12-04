//! Unified ordered scene representation for Gesso's single-pass pipeline.

use std::f64::consts::TAU;

use crate::camera::WorldRect;
use crate::vector::{tessellate_arc, tessellate_ring_sector};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShaderId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ImageFilter {
    #[default]
    Linear,
    Nearest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFamily {
    Sans,
    Mono,
    SansBold,
    MonoBold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 0xFF }
    }

    /// Construct an opaque color from `0xRRGGBB`.
    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 0xFF,
        }
    }

    pub const fn with_alpha(mut self, a: u8) -> Self {
        self.a = a;
        self
    }

    #[inline]
    pub fn to_rgba_f32(self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }

    #[inline]
    pub fn to_wgpu_color(self) -> wgpu::Color {
        wgpu::Color {
            r: self.r as f64 / 255.0,
            g: self.g as f64 / 255.0,
            b: self.b as f64 / 255.0,
            a: self.a as f64 / 255.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundedRectCmd {
    pub rect: WorldRect,
    pub corner_radius: f64,
    pub fill: Color,
    pub border_width: f64,
    pub border_color: Color,
}

/// Analytic single-pass rounded-box drop shadow (`SPEC-011`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DropShadowCmd {
    pub rect: WorldRect,
    pub corner_radius: f64,
    pub offset: [f64; 2],
    pub blur_radius: f64,
    pub spread: f64,
    pub color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicBezierCmd {
    pub p0: [f64; 2],
    pub p1: [f64; 2],
    pub p2: [f64; 2],
    pub p3: [f64; 2],
    pub thickness: f64,
    pub color: Color,
    /// Optional directed arrowhead length in world units at `p3` (`0.0` = no arrowhead).
    pub arrow_end: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextCmd {
    pub origin: [f64; 2],
    pub text: String,
    pub family: FontFamily,
    pub font_size: f64,
    pub color: Color,
    pub max_width: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShaderRectCmd {
    pub rect: WorldRect,
    pub corner_radius: f64,
    pub shader_id: ShaderId,
    pub params: [f32; 4],
}

/// One time-series trace rendered inside a `SparklineChartCmd`.
#[derive(Debug, Clone, PartialEq)]
pub struct SparklineSeries {
    pub label: String,
    pub values: Vec<f64>,
    pub stroke_color: Color,
    /// Translucent vertical-gradient fill beneath the curve (`alpha == 0` disables area fill).
    pub fill_color: Color,
    pub stroke_width: f64,
    /// Optional explicit `[min, max]` Y-axis domain; when `None`, auto-scales from finite samples.
    pub domain: Option<[f64; 2]>,
}

impl SparklineSeries {
    pub fn new(label: impl Into<String>, values: Vec<f64>, stroke_color: Color) -> Self {
        Self {
            label: label.into(),
            values,
            stroke_color,
            fill_color: stroke_color.with_alpha(64),
            stroke_width: 2.0,
            domain: None,
        }
    }
}

/// Anti-aliased multi-series GPU sparkline / area chart primitive executed in the unified pass.
#[derive(Debug, Clone, PartialEq)]
pub struct SparklineChartCmd {
    pub rect: WorldRect,
    pub corner_radius: f64,
    pub background: Color,
    pub border_color: Color,
    pub grid_color: Color,
    pub grid_lines: u32,
    pub series: Vec<SparklineSeries>,
}

/// GPU RGBA image / texture quad with SDF rounded corners and optional border (`SPEC-015`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageRectCmd {
    pub rect: WorldRect,
    pub corner_radius: f64,
    pub image_id: ImageId,
    /// Normalized texture UV bounds `[u0, v0, u1, v1]` (default `[0.0, 0.0, 1.0, 1.0]`).
    pub uv_rect: [f32; 4],
    pub tint: Color,
    pub border_width: f64,
    pub border_color: Color,
}

/// Arbitrary-angle linear gradient rounded rectangle (`SPEC-015`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearGradientRectCmd {
    pub rect: WorldRect,
    pub corner_radius: f64,
    pub start_color: Color,
    pub end_color: Color,
    /// Gradient angle in degrees (`0.0` = left-to-right, `90.0` = top-to-bottom).
    pub angle_deg: f64,
    pub border_width: f64,
    pub border_color: Color,
}

/// General 2D vector polygon / polyline with ear-clipped solid fill and optional dashed stroke (`SPEC-015`).
#[derive(Debug, Clone, PartialEq)]
pub struct VectorPathCmd {
    pub points: Vec<[f64; 2]>,
    pub closed: bool,
    pub fill: Color,
    pub stroke_color: Color,
    pub stroke_width: f64,
    /// Arc-length dash/gap lengths in world units (empty = solid stroke).
    pub dash_pattern: Vec<f64>,
}

/// Ordered draw commands executed in painter's order inside a single `wgpu::RenderPass`.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawCmd {
    RoundedRect(RoundedRectCmd),
    DropShadow(DropShadowCmd),
    LinearGradientRect(LinearGradientRectCmd),
    ImageRect(ImageRectCmd),
    CubicBezier(CubicBezierCmd),
    VectorPath(VectorPathCmd),
    Text(TextCmd),
    ShaderRect(ShaderRectCmd),
    SparklineChart(SparklineChartCmd),
    PushClip(WorldRect),
    PopClip,
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub background: Color,
    pub commands: Vec<DrawCmd>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            background: Color::from_hex(0x12161E),
            commands: Vec::new(),
        }
    }
}

impl Scene {
    pub fn new(background: Color) -> Self {
        Self {
            background,
            commands: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.commands.clear();
    }

    /// Push a sharp-cornered solid rectangle (convenience wrapper over `RoundedRect`).
    pub fn push_rect(&mut self, rect: WorldRect, fill: Color) {
        self.commands.push(DrawCmd::RoundedRect(RoundedRectCmd {
            rect,
            corner_radius: 0.0,
            fill,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        }));
    }

    pub fn push_rounded_rect(
        &mut self,
        rect: WorldRect,
        corner_radius: f64,
        fill: Color,
        border_width: f64,
        border_color: Color,
    ) {
        self.commands.push(DrawCmd::RoundedRect(RoundedRectCmd {
            rect,
            corner_radius: corner_radius.max(0.0),
            fill,
            border_width: border_width.max(0.0),
            border_color,
        }));
    }

    pub fn push_circle(
        &mut self,
        center: [f64; 2],
        radius: f64,
        fill: Color,
        border_width: f64,
        border_color: Color,
    ) {
        let r = radius.max(0.0);
        self.push_rounded_rect(
            WorldRect::centered(center[0], center[1], r * 2.0, r * 2.0),
            r,
            fill,
            border_width,
            border_color,
        );
    }

    pub fn push_drop_shadow(
        &mut self,
        rect: WorldRect,
        corner_radius: f64,
        offset: [f64; 2],
        blur_radius: f64,
        spread: f64,
        color: Color,
    ) {
        self.commands.push(DrawCmd::DropShadow(DropShadowCmd {
            rect,
            corner_radius: corner_radius.max(0.0),
            offset,
            blur_radius: blur_radius.max(0.0),
            spread,
            color,
        }));
    }

    pub fn push_cubic_bezier(
        &mut self,
        p0: [f64; 2],
        p1: [f64; 2],
        p2: [f64; 2],
        p3: [f64; 2],
        thickness: f64,
        color: Color,
    ) {
        self.commands.push(DrawCmd::CubicBezier(CubicBezierCmd {
            p0,
            p1,
            p2,
            p3,
            thickness: thickness.max(0.0),
            color,
            arrow_end: 0.0,
        }));
    }

    /// Push a directed cubic Bezier edge with an analytic anti-aliased arrowhead at `p3`.
    #[allow(clippy::too_many_arguments)]
    pub fn push_directed_cubic_bezier(
        &mut self,
        p0: [f64; 2],
        p1: [f64; 2],
        p2: [f64; 2],
        p3: [f64; 2],
        thickness: f64,
        color: Color,
        arrow_size: f64,
    ) {
        self.commands.push(DrawCmd::CubicBezier(CubicBezierCmd {
            p0,
            p1,
            p2,
            p3,
            thickness: thickness.max(0.0),
            color,
            arrow_end: arrow_size.max(0.0),
        }));
    }

    pub fn push_text(
        &mut self,
        origin: [f64; 2],
        text: impl Into<String>,
        family: FontFamily,
        font_size: f64,
        color: Color,
        max_width: Option<f64>,
    ) {
        self.commands.push(DrawCmd::Text(TextCmd {
            origin,
            text: text.into(),
            family,
            font_size: font_size.max(0.1),
            color,
            max_width,
        }));
    }

    pub fn push_shader_rect(
        &mut self,
        rect: WorldRect,
        corner_radius: f64,
        shader_id: ShaderId,
        params: [f32; 4],
    ) {
        self.commands.push(DrawCmd::ShaderRect(ShaderRectCmd {
            rect,
            corner_radius: corner_radius.max(0.0),
            shader_id,
            params,
        }));
    }

    pub fn push_sparkline_chart(&mut self, cmd: SparklineChartCmd) {
        self.commands.push(DrawCmd::SparklineChart(cmd));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_image_rect(
        &mut self,
        rect: WorldRect,
        corner_radius: f64,
        image_id: ImageId,
        uv_rect: [f32; 4],
        tint: Color,
        border_width: f64,
        border_color: Color,
    ) {
        self.commands.push(DrawCmd::ImageRect(ImageRectCmd {
            rect,
            corner_radius: corner_radius.max(0.0),
            image_id,
            uv_rect,
            tint,
            border_width: border_width.max(0.0),
            border_color,
        }));
    }

    /// Convenience helper for drawing an untinted full-UV image with optional rounded corners.
    pub fn push_image(&mut self, rect: WorldRect, corner_radius: f64, image_id: ImageId) {
        self.push_image_rect(
            rect,
            corner_radius,
            image_id,
            [0.0, 0.0, 1.0, 1.0],
            Color::rgb(255, 255, 255),
            0.0,
            Color::TRANSPARENT,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_linear_gradient_rect(
        &mut self,
        rect: WorldRect,
        corner_radius: f64,
        start_color: Color,
        end_color: Color,
        angle_deg: f64,
        border_width: f64,
        border_color: Color,
    ) {
        self.commands
            .push(DrawCmd::LinearGradientRect(LinearGradientRectCmd {
                rect,
                corner_radius: corner_radius.max(0.0),
                start_color,
                end_color,
                angle_deg,
                border_width: border_width.max(0.0),
                border_color,
            }));
    }

    pub fn push_vector_path(&mut self, cmd: VectorPathCmd) {
        self.commands.push(DrawCmd::VectorPath(cmd));
    }

    pub fn push_polyline(
        &mut self,
        points: Vec<[f64; 2]>,
        stroke_width: f64,
        color: Color,
        dash_pattern: Vec<f64>,
    ) {
        self.commands.push(DrawCmd::VectorPath(VectorPathCmd {
            points,
            closed: false,
            fill: Color::TRANSPARENT,
            stroke_color: color,
            stroke_width: stroke_width.max(0.0),
            dash_pattern,
        }));
    }

    pub fn push_polygon(
        &mut self,
        points: Vec<[f64; 2]>,
        fill: Color,
        stroke_width: f64,
        stroke_color: Color,
        dash_pattern: Vec<f64>,
    ) {
        self.commands.push(DrawCmd::VectorPath(VectorPathCmd {
            points,
            closed: true,
            fill,
            stroke_color,
            stroke_width: stroke_width.max(0.0),
            dash_pattern,
        }));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_arc(
        &mut self,
        center: [f64; 2],
        radius: f64,
        start_angle_rad: f64,
        sweep_angle_rad: f64,
        stroke_width: f64,
        color: Color,
        dash_pattern: Vec<f64>,
    ) {
        let pts = tessellate_arc(center, radius, start_angle_rad, sweep_angle_rad);
        if pts.len() >= 2 {
            self.push_polyline(pts, stroke_width, color, dash_pattern);
        }
    }

    /// Push a filled/stroked donut ring sector or pie wedge (`inner_radius == 0`).
    /// Full 360° rings are automatically split into two seamless half-rings to stay simple polygons.
    #[allow(clippy::too_many_arguments)]
    pub fn push_ring_sector(
        &mut self,
        center: [f64; 2],
        inner_radius: f64,
        outer_radius: f64,
        start_angle_rad: f64,
        sweep_angle_rad: f64,
        fill: Color,
        stroke_width: f64,
        stroke_color: Color,
    ) {
        if sweep_angle_rad.abs() >= TAU - 1e-3 && inner_radius > 1e-6 {
            let half = sweep_angle_rad.signum() * std::f64::consts::PI;
            let p1 = tessellate_ring_sector(center, inner_radius, outer_radius, start_angle_rad, half);
            let p2 = tessellate_ring_sector(
                center,
                inner_radius,
                outer_radius,
                start_angle_rad + half,
                half,
            );
            if p1.len() >= 3 {
                self.push_polygon(p1, fill, 0.0, Color::TRANSPARENT, Vec::new());
            }
            if p2.len() >= 3 {
                self.push_polygon(p2, fill, 0.0, Color::TRANSPARENT, Vec::new());
            }
            if stroke_width > 0.0 && stroke_color.a > 0 {
                self.push_arc(center, outer_radius, start_angle_rad, TAU, stroke_width, stroke_color, Vec::new());
                self.push_arc(center, inner_radius, start_angle_rad, TAU, stroke_width, stroke_color, Vec::new());
            }
            return;
        }
        let poly = tessellate_ring_sector(
            center,
            inner_radius,
            outer_radius,
            start_angle_rad,
            sweep_angle_rad,
        );
        if poly.len() >= 3 {
            self.push_polygon(poly, fill, stroke_width, stroke_color, Vec::new());
        }
    }

    pub fn push_clip(&mut self, rect: WorldRect) {
        self.commands.push(DrawCmd::PushClip(rect));
    }

    pub fn pop_clip(&mut self) {
        self.commands.push(DrawCmd::PopClip);
    }
}
