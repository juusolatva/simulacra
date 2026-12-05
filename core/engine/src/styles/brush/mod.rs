//! Brush-, trail- and curve-based styles.
//!
//! These accumulate contributions in a fixed order, and floating-point
//! addition is not associative, so stamping runs sequentially in one fixed
//! order, which the images depend on. Only the final per-pixel shading is
//! parallel.

mod attractor;
mod constellations;
mod curves;
mod trails;

pub use attractor::Attractor;
pub use constellations::Constellations;
pub use curves::{Lissajous, Torus};
pub use trails::{Comet, Ember, Flowfield, Ink};

use crate::math::Libm;
use crate::palette::Palette;
use crate::raster::shade;

/// Maps an intensity buffer through `1 - exp(-max(0, v))`.
fn glow_pixels(width: usize, height: usize, palette: &Palette, glow: &[f64]) -> Vec<u8> {
    shade(width, height, palette, |x, y| {
        1.0 - (-glow[y * width + x].max(0.0)).m_exp()
    })
}
