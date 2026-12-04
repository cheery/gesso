//! Pure `f64` 2D vector geometry utilities (`SPEC-015`):
//! - Zero-dependency ear-clipping triangulation for arbitrary simple convex & concave polygons
//! - Arc-length dashed polyline subdivision
//! - Adaptive arc and ring-sector tessellation

use std::f64::consts::TAU;

#[inline]
fn cross_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[inline]
fn dist_sq(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy
}

/// Signed area (2x) of a polygon; sign determines winding orientation.
pub fn polygon_signed_area_2(points: &[[f64; 2]]) -> f64 {
    if points.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum
}

/// Unsigned area of a triangle given 3 `f64` 2D vertices.
#[inline]
pub fn triangle_area(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    0.5 * cross_2d(a, b, c).abs()
}

fn point_in_triangle_inclusive(
    p: [f64; 2],
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    orient: f64,
) -> bool {
    let eps = -1e-10;
    let c0 = cross_2d(a, b, p) * orient;
    let c1 = cross_2d(b, c, p) * orient;
    let c2 = cross_2d(c, a, p) * orient;
    c0 >= eps && c1 >= eps && c2 >= eps
}

/// Triangulate an arbitrary simple 2D polygon (convex or concave) via ear clipping.
///
/// Returns index triples into `points`. Safely returns an empty `Vec` for degenerate
/// inputs (`< 3` unique vertices or zero area) without panicking or looping.
pub fn triangulate_polygon(points: &[[f64; 2]]) -> Vec<[usize; 3]> {
    if points.len() < 3 {
        return Vec::new();
    }

    // Build deduplicated index ring (skipping consecutive coincident vertices).
    let mut ring: Vec<usize> = Vec::with_capacity(points.len());
    for (idx, &p) in points.iter().enumerate() {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        if let Some(&prev_idx) = ring.last() {
            if dist_sq(points[prev_idx], p) <= 1e-18 {
                continue;
            }
        }
        ring.push(idx);
    }
    while ring.len() >= 2 && dist_sq(points[ring[0]], points[*ring.last().unwrap()]) <= 1e-18 {
        ring.pop();
    }
    if ring.len() < 3 {
        return Vec::new();
    }

    let mut area2 = 0.0;
    for i in 0..ring.len() {
        let a = points[ring[i]];
        let b = points[ring[(i + 1) % ring.len()]];
        area2 += a[0] * b[1] - b[0] * a[1];
    }
    if area2.abs() <= 1e-12 {
        return Vec::new();
    }
    let orient = if area2 > 0.0 { 1.0 } else { -1.0 };

    let mut tris = Vec::with_capacity(ring.len().saturating_sub(2));
    let mut guard = ring.len() * ring.len() + 16;

    while ring.len() > 3 && guard > 0 {
        guard -= 1;
        let n = ring.len();
        let mut ear_pos: Option<usize> = None;

        // Pass 1: strict convex ear with no other vertex inside.
        for i in 0..n {
            let prev = ring[(i + n - 1) % n];
            let curr = ring[i];
            let next = ring[(i + 1) % n];
            let a = points[prev];
            let b = points[curr];
            let c = points[next];
            if cross_2d(a, b, c) * orient <= 1e-12 {
                continue;
            }
            let mut blocked = false;
            for &other in &ring {
                if other == prev || other == curr || other == next {
                    continue;
                }
                let p = points[other];
                if dist_sq(p, a) <= 1e-16 || dist_sq(p, b) <= 1e-16 || dist_sq(p, c) <= 1e-16 {
                    continue;
                }
                if point_in_triangle_inclusive(p, a, b, c, orient) {
                    blocked = true;
                    break;
                }
            }
            if !blocked {
                ear_pos = Some(i);
                break;
            }
        }

        // Pass 2: if collinear vertices stalled strict clipping, strip a collinear/flat vertex.
        if ear_pos.is_none() {
            for i in 0..n {
                let prev = ring[(i + n - 1) % n];
                let curr = ring[i];
                let next = ring[(i + 1) % n];
                if cross_2d(points[prev], points[curr], points[next]).abs() <= 1e-10 {
                    ring.remove(i);
                    ear_pos = None;
                    break;
                }
            }
            if ring.len() == n {
                // Fallback: clip best non-reflex ear to guarantee termination on near-degenerate input.
                for i in 0..n {
                    let prev = ring[(i + n - 1) % n];
                    let curr = ring[i];
                    let next = ring[(i + 1) % n];
                    if cross_2d(points[prev], points[curr], points[next]) * orient > 0.0 {
                        ear_pos = Some(i);
                        break;
                    }
                }
                if ear_pos.is_none() {
                    break;
                }
            } else {
                continue;
            }
        }

        if let Some(i) = ear_pos {
            let n = ring.len();
            let prev = ring[(i + n - 1) % n];
            let curr = ring[i];
            let next = ring[(i + 1) % n];
            tris.push([prev, curr, next]);
            ring.remove(i);
        }
    }

    if ring.len() == 3 {
        let a = points[ring[0]];
        let b = points[ring[1]];
        let c = points[ring[2]];
        if triangle_area(a, b, c) > 1e-12 {
            tris.push([ring[0], ring[1], ring[2]]);
        }
    }

    tris
}

