//! Per-style scene structs, their builders and pixel shaders. The shaders'
//! arithmetic is fixed expression for expression, since the fixtures and
//! golden hashes pin their images (see the crate docs).

pub mod brush;
pub mod cells;
pub mod contours;
pub mod deep_sky;
pub mod drift;
pub mod mosaic;
pub mod quasar;
pub mod radial;
pub mod shapes;
pub mod space;
pub mod waves;
pub mod woodblock;

use crate::geometry::py_mod;
use crate::math::{Libm, py_hypot};
use crate::palette::Palette;
use crate::raster::shade;
use crate::validate::{Canvas, SceneError};

/// The image a scene is shaded into: its size, the shaders' 32-bit seed (see
/// [`seed32`](crate::seed32)) and the palette.
#[derive(Clone, Copy)]
pub struct RenderTarget<'a> {
    /// Image width in pixels.
    pub width: usize,
    /// Image height in pixels.
    pub height: usize,
    /// The shaders' 32-bit seed, [`seed32`](crate::seed32) of the full seed
    /// (the builders take the full `i64` in [`SceneParams`](crate::SceneParams)).
    pub seed: u32,
    /// The palette the shaders map values through.
    pub palette: &'a Palette,
}

impl<'a> RenderTarget<'a> {
    #[must_use]
    pub fn new(width: usize, height: usize, seed: u32, palette: &'a Palette) -> Self {
        Self {
            width,
            height,
            seed,
            palette,
        }
    }

    /// `(width, height, seed, palette)`, for an implementation to unpack in
    /// one line.
    #[must_use]
    pub fn parts(self) -> (usize, usize, u32, &'a Palette) {
        (self.width, self.height, self.seed, self.palette)
    }
}

/// A style's scene, ready to shade.
pub trait Style: Send + Sync {
    /// Shades the scene without checking it: an inconsistent scene can panic
    /// or run for a very long time. [`render`](crate::render) validates the
    /// scene first; call this directly only on a scene that passed
    /// [`validate`](Self::validate) for the same canvas and palette.
    fn render(&self, target: RenderTarget<'_>) -> Vec<u8>;

    /// Checks the scene against the canvas and palette (see
    /// [`validate`](crate::validate)) and estimates the work rendering it
    /// takes, in inner loop iterations; [`validate_scene`](crate::validate_scene)
    /// compares that with [`work_limit`](crate::work_limit).
    ///
    /// # Errors
    ///
    /// [`SceneError`] for a number that is not finite or too large, an index
    /// or length that does not fit, or a value outside the style's range.
    fn validate(&self, canvas: &Canvas) -> Result<f64, SceneError>;
}

/// `tau * cycles * (phase mod 1.0)`: an angle that
/// makes `cycles` whole turns as `phase` runs from 0 to 1 (exactly 0.0 at phase 0).
#[inline]
pub(crate) fn loop_angle(phase: f64, cycles: i32) -> f64 {
    std::f64::consts::TAU * f64::from(cycles) * py_mod(phase, 1.0)
}

/// `6.28`, the upper bound many builders draw a phase from. It is not tau, and
/// changing it would change every such scene.
#[allow(
    clippy::approx_constant,
    reason = "the builders draw uniform(0, 6.28), not tau"
)]
pub(crate) const ROUGH_TAU: f64 = 6.28;

/// The golden angle in radians, to the digits the scenes use.
const GOLDEN_ANGLE: f64 = 2.399_963_229_728_653;

/// `index * 2.399963229728653`: where item `index` starts on its circle (in
/// [`circle_offset`], [`drift_stars`] and the ring breathing of `orbits`).
#[inline]
pub(crate) fn golden_start(index: usize) -> f64 {
    index as f64 * GOLDEN_ANGLE
}

/// Where item `index` sits on a
/// circle of radius `reach` as `phase` runs from 0 to 1, measured from the
/// circle's starting point, so phase 0 gives exactly `(0.0, 0.0)`.
#[inline]
pub(crate) fn circle_offset(index: usize, reach: f64, phase: f64) -> (f64, f64) {
    let start = golden_start(index);
    let angle = start + loop_angle(phase, 1);
    (
        reach * (angle.m_cos() - start.m_cos()),
        reach * (angle.m_sin() - start.m_sin()),
    )
}

/// `(width - 1) / 2.0`, the pixel-center origin most styles use.
#[inline]
pub fn center(width: usize, height: usize) -> (f64, f64) {
    ((width as f64 - 1.0) / 2.0, (height as f64 - 1.0) / 2.0)
}

