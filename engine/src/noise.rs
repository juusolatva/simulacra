//! Value noise and fBm.
//!
//! The arithmetic order is fixed (Rust does not fuse multiply-adds by
//! default), so results are the same bit for bit on every platform, and the
//! pinned values in the tests below must not change.

use crate::geometry::py_mod;
use crate::math::Libm;

/// Integer lattice hash in [0, 1]. Every step is masked to 32 bits, so
/// wrapping 64-bit arithmetic gives the same result as unbounded integers.
#[inline]
pub(crate) fn hash(x: i64, y: i64, seed: u32) -> f64 {
    let n = (x as u64)
        .wrapping_mul(3_747_612)
        .wrapping_add((y as u64).wrapping_mul(6_682_691))
        .wrapping_add(u64::from(seed).wrapping_mul(974_631))
        & 0xFFFF_FFFF;
    let n = (n ^ (n >> 13)).wrapping_mul(0x5BD1_E995) & 0xFFFF_FFFF;
    let n = (n ^ (n >> 16)) & 0xFFFF_FFFF;
    n as f64 / 4_294_967_295.0
}

/// Smoothly interpolated lattice noise with a cell size of 8.
#[inline]
pub fn value_noise(x: f64, y: f64, seed: u32) -> f64 {
    const CELL: f64 = 8.0;
    let gx = (x / CELL).floor();
    let gy = (y / CELL).floor();
    let mut fx = x / CELL - gx;
    let mut fy = y / CELL - gy;
    fx = fx * fx * (3.0 - 2.0 * fx);
    fy = fy * fy * (3.0 - 2.0 * fy);
    // Shaders can derive huge coordinates from valid scenes (blackhole's
    // lensing), which saturate here; the neighbours wrap like the hash's own
    // arithmetic instead of overflowing, and are unchanged for any other value.
    let (ix, iy) = (gx as i64, gy as i64);
    let (ix1, iy1) = (ix.wrapping_add(1), iy.wrapping_add(1));
    let n00 = hash(ix, iy, seed);
    let n10 = hash(ix1, iy, seed);
    let n01 = hash(ix, iy1, seed);
    let n11 = hash(ix1, iy1, seed);
    n00 * (1.0 - fx) * (1.0 - fy) + n10 * fx * (1.0 - fy) + n01 * (1.0 - fx) * fy + n11 * fx * fy
}

