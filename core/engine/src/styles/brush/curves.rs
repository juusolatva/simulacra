//! Curve styles: a torus knot and Lissajous figures, sampled along their length.

use crate::math::{Libm, py_hypot};
use std::f64::consts::TAU;

use crate::geometry::{Point, Segment, py_max, py_min, py_sum};
use crate::noise::{contrast, fbm};
use crate::random::PyRandom;
use crate::raster::shade;
use crate::scenes::{BuildScene, SceneParams};
use crate::styles::{ROUGH_TAU, RenderTarget, Style, gaussian, last_index, loop_angle, unit};
use crate::validate::{Canvas, SEQUENTIAL_WEIGHT, SceneError, check_numbers, clipped_span};

/// Visit every pixel in the segment's bounding box grown by `reach`:
/// `visit(row, col, distance, t)` gets the distance to the
/// closest point on the segment, which lies at fraction `t` along it.
#[allow(
    clippy::manual_clamp,
    reason = "clamp() keeps NaN; min(1.0, max(0.0, t)) maps it to 0.0"
)]
fn segment_box(
    (p0, p1): Segment,
    reach: f64,
    (width, height): (usize, usize),
    mut visit: impl FnMut(usize, usize, f64, f64),
) {
    let (ax, ay) = p0;
    let (dx, dy) = (p1.0 - ax, p1.1 - ay);
    let len2 = dx * dx + dy * dy;
    // `as i64` truncates toward zero.
    let x0 = ((ax.min(p1.0) - reach) as i64).max(0);
    let x1 = (((ax.max(p1.0) + reach) as i64) + 1).min(width as i64 - 1);
    let y0 = ((ay.min(p1.1) - reach) as i64).max(0);
    let y1 = (((ay.max(p1.1) + reach) as i64) + 1).min(height as i64 - 1);
    for yy in y0..=y1 {
        for xx in x0..=x1 {
            let (fx, fy) = (xx as f64, yy as f64);
            let t = if len2 < 1e-12 {
                0.0
            } else {
                (((fx - ax) * dx + (fy - ay) * dy) / len2).max(0.0).min(1.0)
            };
            let d = py_hypot(fx - (ax + t * dx), fy - (ay + t * dy));
            visit(yy as usize, xx as usize, d, t);
        }
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Torus {
    /// Polyline of the knot as (x, y, depth)
    points: Vec<(f64, f64, f64)>,
    r_glow: f64,
}

impl Style for Torus {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, points, r_glow);
        let mut work = 2.0 * canvas.pixels();
        for pair in self.points.windows(2) {
            let (p0, p1) = (pair[0], pair[1]);
            work += SEQUENTIAL_WEIGHT
                * clipped_span(p0.0, p1.0, self.r_glow, canvas.width)
                * clipped_span(p0.1, p1.1, self.r_glow, canvas.height);
        }
        Ok(work)
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let mut glow = vec![0.0_f64; width * height];
        for pair in self.points.windows(2) {
            let (p0, p1) = (pair[0], pair[1]);
            segment_box(
                ((p0.0, p0.1), (p1.0, p1.1)),
                self.r_glow,
                (width, height),
                |yy, xx, d, t| {
                    if d < self.r_glow {
                        let depth = p0.2 + (p1.2 - p0.2) * t;
                        let value = (1.0 - d / self.r_glow) * depth;
                        let cell = &mut glow[yy * width + xx];
                        if value > *cell {
                            *cell = value;
                        }
                    }
                },
            );
        }
        shade(width, height, palette, |x, y| {
            let background = contrast(fbm(x as f64 * 0.012, y as f64 * 0.012, seed, 3), 1.6) * 0.4;
            let g = glow[y * width + x];
            if g > background { g } else { background }
        })
    }
}

/// A sampled curve point whose first two values are screen x and y.
trait ScreenPoint: Copy {
    fn xy(self) -> Point;
}

impl ScreenPoint for Point {
    fn xy(self) -> Point {
        self
    }
}

impl ScreenPoint for (f64, f64, f64) {
    fn xy(self) -> Point {
        (self.0, self.1)
    }
}

