//! Super Badger hero sprite sheets (Small & Super/Fire idle, run, and jump poses)
//! and shared badger fur/outfit color palette.

use badger_compositor::Color;

use crate::entity::{Facing, Player, PowerState};

use super::{BLACK, GOLD_HI, WHITE};

/// Shared Super Badger character color palette mapping ASCII art codes to RGB pixels.
#[derive(Clone, Copy)]
pub(super) struct BadgerPalette {
    scarf: Color,
    overalls: Color,
}

impl BadgerPalette {
    pub(super) const fn classic() -> Self {
        Self {
            scarf: Color::rgb(0xE8, 0x28, 0x28),
            overalls: Color::rgb(0x24, 0x58, 0xE0),
        }
    }

    fn for_player(player: Player, tick: u32) -> Self {
        // Rainbow palette cycle when Star Power is active!
        let rainbow_palette = if player.star_ticks > 0 {
            Some(match (tick / 2) % 4 {
                0 => Color::rgb(0xFF, 0xE0, 0x30),
                1 => Color::rgb(0x40, 0xF0, 0x78),
                2 => Color::rgb(0x48, 0xC8, 0xFF),
                _ => Color::rgb(0xFF, 0x58, 0xC0),
            })
        } else {
            None
        };

        let (scarf, overalls) = match (rainbow_palette, player.power) {
            (Some(star), _) => (star, WHITE),
            // Fire Badger: blazing orange-gold hero scarf + crimson overalls (high contrast vs white badger fur!).
            (None, PowerState::Fire) => {
                (Color::rgb(0xFF, 0x88, 0x18), Color::rgb(0xE8, 0x28, 0x28))
            }
            (None, _) => (Color::rgb(0xE8, 0x28, 0x28), Color::rgb(0x24, 0x58, 0xE0)),
        };
        Self { scarf, overalls }
    }

    pub(super) fn sample(&self, ch: u8) -> Option<Color> {
        match ch {
            b'K' => Some(BLACK),
            b'D' => Some(Color::rgb(0x1E, 0x22, 0x2E)), // Charcoal badger eye-mask, ear base, paws
            b'G' => Some(Color::rgb(0x78, 0x82, 0x94)), // Silver-grey grizzled badger fur
            b'L' => Some(Color::rgb(0xB8, 0xC2, 0xD2)), // Light silver fur highlight
            b'W' => Some(WHITE), // White badger blaze, cheek, ear tips, tail tip
            b'E' => Some(Color::rgb(0xFF, 0xFF, 0xFF)), // Bright eye glint inside black mask
            b'N' => Some(Color::rgb(0x10, 0x12, 0x18)), // Glossy black button nose
            b'C' => Some(self.scarf), // Hero scarf & shirt sleeves
            b'H' => Some(self.scarf.lerp(WHITE, 1, 3)), // Scarf highlight
            b'O' => Some(self.overalls), // Classic hero overalls
            b'S' => Some(self.overalls.lerp(BLACK, 1, 3)), // Overalls shading
            b'Y' => Some(GOLD_HI), // Gold overall buttons
            _ => None,
        }
    }
}

/// Animated Small and Super/Fire Super Badger hero sprite projected onto a scanline.
#[derive(Clone, Copy)]
pub(super) struct BadgerHeroSprite {
    player: Player,
    tick: u32,
}

