//! Character Select and Round Summary screens plus scaled Badger Chef portraits
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

use crate::engine::{BurntBadgerSession, PlayerSlot};
use crate::model::{ChefCharacter, MAX_PLAYERS};
use crate::sprites::{
    BADGER_DARK, BADGER_LIGHT, BADGER_NOSE, PLAYER_RING_COLORS, TEXT_GOLD, TEXT_GREEN, TEXT_RED,
    TEXT_WHITE,
};

use super::{
    PixelNumber, PixelText, StarBadge, BG_CARD, BG_DARK, BG_PANEL, BORDER_DIM, BORDER_GOLD,
    BORDER_READY, TEXT_MUTED,
};

/// 1–4 player Character Select screen with joinable Badger Chef cards.
#[derive(Clone, Copy)]
pub(super) struct CharacterSelectScreen<'a> {
    session: &'a BurntBadgerSession,
}

impl<'a> CharacterSelectScreen<'a> {
    pub(super) const fn new(session: &'a BurntBadgerSession) -> Self {
        Self { session }
    }

    pub(super) fn sample(&self, px: i32, py: i32) -> Color {
        // Header bar (y = 0..28)
        if py < 28 {
            if py == 27 {
                return BORDER_GOLD;
            }
            if let Some(c) = PixelText::new("BURNT BADGER", 12, 6, TEXT_GOLD).sample(px, py) {
                return c;
            }
            if let Some(c) = PixelText::new("CHOOSE YOUR CHEF", 104, 16, TEXT_WHITE).sample(px, py)
            {
                return c;
            }
            return BG_PANEL;
        }

        // Footer bar (y = 180..200)
        if py >= 180 {
            if py == 180 {
                return BORDER_DIM;
            }
            if let Some(c) =
                PixelText::new("D-PAD:CHEF  B1:JOIN/READY  B2:BACK", 12, 187, TEXT_MUTED)
                    .sample(px, py)
            {
                return c;
            }
            return BG_PANEL;
        }

        // 4 Player cards: width 74, gap 4, margin 6 -> x = 6 + slot * 78, y = 36..172
        for slot_idx in 0..MAX_PLAYERS {
            let cx = 6 + slot_idx as i32 * 78;
            let cy = 36;
            let cw = 74;
            let ch = 136;
            if px >= cx && px < cx + cw && py >= cy && py < cy + ch {
                return PlayerCard::new(slot_idx, self.session.slots()[slot_idx]).sample(
                    px - cx,
                    py - cy,
                    cw,
                    ch,
                );
            }
        }

        // Subtle warm bistro tile pattern background
        if ((px / 16) + (py / 16)) % 2 == 0 {
            Color::rgb(0x18, 0x1D, 0x2B)
        } else {
            BG_DARK
        }
    }
}

/// Individual player card inside the Character Select roster.
#[derive(Clone, Copy)]
struct PlayerCard {
    slot_idx: usize,
    slot: PlayerSlot,
}

impl PlayerCard {
    const fn new(slot_idx: usize, slot: PlayerSlot) -> Self {
        Self { slot_idx, slot }
    }

