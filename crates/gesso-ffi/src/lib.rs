//! Panic-safe C ABI (`cdylib`) exposing Gesso headless rendering and `drape-core` workspaces.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::slice;

use gesso_core::{
    AdapterPreference, Camera2D, Color, FontFamily, HeadlessRenderer, ImageFilter, ImageId, Scene,
    ShaderId, SparklineChartCmd, SparklineSeries, VectorPathCmd, Viewport, WorldRect,
};
use gesso_layout::{
    CanvasCard, CanvasEdge, CardMetric, CardStatus, DrapeLayoutEngine, SemanticTier,
    SpatialWorkspace,
};

pub const GESSO_OK: i32 = 0;
pub const GESSO_ERR_NULL: i32 = 1;
pub const GESSO_ERR_INVALID_ARG: i32 = 2;
pub const GESSO_ERR_RUNTIME: i32 = 3;
pub const GESSO_ERR_BUFFER_TOO_SMALL: i32 = 4;
pub const GESSO_ERR_PANIC: i32 = 5;

pub struct GessoRenderer {
    inner: HeadlessRenderer,
}

pub struct GessoScene {
    inner: Scene,
}

pub struct GessoWorkspace {
    engine: DrapeLayoutEngine,
    workspace: SpatialWorkspace,
}

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::new("").unwrap());
}

fn set_last_error(msg: impl AsRef<str>) {
    let clean = msg.as_ref().replace('\0', " ");
    let cstr = CString::new(clean).unwrap_or_else(|_| CString::new("error").unwrap());
    LAST_ERROR.with(|slot| {
        *slot.borrow_mut() = cstr;
    });
}

fn clear_last_error() {
    set_last_error("");
}

fn ffi_guard<F>(f: F) -> i32
where
    F: FnOnce() -> Result<(), (i32, String)>,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => {
            clear_last_error();
            GESSO_OK
        }
        Ok(Err((code, msg))) => {
            set_last_error(msg);
            code
        }
        Err(_) => {
            set_last_error("Rust panic caught at FFI boundary");
            GESSO_ERR_PANIC
        }
    }
}

#[inline]
fn unpack_rgba(rgba: u32) -> Color {
    Color::rgba(
        ((rgba >> 24) & 0xFF) as u8,
        ((rgba >> 16) & 0xFF) as u8,
        ((rgba >> 8) & 0xFF) as u8,
        (rgba & 0xFF) as u8,
    )
}

unsafe fn cstr_to_str<'a>(ptr: *const c_char, name: &str) -> Result<&'a str, (i32, String)> {
    if ptr.is_null() {
        return Err((GESSO_ERR_NULL, format!("{name} pointer is null")));
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|e| (GESSO_ERR_INVALID_ARG, format!("{name} is not valid UTF-8: {e}")))
}

fn decode_font_family(v: u32) -> Result<FontFamily, (i32, String)> {
    match v {
        0 => Ok(FontFamily::Sans),
        1 => Ok(FontFamily::Mono),
        2 => Ok(FontFamily::SansBold),
        3 => Ok(FontFamily::MonoBold),
        _ => Err((GESSO_ERR_INVALID_ARG, format!("invalid font_family {v}"))),
    }
}

fn decode_image_filter(v: u32) -> Result<ImageFilter, (i32, String)> {
    match v {
        0 => Ok(ImageFilter::Linear),
        1 => Ok(ImageFilter::Nearest),
        _ => Err((GESSO_ERR_INVALID_ARG, format!("invalid image_filter {v}"))),
    }
}

