//! Deep-sky styles: galaxies, nebulae, orbits, star fields and aurora, each
//! pixel computed independently.

use crate::math::{Libm, py_hypot};
use std::f64::consts::{PI, TAU};

use super::{
    ROUGH_TAU, RenderTarget, Style, center, circle_offset, diagonal, drift_stars, gaussian,
    golden_start, loop_angle, small_side, unit,
};
use crate::geometry::py_mod;
use crate::noise::{contrast, fbm, fbm_loop};
use crate::random::PyRandom;
use crate::raster::{shade, shade_rgb};
use crate::scenes::{BuildScene, SceneParams};
use crate::validate::{Canvas, SceneError, check_index, check_loop_phase, check_numbers};

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Galaxy {
    bulge_r: f64,
    bulge_amp: f64,
    /// (r0, width, phase, pitch, amp)
    arms: Vec<(f64, f64, f64, f64, f64)>,
}

impl BuildScene for Galaxy {
    /// A bulge and two or three log-spiral arms that turn.
    fn build(params: &SceneParams<'_>) -> Self {
        let mut rng = PyRandom::new(params.seed);
        let (cx, cy) = center(params.width, params.height);
        let max_r = py_hypot(cx, cy).max(1.0);
        let bulge_r = max_r * rng.uniform(0.10, 0.26);
        let bulge_amp = rng.uniform(0.9, 1.5);
        let count = rng.randint(2, 3);
        let arms = (0..count)
            .map(|_| {
                let r0 = max_r * rng.uniform(0.015, 0.05);
                let arm_width = rng.uniform(0.08, 0.18);
                let arm_phase = rng.uniform(0.0, ROUGH_TAU) + loop_angle(params.phase, 1);
                let pitch = rng.uniform(1.5, 3.5);
                let amp = rng.uniform(0.5, 1.0);
                (r0, arm_width, arm_phase, pitch, amp)
            })
            .collect();
        Self {
            bulge_r,
            bulge_amp,
            arms,
        }
    }
}

