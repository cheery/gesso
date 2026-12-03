//! Gesso Core: Headless-first 2D/vector infinite-canvas renderer.

pub mod camera;
pub mod headless;
pub mod scene;

pub use camera::{Camera2D, Viewport, WorldRect};
pub use headless::{AdapterPreference, AdapterSummary, HeadlessRenderer, RenderedFrame};
pub use scene::{Color, RectPrimitive, Scene};

#[cfg(test)]
mod tests {
    use super::*;

    /// SPEC-001 Example 1: f64 camera-relative transform stability at large pan offsets.
    #[test]
    fn spec001_example_1_f64_camera_precision_at_million_offset() {
        let cam = Camera2D::new([1_000_000.0, -500_000.0], 2.0);
        let vp = Viewport::new(800, 600);
        let p = [1_000_010.5, -499_985.25];

        let screen = cam.world_to_screen(p, vp);
        assert!((screen[0] - 421.0).abs() <= 1e-9, "screen={screen:?}");
        assert!((screen[1] - 329.5).abs() <= 1e-9, "screen={screen:?}");

        let round_trip = cam.screen_to_world(screen, vp);
        assert!((round_trip[0] - p[0]).abs() <= 1e-9, "rt={round_trip:?}");
        assert!((round_trip[1] - p[1]).abs() <= 1e-9, "rt={round_trip:?}");

        // Verify f32 NDC vertex accuracy derived from camera-relative f64 subtraction.
        let ndc = cam.world_to_ndc_f32(p, vp);
        let expected_ndc_x = (21.0 / 400.0) as f32;
        let expected_ndc_y = (-29.5 / 300.0) as f32;
        let px_err_x = ((ndc[0] - expected_ndc_x) * 400.0).abs();
        let px_err_y = ((ndc[1] - expected_ndc_y) * 300.0).abs();
        assert!(px_err_x < 1e-5, "px_err_x={px_err_x}");
        assert!(px_err_y < 1e-5, "px_err_y={px_err_y}");
    }

    /// SPEC-001 Example 2: Zoom-to-cursor fixed point invariant.
    #[test]
    fn spec001_example_2_zoom_to_cursor_fixed_point() {
        let mut cam = Camera2D::new([100.0, 200.0], 1.0);
        let vp = Viewport::new(1000, 800);
        let cursor = [750.0, 600.0];

        let world_before = cam.screen_to_world(cursor, vp);
        assert!((world_before[0] - 350.0).abs() <= 1e-9);
        assert!((world_before[1] - 400.0).abs() <= 1e-9);

        cam.zoom_at(cursor, 2.0, vp);
        assert!((cam.zoom - 2.0).abs() <= 1e-9);
        assert!((cam.center[0] - 225.0).abs() <= 1e-9);
        assert!((cam.center[1] - 300.0).abs() <= 1e-9);

        let screen_after = cam.world_to_screen(world_before, vp);
        assert!((screen_after[0] - cursor[0]).abs() <= 1e-9);
        assert!((screen_after[1] - cursor[1]).abs() <= 1e-9);
    }

    fn assert_pixel_near(actual: [u8; 4], expected: [u8; 4], tol: u8, label: &str) {
        for ch in 0..4 {
            let diff = actual[ch].abs_diff(expected[ch]);
            assert!(
                diff <= tol,
                "{label}: channel {ch} got {actual:?}, expected {expected:?} (tol {tol})"
            );
        }
    }

    /// SPEC-001 Example 4a: Headless offscreen RGBA & PNG readback (plus large-offset camera test).
    #[test]
    fn spec001_example_4a_headless_offscreen_rgba_and_png() {
        let renderer = HeadlessRenderer::new(AdapterPreference::Auto)
            .expect("headless wgpu renderer must initialize");
        eprintln!("gesso-core headless adapter (Auto): {:?}", renderer.adapter_summary());

        let vp = Viewport::new(128, 128);
        // Place camera at 1,000,000 world offset to exercise f64 camera-relative rendering live on GPU!
        let cam = Camera2D::new([1_000_000.0, -500_000.0], 1.0);
        let mut scene = Scene::new(Color::from_hex(0x12161E));
        scene.push_rect(
            WorldRect::centered(1_000_000.0, -500_000.0, 64.0, 64.0),
            Color::from_hex(0xE85D4A),
        );

        let frame = renderer.render(&scene, &cam, vp).expect("render must succeed");
        assert_pixel_near(frame.pixel(4, 4), [0x12, 0x16, 0x1E, 0xFF], 1, "background");
        assert_pixel_near(frame.pixel(64, 64), [0xE8, 0x5D, 0x4A, 0xFF], 1, "center rect");
        assert_pixel_near(frame.pixel(124, 124), [0x12, 0x16, 0x1E, 0xFF], 1, "bottom-right bg");

        let png_bytes = frame.encode_png().expect("PNG encoding must succeed");
        assert!(png_bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

        // Also explicitly exercise SoftwareFallback (Lavapipe) when available on Linux.
        if let Ok(sw) = HeadlessRenderer::new(AdapterPreference::SoftwareFallback) {
            eprintln!("gesso-core headless adapter (SoftwareFallback): {:?}", sw.adapter_summary());
            let sw_frame = sw.render(&scene, &cam, vp).expect("software render must succeed");
            assert_pixel_near(sw_frame.pixel(4, 4), [0x12, 0x16, 0x1E, 0xFF], 1, "sw bg");
            assert_pixel_near(sw_frame.pixel(64, 64), [0xE8, 0x5D, 0x4A, 0xFF], 1, "sw rect");
        }
    }
}
