//! Scene builders: each makes all of a style's random draws, in a fixed order
//! (through [`PyRandom`](crate::PyRandom)), so a seed always gives the same
//! scene. Every style in [`STYLES`](crate::STYLES) has one; an unknown style
//! name gives `None`.
//!
//! A style implements [`BuildScene`] on its scene struct and gets one
//! line in `scene_builders!` below, which generates [`SCENE_BUILDERS`],
//! [`build_scene`] and (with the `json` feature) [`build_scene_json`].

use crate::palette::Palette;
use crate::styles::{
    Style, brush, cells, contours, deep_sky, drift, mosaic, quasar, radial, shapes, space, waves,
    woodblock,
};
#[cfg(feature = "json")]
use crate::validate::{SceneError, check_loop_phase};

/// What a scene builder receives: the arguments of
/// `simulacra.NATIVE_STYLES[style](width, height, seed, stops, phase)`.
#[derive(Clone, Copy)]
pub struct SceneParams<'a> {
    pub width: usize,
    pub height: usize,
    /// The full seed: the random generator sees all of it, while the shaders
    /// take [`seed32`](crate::seed32) of it.
    pub seed: i64,
    /// Passed because some builders depend on the number of stops.
    pub palette: &'a Palette,
    pub phase: f64,
}

/// A scene struct that can build itself from the canvas, seed, palette and phase.
pub trait BuildScene: Style + Sized + 'static {
    /// Builds the scene, making every random draw in a fixed order.
    fn build(params: &SceneParams<'_>) -> Self;
}

/// The one list of scene builders, in registry (alphabetical) order.
macro_rules! scene_builders {
    ($($name:literal => $scene:ty),* $(,)?) => {
        /// Styles whose scene the engine can build, in registry order.
        pub const SCENE_BUILDERS: [&str; [$($name),*].len()] = [$($name),*];

        /// Builds the scene for `style`, or `None` for an unknown style.
        #[must_use]
        pub fn build_scene(
            style: &str,
            width: usize,
            height: usize,
            seed: i64,
            palette: &Palette,
            phase: f64,
        ) -> Option<Box<dyn Style>> {
            let params = SceneParams { width, height, seed, palette, phase };
            Some(match style {
                $($name => Box::new(<$scene as BuildScene>::build(&params)),)*
                _ => return None,
            })
        }

        /// [`build_scene`] serialized as JSON, field names as in the scene
        /// struct and every float in its shortest exact form, so a test can
        /// compare scenes value by value (the fixtures store scenes this way).
        ///
        /// # Errors
        ///
        /// [`SceneError::Number`] for a phase that is not finite: JSON has no
        /// NaN or infinity (`serde_json` would write `null`), and rendering
        /// rejects such a phase anyway.
        #[cfg(feature = "json")]
        pub fn build_scene_json(
            style: &str,
            width: usize,
            height: usize,
            seed: i64,
            palette: &Palette,
            phase: f64,
        ) -> Result<Option<String>, SceneError> {
            check_loop_phase(phase)?;
            let params = SceneParams { width, height, seed, palette, phase };
            Ok(Some(match style {
                $($name => to_json(&<$scene as BuildScene>::build(&params)),)*
                _ => return Ok(None),
            }))
        }
    };
}

scene_builders! {
    "asteroids" => space::Asteroids,
    "attractor" => brush::Attractor,
    "aurora" => deep_sky::Aurora,
    "blackhole" => space::Blackhole,
    "blobs" => cells::Blobs,
    "bloom" => cells::Bloom,
    "circuit" => shapes::Circuit,
    "comet" => brush::Comet,
    "constellations" => brush::Constellations,
    "contour" => contours::Contour,
    "cosmic" => deep_sky::Cosmic,
    "cosmos" => deep_sky::Cosmos,
    "crystal" => cells::Crystal,
    "cymatics" => waves::Cymatics,
    "drift" => drift::Drift,
    "ember" => brush::Ember,
    "flowfield" => brush::Flowfield,
    "galaxy" => deep_sky::Galaxy,
    "gems" => cells::Gems,
    "geo" => shapes::Geo,
    "horizon" => contours::Horizon,
    "ink" => brush::Ink,
    "interference" => waves::Interference,
    "kaleidoscope" => waves::Kaleidoscope,
    "lissajous" => brush::Lissajous,
    "lunar" => space::Lunar,
    "mandala" => shapes::Mandala,
    "mandelbrot" => contours::Mandelbrot,
    "marbling" => contours::Marbling,
    "mosaic" => mosaic::Mosaic,
    "nebula" => deep_sky::Nebula,
    "opart" => radial::Opart,
    "optics" => waves::Optics,
    "orbits" => deep_sky::Orbits,
    "petals" => radial::Petals,
    "pinwheel" => radial::Pinwheel,
    "plasma" => waves::Plasma,
    "prism" => shapes::Prism,
    "quasar" => quasar::Quasar,
    "rings" => radial::Rings,
    "shard" => shapes::Shard,
    "spiral" => radial::Spiral,
    "starburst" => radial::Starburst,
    "supernova" => space::Supernova,
    "torus" => brush::Torus,
    "voronoi" => cells::Voronoi,
    "waves" => waves::Waves,
    "woodblock" => woodblock::Woodblock,
}

