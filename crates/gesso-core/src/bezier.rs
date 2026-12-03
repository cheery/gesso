//! Adaptive screen-space `f64` de Casteljau flattening for cubic Bezier curves.

const MAX_SUBDIV_DEPTH: u32 = 7; // up to 128 segments per curve

/// Evaluate cubic Bezier curve `B(t)` at `t in [0, 1]`.
#[inline]
pub fn eval_cubic(p0: [f64; 2], p1: [f64; 2], p2: [f64; 2], p3: [f64; 2], t: f64) -> [f64; 2] {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    let w0 = uu * u;
    let w1 = 3.0 * uu * t;
    let w2 = 3.0 * u * tt;
    let w3 = tt * t;
    [
        w0 * p0[0] + w1 * p1[0] + w2 * p2[0] + w3 * p3[0],
        w0 * p0[1] + w1 * p1[1] + w2 * p2[1] + w3 * p3[1],
    ]
}

/// Perpendicular distance from point `p` to the chord `a -> b` (or distance to `a` if degenerate).
#[inline]
fn point_to_chord_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    }
    let cross = ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs();
    cross / len_sq.sqrt()
}

/// Flatten a cubic Bezier in screen pixels so the control-polygon flatness error
/// is `<= tolerance_px` (typically `0.25 px`). Returns an ordered polyline of points.
pub fn flatten_cubic_bezier(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    tolerance_px: f64,
) -> Vec<[f64; 2]> {
    let tol = tolerance_px.max(0.05);
    let mut out = Vec::with_capacity(16);
    out.push(p0);
    subdivide(p0, p1, p2, p3, tol, 0, &mut out);
    out
}

fn subdivide(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    tol: f64,
    depth: u32,
    out: &mut Vec<[f64; 2]>,
) {
    // Standard cubic flatness bound: max deviation from chord <= 3/4 * max(d1, d2).
    let d1 = point_to_chord_dist(p1, p0, p3);
    let d2 = point_to_chord_dist(p2, p0, p3);
    let flatness = 0.75 * d1.max(d2);

    if depth >= MAX_SUBDIV_DEPTH || flatness <= tol {
        out.push(p3);
        return;
    }

    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p23 = mid(p2, p3);
    let p012 = mid(p01, p12);
    let p123 = mid(p12, p23);
    let p0123 = mid(p012, p123);

    subdivide(p0, p01, p012, p0123, tol, depth + 1, out);
    subdivide(p0123, p123, p23, p3, tol, depth + 1, out);
}

#[inline]
fn mid(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}