impl BadgerHeroSprite {
    // 20×16 Small Super Badger sprites (facing Right):
    // white-tipped black ears, silver-grey nape, white forehead blaze, bold black eye-mask stripe,
    // tapered white snout with black nose, red hero scarf, blue overalls, fluffy grey-white tail.
    const SMALL_IDLE: [&[u8; 20]; 16] = [
        b"....KK...KK.........",
        b"...KWWK.KWWK........",
        b"...KDDKKKDDKK.......",
        b"..KGGDDWWWWWKK......",
        b".KGGWDDDDDDDWWKK....",
        b".KGGWWDDDDEDWWWWKK..",
        b"..KGWWWWDDDDWWWNKK..",
        b"...KGGWWWWWWWWWKK...",
        b"...KKCCCCCCCCCK.....",
        b"...KCCCOYOYOCCK.....",
        b"....KKCOOOOCKK......",
        b".KKK.KOOOOOOK.......",
        b"KWWGKKOOOOOOK.......",
        b".KKGGKOOOOOK........",
        b"...KKKDDKKDDK.......",
        b".....KKKK.KKKK......",
    ];
    const SMALL_RUN: [&[u8; 20]; 16] = [
        b"....KK...KK.........",
        b"...KWWK.KWWK........",
        b"...KDDKKKDDKK.......",
        b"..KGGDDWWWWWKK......",
        b".KGGWDDDDDDDWWKK....",
        b".KGGWWDDDDEDWWWWKK..",
        b"..KGWWWWDDDDWWWNKK..",
        b"...KGGWWWWWWWWWKK...",
        b"..KKCCCCCCCCCCK.....",
        b".KHHCCCOYOYOCDK.....",
        b".KKK.KCOOOOCKK......",
        b"KWWGKKOOOOOOK.......",
        b".KKGGKOOOOOOK.......",
        b"...KKKOOOKOOOK......",
        b"..KDDKK..KKDDDK.....",
        b"..KKKK....KKKKK.....",
    ];
    const SMALL_JUMP: [&[u8; 20]; 16] = [
        b"....KK...KK.........",
        b"...KWWK.KWWK........",
        b"...KDDKKKDDKK.......",
        b"..KGGDDWWWWWKK......",
        b".KGGWDDDDDDDWWKK....",
        b".KGGWWDDDDEDWWWWKK..",
        b"..KGWWWWDDDDWWWNKK..",
        b"...KGGWWWWWWWWWKK...",
        b"..KKCCCCCCCCCCKK....",
        b".KHHCCCOYOYOCCDK....",
        b"..KK.KCOOOOCKKK.....",
        b".KKK.KOOOOOOK.......",
        b"KWWGKKOOOOOOOK......",
        b".KKGGKOOOKKDDK......",
        b"...KKKDDK.KKKK......",
        b".....KKKK...........",
    ];

    // 20×24 Super / Fire Badger sprites (facing Right):
    const SUPER_IDLE: [&[u8; 20]; 24] = [
        b"....KKK...KKK.......",
        b"...KWWWK.KWWWK......",
        b"...KDDDK.KDDDK......",
        b"..KGGDDKKKDDKKK.....",
        b".KGLGDDDWWWWWKK.....",
        b".KGGWDDDDDDDDWWKK...",
        b".KGGWWDDDDDEDDWWWKK.",
        b".KGGWWWDDDDKDDWWWNK.",
        b"..KGGWWWDDDDDWWWNKK.",
        b"..KGGGWWWWWWWWWWKK..",
        b"...KKGGWWWWWWWWKK...",
        b"..KKCCCCCCCCCCKK....",
        b".KHHCCCOOOOCCCK.....",
        b"..KKKCCOYOYOCDK.....",
        b"....KCCOOOOOCDK.....",
        b"....KCCOOOOOCK......",
        b".KKKK.KOOOOOCK......",
        b"KWWGGKKOOOOOOK......",
        b"KWWGGGKOOOOOOK......",
        b".KKGGKKOOOOOOK......",
        b"...KK.KOOSSOOOK.....",
        b"......KOOOKOOOK.....",
        b".....KDDDK.KDDDK....",
        b".....KKKKK.KKKKK....",
    ];
    const SUPER_RUN: [&[u8; 20]; 24] = [
        b"....KKK...KKK.......",
        b"...KWWWK.KWWWK......",
        b"...KDDDK.KDDDK......",
        b"..KGGDDKKKDDKKK.....",
        b".KGLGDDDWWWWWKK.....",
        b".KGGWDDDDDDDDWWKK...",
        b".KGGWWDDDDDEDDWWWKK.",
        b".KGGWWWDDDDKDDWWWNK.",
        b"..KGGWWWDDDDDWWWNKK.",
        b"..KGGGWWWWWWWWWWKK..",
        b"...KKGGWWWWWWWWKK...",
        b".KKKCCCCCCCCCCKK....",
        b"KHHHCCCOOOOCCCDK....",
        b".KKKKCCOYOYOCCDK....",
        b"....KCCOOOOOCKK.....",
        b".KKKK.KOOOOOCK......",
        b"KWWGGKKOOOOOOK......",
        b"KWWGGGKOOOOOOK......",
        b".KKGGKKOOOOOOK......",
        b"...KK.KOOSSOOOK.....",
        b"....KKOOK..KOOK.....",
        b"....KKOOK..KOOK.....",
        b"...KDDDK....KDDDK...",
        b"...KKKKK....KKKKK...",
    ];
    const SUPER_JUMP: [&[u8; 20]; 24] = [
        b"....KKK...KKK.......",
        b"...KWWWK.KWWWK......",
        b"...KDDDK.KDDDK......",
        b"..KGGDDKKKDDKKK.....",
        b".KGLGDDDWWWWWKK.....",
        b".KGGWDDDDDDDDWWKK...",
        b".KGGWWDDDDDEDDWWWKK.",
        b".KGGWWWDDDDKDDWWWNK.",
        b"..KGGWWWDDDDDWWWNKK.",
        b"..KGGGWWWWWWWWWWKK..",
        b"...KKGGWWWWWWWWKK...",
        b".KKKCCCCCCCCCCKKK...",
        b"KHHHCCCOOOOCCCDDK...",
        b".KKKKCCOYOYOCCKK....",
        b"....KCCOOOOOCK......",
        b"....KCCOOOOOCK......",
        b".KKKK.KOOOOOCK......",
        b"KWWGGKKOOOOOOK......",
        b"KWWGGGKOOOOOOOK.....",
        b".KKGGKKOOSSOOOK.....",
        b"...KK.KOOK.KDDDK....",
        b".....KDDDK.KKKKK....",
        b".....KKKKK..........",
        b"....................",
    ];