fn decode_card_status(v: u32) -> Result<CardStatus, (i32, String)> {
    match v {
        0 => Ok(CardStatus::Running),
        1 => Ok(CardStatus::Frozen),
        2 => Ok(CardStatus::Stopped),
        3 => Ok(CardStatus::Fault),
        _ => Err((GESSO_ERR_INVALID_ARG, format!("invalid card status {v}"))),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_last_error() -> *const c_char {
    LAST_ERROR.with(|slot| slot.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_bytes_free(ptr: *mut u8, len: usize) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !ptr.is_null() && len > 0 {
            let slice_ptr = std::ptr::slice_from_raw_parts_mut(ptr, len);
            unsafe {
                drop(Box::from_raw(slice_ptr));
            }
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_create(
    adapter_pref: u32,
    out_renderer: *mut *mut GessoRenderer,
) -> i32 {
    ffi_guard(|| {
        if out_renderer.is_null() {
            return Err((GESSO_ERR_NULL, "out_renderer is null".to_string()));
        }
        let pref = match adapter_pref {
            0 => AdapterPreference::Auto,
            1 => AdapterPreference::SoftwareFallback,
            _ => {
                return Err((
                    GESSO_ERR_INVALID_ARG,
                    format!("invalid adapter_pref {adapter_pref}"),
                ));
            }
        };
        let inner = HeadlessRenderer::new(pref).map_err(|e| (GESSO_ERR_RUNTIME, e))?;
        let boxed = Box::new(GessoRenderer { inner });
        unsafe {
            *out_renderer = Box::into_raw(boxed);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_destroy(renderer: *mut GessoRenderer) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !renderer.is_null() {
            unsafe {
                drop(Box::from_raw(renderer));
            }
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_register_shader(
    renderer: *mut GessoRenderer,
    wgsl_fragment_utf8: *const c_char,
    out_shader_id: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if renderer.is_null() || out_shader_id.is_null() {
            return Err((GESSO_ERR_NULL, "renderer or out_shader_id is null".to_string()));
        }
        let wgsl = unsafe { cstr_to_str(wgsl_fragment_utf8, "wgsl_fragment_utf8") }?;
        let r = unsafe { &mut *renderer };
        let id = r
            .inner
            .register_shader(wgsl)
            .map_err(|e| (GESSO_ERR_RUNTIME, e))?;
        unsafe {
            *out_shader_id = id.0;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_update_shader(
    renderer: *mut GessoRenderer,
    shader_id: u32,
    wgsl_fragment_utf8: *const c_char,
) -> i32 {
    ffi_guard(|| {
        if renderer.is_null() {
            return Err((GESSO_ERR_NULL, "renderer is null".to_string()));
        }
        let wgsl = unsafe { cstr_to_str(wgsl_fragment_utf8, "wgsl_fragment_utf8") }?;
        let r = unsafe { &mut *renderer };
        r.inner
            .update_shader(ShaderId(shader_id), wgsl)
            .map_err(|e| (GESSO_ERR_RUNTIME, e))?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_register_image(
    renderer: *mut GessoRenderer,
    width: u32,
    height: u32,
    rgba_ptr: *const u8,
    rgba_len: usize,
    filter: u32,
    out_image_id: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if renderer.is_null() || rgba_ptr.is_null() || out_image_id.is_null() {
            return Err((
                GESSO_ERR_NULL,
                "renderer, rgba_ptr, or out_image_id is null".to_string(),
            ));
        }
        let img_filter = decode_image_filter(filter)?;
        let rgba = unsafe { slice::from_raw_parts(rgba_ptr, rgba_len) };
        let r = unsafe { &mut *renderer };
        let id = r
            .inner
            .register_image(width, height, rgba, img_filter)
            .map_err(|e| (GESSO_ERR_RUNTIME, e))?;
        unsafe {
            *out_image_id = id.0;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_update_image(
    renderer: *mut GessoRenderer,
    image_id: u32,
    width: u32,
    height: u32,
    rgba_ptr: *const u8,
    rgba_len: usize,
    filter: u32,
) -> i32 {
    ffi_guard(|| {
        if renderer.is_null() || rgba_ptr.is_null() {
            return Err((GESSO_ERR_NULL, "renderer or rgba_ptr is null".to_string()));
        }
        let img_filter = decode_image_filter(filter)?;
        let rgba = unsafe { slice::from_raw_parts(rgba_ptr, rgba_len) };
        let r = unsafe { &mut *renderer };
        r.inner
            .update_image(ImageId(image_id), width, height, rgba, img_filter)
            .map_err(|e| (GESSO_ERR_RUNTIME, e))?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_measure_text(
    renderer: *const GessoRenderer,
    text_utf8: *const c_char,
    font_family: u32,
    world_font_size: f64,
    max_width: f64,
    out_width: *mut f64,
    out_height: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if renderer.is_null() || out_width.is_null() || out_height.is_null() {
            return Err((GESSO_ERR_NULL, "null pointer in measure_text".to_string()));
        }
        let text = unsafe { cstr_to_str(text_utf8, "text_utf8") }?;
        let family = decode_font_family(font_family)?;
        let mw = (max_width > 0.0 && max_width.is_finite()).then_some(max_width);
        let r = unsafe { &*renderer };
        let [w, h] = r.inner.measure_text(text, family, world_font_size, mw);
        unsafe {
            *out_width = w;
            *out_height = h;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_render_rgba(
    renderer: *mut GessoRenderer,
    scene: *const GessoScene,
    cam_cx: f64,
    cam_cy: f64,
    cam_zoom: f64,
    width: u32,
    height: u32,
    time_secs: f32,
    out_rgba: *mut u8,
    out_capacity: usize,
) -> i32 {
    ffi_guard(|| {
        if renderer.is_null() || scene.is_null() || out_rgba.is_null() {
            return Err((GESSO_ERR_NULL, "null pointer in render_rgba".to_string()));
        }
        let required = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| (GESSO_ERR_INVALID_ARG, "viewport size overflow".to_string()))?;
        if required == 0 {
            return Err((GESSO_ERR_INVALID_ARG, "viewport must be > 0".to_string()));
        }
        if out_capacity < required {
            return Err((
                GESSO_ERR_BUFFER_TOO_SMALL,
                format!("out_rgba capacity {out_capacity} < required {required} bytes"),
            ));
        }

        let r = unsafe { &mut *renderer };
        let s = unsafe { &*scene };
        let cam = Camera2D::new([cam_cx, cam_cy], cam_zoom);
        let frame = r
            .inner
            .render_at_time(&s.inner, &cam, Viewport::new(width, height), time_secs)
            .map_err(|e| (GESSO_ERR_RUNTIME, e))?;

        let dst = unsafe { slice::from_raw_parts_mut(out_rgba, required) };
        dst.copy_from_slice(&frame.rgba);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_renderer_render_png(
    renderer: *mut GessoRenderer,
    scene: *const GessoScene,
    cam_cx: f64,
    cam_cy: f64,
    cam_zoom: f64,
    width: u32,
    height: u32,
    time_secs: f32,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    ffi_guard(|| {
        if renderer.is_null() || scene.is_null() || out_ptr.is_null() || out_len.is_null() {
            return Err((GESSO_ERR_NULL, "null pointer in render_png".to_string()));
        }
        let r = unsafe { &mut *renderer };
        let s = unsafe { &*scene };
        let cam = Camera2D::new([cam_cx, cam_cy], cam_zoom);
        let frame = r
            .inner
            .render_at_time(&s.inner, &cam, Viewport::new(width, height), time_secs)
            .map_err(|e| (GESSO_ERR_RUNTIME, e))?;
        let png_bytes = frame.encode_png().map_err(|e| (GESSO_ERR_RUNTIME, e))?;
        let boxed: Box<[u8]> = png_bytes.into_boxed_slice();
        let len = boxed.len();
        let raw = Box::into_raw(boxed) as *mut u8;
        unsafe {
            *out_ptr = raw;
            *out_len = len;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_create(background_rgba: u32) -> *mut GessoScene {
    match catch_unwind(AssertUnwindSafe(|| {
        Box::into_raw(Box::new(GessoScene {
            inner: Scene::new(unpack_rgba(background_rgba)),
        }))
    })) {
        Ok(ptr) => ptr,
        Err(_) => {
            set_last_error("Rust panic in gesso_scene_create");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_destroy(scene: *mut GessoScene) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !scene.is_null() {
            unsafe {
                drop(Box::from_raw(scene));
            }
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_clear(scene: *mut GessoScene) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.clear();
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_rounded_rect(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    corner_radius: f64,
    fill_rgba: u32,
    border_width: f64,
    border_rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_rounded_rect(
            WorldRect::new(x, y, w, h),
            corner_radius,
            unpack_rgba(fill_rgba),
            border_width,
            unpack_rgba(border_rgba),
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_circle(
    scene: *mut GessoScene,
    cx: f64,
    cy: f64,
    radius: f64,
    fill_rgba: u32,
    border_width: f64,
    border_rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_circle(
            [cx, cy],
            radius,
            unpack_rgba(fill_rgba),
            border_width,
            unpack_rgba(border_rgba),
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_drop_shadow(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    corner_radius: f64,
    offset_x: f64,
    offset_y: f64,
    blur_radius: f64,
    spread: f64,
    rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_drop_shadow(
            WorldRect::new(x, y, w, h),
            corner_radius,
            [offset_x, offset_y],
            blur_radius,
            spread,
            unpack_rgba(rgba),
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_cubic_bezier(
    scene: *mut GessoScene,
    p0x: f64,
    p0y: f64,
    p1x: f64,
    p1y: f64,
    p2x: f64,
    p2y: f64,
    p3x: f64,
    p3y: f64,
    thickness: f64,
    rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_cubic_bezier(
            [p0x, p0y],
            [p1x, p1y],
            [p2x, p2y],
            [p3x, p3y],
            thickness,
            unpack_rgba(rgba),
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_directed_cubic_bezier(
    scene: *mut GessoScene,
    p0x: f64,
    p0y: f64,
    p1x: f64,
    p1y: f64,
    p2x: f64,
    p2y: f64,
    p3x: f64,
    p3y: f64,
    thickness: f64,
    rgba: u32,
    arrow_size: f64,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_directed_cubic_bezier(
            [p0x, p0y],
            [p1x, p1y],
            [p2x, p2y],
            [p3x, p3y],
            thickness,
            unpack_rgba(rgba),
            arrow_size,
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_text(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    text_utf8: *const c_char,
    font_family: u32,
    font_size: f64,
    rgba: u32,
    max_width: f64,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        let text = unsafe { cstr_to_str(text_utf8, "text_utf8") }?;
        let family = decode_font_family(font_family)?;
        let mw = (max_width > 0.0 && max_width.is_finite()).then_some(max_width);
        unsafe { &mut *scene }.inner.push_text(
            [x, y],
            text,
            family,
            font_size,
            unpack_rgba(rgba),
            mw,
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_shader_rect(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    corner_radius: f64,
    shader_id: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_shader_rect(
            WorldRect::new(x, y, w, h),
            corner_radius,
            ShaderId(shader_id),
            [p0, p1, p2, p3],
        );
        Ok(())
    })
}

/// Push a multi-series GPU sparkline / area chart into `scene`.
///
/// `values_flat` concatenates all series' `f64` samples back-to-back according to `counts[0..series_count]`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn gesso_scene_push_sparkline_chart(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    corner_radius: f64,
    bg_rgba: u32,
    border_rgba: u32,
    grid_rgba: u32,
    grid_lines: u32,
    series_count: usize,
    labels_utf8: *const *const c_char,
    counts: *const usize,
    values_flat: *const f64,
    stroke_rgbas: *const u32,
    fill_rgbas: *const u32,
    stroke_widths: *const f64,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        let mut series_vec = Vec::with_capacity(series_count);
        if series_count > 0 {
            if labels_utf8.is_null()
                || counts.is_null()
                || stroke_rgbas.is_null()
                || fill_rgbas.is_null()
                || stroke_widths.is_null()
            {
                return Err((GESSO_ERR_NULL, "null series array in push_sparkline_chart".to_string()));
            }
            let labels_s = unsafe { slice::from_raw_parts(labels_utf8, series_count) };
            let counts_s = unsafe { slice::from_raw_parts(counts, series_count) };
            let strokes_s = unsafe { slice::from_raw_parts(stroke_rgbas, series_count) };
            let fills_s = unsafe { slice::from_raw_parts(fill_rgbas, series_count) };
            let widths_s = unsafe { slice::from_raw_parts(stroke_widths, series_count) };

            let total_vals: usize = counts_s.iter().sum();
            let all_vals: &[f64] = if total_vals > 0 {
                if values_flat.is_null() {
                    return Err((GESSO_ERR_NULL, "values_flat is null with non-zero counts".to_string()));
                }
                unsafe { slice::from_raw_parts(values_flat, total_vals) }
            } else {
                &[]
            };

            let mut offset = 0usize;
            for i in 0..series_count {
                let label = if labels_s[i].is_null() {
                    ""
                } else {
                    unsafe { cstr_to_str(labels_s[i], "series label") }?
                };
                let n = counts_s[i];
                let vals = all_vals[offset..offset + n].to_vec();
                offset += n;
                series_vec.push(SparklineSeries {
                    label: label.to_string(),
                    values: vals,
                    stroke_color: unpack_rgba(strokes_s[i]),
                    fill_color: unpack_rgba(fills_s[i]),
                    stroke_width: widths_s[i].max(0.5),
                    domain: None,
                });
            }
        }

        unsafe { &mut *scene }
            .inner
            .push_sparkline_chart(SparklineChartCmd {
                rect: WorldRect::new(x, y, w, h),
                corner_radius: corner_radius.max(0.0),
                background: unpack_rgba(bg_rgba),
                border_color: unpack_rgba(border_rgba),
                grid_color: unpack_rgba(grid_rgba),
                grid_lines,
                series: series_vec,
            });
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_image_rect(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    corner_radius: f64,
    image_id: u32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    tint_rgba: u32,
    border_width: f64,
    border_rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_image_rect(
            WorldRect::new(x, y, w, h),
            corner_radius,
            ImageId(image_id),
            [u0, v0, u1, v1],
            unpack_rgba(tint_rgba),
            border_width,
            unpack_rgba(border_rgba),
        );
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_linear_gradient_rect(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    corner_radius: f64,
    start_rgba: u32,
    end_rgba: u32,
    angle_deg: f64,
    border_width: f64,
    border_rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_linear_gradient_rect(
            WorldRect::new(x, y, w, h),
            corner_radius,
            unpack_rgba(start_rgba),
            unpack_rgba(end_rgba),
            angle_deg,
            border_width,
            unpack_rgba(border_rgba),
        );
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_vector_path(
    scene: *mut GessoScene,
    xy_ptr: *const f64,
    point_count: usize,
    closed: u32,
    fill_rgba: u32,
    stroke_width: f64,
    stroke_rgba: u32,
    dash_ptr: *const f64,
    dash_count: usize,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        if point_count > 0 && xy_ptr.is_null() {
            return Err((GESSO_ERR_NULL, "xy_ptr is null".to_string()));
        }
        if dash_count > 0 && dash_ptr.is_null() {
            return Err((GESSO_ERR_NULL, "dash_ptr is null".to_string()));
        }
        let coords = if point_count > 0 {
            unsafe { slice::from_raw_parts(xy_ptr, point_count * 2) }
        } else {
            &[]
        };
        let mut points = Vec::with_capacity(point_count);
        for pair in coords.chunks_exact(2) {
            points.push([pair[0], pair[1]]);
        }
        let dash_pattern = if dash_count > 0 {
            unsafe { slice::from_raw_parts(dash_ptr, dash_count) }.to_vec()
        } else {
            Vec::new()
        };
        unsafe { &mut *scene }.inner.push_vector_path(VectorPathCmd {
            points,
            closed: closed != 0,
            fill: unpack_rgba(fill_rgba),
            stroke_color: unpack_rgba(stroke_rgba),
            stroke_width: stroke_width.max(0.0),
            dash_pattern,
        });
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_arc(
    scene: *mut GessoScene,
    cx: f64,
    cy: f64,
    radius: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
    stroke_width: f64,
    color_rgba: u32,
    dash_ptr: *const f64,
    dash_count: usize,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        if dash_count > 0 && dash_ptr.is_null() {
            return Err((GESSO_ERR_NULL, "dash_ptr is null".to_string()));
        }
        let dash_pattern = if dash_count > 0 {
            unsafe { slice::from_raw_parts(dash_ptr, dash_count) }.to_vec()
        } else {
            Vec::new()
        };
        unsafe { &mut *scene }.inner.push_arc(
            [cx, cy],
            radius,
            start_angle_rad,
            sweep_angle_rad,
            stroke_width,
            unpack_rgba(color_rgba),
            dash_pattern,
        );
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_ring_sector(
    scene: *mut GessoScene,
    cx: f64,
    cy: f64,
    inner_radius: f64,
    outer_radius: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
    fill_rgba: u32,
    stroke_width: f64,
    stroke_rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.push_ring_sector(
            [cx, cy],
            inner_radius,
            outer_radius,
            start_angle_rad,
            sweep_angle_rad,
            unpack_rgba(fill_rgba),
            stroke_width,
            unpack_rgba(stroke_rgba),
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_push_clip(
    scene: *mut GessoScene,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }
            .inner
            .push_clip(WorldRect::new(x, y, w, h));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_pop_clip(scene: *mut GessoScene) -> i32 {
    ffi_guard(|| {
        if scene.is_null() {
            return Err((GESSO_ERR_NULL, "scene is null".to_string()));
        }
        unsafe { &mut *scene }.inner.pop_clip();
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_scene_export_svg(
    scene: *const GessoScene,
    cam_cx: f64,
    cam_cy: f64,
    cam_zoom: f64,
    width: u32,
    height: u32,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    ffi_guard(|| {
        if scene.is_null() || out_ptr.is_null() || out_len.is_null() {
            return Err((GESSO_ERR_NULL, "null pointer argument".to_string()));
        }
        if width == 0 || height == 0 || !cam_zoom.is_finite() || cam_zoom <= 0.0 {
            return Err((
                GESSO_ERR_INVALID_ARG,
                "invalid viewport or camera zoom".to_string(),
            ));
        }
        let cam = Camera2D::new([cam_cx, cam_cy], cam_zoom);
        let vp = Viewport::new(width, height);
        let svg_bytes = gesso_core::export_scene_svg(&unsafe { &*scene }.inner, &cam, vp)
            .into_bytes()
            .into_boxed_slice();
        let len = svg_bytes.len();
        let raw = Box::into_raw(svg_bytes) as *mut u8;
        unsafe {
            *out_ptr = raw;
            *out_len = len;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_create(
    weights_path_or_null: *const c_char,
) -> *mut GessoWorkspace {
    match catch_unwind(AssertUnwindSafe(|| {
        let engine = if weights_path_or_null.is_null() {
            DrapeLayoutEngine::heuristic_only()
        } else {
            match unsafe { CStr::from_ptr(weights_path_or_null) }.to_str() {
                Ok(p) if !p.is_empty() => DrapeLayoutEngine::from_drap_or_fallback(p),
                _ => DrapeLayoutEngine::heuristic_only(),
            }
        };
        Box::into_raw(Box::new(GessoWorkspace {
            engine,
            workspace: SpatialWorkspace::new(),
        }))
    })) {
        Ok(ptr) => ptr,
        Err(_) => {
            set_last_error("Rust panic in gesso_workspace_create");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_destroy(workspace: *mut GessoWorkspace) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !workspace.is_null() {
            unsafe {
                drop(Box::from_raw(workspace));
            }
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_add_card(
    workspace: *mut GessoWorkspace,
    id_utf8: *const c_char,
    title_utf8: *const c_char,
    subtitle_utf8: *const c_char,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    status: u32,
    shader_id: i32,
    out_card_index: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() || out_card_index.is_null() {
            return Err((
                GESSO_ERR_NULL,
                "workspace or out_card_index is null".to_string(),
            ));
        }
        let id = unsafe { cstr_to_str(id_utf8, "id_utf8") }?;
        let title = unsafe { cstr_to_str(title_utf8, "title_utf8") }?;
        let subtitle = unsafe { cstr_to_str(subtitle_utf8, "subtitle_utf8") }?;
        let st = decode_card_status(status)?;

        let ws = unsafe { &mut *workspace };
        let mut card = CanvasCard::new(id, title, subtitle, WorldRect::new(x, y, w, h), st);
        if shader_id >= 0 {
            card.shader_id = Some(ShaderId(shader_id as u32));
        }
        let idx = ws.workspace.cards.len() as u32;
        ws.workspace.cards.push(card);
        unsafe {
            *out_card_index = idx;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_card_add_badge(
    workspace: *mut GessoWorkspace,
    card_index: u32,
    label_utf8: *const c_char,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() {
            return Err((GESSO_ERR_NULL, "workspace is null".to_string()));
        }
        let label = unsafe { cstr_to_str(label_utf8, "label_utf8") }?;
        let ws = unsafe { &mut *workspace };
        let card = ws
            .workspace
            .cards
            .get_mut(card_index as usize)
            .ok_or_else(|| (GESSO_ERR_INVALID_ARG, format!("card_index {card_index} out of range")))?;
        card.badges.push(label.to_string());
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_card_add_metric(
    workspace: *mut GessoWorkspace,
    card_index: u32,
    label_utf8: *const c_char,
    value_utf8: *const c_char,
    accent_rgba: u32,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() {
            return Err((GESSO_ERR_NULL, "workspace is null".to_string()));
        }
        let label = unsafe { cstr_to_str(label_utf8, "label_utf8") }?;
        let value = unsafe { cstr_to_str(value_utf8, "value_utf8") }?;
        let ws = unsafe { &mut *workspace };
        let card = ws
            .workspace
            .cards
            .get_mut(card_index as usize)
            .ok_or_else(|| (GESSO_ERR_INVALID_ARG, format!("card_index {card_index} out of range")))?;
        card.metrics
            .push(CardMetric::new(label, value, unpack_rgba(accent_rgba)));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_card_set_code(
    workspace: *mut GessoWorkspace,
    card_index: u32,
    code_utf8: *const c_char,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() {
            return Err((GESSO_ERR_NULL, "workspace is null".to_string()));
        }
        let code = unsafe { cstr_to_str(code_utf8, "code_utf8") }?;
        let ws = unsafe { &mut *workspace };
        let card = ws
            .workspace
            .cards
            .get_mut(card_index as usize)
            .ok_or_else(|| (GESSO_ERR_INVALID_ARG, format!("card_index {card_index} out of range")))?;
        card.code_lines = code.split('\n').map(ToOwned::to_owned).collect();
        Ok(())
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn gesso_workspace_card_add_sparkline(
    workspace: *mut GessoWorkspace,
    card_index: u32,
    label_utf8: *const c_char,
    values_ptr: *const f64,
    values_len: usize,
    stroke_rgba: u32,
    fill_rgba: u32,
    stroke_width: f64,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() {
            return Err((GESSO_ERR_NULL, "workspace is null".to_string()));
        }
        let label = unsafe { cstr_to_str(label_utf8, "label_utf8") }?;
        let values = if values_len > 0 {
            if values_ptr.is_null() {
                return Err((GESSO_ERR_NULL, "values_ptr is null with values_len > 0".to_string()));
            }
            unsafe { slice::from_raw_parts(values_ptr, values_len) }.to_vec()
        } else {
            Vec::new()
        };
        let ws = unsafe { &mut *workspace };
        let card = ws
            .workspace
            .cards
            .get_mut(card_index as usize)
            .ok_or_else(|| (GESSO_ERR_INVALID_ARG, format!("card_index {card_index} out of range")))?;
        card.sparklines.push(SparklineSeries {
            label: label.to_string(),
            values,
            stroke_color: unpack_rgba(stroke_rgba),
            fill_color: unpack_rgba(fill_rgba),
            stroke_width: stroke_width.max(0.5),
            domain: None,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_add_edge(
    workspace: *mut GessoWorkspace,
    from_card: u32,
    to_card: u32,
    rgba: u32,
    thickness: f64,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() {
            return Err((GESSO_ERR_NULL, "workspace is null".to_string()));
        }
        let ws = unsafe { &mut *workspace };
        ws.workspace.edges.push(CanvasEdge {
            from: from_card as usize,
            to: to_card as usize,
            color: unpack_rgba(rgba),
            thickness: thickness.max(0.5),
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_solve_and_emit(
    workspace: *mut GessoWorkspace,
    scene: *mut GessoScene,
    cam_cx: f64,
    cam_cy: f64,
    cam_zoom: f64,
    out_solve_us: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() || scene.is_null() {
            return Err((GESSO_ERR_NULL, "workspace or scene is null".to_string()));
        }
        let ws = unsafe { &mut *workspace };
        let sc = unsafe { &mut *scene };
        let cam = Camera2D::new([cam_cx, cam_cy], cam_zoom);
        let us = ws
            .workspace
            .solve_and_emit(&mut ws.engine, &cam, &mut sc.inner);
        if !out_solve_us.is_null() {
            unsafe {
                *out_solve_us = us;
            }
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn gesso_workspace_card_tier(
    workspace: *const GessoWorkspace,
    card_index: u32,
    out_tier: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if workspace.is_null() || out_tier.is_null() {
            return Err((GESSO_ERR_NULL, "workspace or out_tier is null".to_string()));
        }
        let ws = unsafe { &*workspace };
        let card = ws
            .workspace
            .cards
            .get(card_index as usize)
            .ok_or_else(|| (GESSO_ERR_INVALID_ARG, format!("card_index {card_index} out of range")))?;
        let tier = card.current_tier().ok_or_else(|| {
            (
                GESSO_ERR_INVALID_ARG,
                "card has not been solved yet; call solve_and_emit first".to_string(),
            )
        })?;
        let code = match tier {
            SemanticTier::Macro => 0,
            SemanticTier::Meso => 1,
            SemanticTier::Micro => 2,
        };
        unsafe {
            *out_tier = code;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    /// SPEC-004 Example 1 & 2: Byte-exact parity between direct Rust HeadlessRenderer and C ABI,
    /// plus panic-safe error handling on null pointers, undersized buffers, and bad WGSL.
    #[test]
    fn spec004_c_abi_exact_parity_and_error_safety() {
        let grad_wgsl = r#"
fn gesso_fragment(uv: vec2<f32>, _local_px: vec2<f32>, u: GessoUniforms) -> vec4<f32> {
    return vec4<f32>(uv.x, uv.y, u.params.x, 1.0);
}
"#;
        // 1. Direct Rust reference render (SoftwareFallback for 100% deterministic CPU Vulkan)
        let mut rust_r = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();
        let rust_sid = rust_r.register_shader(grad_wgsl).unwrap();
        let mut rust_scene = Scene::new(Color::from_hex(0x12161E));
        rust_scene.push_rounded_rect(
            WorldRect::new(12.0, 12.0, 110.0, 80.0),
            12.0,
            Color::from_hex(0x1E293B),
            3.0,
            Color::from_hex(0x38BDF8),
        );
        rust_scene.push_cubic_bezier(
            [16.0, 140.0],
            [70.0, 96.0],
            [140.0, 184.0],
            [236.0, 140.0],
            5.0,
            Color::from_hex(0xF59E0B),
        );
        rust_scene.push_text(
            [24.0, 38.0],
            "GESSO PY",
            FontFamily::Mono,
            14.0,
            Color::from_hex(0xE2E8F0),
            None,
        );
        rust_scene.push_clip(WorldRect::new(20.0, 155.0, 80.0, 24.0));
        rust_scene.push_rounded_rect(
            WorldRect::new(0.0, 160.0, 256.0, 14.0),
            0.0,
            Color::from_hex(0xEF4444),
            0.0,
            Color::TRANSPARENT,
        );
        rust_scene.pop_clip();
        rust_scene.push_shader_rect(
            WorldRect::new(140.0, 16.0, 100.0, 100.0),
            14.0,
            rust_sid,
            [0.5, 0.0, 0.0, 0.0],
        );
        let cam = Camera2D::new([128.0, 96.0], 1.0);
        let rust_frame = rust_r
            .render_at_time(&rust_scene, &cam, Viewport::new(256, 192), 0.25)
            .unwrap();

        // 2. Identical scene through C ABI
        let mut ffi_r: *mut GessoRenderer = std::ptr::null_mut();
        assert_eq!(gesso_renderer_create(1, &mut ffi_r), GESSO_OK);
        assert!(!ffi_r.is_null());

        // Error safety: invalid WGSL -> GESSO_ERR_RUNTIME + non-empty gesso_last_error
        let bad_c = CString::new("fn bad() {}").unwrap();
        let mut sid = 999u32;
        assert_eq!(
            gesso_renderer_register_shader(ffi_r, bad_c.as_ptr(), &mut sid),
            GESSO_ERR_RUNTIME
        );
        let err_msg = unsafe { CStr::from_ptr(gesso_last_error()) }.to_str().unwrap();
        assert!(!err_msg.is_empty());

        let good_c = CString::new(grad_wgsl).unwrap();
        assert_eq!(
            gesso_renderer_register_shader(ffi_r, good_c.as_ptr(), &mut sid),
            GESSO_OK
        );

        let ffi_scene = gesso_scene_create(0x1216_1EFF);
        assert!(!ffi_scene.is_null());
        assert_eq!(
            gesso_scene_push_rounded_rect(
                ffi_scene,
                12.0,
                12.0,
                110.0,
                80.0,
                12.0,
                0x1E29_3BFF,
                3.0,
                0x38BD_F8FF,
            ),
            GESSO_OK
        );
        assert_eq!(
            gesso_scene_push_cubic_bezier(
                ffi_scene, 16.0, 140.0, 70.0, 96.0, 140.0, 184.0, 236.0, 140.0, 5.0, 0xF59E_0BFF,
            ),
            GESSO_OK
        );
        let txt_c = CString::new("GESSO PY").unwrap();
        assert_eq!(
            gesso_scene_push_text(
                ffi_scene,
                24.0,
                38.0,
                txt_c.as_ptr(),
                1,
                14.0,
                0xE2E8_F0FF,
                0.0,
            ),
            GESSO_OK
        );
        assert_eq!(gesso_scene_push_clip(ffi_scene, 20.0, 155.0, 80.0, 24.0), GESSO_OK);
        assert_eq!(
            gesso_scene_push_rounded_rect(
                ffi_scene,
                0.0,
                160.0,
                256.0,
                14.0,
                0.0,
                0xEF44_44FF,
                0.0,
                0x0000_0000,
            ),
            GESSO_OK
        );
        assert_eq!(gesso_scene_pop_clip(ffi_scene), GESSO_OK);
        assert_eq!(
            gesso_scene_push_shader_rect(
                ffi_scene, 140.0, 16.0, 100.0, 100.0, 14.0, sid, 0.5, 0.0, 0.0, 0.0,
            ),
            GESSO_OK
        );

        // Error safety: undersized buffer and null pointer
        let mut tiny = [0u8; 16];
        assert_eq!(
            gesso_renderer_render_rgba(
                ffi_r,
                ffi_scene,
                128.0,
                96.0,
                1.0,
                256,
                192,
                0.25,
                tiny.as_mut_ptr(),
                tiny.len(),
            ),
            GESSO_ERR_BUFFER_TOO_SMALL
        );
        assert_eq!(
            gesso_renderer_render_rgba(
                std::ptr::null_mut(),
                ffi_scene,
                128.0,
                96.0,
                1.0,
                256,
                192,
                0.25,
                tiny.as_mut_ptr(),
                tiny.len(),
            ),
            GESSO_ERR_NULL
        );

        let mut ffi_rgba = vec![0u8; 256 * 192 * 4];
        assert_eq!(
            gesso_renderer_render_rgba(
                ffi_r,
                ffi_scene,
                128.0,
                96.0,
                1.0,
                256,
                192,
                0.25,
                ffi_rgba.as_mut_ptr(),
                ffi_rgba.len(),
            ),
            GESSO_OK
        );

        // Byte-exact parity (0 diff across all 196,608 bytes!)
        assert_eq!(ffi_rgba, rust_frame.rgba, "C ABI RGBA must match direct Rust byte-for-byte");

        // PNG render + free
        let mut png_ptr: *mut u8 = std::ptr::null_mut();
        let mut png_len: usize = 0;
        assert_eq!(
            gesso_renderer_render_png(
                ffi_r, ffi_scene, 128.0, 96.0, 1.0, 256, 192, 0.25, &mut png_ptr, &mut png_len,
            ),
            GESSO_OK
        );
        assert!(!png_ptr.is_null() && png_len > 100);
        let png_slice = unsafe { slice::from_raw_parts(png_ptr, png_len) };
        assert!(png_slice.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        gesso_bytes_free(png_ptr, png_len);

        gesso_scene_destroy(ffi_scene);
        gesso_renderer_destroy(ffi_r);
    }

    /// SPEC-009 Example 1: C ABI coverage for in-place `gesso_renderer_update_shader`,
    /// `gesso_scene_push_sparkline_chart`, and `gesso_workspace_card_add_sparkline`.
    #[test]
    fn spec009_update_shader_and_sparkline_c_abi() {
        let green_wgsl = CString::new(
            "fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> { return vec4<f32>(0.05, 0.92, 0.15, 1.0); }",
        )
        .unwrap();
        let blue_wgsl = CString::new(
            "fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> { return vec4<f32>(0.10, 0.20, 0.95, 1.0); }",
        )
        .unwrap();
        let bad_wgsl = CString::new(
            "fn gesso_fragment(_uv: vec2<f32>, _p: vec2<f32>, _u: GessoUniforms) -> vec4<f32> { return UNDEFINED; }",
        )
        .unwrap();

        let mut ffi_r: *mut GessoRenderer = std::ptr::null_mut();
        assert_eq!(gesso_renderer_create(1, &mut ffi_r), GESSO_OK);
        let mut sid = 0u32;
        assert_eq!(gesso_renderer_register_shader(ffi_r, green_wgsl.as_ptr(), &mut sid), GESSO_OK);

        let scene = gesso_scene_create(0x0B10_20FF);
        assert_eq!(
            gesso_scene_push_shader_rect(scene, 16.0, 16.0, 96.0, 96.0, 0.0, sid, 0.0, 0.0, 0.0, 0.0),
            GESSO_OK
        );

        let mut rgba = vec![0u8; 128 * 128 * 4];
        assert_eq!(
            gesso_renderer_render_rgba(ffi_r, scene, 64.0, 64.0, 1.0, 128, 128, 0.0, rgba.as_mut_ptr(), rgba.len()),
            GESSO_OK
        );
        let center = (64 * 128 + 64) * 4;
        assert!(rgba[center + 1] > 200 && rgba[center + 2] < 80, "expected green center pixel");

        // Hot-swap shader in place -> blue
        assert_eq!(gesso_renderer_update_shader(ffi_r, sid, blue_wgsl.as_ptr()), GESSO_OK);
        assert_eq!(
            gesso_renderer_render_rgba(ffi_r, scene, 64.0, 64.0, 1.0, 128, 128, 0.0, rgba.as_mut_ptr(), rgba.len()),
            GESSO_OK
        );
        assert!(rgba[center + 2] > 200 && rgba[center + 1] < 90, "expected blue center pixel");

        // Invalid WGSL must return error and keep previous blue pipeline intact
        assert_eq!(gesso_renderer_update_shader(ffi_r, sid, bad_wgsl.as_ptr()), GESSO_ERR_RUNTIME);
        assert_eq!(
            gesso_renderer_render_rgba(ffi_r, scene, 64.0, 64.0, 1.0, 128, 128, 0.0, rgba.as_mut_ptr(), rgba.len()),
            GESSO_OK
        );
        assert!(rgba[center + 2] > 200 && rgba[center + 1] < 90, "blue pipeline must survive invalid update");

        // Standalone 2-series sparkline chart
        let chart_scene = gesso_scene_create(0x0B10_20FF);
        let l0 = CString::new("CPU").unwrap();
        let l1 = CString::new("MEM").unwrap();
        let labels = [l0.as_ptr(), l1.as_ptr()];
        let counts = [6usize, 6usize];
        let vals = [1.0f64, 3.0, 2.0, 5.0, 4.0, 6.0, 6.0, 4.0, 5.0, 2.0, 3.0, 1.5];
        let strokes = [0x38BD_F8FFu32, 0x22C5_5EFFu32];
        let fills = [0x38BD_F840u32, 0x22C5_5E40u32];
        let widths = [2.5f64, 2.5f64];
        assert_eq!(
            gesso_scene_push_sparkline_chart(
                chart_scene,
                20.0,
                20.0,
                200.0,
                88.0,
                6.0,
                0x1118_27FF,
                0x2A38_4DFF,
                0x3341_5580,
                3,
                2,
                labels.as_ptr(),
                counts.as_ptr(),
                vals.as_ptr(),
                strokes.as_ptr(),
                fills.as_ptr(),
                widths.as_ptr(),
            ),
            GESSO_OK
        );
        let mut chart_rgba = vec![0u8; 240 * 128 * 4];
        assert_eq!(
            gesso_renderer_render_rgba(
                ffi_r,
                chart_scene,
                120.0,
                64.0,
                1.0,
                240,
                128,
                0.0,
                chart_rgba.as_mut_ptr(),
                chart_rgba.len(),
            ),
            GESSO_OK
        );
        let mut cyan = 0usize;
        let mut green = 0usize;
        for y in 22..106 {
            for x in 22..218 {
                let i = (y * 240 + x) * 4;
                if chart_rgba[i + 2] > 180 && chart_rgba[i + 1] > 130 && chart_rgba[i] < 100 {
                    cyan += 1;
                }
                if chart_rgba[i + 1] > 150 && chart_rgba[i] < 90 && chart_rgba[i + 2] < 130 {
                    green += 1;
                }
            }
        }
        assert!(cyan > 20 && green > 20, "expected both cyan ({cyan}) and green ({green}) series pixels");

        // Workspace card sparkline + bounds error check
        let ws = gesso_workspace_create(std::ptr::null());
        assert!(!ws.is_null());
        let cid_s = CString::new("n0").unwrap();
        let title_s = CString::new("svc::api").unwrap();
        let sub_s = CString::new("test").unwrap();
        let mut idx = 0u32;
        assert_eq!(
            gesso_workspace_add_card(
                ws,
                cid_s.as_ptr(),
                title_s.as_ptr(),
                sub_s.as_ptr(),
                0.0,
                0.0,
                380.0,
                340.0,
                0,
                -1,
                &mut idx,
            ),
            GESSO_OK
        );
        assert_eq!(
            gesso_workspace_card_add_sparkline(
                ws,
                idx,
                l0.as_ptr(),
                vals.as_ptr(),
                6,
                0x38BD_F8FF,
                0x38BD_F840,
                2.0,
            ),
            GESSO_OK
        );
        assert_eq!(
            gesso_workspace_card_add_sparkline(
                ws,
                99,
                l0.as_ptr(),
                vals.as_ptr(),
                6,
                0x38BD_F8FF,
                0x38BD_F840,
                2.0,
            ),
            GESSO_ERR_INVALID_ARG
        );

        gesso_workspace_destroy(ws);
        gesso_scene_destroy(chart_scene);
        gesso_scene_destroy(scene);
        gesso_renderer_destroy(ffi_r);
    }

    #[test]
    fn spec015_c_abi_image_and_vector_parity() {
        let mut ffi_r: *mut GessoRenderer = std::ptr::null_mut();
        assert_eq!(gesso_renderer_create(1, &mut ffi_r), GESSO_OK);
        let mut rust_r = HeadlessRenderer::new(AdapterPreference::SoftwareFallback).unwrap();

        let tex: [u8; 16] = [
            255, 64, 32, 255, 32, 220, 128, 255, // row 0
            56, 189, 248, 255, 248, 250, 252, 255, // row 1
        ];
        let mut ffi_img = 0u32;
        assert_eq!(
            gesso_renderer_register_image(ffi_r, 2, 2, tex.as_ptr(), tex.len(), 1, &mut ffi_img),
            GESSO_OK
        );
        let rust_img = rust_r
            .register_image(2, 2, &tex, ImageFilter::Nearest)
            .unwrap();
        assert_eq!(ffi_img, rust_img.0);

        // Null / invalid argument checks
        assert_eq!(
            gesso_renderer_register_image(
                ffi_r,
                2,
                2,
                std::ptr::null(),
                tex.len(),
                1,
                &mut ffi_img
            ),
            GESSO_ERR_NULL
        );
        assert_eq!(
            gesso_renderer_register_image(ffi_r, 2, 2, tex.as_ptr(), tex.len(), 9, &mut ffi_img),
            GESSO_ERR_INVALID_ARG
        );

        let ffi_scene = gesso_scene_create(0x0B10_20FF);
        let mut rust_scene = Scene::new(Color::from_hex(0x0B1020));

        assert_eq!(
            gesso_scene_push_linear_gradient_rect(
                ffi_scene,
                -140.0,
                -100.0,
                280.0,
                36.0,
                8.0,
                0x0EA5_E9FF,
                0x6366_F1FF,
                0.0,
                1.0,
                0x38BD_F8FF,
            ),
            GESSO_OK
        );
        rust_scene.push_linear_gradient_rect(
            WorldRect::new(-140.0, -100.0, 280.0, 36.0),
            8.0,
            Color::from_hex(0x0EA5E9),
            Color::from_hex(0x6366F1),
            0.0,
            1.0,
            Color::from_hex(0x38BDF8),
        );

        assert_eq!(
            gesso_scene_push_image_rect(
                ffi_scene,
                -140.0,
                -48.0,
                120.0,
                120.0,
                14.0,
                ffi_img,
                0.0,
                0.0,
                1.0,
                1.0,
                0xFFFF_FFFF,
                2.0,
                0x94A3_B8FF,
            ),
            GESSO_OK
        );
        rust_scene.push_image_rect(
            WorldRect::new(-140.0, -48.0, 120.0, 120.0),
            14.0,
            rust_img,
            [0.0, 0.0, 1.0, 1.0],
            Color::rgb(255, 255, 255),
            2.0,
            Color::from_hex(0x94A3B8),
        );

        let poly_xy: [f64; 12] = [
            10.0, -40.0, 60.0, -40.0, 60.0, 0.0, 110.0, 0.0, 110.0, 40.0, 10.0, 40.0,
        ];
        let dash: [f64; 2] = [8.0, 5.0];
        assert_eq!(
            gesso_scene_push_vector_path(
                ffi_scene,
                poly_xy.as_ptr(),
                6,
                1,
                0x22C5_5ECC,
                2.0,
                0xF8FA_FCFF,
                dash.as_ptr(),
                2,
            ),
            GESSO_OK
        );
        rust_scene.push_polygon(
            vec![
                [10.0, -40.0],
                [60.0, -40.0],
                [60.0, 0.0],
                [110.0, 0.0],
                [110.0, 40.0],
                [10.0, 40.0],
            ],
            Color::from_hex(0x22C55E).with_alpha(0xCC),
            2.0,
            Color::from_hex(0xF8FAFC),
            vec![8.0, 5.0],
        );

        assert_eq!(
            gesso_scene_push_ring_sector(
                ffi_scene,
                65.0,
                65.0,
                20.0,
                42.0,
                -std::f64::consts::FRAC_PI_2,
                std::f64::consts::PI * 1.25,
                0xF59E_0BFF,
                1.5,
                0x0F17_2AFF,
            ),
            GESSO_OK
        );
        rust_scene.push_ring_sector(
            [65.0, 65.0],
            20.0,
            42.0,
            -std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI * 1.25,
            Color::from_hex(0xF59E0B),
            1.5,
            Color::from_hex(0x0F172A),
        );

        assert_eq!(
            gesso_scene_push_arc(
                ffi_scene,
                65.0,
                65.0,
                50.0,
                0.0,
                std::f64::consts::PI,
                2.5,
                0x38BD_F8FF,
                dash.as_ptr(),
                2,
            ),
            GESSO_OK
        );
        rust_scene.push_arc(
            [65.0, 65.0],
            50.0,
            0.0,
            std::f64::consts::PI,
            2.5,
            Color::from_hex(0x38BDF8),
            vec![8.0, 5.0],
        );

        let w = 320u32;
        let h = 240u32;
        let mut ffi_rgba = vec![0u8; (w * h * 4) as usize];
        assert_eq!(
            gesso_renderer_render_rgba(
                ffi_r,
                ffi_scene,
                0.0,
                0.0,
                1.0,
                w,
                h,
                0.0,
                ffi_rgba.as_mut_ptr(),
                ffi_rgba.len(),
            ),
            GESSO_OK
        );
        let rust_frame = rust_r
            .render(&rust_scene, &Camera2D::new([0.0, 0.0], 1.0), Viewport::new(w, h))
            .unwrap();
        assert_eq!(
            ffi_rgba, rust_frame.rgba,
            "FFI and native Rust renders must match byte-for-byte"
        );

        // In-place update_image parity
        let tex2: [u8; 16] = [
            16, 185, 129, 255, 16, 185, 129, 255, 16, 185, 129, 255, 16, 185, 129, 255,
        ];
        assert_eq!(
            gesso_renderer_update_image(ffi_r, ffi_img, 2, 2, tex2.as_ptr(), tex2.len(), 1),
            GESSO_OK
        );
        rust_r
            .update_image(rust_img, 2, 2, &tex2, ImageFilter::Nearest)
            .unwrap();
        assert_eq!(
            gesso_renderer_render_rgba(
                ffi_r,
                ffi_scene,
                0.0,
                0.0,
                1.0,
                w,
                h,
                0.0,
                ffi_rgba.as_mut_ptr(),
                ffi_rgba.len(),
            ),
            GESSO_OK
        );
        let rust_frame2 = rust_r
            .render(&rust_scene, &Camera2D::new([0.0, 0.0], 1.0), Viewport::new(w, h))
            .unwrap();
        assert_eq!(ffi_rgba, rust_frame2.rgba);

        gesso_scene_destroy(ffi_scene);
        gesso_renderer_destroy(ffi_r);
    }
}
