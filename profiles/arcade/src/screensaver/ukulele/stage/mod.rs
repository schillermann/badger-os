//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art stage for the
//! Badger Arcade Hawaiian Ukulele Beach screensaver:
//! - Golden tropical sunset sky with pastel Hawaiian rainbow, glowing setting sun, and distant
//!   volcano silhouette ([`sunset::TropicalSunset`])
//! - Shimmering Pacific lagoon waves and leaping dolphins ([`lagoon::PacificOcean`],
//!   [`super::DolphinJump`])
//! - Warm sandy beach flanked by swaying coconut palm trees, beach crab, beach mat, and a
//!   flickering beachside tiki torch ([`beach`])
//! - Centerpiece cheerful plump man in a floral aloha shirt and flower lei sitting cross-legged
//!   on a beach mat, happily strumming a wooden soprano ukulele ([`performer::UkulelePerformer`])
//!   with floating musical notes and ocean-breeze hibiscus petals.

mod beach;
mod lagoon;
mod performer;
mod sunset;

use badger_compositor::{Color, Framebuffer};

use beach::{BeachCrab, BeachMat, PalmGrove, SandyBeach, TikiTorch};
use lagoon::PacificOcean;
use performer::UkulelePerformer;
use sunset::TropicalSunset;

use super::super::canvas::{scale_color, PixelCanvas, Wave16, VIRTUAL_WIDTH};
use super::{FloatingNote, IslandEvent, UkuleleScene};

/// Colors for floating musical notes rising from the ukulele.
const NOTE_COLORS: [Color; 4] = [
    Color::rgb(0xFF, 0xEE, 0x7A), // Warm gold
    Color::rgb(0x78, 0xF4, 0xFF), // Lagoon cyan
    Color::rgb(0xFF, 0x9E, 0xB8), // Hibiscus pink
    Color::rgb(0xFF, 0xFA, 0xE8), // Pearl cream
];

/// Immutable stage view composing the Hawaiian sunset, lagoon, beach, performer, notes, and petals.
pub(super) struct UkuleleStage<'a> {
    scene: &'a UkuleleScene,
}

impl<'a> UkuleleStage<'a> {
    pub(super) const fn new(scene: &'a UkuleleScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        let event = self.scene.event;
        canvas.clear_black();
        TropicalSunset::new(frame, event).draw(canvas);
        PacificOcean::new(frame, event).draw(canvas);
        for &dolphin in &self.scene.dolphins {
            dolphin.draw(canvas);
        }
        SandyBeach.draw(canvas);
        BeachCrab::new(frame).draw(canvas);
        TikiTorch::new(frame, event).draw(canvas);
        PalmGrove::new(frame, event).draw(canvas);
        BeachMat.draw(canvas);
        UkulelePerformer::new(frame, self.scene.strum_pose()).draw(canvas);
        for note in &self.scene.notes {
            note.draw(canvas, frame);
        }
        BreezePetals::new(frame, event).draw(canvas);
    }
}

impl FloatingNote {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        if !self.is_active() {
            return;
        }
        let sway = Wave16::STANDARD.at((frame / 4) as usize + usize::from(self.age / 3)) / 2;
        let nx = i32::from(self.x) + sway;
        let ny = i32::from(self.y);

        // Fade smoothly near the end of its rise.
        let rem = self.max_age.saturating_sub(self.age);
        let brightness: u16 = if rem < 12 { (rem * 256) / 12 } else { 256 };
        let base = NOTE_COLORS[(self.color_idx as usize) % NOTE_COLORS.len()];
        let col = scale_color(base, brightness);

        if self.double_note {
            // Beamed eighth note pair (`♫`).
            canvas.rect(nx, ny, 2, 2, col);
            canvas.rect(nx + 4, ny - 1, 2, 2, col);
            canvas.rect(nx + 1, ny - 4, 1, 5, col);
            canvas.rect(nx + 5, ny - 5, 1, 5, col);
            canvas.rect(nx + 1, ny - 5, 5, 1, col);
        } else {
            // Single flagged eighth note (`♪`).
            canvas.rect(nx, ny, 2, 2, col);
            canvas.rect(nx + 1, ny - 4, 1, 5, col);
            canvas.px(nx + 2, ny - 4, col);
            canvas.px(nx + 3, ny - 3, col);
        }
    }
}

/// Drifting hibiscus petals carried across the beach during an ocean breeze event.
struct BreezePetals {
    frame: u32,
    event: IslandEvent,
}

impl BreezePetals {
    const fn new(frame: u32, event: IslandEvent) -> Self {
        Self { frame, event }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let IslandEvent::OceanBreeze { age, .. } = self.event else {
            return;
        };
        let petal_colors = [
            Color::rgb(0xFF, 0x7A, 0xA8),
            Color::rgb(0xFF, 0xEA, 0x74),
            Color::rgb(0xFF, 0xFA, 0xEC),
        ];
        for i in 0..8i32 {
            let px = (i * 43 + i32::from(age) * 3) % (VIRTUAL_WIDTH as i32);
            let py =
                104 + (i * 11) % 58 + Wave16::STANDARD.at((self.frame / 3) as usize + i as usize);
            let col = petal_colors[(i as usize) % petal_colors.len()];
            canvas.rect(px, py, 2, 1, col);
        }
    }
}