    fn sample(self, lx: i32, ly: i32, cw: i32, ch: i32) -> Color {
        let ring = PLAYER_RING_COLORS[self.slot_idx];
        let border = if self.slot.ready {
            BORDER_READY
        } else if self.slot.joined {
            ring
        } else {
            BORDER_DIM
        };

        // Card border (2px)
        if lx < 2 || lx >= cw - 2 || ly < 2 || ly >= ch - 2 {
            return border;
        }

        // Top player badge strip (y = 2..18)
        if ly < 18 {
            let tag = match self.slot_idx {
                0 => "P1",
                1 => "P2",
                2 => "P3",
                _ => "P4",
            };
            if let Some(c) = PixelText::new(tag, 31, 7, BG_DARK).sample(lx, ly) {
                return c;
            }
            return if self.slot.joined { ring } else { BORDER_DIM };
        }

        if !self.slot.joined {
            if let Some(c) = PixelText::new("PRESS B1", 13, 62, TEXT_MUTED).sample(lx, ly) {
                return c;
            }
            if let Some(c) = PixelText::new("TO JOIN", 16, 76, TEXT_MUTED).sample(lx, ly) {
                return c;
            }
            return Color::rgb(0x1E, 0x24, 0x34);
        }

        // Portrait frame (x = 13..61, y = 24..72 -> 48x48, scale 3 of 16x16 badger chef)
        if (13..61).contains(&lx) && (24..72).contains(&ly) {
            if let Some(c) = ChefPortrait::new(self.slot.character, 3).sample(lx - 13, ly - 24) {
                return c;
            }
            return Color::rgb(0x1A, 0x20, 0x30);
        }

        // Arrows `<` and `>` next to portrait when not locked
        if !self.slot.ready {
            if let Some(c) = PixelText::new("<", 4, 44, TEXT_GOLD).sample(lx, ly) {
                return c;
            }
            if let Some(c) = PixelText::new(">", 64, 44, TEXT_GOLD).sample(lx, ly) {
                return c;
            }
        }

        // Character name & title
        let name = self.slot.character.name();
        let name_x = (cw - (name.len() as i32 * 6)) / 2;
        if let Some(c) = PixelText::new(name, name_x, 78, TEXT_WHITE).sample(lx, ly) {
            return c;
        }
        let title = self.slot.character.title();
        let title_x = ((cw - (title.len() as i32 * 6)) / 2).max(4);
        if let Some(c) = PixelText::new(title, title_x, 90, TEXT_MUTED).sample(lx, ly) {
            return c;
        }

        // Ready badge (y = 108..128)
        if (8..66).contains(&lx) && (108..128).contains(&ly) {
            let (bg, label) = if self.slot.ready {
                (Color::rgb(0x22, 0x9C, 0x4E), "READY!")
            } else {
                (Color::rgb(0x36, 0x4A, 0x6E), "B1:OK")
            };
            let tx = (cw - (label.len() as i32 * 6)) / 2;
            if let Some(c) = PixelText::new(label, tx, 115, TEXT_WHITE).sample(lx, ly) {
                return c;
            }
            return bg;
        }

        BG_CARD
    }
}

/// Scaled 16×16 Badger Chef character portrait.
#[derive(Clone, Copy)]
struct ChefPortrait {
    character: ChefCharacter,
    scale: i32,
}

impl ChefPortrait {
    const fn new(character: ChefCharacter, scale: i32) -> Self {
        Self { character, scale }
    }

    fn sample(self, dx: i32, dy: i32) -> Option<Color> {
        let u = dx / self.scale;
        let v = dy / self.scale;
        if !(0..16).contains(&u) || !(0..16).contains(&v) {
            return None;
        }
        let pal = self.character.palette();
        // Tall fluffy chef toque (v = 1..5)
        if (1..=5).contains(&v) && (4..=11).contains(&u) {
            if v == 1 && (u == 4 || u == 11) {
                return None;
            }
            return Some(if v == 5 { pal.accent } else { pal.hat });
        }
        // Badger ears (v = 5..6)
        if (5..=6).contains(&v) && (u == 3 || u == 12) {
            return Some(BADGER_DARK);
        }
        // Badger face (v = 6..11, u = 3..12)
        if (6..=11).contains(&v) && (3..=12).contains(&u) {
            if v == 8 && (u == 5 || u == 10) {
                return Some(TEXT_GOLD); // bright eyes
            }
            if v == 10 && (u == 7 || u == 8) {
                return Some(BADGER_NOSE);
            }
            if (u == 5 || u == 6 || u == 9 || u == 10) && v <= 9 {
                return Some(BADGER_DARK);
            }
            return Some(BADGER_LIGHT);
        }
        // Apron shoulders (v = 12..15, u = 2..13)
        if (12..=15).contains(&v) && (2..=13).contains(&u) {
            if v == 12 && (6..=9).contains(&u) {
                return Some(pal.accent);
            }
            return Some(pal.apron);
        }
        None
    }
}

