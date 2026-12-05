//! Contour styles: horizon layers, contour lines, marbling and the Mandelbrot
//! set, each pixel computed independently.

use crate::math::{Libm, py_hypot};
use std::f64::consts::PI;

use super::{RenderTarget, Style, center, circle_offset, loop_angle, small_side, unit};
use crate::geometry::py_mod;
use crate::noise::{contrast, fbm_loop};
use crate::random::PyRandom;
use crate::raster::{shade, shade_rgb};
use crate::scenes::{BuildScene, SceneParams};
use crate::validate::{Canvas, SceneError, check_loop_phase, check_numbers};

/// `mandelbrot`: the builder gives the view (scale, centre) and iteration limit.
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Mandelbrot {
    scale: f64,
    center: (f64, f64),
    iterations: u32,
}

/// The view at phase 0, the point it zooms towards and how deep it zooms.
const MANDELBROT_HOME: (f64, f64) = (-0.6, 0.0);
const MANDELBROT_TARGET: (f64, f64) = (-0.743_643_887_037_151, 0.131_825_904_205_330);
const MANDELBROT_DEPTH: f64 = 7.0;

impl BuildScene for Mandelbrot {
    /// A zoom toward `MANDELBROT_TARGET` and back over a
    /// loop, eased at both ends; phase 0 is the whole set.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let ease = 0.5 - 0.5 * loop_angle(phase, 1).m_cos();
        let closing = (-MANDELBROT_DEPTH * ease).m_exp();
        let (home_x, home_y) = MANDELBROT_HOME;
        let (target_x, target_y) = MANDELBROT_TARGET;
        Self {
            scale: 3.2 / width.min(height) as f64 * closing,
            center: (
                home_x + (target_x - home_x) * (1.0 - closing),
                home_y + (target_y - home_y) * (1.0 - closing),
            ),
            // Truncated; 150 * ease is in [0, 150].
            iterations: 100 + (150.0 * ease) as u32,
        }
    }
}

impl Style for Mandelbrot {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, scale, center);
        Ok(canvas.per_pixel(f64::from(self.iterations)))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let scale = self.scale;
        let (center_x, center_y) = self.center;
        let max_iter = self.iterations;
        let (mid_x, mid_y) = center(width, height);
        shade(width, height, palette, |x, y| {
            let cy = (mid_y - y as f64) * scale + center_y;
            let cx = (x as f64 - mid_x) * scale + center_x;
            let (mut zx, mut zy) = (0.0_f64, 0.0_f64);
            let mut n = 0;
            while zx * zx + zy * zy <= 4.0 && n < max_iter {
                (zx, zy) = (zx * zx - zy * zy + cx, 2.0 * zx * zy + cy);
                n += 1;
            }
            if n == max_iter {
                1.0
            } else {
                (n as f64 / max_iter as f64).sqrt()
            }
        })
    }
}

/// The most layers a `horizon` scene may have; the builder draws 4.
const HORIZON_MAX_LAYERS: usize = 64;

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Horizon {
    /// (ridge height fraction, noise offset, palette position) per layer
    layers: Vec<(f64, f64, f64)>,
    phase: f64,
}

impl BuildScene for Horizon {
    /// Four ridges, far to near, each with its own noise offset.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let layers = [0.35, 0.5, 0.65, 0.8]
            .into_iter()
            .enumerate()
            .map(|(i, fraction)| (fraction, rng.uniform(0.0, 100.0), 0.55 - i as f64 * 0.13))
            .collect();
        Self {
            layers,
            phase: params.phase,
        }
    }
}

impl Style for Horizon {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, layers);
        check_loop_phase(self.phase)?;
        // Each layer holds a row of ridge heights as wide as the canvas.
        if self.layers.len() > HORIZON_MAX_LAYERS {
            return Err(SceneError::Range {
                field: "layers",
                rule: "has more than 64 layers (each needs a canvas-wide row)",
            });
        }
        // One ridge per layer, then every layer per pixel.
        Ok(canvas.per_pixel(2.0 * self.layers.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let h = height as f64;
        let span = (width as f64 - 1.0).max(1.0);
        let ridges: Vec<(Vec<f64>, [u8; 3])> = self
            .layers
            .iter()
            .map(|&(fraction, offset, color)| {
                let ridge = (0..width)
                    .map(|x| {
                        h * (fraction
                            + 0.18
                                * (fbm_loop(x as f64 / span * 40.0, offset, seed, 3, self.phase)
                                    - 0.5))
                    })
                    .collect();
                (ridge, palette.color(color))
            })
            .collect();
        let rows = (height as f64 - 1.0).max(1.0);
        shade_rgb(width, height, |x, y| {
            let mut color = palette.color(0.85 - 0.35 * y as f64 / rows);
            for (ridge, mountain) in &ridges {
                if y as f64 >= ridge[x] {
                    color = *mountain;
                }
            }
            color
        })
    }
}

const CONTOUR_LEVELS: f64 = 14.0;

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Contour {
    phase: f64,
}

