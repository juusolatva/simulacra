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

use crate::buffers;
use crate::math::Libm;
use crate::palette::Palette;
use crate::raster::shade;

/// Maps an intensity buffer through `1 - exp(-max(0, v))`.
fn glow_pixels(width: usize, height: usize, palette: &Palette, glow: &[f64]) -> Vec<u8> {
    shade(width, height, palette, |x, y| {
        1.0 - (-glow[y * width + x].max(0.0)).m_exp()
    })
}

/// A canvas-sized intensity buffer that stamps add to, one after another in
/// a fixed order; it uses the lent buffers ([`crate::with_buffers`]), if any.
struct Glow {
    cells: Vec<f64>,
    width: usize,
    height: usize,
}

impl Glow {
    fn new(width: usize, height: usize) -> Self {
        Self {
            cells: buffers::glow(width * height),
            width,
            height,
        }
    }

    /// Whether pixel `(x, y)` is on the canvas.
    fn contains(&self, x: i64, y: i64) -> bool {
        (0..self.width as i64).contains(&x) && (0..self.height as i64).contains(&y)
    }

    /// Adds `amount` at `(x, y)` if that pixel is on the canvas, and returns
    /// whether it was.
    fn add(&mut self, x: i64, y: i64, amount: f64) -> bool {
        let on_canvas = self.contains(x, y);
        if on_canvas {
            self.cells[y as usize * self.width + x as usize] += amount;
        }
        on_canvas
    }

    /// The cell of pixel `(x, y)`, which the caller keeps on the canvas.
    fn cell(&mut self, x: usize, y: usize) -> &mut f64 {
        &mut self.cells[y * self.width + x]
    }

    /// The buffer's value at pixel `(x, y)`.
    fn at(&self, x: usize, y: usize) -> f64 {
        self.cells[y * self.width + x]
    }

    /// Shades the buffer with [`glow_pixels`].
    fn into_pixels(self, palette: &Palette) -> Vec<u8> {
        let pixels = glow_pixels(self.width, self.height, palette, &self.cells);
        buffers::return_glow(self.cells);
        pixels
    }
}
