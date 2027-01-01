//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art (`320 × 180`) stage
//! for the Badger Arcade Big-City High-Rise Balcony Party screensaver:
//! - Starry midnight metropolitan sky, crescent moon, distant plane, flanking big-city skyline
//!   with neon billboards, and illuminated street boulevard with passing cars ([`city`])
//! - Central multi-story high-rise (*Hochhaus*) with rooftop water tower, neon marquee, HVAC steam
//!   puffs, lobby entrance, and panoramic indoor house-party & cozy apartment windows ([`tower`])
//! - Projecting balconies with animated sliding glass doors, residents repeatedly stepping out to
//!   dance and returning inside, 2.5D iron railings, fairy lights, and floating notes ([`balconies`]).

mod balconies;
mod city;
mod tower;

use badger_compositor::Framebuffer;

use balconies::BalconiesLayer;
use city::{CitySky, CitySkyline, CityStreet};
use tower::HighriseTower;

use super::super::canvas::PixelCanvas;
use super::HighriseScene;

/// Immutable stage view composing the big-city sky, skyline, central high-rise, balconies, and street.
pub(super) struct HighriseStage<'a> {
    scene: &'a HighriseScene,
}

impl<'a> HighriseStage<'a> {
    pub(super) const fn new(scene: &'a HighriseScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.clear_black();
        CitySky::new(self.scene.frame).draw(canvas);
        CitySkyline::new(self.scene.frame).draw(canvas);
        HighriseTower::new(self.scene).draw(canvas);
        BalconiesLayer::new(self.scene).draw(canvas);
        CityStreet::new(&self.scene.cars).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use badger_compositor::{Color, Framebuffer};

    use super::super::super::canvas::{PixelCanvas, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
    use super::super::super::ScreensaverScene;
    use super::super::{HighriseScene, BALCONY_SPECS, WINDOW_SPECS};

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
    fn renders_animated_balcony_dancers_and_party_windows_on_highrise() {
        let mut scene = HighriseScene::seeded(1_234);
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

        // Verify balcony 0 (x=86..118, y=26..54) visibly animates as its resident dances.
        let b0 = BALCONY_SPECS[0];
        let mut balcony_diff = 0u32;
        for y in (b0.y as u32)..((b0.y + 26) as u32) {
            for x in (b0.x as u32)..((b0.x + 32) as u32) {
                if fb_a.get_pixel(x, y) != fb_b.get_pixel(x, y) {
                    balcony_diff += 1;
                }
            }
        }
        assert!(
            balcony_diff > 20,
            "balcony dancer and sliding door area must visibly animate (diff={balcony_diff})"
        );

        // Verify party window 0 (x=124..156, y=26..54) visibly pulses & animates partygoers.
        let w0 = WINDOW_SPECS[0];
        let mut party_diff = 0u32;
        for y in (w0.y as u32)..((w0.y + 26) as u32) {
            for x in (w0.x as u32)..((w0.x + 32) as u32) {
                if fb_a.get_pixel(x, y) != fb_b.get_pixel(x, y) {
                    party_diff += 1;
                }
            }
        }
        assert!(
            party_diff > 40,
            "indoor party window must visibly animate pulsing lights and partygoers (diff={party_diff})"
        );
    }
}
