//! Cell styles: blobs, blooms, gems, Voronoi cells and crystals, each pixel
//! computed independently.

use crate::math::{Libm, py_hypot};
use std::f64::consts::PI;

use rayon::prelude::*;

use super::{
    ROUGH_TAU, RenderTarget, Style, circle_offset, gaussian, loop_angle, small_side, unit,
};
use crate::geometry::py_sum;
use crate::noise::{contrast, fbm_loop};
use crate::random::PyRandom;
use crate::raster::shade;
use crate::scenes::{BuildScene, SceneParams};
use crate::validate::{Canvas, SceneError, check_loop_phase, check_numbers};

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Blobs {
    phase: f64,
}

impl BuildScene for Blobs {
    /// The noise only needs the phase.
    fn build(params: &SceneParams<'_>) -> Self {
        Self {
            phase: params.phase,
        }
    }
}

impl Style for Blobs {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_loop_phase(self.phase)?;
        Ok(canvas.per_pixel(0.0))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let k = 40.0 / width.max(height) as f64;
        shade(width, height, palette, |x, y| {
            contrast(
                fbm_loop(x as f64 * k, y as f64 * k, seed, 5, self.phase),
                2.2,
            )
        })
    }
}

/// Draws a disc on a `(width, height)` canvas: its centre from 0 to
/// `width - 1.0` across and from 0 to `height - 1.0` down, then its radius
/// as `scale` times a draw from `lo` to `hi`, in that order.
fn draw_disc(
    rng: &mut PyRandom,
    (width, height): (usize, usize),
    scale: f64,
    (lo, hi): (f64, f64),
) -> (f64, f64, f64) {
    let x = rng.uniform(0.0, width as f64 - 1.0);
    let y = rng.uniform(0.0, height as f64 - 1.0);
    (x, y, scale * rng.uniform(lo, hi))
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Bloom {
    /// (x, y, radius, amp)
    blooms: Vec<(f64, f64, f64, f64)>,
    phase: f64,
}

impl BuildScene for Bloom {
    /// 4 to 9 glows, each circling its home position.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let mut rng = PyRandom::new(params.seed);
        let scale = small_side(width, height);
        let count = rng.randint(4, 9);
        let blooms = (0..count as usize)
            .map(|i| {
                let (bx, by, br) = draw_disc(&mut rng, (width, height), scale, (0.08, 0.27));
                let amp = rng.uniform(0.4, 1.0);
                let (dx, dy) = circle_offset(i, scale * 0.05, phase);
                (bx + dx, by + dy, br, amp)
            })
            .collect();
        Self { blooms, phase }
    }
}

impl Style for Bloom {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, blooms);
        check_loop_phase(self.phase)?;
        Ok(canvas.per_pixel(self.blooms.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let mut v = 0.0;
            let n = fbm_loop(x * 0.006, y * 0.006, seed, 3, self.phase);
            for &(bx, by, br, amp) in &self.blooms {
                v += gaussian(py_hypot(x - bx, y - by), br) * amp;
            }
            v *= 0.4 + 1.2 * n;
            1.0 - (-1.4 * v).m_exp()
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Gems {
    /// (cx, cy, radius, rotation)
    gems: Vec<(f64, f64, f64, f64)>,
}

impl BuildScene for Gems {
    /// Three gems whose facets turn.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let small = small_side(width, height);
        let gems = (0..3)
            .map(|_| {
                let (cx, cy, cr) = draw_disc(&mut rng, (width, height), small, (0.1, 0.25));
                let rotation = rng.uniform(0.0, ROUGH_TAU) + loop_angle(params.phase, 1);
                (cx, cy, cr, rotation)
            })
            .collect();
        Self { gems }
    }
}

impl Style for Gems {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, gems);
        Ok(canvas.per_pixel(self.gems.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            // The last gem covering the pixel wins; none leaves the first stop (t = 0).
            let mut t = 0.0;
            for &(cx, cy, cr, rot) in &self.gems {
                let (dx, dy) = (x - cx, y - cy);
                let d2 = dx * dx + dy * dy;
                if d2 < cr * cr {
                    let depth = d2.sqrt() / cr;
                    let local = ((rot + depth * 3.0).m_cos() + 1.0) / 2.0;
                    t = unit((1.0 - depth) * local);
                }
            }
            t
        })
    }
}