#[cfg(feature = "json")]
fn to_json(scene: &impl serde::Serialize) -> String {
    // Scene structs hold only numbers, tuples and vectors, and every float a
    // builder makes is finite, so serialization cannot fail.
    serde_json::to_string(scene).expect("a built scene serializes")
}

#[cfg(test)]
mod tests {
    use super::{SCENE_BUILDERS, build_scene};
    use crate::RenderTarget;
    use crate::{Palette, STYLES};

    #[test]
    fn builders_cover_exactly_the_listed_styles() {
        let palette = Palette::new(vec![(0, 0, 0), (255, 255, 255)]).unwrap();
        for style in STYLES {
            let built = build_scene(style, 8, 6, 1, &palette, 0.0).is_some();
            assert_eq!(built, SCENE_BUILDERS.contains(&style), "{style}");
        }
        // Every style is ported, so the engine renders all of them on its own.
        let mut styles = STYLES;
        styles.sort_unstable();
        assert_eq!(SCENE_BUILDERS, styles);
    }

    #[test]
    fn builders_are_listed_in_registry_order() {
        let mut sorted = SCENE_BUILDERS;
        sorted.sort_unstable();
        assert_eq!(sorted, SCENE_BUILDERS);
    }

    /// Every built scene passes validation, at sizes from a single pixel up,
    /// with negative and large phases.
    #[test]
    fn built_scenes_are_valid() {
        let palette = Palette::new(vec![(0, 0, 0), (90, 20, 160), (255, 255, 255)]).unwrap();
        for style in SCENE_BUILDERS {
            for (width, height) in [(1, 1), (8, 6), (1, 40), (300, 2)] {
                for phase in [0.0, 0.37, -2.25, 1e12] {
                    let scene = build_scene(style, width, height, -5, &palette, phase).unwrap();
                    crate::render(
                        scene.as_ref(),
                        RenderTarget::new(width, height, 7, &palette),
                    )
                    .unwrap_or_else(|err| panic!("{style} {width}x{height} {phase}: {err}"));
                }
            }
        }
    }

    #[cfg(feature = "json")]
    #[test]
    fn json_scenes_load_back_into_the_same_style() {
        let palette = Palette::new(vec![(0, 0, 0), (255, 255, 255)]).unwrap();
        for style in SCENE_BUILDERS {
            let json = super::build_scene_json(style, 30, 20, 11, &palette, 0.4)
                .unwrap()
                .unwrap();
            let scene = crate::scene_from_json(style, &json).unwrap();
            let direct = build_scene(style, 30, 20, 11, &palette, 0.4).unwrap();
            assert_eq!(
                scene.render(RenderTarget::new(30, 20, 11, &palette)),
                direct.render(RenderTarget::new(30, 20, 11, &palette)),
                "{style}"
            );
        }
        assert!(
            super::build_scene_json("no-such-style", 30, 20, 11, &palette, 0.4)
                .unwrap()
                .is_none()
        );
        for phase in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(super::build_scene_json("blobs", 30, 20, 11, &palette, phase).is_err());
        }
    }

    /// Builders whose scene grows with the canvas: curve points
    /// spaced about a pixel apart (`lissajous`), a height per column
    /// (`woodblock`) and a value per tile (`mosaic`). Far beyond any renderable
    /// canvas they need memory in proportion, so the huge-side test skips them.
    const CANVAS_SIZED_SCENES: [&str; 3] = ["lissajous", "mosaic", "woodblock"];

    /// The diagonal-based builders square the sides exactly, so even sides far
    /// beyond any renderable canvas neither overflow nor wrap.
    #[test]
    fn huge_sides_do_not_overflow() {
        let palette = Palette::new(vec![(0, 0, 0), (255, 255, 255)]).unwrap();
        for style in SCENE_BUILDERS
            .into_iter()
            .filter(|s| !CANVAS_SIZED_SCENES.contains(s))
        {
            for (width, height) in [(usize::MAX, usize::MAX), (1 << 33, 3), (1, usize::MAX)] {
                assert!(
                    build_scene(style, width, height, 2, &palette, 0.3).is_some(),
                    "{style}"
                );
            }
        }
    }
}
