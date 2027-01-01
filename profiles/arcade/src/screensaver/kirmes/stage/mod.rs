//! Pure `#![no_std]`, zero-heap retro pixel-art (`320 × 180`) stage for the Badger Arcade
//! Kirmes (German Funfair / Volksfest) screensaver:
//! - Twilight-to-midnight summer sky with twinkling stars, crescent moon, and sweeping spotlights
//! - Giant rotating illuminated Ferris wheel (*Riesenrad*) with 12 upright glowing gondolas
//! - Classic red-and-cream striped carousel (*Karussell*) with bobbing horses & freefall tower
//! - Illuminated background rollercoaster ridge (*Achterbahn*) and overhead fairy-light garlands
//! - Midway stalls (Zuckerwatte, Badger Prize Booth / Losbude, Bratwurst & Brezel grill with steam)
//! - Strolling visitors with cotton candy & balloons plus waving Badger mascot cameos.

mod midway;
mod rides;

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{PixelCanvas, SkyBands, VIRTUAL_WIDTH};

use super::{KirmesEvent, KirmesScene};
use midway::{
    BadgerMascot, BalloonCluster, CobblestoneMidway, FairyLights, MidwayCrowd, MidwayStalls,
};
use rides::{Carousel, FerrisWheel, FreefallTower, RollercoasterRidge, SparklerBurst};

/// Deep twilight-to-midnight fairground night sky gradient (`y = 0..112`, 8 bands of 14 px).
const SKY_BANDS: [Color; 8] = [
    Color::rgb(0x07, 0x08, 0x18),
    Color::rgb(0x0A, 0x0C, 0x22),
    Color::rgb(0x0F, 0x11, 0x2E),
    Color::rgb(0x16, 0x16, 0x3C),
    Color::rgb(0x1E, 0x1A, 0x46),
    Color::rgb(0x28, 0x1E, 0x4C),
    Color::rgb(0x34, 0x22, 0x4E),
    Color::rgb(0x40, 0x26, 0x4C),
];

/// Twinkling summer night stars `(x, y, phase)`.
const STARS: [(i32, i32, u32); 20] = [
    (12, 10, 0),
    (36, 20, 4),
    (62, 8, 9),
    (96, 14, 2),
    (128, 10, 7),
    (152, 22, 11),
    (176, 12, 5),
    (204, 18, 13),
    (234, 9, 3),
    (262, 20, 8),
    (294, 12, 14),
    (310, 28, 6),
    (22, 38, 10),
    (142, 36, 1),
    (194, 34, 12),
    (248, 36, 4),
    (168, 48, 9),
    (216, 46, 2),
    (132, 56, 7),
    (306, 48, 15),
];

/// Festive fairground marquee & fairy-light bulb palette.
const BULB_PALETTE: [Color; 6] = [
    Color::rgb(0xFF, 0xD8, 0x38), // Warm Gold
    Color::rgb(0xFF, 0x3B, 0x62), // Ruby Red
    Color::rgb(0x28, 0xEE, 0xFF), // Electric Cyan
    Color::rgb(0x4C, 0xFF, 0x7A), // Emerald Green
    Color::rgb(0xFF, 0x66, 0xDC), // Cotton-Candy Pink
    Color::rgb(0xFF, 0x8E, 0x26), // Warm Amber
];

/// Gondola shell colors for the 12 Ferris wheel cabins and rollercoaster cars.
const GONDOLA_COLORS: [Color; 6] = [
    Color::rgb(0xE8, 0x30, 0x52),
    Color::rgb(0x24, 0xB8, 0xE8),
    Color::rgb(0xF5, 0xB8, 0x24),
    Color::rgb(0x36, 0xC8, 0x6A),
    Color::rgb(0xD8, 0x44, 0xC4),
    Color::rgb(0xFF, 0x72, 0x28),
];

/// 64-step unit circle cosine table scaled by 256 (`cos(2π·i/64) * 256`).
struct Circle64;

impl Circle64 {
    const COS_TABLE: [i32; 64] = [
        256, 255, 251, 245, 237, 226, 213, 198, 181, 162, 142, 121, 98, 74, 50, 25, 0, -25, -50,
        -74, -98, -121, -142, -162, -181, -198, -213, -226, -237, -245, -251, -255, -256, -255,
        -251, -245, -237, -226, -213, -198, -181, -162, -142, -121, -98, -74, -50, -25, 0, 25, 50,
        74, 98, 121, 142, 162, 181, 198, 213, 226, 237, 245, 251, 255,
    ];