/// Whether `(d, color)` sorts before `nearest`: a smaller distance, or the
/// same distance and a smaller brightness. A NaN distance is never nearer.
#[inline]
fn nearer((d, color): (f64, f64), nearest: (f64, f64)) -> bool {
    d < nearest.0 || (d == nearest.0 && color < nearest.1)
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Voronoi {
    /// (x, y, brightness)
    sites: Vec<(f64, f64, f64)>,
}

impl BuildScene for Voronoi {
    /// 10 to 16 sites, all drawn first, then each set
    /// circling its home position.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let count = rng.randint(10, 16);
        let sites: Vec<(f64, f64, f64)> = (0..count)
            .map(|_| {
                let x = rng.uniform(0.0, width as f64 - 1.0);
                let y = rng.uniform(0.0, height as f64 - 1.0);
                (x, y, rng.uniform(0.1, 0.7))
            })
            .collect();
        let reach = small_side(width, height) * 0.06;
        let sites = sites
            .into_iter()
            .enumerate()
            .map(|(i, (x, y, color))| {
                let (dx, dy) = circle_offset(i, reach, params.phase);
                (x + dx, y + dy, color)
            })
            .collect();
        Self { sites }
    }
}

impl Style for Voronoi {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, sites);
        Ok(canvas.per_pixel(self.sites.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let scale = (width.min(height) as f64).max(1.0);
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            // The nearest point by (distance, brightness), ties broken by
            // brightness, and the second-smallest distance.
            let mut nearest = (f64::INFINITY, f64::INFINITY);
            let mut second = f64::INFINITY;
            for &(sx, sy, color) in &self.sites {
                let d = py_hypot(x - sx, y - sy);
                if nearer((d, color), nearest) {
                    second = nearest.0;
                    nearest = (d, color);
                } else if d < second {
                    second = d;
                }
            }
            let gap = second - nearest.0;
            let edge = (-gap / (scale * 0.012).max(0.5)).m_exp();
            nearest.1 * (-nearest.0 / (scale * 0.3)).m_exp() + edge * 0.5
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Crystal {
    light: (f64, f64, f64),
    half: (f64, f64, f64),
    phase: f64,
}

impl BuildScene for Crystal {
    /// The fixed light and its Blinn-Phong half vector.
    fn build(params: &SceneParams<'_>) -> Self {
        let (lx, ly, lz) = (0.45_f64, -0.55_f64, 0.70_f64);
        // A compensated sum of the squares.
        let ln = py_sum([lx * lx, ly * ly, lz * lz]).sqrt();
        let light = (lx / ln, ly / ln, lz / ln);
        let (hx, hy, hz) = (light.0, light.1, light.2 + 1.0); // half vector, viewer at +z
        let hn = (hx * hx + hy * hy + hz * hz).sqrt();
        Self {
            light,
            half: (hx / hn, hy / hn, hz / hn),
            phase: params.phase,
        }
    }
}

impl Style for Crystal {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, light, half);
        check_loop_phase(self.phase)?;
        Ok(canvas.per_pixel(1.0))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let k = 28.0 / width.max(height) as f64;
        let relief = 14.0 / k;
        let tilt_step = PI / 10.0;
        let az_step = PI / 4.0;
        let (light, half) = (self.light, self.half);

        // Height field first: every pixel's gradient reads its neighbours.
        let field: Vec<f64> = (0..width * height)
            .into_par_iter()
            .map(|i| {
                fbm_loop(
                    (i % width) as f64 * k,
                    (i / width) as f64 * k,
                    seed,
                    3,
                    self.phase,
                )
            })
            .collect();
        let at = |x: usize, y: usize| field[y * width + x];

        shade(width, height, palette, |x, y| {
            let (ym, yp) = (y.saturating_sub(1), (y + 1).min(height - 1));
            let (xm, xp) = (x.saturating_sub(1), (x + 1).min(width - 1));
            let gx = if xp != xm {
                (at(xp, y) - at(xm, y)) / (xp - xm) as f64
            } else {
                0.0
            };
            let gy = if yp != ym {
                (at(x, yp) - at(x, ym)) / (yp - ym) as f64
            } else {
                0.0
            };
            // Rounded half to even.
            let tilt =
                ((py_hypot(gx, gy) * relief).m_atan() / tilt_step).round_ties_even() * tilt_step;
            let azimuth = (gy.m_atan2(gx) / az_step).round_ties_even() * az_step;
            let n = (
                -tilt.m_sin() * azimuth.m_cos(),
                -tilt.m_sin() * azimuth.m_sin(),
                tilt.m_cos(),
            );
            let diffuse = (n.0 * light.0 + n.1 * light.1 + n.2 * light.2).max(0.0);
            let spec = (n.0 * half.0 + n.1 * half.1 + n.2 * half.2)
                .max(0.0)
                .m_powf(24.0);
            0.75 * diffuse * (0.5 + at(x, y)) + 0.5 * spec - 0.2
        })
    }
}
