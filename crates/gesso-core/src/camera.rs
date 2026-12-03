//! Infinite-canvas `f64` camera math converted camera-relative to `f32` for GPU upload.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    #[inline]
    pub fn half_size(self) -> [f64; 2] {
        [self.width as f64 * 0.5, self.height as f64 * 0.5]
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl WorldRect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub fn centered(cx: f64, cy: f64, w: f64, h: f64) -> Self {
        Self {
            x: cx - w * 0.5,
            y: cy - h * 0.5,
            w,
            h,
        }
    }
}

/// 2D infinite-canvas camera using `f64` world coordinates.
///
/// Screen coordinates have origin at the top-left `(0, 0)`, `+x` right, `+y` down.
/// `center` is the world coordinate mapped to the viewport center `(width/2, height/2)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera2D {
    pub center: [f64; 2],
    pub zoom: f64,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0],
            zoom: 1.0,
        }
    }
}

impl Camera2D {
    pub const MIN_ZOOM: f64 = 1e-4;
    pub const MAX_ZOOM: f64 = 1e4;

    pub fn new(center: [f64; 2], zoom: f64) -> Self {
        Self {
            center,
            zoom: zoom.clamp(Self::MIN_ZOOM, Self::MAX_ZOOM),
        }
    }

    /// Project a world-space point into screen-space pixels in `f64`.
    #[inline]
    pub fn world_to_screen(&self, world: [f64; 2], viewport: Viewport) -> [f64; 2] {
        let [hw, hh] = viewport.half_size();
        [
            (world[0] - self.center[0]) * self.zoom + hw,
            (world[1] - self.center[1]) * self.zoom + hh,
        ]
    }

    /// Unproject a screen-space pixel coordinate back into world space in `f64`.
    #[inline]
    pub fn screen_to_world(&self, screen: [f64; 2], viewport: Viewport) -> [f64; 2] {
        let [hw, hh] = viewport.half_size();
        [
            self.center[0] + (screen[0] - hw) / self.zoom,
            self.center[1] + (screen[1] - hh) / self.zoom,
        ]
    }

    /// Pan camera by a screen-space drag delta `(dx, dy)` in pixels.
    #[inline]
    pub fn pan_screen(&mut self, delta_screen: [f64; 2]) {
        self.center[0] -= delta_screen[0] / self.zoom;
        self.center[1] -= delta_screen[1] / self.zoom;
    }

    /// Multiply zoom by `factor` while keeping the world point under `screen_anchor` fixed.
    pub fn zoom_at(&mut self, screen_anchor: [f64; 2], factor: f64, viewport: Viewport) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let world_before = self.screen_to_world(screen_anchor, viewport);
        let new_zoom = (self.zoom * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        let [hw, hh] = viewport.half_size();
        self.zoom = new_zoom;
        self.center = [
            world_before[0] - (screen_anchor[0] - hw) / new_zoom,
            world_before[1] - (screen_anchor[1] - hh) / new_zoom,
        ];
    }

    /// Convert a world-space point into GPU NDC `[-1, 1]` (`+y` up) using `f64`
    /// camera-relative subtraction before narrowing to `f32`.
    #[inline]
    pub fn world_to_ndc_f32(&self, world: [f64; 2], viewport: Viewport) -> [f32; 2] {
        let [hw, hh] = viewport.half_size();
        let rel_x = (world[0] - self.center[0]) * self.zoom;
        let rel_y = (world[1] - self.center[1]) * self.zoom;
        let ndc_x = if hw > 0.0 { rel_x / hw } else { 0.0 };
        let ndc_y = if hh > 0.0 { -rel_y / hh } else { 0.0 };
        [ndc_x as f32, ndc_y as f32]
    }

    /// Convert a world-space rect into camera-relative screen-space `[x, y, w, h]` in `f32`.
    #[inline]
    pub fn world_rect_to_screen_f32(&self, rect: WorldRect, viewport: Viewport) -> [f32; 4] {
        let [sx, sy] = self.world_to_screen([rect.x, rect.y], viewport);
        [
            sx as f32,
            sy as f32,
            (rect.w * self.zoom) as f32,
            (rect.h * self.zoom) as f32,
        ]
    }
}
