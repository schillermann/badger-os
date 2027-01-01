//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art stage for the
//! Badger Arcade New York High-Society Midnight Party screensaver:
//! - Starry midnight Manhattan sky with crescent moon, sweeping Art-Deco searchlights, and
//!   distant helicopter ([`sky`])
//! - Iconic Empire State & Chrysler skyline with street-level emergency glow ([`skyline`])
//! - 3D perspective skyscraper rooftop terrace with Art-Deco marble floor, stone balustrades,
//!   globe lamps, string lights, champagne bar, live jazz corner, and cocktail tables ([`rooftop`])
//! - Animated high-society guests and ballroom dancing couples in tuxedos and evening gowns
//!   ([`party`])
//! - Occasional King-Kong-scale gorilla cameos peeking over the balustrade or climbing a tower
//!   ([`gorilla`]).

mod gorilla;
mod party;
mod rooftop;
mod sky;
mod skyline;

use badger_compositor::Framebuffer;

use party::{DancingCouples, PartyGuests};
use rooftop::{
    ChampagneBar, CocktailTable, JazzCorner, RooftopFloor, RooftopParapet, StringLights,
};
use sky::{DistantHelicopter, MidnightSky, Searchlights};
use skyline::ManhattanSkyline;

use super::super::canvas::PixelCanvas;
use super::MidnightScene;

/// 3D perspective depth tier for rooftop props and party guests.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DepthLayer {
    Midground,
    Foreground,
}

/// Immutable stage view composing the New York midnight sky, Manhattan skyline, rooftop terrace,
/// gorilla cameos, champagne bar, jazz corner, guests, and dancing couples.
pub(super) struct MidnightStage<'a> {
    scene: &'a MidnightScene,
}

impl<'a> MidnightStage<'a> {
    pub(super) const fn new(scene: &'a MidnightScene) -> Self {
        Self { scene }
    }

    /// Composes the complete 3D New York penthouse rooftop Midnight Party frame.
    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        canvas.clear_black();
        MidnightSky::new(frame).draw(canvas);
        Searchlights::new(frame).draw(canvas);
        DistantHelicopter::new(frame).draw(canvas);
        ManhattanSkyline::new(
            frame,
            self.scene.skyscraper_gorilla(),
            self.scene.emergency_pass(),
        )
        .draw(canvas);
        if let Some(peek) = self.scene.parapet_gorilla() {
            peek.draw_behind(canvas, frame);
        }
        RooftopFloor.draw(canvas);
        RooftopParapet.draw(canvas);
        if let Some(peek) = self.scene.parapet_gorilla() {
            peek.draw_hands(canvas);
        }
        StringLights::new(frame).draw(canvas);
        ChampagneBar::new(frame).draw(canvas);
        JazzCorner::new(frame).draw(canvas);
        CocktailTable::new(154, 126, DepthLayer::Midground, frame).draw(canvas);
        PartyGuests::new(DepthLayer::Midground, frame).draw(canvas);
        DancingCouples::new(frame).draw(canvas);
        CocktailTable::new(156, 158, DepthLayer::Foreground, frame).draw(canvas);
        PartyGuests::new(DepthLayer::Foreground, frame).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use badger_compositor::{Color, Framebuffer};

    use super::super::super::canvas::{PixelCanvas, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
    use super::super::super::ScreensaverScene;
    use super::super::{MidnightScene, SkyscraperGorillaPose};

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
    fn renders_dancing_couples_and_gorilla_cameo_on_rooftop() {
        let mut scene = MidnightScene::seeded(0);
        let mut fb_a = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_a);
            scene.draw(&mut canvas);
        }

        // Advance several frames so dancing couples glide & step across the marble floor.
        for _ in 0..12 {
            scene.step();
        }
        let mut fb_b = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_b);
            scene.draw(&mut canvas);
        }

        // Verify pixels in the left-center dance floor region changed due to dancing couples.
        let mut dance_diff = 0u32;
        for y in 120..148 {
            for x in 94..132 {
                if fb_a.get_pixel(x, y) != fb_b.get_pixel(x, y) {
                    dance_diff += 1;
                }
            }
        }
        assert!(
            dance_diff > 20,
            "dancing couples must visibly animate on the rooftop dance floor (diff={dance_diff})"
        );

        // Advance until the colossal gorilla peeks over the back balustrade up to its nose.
        let mut parapet_x = None;
        for _ in 0..400 {
            scene.step();
            if let Some(peek) = scene.parapet_gorilla() {
                if peek.rise() == 64 {
                    parapet_x = Some(peek.x());
                    break;
                }
            }
        }
        let px = parapet_x.expect("gorilla must rise behind the rooftop parapet up to its nose");

        let mut fb_parapet = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_parapet);
            scene.draw(&mut canvas);
        }

        // Colossal gorilla nose pixels must appear right above the balustrade (y=76..96) while the
        // stone parapet (y=96..98) stays cleanly in front of the gorilla's lower face.
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let stone_top = Color::rgb(0x6E, 0x72, 0x8A);
        let mut parapet_nose_pixels = 0u32;
        for y in 76..96 {
            for x in (px - 26) as u32..(px + 26) as u32 {
                if fb_parapet.get_pixel(x, y) == face_skin {
                    parapet_nose_pixels += 1;
                }
            }
        }
        assert!(
            parapet_nose_pixels >= 400,
            "colossal peeking gorilla nose must appear right above the back balustrade (pixels={parapet_nose_pixels})"
        );
        assert_eq!(
            fb_parapet.get_pixel(px as u32, 96),
            stone_top,
            "rooftop parapet rail must occlude the gorilla below its nose"
        );

        // Advance until the gorilla climbs Tower 8 and peeks out from behind its roof up to its nose.
        let mut saw_skyscraper_peek = false;
        for _ in 0..900 {
            scene.step();
            if let Some(climb) = scene.skyscraper_gorilla() {
                if climb.pose() == (SkyscraperGorillaPose::Peeking { rise: 36 }) {
                    saw_skyscraper_peek = true;
                    break;
                }
            }
        }
        assert!(
            saw_skyscraper_peek,
            "gorilla must climb the skyscraper and peek out from behind its roof"
        );

        let mut fb_peek = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_peek);
            scene.draw(&mut canvas);
        }
        let mut nose_pixels = 0u32;
        for y in 34..48 {
            for x in 174..202 {
                if fb_peek.get_pixel(x, y) == face_skin {
                    nose_pixels += 1;
                }
            }
        }
        assert!(
            nose_pixels >= 150,
            "colossal peeking gorilla nose must appear right above Tower 8's roofline (nose_pixels={nose_pixels})"
        );
    }
}