/// Post-shift modal summary card with earned stars, score breakdown, and navigation buttons.
#[derive(Clone, Copy)]
pub(super) struct RoundSummaryScreen<'a> {
    session: &'a BurntBadgerSession,
}

impl<'a> RoundSummaryScreen<'a> {
    pub(super) const fn new(session: &'a BurntBadgerSession) -> Self {
        Self { session }
    }

    pub(super) fn sample(&self, px: i32, py: i32) -> Color {
        // Centered modal card (x = 40..280, y = 20..180)
        if !(40..280).contains(&px) || !(20..180).contains(&py) {
            return BG_DARK;
        }
        let lx = px - 40;
        let ly = py - 20;
        if !(2..238).contains(&lx) || !(2..158).contains(&ly) {
            return BORDER_GOLD;
        }

        let def = self.session.current_level();
        let stars = self.session.last_earned_stars();

        if let Some(c) = PixelText::new("SHIFT COMPLETE!", 74, 10, TEXT_GOLD).sample(lx, ly) {
            return c;
        }
        let name_x = (240 - (def.name.len() as i32 * 6)) / 2;
        if let Some(c) = PixelText::new(def.name, name_x, 22, TEXT_WHITE).sample(lx, ly) {
            return c;
        }

        // 3 Large stars (y = 36..64)
        for s in 0..3 {
            let sx = 64 + s * 44;
            if let Some(c) = StarBadge::new((s as u8) < stars).sample_large(lx - sx, ly - 38) {
                return c;
            }
        }

        // Stats
        if let Some(c) = PixelText::new("SCORE:", 44, 76, TEXT_MUTED).sample(lx, ly) {
            return c;
        }
        if let Some(c) = PixelNumber::new(self.session.score(), 144, 76, TEXT_GOLD).sample(lx, ly) {
            return c;
        }
        if let Some(c) = PixelText::new("SERVED:", 44, 88, TEXT_MUTED).sample(lx, ly) {
            return c;
        }
        if let Some(c) = PixelNumber::new(self.session.orders_served() as u16, 144, 88, TEXT_GREEN)
            .sample(lx, ly)
        {
            return c;
        }
        if let Some(c) = PixelText::new("FAILED:", 44, 100, TEXT_MUTED).sample(lx, ly) {
            return c;
        }
        if let Some(c) =
            PixelNumber::new(self.session.orders_failed() as u16, 144, 100, TEXT_RED).sample(lx, ly)
        {
            return c;
        }
        if let Some(c) = PixelText::new("TOTAL STARS:", 44, 112, TEXT_MUTED).sample(lx, ly) {
            return c;
        }
        if let Some(c) = PixelNumber::new(
            self.session.progress().total_stars() as u16,
            144,
            112,
            TEXT_GOLD,
        )
        .sample(lx, ly)
        {
            return c;
        }

        // Buttons: WORLD MAP (left) vs RETRY (right)
        let retry = self.session.summary_retry_selected();
        if (24..114).contains(&lx) && (130..150).contains(&ly) {
            let bg = if !retry {
                Color::rgb(0x22, 0x9C, 0x4E)
            } else {
                Color::rgb(0x36, 0x42, 0x5C)
            };
            if let Some(c) = PixelText::new("WORLD MAP", 42, 137, TEXT_WHITE).sample(lx, ly) {
                return c;
            }
            return bg;
        }
        if (126..216).contains(&lx) && (130..150).contains(&ly) {
            let bg = if retry {
                Color::rgb(0xD8, 0x6A, 0x22)
            } else {
                Color::rgb(0x36, 0x42, 0x5C)
            };
            if let Some(c) = PixelText::new("RETRY", 156, 137, TEXT_WHITE).sample(lx, ly) {
                return c;
            }
            return bg;
        }

        BG_PANEL
    }
}
