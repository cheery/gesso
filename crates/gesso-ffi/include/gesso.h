#ifndef GESSO_H
#define GESSO_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Status codes returned by all fallible Gesso C ABI functions. */
#define GESSO_OK                   0
#define GESSO_ERR_NULL             1
#define GESSO_ERR_INVALID_ARG      2
#define GESSO_ERR_RUNTIME          3
#define GESSO_ERR_BUFFER_TOO_SMALL 4
#define GESSO_ERR_PANIC            5

/* Adapter preference constants for gesso_renderer_create. */
#define GESSO_ADAPTER_AUTO              0u
#define GESSO_ADAPTER_SOFTWARE_FALLBACK 1u

/* Font family constants. */
#define GESSO_FONT_SANS      0u
#define GESSO_FONT_MONO      1u
#define GESSO_FONT_SANS_BOLD 2u
#define GESSO_FONT_MONO_BOLD 3u

/* Image texture filter constants. */
#define GESSO_IMAGE_FILTER_LINEAR  0u
#define GESSO_IMAGE_FILTER_NEAREST 1u

/* Card status constants. */
#define GESSO_STATUS_RUNNING 0u
#define GESSO_STATUS_FROZEN  1u
#define GESSO_STATUS_STOPPED 2u
#define GESSO_STATUS_FAULT   3u

/* Semantic zoom tier constants. */
#define GESSO_TIER_MACRO 0u
#define GESSO_TIER_MESO  1u
#define GESSO_TIER_MICRO 2u

typedef struct GessoRenderer GessoRenderer;
typedef struct GessoScene GessoScene;
typedef struct GessoWorkspace GessoWorkspace;

/* Thread-local diagnostic string for the most recent error on the calling thread. */
const char *gesso_last_error(void);

/* Free a byte buffer returned by gesso_renderer_render_png. */
void gesso_bytes_free(uint8_t *ptr, size_t len);

/* Renderer lifecycle & operations (headless, zero display dependency). */
int32_t gesso_renderer_create(uint32_t adapter_pref, GessoRenderer **out_renderer);
void gesso_renderer_destroy(GessoRenderer *renderer);

int32_t gesso_renderer_register_shader(
    GessoRenderer *renderer,
    const char *wgsl_fragment_utf8,
    uint32_t *out_shader_id
);

int32_t gesso_renderer_update_shader(
    GessoRenderer *renderer,
    uint32_t shader_id,
    const char *wgsl_fragment_utf8
);

int32_t gesso_renderer_register_image(
    GessoRenderer *renderer,
    uint32_t width,
    uint32_t height,
    const uint8_t *rgba_ptr,
    size_t rgba_len,
    uint32_t filter,
    uint32_t *out_image_id
);

int32_t gesso_renderer_update_image(
    GessoRenderer *renderer,
    uint32_t image_id,
    uint32_t width,
    uint32_t height,
    const uint8_t *rgba_ptr,
    size_t rgba_len,
    uint32_t filter
);

int32_t gesso_renderer_measure_text(
    const GessoRenderer *renderer,
    const char *text_utf8,
    uint32_t font_family,
    double world_font_size,
    double max_width, /* <= 0.0 means unbounded */
    double *out_width,
    double *out_height
);

int32_t gesso_renderer_render_rgba(
    GessoRenderer *renderer,
    const GessoScene *scene,
    double cam_cx,
    double cam_cy,
    double cam_zoom,
    uint32_t width,
    uint32_t height,
    float time_secs,
    uint8_t *out_rgba,
    size_t out_capacity
);

int32_t gesso_renderer_render_png(
    GessoRenderer *renderer,
    const GessoScene *scene,
    double cam_cx,
    double cam_cy,
    double cam_zoom,
    uint32_t width,
    uint32_t height,
    float time_secs,
    uint8_t **out_ptr,
    size_t *out_len
);

/* Scene construction (colors packed as 0xRRGGBBAA). */
GessoScene *gesso_scene_create(uint32_t background_rgba);
void gesso_scene_destroy(GessoScene *scene);
int32_t gesso_scene_clear(GessoScene *scene);

int32_t gesso_scene_push_rounded_rect(
    GessoScene *scene,
    double x,
    double y,
    double w,
    double h,
    double corner_radius,
    uint32_t fill_rgba,
    double border_width,
    uint32_t border_rgba
);

int32_t gesso_scene_push_circle(
    GessoScene *scene,
    double cx,
    double cy,
    double radius,
    uint32_t fill_rgba,
    double border_width,
    uint32_t border_rgba
);

int32_t gesso_scene_push_drop_shadow(
    GessoScene *scene,
    double x,
    double y,
    double w,
    double h,
    double corner_radius,
    double offset_x,
    double offset_y,
    double blur_radius,
    double spread,
    uint32_t rgba
);

int32_t gesso_scene_push_cubic_bezier(
    GessoScene *scene,
    double p0x,
    double p0y,
    double p1x,
    double p1y,
    double p2x,
    double p2y,
    double p3x,
    double p3y,
    double thickness,
    uint32_t rgba
);

int32_t gesso_scene_push_directed_cubic_bezier(
    GessoScene *scene,
    double p0x,
    double p0y,
    double p1x,
    double p1y,
    double p2x,
    double p2y,
    double p3x,
    double p3y,
    double thickness,
    uint32_t rgba,
    double arrow_size
);

