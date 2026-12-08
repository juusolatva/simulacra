//! Brush-, trail- and curve-based styles.
//!
//! These accumulate contributions in a fixed order, and floating-point
//! addition is not associative, so every cell must receive its additions in
//! one fixed order, which the images depend on. Most styles stamp
//! sequentially; `ink` stamps bands of rows in parallel
//! ([`Glow::stamp_in_bands`]), each band replaying every stamp in order. The
//! final per-pixel shading is parallel.

mod attractor;
mod constellations;
mod curves;
mod trails;

pub use attractor::Attractor;
pub use constellations::Constellations;
pub use curves::{Lissajous, Torus};
pub use trails::{Comet, Ember, Flowfield, Ink};

use std::ops::Range;

use rayon::prelude::*;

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
/// a fixed order. It takes the lent glow buffer ([`crate::with_buffers`]), if
/// any, and gives it back when dropped, which every render path does (also a
/// style that only reads it, and a render that unwinds).
struct Glow {
    cells: Vec<f64>,
    width: usize,
    height: usize,
}

impl Drop for Glow {
    fn drop(&mut self) {
        buffers::return_glow(std::mem::take(&mut self.cells));
    }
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

    /// Applies `stamps` in order, each through `stamp(band, stamp)`, on bands
    /// of rows in parallel ([`band_rows`]): every band sees every stamp in
    /// order and adds only to its own rows, so each cell receives the same
    /// additions in the same order as one sequential pass. Stamps are
    /// gathered up to [`STAMP_CHUNK`] at a time, and a chunk is finished on
    /// every band before the next begins.
    fn stamp_in_bands<S: Sync>(
        &mut self,
        mut stamps: impl Iterator<Item = S>,
        stamp: impl Fn(&mut Band<'_>, &S) + Sync,
    ) {
        let (width, height) = (self.width, self.height);
        if width == 0 || height == 0 {
            return;
        }
        // At most `height` rows, so a band's cells never exceed the buffer's.
        let rows_per_band = band_rows(height);
        // Grows with the stamps, so a short list reserves little.
        let mut chunk = Vec::new();
        loop {
            chunk.clear();
            chunk.extend(stamps.by_ref().take(STAMP_CHUNK));
            if chunk.is_empty() {
                return;
            }
            let chunk = &chunk;
            let stamp = &stamp;
            self.cells
                .par_chunks_mut(width * rows_per_band)
                .enumerate()
                .for_each(|(index, cells)| {
                    let start = index * rows_per_band;
                    let rows = start..start + cells.len() / width;
                    let mut band = Band { cells, width, rows };
                    chunk.iter().for_each(|s| stamp(&mut band, s));
                });
        }
    }

    /// Shades the buffer with [`glow_pixels`].
    fn into_pixels(self, palette: &Palette) -> Vec<u8> {
        glow_pixels(self.width, self.height, palette, &self.cells)
    }
}

/// The fewest rows in a band of [`Glow::stamp_in_bands`] (unless the canvas
/// is shorter).
const MIN_BAND_ROWS: usize = 32;

/// The most bands [`Glow::stamp_in_bands`] uses. Every band checks every
/// stamp, so a bounded band count keeps the cost per stamp bounded however
/// tall the canvas is (validation counts each stamp's area once).
const MAX_BANDS: usize = 64;

/// Rows per band on a canvas `height` rows tall (at least 1): at least
/// [`MIN_BAND_ROWS`], few enough for at most [`MAX_BANDS`] bands, and at most
/// `height`.
fn band_rows(height: usize) -> usize {
    height.div_ceil(MAX_BANDS).max(MIN_BAND_ROWS).min(height)
}

/// Stamps [`Glow::stamp_in_bands`] gathers before applying them, which
/// bounds its memory however many stamps a scene has.
const STAMP_CHUNK: usize = 1 << 16;

/// The rows `rows` of a [`Glow`], which a stamp in [`Glow::stamp_in_bands`]
/// adds to.
struct Band<'a> {
    cells: &'a mut [f64],
    /// The canvas width, which stamps clip to; the rows lie on the canvas.
    width: usize,
    rows: Range<usize>,
}

