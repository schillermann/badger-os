//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art (`320 × 180`) stage
//! for the Badger Arcade Rhine Party Pier (*Steg am Rhein*) screensaver:
//! - Continuous Day -> Sunset -> Night -> Dawn sky, sun & moon, twinkling stars, clouds, and
//!   iconic Rhineland riverbank with twin-spired cathedral & castle ([`sky`])
//! - Shimmering Rhine river water with party-boat reflections and foreground wooden pier with
//!   pilings, bollards, mooring ropes, gangway, vintage lanterns, and waving Badger ([`river`])
//! - Visiting Rhine party boat with dancing deck crowd, DJ booth, colorful string lights, night
//!   spotlights, smoking funnel, wake foam, and confetti ([`ship`]).

mod river;
mod ship;
mod sky;

use badger_compositor::Framebuffer;

use river::{RhinePier, RhineWater};
use ship::PartyShip;
use sky::RhineSky;

use super::super::canvas::PixelCanvas;
use super::RhineScene;

/// Immutable stage view composing the Rhine sky, river, visiting party ship, and foreground pier.
pub(super) struct RhineStage<'a> {
    scene: &'a RhineScene,
}

impl<'a> RhineStage<'a> {
    pub(super) const fn new(scene: &'a RhineScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.clear_black();
        RhineSky::new(self.scene).draw(canvas);
        RhineWater::new(self.scene).draw(canvas);
        PartyShip::new(self.scene).draw(canvas);
        RhinePier::new(self.scene).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use badger_compositor::{Color, Framebuffer};

    use super::super::super::canvas::{PixelCanvas, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
    use super::super::super::ScreensaverScene;
    use super::super::{RhineScene, TimeOfDay};

    struct TestFb {
        pixels: [Color; (VIRTUAL_WIDTH * VIRTUAL_HEIGHT) as usize],
    }

    impl TestFb {
        const fn new() -> Self {
            Self {
                pixels: [Color::rgb(0, 0, 0); (VIRTUAL_WIDTH * VIRTUAL_HEIGHT) as usize],
            }
        }
    }

    impl Framebuffer for TestFb {
        fn width(&self) -> u32 {
            VIRTUAL_WIDTH
        }

        fn height(&self) -> u32 {
            VIRTUAL_HEIGHT
        }

        fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
            if x < VIRTUAL_WIDTH && y < VIRTUAL_HEIGHT {
                self.pixels[(y * VIRTUAL_WIDTH + x) as usize] = color;
            }
        }

        fn get_pixel(&self, x: u32, y: u32) -> Color {
            if x < VIRTUAL_WIDTH && y < VIRTUAL_HEIGHT {
                self.pixels[(y * VIRTUAL_WIDTH + x) as usize]
            } else {
                Color::rgb(0, 0, 0)
            }
        }
    }

    #[test]
    fn renders_animated_party_boat_at_pier_and_transitions_sky_from_day_to_night() {
        let mut scene = RhineScene::seeded(4_242);

        // Advance until the party ship is docked in daytime.
        for _ in 0..48 {
            scene.step();
        }
        assert_eq!(scene.time_of_day(), TimeOfDay::Day);
        assert!(scene.is_ship_docked());

        let mut fb_day_a = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_day_a);
            scene.draw(&mut canvas);
        }

        for _ in 0..10 {
            scene.step();
        }

        let mut fb_day_b = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_day_b);
            scene.draw(&mut canvas);
        }

        // Verify the docked party ship deck (`x = 70..250`, `y = 82..135`) visibly animates.
        let mut deck_diff = 0u32;
        for y in 82..135 {
            for x in 70..250 {
                if fb_day_a.get_pixel(x, y) != fb_day_b.get_pixel(x, y) {
                    deck_diff += 1;
                }
            }
        }
        assert!(
            deck_diff > 100,
            "docked party boat dancers, lights & confetti must visibly animate (diff={deck_diff})"
        );

        // Advance into deep night (`day_tick >= 220`).
        while scene.time_of_day() != TimeOfDay::Night {
            scene.step();
        }
        for _ in 0..24 {
            scene.step();
        }

        let mut fb_night = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_night);
            scene.draw(&mut canvas);
        }

        // Compare daytime zenith sky brightness vs nighttime zenith sky brightness.
        let day_sky = fb_day_a.get_pixel(160, 12);
        let night_sky = fb_night.get_pixel(160, 12);
        let day_luma =
            u16::from(day_sky.red()) + u16::from(day_sky.green()) + u16::from(day_sky.blue());
        let night_luma =
            u16::from(night_sky.red()) + u16::from(night_sky.green()) + u16::from(night_sky.blue());
        assert!(
            day_luma > night_luma + 160,
            "sky must clearly darken from day ({day_luma}) to night ({night_luma})"
        );
    }
}
