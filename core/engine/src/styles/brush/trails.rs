//! Trail styles: flow-field strokes, a comet, ink strokes and embers.

use crate::math::{Libm, py_hypot};
use std::f64::consts::{PI, TAU};

use super::{Band, Glow, glow_pixels};
use crate::geometry::Point;
use crate::noise::fbm;
use crate::random::PyRandom;
use crate::scenes::{BuildScene, SceneParams};
use crate::styles::{ROUGH_TAU, RenderTarget, Style, circle_offset, last_index, loop_angle};
use crate::validate::{Canvas, SEQUENTIAL_WEIGHT, SceneError, check_numbers};

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Flowfield {
    starts: Vec<Point>,
}

/// Stamps per flow step: enough that consecutive pixels along a step touch.
fn flow_samples(width: usize, height: usize) -> i64 {
    let scale = (width.min(height) as f64).max(1.0);
    let step = (scale / 200.0).max(0.35);
    ((step * 2.0).ceil() as i64).max(1)
}

impl Style for Flowfield {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, starts);
        // Each start walks at most 120 steps of `samples + 1` stamps.
        let samples = flow_samples(canvas.width, canvas.height) as f64;
        let stamps = self.starts.len() as f64 * 120.0 * (samples + 1.0);
        Ok(canvas.pixels() + SEQUENTIAL_WEIGHT * stamps)
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let mut glow = Glow::new(width, height);
        let scale = (width.min(height) as f64).max(1.0);
        let step = (scale / 200.0).max(0.35);
        let samples = flow_samples(width, height);
        // `start <= v && v < end`, so a NaN position is off the canvas too.
        let on_canvas =
            |x: f64, y: f64| (0.0..width as f64).contains(&x) && (0.0..height as f64).contains(&y);
        for &(mut x, mut y) in &self.starts {
            for _ in 0..120 {
                let angle = fbm(x / scale * 40.0, y / scale * 40.0, seed, 3) * TAU * 2.0;
                let (ox, oy) = (x, y);
                x += angle.m_cos() * step;
                y += angle.m_sin() * step;
                stamp_segment(&mut glow, (ox, oy), (x, y), samples);
                if !on_canvas(x, y) {
                    break;
                }
            }
        }
        glow.into_pixels(palette)
    }
}

/// Stamps 0.15 at `samples + 1` evenly spaced points from `(ox, oy)` to
/// `(x, y)`, skipping points off the canvas and repeats of the pixel stamped
/// last.
fn stamp_segment(glow: &mut Glow, (ox, oy): Point, (x, y): Point, samples: i64) {
    let mut previous = None;
    for i in 0..=samples {
        let fraction = i as f64 / samples as f64;
        let px = (ox + (x - ox) * fraction).floor() as i64;
        let py = (oy + (y - oy) * fraction).floor() as i64;
        if previous != Some((px, py)) && glow.add(px, py, 0.15) {
            previous = Some((px, py));
        }
    }
}

impl BuildScene for Flowfield {
    /// 40 to 80 trail starts, each circling a small radius.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let reach = 0.04 * width.min(height) as f64;
        let (last_x, last_y) = (last_index(width), last_index(height));
        let count = rng.randint(40, 80);
        let starts = (0..count as usize)
            .map(|index| {
                let (x, y) = (rng.uniform(0.0, last_x), rng.uniform(0.0, last_y));
                let (dx, dy) = circle_offset(index, reach, params.phase);
                (x + dx, y + dy)
            })
            .collect();
        Self { starts }
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Comet {
    /// (x, y, angle, speed, brush radius)
    comets: Vec<(f64, f64, f64, f64, f64)>,
}

impl Style for Comet {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, comets);
        let mut work = canvas.pixels();
        for &(_, _, _, speed, radius) in &self.comets {
            // `steps` stamps, each a square of side 2 * reach + 1 (wrapping, not
            // clipped). A step costs its libm calls even when the square is
            // empty (a negative radius), so it counts on its own as well.
            let steps = (speed * 2.0).ceil().max(1.0);
            let side = (2.0 * (radius * 2.0).ceil() + 1.0).max(0.0);
            work += SEQUENTIAL_WEIGHT * steps * (1.0 + side * side);
        }
        Ok(work)
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let mut glow = Glow::new(width, height);
        for &(x0, y0, angle, speed, radius) in &self.comets {
            let steps = ((speed * 2.0).ceil() as i64).max(1);
            for s in 0..steps {
                let t = (s as f64 + 0.5) / steps as f64;
                let px = x0 + angle.m_cos() * speed * t;
                let py = y0 + angle.m_sin() * speed * t;
                let fall = (1.0 - t * 1.6).max(0.0);
                let g = fall.m_powf(3.0) * (0.4 + 0.6 * (1.0 - t));
                stamp_comet(&mut glow, (px, py, g), radius);
            }
        }
        glow.into_pixels(palette)
    }
}