impl Style for Galaxy {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, bulge_r, bulge_amp, arms);
        Ok(canvas.per_pixel(self.arms.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let (cx, cy) = center(width, height);
        let max_r = py_hypot(cx, cy).max(1.0);
        shade(width, height, palette, |x, y| {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            let theta = dy.m_atan2(dx);
            let n = fbm(x as f64 * 0.0035, y as f64 * 0.0035, seed, 2);
            let q = r / self.bulge_r;
            let mut v = (-0.5 * (q * q)).m_exp() * self.bulge_amp * (0.8 + 0.4 * n);
            for &(r0, arm_width, phase, pitch, amp) in &self.arms {
                let arm_theta = phase + (r / r0).m_ln_1p() * pitch;
                let d = (py_mod(arm_theta - theta + PI, TAU) - PI).abs();
                let q = d / arm_width;
                v += (-0.5 * (q * q) - r / max_r).m_exp() * amp;
            }
            (1.0 - (-v).m_exp()) * 0.95
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Nebula {
    /// (x, y, radius, amp)
    clouds: Vec<(f64, f64, f64, f64)>,
    /// (x, y, radius)
    stars: Vec<(f64, f64, f64)>,
    phase: f64,
}

impl BuildScene for Nebula {
    /// 3 to 6 drifting clouds and 40 fixed stars.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let mut rng = PyRandom::new(params.seed);
        let (w, h) = (width as f64, height as f64);
        let diag = diagonal(width, height);
        let count = rng.randint(3, 6);
        let clouds = (0..count as usize)
            .map(|i| {
                let ccx = rng.uniform(w * 0.1, w * 0.9);
                let ccy = rng.uniform(h * 0.1, h * 0.9);
                let cr = rng.uniform(0.08, 0.25) * diag;
                let amp = rng.uniform(0.5, 1.5);
                let (dx, dy) = circle_offset(i, diag * 0.03, phase);
                (ccx + dx, ccy + dy, cr, amp)
            })
            .collect();
        let stars = (0..40)
            .map(|_| {
                let x = rng.uniform(0.0, w - 1.0);
                let y = rng.uniform(0.0, h - 1.0);
                (x, y, rng.uniform(0.5, 2.0))
            })
            .collect();
        Self {
            clouds,
            stars,
            phase,
        }
    }
}

impl Style for Nebula {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, clouds, stars);
        check_loop_phase(self.phase)?;
        Ok(canvas.per_pixel(self.clouds.len() as f64 + self.stars.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let noise_k = 24.0 / width.max(height) as f64;
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let mut v = 0.0;
            for &(ccx, ccy, cr, amp) in &self.clouds {
                let d2 = (x - ccx) * (x - ccx) + (y - ccy) * (y - ccy);
                v += (-d2 / (2.0 * (cr * cr))).m_exp() * amp;
            }
            let n = fbm_loop(x * noise_k, y * noise_k, seed, 4, self.phase);
            v *= (0.2 + 1.6 * (contrast(n, 2.0) - 0.2)).max(0.0);
            if self
                .stars
                .iter()
                .any(|&(sx, sy, sr)| py_hypot(x - sx, y - sy) < sr)
            {
                v += 1.2;
            }
            1.0 - (-1.3 * v).m_exp()
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Orbits {
    /// (x, y, radius)
    stars: Vec<(f64, f64, f64)>,
    /// (radius, palette stop index)
    rings: Vec<(f64, usize)>,
}

impl BuildScene for Orbits {
    /// 60 circling stars and 6 breathing ring bands. The ring
    /// colour draw, `randrange(n_stops)`, depends on the palette size.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height, phase) = (params.width, params.height, params.phase);
        let mut rng = PyRandom::new(params.seed);
        let (w, h) = (width as f64, height as f64);
        let reach = 0.03 * width.min(height) as f64;
        let stars = (0..60)
            .map(|index| {
                let x = rng.uniform(0.0, w - 1.0);
                let y = rng.uniform(0.0, h - 1.0);
                let (dx, dy) = circle_offset(index, reach, phase);
                (x + dx, y + dy, rng.uniform(0.5, 3.0))
            })
            .collect();
        // A float square through libm pow, not `powi`, to keep the bits.
        let max_r = ((w / 2.0).m_powf(2.0) + (h / 2.0).m_powf(2.0)).sqrt();
        let n_stops = params.palette.stop_count() as i64;
        let rings = (0..6)
            .map(|index| {
                let radius = max_r * rng.uniform(0.15, 0.9);
                let start = golden_start(index);
                let breath = 1.0 + 0.05 * ((start + loop_angle(phase, 1)).m_sin() - start.m_sin());
                // randrange(n) is below n, which is a usize.
                (radius * breath, rng.randrange(n_stops) as usize)
            })
            .collect();
        Self { stars, rings }
    }
}

impl Style for Orbits {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, stars, rings);
        for &(_, stop) in &self.rings {
            check_index("rings (palette stop)", stop, canvas.stops)?;
        }
        Ok(canvas.per_pixel((self.stars.len() + self.rings.len()) as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, seed, palette) = target.parts();
        let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
        shade_rgb(width, height, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let n = fbm(x * 0.008, y * 0.008, seed, 3);
            let mut color = palette.color(contrast(n, 1.6));
            let r = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
            for &(radius, stop) in &self.rings {
                if radius * 0.9 < r && r < radius * 1.1 {
                    color = palette.stop(stop);
                }
            }
            if self
                .stars
                .iter()
                .any(|&(sx, sy, sr)| py_hypot(x - sx, y - sy) < sr * 1.2)
            {
                color = [255, 255, 255];
            }
            color
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Cosmic {
    /// (x, y, size, brightness)
    stars: Vec<(f64, f64, f64, f64)>,
    arm_r: f64,
    arm_ang: f64,
    arm_w: f64,
}

impl Style for Cosmic {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, stars, arm_r, arm_ang, arm_w);
        Ok(canvas.per_pixel(self.stars.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        let small = small_side(width, height);
        let (ox, oy) = (width as f64 / 2.0, height as f64 / 2.0);
        let glow_sigma = small * 0.55;
        let arm_sigma = (small * 0.08).max(1.0);
        let star_sigma = (small * 0.02).max(1.0);
        let (arm_cos, arm_sin, arm_tan) = (
            self.arm_ang.m_cos(),
            self.arm_ang.m_sin(),
            self.arm_w.m_tan(),
        );
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let rad = py_hypot(x - ox, y - oy);
            let mut v = gaussian(rad, glow_sigma) * 0.6;
            let ang = (y - oy).m_atan2(x - ox);
            let ang_diff = py_mod(ang - self.arm_ang + PI, 2.0 * PI) - PI;
            let dist_along = rad * arm_tan + self.arm_r * (ang_diff / self.arm_w).m_cos();
            let d2 = py_hypot(
                x - (ox + dist_along * arm_cos),
                y - (oy + dist_along * arm_sin),
            );
            v += gaussian(d2, arm_sigma) * 1.2;
            for &(sx, sy, size, brightness) in &self.stars {
                let ds = py_hypot(x - sx, y - sy);
                if ds < star_sigma * 3.0 {
                    v += size * brightness * gaussian(ds, star_sigma);
                }
            }
            1.0 - (-1.2 * v).m_exp()
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Aurora {
    /// (y0, amp, freq, phase, bw)
    ribbons: Vec<(f64, f64, f64, f64, f64)>,
}

impl BuildScene for Aurora {
    /// 3 to 7 ribbons; neighbouring ones turn in opposite directions.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let count = rng.randint(3, 7);
        let ribbons = (0..count)
            .map(|i| {
                let y0 = rng.uniform(0.0, height as f64 - 1.0);
                let amp = (height as f64 * rng.uniform(0.06, 0.27)).max(1.0);
                let freq = rng.uniform(1.0, 5.0) / width.max(1) as f64;
                let turns = if i % 2 == 0 { 1 } else { -1 };
                let phase = rng.uniform(0.0, ROUGH_TAU) + loop_angle(params.phase, turns);
                let bw = rng.uniform(0.6, 1.4);
                (y0, amp, freq, phase, bw)
            })
            .collect();
        Self { ribbons }
    }
}

impl Style for Aurora {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, ribbons);
        Ok(canvas.per_pixel(self.ribbons.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let mut v = 0.0;
            for &(y0, amp, freq, phase, bw) in &self.ribbons {
                let yy = y0 + amp * (x * freq + phase).m_sin();
                let d = (y - yy) / amp;
                let w = (-d * d).m_exp();
                let s = (x * freq * 2.0 + phase).m_sin();
                v += w * (0.5 + 0.5 * s) * bw;
            }
            0.05 + 0.95 * (1.0 - (-1.5 * v).m_exp())
        })
    }
}

#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Cosmos {
    /// (x, y, max_r, rings, phase, amp)
    centers: Vec<(f64, f64, f64, i64, f64, f64)>,
}

impl BuildScene for Cosmos {
    /// 2 to 5 ring centres whose bands move outward.
    fn build(params: &SceneParams<'_>) -> Self {
        let (width, height) = (params.width, params.height);
        let mut rng = PyRandom::new(params.seed);
        let (w, h) = (width as f64, height as f64);
        let diag = diagonal(width, height);
        let count = rng.randint(2, 5);
        let centers = (0..count)
            .map(|_| {
                let x = rng.uniform(w * 0.2, w * 0.8);
                let y = rng.uniform(h * 0.2, h * 0.8);
                let max_r = rng.uniform(0.25, 0.6) * diag;
                let rings = rng.randint(3, 8);
                let phase = rng.uniform(0.0, ROUGH_TAU) - loop_angle(params.phase, 1);
                let amp = rng.uniform(0.6, 1.4);
                (x, y, max_r, rings, phase, amp)
            })
            .collect();
        Self { centers }
    }
}

impl Style for Cosmos {
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError> {
        check_numbers!(self, centers);
        if self.centers.iter().any(|center| center.3 < 1) {
            return Err(SceneError::Range {
                field: "centers",
                rule: "has a centre with fewer than one ring",
            });
        }
        Ok(canvas.per_pixel(self.centers.len() as f64))
    }

    fn render(&self, target: RenderTarget<'_>) -> Vec<u8> {
        let (width, height, _, palette) = target.parts();
        shade(width, height, palette, |x, y| {
            let (x, y) = (x as f64, y as f64);
            let mut v = 0.0;
            let mut weight = 0.0;
            for &(cx, cy, max_r, rings, phase, amp) in &self.centers {
                let (dx, dy) = (x - cx, y - cy);
                let d = (dx * dx + dy * dy).sqrt();
                if d < max_r {
                    // d >= 0, so truncation rounds down.
                    let k = ((d / max_r) * (rings - 1) as f64 + 0.5) as i64;
                    let w = gaussian(d, max_r / (rings - 1).max(1) as f64);
                    let s = (k as f64 * 2.0 + phase).m_sin();
                    v += w * amp * (0.5 + 0.5 * s);
                    weight += w;
                }
            }
            unit(v / (weight + 0.6)) * 0.95
        })
    }
}

impl BuildScene for Cosmic {
    /// 40 to 90 drifting, twinkling stars and an arm that
    /// turns once per loop.
    fn build(params: &SceneParams<'_>) -> Self {
        let (w, h) = (params.width as f64, params.height as f64);
        let mut rng = PyRandom::new(params.seed);
        let count = rng.randint(40, 90);
        let stars = (0..count)
            .map(|_| {
                (
                    rng.uniform(0.0, w),
                    rng.uniform(0.0, h),
                    rng.uniform(0.2, 1.2),
                    rng.uniform(0.4, 1.0),
                )
            })
            .collect();
        let small = small_side(params.width, params.height);
        let arm_r = rng.uniform(small * 0.5, small * 0.8);
        let arm_ang = rng.uniform(0.0, 2.0 * PI);
        Self {
            stars: drift_stars(stars, 0.02 * small, params.phase),
            arm_r,
            arm_ang: arm_ang + loop_angle(params.phase, 1),
            arm_w: rng.uniform(0.4, 1.0),
        }
    }
}