/// `max(1.0, min(width, height))`, the short side as a float.
#[inline]
pub fn small_side(width: usize, height: usize) -> f64 {
    (width.min(height) as f64).max(1.0)
}

/// Gaussian falloff `exp(-((d / sigma) ** 2) / 2.0)`, in this operation order.
#[inline]
pub fn gaussian(d: f64, sigma: f64) -> f64 {
    let q = d / sigma;
    (-(q * q) / 2.0).m_exp()
}

/// `min(1.0, max(0.0, t))`, which maps NaN to 0.0.
#[inline]
#[allow(
    clippy::manual_clamp,
    reason = "clamp() keeps NaN; max(0.0, nan) is 0.0"
)]
pub fn unit(t: f64) -> f64 {
    t.max(0.0).min(1.0)
}

/// Moves stars over the loop: each `(x, y, radius,
/// brightness)` star circles with [`circle_offset`] and twinkles once per
/// loop; phase 0 changes nothing.
pub(crate) fn drift_stars(
    stars: Vec<(f64, f64, f64, f64)>,
    reach: f64,
    phase: f64,
) -> Vec<(f64, f64, f64, f64)> {
    stars
        .into_iter()
        .enumerate()
        .map(|(index, (x, y, radius, brightness))| {
            let (dx, dy) = circle_offset(index, reach, phase);
            let start = golden_start(index);
            let twinkle = 1.0 + 0.25 * ((start + loop_angle(phase, 1)).m_sin() - start.m_sin());
            (x + dx, y + dy, radius, brightness * twinkle)
        })
        .collect()
}

/// `side - 1` as a float: the subtraction is exact in integers before the
/// single rounding (which differs from `side as f64 - 1.0` above 2**53).
#[inline]
pub(crate) fn last_index(side: usize) -> f64 {
    (side as i128 - 1) as f64
}

/// `sqrt(width * width + height * height)`: the integers are squared and
/// added exactly and rounded to a float once (half to even) before the square
/// root, so huge sides do not overflow or round twice.
pub(crate) fn diagonal(width: usize, height: usize) -> f64 {
    let (w, h) = (width as u128, height as u128);
    // Each square fits in u128 (a usize has at most 64 bits); their sum can
    // need 129 bits.
    let (w2, h2) = (w * w, h * h);
    let sum = match w2.checked_add(h2) {
        Some(sum) => sum as f64,
        None => {
            // sum = 2 * half + low. Halve without losing anything that affects
            // rounding: `half` has at least 127 significant bits, so OR-ing the
            // dropped bit into its lowest bit keeps it as a sticky bit far below
            // the 53 that survive, and doubling the float is exact.
            let half = (w2 >> 1) + (h2 >> 1) + ((w2 & 1) & (h2 & 1));
            let low = (w2 ^ h2) & 1;
            (half | low) as f64 * 2.0
        }
    };
    sum.sqrt()
}

/// [`shade`] in polar coordinates around the [`center`], in units of half the
/// short side (at least 1.0): `value` gets the radius from [`py_hypot`] and
/// the angle from `atan2`.
#[inline]
pub(crate) fn shade_polar<F>(width: usize, height: usize, palette: &Palette, value: F) -> Vec<u8>
where
    F: Fn(f64, f64) -> f64 + Sync,
{
    let (cx, cy) = center(width, height);
    let scale = (width.min(height) as f64 / 2.0).max(1.0);
    shade(width, height, palette, |x, y| {
        let (dx, dy) = ((x as f64 - cx) / scale, (y as f64 - cy) / scale);
        let r = py_hypot(dx, dy);
        let theta = dy.m_atan2(dx);
        value(r, theta)
    })
}

#[cfg(test)]
mod tests {
    use super::diagonal;

    /// `sqrt(w * w + h * h)` on exact integers, including sums that need more
    /// than 128 bits.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn diagonal_rounds_exact_integers_once() {
        let cases: [(usize, usize, f64); 8] = [
            (usize::MAX, usize::MAX, 2.6087635650665566e+19),
            (usize::MAX, 1, 1.8446744073709552e+19),
            (usize::MAX, 1 << 63, 2.0624086856177975e+19),
            ((1 << 63) + 1, (1 << 63) + 1, 1.3043817825332783e+19),
            (1 << 33, (1 << 33) + 1, 12148002000.611305),
            (640, 480, 800.0),
            (0, 0, 0.0),
            (1, 0, 1.0),
        ];
        for (width, height, expected) in cases {
            assert_eq!(
                diagonal(width, height).to_bits(),
                expected.to_bits(),
                "{width} x {height}"
            );
        }
    }
}
