# Gesso Python Spatial Scripting Examples

Zero-dependency Python examples (`stdlib` + `python/gesso/` over `libgesso_ffi.so`) demonstrating headless rendering of `drape-core` dashboards, Bezier architecture graphs, and custom WGSL shaders to PNG without a display server (`WAYLAND_DISPLAY="" DISPLAY=""`).

## Build the Native Shared Library First

```bash
cargo build --release -p gesso-ffi
```

## Examples

| Script | What It Generates |
| --- | --- |
| `python/examples/drape_telemetry_dashboard.py` | 4-card `drape-core` telemetry dashboard with status shaders, KPI metrics, dual-series GPU sparklines, and Bezier edges across `macro`, `meso`, and `micro` zoom tiers. |
| `python/examples/bezier_architecture_graph.py` | Data-driven layered architecture diagram with `measure_text`-centered SDF cards, cubic Bezier dataflow edges, clipped callouts, and an embedded GPU area chart. |
| `python/examples/wgsl_shader_gallery.py` | 2x2 custom WGSL fragment shader gallery (domain-warped plasma, SDF concentric ripples, synthwave horizon grid, contour field) rendered in one unified pass. |
| `python/examples/live_spatial_notebook.py` | Live-reloading 3-card spatial notebook for `gesso_watch` / `gesso.show` with `--export-dir` PNG + vector SVG export. |
| `python/examples/heatmap_and_vector_showcase.py` | GPU RGBA texture heatmaps (`Nearest`/`Linear`), linear gradient banners, multi-segment donut ring sectors, concave polygons, and dashed polylines exported to PNG and SVG. |

## Run

```bash
python3 python/examples/drape_telemetry_dashboard.py --out-dir outputs/py_examples
python3 python/examples/bezier_architecture_graph.py --out outputs/py_examples/arch_graph.png
python3 python/examples/wgsl_shader_gallery.py --out outputs/py_examples/shader_gallery.png
python3 python/examples/heatmap_and_vector_showcase.py --out-dir outputs/py_examples
```

Pass `--software` on any script to force Mesa Lavapipe CPU Vulkan (ideal for headless CI).
