//! Pure `#![no_std]`, zero-heap retro pixel-art (`320 × 180`) stage for the Badger Arcade
//! U-Bahn Station Party screensaver:
//! - Vaulted underground ceiling, fluorescent tubes, tiled station wall, blue U-Bahn stripe,
//!   backlit posters, hanging digital LED departure board, recessed rails, and trackside signal
//! - Yellow three-car German U-Bahn train with animated sliding double doors and passenger
//!   silhouettes inside the illuminated windows
//! - Concrete foreground platform with yellow safety line, benches, and pulsing party boombox
//! - Depth-sorted dancing/boarding commuters (plus Badger mascot cameos) and the uniformed
//!   railway attendant (*Bahnbediensteter*) holding up the white-and-green departure sign.

mod actors;
mod station;
mod train;

use badger_compositor::Framebuffer;

use crate::screensaver::canvas::PixelCanvas;

use super::SubwayScene;
use actors::{PlatformCrowd, StationAttendant};
use station::{StationBackdrop, StationPlatform, TunnelPortals, PARTY_ACCENTS};
use train::SubwayTrain;

/// Immutable stage view composing the U-Bahn station, train, platform party crowd, and attendant.
pub(super) struct SubwayStage<'a> {
    scene: &'a SubwayScene,
}

impl<'a> SubwayStage<'a> {
    pub(super) const fn new(scene: &'a SubwayScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        let party_live = self.scene.is_party_live();
        let accent = PARTY_ACCENTS[(self.scene.boombox_color_idx() as usize) % PARTY_ACCENTS.len()];

        canvas.clear_black();
        StationBackdrop::new(
            frame,
            self.scene.phase(),
            self.scene.next_train_minutes(),
            self.scene.signal_go(),
            party_live,
            accent,
        )
        .draw(canvas);

        if self.scene.is_train_visible() {
            SubwayTrain::new(
                self.scene.train_x(),
                self.scene.door_open(),
                self.scene.boarded_count(),
                frame,
            )
            .draw(canvas);
        }

        TunnelPortals::new().draw(canvas);

        StationPlatform::new(frame, party_live, self.scene.boombox_on_floor(), accent).draw(canvas);

        PlatformCrowd::new(
            frame,
            self.scene.guests(),
            self.scene.boombox_on_floor(),
            party_live,
            accent,
        )
        .draw(canvas);

        StationAttendant::new(self.scene.attendant_pose(), frame).draw(canvas);
    }
}
