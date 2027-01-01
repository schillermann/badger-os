//! Zero-heap HUD bar, full-screen phase overlays, banners, rainbow SNES titles,
//! drop-shadow text, and fixed-buffer ASCII number formatting for Super Badger.

use badger_compositor::{Color, GlyphMap, UppercaseAsciiGlyphs};

use crate::engine::SuperBadgerSession;
use crate::entity::{PowerUpKind, ReserveItem};
use crate::level::SURFACE_WIDTH;

use super::sprites::PowerUpArt;
use super::{BLACK, GOLD_HI, GOLD_MID, WHITE};

/// Zero-heap fixed-capacity ASCII byte buffer for HUD and banner formatting.
#[derive(Clone, Copy)]
pub(super) struct FixedText<const N: usize> {
    buf: [u8; N],
}

impl<const N: usize> FixedText<N> {
    pub(super) const fn spaces() -> Self {
        Self { buf: [b' '; N] }
    }

    pub(super) const fn zeros() -> Self {
        Self { buf: [b'0'; N] }
    }

    pub(super) fn put_str(&mut self, offset: usize, text: &str) {
        for (i, &b) in text.as_bytes().iter().enumerate() {
            if offset + i < self.buf.len() {
                self.buf[offset + i] = b;
            }
        }
    }

    pub(super) fn put_u32_padded(&mut self, offset: usize, mut val: u32, digits: usize) {
        for i in 0..digits {
            let pos = offset + digits - 1 - i;
            if pos < self.buf.len() {
                self.buf[pos] = b'0' + (val % 10) as u8;
            }
            val /= 10;
        }
    }

    pub(super) fn put_u32(&mut self, offset: usize, val: u32) {
        let mut tmp = [b'0'; 10];
        let mut n = val;
        let mut len = 0usize;
        loop {
            tmp[len] = b'0' + (n % 10) as u8;
            len += 1;
            n /= 10;
            if n == 0 || len >= tmp.len() {
                break;
            }
        }
        for i in 0..len {
            if offset + i < self.buf.len() {
                self.buf[offset + i] = tmp[len - 1 - i];
            }
        }
    }

    pub(super) fn as_str<'a>(&'a self, fallback: &'a str) -> &'a str {
        core::str::from_utf8(&self.buf).unwrap_or(fallback)
    }

    pub(super) fn as_trimmed<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.as_str(fallback).trim_end()
    }
}

/// Top Super Mario World-style HUD strip with lives, world code, Reserve Item Box,
/// coin counter, timer, and score.
#[derive(Clone, Copy)]
pub(super) struct HudBar<'a> {
    session: &'a SuperBadgerSession,
}

impl<'a> HudBar<'a> {
    pub(super) const fn new(session: &'a SuperBadgerSession) -> Self {
        Self { session }
    }

    pub(super) fn project_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        if y >= 18 {
            return;
        }
        // Subtle translucent dark top scrim for crisp SNES HUD readability.
        if y < 16 {
            for slot in out.iter_mut() {
                *slot = slot.lerp(BLACK, 1, 3);
            }
        }

        // Left: "BADGER X03"
        let mut lives_text = FixedText::<10>::spaces();
        lives_text.put_str(0, "BADGER X");
        lives_text.put_u32_padded(8, u32::from(self.session.lives()), 2);
        let lives_str = lives_text.as_str("BADGER X03");

        // World code: "1-1"
        let world_str = self.session.stage().world_code();

        // Coins: "C:00"
        let mut coin_text = FixedText::<4>::spaces();
        coin_text.put_str(0, "C:");
        coin_text.put_u32_padded(2, u32::from(self.session.coins()), 2);
        let coin_str = coin_text.as_str("C:00");

        // Time: "T:300"
        let mut time_text = FixedText::<5>::spaces();
        time_text.put_str(0, "T:");
        time_text.put_u32_padded(2, u32::from(self.session.time_left()), 3);
        let time_str = time_text.as_str("T:300");

        // Score: 6 digits
        let mut score_text = FixedText::<6>::zeros();
        score_text.put_u32_padded(0, self.session.score().min(999_999), 6);
        let score_str = score_text.as_str("000000");