/// Stamps a Gaussian of `radius` around `(px, py)`, scaled by `g`, over a
/// square that wraps around the canvas edges.
fn stamp_comet(glow: &mut Glow, (px, py, g): (f64, f64, f64), radius: f64) {
    let (w, h) = (glow.width as i64, glow.height as i64);
    let reach = (radius * 2.0).ceil() as i64;
    let limit = (radius * 2.0) * (radius * 2.0);
    let (ix, iy) = (px.floor() as i64, py.floor() as i64);
    for ddx in -reach..=reach {
        for ddy in -reach..=reach {
            let dx = (ix + ddx) as f64 - px;
            let dy = (iy + ddy) as f64 - py;
            let d2 = dx * dx + dy * dy;
            if d2 <= limit {
                let (xx, yy) = ((ix + ddx).rem_euclid(w), (iy + ddy).rem_euclid(h));
                *glow.cell(xx as usize, yy as usize) += g * (-2.0 * d2 / (radius * radius)).m_exp();
            }
        }
    }
}

impl BuildScene for Comet {
    /// 3 to 6 comets whose heads circle a point.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let (w, h) = (width as f64, height as f64);
        let reach = 0.12 * width.min(height) as f64;
        let count = rng.randint(3, 6);
        let comets = (0..count as usize)
            .map(|index| {
                let (x, y) = (rng.uniform(0.0, w - 1.0), rng.uniform(0.0, h - 1.0));
                let angle = rng.uniform(0.0, 2.0 * PI);
                let speed = rng.uniform(0.2, 0.6) * w;
                let radius = rng.uniform(0.8, 3.0);
                let (dx, dy) = circle_offset(index, reach, params.phase);
                (x + dx, y + dy, angle, speed, radius)
            })
            .collect();
        Self { comets }
    }
}

/// (x0, y0, x1, y1, control x, control y, brush, alpha, steps). `steps` is a
/// whole number held as a float: `max(8, ceil(length * 2))` outgrows `i64`
/// on sides near 2**64 but is always a float's exact value.
type Stroke = (f64, f64, f64, f64, f64, f64, f64, f64, f64);

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Ink {
    strokes: Vec<Stroke>,
}

impl Style for Ink {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, strokes);
        if self.strokes.iter().any(|s| s.8 < 1.0 || s.8.fract() != 0.0) {
            return Err(SceneError::Range {
                field: "strokes",
                rule: "has a stroke whose steps are not a whole number of at least 1",
            });
        }
        let mut work = canvas.pixels();
        for &(_, _, _, _, _, _, brush, _, steps) in &self.strokes {
            // `steps + 1` stamps; the radius never exceeds max(brush, 0.5), and each
            // stamp's square is clipped to the canvas.
            let stamps = steps + 1.0;
            let side = 2.0 * (brush.max(0.5) * 2.0).ceil() + 1.0;
            let area = side.min(canvas.width as f64) * side.min(canvas.height as f64);
            work += SEQUENTIAL_WEIGHT * stamps * area;
        }
        Ok(work)
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let mut glow = Glow::new(width, height);
        let stamps =
            self.strokes
                .iter()
                .flat_map(|&(x0, y0, x1, y1, cx, cy, brush, alpha, steps)| {
                    // A whole number of at most 2**40 (validated), so the cast is exact.
                    (0..=steps as i64).map(move |i| {
                        let t = i as f64 / steps;
                        let u = 1.0 - t;
                        let px = u * u * x0 + 2.0 * u * t * cx + t * t * x1;
                        let py = u * u * y0 + 2.0 * u * t * cy + t * t * y1;
                        let radius = (brush * (1.0 - t).m_powf(0.7)).max(0.5);
                        (px, py, radius, alpha)
                    })
                });
        glow.stamp_in_bands(stamps, |band, &(px, py, radius, alpha)| {
            stamp_ink(band, (px, py, radius), alpha);
        });
        glow.into_pixels(palette)
    }
}

/// Stamps a Gaussian of `radius` around `(px, py)`, scaled by `alpha * 0.3`,
/// over a square clipped to the canvas, on the rows of `band`.
fn stamp_ink(band: &mut Band<'_>, (px, py, radius): (f64, f64, f64), alpha: f64) {
    let (w, h) = (band.width as i64, band.height as i64);
    let (first, end) = (band.rows.start as i64, band.rows.end as i64);
    let reach = (radius * 2.0).ceil() as i64;
    let limit = (radius * 2.0) * (radius * 2.0);
    let rows = ((py as i64) - reach).max(0)..((py as i64) + reach + 1).min(h);
    for yy in rows.start.max(first)..rows.end.min(end) {
        for xx in ((px as i64) - reach).max(0)..((px as i64) + reach + 1).min(w) {
            let (ex, ey) = (xx as f64 - px, yy as f64 - py);
            let d2 = ex * ex + ey * ey;
            if d2 <= limit {
                *band.cell(xx as usize, yy as usize) +=
                    alpha * (-2.0 * d2 / (radius * radius)).m_exp() * 0.3;
            }
        }
    }
}