    pub(super) const fn new(player: Player, tick: u32) -> Self {
        Self { player, tick }
    }

    pub(super) fn project_row(&self, cam_x: i32, x_start: u32, world_y: i32, out: &mut [Color]) {
        let is_super = self.player.height_px() >= 20;
        let visual_h = if is_super { 24 } else { 16 };
        // Extend 2px above the hitbox top so the rounded white-tipped badger ears stand proud,
        // while keeping the paws flush on the ground at `player.y_px() + player.height_px()`.
        let ly = world_y - (self.player.y_px() - 2);
        if !(0..visual_h).contains(&ly) {
            return;
        }
        // 20px visual sprite centered on 12px hitbox (4px tail margin on left, 4px snout margin on right).
        let sx0 = self.player.x_px() - cam_x - 4;
        let row_x0 = x_start as i32;
        let row_x1 = row_x0 + (out.len() as i32);
        let c0 = sx0.max(row_x0);
        let c1 = (sx0 + 20).min(row_x1);

        let palette = BadgerPalette::for_player(self.player, self.tick);
        let flip_x = if self.player.spinning {
            ((self.tick / 2) & 1) == 1
        } else {
            self.player.facing == Facing::Left
        };
        let stride = if !self.player.on_ground {
            2
        } else if self.player.vx_q8.abs() > 40 {
            ((self.player.anim_ticks / 4) % 2) as i32
        } else {
            0
        };

        let pose = BadgerPose::new(is_super, palette, stride);
        for sx in c0..c1 {
            let raw_lx = sx - sx0;
            let lx = if flip_x { 19 - raw_lx } else { raw_lx };
            if let Some(c) = pose.sample(lx, ly) {
                out[(sx - row_x0) as usize] = c;
            }
        }
    }
}

/// Resolved Super Badger pose frame (size, outfit palette, and stride animation index).
#[derive(Clone, Copy)]
struct BadgerPose {
    is_super: bool,
    palette: BadgerPalette,
    stride: i32,
}

impl BadgerPose {
    const fn new(is_super: bool, palette: BadgerPalette, stride: i32) -> Self {
        Self {
            is_super,
            palette,
            stride,
        }
    }

    fn sample(&self, lx: i32, ly: i32) -> Option<Color> {
        if !(0..20).contains(&lx) {
            return None;
        }
        let ch = if self.is_super {
            if !(0..24).contains(&ly) {
                return None;
            }
            let sprite = match self.stride {
                1 => &BadgerHeroSprite::SUPER_RUN,
                2 => &BadgerHeroSprite::SUPER_JUMP,
                _ => &BadgerHeroSprite::SUPER_IDLE,
            };
            sprite[ly as usize][lx as usize]
        } else {
            if !(0..16).contains(&ly) {
                return None;
            }
            let sprite = match self.stride {
                1 => &BadgerHeroSprite::SMALL_RUN,
                2 => &BadgerHeroSprite::SMALL_JUMP,
                _ => &BadgerHeroSprite::SMALL_IDLE,
            };
            sprite[ly as usize][lx as usize]
        };
        self.palette.sample(ch)
    }
}