        let lives_label = ShadowText::new(6, 4, lives_str, Color::rgb(0xFF, 0x64, 0x58));
        let world_label = ShadowText::new(76, 4, world_str, WHITE);
        let coin_label = ShadowText::new(180, 4, coin_str, GOLD_HI);
        let time_label = ShadowText::new(214, 4, time_str, GOLD_MID);
        let score_label = ShadowText::new(276, 4, score_str, WHITE);

        let reserve = self.session.player().reserve;
        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            // SMW Top-Center Reserve Item Box (x = 150..170, y = 1..17).
            if (150..170).contains(&x) && (1..17).contains(&y) {
                let bx = (x - 150) as i32;
                let by = (y - 1) as i32;
                if bx == 0 || bx == 19 || by == 0 || by == 15 {
                    *slot = Color::rgb(0x48, 0x98, 0xFF);
                } else if bx == 1 || bx == 18 || by == 1 || by == 14 {
                    *slot = BLACK;
                } else {
                    *slot = Color::rgb(0x10, 0x18, 0x30);
                    match reserve {
                        ReserveItem::Mushroom => {
                            if let Some(c) =
                                PowerUpArt::new(PowerUpKind::Mushroom, 0).sample(bx - 3, by - 1)
                            {
                                *slot = c;
                            }
                        }
                        ReserveItem::FireFlower => {
                            if let Some(c) =
                                PowerUpArt::new(PowerUpKind::FireFlower, 0).sample(bx - 3, by - 1)
                            {
                                *slot = c;
                            }
                        }
                        ReserveItem::None => {}
                    }
                }
                continue;
            }

            if let Some(c) = lives_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = world_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = coin_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = time_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = score_label.sample(x, y) {
                *slot = c;
            }
        }
    }
}

/// Bold multicolored SNES-style "SUPER BADGER" title plaque and start prompt overlay.
#[derive(Clone, Copy)]
pub(super) struct TitleOverlay {
    tick: u32,
}

impl TitleOverlay {
    pub(super) const fn new(tick: u32) -> Self {
        Self { tick }
    }

    pub(super) fn project_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        let plaque_y0 = 18u32;
        let plaque_y1 = 76u32;
        let plaque_x0 = 36u32;
        let plaque_x1 = 284u32;

        let trimmed = "BADGER LAND - 8 COURSES";
        let label_x = (SURFACE_WIDTH.saturating_sub((trimmed.len() as u32) * 6)) / 2;
        let blink_on = ((self.tick / 16) & 1) == 0;

        let super_title = RainbowTitle::new("SUPER", 115, 25, 3);
        let badger_title = RainbowTitle::new("BADGER", 106, 49, 3);
        let courses_label = ShadowText::new(label_x, 101, trimmed, GOLD_HI);
        let start_prompt = ShadowText::new(94, 126, "PRESS B3 / START TO PLAY", WHITE);
        let controls_hint = ShadowText::new(
            56,
            142,
            "B3:JUMP  B2:SPIN  B4:RUN/FIRE",
            Color::rgb(0xD8, 0xF0, 0xFF),
        );

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            // Wooden/gold-framed SNES title plaque (Mario World style).
            if (plaque_x0..plaque_x1).contains(&x) && (plaque_y0..plaque_y1).contains(&y) {
                let border = x <= plaque_x0 + 2
                    || x + 3 >= plaque_x1
                    || y <= plaque_y0 + 2
                    || y + 3 >= plaque_y1;
                if border {
                    *slot = if x == plaque_x0 || y == plaque_y0 {
                        GOLD_HI
                    } else if x + 1 == plaque_x1 || y + 1 == plaque_y1 {
                        BLACK
                    } else {
                        GOLD_MID
                    };
                } else {
                    *slot = Color::rgb(0x16, 0x26, 0x58).lerp(
                        Color::rgb(0x0C, 0x14, 0x34),
                        y - plaque_y0,
                        plaque_y1 - plaque_y0,
                    );
                }
                // Multicolored scaled SNES letters "SUPER" (scale 3) and "BADGER" (scale 3).
                if let Some(c) = super_title.sample(x, y) {
                    *slot = c;
                } else if let Some(c) = badger_title.sample(x, y) {
                    *slot = c;
                }
            }