/// Subdivide a polyline or closed polygon perimeter into `f64` arc-length dash segments.
///
/// Follows the SVG/Canvas2D dash convention: if `dash_pattern` is empty or contains no positive
/// finite lengths, returns the solid unbroken segments. If `dash_pattern` has odd length, it is
/// duplicated once so dash/gap parity stays consistent across cycles.
pub fn dash_polyline_segments(
    points: &[[f64; 2]],
    closed: bool,
    dash_pattern: &[f64],
) -> Vec<([f64; 2], [f64; 2])> {
    if points.len() < 2 {
        return Vec::new();
    }

    let edge_count = if closed {
        points.len()
    } else {
        points.len() - 1
    };

    let mut pattern: Vec<f64> = dash_pattern
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 1e-6)
        .collect();
    if pattern.is_empty() {
        let mut solid = Vec::with_capacity(edge_count);
        for i in 0..edge_count {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            if dist_sq(a, b) > 1e-14 {
                solid.push((a, b));
            }
        }
        return solid;
    }
    if pattern.len() % 2 == 1 {
        let copy = pattern.clone();
        pattern.extend(copy);
    }

    let mut out = Vec::new();
    let mut pat_idx = 0usize;
    let mut pat_rem = pattern[0];

    for i in 0..edge_count {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let seg_len = (dx * dx + dy * dy).sqrt();
        if seg_len <= 1e-9 {
            continue;
        }
        let ux = dx / seg_len;
        let uy = dy / seg_len;
        let mut cursor = 0.0;

        while cursor + 1e-9 < seg_len {
            let step = (seg_len - cursor).min(pat_rem);
            let next_cursor = cursor + step;
            if pat_idx % 2 == 0 && step > 1e-9 {
                let p0 = [a[0] + ux * cursor, a[1] + uy * cursor];
                let p1 = [a[0] + ux * next_cursor, a[1] + uy * next_cursor];
                out.push((p0, p1));
            }
            cursor = next_cursor;
            pat_rem -= step;
            if pat_rem <= 1e-9 {
                pat_idx = (pat_idx + 1) % pattern.len();
                pat_rem = pattern[pat_idx];
            }
        }
    }

    out
}

/// Tessellate a circular arc into `f64` world-space points.
pub fn tessellate_arc(
    center: [f64; 2],
    radius: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
) -> Vec<[f64; 2]> {
    let r = radius.max(0.0);
    if r <= 1e-6 || !sweep_angle_rad.is_finite() || sweep_angle_rad.abs() <= 1e-6 {
        return Vec::new();
    }
    let clamped_sweep = sweep_angle_rad.clamp(-TAU, TAU);
    let steps = ((clamped_sweep.abs() * r.max(12.0) * 0.35).ceil() as usize)
        .max((clamped_sweep.abs() / (std::f64::consts::FRAC_PI_8 / 2.0)).ceil() as usize)
        .clamp(8, 256);
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let ang = start_angle_rad + clamped_sweep * t;
        pts.push([center[0] + r * ang.cos(), center[1] + r * ang.sin()]);
    }
    pts
}

/// Tessellate a ring sector (donut/pie wedge) into one simple closed polygon (`sweep.abs() < 1.9 * TAU/2`
/// or any non-360° sweep; full 360° rings are split cleanly by `Scene::push_ring_sector`).
pub fn tessellate_ring_sector(
    center: [f64; 2],
    inner_radius: f64,
    outer_radius: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
) -> Vec<[f64; 2]> {
    let r_out = outer_radius.max(0.0);
    let r_in = inner_radius.clamp(0.0, r_out);
    if r_out <= 1e-6 || (r_out - r_in) <= 1e-6 || sweep_angle_rad.abs() <= 1e-6 {
        return Vec::new();
    }
    let clamped_sweep = sweep_angle_rad.clamp(-(TAU - 1e-3), TAU - 1e-3);
    let outer = tessellate_arc(center, r_out, start_angle_rad, clamped_sweep);
    if r_in <= 1e-6 {
        let mut pie = Vec::with_capacity(outer.len() + 1);
        pie.push(center);
        pie.extend(outer);
        return pie;
    }
    let mut inner = tessellate_arc(center, r_in, start_angle_rad, clamped_sweep);
    inner.reverse();
    let mut poly = Vec::with_capacity(outer.len() + inner.len());
    poly.extend(outer);
    poly.extend(inner);
    poly
}
