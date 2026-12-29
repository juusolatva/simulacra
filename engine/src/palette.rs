//! Palette interpolation.

use std::fmt;

/// The most stops a [`Palette`] may have. [`Palette::color`] searches the stops
/// in order for every pixel, so an unbounded list would make rendering
/// arbitrarily slow without counting towards the scene's work limit.
pub const MAX_STOPS: usize = 256;

/// Color stops, interpolated by [`Palette::color`]. Channels are integers and
/// are clamped to 0..=255 only when a color is produced.
pub struct Palette {
    stops: Vec<(i64, i64, i64)>,
}

/// Why [`Palette::new`] rejected a list of stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteError {
    /// The palette had no stops.
    Empty,
    /// The palette had more than [`MAX_STOPS`] stops.
    TooMany { found: usize },
}

impl fmt::Display for PaletteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("palette must contain at least one color stop"),
            Self::TooMany { found } => write!(
                f,
                "palette has {found} color stops; the limit is {MAX_STOPS}"
            ),
        }
    }
}

impl std::error::Error for PaletteError {}

impl Palette {
    /// A palette from RGB stops.
    ///
    /// # Errors
    ///
    /// [`PaletteError`] if there are no stops or more than [`MAX_STOPS`].
    pub fn new(stops: Vec<(i64, i64, i64)>) -> Result<Self, PaletteError> {
        if stops.is_empty() {
            return Err(PaletteError::Empty);
        }
        if stops.len() > MAX_STOPS {
            return Err(PaletteError::TooMany { found: stops.len() });
        }
        Ok(Self { stops })
    }

    /// Number of stops (from one to [`MAX_STOPS`]).
    #[must_use]
    pub fn stop_count(&self) -> usize {
        self.stops.len()
    }

    /// Stop `index` as RGB, clamped to 0..=255.
    pub fn stop(&self, index: usize) -> [u8; 3] {
        let (r, g, b) = self.stops[index];
        [channel(r as f64), channel(g as f64), channel(b as f64)]
    }

    /// Map t in [0, 1] to RGB. Channels are truncated toward zero and
    /// then clamped to 0..=255, as the PNG writers do.
    #[allow(
        clippy::manual_clamp,
        reason = "clamp() keeps NaN, but max(0.0, min(1.0, t)) maps NaN to 1.0"
    )]
    pub fn color(&self, t: f64) -> [u8; 3] {
        // max(0.0, min(1.0, t)), which maps NaN to 1.0.
        let t = t.min(1.0).max(0.0);
        let last = self.stops.len() - 1;
        if t <= 0.0 || last == 0 {
            return self.stop(0);
        }
        if t >= 1.0 {
            return self.stop(last);
        }
        let steps = last as f64;
        for i in 0..last {
            let span = (i + 1) as f64 / steps;
            if t <= span {
                let local = (t - i as f64 / steps) * steps;
                let (a, b) = (self.stops[i], self.stops[i + 1]);
                return [
                    channel(a.0 as f64 + (b.0 - a.0) as f64 * local),
                    channel(a.1 as f64 + (b.1 - a.1) as f64 * local),
                    channel(a.2 as f64 + (b.2 - a.2) as f64 * local),
                ];
            }
        }
        self.stop(last)
    }
}

#[inline]
fn channel(value: f64) -> u8 {
    // `as` truncates toward zero and saturates to 0..=255.
    value as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_and_truncates() {
        let palette = Palette::new(vec![(13, 19, 49), (27, 42, 94), (61, 90, 153)]).unwrap();
        assert_eq!(palette.color(-1.0), [13, 19, 49]);
        assert_eq!(palette.color(f64::NAN), [61, 90, 153]);
        assert_eq!(palette.color(0.3), [21, 32, 76]);
    }

    #[test]
    fn the_stop_count_is_bounded() {
        let new = |count| Palette::new(vec![(0, 0, 0); count]);
        assert_eq!(new(0).err(), Some(PaletteError::Empty));
        assert_eq!(new(MAX_STOPS).unwrap().stop_count(), MAX_STOPS);
        let err = new(MAX_STOPS + 1).err().expect("too many stops");
        assert_eq!(err, PaletteError::TooMany { found: 257 });
        assert_eq!(
            err.to_string(),
            "palette has 257 color stops; the limit is 256"
        );
    }
}
