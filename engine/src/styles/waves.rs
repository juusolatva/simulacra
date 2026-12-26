//! Wave styles: summed waves, interference, standing modes and optical
//! patterns, each pixel computed independently.

use crate::math::{Libm, py_hypot};
use std::f64::consts::{PI, TAU};

use super::{ROUGH_TAU, RenderTarget, Style, center, circle_offset, gaussian, loop_angle, unit};
use crate::geometry::py_mod;
use crate::noise::fbm;
use crate::random::PyRandom;
use crate::raster::shade;
use crate::scenes::{BuildScene, SceneParams};
use crate::validate::{Canvas, SceneError, check_numbers};

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Waves {
    layers: Vec<(f64, f64, f64)>,
}

impl BuildScene for Waves {
    /// Four layers of (amplitude, frequency, phase), the phases
    /// drawn from `random.Random(seed)` and turned by the animation phase.
    fn build(params: &SceneParams<'_>) -> Self {
        let phase = params.phase;
        let mut rng = PyRandom::new(params.seed);
        let layers = vec![
            (
                30.0,
                2.0,
                rng.uniform(0.0, ROUGH_TAU) + loop_angle(phase, 1),
            ),
            (
                18.0,
                3.5,
                rng.uniform(0.0, ROUGH_TAU) + loop_angle(phase, -1),
            ),
            (
                12.0,
                5.0,
                rng.uniform(0.0, ROUGH_TAU) + loop_angle(phase, 2),
            ),
            (
                7.0,
                7.0,
                rng.uniform(0.0, ROUGH_TAU) + loop_angle(phase, -2),
            ),
        ];
        Self { layers }
    }
}

