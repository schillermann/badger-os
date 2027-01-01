//! Foreground Badger skier sprite with ground shadow, carving snow spray, and crash tumble.

use badger_compositor::Color;

use crate::engine::BadgerAlpineSession;

use super::{ACCENT_GOLD, EDGE_RED, HALF_W, SNOW_SHADOW};

/// Expressive foreground Badger skier value object including airborne shadow and snow spray.
pub(super) struct SkierSprite<'a> {
    session: &'a BadgerAlpineSession,
    skier_y: i32,
    tick: u32,
}

impl<'a> SkierSprite<'a> {
    pub(super) const fn new(session: &'a BadgerAlpineSession, skier_y: i32, tick: u32) -> Self {
        Self {
            session,
            skier_y,
            tick,
        }
    }

    pub(super) fn is_active_at(&self, py: i32) -> bool {
        (self.skier_y - 34..=self.skier_y + 16).contains(&py) || (164..=176).contains(&py)
    }

    pub(super) fn sample(&self, px: i32, py: i32) -> Option<Color> {
        // Blink briefly while recovering from a crash.
        if self.session.invuln_timer() > 0
            && ((self.tick / 3) & 1) == 1
            && self.session.crash_timer() == 0
        {
            return None;
        }

        let lean = i32::from(self.session.lean_q8());
        let lean_px = lean >> 5; // -8..=+8 px body lean

        // 1. Ground shadow directly below the skier (stays on the snow when jumping!).
        if let Some(c) = self.sample_ground_shadow(px, py) {
            return Some(c);
        }

        // 2. Dynamic white snow spray kicking out opposite the carving direction!
        if let Some(c) = self.sample_snow_spray(px, py, lean) {
            return Some(c);
        }

        // 3. Crash tumble pose.
        if self.session.crash_timer() > 0 {
            return self.sample_crash_tumble(px, py);
        }

        let tuck = self.session.is_tucking();
        let crouch = if tuck { 5 } else { 0 };
        let dx = px - HALF_W;
        let dy = py - self.skier_y;

        // 4. Twin carving skis (angled with lean, tipped up when airborne).
        if let Some(c) = self.sample_skis(dx, dy, lean_px) {
            return Some(c);
        }

        // 5. Ski boots & dark racing pants.
        let body_dx = dx - (lean_px * (-dy).max(0)) / 22;
        if (-11 + crouch..=-1).contains(&dy) && (1..=5).contains(&body_dx.abs()) {
            return Some(Color::rgb(0x1E, 0x28, 0x42));
        }

        // 6. Red & gold alpine racing jacket torso and ski poles.
        if let Some(c) = self.sample_torso(body_dx, dy, tuck, crouch) {
            return Some(c);
        }

        // 7. Badger skier helmet & iconic black-and-white badger stripes!
        self.sample_head(body_dx, dy, crouch)
    }

    fn sample_ground_shadow(&self, px: i32, py: i32) -> Option<Color> {
        if (py - 170).abs() <= 4 {
            let shadow_rx = if self.session.is_airborne() { 11 } else { 15 };
            let sdx = px - HALF_W;
            let sdy = py - 170;
            if sdx * sdx * 4 + sdy * sdy * 40 <= shadow_rx * shadow_rx * 4 {
                return Some(SNOW_SHADOW);
            }
        }
        None
    }

    fn sample_snow_spray(&self, px: i32, py: i32, lean: i32) -> Option<Color> {
        if !self.session.is_airborne() && self.session.crash_timer() == 0 && lean.abs() > 64 {
            let spray_side = if lean > 0 { -1 } else { 1 };
            let sdx = (px - (HALF_W + spray_side * 12)).abs();
            let sdy = py - (self.skier_y + 2);
            if sdx <= 10 && (-10..=4).contains(&sdy) {
                let h = ((px * 31 + py * 17 + (self.tick as i32) * 13) & 15) as u32;
                if h < 4 && (sdx + sdy.abs()) <= 11 {
                    return Some(Color::rgb(0xFF, 0xFF, 0xFF));
                }
            }
        }
        None
    }

    fn sample_crash_tumble(&self, px: i32, py: i32) -> Option<Color> {
        let dx = px - HALF_W;
        let dy = py - (self.skier_y - 6);
        if dx * dx + dy * dy <= 144 {
            let spin = ((dx + dy + (self.tick as i32) * 3) & 7) < 4;
            return Some(if spin {
                Color::rgb(0xF6, 0xF8, 0xFC)
            } else {
                Color::rgb(0x22, 0x28, 0x36)
            });
        }
        None
    }

    fn sample_skis(&self, dx: i32, dy: i32, lean_px: i32) -> Option<Color> {
        let ski_top = -4;
        let ski_bot = if self.session.is_airborne() { 6 } else { 10 };
        if (ski_top..=ski_bot).contains(&dy) {
            let ski_shift = (dy * lean_px) / 10;
            let left_ski = -5 + ski_shift;
            let right_ski = 5 + ski_shift;
            if (dx - left_ski).abs() <= 1 || (dx - right_ski).abs() <= 1 {
                return Some(if dy <= ski_top + 2 {
                    ACCENT_GOLD
                } else {
                    Color::rgb(0x1C, 0x24, 0x34)
                });
            }
        }
        None
    }

    fn sample_torso(&self, body_dx: i32, dy: i32, tuck: bool, crouch: i32) -> Option<Color> {
        let torso_top = -22 + crouch;
        let torso_bot = -10 + crouch;
        if (torso_top..=torso_bot).contains(&dy) {
            let half_w = if tuck { 8 } else { 7 };
            if body_dx.abs() <= half_w {
                if body_dx.abs() <= 2 {
                    return Some(Color::rgb(0xF6, 0xF8, 0xFC)); // white racing bib
                }
                if dy == torso_top + 2 || dy == torso_bot - 1 {
                    return Some(ACCENT_GOLD);
                }
                return Some(EDGE_RED);
            }
            // Ski poles extending outward from arms.
            if (body_dx.abs() == half_w + 3 || body_dx.abs() == half_w + 4) && dy >= torso_top + 3 {
                return Some(Color::rgb(0xC8, 0xD4, 0xE4));
            }
        }
        None
    }

    fn sample_head(&self, body_dx: i32, dy: i32, crouch: i32) -> Option<Color> {
        let head_cy = -27 + crouch;
        let hdx = body_dx;
        let hdy = dy - head_cy;
        if hdx * hdx + hdy * hdy <= 42 {
            // White center blaze with dark charcoal badger eye stripes.
            if hdx.abs() <= 2 {
                return Some(Color::rgb(0xF6, 0xF8, 0xFC));
            }
            if hdx.abs() <= 5 {
                return Some(Color::rgb(0x20, 0x26, 0x34));
            }
            return Some(Color::rgb(0xE8, 0xEE, 0xF6));
        }
        // Cute rounded badger ears peeking above helmet.
        if (-8..=-5).contains(&hdy) && (hdx.abs() == 4 || hdx.abs() == 5) {
            return Some(Color::rgb(0xF6, 0xF8, 0xFC));
        }
        None
    }
}
