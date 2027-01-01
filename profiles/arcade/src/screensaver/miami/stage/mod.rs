//! Pure `#![no_std]`, zero-heap retro pixel-art stage for the Badger Arcade Miami Sunset
//! Convertible screensaver: vibrant Miami Vice sunset sky, striped outrun sun, scrolling Art Deco
//! skyline, shimmering Atlantic ocean, leaping dolphins, speedboats, banner seaplanes, swaying
//! palms, fast coastal highway, and a cherry-red convertible driven by a woman whose long hair
//! streams and ripples in the ocean breeze.

mod backdrop;
mod events;
mod street;

use badger_compositor::Framebuffer;

use backdrop::{AtlanticOcean, MiamiSkyline, OutrunSun, SunsetSky};
use street::{Convertible, OceanDrive, SpeedPosts};

use super::super::canvas::PixelCanvas;
use super::MiamiScene;

/// Immutable stage view composing the Miami sunset sky, skyline, ocean, coastal events,
/// Ocean Drive promenade & highway, and cherry-red convertible.
pub(super) struct MiamiStage<'a> {
    scene: &'a MiamiScene,
}

impl<'a> MiamiStage<'a> {
    pub(super) const fn new(scene: &'a MiamiScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        canvas.clear_black();
        SunsetSky::new(frame).draw(canvas);
        OutrunSun::new().draw(canvas);
        self.scene.sky_action.draw(canvas, frame);
        MiamiSkyline::new(frame).draw(canvas);
        AtlanticOcean::new(frame).draw(canvas);
        self.scene.ocean_action.draw(canvas, frame);
        OceanDrive::new(frame).draw(canvas);
        Convertible::new(frame).draw(canvas);
        SpeedPosts::new(frame).draw(canvas);
    }
}
