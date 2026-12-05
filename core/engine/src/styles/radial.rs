//! Radial styles: rays, petals, rings, spirals and op-art patterns around a
//! centre, each pixel computed independently.

use crate::math::{Libm, py_hypot};
use std::f64::consts::{PI, TAU};

use super::{ROUGH_TAU, RenderTarget, Style, center, circle_offset, gaussian, loop_angle, unit};
use crate::geometry::py_mod;
use crate::noise::fbm_loop;
use crate::random::PyRandom;
use crate::raster::shade;
use crate::scenes::{BuildScene, SceneParams};
use crate::validate::{Canvas, SceneError, check_loop_phase, check_numbers};

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Pinwheel {
    n_arms: i64,
    twist: f64,
    spin: f64,
    phase: f64,
}

impl BuildScene for Pinwheel {
    /// Arm count and twist; the arms spin once per loop.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let n_arms = rng.randint(3, 5);
        let twist = rng.uniform(2.0, 7.0);
        Self {
            n_arms,
            twist,
            spin: loop_angle(params.phase, 1),
            phase: params.phase,
        }
    }
}

impl Style for Pinwheel {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, twist, spin);
        check_loop_phase(self.phase)?;
        Ok(canvas.per_pixel(0.0))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let (half_w, half_h) = (width as f64 / 2.0, height as f64 / 2.0);
        let max_r = (half_w * half_w + half_h * half_h).sqrt() * 1.05;
        let arms = self.n_arms as f64;
        shade(width, height, palette, |x, y| {
            let dx = x as f64 - half_w;
            let dy = y as f64 - half_h;
            let r = (dx * dx + dy * dy).sqrt();
            let theta = if dx != 0.0 || dy != 0.0 {
                dy.m_atan2(dx)
            } else {
                0.0
            };
            let t = unit(r / max_r);
            let arm_phase = theta * arms + t * self.twist + self.spin;
            let d = (py_mod(arm_phase + PI, 2.0 * PI) - PI).abs();
            let w = gaussian(d, 0.35 * (1.0 - t));
            let n = fbm_loop(x as f64 * 0.006, y as f64 * 0.006, seed, 2, self.phase);
            unit((w * (1.0 - 0.35 * t) + n * 0.15) / 1.2)
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Rings {
    /// (radius, phase)
    rings: Vec<(f64, f64)>,
}

impl BuildScene for Rings {
    /// 4 to 9 rings; neighbouring rings turn in opposite directions.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let scale = (params.width.min(params.height) as f64 / 2.0).max(1.0);
        let count = rng.randint(4, 9);
        let rings = (0..count)
            .map(|i| {
                let radius = scale * rng.uniform(0.15, 0.95);
                let turns = if i % 2 == 0 { 1 } else { -1 };
                (
                    radius,
                    rng.uniform(0.0, TAU) + loop_angle(params.phase, turns),
                )
            })
            .collect();
        Self { rings }
    }
}

impl Style for Rings {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, rings);
        Ok(canvas.per_pixel(self.rings.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        shade(width, height, palette, |x, y| {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            let r = (dx.powi(2) + dy.powi(2)).sqrt();
            // The last matching ring wins; no ring leaves the first stop (t = 0).
            let mut t = 0.0;
            for &(radius, phase) in &self.rings {
                if radius * 0.9 < r && r < radius * 1.1 {
                    let angle = dy.m_atan2(dx);
                    t = 0.3 + 0.35 * (1.0 + (angle + phase).m_cos());
                }
            }
            t
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Starburst {
    rays: f64,
    phase: f64,
}

impl BuildScene for Starburst {
    /// The ray count and a turning phase.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let rays = rng.randint(8, 14) as f64;
        let phase = rng.uniform(0.0, TAU) + loop_angle(params.phase, 1);
        Self { rays, phase }
    }
}

impl Style for Starburst {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, rays, phase);
        Ok(canvas.per_pixel(0.0))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let scale = (width.min(height) as f64 / 2.0).max(1.0);
        shade(width, height, palette, |x, y| {
            let (dx, dy) = ((x as f64 - cx) / scale, (y as f64 - cy) / scale);
            let r = py_hypot(dx, dy);
            let theta = dy.m_atan2(dx);
            let ray = (0.5 + 0.5 * (theta * self.rays + self.phase).m_cos()).m_powf(12.0);
            let q = r / 0.18;
            let glow = (-(q * q)).m_exp();
            glow + ray * (-r * 1.3).m_exp() * (1.0 - (-r * 12.0).m_exp())
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Spiral {
    /// (turns, phase, amp, width)
    arms: Vec<(f64, f64, f64, f64)>,
}

impl BuildScene for Spiral {
    /// 2 to 5 arms of (turns, phase, amplitude, width).
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let count = rng.randint(2, 5);
        let arms = (0..count)
            .map(|_| {
                let turns = rng.uniform(1.0, 4.0);
                let phase = rng.uniform(0.0, ROUGH_TAU) + loop_angle(params.phase, 1);
                let amp = rng.uniform(0.4, 1.0);
                (turns, phase, amp, rng.uniform(0.08, 0.35))
            })
            .collect();
        Self { arms }
    }
}

impl Style for Spiral {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, arms);
        Ok(canvas.per_pixel(self.arms.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let max_r = py_hypot(cx, cy).max(1.0);
        shade(width, height, palette, |x, y| {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            let r = (dx * dx + dy * dy).sqrt() / max_r;
            let theta = dy.m_atan2(dx);
            let mut v = 0.0;
            for &(turns, phase, amp, arm_width) in &self.arms {
                let d = py_mod(r * turns * TAU - theta - phase, TAU);
                let dist = (d - PI).abs();
                v += amp * gaussian(dist, arm_width);
            }
            v *= 1.0 - 0.5 * r;
            1.0 - (-1.6 * v).m_exp()
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Petals {
    count: f64,
    length: f64,
    phase: f64,
}

impl BuildScene for Petals {
    /// Petal count and length, and a turning phase.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let count = rng.randint(5, 8) as f64;
        let length = rng.uniform(0.65, 0.95);
        let phase = rng.uniform(0.0, TAU) + loop_angle(params.phase, 1);
        Self {
            count,
            length,
            phase,
        }
    }
}

impl Style for Petals {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, count, length, phase);
        Ok(canvas.per_pixel(0.0))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let scale = (width.min(height) as f64 / 2.0).max(1.0);
        shade(width, height, palette, |x, y| {
            let (dx, dy) = ((x as f64 - cx) / scale, (y as f64 - cy) / scale);
            let r = py_hypot(dx, dy);
            let theta = dy.m_atan2(dx);
            let angular = (0.5 + 0.5 * (self.count * theta + self.phase).m_cos()).m_powf(3.0);
            let q = (r - self.length * 0.52) / (self.length * 0.3);
            let radial = (-(q * q)).m_exp();
            let q = r / 0.16;
            angular * radial + (-(q * q)).m_exp()
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Opart {
    pattern: i64,
    angle: f64,
    freq: f64,
    shift: f64,
    /// (x, y, radius, strength)
    bulges: Vec<(f64, f64, f64, f64)>,
}

impl Style for Opart {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, angle, freq, shift, bulges);
        Ok(canvas.per_pixel(self.bulges.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let scale = (width.min(height) as f64 / 2.0).max(1.0);
        shade(width, height, palette, |x, y| {
            let mut u = (x as f64 - cx) / scale;
            let mut v = (y as f64 - cy) / scale;
            let mut glow = 0.0;
            for &(bx, by, radius, strength) in &self.bulges {
                let q = py_hypot(u - bx, v - by) / radius;
                let f = strength * (-(q * q)).m_exp();
                u = bx + (u - bx) * (1.0 - f);
                v = by + (v - by) * (1.0 - f);
                glow += f;
            }
            let along = u * self.angle.m_cos() + v * self.angle.m_sin();
            let across = v * self.angle.m_cos() - u * self.angle.m_sin();
            let wave = match self.pattern {
                0 => (TAU * self.freq * along + self.shift).m_sin(),
                1 => {
                    (TAU * self.freq * 0.5 * along + self.shift).m_sin()
                        * (TAU * self.freq * 0.5 * across - self.shift).m_sin()
                }
                _ => (TAU * self.freq * py_hypot(u, v) + self.shift).m_sin(),
            };
            let steep = if self.pattern == 1 { 8.0 } else { 5.0 };
            let sharp = 1.0 / (1.0 + ((-steep) * wave).m_exp());
            0.04 + 0.8 * sharp + 0.16 * glow.min(1.0)
        })
    }
}

/// The number of op-art patterns the builder draws from.
const OPART_PATTERNS: i64 = 3;

impl BuildScene for Opart {
    /// One of the stripe, checker and ring patterns, warped by
    /// two or three circling bulges.
    fn build(params: &SceneParams<'_>) -> Self {
        let phase = params.phase;
        let mut rng = PyRandom::new(params.seed);
        let pattern = rng.randrange(OPART_PATTERNS);
        let angle = rng.uniform(0.0, PI);
        let freq = rng.uniform(3.0, 5.0);
        let shift = rng.uniform(0.0, TAU) + loop_angle(phase, 1);
        let count = rng.randint(2, 3);
        let bulges = (0..count as usize)
            .map(|i| {
                let bx = rng.uniform(-0.8, 0.8);
                let by = rng.uniform(-0.8, 0.8);
                let radius = rng.uniform(0.32, 0.6);
                let strength = rng.uniform(0.5, 0.85);
                let (dx, dy) = circle_offset(i, 0.18, phase);
                (bx + dx, by + dy, radius, strength)
            })
            .collect();
        Self {
            pattern,
            angle,
            freq,
            shift,
            bulges,
        }
    }
}
