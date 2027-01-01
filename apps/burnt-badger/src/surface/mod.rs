//! Zero-allocation procedural [`MediaSurfaceSource`] surface and declarative [`GameHud`]
//! publisher for **Burnt Badger** (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

mod kitchen;
mod menus;
mod overworld;

use badger_abi::LanguageTag;
use badger_compositor::{
    Color, GameHud, GlyphMap, HudOverlay, HudText, MediaSurfaceSource, PunctuationGlyphs,
    UppercaseAsciiGlyphs,
};

use crate::engine::BurntBadgerSession;
use crate::levels::{SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::model::GamePhase;
use crate::sprites::{TEXT_GOLD, TEXT_WHITE};

use self::kitchen::KitchenView;
use self::menus::{CharacterSelectScreen, RoundSummaryScreen};
use self::overworld::OverworldMap;

/// Stable [`MediaSurfaceSource`] surface identifier for Burnt Badger (`"BURN"`).
pub const BURNT_BADGER_SURFACE_ID: u32 = 0x4255_524E;

// Core palette constants shared across screens.
pub(super) const BG_DARK: Color = Color::rgb(0x16, 0x1A, 0x26);
pub(super) const BG_PANEL: Color = Color::rgb(0x22, 0x28, 0x3A);
pub(super) const BG_CARD: Color = Color::rgb(0x2B, 0x33, 0x48);
pub(super) const BORDER_DIM: Color = Color::rgb(0x46, 0x52, 0x70);
pub(super) const BORDER_READY: Color = Color::rgb(0x36, 0xDC, 0x74);
pub(super) const BORDER_GOLD: Color = Color::rgb(0xFF, 0xCC, 0x32);
pub(super) const TEXT_MUTED: Color = Color::rgb(0x9C, 0xAC, 0xC8);

impl MediaSurfaceSource for BurntBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BURNT_BADGER_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BG_DARK;
        }
        let px = x as i32;
        let py = y as i32;

        match self.phase() {
            GamePhase::CharacterSelect => CharacterSelectScreen::new(self).sample(px, py),
            GamePhase::WorldMap => OverworldMap::new(self).sample(px, py),
            GamePhase::Kitchen => KitchenView::new(self).sample(px, py),
            GamePhase::Paused => PauseModal
                .sample(px, py)
                .unwrap_or_else(|| PauseModal::dim(KitchenView::new(self).sample(px, py))),
            GamePhase::RoundSummary => RoundSummaryScreen::new(self).sample(px, py),
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BURNT_BADGER_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty();
        if self.phase() == GamePhase::Paused {
            let title = match self.language() {
                LanguageTag::DE => "PAUSE",
                _ => "PAUSED",
            };
            return Some(hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(title),
                accent: TEXT_GOLD,
            }));
        }
        Some(hud)
    }
}

/// Centered pause modal overlay and dimmed backdrop helper.
#[derive(Clone, Copy)]
struct PauseModal;

impl PauseModal {
    fn sample(self, px: i32, py: i32) -> Option<Color> {
        if !(80..240).contains(&px) || !(72..128).contains(&py) {
            return None;
        }
        let lx = px - 80;
        let ly = py - 72;
        if !(2..158).contains(&lx) || !(2..54).contains(&ly) {
            return Some(BORDER_GOLD);
        }
        if let Some(c) = PixelText::new("PAUSED", 62, 14, TEXT_GOLD).sample(lx, ly) {
            return Some(c);
        }
        if let Some(c) = PixelText::new("B1:RESUME  B2:MAP", 28, 32, TEXT_WHITE).sample(lx, ly) {
            return Some(c);
        }
        Some(BG_PANEL)
    }

    const fn dim(c: Color) -> Color {
        Color::rgb(c.red() / 3, c.green() / 3, c.blue() / 3)
    }
}

/// Immutable 5×7 bitmap label positioned at `(x0, y0)`.
#[derive(Clone, Copy)]
pub(super) struct PixelText<'a> {
    text: &'a str,
    x0: i32,
    y0: i32,
    color: Color,
}