/// Samples `point_at(u)`
/// for `u` in [0, 1] about `spacing` pixels apart, measuring the length on 512
/// coarse segments with a compensated sum. A closed curve repeats
/// its first point at the end; an open one ends at `point_at(1.0)`.
fn sample_by_length<P: ScreenPoint>(
    point_at: impl Fn(f64) -> P,
    spacing: f64,
    closed: bool,
) -> Vec<P> {
    let coarse: Vec<Point> = (0..=512)
        .map(|i| point_at(f64::from(i) / 512.0).xy())
        .collect();
    let length = py_sum(
        coarse
            .windows(2)
            .map(|pair| py_hypot(pair[1].0 - pair[0].0, pair[1].1 - pair[0].1)),
    );
    // A float-to-int cast saturates, and the count is a whole number of at most
    // a few times the canvas side.
    let count = ((length / spacing).ceil() as usize).max(64);
    let mut points: Vec<P> = (0..count)
        .map(|i| point_at(i as f64 / count as f64))
        .collect();
    points.push(if closed { points[0] } else { point_at(1.0) });
    points
}

/// The (a, b) torus knot in model
/// space at `u` in [0, 1).
fn torus_knot_point(tube: f64, (a, b): (f64, f64), u: f64) -> (f64, f64, f64) {
    let t = TAU * u;
    let ct = (b * t).m_cos();
    (
        (2.0 + tube * ct) * (a * t).m_cos(),
        (2.0 + tube * ct) * (a * t).m_sin(),
        tube * (b * t).m_sin(),
    )
}

/// A turn about the vertical axis.
fn turned((x, y, z): (f64, f64, f64), cosine: f64, sine: f64) -> (f64, f64, f64) {
    (x * cosine + z * sine, y, z * cosine - x * sine)
}

impl BuildScene for Torus {
    /// One of four knots, turned once about the vertical axis
    /// per loop; the centre and scale come from the unturned knot and the depth
    /// range from the turned one.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let tube = rng.uniform(0.6, 1.2);
        let knot = *rng.choice(&[(2.0, 3.0), (3.0, 2.0), (3.0, 5.0), (5.0, 2.0)]);
        let angle = loop_angle(params.phase, 1);
        let (cosine, sine) = (angle.m_cos(), angle.m_sin());
        let model: Vec<(f64, f64, f64)> = (0..2200)
            .map(|i| torus_knot_point(tube, knot, f64::from(i) / 2200.0))
            .collect();
        let (x_lo, x_hi) = (
            py_min(model.iter().map(|p| p.0)),
            py_max(model.iter().map(|p| p.0)),
        );
        let (y_lo, y_hi) = (
            py_min(model.iter().map(|p| p.1)),
            py_max(model.iter().map(|p| p.1)),
        );
        let (cx, cy) = ((x_lo + x_hi) / 2.0, (y_lo + y_hi) / 2.0);
        let zs: Vec<f64> = model.iter().map(|&p| turned(p, cosine, sine).2).collect();
        let (z_lo, z_hi) = (py_min(zs.iter().copied()), py_max(zs.iter().copied()));
        let span = py_max([x_hi - x_lo, y_hi - y_lo, 1e-9]);
        let small = width.min(height) as f64;
        let s = small * 0.85 / span;
        let r_glow = (small * 0.016).max(2.0);
        let (half_x, half_y) = (last_index(width) / 2.0, last_index(height) / 2.0);
        let depth_span = (z_hi - z_lo).max(1e-9);
        let screen = |u: f64| {
            let (x, y, z) = turned(torus_knot_point(tube, knot, u), cosine, sine);
            (
                (x - cx) * s + half_x,
                (cy - y) * s + half_y,
                0.45 + 0.55 * (z - z_lo) / depth_span,
            )
        };
        let points = sample_by_length(screen, (r_glow * 0.5).max(1.0), true);
        Self { points, r_glow }
    }
}

/// The most curves a `lissajous` scene may have; the builder draws 2 or 3.
const LISSAJOUS_MAX_CURVES: usize = 8;

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Lissajous {
    /// (polyline, reach, sigma, amp) per curve
    curves: Vec<(Vec<Point>, f64, f64, f64)>,
    n_curves: f64,
}

