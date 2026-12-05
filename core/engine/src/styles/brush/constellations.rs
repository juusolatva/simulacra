//! Constellations: drifting stars joined by lines.

use crate::math::{Libm, py_hypot};

use super::Glow;
use crate::random::PyRandom;
use crate::raster::shade;
use crate::scenes::{BuildScene, SceneParams};
use crate::styles::{RenderTarget, Style, diagonal, drift_stars, gaussian, last_index, unit};
use crate::validate::{Canvas, SEQUENTIAL_WEIGHT, SceneError, check_index, check_numbers};

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Constellations {
    /// (x, y, radius, brightness)
    stars: Vec<(f64, f64, f64, f64)>,
    /// (first star, second star, distance) for stars joined by a line
    pairs: Vec<(usize, usize, f64)>,
}

/// Where a Gaussian of `GAUSSIAN_ZERO` standard deviations underflows to exactly 0.0.
fn gaussian_zero() -> f64 {
    (2.0_f64 * 746.0).sqrt()
}

impl Style for Constellations {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, stars, pairs);
        let mut work = canvas.per_pixel(self.stars.len() as f64);
        for &(i, j, dist) in &self.pairs {
            check_index("pairs", i, self.stars.len())?;
            check_index("pairs", j, self.stars.len())?;
            // `steps + 1` points along the line.
            work += SEQUENTIAL_WEIGHT * ((dist / 1.2).trunc().max(1.0) + 1.0);
        }
        Ok(work)
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let lines = self.line_buffer(width, height);
        let zero = gaussian_zero();
        shade(width, height, palette, |x, y| {
            let mut v = self.star_light(x as f64, y as f64, zero);
            v += lines.at(x, y);
            unit(1.0 - (-v).m_exp())
        })
    }
}

impl Constellations {
    /// The lines between paired stars, stamped point by point in pair order;
    /// each point fades with its fraction along the line.
    fn line_buffer(&self, width: usize, height: usize) -> Glow {
        let mut lines = Glow::new(width, height);
        for &(i, j, dist) in &self.pairs {
            let ((sx, sy, _, _), (ex, ey, _, _)) = (self.stars[i], self.stars[j]);
            let steps = ((dist / 1.2) as i64).max(1);
            for k in 0..=steps {
                let t = k as f64 / steps as f64;
                let ix = (sx + (ex - sx) * t) as i64;
                let iy = (sy + (ey - sy) * t) as i64;
                if lines.contains(ix, iy) {
                    let frac = k as f64 / steps as f64;
                    let falloff = (-(frac * frac) / 2.0).m_exp();
                    lines.add(ix, iy, falloff * 0.9);
                }
            }
        }
        lines
    }

    /// The stars' light at `(fx, fy)`, added from 0.0 in star order; `zero`
    /// is [`gaussian_zero`].
    #[inline]
    fn star_light(&self, fx: f64, fy: f64, zero: f64) -> f64 {
        let mut v = 0.0;
        for &(sx, sy, radius, brightness) in &self.stars {
            // Beyond this vertical reach the contribution is exactly 0.0.
            if (fy - sy).abs() > radius * zero + 1.0 {
                continue;
            }
            v += gaussian(py_hypot(fx - sx, fy - sy), radius) * brightness;
        }
        v
    }
}

impl BuildScene for Constellations {
    /// 28 to 48 stars, pairs chosen from the starting
    /// positions, then the stars drift and each line is measured where its
    /// stars now are.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let count = rng.randint(28, 48);
        let (last_x, last_y) = (last_index(width), last_index(height));
        let stars: Vec<(f64, f64, f64, f64)> = (0..count)
            .map(|_| {
                (
                    rng.uniform(0.0, last_x),
                    rng.uniform(0.0, last_y),
                    rng.uniform(0.7, 2.2),
                    rng.uniform(0.45, 1.0),
                )
            })
            .collect();
        let max_dist = diagonal(width, height) * 0.32;
        let mut pairs = Vec::new();
        for (i, &(xi, yi, _, _)) in stars.iter().enumerate() {
            for (j, star) in stars.iter().enumerate().skip(i + 1) {
                if py_hypot(star.0 - xi, star.1 - yi) <= max_dist {
                    pairs.push((i, j));
                }
            }
        }
        let stars = drift_stars(stars, 0.025 * width.min(height) as f64, params.phase);
        let pairs = pairs
            .into_iter()
            .map(|(i, j)| {
                (
                    i,
                    j,
                    py_hypot(stars[j].0 - stars[i].0, stars[j].1 - stars[i].1),
                )
            })
            .collect();
        Self { stars, pairs }
    }
}