impl BuildScene for Ink {
    /// 5 to 9 strokes whose control points circle, so the curves
    /// flex while their ends stay put.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let small = width.min(height) as f64;
        let (last_x, last_y) = (last_index(width), last_index(height));
        let count = rng.randint(5, 9);
        let strokes = (0..count as usize)
            .map(|index| {
                let (x0, y0) = (rng.uniform(0.0, last_x), rng.uniform(0.0, last_y));
                let (x1, y1) = (rng.uniform(0.0, last_x), rng.uniform(0.0, last_y));
                let (cx, cy) = (rng.uniform(0.0, last_x), rng.uniform(0.0, last_y));
                let brush = (small * rng.uniform(0.008, 0.025)).max(0.8);
                let alpha = rng.uniform(0.35, 0.9);
                let (dx, dy) = circle_offset(index, 0.15 * small, params.phase);
                let (cx, cy) = (cx + dx, cy + dy);
                let length = py_hypot(cx - x0, cy - y0) + py_hypot(x1 - cx, y1 - cy);
                let steps = (length * 2.0).ceil().max(8.0);
                (x0, y0, x1, y1, cx, cy, brush, alpha, steps)
            })
            .collect();
        Self { strokes }
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Ember {
    /// (x, y, rise, size, phase, flicker)
    embers: Vec<(f64, f64, f64, f64, f64, f64)>,
}

impl Style for Ember {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, embers);
        let mut work = canvas.pixels();
        for &(_, _, _, size, _, _) in &self.embers {
            // Every row is visited; the columns are clipped to the canvas.
            let columns = (2.0 * (size * 2.0 + 0.01 + 1.0) + 3.0).clamp(0.0, canvas.width as f64);
            work += SEQUENTIAL_WEIGHT * canvas.height as f64 * (1.0 + columns);
        }
        Ok(work)
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let mut glow_sum = vec![0.0; width * height];
        for &(cx, y0, rise, size, phase, base_flicker) in &self.embers {
            let flicker = base_flicker * (0.55 + 0.45 * (phase + 2.0 * phase.m_sin()).m_sin());
            let cy_top = y0 - rise;
            // The horizontal falloff is exactly 0.0 once |dx| >= size * 2 + 0.01.
            let reach = size * 2.0 + 0.01 + 1.0;
            let x_lo = ((cx - reach).floor() as i64).max(0);
            let x_hi = (((cx + reach).ceil() as i64) + 1).min(width as i64);
            for yy in 0..height {
                let dy = yy as f64 - cy_top;
                if dy.abs() > rise * 3.0 {
                    continue;
                }
                let fall = (1.0 - dy.abs() / (rise * 2.5 + 0.01)).max(0.0);
                if fall < 0.02 {
                    continue;
                }
                let glow = (fall * fall) * (0.35 + 0.65 * flicker);
                for xx in x_lo..x_hi {
                    let q = (xx as f64 - cx) / ((size * 2.0) + 0.01);
                    let m = (1.0 - q * q).max(0.0);
                    glow_sum[yy * width + xx as usize] += glow * (m * m);
                }
            }
        }
        glow_pixels(width, height, palette, &glow_sum)
    }
}

impl BuildScene for Ember {
    /// 60 to 110 embers that sway on small circles while their
    /// flicker runs one cycle per loop.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let mut rng = PyRandom::new(params.seed);
        let (w, h) = (width as f64, height as f64);
        let sway = 0.03 * width.min(height) as f64;
        let count = rng.randint(60, 110);
        let embers = (0..count as usize)
            .map(|index| {
                let x = rng.uniform(0.0, w - 1.0);
                let y = rng.uniform(0.0, h - 1.0);
                let rise = rng.uniform(0.15, 0.55) * h;
                let size = rng.uniform(0.6, 2.4);
                let flicker_phase = rng.uniform(0.0, ROUGH_TAU);
                let flicker = rng.uniform(0.5, 1.0);
                let (dx, dy) = circle_offset(index, sway, phase);
                (
                    x + dx,
                    y + dy,
                    rise,
                    size,
                    flicker_phase + loop_angle(phase, 1),
                    flicker,
                )
            })
            .collect();
        Self { embers }
    }
}