impl Style for Lissajous {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, curves, n_curves);
        // Each curve holds a distance buffer as large as the canvas.
        if self.curves.len() > LISSAJOUS_MAX_CURVES {
            return Err(SceneError::Range {
                field: "curves",
                rule: "has more than 8 curves (each needs a canvas-sized buffer)",
            });
        }
        let mut work = canvas.per_pixel(self.curves.len() as f64);
        for (points, reach, _, _) in &self.curves {
            for pair in points.windows(2) {
                work += SEQUENTIAL_WEIGHT
                    * clipped_span(pair[0].0, pair[1].0, *reach, canvas.width)
                    * clipped_span(pair[0].1, pair[1].1, *reach, canvas.height);
            }
        }
        Ok(work)
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let grids: Vec<Vec<f64>> = self
            .curves
            .iter()
            .map(|(points, reach, _, _)| min_distance_grid(points, *reach, (width, height)))
            .collect();
        shade(width, height, palette, |x, y| {
            let v = self.curves_value(&grids, y * width + x);
            unit(v / (self.n_curves * 0.9))
        })
    }
}

impl Lissajous {
    /// The curves' summed glow at pixel `index` of `grids`, one distance
    /// buffer per curve, added from 0.0 in curve order.
    #[inline]
    fn curves_value(&self, grids: &[Vec<f64>], index: usize) -> f64 {
        let mut v = 0.0;
        for (grid, (_, _, sigma, amp)) in grids.iter().zip(&self.curves) {
            let d = grid[index];
            if d < 1e8 {
                v += gaussian(d, *sigma) * amp;
            }
        }
        v
    }
}

/// The distance from each pixel to the nearest segment of the polyline
/// `points`, or 1e9 for a pixel beyond `reach` of every segment's box.
fn min_distance_grid(points: &[Point], reach: f64, (width, height): (usize, usize)) -> Vec<f64> {
    let mut min_d = vec![1e9_f64; width * height];
    for pair in points.windows(2) {
        segment_box(
            (pair[0], pair[1]),
            reach,
            (width, height),
            |yy, xx, d, _| {
                let cell = &mut min_d[yy * width + xx];
                if d < *cell {
                    *cell = d;
                }
            },
        );
    }
    min_d
}

impl BuildScene for Lissajous {
    /// 2 or 3 curves whose two phase offsets turn in
    /// opposite directions over a loop, each sampled as an open polyline.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let mut rng = PyRandom::new(params.seed);
        let small = width.min(height) as f64;
        let n_curves = rng.randint(2, 3);
        // (ax, ay, fx, fy, px, py, amp, sigma), drawn in that order.
        let specs: Vec<[f64; 8]> = (0..n_curves)
            .map(|_| {
                [
                    rng.uniform(0.25, 0.8),
                    rng.uniform(0.25, 0.8),
                    rng.uniform(1.0, 2.5),
                    rng.uniform(2.0, 4.5),
                    rng.uniform(0.0, ROUGH_TAU) + loop_angle(phase, -1),
                    rng.uniform(0.0, ROUGH_TAU) + loop_angle(phase, 1),
                    rng.uniform(0.5, 1.0),
                    (small * rng.uniform(0.008, 0.02)).max(0.8),
                ]
            })
            .collect();
        let (cx, cy) = (last_index(width) / 2.0, last_index(height) / 2.0);
        let curves = specs
            .into_iter()
            .map(|[ax, ay, fx, fy, px, py, amp, sigma]| {
                let point_at = |u: f64| {
                    let t = TAU * u;
                    (
                        cx + cx * ax * (fx * t + px).m_sin(),
                        cy - cy * ay * (fy * t + py).m_sin(),
                    )
                };
                let reach = (sigma * 3.0).ceil().max(2.0);
                // Non-integer frequencies leave the curve open over one period.
                let points = sample_by_length(point_at, (reach / 2.0).max(1.0), false);
                (points, reach, sigma, amp)
            })
            .collect();
        Self {
            curves,
            n_curves: n_curves as f64,
        }
    }
}