impl Style for Waves {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, layers);
        Ok(canvas.per_pixel(self.layers.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let size = width.max(height) as f64;
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let n = fbm(x * 0.015, y * 0.015, seed, 3);
            let mut v = 0.1 + n * 0.5;
            for &(amp, freq, phase) in &self.layers {
                let angle = (x + y * 0.9) * freq * TAU / size + phase;
                v += amp / 67.0 * angle.m_sin() * (0.3 + n);
            }
            unit(v * 1.4)
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Plasma {
    layers: Vec<(f64, f64, f64, f64)>,
}

impl BuildScene for Plasma {
    /// Four plane waves in random directions, well below Nyquist.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let size = params.width.max(params.height) as f64;
        // (amplitude, cycles across the canvas, turns per loop)
        let layers = [
            (1.0, 1.5, 1),
            (0.8, 2.5, -1),
            (0.6, 4.0, 2),
            (0.45, 6.5, -1),
        ]
        .into_iter()
        .map(|(amp, cycles, turns)| {
            let direction = rng.uniform(0.0, TAU);
            let k = cycles * TAU / size;
            let phase = rng.uniform(0.0, ROUGH_TAU) + loop_angle(params.phase, turns);
            (amp, k * direction.m_cos(), k * direction.m_sin(), phase)
        })
        .collect();
        Self { layers }
    }
}

impl Style for Plasma {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, layers);
        Ok(canvas.per_pixel(self.layers.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let mut v = 0.0;
            let n = fbm(x * 0.01, y * 0.01, seed, 4);
            for &(amp, kx, ky, phase) in &self.layers {
                v += amp * (x * kx + y * ky + phase).m_sin();
            }
            0.5 + 0.5 * (v * 1.5 + n * 3.0).m_sin()
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Interference {
    layers: Vec<(f64, f64, f64, f64)>,
}

impl BuildScene for Interference {
    /// Three plane waves, each in a random direction.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let size = params.width.max(params.height) as f64;
        let layers = [1, -1, 2]
            .into_iter()
            .map(|turns| {
                let direction = rng.uniform(0.0, PI);
                // Spatial frequency in cycles across the canvas, far below Nyquist.
                let k = rng.uniform(4.0, 18.0) * TAU / size;
                let phase = rng.uniform(0.0, ROUGH_TAU) + loop_angle(params.phase, turns);
                let amp = rng.uniform(1.0, 4.0);
                (phase, k * direction.m_cos(), k * direction.m_sin(), amp)
            })
            .collect();
        Self { layers }
    }
}

impl Style for Interference {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, layers);
        Ok(canvas.per_pixel(self.layers.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let mut v = 0.0;
            for &(phase, kx, ky, amp) in &self.layers {
                v += (x * kx + y * ky + phase).m_sin() * amp;
            }
            let n = fbm(x * 0.006, y * 0.006, seed, 2);
            v += n * 2.0;
            (v * 0.35).m_sin() * 0.5 + 0.5 + (n - 0.5) * 0.3
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Kaleidoscope {
    folds: i64,
    phase: f64,
}

impl BuildScene for Kaleidoscope {
    /// The fold count and a turning phase.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let folds = rng.randint(4, 8);
        let phase = rng.uniform(0.0, TAU) + loop_angle(params.phase, 1);
        Self { folds, phase }
    }
}

impl Style for Kaleidoscope {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, phase);
        Ok(canvas.per_pixel(0.0))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let scale = (width.min(height) as f64 / 2.0).max(1.0);
        let folds = self.folds as f64;
        let sector = TAU / folds;
        shade(width, height, palette, |x, y| {
            let dx = (x as f64 - cx) / scale;
            let dy = (y as f64 - cy) / scale;
            let r = py_hypot(dx, dy);
            let angle = (py_mod(dy.m_atan2(dx) + sector / 2.0, sector) - sector / 2.0).abs();
            let (u, v) = (r * angle.m_cos(), r * angle.m_sin());
            let n = fbm(u * 32.0, v * 32.0, seed, 3);
            let t = 0.5 + 0.5 * (r * 18.0 + angle * folds * 2.0 + n * 4.0 + self.phase).m_sin();
            t * (-0.35 * r * r).m_exp()
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Cymatics {
    circular: bool,
    /// (n, m, weight, phase_a, phase_b)
    modes: Vec<(f64, f64, f64, f64, f64)>,
}

impl Style for Cymatics {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, modes);
        Ok(canvas.per_pixel(self.modes.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let scale = (width.min(height) as f64 / 2.0).max(1.0);
        shade(width, height, palette, |x, y| {
            let u = (x as f64 - cx) / scale;
            let v = (y as f64 - cy) / scale;
            let mut w = 0.0;
            if self.circular {
                let r = py_hypot(u, v);
                let theta = v.m_atan2(u);
                for &(n, m, weight, phase_a, phase_b) in &self.modes {
                    let radial = (n * PI * r + phase_a).m_cos() / (1.0 + 0.4 * n * r).sqrt();
                    w += weight * radial * (m * theta + phase_b).m_cos();
                }
            } else {
                for &(n, m, weight, phase_a, phase_b) in &self.modes {
                    let a = (n * PI * u + phase_a).m_cos() * (m * PI * v + phase_b).m_cos();
                    let b = (m * PI * u + phase_b).m_cos() * (n * PI * v + phase_a).m_cos();
                    w += weight * (a - b);
                }
            }
            1.0 / (1.0 + (-3.2 * w).m_exp())
        })
    }
}

impl BuildScene for Cymatics {
    /// A circular or square plate and three modes, each with
    /// two phases turning at different rates.
    fn build(params: &SceneParams<'_>) -> Self {
        let phase = params.phase;
        let mut rng = PyRandom::new(params.seed);
        let circular = rng.random() < 0.5;
        let modes = (0..3)
            .map(|i| {
                let n = rng.randint(2, 5) as f64;
                let mut m = rng.randint(1, 6) as f64;
                if !circular && n == m {
                    m = n + 1.0;
                }
                let weight = rng.uniform(0.45, 0.75);
                let turns_a = if i % 2 == 0 { 1 } else { -1 };
                let phase_a = rng.uniform(0.0, TAU) + loop_angle(phase, turns_a);
                let turns_b = if i == 1 { -2 } else { 1 };
                let phase_b = rng.uniform(0.0, TAU) + loop_angle(phase, turns_b);
                (n, m, weight, phase_a, phase_b)
            })
            .collect();
        Self { circular, modes }
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Optics {
    /// (kx, ky, wave_phase)
    waves: Vec<(f64, f64, f64)>,
    /// (fkx, fky, ffreq, fphase)
    film: (f64, f64, f64, f64),
    blades: f64,
    spin: f64,
    /// (fx, fy, radius, amp)
    flares: Vec<(f64, f64, f64, f64)>,
}

impl Style for Optics {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, waves, film, blades, spin, flares);
        Ok(canvas.per_pixel(self.waves.len() as f64 + self.flares.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let scale = (width.min(height) as f64 / 2.0).max(1.0);
        let (fkx, fky, ffreq, fphase) = self.film;
        shade(width, height, palette, |x, y| {
            let u = (x as f64 - cx) / scale;
            let v = (y as f64 - cy) / scale;
            let mut caustic = 0.0;
            for &(kx, ky, wave_phase) in &self.waves {
                let ridge = 1.0 - (u * kx + v * ky + wave_phase).m_sin().abs();
                caustic += ridge * ridge * ridge;
            }
            caustic *= 0.25;
            let film = 0.5 + 0.5 * ((u * fkx + v * fky + caustic * ffreq) * TAU + fphase).m_cos();
            let mut diffraction = 0.0;
            for &(fx, fy, radius, amp) in &self.flares {
                let dx = u - fx;
                let dy = v - fy;
                let d = py_hypot(dx, dy);
                let spike = 0.5 + 0.5 * (self.blades * dy.m_atan2(dx) + self.spin).m_cos();
                let spike2 = spike * spike;
                let airy = 0.5 + 0.5 * (d * 26.0 - fphase).m_cos();
                let core = gaussian(d, radius * 0.28);
                let halo = gaussian(d, radius) * (0.65 * (spike2 * spike2) + 0.35 * airy);
                diffraction += amp * (core + halo);
            }
            let energy = 0.85 * caustic + 0.32 * film * (0.25 + caustic) + 0.65 * diffraction;
            1.0 - (-1.5 * energy).m_exp()
        })
    }
}

impl BuildScene for Optics {
    /// Four caustic waves, a thin film, an aperture's blades
    /// and three circling flares.
    fn build(params: &SceneParams<'_>) -> Self {
        let phase = params.phase;
        let mut rng = PyRandom::new(params.seed);
        let waves = (0..4_i32)
            .map(|i| {
                let angle = f64::from(i) * (PI / 4.0) + rng.uniform(-0.25, 0.25);
                let freq = rng.uniform(2.2, 3.8) * PI;
                let turns = if i % 2 == 0 { 1 } else { -1 };
                let wave_phase = rng.uniform(0.0, TAU) + loop_angle(phase, turns);
                (freq * angle.m_cos(), freq * angle.m_sin(), wave_phase)
            })
            .collect();
        let film = (
            rng.uniform(-2.4, 2.4),
            rng.uniform(-2.4, 2.4),
            rng.uniform(2.6, 4.2),
            rng.uniform(0.0, TAU) + loop_angle(phase, 1),
        );
        let blades = *rng.choice(&[4.0, 6.0, 8.0]);
        let spin = rng.uniform(0.0, TAU) + loop_angle(phase, -1);
        let flares = (0..3)
            .map(|i| {
                let fx = rng.uniform(-0.55, 0.55);
                let fy = rng.uniform(-0.55, 0.55);
                let (dx, dy) = circle_offset(i, 0.14, phase);
                (
                    fx + dx,
                    fy + dy,
                    rng.uniform(0.22, 0.36),
                    rng.uniform(0.55, 0.85),
                )
            })
            .collect();
        Self {
            waves,
            film,
            blades,
            spin,
            flares,
        }
    }
}