    #[inline]
    const fn cos(idx: usize) -> i32 {
        Self::COS_TABLE[idx & 63]
    }

    #[inline]
    const fn sin(idx: usize) -> i32 {
        Self::COS_TABLE[idx.wrapping_sub(16) & 63]
    }
}

/// Immutable stage view composing the Kirmes night sky, illuminated rides, midway stalls, and crowd.
pub(super) struct KirmesStage<'a> {
    scene: &'a KirmesScene,
}

impl<'a> KirmesStage<'a> {
    pub(super) const fn new(scene: &'a KirmesScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;

        canvas.clear_black();
        FairgroundSky::new(frame).draw(canvas);
        RollercoasterRidge::new(frame, self.scene.active_event).draw(canvas);
        if let Some(KirmesEvent::SparklerBurst {
            cx,
            cy,
            age,
            palette,
        }) = self.scene.active_event
        {
            SparklerBurst::new(cx, cy, age, palette).draw(canvas);
        }
        FerrisWheel::new(frame).draw(canvas);
        Carousel::new(frame).draw(canvas);
        FreefallTower::new(frame, self.scene.drop_tower_height()).draw(canvas);
        FairyLights::new(frame).draw(canvas);
        MidwayStalls::new(frame, &self.scene.grill_puffs).draw(canvas);
        CobblestoneMidway::new(frame).draw(canvas);
        MidwayCrowd::new(frame, &self.scene.visitors).draw(canvas);

        match self.scene.active_event {
            Some(KirmesEvent::BadgerStroll {
                x,
                from_left,
                wave_ticks,
            }) => BadgerMascot::new(x, from_left, wave_ticks, frame).draw(canvas),
            Some(KirmesEvent::BalloonRelease { base_x, y, age }) => {
                BalloonCluster::new(base_x, y, age).draw(canvas);
            }
            _ => {}
        }
    }
}

/// Twilight-to-midnight summer fairground sky with sweeping searchlights, twinkling stars, and moon.
struct FairgroundSky {
    frame: u32,
}

impl FairgroundSky {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SkyBands::new(0, 14, &SKY_BANDS).draw(canvas);

        // Warm fairground horizon glow (`y = 104..122`).
        canvas.rect(
            0,
            104,
            VIRTUAL_WIDTH as i32,
            18,
            Color::rgb(0x4C, 0x28, 0x4A),
        );

        // Sweeping fairground searchlight beams rising from behind the rides.
        let sweep_a = ((self.frame / 2) as usize) & 63;
        let sweep_b = ((self.frame / 2 + 24) as usize) & 63;
        let dx_a = (Circle64::cos(sweep_a) * 44) / 256;
        let dx_b = (Circle64::cos(sweep_b) * 48) / 256;
        for step in 0..48 {
            let y = 106 - step * 2;
            if y < 0 {
                break;
            }
            let width = 2 + step / 7;
            let xa = 148 + (dx_a * step) / 28;
            let xb = 212 + (dx_b * step) / 28;
            let c_a = if step < 26 {
                Color::rgb(0x36, 0x48, 0x6A)
            } else {
                Color::rgb(0x22, 0x30, 0x4E)
            };
            let c_b = if step < 26 {
                Color::rgb(0x4E, 0x32, 0x5C)
            } else {
                Color::rgb(0x32, 0x22, 0x44)
            };
            canvas.rect(xa - width / 2, y, width, 2, c_a);
            canvas.rect(xb - width / 2, y, width, 2, c_b);
        }

        // Twinkling stars in upper night sky.
        for &(sx, sy, phase) in &STARS {
            let twinkle = (self.frame / 5 + phase) % 10;
            let color = match twinkle {
                0 => Color::rgb(0xFF, 0xFA, 0xE2),
                1 | 2 => Color::rgb(0xB8, 0xC8, 0xF0),
                _ => Color::rgb(0x66, 0x72, 0xA4),
            };
            canvas.px(sx, sy, color);
        }

        // Warm golden crescent moon on upper right sky (`x = 248, y = 16`).
        let moon = Color::rgb(0xFF, 0xEA, 0x9C);
        canvas.rect(246, 14, 7, 7, moon);
        canvas.rect(247, 13, 5, 9, moon);
        canvas.rect(245, 15, 9, 5, moon);
        // Bite out the crescent shadow using the matching sky band color.
        canvas.rect(249, 13, 5, 6, SKY_BANDS[1]);
        canvas.rect(250, 14, 5, 5, SKY_BANDS[1]);
    }
}