int32_t gesso_scene_push_text(
    GessoScene *scene,
    double x,
    double y,
    const char *text_utf8,
    uint32_t font_family,
    double font_size,
    uint32_t rgba,
    double max_width /* <= 0.0 means unbounded */
);

int32_t gesso_scene_push_shader_rect(
    GessoScene *scene,
    double x,
    double y,
    double w,
    double h,
    double corner_radius,
    uint32_t shader_id,
    float p0,
    float p1,
    float p2,
    float p3
);

int32_t gesso_scene_push_sparkline_chart(
    GessoScene *scene,
    double x,
    double y,
    double w,
    double h,
    double corner_radius,
    uint32_t bg_rgba,
    uint32_t border_rgba,
    uint32_t grid_rgba,
    uint32_t grid_lines,
    size_t series_count,
    const char *const *labels_utf8,
    const size_t *counts,
    const double *values_flat,
    const uint32_t *stroke_rgbas,
    const uint32_t *fill_rgbas,
    const double *stroke_widths
);

int32_t gesso_scene_push_image_rect(
    GessoScene *scene,
    double x,
    double y,
    double w,
    double h,
    double corner_radius,
    uint32_t image_id,
    float u0,
    float v0,
    float u1,
    float v1,
    uint32_t tint_rgba,
    double border_width,
    uint32_t border_rgba
);

int32_t gesso_scene_push_linear_gradient_rect(
    GessoScene *scene,
    double x,
    double y,
    double w,
    double h,
    double corner_radius,
    uint32_t start_rgba,
    uint32_t end_rgba,
    double angle_deg,
    double border_width,
    uint32_t border_rgba
);

int32_t gesso_scene_push_vector_path(
    GessoScene *scene,
    const double *xy_ptr,
    size_t point_count,
    uint32_t closed,
    uint32_t fill_rgba,
    double stroke_width,
    uint32_t stroke_rgba,
    const double *dash_ptr,
    size_t dash_count
);

int32_t gesso_scene_push_arc(
    GessoScene *scene,
    double cx,
    double cy,
    double radius,
    double start_angle_rad,
    double sweep_angle_rad,
    double stroke_width,
    uint32_t color_rgba,
    const double *dash_ptr,
    size_t dash_count
);

int32_t gesso_scene_push_ring_sector(
    GessoScene *scene,
    double cx,
    double cy,
    double inner_radius,
    double outer_radius,
    double start_angle_rad,
    double sweep_angle_rad,
    uint32_t fill_rgba,
    double stroke_width,
    uint32_t stroke_rgba
);

int32_t gesso_scene_push_clip(GessoScene *scene, double x, double y, double w, double h);
int32_t gesso_scene_pop_clip(GessoScene *scene);

/* Export a Scene to deterministic vector SVG 1.1 UTF-8 bytes (free via gesso_bytes_free). */
int32_t gesso_scene_export_svg(
    const GessoScene *scene,
    double cam_cx,
    double cam_cy,
    double cam_zoom,
    uint32_t width,
    uint32_t height,
    uint8_t **out_ptr,
    size_t *out_len
);

/* Drape-backed semantic-zoom multi-card Workspace. */
GessoWorkspace *gesso_workspace_create(const char *weights_path_or_null);
void gesso_workspace_destroy(GessoWorkspace *workspace);

int32_t gesso_workspace_add_card(
    GessoWorkspace *workspace,
    const char *id_utf8,
    const char *title_utf8,
    const char *subtitle_utf8,
    double x,
    double y,
    double w,
    double h,
    uint32_t status,
    int32_t shader_id, /* < 0 means none */
    uint32_t *out_card_index
);

int32_t gesso_workspace_card_add_badge(
    GessoWorkspace *workspace,
    uint32_t card_index,
    const char *label_utf8
);

int32_t gesso_workspace_card_add_metric(
    GessoWorkspace *workspace,
    uint32_t card_index,
    const char *label_utf8,
    const char *value_utf8,
    uint32_t accent_rgba
);

int32_t gesso_workspace_card_set_code(
    GessoWorkspace *workspace,
    uint32_t card_index,
    const char *code_utf8
);

int32_t gesso_workspace_card_add_sparkline(
    GessoWorkspace *workspace,
    uint32_t card_index,
    const char *label_utf8,
    const double *values_ptr,
    size_t values_len,
    uint32_t stroke_rgba,
    uint32_t fill_rgba,
    double stroke_width
);

int32_t gesso_workspace_add_edge(
    GessoWorkspace *workspace,
    uint32_t from_card,
    uint32_t to_card,
    uint32_t rgba,
    double thickness
);

int32_t gesso_workspace_solve_and_emit(
    GessoWorkspace *workspace,
    GessoScene *scene,
    double cam_cx,
    double cam_cy,
    double cam_zoom,
    double *out_solve_us /* nullable */
);

int32_t gesso_workspace_card_tier(
    const GessoWorkspace *workspace,
    uint32_t card_index,
    uint32_t *out_tier
);

#ifdef __cplusplus
}
#endif

#endif /* GESSO_H */
