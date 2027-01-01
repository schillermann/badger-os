//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art stage for the
//! Badger Arcade Tokyo Rain & Neon Ramen Stand screensaver:
//! - Rainy midnight indigo sky with distant Shinjuku skyline & elevated Shinkansen viaduct
//! - Narrow Tokyo neon alleyway buildings with glowing vertical Japanese signs & power lines
//! - Cozy warm-lit wooden ramen yatai (street stall) with swaying red chochin paper lanterns,
//!   fluttering crimson noren curtains, animated ramen chef, steaming broth pot & bowls, and
//!   a late-night customer on a wooden stool
//! - Playful stray alley cat & little Badger mascot visitor cameos sniffing the ramen counter,
//!   pedestrians walking past under colorful umbrellas, shimmering neon reflections on wet
//!   asphalt with puddle ripples, and slanted two-layer rain streaks.

mod skyline;
mod street;
mod yatai;

use badger_compositor::Framebuffer;

use crate::screensaver::canvas::PixelCanvas;

use super::{AlleyEvent, TokyoScene};
use skyline::{NeonAlley, NightSky, PowerLines, ShinjukuSkyline, ShinkansenViaduct};
use street::{AlleyCameo, RainStreaks, UmbrellaPedestrian, WetStreet};
use yatai::{RamenSteam, RamenYatai};

/// Immutable stage view composing the rainy Tokyo skyline, neon alley, ramen yatai, and street.
pub(super) struct TokyoStage<'a> {
    scene: &'a TokyoScene,
}

impl<'a> TokyoStage<'a> {
    pub(super) const fn new(scene: &'a TokyoScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        let event = self.scene.event;

        canvas.clear_black();
        NightSky::new().draw(canvas);
        ShinjukuSkyline::new(frame).draw(canvas);
        ShinkansenViaduct::new(event).draw(canvas);
        NeonAlley::new(frame).draw(canvas);
        PowerLines::new(frame).draw(canvas);
        WetStreet::new(frame, &self.scene.ripples).draw(canvas);
        RamenYatai::new(frame, self.scene.chef_pose(), event).draw(canvas);
        RamenSteam::new(&self.scene.steam, event).draw(canvas);

        match event {
            AlleyEvent::CounterVisitor {
                age,
                max_age,
                is_badger,
            } => AlleyCameo::new(age, max_age, is_badger, frame).draw(canvas),
            AlleyEvent::UmbrellaWalk { x, color_idx, .. } => {
                UmbrellaPedestrian::new(x, color_idx, frame).draw(canvas);
            }
            AlleyEvent::ElevatedTrain { .. } | AlleyEvent::WokFlare { .. } => {}
        }

        RainStreaks::new(frame).draw(canvas);
    }
}