/// Fractal Brownian motion with persistence 0.5 and lacunarity 2.0; returns [0, 1].
#[inline]
pub fn fbm(x: f64, y: f64, seed: u32, octaves: u32) -> f64 {
    let mut total = 0.0;
    let mut norm = 0.0;
    let mut freq = 1.0;
    let mut amp = 1.0;
    for _ in 0..octaves {
        total += value_noise(x * freq, y * freq, seed) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    total / norm
}

/// Layers of 2D noise a looping fBm steps through for octave 0; octave `i`
/// uses `NOISE_LAYERS + i`, so the octaves do not all stall or pulse together.
const NOISE_LAYERS: u32 = 4;

/// `value_noise` at loop position `z` in `[0, period)` layers: a blend of two
/// layers (the same noise under seeds offset by 7919 per layer).
#[inline]
fn value_noise_at(x: f64, y: f64, seed: u32, z: f64, period: u32) -> f64 {
    let layer = z.floor();
    let blend = z - layer;
    let layer = layer as i64;
    let seed_of =
        |l: i64| seed.wrapping_add((l.rem_euclid(i64::from(period)) as u32).wrapping_mul(7919));
    let a = value_noise(x, y, seed_of(layer));
    if blend == 0.0 {
        return a;
    }
    let b = value_noise(x, y, seed_of(layer + 1));
    a * (1.0 - blend) + b * blend
}

/// `fbm` that evolves over a loop: `phase` 0 (and every whole number) gives the
/// still noise exactly.
#[inline]
pub fn fbm_loop(x: f64, y: f64, seed: u32, octaves: u32, phase: f64) -> f64 {
    let phase = py_mod(phase, 1.0);
    if phase == 0.0 {
        return fbm(x, y, seed, octaves);
    }
    let mut total = 0.0;
    let mut norm = 0.0;
    let mut freq = 1.0;
    let mut amp = 1.0;
    for octave in 0..octaves {
        let period = NOISE_LAYERS + octave;
        total += value_noise_at(x * freq, y * freq, seed, phase * f64::from(period), period) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    total / norm
}

/// The point at angle `theta` on a circle of radius `around` centred at
/// `(r_coord, 0)` in noise space: sampling noise there instead of at raw
/// `theta` leaves no seam at `theta = +/-pi`. [`fbm_loop`] at this point is the
/// looping form of [`polar_noise`].
#[inline]
pub fn polar_noise_point(r_coord: f64, theta: f64, around: f64) -> (f64, f64) {
    (r_coord + around * theta.m_cos(), around * theta.m_sin())
}

/// fBm sampled on a circle in noise space; continuous across theta = +/-pi.
#[inline]
pub fn polar_noise(r_coord: f64, theta: f64, seed: u32, around: f64, octaves: u32) -> f64 {
    let (x, y) = polar_noise_point(r_coord, theta, around);
    fbm(x, y, seed, octaves)
}

/// Stretch fbm output around 0.5.
#[inline]
pub fn contrast(n: f64, gain: f64) -> f64 {
    0.5 + (n - 0.5) * gain
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pinned values: every noise-based style depends on them.
    #[test]
    fn hash_gives_pinned_values() {
        assert_eq!(hash(0, 0, 0), 0.0);
        assert_eq!(hash(-1, -2, 5), 0.8618520523565477);
        assert_eq!(hash(123, 456, 4_294_967_295), 0.8277825722069905);
    }

    #[test]
    fn huge_and_non_finite_coordinates_do_not_overflow() {
        for x in [f64::MAX, -f64::MAX, 1e300, f64::INFINITY, f64::NAN] {
            let _ = value_noise(x, x, 3);
            let _ = fbm(x, -x, 3, 4);
        }
    }

    #[test]
    fn fbm_and_polar_noise_give_pinned_values() {
        assert_eq!(fbm(-3.7, 12.25, 77, 4), 0.6149435913811198);
        assert_eq!(polar_noise(5.5, -2.0, 9, 3.0, 3), 0.6977435125610463);
    }

    #[test]
    fn looping_fbm_gives_pinned_values() {
        assert_eq!(fbm_loop(-3.7, 12.25, 77, 4, 0.3), 0.4135943337603634);
        assert_eq!(fbm_loop(5.5, -8.0, 9, 3, 0.9), 0.6436688167096111);
        assert_eq!(
            fbm_loop(100.0, 200.0, 4_294_967_295, 2, -0.4),
            0.39830590418190054
        );
    }

    #[test]
    fn looping_fbm_repeats_after_a_whole_loop_and_equals_still_noise_at_zero() {
        for phase in [0.0, 1.0, -3.0, 1e12] {
            assert_eq!(fbm_loop(-3.7, 12.25, 77, 4, phase), fbm(-3.7, 12.25, 77, 4));
        }
        assert_ne!(fbm_loop(-3.7, 12.25, 77, 4, 0.3), fbm(-3.7, 12.25, 77, 4));
    }

    #[test]
    fn looping_noise_at_a_polar_point_equals_polar_noise_at_whole_phases() {
        let (x, y) = polar_noise_point(5.5, -2.0, 3.0);
        for phase in [0.0, 1.0, -2.0] {
            assert_eq!(
                fbm_loop(x, y, 9, 3, phase),
                polar_noise(5.5, -2.0, 9, 3.0, 3)
            );
        }
        assert_ne!(fbm_loop(x, y, 9, 3, 0.3), polar_noise(5.5, -2.0, 9, 3.0, 3));
    }

    #[test]
    fn polar_noise_is_continuous_across_the_angle_seam() {
        for r in [0.0, 3.0, 40.0] {
            let a = polar_noise(r, std::f64::consts::PI - 1e-9, 2, 3.0, 2);
            let b = polar_noise(r, -std::f64::consts::PI + 1e-9, 2, 3.0, 2);
            assert!((a - b).abs() < 5e-7, "r = {r}: {a} vs {b}");
        }
    }

    #[test]
    fn fbm_is_unit_range() {
        for i in -50..50 {
            let v = fbm(f64::from(i) * 1.7, f64::from(i) * -2.3, 9, 4);
            assert!((0.0..=1.0).contains(&v));
        }
    }
}