impl Band<'_> {
    /// The cell of pixel `(x, y)`, which the caller keeps on the canvas and in
    /// this band's rows.
    fn cell(&mut self, x: usize, y: usize) -> &mut f64 {
        &mut self.cells[(y - self.rows.start) * self.width + x]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameBuffers, with_buffers};

    /// A stamp: a square of side `2 * reach + 1` around `(x, y)`, adding a
    /// value whose sums depend on the order of addition.
    type Square = (i64, i64, i64, f64);

    fn squares(width: usize, height: usize) -> Vec<Square> {
        let count = 2 * STAMP_CHUNK + 123;
        (0..count)
            .map(|i| {
                let i = i as i64;
                let x = (i * 37) % (width as i64 + 20) - 10;
                let y = (i * 53) % (height as i64 + 20) - 10;
                (
                    x,
                    y,
                    i % 9,
                    0.1 + 1e-3 * (i % 17) as f64 + 1e7 * (i % 3) as f64,
                )
            })
            .collect()
    }

    /// Adds a square stamp to the rows of `band` it covers, clipped to the
    /// canvas.
    fn add_square(band: &mut Band<'_>, &(x, y, reach, amount): &Square) {
        let w = band.width as i64;
        let (first, end) = (band.rows.start as i64, band.rows.end as i64);
        let rows = (y - reach).max(first)..(y + reach + 1).min(end);
        let columns = (x - reach).max(0)..(x + reach + 1).min(w);
        for yy in rows {
            for xx in columns.clone() {
                *band.cell(xx as usize, yy as usize) += amount;
            }
        }
    }

    #[test]
    fn banded_stamping_matches_one_sequential_pass() {
        let (width, height) = (70, 3 * MIN_BAND_ROWS + 5);
        let stamps = squares(width, height);
        let mut expected = vec![0.0; width * height];
        let mut whole = Band {
            cells: &mut expected,
            width,
            rows: 0..height,
        };
        stamps
            .iter()
            .for_each(|stamp| add_square(&mut whole, stamp));
        let mut glow = Glow::new(width, height);
        glow.stamp_in_bands(stamps.iter().copied(), add_square);
        let same = glow
            .cells
            .iter()
            .zip(&expected)
            .all(|(a, b)| a.to_bits() == b.to_bits());
        assert!(same, "banded stamping changed a cell");
        assert!(expected.iter().any(|&v| v != 0.0));
    }

    #[test]
    fn bands_are_bounded_in_number_and_cover_the_canvas() {
        for height in [1, 31, 32, 33, 101, 2160, 4097, 100_000] {
            let rows = band_rows(height);
            let bands = height.div_ceil(rows);
            assert!(bands <= MAX_BANDS, "{height}: {bands} bands");
            assert!(rows >= MIN_BAND_ROWS.min(height), "{height}: {rows} rows");
            assert!(rows <= height, "{height}: {rows} rows");
        }
    }

    #[test]
    fn empty_canvases_take_no_stamps() {
        for (width, height) in [(0, 5), (5, 0)] {
            let mut glow = Glow::new(width, height);
            glow.stamp_in_bands(0..10, |_, _| panic!("no band to stamp"));
        }
    }

    #[test]
    fn a_dropped_glow_gives_its_buffer_back() {
        let mut buffers = FrameBuffers::default();
        with_buffers(&mut buffers, || drop(Glow::new(4, 3)));
        let kept = with_buffers(&mut buffers, || Glow::new(2, 2).cells.capacity());
        assert_eq!(kept, 12, "the next glow reuses the first one's buffer");
    }

    #[test]
    fn a_render_that_unwinds_gives_its_glow_buffer_back() {
        let mut buffers = FrameBuffers::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_buffers(&mut buffers, || {
                let _glow = Glow::new(5, 5);
                panic!("render failed");
            })
        }));
        assert!(result.is_err());
        let kept = with_buffers(&mut buffers, || Glow::new(1, 1).cells.capacity());
        assert_eq!(kept, 25);
    }
}
