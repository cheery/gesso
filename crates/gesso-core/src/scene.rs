//! Unified scene primitives rendered by Gesso.

use crate::camera::WorldRect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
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
pub struct RectPrimitive {
    pub rect: WorldRect,
    pub color: Color,
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub background: Color,
    pub rects: Vec<RectPrimitive>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            background: Color::from_hex(0x12161E),
            rects: Vec::new(),
        }
    }
}

impl Scene {
    pub fn new(background: Color) -> Self {
        Self {
            background,
            rects: Vec::new(),
        }
    }

    pub fn push_rect(&mut self, rect: WorldRect, color: Color) {
        self.rects.push(RectPrimitive { rect, color });
    }
}