impl Style for Contour {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_loop_phase(self.phase)?;
        Ok(canvas.per_pixel(2.0))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let k = 24.0 / width.max(height) as f64;
        let terrain = |x: f64, y: f64| contrast(fbm_loop(x * k, y * k, seed, 5, self.phase), 2.0);
        let half_base = (0.0015 * width.min(height) as f64).max(0.75);
        shade(width, height, palette, |x, y| {
            let (fx, fy) = (x as f64, y as f64);
            let h0 = terrain(fx, fy);
            let hx = terrain((x + 1) as f64, fy);
            let hy = terrain(fx, (y + 1) as f64);
            let s = h0 * CONTOUR_LEVELS;
            let step = py_hypot(hx * CONTOUR_LEVELS - s, hy * CONTOUR_LEVELS - s) + 1e-9;
            let level = s.floor();
            let frac = s - level;
            let nearest = if frac < 0.5 { level } else { level + 1.0 };
            let major = (nearest as i64).rem_euclid(5) == 0;
            let half = half_base * if major { 2.0 } else { 1.0 };
            let line = unit(1.0 - frac.min(1.0 - frac) / step / half);
            let base = unit(level / CONTOUR_LEVELS);
            let ink = if major { 0.95 } else { 0.78 };
            base * (1.0 - line) + ink * line
        })
    }
}

impl BuildScene for Contour {
    /// Only the phase, which the looping terrain noise takes.
    fn build(params: &SceneParams<'_>) -> Self {
        Self {
            phase: params.phase,
        }
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Marbling {
    /// (kind, a, b, c, d, e, f): kind 0 is a drop, kind 1 a comb.
    ops: Vec<(f64, f64, f64, f64, f64, f64, f64)>,
    bands: f64,
    angle: f64,
    slide: f64,
}

/// Stripes per unit of the background.
const MARBLING_BANDS: f64 = 7.0;

impl BuildScene for Marbling {
    /// Eight ink drops, a comb, two more drops and a comb
    /// back, applied in that order; the drops circle and the combs' strength
    /// swings with the loop.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let mut rng = PyRandom::new(params.seed);
        let small = small_side(width, height);
        let (half_x, half_y) = (width as f64 / small, height as f64 / small);
        let mut ops = Vec::with_capacity(12);
        let mut index = 0;
        let mut drops = |rng: &mut PyRandom, ops: &mut Vec<_>, count: usize| {
            for _ in 0..count {
                let (dx, dy) = circle_offset(index, 0.05, phase);
                let x = rng.uniform(-half_x, half_x) + dx;
                let y = rng.uniform(-half_y, half_y) + dy;
                let radius = rng.uniform(0.14, 0.4);
                let ink = rng.uniform(0.0, 1.0);
                ops.push((0.0, x, y, radius, ink, 0.0, 0.0));
                index += 1;
            }
        };
        let comb = |rng: &mut PyRandom, ops: &mut Vec<_>, sign: f64| {
            let angle = rng.uniform(0.0, PI);
            let spacing = rng.uniform(0.2, 0.4);
            let offset = rng.uniform(0.0, spacing);
            let strength = sign * rng.uniform(0.6, 1.0) * loop_angle(phase, 1).m_cos();
            ops.push((1.0, angle, spacing, offset, strength, 0.0, 0.0));
        };
        drops(&mut rng, &mut ops, 8);
        comb(&mut rng, &mut ops, 1.0);
        drops(&mut rng, &mut ops, 2);
        comb(&mut rng, &mut ops, -1.0);
        Self {
            ops,
            bands: MARBLING_BANDS,
            angle: rng.uniform(0.0, PI),
            slide: 5.0 * py_mod(phase, 1.0),
        }
    }
}

impl Marbling {
    /// Undo the ops from last to first; `Some(ink)` when the point lies inside a drop.
    fn trace(&self, mut u: f64, mut v: f64) -> (f64, f64, Option<f64>) {
        for &(kind, a, b, c, d, _, _) in self.ops.iter().rev() {
            if kind < 0.5 {
                let (du, dv) = (u - a, v - b);
                let dist2 = du * du + dv * dv;
                if dist2 < c * c {
                    return (u, v, Some(d));
                }
                let keep = (1.0 - c * c / dist2).sqrt();
                u = a + du * keep;
                v = b + dv * keep;
            } else {
                let w = u * -a.m_sin() + v * a.m_cos() - c;
                let near = (w - b * (w / b + 0.5).floor()).abs();
                let shift = d * (-near / (0.25 * b)).m_exp();
                u -= shift * a.m_cos();
                v -= shift * a.m_sin();
            }
        }
        (u, v, None)
    }
}

impl Style for Marbling {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, ops, bands, angle, slide);
        Ok(canvas.per_pixel(self.ops.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let scale = (width.min(height) as f64 / 2.0).max(1.0);
        shade(width, height, palette, |x, y| {
            let (u, v, ink) = self.trace((x as f64 - cx) / scale, (y as f64 - cy) / scale);
            if let Some(ink) = ink {
                return ink;
            }
            let band = ((v * self.angle.m_cos() - u * self.angle.m_sin()) * self.bands + self.slide)
                .floor() as i64;
            // (2 * band) mod 5 without overflowing for a band near the i64 limits.
            0.1 + 0.8 * ((band.rem_euclid(5) * 2).rem_euclid(5) as f64) / 4.0
        })
    }
}