            // Stage select pill at y = 96..114.
            if (68..252).contains(&x) && (96..114).contains(&y) {
                let border = x == 68 || x == 251 || y == 96 || y == 113;
                *slot = if border {
                    GOLD_MID
                } else {
                    Color::rgb(0x0E, 0x14, 0x28)
                };
                if let Some(c) = courses_label.sample(x, y) {
                    *slot = c;
                }
            }

            // Blinking start prompt at y = 126..136.
            if blink_on {
                if let Some(c) = start_prompt.sample(x, y) {
                    *slot = c;
                }
            }
            if let Some(c) = controls_hint.sample(x, y) {
                *slot = c;
            }
        }
    }
}

/// Full-screen black intermission card announcing the upcoming stage and remaining lives.
#[derive(Clone, Copy)]
pub(super) struct StageIntroScreen<'a> {
    session: &'a SuperBadgerSession,
}

impl<'a> StageIntroScreen<'a> {
    pub(super) const fn new(session: &'a SuperBadgerSession) -> Self {
        Self { session }
    }

    pub(super) fn project_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        out.fill(BLACK);
        let title = self.session.stage().title();
        let mut world_text = FixedText::<10>::spaces();
        world_text.put_str(0, "WORLD ");
        world_text.put_str(6, self.session.stage().world_code());
        let world_str = world_text.as_str("WORLD 1-1");
        let title_x = (SURFACE_WIDTH.saturating_sub((title.len() as u32) * 6)) / 2;

        let mut lives_text = FixedText::<10>::spaces();
        lives_text.put_str(0, "LIVES X ");
        lives_text.put_u32_padded(8, u32::from(self.session.lives()), 2);
        let lives_str = lives_text.as_str("LIVES X 03");

        let world_label = ShadowText::new(130, 62, world_str, GOLD_HI);
        let title_label = ShadowText::new(title_x, 78, title, WHITE);
        let lives_label = ShadowText::new(130, 102, lives_str, Color::rgb(0xFF, 0x64, 0x58));

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            if let Some(c) = world_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = title_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = lives_label.sample(x, y) {
                *slot = c;
            }
        }
    }
}

/// Full-screen Game Over card with rainbow title and retry prompt.
#[derive(Clone, Copy)]
pub(super) struct GameOverScreen;

impl GameOverScreen {
    pub(super) fn project_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        out.fill(BLACK);
        let title = RainbowTitle::new("GAME OVER", 79, 68, 3);
        let prompt = ShadowText::new(98, 108, "PRESS B3 / START TO RETRY", WHITE);
        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            if let Some(c) = title.sample(x, y) {
                *slot = c;
            } else if let Some(c) = prompt.sample(x, y) {
                *slot = c;
            }
        }
    }
}

/// Gold-framed centered modal banner with title and subtitle text.
#[derive(Clone, Copy)]
pub(super) struct CenteredBanner<'a> {
    title: &'a str,
    subtitle: &'a str,
}

impl<'a> CenteredBanner<'a> {
    pub(super) const fn new(title: &'a str, subtitle: &'a str) -> Self {
        Self { title, subtitle }
    }

    pub(super) fn project_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        if !(64..116).contains(&y) {
            return;
        }
        let title_x = (SURFACE_WIDTH.saturating_sub((self.title.len() as u32) * 6)) / 2;
        let sub_x = (SURFACE_WIDTH.saturating_sub((self.subtitle.len() as u32) * 6)) / 2;
        let title_label = ShadowText::new(title_x, 76, self.title, GOLD_HI);
        let sub_label = ShadowText::new(sub_x, 96, self.subtitle, WHITE);

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            if (44..276).contains(&x) {
                let border = x == 44 || x == 275 || y == 64 || y == 115;
                *slot = if border {
                    GOLD_MID
                } else {
                    Color::rgb(0x0C, 0x12, 0x24)
                };
                if let Some(c) = title_label.sample(x, y) {
                    *slot = c;
                } else if let Some(c) = sub_label.sample(x, y) {
                    *slot = c;
                }
            }
        }
    }
}