impl<'a> PixelText<'a> {
    pub(super) const fn new(text: &'a str, x0: i32, y0: i32, color: Color) -> Self {
        Self {
            text,
            x0,
            y0,
            color,
        }
    }

    pub(super) fn sample(self, px: i32, py: i32) -> Option<Color> {
        let rel_x = px - self.x0;
        let rel_y = py - self.y0;
        if rel_x < 0 || !(0..7).contains(&rel_y) {
            return None;
        }
        let idx = (rel_x / 6) as usize;
        let gx = (rel_x % 6) as u32;
        if gx >= 5 {
            return None;
        }
        let ch = self.text.as_bytes().get(idx).copied()? as char;
        let glyph = PunctuationGlyphs::new(UppercaseAsciiGlyphs::new()).glyph(ch)?;
        if glyph.is_lit(gx, rel_y as u32) {
            Some(self.color)
        } else {
            None
        }
    }
}

/// Immutable decimal integer label positioned at `(x0, y0)`.
#[derive(Clone, Copy)]
pub(super) struct PixelNumber {
    value: u16,
    x0: i32,
    y0: i32,
    color: Color,
}

impl PixelNumber {
    pub(super) const fn new(value: u16, x0: i32, y0: i32, color: Color) -> Self {
        Self {
            value,
            x0,
            y0,
            color,
        }
    }

    pub(super) fn sample(self, px: i32, py: i32) -> Option<Color> {
        let mut buf = [b'0'; 5];
        let mut n = self.value;
        let mut len = 0usize;
        if n == 0 {
            len = 1;
        } else {
            let mut tmp = [0u8; 5];
            while n > 0 && len < 5 {
                tmp[len] = b'0' + (n % 10) as u8;
                n /= 10;
                len += 1;
            }
            for i in 0..len {
                buf[i] = tmp[len - 1 - i];
            }
        }
        let s = core::str::from_utf8(&buf[..len]).ok()?;
        PixelText::new(s, self.x0, self.y0, self.color).sample(px, py)
    }

    pub(super) fn sample_two_digits(self, px: i32, py: i32) -> Option<Color> {
        let v = self.value % 100;
        let buf = [b'0' + (v / 10) as u8, b'0' + (v % 10) as u8];
        let s = core::str::from_utf8(&buf).ok()?;
        PixelText::new(s, self.x0, self.y0, self.color).sample(px, py)
    }
}

/// Mini 7×7 and large 24×24 campaign rating star glyphs.
#[derive(Clone, Copy)]
pub(super) struct StarBadge {
    lit: bool,
}

impl StarBadge {
    pub(super) const fn new(lit: bool) -> Self {
        Self { lit }
    }

    pub(super) fn sample_mini(self, dx: i32, dy: i32) -> Option<Color> {
        if !(0..7).contains(&dx) || !(0..7).contains(&dy) {
            return None;
        }
        let mask = [0b00100, 0b00100, 0b11111, 0b01110, 0b01010];
        if (1..=5).contains(&dy)
            && (1..=5).contains(&dx)
            && ((mask[(dy - 1) as usize] >> (5 - dx)) & 1) != 0
        {
            return Some(if self.lit { TEXT_GOLD } else { BORDER_DIM });
        }
        None
    }

    pub(super) fn sample_large(self, dx: i32, dy: i32) -> Option<Color> {
        if !(0..24).contains(&dx) || !(0..24).contains(&dy) {
            return None;
        }
        let u = dx / 4;
        let v = dy / 4;
        let mask = [0b001100, 0b001100, 0b111111, 0b011110, 0b011110, 0b110011];
        if (0..6).contains(&u) && (0..6).contains(&v) && ((mask[v as usize] >> (5 - u)) & 1) != 0 {
            return Some(if self.lit {
                TEXT_GOLD
            } else {
                Color::rgb(0x38, 0x42, 0x58)
            });
        }
        None
    }
}
