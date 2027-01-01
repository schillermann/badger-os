//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art stage for the
//! Badger Arcade Big-Top Circus screensaver (`Zirkusmanege & begeisterte Zuschauer`):
//! - Classic red-and-ivory striped big-top tent canopy, bunting garlands, fairy lights,
//!   and overhead swinging trapeze ([`tent::BigTop`])
//! - Curved 3-tier amphitheater grandstands packed with 36 lively, cheering spectators
//!   ([`grandstand::Grandstand`])
//! - Grand oval sawdust circus ring (`Zirkusmanege`) with sweeping golden spotlights
//!   ([`tent::SawdustRing`], [`tent::SpotlightBeams`])
//! - Rotating live circus acts ([`acts::RingPerformers`]), floating spectator cheer bursts,
//!   and fluttering confetti cannons.

mod acts;
mod grandstand;
mod tent;

use badger_compositor::{Color, Framebuffer};

use acts::RingPerformers;
use grandstand::Grandstand;
use tent::{BigTop, SawdustRing, SpotlightBeams};

use super::super::canvas::PixelCanvas;
use super::{CheerBurst, CheerIcon, CircusAct, CircusScene, ConfettiPiece, MAX_CONFETTI};

// Shared Big-Top & Manege Palette
const TENT_RED: Color = Color::rgb(0xC6, 0x1E, 0x2E);
const TENT_RED_DARK: Color = Color::rgb(0x98, 0x14, 0x22);
const TENT_CREAM: Color = Color::rgb(0xF6, 0xE8, 0xCA);
const TENT_CREAM_SHADE: Color = Color::rgb(0xDC, 0xC8, 0xA4);
const TENT_GOLD: Color = Color::rgb(0xFF, 0xCE, 0x3E);
const TENT_GOLD_DARK: Color = Color::rgb(0xC8, 0x8E, 0x1E);
const SAWDUST_BASE: Color = Color::rgb(0xDF, 0xAF, 0x5E);
const SAWDUST_DEEP: Color = Color::rgb(0xBA, 0x82, 0x36);

/// Festive pennant / confetti / juggling ball colors.
const FESTIVE_COLORS: [Color; 6] = [
    Color::rgb(0xFF, 0x38, 0x4E), // Circus Crimson
    Color::rgb(0xFF, 0xD6, 0x36), // Spotlight Gold
    Color::rgb(0x24, 0xD8, 0xF4), // Electric Cyan
    Color::rgb(0x38, 0xE2, 0x6C), // Emerald Green
    Color::rgb(0xC8, 0x58, 0xFF), // Royal Violet
    Color::rgb(0xFF, 0x88, 0x24), // Carnival Orange
];

/// Diverse spectator & performer skin tones.
const SKIN_TONES: [Color; 5] = [
    Color::rgb(0xF6, 0xC8, 0xA4),
    Color::rgb(0xE8, 0xB0, 0x86),
    Color::rgb(0xC8, 0x8A, 0x5E),
    Color::rgb(0x9A, 0x5E, 0x3C),
    Color::rgb(0xF0, 0xBA, 0x92),
];

/// Immutable stage view composing the big-top tent, amphitheater grandstands, sawdust Manege,
/// sweeping spotlights, live ring performers, spectator cheer icons, and fluttering confetti.
pub(super) struct CircusStage<'a> {
    scene: &'a CircusScene,
}

impl<'a> CircusStage<'a> {
    pub(super) const fn new(scene: &'a CircusScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        canvas.clear_black();
        BigTop::new(frame).draw(canvas);
        Grandstand::new(
            frame,
            self.scene.is_wave_active(),
            self.scene.crowd_excitement() >= 76,
        )
        .draw(canvas);
        SawdustRing::new(
            frame,
            matches!(self.scene.act, CircusAct::GrandFinale { .. }),
        )
        .draw(canvas);
        SpotlightBeams::new(frame).draw(canvas);
        RingPerformers::new(self.scene.act, frame).draw(canvas);
        for burst in &self.scene.cheers {
            burst.draw(canvas);
        }
        ConfettiShower::new(&self.scene.confetti, frame).draw(canvas);
    }
}

impl CheerBurst {
    /// Draws a floating spectator cheer icon (`*`, `!`, ♥) rising above the grandstands.
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        if !self.is_active() {
            return;
        }
        let x = i32::from(self.x);
        let y = i32::from(self.y) - (i32::from(self.age) / 2);
        let color = FESTIVE_COLORS[(self.color_idx as usize) % FESTIVE_COLORS.len()];

        match self.icon {
            CheerIcon::Star => {
                canvas.rect(x - 2, y, 5, 1, color);
                canvas.rect(x, y - 2, 1, 5, color);
                canvas.px(x, y, TENT_CREAM);
            }
            CheerIcon::Exclaim => {
                canvas.rect(x, y - 3, 2, 4, color);
                canvas.rect(x, y + 2, 2, 2, TENT_CREAM);
            }
            CheerIcon::Heart => {
                let heart = Color::rgb(0xFF, 0x3E, 0x66);
                canvas.px(x - 1, y - 1, heart);
                canvas.px(x + 1, y - 1, heart);
                canvas.rect(x - 2, y, 5, 2, heart);
                canvas.rect(x - 1, y + 2, 3, 1, heart);
                canvas.px(x, y + 3, heart);
            }
        }
    }
}

/// Fluttering multi-color circus confetti pieces drifting across the big-top tent.
struct ConfettiShower<'a> {
    pieces: &'a [ConfettiPiece; MAX_CONFETTI],
    frame: u32,
}

impl<'a> ConfettiShower<'a> {
    const fn new(pieces: &'a [ConfettiPiece; MAX_CONFETTI], frame: u32) -> Self {
        Self { pieces, frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for (idx, piece) in self.pieces.iter().enumerate() {
            if !piece.active {
                continue;
            }
            let x = piece.x_fp >> 8;
            let y = piece.y_fp >> 8;
            let color = FESTIVE_COLORS[(piece.color_idx as usize) % FESTIVE_COLORS.len()];
            let (w, h) = if ((self.frame as usize + idx) % 2) == 0 {
                (2, 1)
            } else {
                (1, 2)
            };
            canvas.rect(x, y, w, h, color);
        }
    }
}
