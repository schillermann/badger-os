//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art (`320 × 180`) stage
//! for the Badger Arcade Bollywood Palace Dance screensaver:
//! - Twilight-to-golden-hour Indian sky, twinkling stars, glowing moon, iconic ivory Mughal marble
//!   palace with onion domes, minarets, swaying marigold garlands, reflecting pool with floating
//!   lotus diyas, and marble courtyard with incense braziers ([`backdrop`])
//! - Centerpiece lead Bollywood couple, 4 synchronized backing troupe dancers, festive Badger
//!   mascot cameo, and drifting marigold & rose petals ([`dancers`]).

mod backdrop;
mod dancers;

use badger_compositor::Framebuffer;

use backdrop::PalaceBackdrop;
use dancers::{CourtyardDancers, PetalShower};

use super::super::canvas::PixelCanvas;
use super::BollywoodScene;

/// Immutable stage view composing the Mughal palace backdrop, courtyard dancers, and petal shower.
pub(super) struct BollywoodStage<'a> {
    scene: &'a BollywoodScene,
}

impl<'a> BollywoodStage<'a> {
    pub(super) const fn new(scene: &'a BollywoodScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.clear_black();
        PalaceBackdrop::new(self.scene).draw(canvas);
        CourtyardDancers::new(self.scene).draw(canvas);
        PetalShower::new(&self.scene.petals).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use badger_compositor::{Color, Framebuffer};

    use super::super::super::canvas::{PixelCanvas, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
    use super::super::super::ScreensaverScene;
    use super::super::BollywoodScene;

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
    fn renders_animated_bollywood_dancers_and_shimmering_palace_backdrop() {
        let mut scene = BollywoodScene::seeded(2_026);
        let mut fb_a = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_a);
            scene.draw(&mut canvas);
        }

        for _ in 0..16 {
            scene.step();
        }

        let mut fb_b = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_b);
            scene.draw(&mut canvas);
        }

        // Verify central Bollywood dancers & courtyard region (`x = 50..270`, `y = 124..172`) animates.
        let mut dance_diff = 0u32;
        for y in 124..172 {
            for x in 50..270 {
                if fb_a.get_pixel(x, y) != fb_b.get_pixel(x, y) {
                    dance_diff += 1;
                }
            }
        }
        assert!(
            dance_diff > 120,
            "Bollywood dancers and fluttering dupatta must visibly animate (diff={dance_diff})"
        );

        // Verify palace backdrop, swaying garlands & reflecting pool (`y = 6..118`) animates.
        let mut backdrop_diff = 0u32;
        for y in 6..118 {
            for x in 16..304 {
                if fb_a.get_pixel(x, y) != fb_b.get_pixel(x, y) {
                    backdrop_diff += 1;
                }
            }
        }
        assert!(
            backdrop_diff > 80,
            "Mughal palace garlands, spotlights, and reflecting pool must visibly animate (diff={backdrop_diff})"
        );
    }
}