/// Scaled multicolored SNES-style uppercase title text with (+2, +2) drop shadow.
#[derive(Clone, Copy)]
pub(super) struct RainbowTitle<'a> {
    text: &'a str,
    origin_x: u32,
    origin_y: u32,
    scale: u32,
}

impl<'a> RainbowTitle<'a> {
    const SNES_COLORS: [Color; 4] = [
        Color::rgb(0xFF, 0x42, 0x38), // Mario Red
        Color::rgb(0xFF, 0xDC, 0x28), // Coin Gold
        Color::rgb(0x48, 0xE0, 0x58), // Yoshi Green
        Color::rgb(0x48, 0xB8, 0xFF), // Sky Blue
    ];

    pub(super) const fn new(text: &'a str, origin_x: u32, origin_y: u32, scale: u32) -> Self {
        Self {
            text,
            origin_x,
            origin_y,
            scale,
        }
    }

    pub(super) fn sample(&self, x: u32, y: u32) -> Option<Color> {
        let char_w = 6 * self.scale;
        let h = 7 * self.scale;
        // Check foreground first, then drop shadow (+2, +2).
        if y >= self.origin_y && y < self.origin_y + h && x >= self.origin_x {
            let rx = x - self.origin_x;
            let idx = (rx / char_w) as usize;
            if let Some(&b) = self.text.as_bytes().get(idx) {
                let col = (rx % char_w) / self.scale;
                let row = (y - self.origin_y) / self.scale;
                if col < 5
                    && UppercaseAsciiGlyphs::new()
                        .glyph(b as char)
                        .is_some_and(|g| g.is_lit(col, row))
                {
                    return Some(Self::SNES_COLORS[idx % Self::SNES_COLORS.len()]);
                }
            }
        }
        let sx = self.origin_x + 2;
        let sy = self.origin_y + 2;
        if y >= sy && y < sy + h && x >= sx {
            let rx = x - sx;
            let idx = (rx / char_w) as usize;
            if let Some(&b) = self.text.as_bytes().get(idx) {
                let col = (rx % char_w) / self.scale;
                let row = (y - sy) / self.scale;
                if col < 5
                    && UppercaseAsciiGlyphs::new()
                        .glyph(b as char)
                        .is_some_and(|g| g.is_lit(col, row))
                {
                    return Some(BLACK);
                }
            }
        }
        None
    }
}

/// Crisp 5×7 uppercase ASCII bitmap text with a 1px black drop shadow.
#[derive(Clone, Copy)]
pub(super) struct ShadowText<'a> {
    origin_x: u32,
    origin_y: u32,
    text: &'a str,
    color: Color,
}

impl<'a> ShadowText<'a> {
    pub(super) const fn new(origin_x: u32, origin_y: u32, text: &'a str, color: Color) -> Self {
        Self {
            origin_x,
            origin_y,
            text,
            color,
        }
    }

    pub(super) fn sample(&self, x: u32, y: u32) -> Option<Color> {
        if self.is_lit_at(x, y, self.origin_x, self.origin_y) {
            return Some(self.color);
        }
        if self.is_lit_at(x, y, self.origin_x + 1, self.origin_y + 1) {
            return Some(BLACK);
        }
        None
    }

    fn is_lit_at(&self, x: u32, y: u32, ox: u32, oy: u32) -> bool {
        if y < oy || y >= oy + 7 || x < ox {
            return false;
        }
        let rx = x - ox;
        let idx = (rx / 6) as usize;
        let col = rx % 6;
        if col >= 5 {
            return false;
        }
        let Some(&byte) = self.text.as_bytes().get(idx) else {
            return false;
        };
        let row = y - oy;
        UppercaseAsciiGlyphs::new()
            .glyph(byte as char)
            .is_some_and(|g| g.is_lit(col, row))
    }
}
