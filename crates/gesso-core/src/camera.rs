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

    #[inline]
    pub fn center(self) -> [f64; 2] {
        [self.x + self.w * 0.5, self.y + self.h * 0.5]
    }

    #[inline]
    pub fn right(self) -> f64 {
        self.x + self.w
    }

    #[inline]
    pub fn bottom(self) -> f64 {
        self.y + self.h
    }

    /// Return the tight axis-aligned bounding box enclosing both `self` and `other`.
    #[inline]
    pub fn union(self, other: Self) -> Self {
        let min_x = self.x.min(other.x);
        let min_y = self.y.min(other.y);
        let max_x = self.right().max(other.right());
        let max_y = self.bottom().max(other.bottom());
        Self::new(min_x, min_y, (max_x - min_x).max(0.0), (max_y - min_y).max(0.0))
    }

    /// Return a copy expanded outward by `pad` on all four sides.
    #[inline]
    pub fn expand(self, pad: f64) -> Self {
        let p = pad.max(0.0);
        Self::new(self.x - p, self.y - p, self.w + p * 2.0, self.h + p * 2.0)
    }

    /// Test whether `self` overlaps or touches `other` in `f64` world space.
    #[inline]
    pub fn intersects(self, other: Self) -> bool {
        self.x <= other.right()
            && self.right() >= other.x
            && self.y <= other.bottom()
            && self.bottom() >= other.y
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

    /// Return the visible world-space rectangle spanned by `viewport` under this camera.
    #[inline]
    pub fn visible_world_rect(&self, viewport: Viewport) -> WorldRect {
        let tl = self.screen_to_world([0.0, 0.0], viewport);
        let br = self.screen_to_world([viewport.width as f64, viewport.height as f64], viewport);
        WorldRect::new(tl[0], tl[1], (br[0] - tl[0]).max(0.0), (br[1] - tl[1]).max(0.0))
    }

    /// Compute an exact `f64` framing camera that centers `bounds` inside `viewport`
    /// with `padding_px` screen-space margin on every side, clamped to `max_zoom`.
    pub fn fit_bounds(
        bounds: WorldRect,
        viewport: Viewport,
        padding_px: f64,
        max_zoom: f64,
    ) -> Self {
        let pad = padding_px.max(0.0);
        let avail_w = (viewport.width as f64 - 2.0 * pad).max(1.0);
        let avail_h = (viewport.height as f64 - 2.0 * pad).max(1.0);
        let max_z = if max_zoom.is_finite() && max_zoom > 0.0 {
            max_zoom
        } else {
            Self::MAX_ZOOM
        };
        let zoom_x = if bounds.w > 1e-6 {
            avail_w / bounds.w
        } else {
            max_z
        };
        let zoom_y = if bounds.h > 1e-6 {
            avail_h / bounds.h
        } else {
            max_z
        };
        let zoom = zoom_x
            .min(zoom_y)
            .min(max_z)
            .clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        Self::new(bounds.center(), zoom)
    }
}

/// Smooth cubic ease-out camera transition with linear `f64` center interpolation
/// and logarithmic zoom interpolation so perceived zoom speed stays uniform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraTween {
    pub from: Camera2D,
    pub to: Camera2D,
    pub duration_s: f64,
    pub elapsed_s: f64,
}

impl CameraTween {
    pub fn new(from: Camera2D, to: Camera2D, duration_s: f64) -> Self {
        let dur = if duration_s.is_finite() && duration_s > 0.0 {
            duration_s
        } else {
            0.0
        };
        Self {
            from,
            to,
            duration_s: dur,
            elapsed_s: 0.0,
        }
    }

    /// Evaluate the tween at `t_secs` using cubic ease-out `e(u) = 1 - (1 - u)^3`.
    pub fn sample_at(&self, t_secs: f64) -> Camera2D {
        if self.duration_s <= 0.0 || t_secs >= self.duration_s {
            return self.to;
        }
        if t_secs <= 0.0 || !t_secs.is_finite() {
            return self.from;
        }
        let u = (t_secs / self.duration_s).clamp(0.0, 1.0);
        let inv = 1.0 - u;
        let e = 1.0 - inv * inv * inv;
        let cx = self.from.center[0] + (self.to.center[0] - self.from.center[0]) * e;
        let cy = self.from.center[1] + (self.to.center[1] - self.from.center[1]) * e;
        let zoom = self.from.zoom * (self.to.zoom / self.from.zoom).powf(e);
        Camera2D::new([cx, cy], zoom)
    }

    /// Advance elapsed time by `dt_secs` and return the interpolated `Camera2D`.
    pub fn advance(&mut self, dt_secs: f64) -> Camera2D {
        if dt_secs.is_finite() && dt_secs > 0.0 {
            self.elapsed_s = (self.elapsed_s + dt_secs).min(self.duration_s);
        }
        self.sample_at(self.elapsed_s)
    }

    /// Whether the tween has reached `to`.
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.elapsed_s >= self.duration_s
    }
}
