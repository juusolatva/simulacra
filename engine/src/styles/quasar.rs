//! `quasar`: accretion disk, lensing ring and Doppler-beamed jets.

use crate::math::{Libm, py_hypot};
use std::f64::consts::PI;

use super::RenderTarget;
use super::{Style, center, loop_angle};
use crate::noise::{fbm, fbm_loop, polar_noise, polar_noise_point};
use crate::random::PyRandom;
use crate::raster::shade;
use crate::scenes::{BuildScene, SceneParams};
use crate::validate::{Canvas, SceneError, check_loop_phase, check_numbers};

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Quasar {
    pub center: (f64, f64),
    pub beta: f64,
    pub r_shadow: f64,
    pub r_outer: f64,
    pub jet_axis: (f64, f64),
    pub jet_half_angle: f64,
    pub jet_len: f64,
    /// (orbit radius, turbulence seed) per accretion ring.
    pub orbits: Vec<(f64, u32)>,
    /// Loop phase of the rings' turbulence (looping noise).
    pub phase: f64,
}

impl Quasar {
    /// Bipolar cone emission along the visible axis, fading toward the tips,
    /// at `along` the axis and `perpendicular` to it.
    fn jet_glow(&self, along: f64, perpendicular: f64) -> f64 {
        let (length, opening) = (self.jet_len, self.jet_half_angle);
        let (shadow, beta) = (self.r_shadow, self.beta);
        let distance = along.abs();
        if distance <= shadow || distance >= length {
            return 0.0;
        }
        let cone_width = (opening * (distance - shadow)).max(0.75);
        let q = perpendicular / cone_width;
        let cross_section = (-0.5 * (q * q)).m_exp();
        let launch = ((distance - shadow) / (shadow * 0.5).max(1.0)).min(1.0);
        let beaming = 0.35 + 0.65 * (if along > 0.0 { beta } else { 1.0 - beta });
        3.0 * cross_section * launch * (-2.0 * distance / length).m_exp() * beaming
    }

    fn value(&self, x: usize, y: usize, seed: u32) -> f64 {
        let dx = x as f64 - self.center.0;
        let dy = y as f64 - self.center.1;
        let (r_shadow, r_outer) = (self.r_shadow, self.r_outer);
        let r = py_hypot(dx, dy);
        let theta = dy.m_atan2(dx);
        let mut v = 0.0;
        // gravitational lensing glow ring around the shadow
        let lens_r = r_shadow * 2.4;
        let lens_wob = 0.7 + 0.6 * polar_noise(r * 0.35, theta, seed, 2.0, 2);
        let lens_w = ((r_shadow * 0.9).max(1.0) * lens_wob).max(0.4);
        let d = r - lens_r;
        v += (-(d * d) / (2.0 * lens_w * lens_w)).m_exp() * 2.2;
        // black hole shadow with a hot inner edge
        if r < r_shadow {
            let q = (r - r_shadow) / (r_shadow * 0.15).max(1.0);
            v += (-(q * q) / 2.0).m_exp() * 2.5;
        }
        // relativistic accretion disk: glowing orbit rings, hotter toward the hole
        let doppler = 0.35 + 0.65 * (0.5 - 0.5 * theta.m_cos());
        let disk_t = (r - r_shadow) / (r_outer - r_shadow).max(1.0);
        let disk_level = 1.0 - 0.45 * (r / r_outer.max(1.0));
        let (ring_x, ring_y) = polar_noise_point(r * 0.5, theta, 3.0);
        for &(ro, orbit_seed) in &self.orbits {
            let w = ((ro - r_shadow * 1.2) * 0.06).max(0.4);
            let wob = 0.35 + 0.65 * fbm_loop(ring_x, ring_y, orbit_seed, 3, self.phase);
            let d = r - (ro + w * (wob - 0.5));
            let g = (-(d * d) / (2.0 * w * w)).m_exp() * doppler * disk_level;
            v += g * (1.5 - 0.6 * disk_t);
        }
        // relativistic jets along the spin axis, with cone and Doppler beaming
        let (ux, uy) = self.jet_axis;
        let along = dx * ux + dy * uy;
        let perp = -dx * uy + dy * ux;
        v += self.jet_glow(along, perp);
        // faint starfield backdrop
        let n = fbm(x as f64 * 0.004, y as f64 * 0.004, seed, 2);
        v += (n - 0.5).max(0.0) * 0.6;
        1.0 - (-0.75 * v).m_exp()
    }
}

impl Style for Quasar {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(
            self,
            center,
            beta,
            r_shadow,
            r_outer,
            jet_axis,
            jet_half_angle,
            jet_len,
            orbits
        );
        check_loop_phase(self.phase)?;
        Ok(canvas.per_pixel(self.orbits.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        shade(width, height, palette, |x, y| self.value(x, y, seed))
    }
}

/// `seed + trunc(ro * 10.0)`, reduced to 32 bits like [`seed32`](crate::seed32). `ro * 10.0` can
/// exceed `i64` at huge sizes, so the truncated value is reduced modulo 2**32
/// first (float `%` is exact), which leaves the low 32 bits of the sum
/// unchanged.
fn orbit_seed(seed: i64, ro: f64) -> u32 {
    let offset = ((ro * 10.0).trunc() % 4_294_967_296.0) as i64;
    seed.wrapping_add(offset) as u32
}

impl BuildScene for Quasar {
    /// The jets sweep once per loop and their beaming
    /// swings; orbit radii are sorted and each gets its turbulence seed, and
    /// the turbulence evolves with the `phase`.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let small = width.min(height) as f64;
        let mut rng = PyRandom::new(params.seed);
        let beta = rng.uniform(0.55, 0.9) + 0.08 * loop_angle(phase, 1).m_sin();
        let spin = rng.uniform(0.0, 2.0 * PI) + loop_angle(phase, 1);
        let r_shadow = (small * rng.uniform(0.05, 0.11)).max(1.5);
        let r_outer = small * rng.uniform(1.4, 3.2);
        let jet_half_angle = rng.uniform(0.15, 0.3);
        let jet_len = rng.uniform(small * 1.0, small * 2.2);
        let count = rng.randint(5, 8);
        let mut orbits: Vec<f64> = (0..count)
            .map(|_| rng.uniform(r_shadow * 1.25, r_outer))
            .collect();
        orbits.sort_by(f64::total_cmp);
        Self {
            center: center(width, height),
            beta,
            r_shadow,
            r_outer,
            jet_axis: (spin.m_cos(), spin.m_sin()),
            jet_half_angle,
            jet_len,
            orbits: orbits
                .into_iter()
                .map(|ro| (ro, orbit_seed(params.seed, ro)))
                .collect(),
            phase,
        }
    }
}
