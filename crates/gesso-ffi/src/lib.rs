//! Panic-safe C ABI (`cdylib`) exposing Gesso headless rendering and `drape-core` workspaces.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::slice;

use gesso_core::{
    AdapterPreference, Camera2D, Color, FontFamily, HeadlessRenderer, Scene, ShaderId, Viewport,
    WorldRect,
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
        _ => Err((GESSO_ERR_INVALID_ARG, format!("invalid font_family {v}"))),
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
}
