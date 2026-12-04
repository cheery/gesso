//! Zoom-aware pure-Rust glyph rasterization (`fontdue`) and `R8Unorm` shelf atlas.

use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};

use crate::scene::FontFamily;

pub const ATLAS_SIZE: u32 = 1024;
pub const MIN_RASTER_PX: f32 = 6.0;
pub const MAX_RASTER_PX: f32 = 128.0;

static LIBERATION_SANS: &[u8] = include_bytes!("../../../assets/fonts/LiberationSans-Regular.ttf");
static LIBERATION_MONO: &[u8] = include_bytes!("../../../assets/fonts/LiberationMono-Regular.ttf");
static LIBERATION_SANS_BOLD: &[u8] =
    include_bytes!("../../../assets/fonts/LiberationSans-Bold.ttf");
static LIBERATION_MONO_BOLD: &[u8] =
    include_bytes!("../../../assets/fonts/LiberationMono-Bold.ttf");
static DEJAVU_FALLBACK: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSans.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FontSlot {
    Sans,
    Mono,
    SansBold,
    MonoBold,
    Fallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    slot: FontSlot,
    ch: char,
    px: u16,
}

#[derive(Debug, Clone, Copy)]
pub struct CachedGlyph {
    pub metrics: Metrics,
    /// Normalized `[u0, v0, u1, v1]` in the atlas texture.
    pub uv: [f32; 4],
    /// Monotonic frame ID when this glyph was last touched (for frame-safe eviction).
    pub last_used_frame: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct PositionedGlyph {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub uv: [f32; 4],
}

pub struct TextEngine {
    sans: Font,
    mono: Font,
    sans_bold: Font,
    mono_bold: Font,
    fallback: Font,
    atlas_pixels: Vec<u8>,
    cache: HashMap<GlyphKey, CachedGlyph>,
    cursor_x: u32,
    cursor_y: u32,
    shelf_h: u32,
    frame_id: u64,
    atlas_generation: u64,
    eviction_count: u64,
    repack_count: u64,
    dirty: bool,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEngine {
    pub fn new() -> Self {
        let settings = FontSettings {
            scale: 64.0,
            ..Default::default()
        };
        let sans = Font::from_bytes(LIBERATION_SANS, settings)
            .expect("bundled LiberationSans-Regular.ttf must parse");
        let mono = Font::from_bytes(LIBERATION_MONO, settings)
            .expect("bundled LiberationMono-Regular.ttf must parse");
        let sans_bold = Font::from_bytes(LIBERATION_SANS_BOLD, settings)
            .expect("bundled LiberationSans-Bold.ttf must parse");
        let mono_bold = Font::from_bytes(LIBERATION_MONO_BOLD, settings)
            .expect("bundled LiberationMono-Bold.ttf must parse");
        let fallback = Font::from_bytes(DEJAVU_FALLBACK, settings)
            .expect("bundled DejaVuSans.ttf must parse");

        Self {
            sans,
            mono,
            sans_bold,
            mono_bold,
            fallback,
            atlas_pixels: vec![0u8; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            cache: HashMap::with_capacity(512),
            cursor_x: 1,
            cursor_y: 1,
            shelf_h: 0,
            frame_id: 0,
            atlas_generation: 0,
            eviction_count: 0,
            repack_count: 0,
            dirty: true,
        }
    }

    /// Advance the frame counter at the start of a render pass so eviction knows
    /// which cached glyphs are active in the current frame versus stale from earlier frames.
    #[inline]
    pub fn begin_frame(&mut self) {
        self.frame_id = self.frame_id.wrapping_add(1).max(1);
    }

    #[inline]
    pub fn atlas_generation(&self) -> u64 {
        self.atlas_generation
    }

    #[inline]
    pub fn eviction_count(&self) -> u64 {
        self.eviction_count
    }

    #[inline]
    pub fn repack_count(&self) -> u64 {
        self.repack_count
    }

    #[inline]
    fn primary_slot(family: FontFamily) -> FontSlot {
        match family {
            FontFamily::Sans => FontSlot::Sans,
            FontFamily::Mono => FontSlot::Mono,
            FontFamily::SansBold => FontSlot::SansBold,
            FontFamily::MonoBold => FontSlot::MonoBold,
        }
    }

    #[inline]
    fn font_by_slot(&self, slot: FontSlot) -> &Font {
        match slot {
            FontSlot::Sans => &self.sans,
            FontSlot::Mono => &self.mono,
            FontSlot::SansBold => &self.sans_bold,
            FontSlot::MonoBold => &self.mono_bold,
            FontSlot::Fallback => &self.fallback,
        }
    }

    #[inline]
    fn resolve_slot(&self, family: FontFamily, ch: char) -> FontSlot {
        let primary = Self::primary_slot(family);
        if ch == ' ' || self.font_by_slot(primary).lookup_glyph_index(ch) != 0 {
            primary
        } else if self.fallback.lookup_glyph_index(ch) != 0 {
            FontSlot::Fallback
        } else {
            primary
        }
    }

    #[inline]
    fn font(&self, family: FontFamily) -> &Font {
        self.font_by_slot(Self::primary_slot(family))
    }

    #[inline]
    pub fn atlas_pixels(&self) -> &[u8] {
        &self.atlas_pixels
    }

    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    #[inline]
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    pub fn cached_glyph_count(&self) -> usize {
        self.cache.len()
    }

    pub fn has_cached_px(&self, family: FontFamily, ch: char, px: u16) -> bool {
        let slot = self.resolve_slot(family, ch);
        self.cache.contains_key(&GlyphKey { slot, ch, px })
    }

    /// Measure world-space bounding box `[width, height]` of `text` at `world_font_size`.
    pub fn measure_text(
        &self,
        text: &str,
        family: FontFamily,
        world_font_size: f64,
        max_width: Option<f64>,
    ) -> [f64; 2] {
        let font = self.font(family);
        let px = world_font_size.max(0.1) as f32;
        let line_metrics = font.horizontal_line_metrics(px);
        let line_h = line_metrics
            .map(|m| m.new_line_size as f64)
            .unwrap_or(world_font_size * 1.25);

        let lines = wrap_lines(font, &self.fallback, text, px, max_width);
        let mut max_line_w = 0.0f64;
        for line in &lines {
            let w = measure_single_line(font, &self.fallback, line, px);
            if w > max_line_w {
                max_line_w = w;
            }
        }
        [max_line_w, (lines.len().max(1) as f64) * line_h]
    }

    /// Layout and rasterize `text` at native screen resolution `(world_font_size * zoom)`,
    /// returning positioned screen-pixel glyph quads ready for GPU upload.
    pub fn layout_screen_glyphs(
        &mut self,
        text: &str,
        family: FontFamily,
        screen_origin: [f64; 2],
        world_font_size: f64,
        zoom: f64,
        max_world_width: Option<f64>,
    ) -> Vec<PositionedGlyph> {
        let raw_screen_px = (world_font_size * zoom) as f32;
        if raw_screen_px < 1.5 || text.is_empty() {
            return Vec::new();
        }

        // Rasterize at native screen pixel size in [6..=128], scaling only beyond bounds.
        let clamped_px = raw_screen_px.clamp(MIN_RASTER_PX, MAX_RASTER_PX);
        let px_key = clamped_px.round().clamp(MIN_RASTER_PX, MAX_RASTER_PX) as u16;
        let raster_px = px_key as f32;
        let scale = raw_screen_px / raster_px;

        let max_raster_width = max_world_width.map(|mw| (mw * zoom) / scale as f64);

        let (ascent, line_h, lines) = {
            let font = self.font(family);
            let lm = font.horizontal_line_metrics(raster_px);
            let ascent = lm.map(|m| m.ascent).unwrap_or(raster_px * 0.8);
            let line_h = lm.map(|m| m.new_line_size).unwrap_or(raster_px * 1.25);
            let lines = wrap_lines(font, &self.fallback, text, raster_px, max_raster_width);
            (ascent, line_h, lines)
        };

        let mut quads = Vec::with_capacity(text.len());
        let mut pen_y = screen_origin[1] as f32 + ascent * scale;

        for line in lines {
            let mut pen_x = screen_origin[0] as f32;
            let mut prev: Option<(FontSlot, char)> = None;

            for ch in line.chars() {
                let slot = self.resolve_slot(family, ch);
                if let Some((prev_slot, prev_ch)) = prev {
                    if prev_slot == slot {
                        if let Some(kern) =
                            self.font_by_slot(slot).horizontal_kern(prev_ch, ch, raster_px)
                        {
                            pen_x += kern * scale;
                        }
                    }
                }

                let cached = self.get_or_rasterize(slot, ch, px_key);
                let m = cached.metrics;

                if m.width > 0 && m.height > 0 {
                    let gx = (pen_x + m.xmin as f32 * scale).round();
                    let gy = (pen_y - (m.ymin as f32 + m.height as f32) * scale).round();
                    quads.push(PositionedGlyph {
                        x: gx,
                        y: gy,
                        w: m.width as f32 * scale,
                        h: m.height as f32 * scale,
                        uv: cached.uv,
                    });
                }

                pen_x += m.advance_width * scale;
                prev = Some((slot, ch));
            }

            pen_y += line_h * scale;
        }

        quads
    }

    fn get_or_rasterize(&mut self, slot: FontSlot, ch: char, px_key: u16) -> CachedGlyph {
        let key = GlyphKey {
            slot,
            ch,
            px: px_key,
        };
        if let Some(entry) = self.cache.get_mut(&key) {
            entry.last_used_frame = self.frame_id;
            return *entry;
        }

        let (metrics, bitmap) = self.font_by_slot(slot).rasterize(ch, px_key as f32);
        if metrics.width == 0 || metrics.height == 0 {
            let entry = CachedGlyph {
                metrics,
                uv: [0.0; 4],
                last_used_frame: self.frame_id,
            };
            self.cache.insert(key, entry);
            return entry;
        }

        let gw = metrics.width as u32;
        let gh = metrics.height as u32;
        let pad = 1u32;

        // Check whether the glyph fits on the current shelf or next shelf.
        let needs_new_shelf = self.cursor_x + gw + pad >= ATLAS_SIZE;
        let next_y = if needs_new_shelf {
            self.cursor_y + self.shelf_h + pad
        } else {
            self.cursor_y
        };
        if next_y + gh + pad >= ATLAS_SIZE {
            self.evict_stale_and_repack();
        }

        self.pack_bitmap(key, metrics, &bitmap)
    }

    fn pack_bitmap(&mut self, key: GlyphKey, metrics: Metrics, bitmap: &[u8]) -> CachedGlyph {
        let gw = metrics.width as u32;
        let gh = metrics.height as u32;
        let pad = 1u32;

        if self.cursor_x + gw + pad >= ATLAS_SIZE {
            self.cursor_x = 1;
            self.cursor_y += self.shelf_h + pad;
            self.shelf_h = 0;
        }
        if self.cursor_y + gh + pad >= ATLAS_SIZE {
            // Pathological fallback if even active glyphs exceed ATLAS_SIZE in one frame.
            let evicted = self.cache.len() as u64;
            self.eviction_count += evicted;
            self.repack_count += 1;
            self.atlas_generation += 1;
            self.atlas_pixels.fill(0);
            self.cache.clear();
            self.cursor_x = 1;
            self.cursor_y = 1;
            self.shelf_h = 0;
        }

        let ax = self.cursor_x;
        let ay = self.cursor_y;
        for row in 0..gh {
            let dst_start = ((ay + row) * ATLAS_SIZE + ax) as usize;
            let src_start = (row * gw) as usize;
            self.atlas_pixels[dst_start..dst_start + gw as usize]
                .copy_from_slice(&bitmap[src_start..src_start + gw as usize]);
        }

        self.cursor_x += gw + pad;
        self.shelf_h = self.shelf_h.max(gh);
        self.dirty = true;

        let inv = 1.0 / ATLAS_SIZE as f32;
        let entry = CachedGlyph {
            metrics,
            uv: [
                ax as f32 * inv,
                ay as f32 * inv,
                (ax + gw) as f32 * inv,
                (ay + gh) as f32 * inv,
            ],
            last_used_frame: self.frame_id,
        };
        self.cache.insert(key, entry);
        entry
    }

    /// Evict glyphs not touched in the current frame, reset shelves, and repack active glyphs
    /// (sorted by pixel height descending for tight shelf utilization).
    fn evict_stale_and_repack(&mut self) {
        let cur_frame = self.frame_id;
        let total_before = self.cache.len();
        let mut active_keys: Vec<GlyphKey> = self
            .cache
            .iter()
            .filter_map(|(&k, v)| (v.last_used_frame == cur_frame).then_some(k))
            .collect();

        // If every cached glyph belongs to the current frame, we must clear everything to make room.
        if active_keys.len() == total_before {
            active_keys.clear();
        }
        let evicted = total_before.saturating_sub(active_keys.len()) as u64;
        self.eviction_count += evicted;
        self.repack_count += 1;
        self.atlas_generation += 1;

        self.atlas_pixels.fill(0);
        self.cache.clear();
        self.cursor_x = 1;
        self.cursor_y = 1;
        self.shelf_h = 0;
        self.dirty = true;

        // Pack taller glyphs first to minimize shelf waste.
        active_keys.sort_by(|a, b| b.px.cmp(&a.px));
        for k in active_keys {
            let (metrics, bitmap) = self.font_by_slot(k.slot).rasterize(k.ch, k.px as f32);
            if metrics.width == 0 || metrics.height == 0 {
                self.cache.insert(
                    k,
                    CachedGlyph {
                        metrics,
                        uv: [0.0; 4],
                        last_used_frame: cur_frame,
                    },
                );
            } else {
                let _ = self.pack_bitmap(k, metrics, &bitmap);
            }
        }
    }
}

fn measure_single_line(primary: &Font, fallback: &Font, line: &str, px: f32) -> f64 {
    let mut w = 0.0f64;
    let mut prev: Option<(bool, char)> = None;
    for ch in line.chars() {
        let use_fb = ch != ' '
            && primary.lookup_glyph_index(ch) == 0
            && fallback.lookup_glyph_index(ch) != 0;
        let font = if use_fb { fallback } else { primary };
        if let Some((prev_fb, p)) = prev {
            if prev_fb == use_fb {
                if let Some(k) = font.horizontal_kern(p, ch, px) {
                    w += k as f64;
                }
            }
        }
        w += font.metrics(ch, px).advance_width as f64;
        prev = Some((use_fb, ch));
    }
    w
}

fn wrap_lines(
    primary: &Font,
    fallback: &Font,
    text: &str,
    px: f32,
    max_width: Option<f64>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        match max_width {
            None => lines.push(raw_line.to_string()),
            Some(limit) if limit <= 0.0 => lines.push(raw_line.to_string()),
            Some(limit) => {
                if raw_line.is_empty()
                    || measure_single_line(primary, fallback, raw_line, px) <= limit
                {
                    lines.push(raw_line.to_string());
                    continue;
                }
                let mut current = String::new();
                for word in raw_line.split_whitespace() {
                    let candidate = if current.is_empty() {
                        word.to_string()
                    } else {
                        format!("{current} {word}")
                    };
                    if !current.is_empty()
                        && measure_single_line(primary, fallback, &candidate, px) > limit
                    {
                        lines.push(current);
                        current = word.to_string();
                    } else {
                        current = candidate;
                    }
                }
                if !current.is_empty() {
                    lines.push(current);
                }
            }
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}
