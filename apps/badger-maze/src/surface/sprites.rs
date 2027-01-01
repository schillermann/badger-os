//! Immutable actor and bonus sprite value objects for Badger Maze
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

use crate::engine::{BadgerMazeSession, GamePhase};
use crate::ghost::{Ghost, GhostMode};
use crate::maze::Direction;

use super::BG_COLOR;

const BADGER_WHITE: Color = Color::rgb(246, 248, 252);
const BADGER_DARK: Color = Color::rgb(34, 40, 54);
const BADGER_NOSE: Color = Color::rgb(18, 20, 28);
const BADGER_EYE: Color = Color::rgb(255, 224, 96);
const EYE_WHITE: Color = Color::rgb(250, 252, 255);
const EYE_PUPIL: Color = Color::rgb(18, 44, 170);
const CHERRY_RED: Color = Color::rgb(236, 44, 58);
const CHERRY_SHINE: Color = Color::rgb(255, 210, 214);
const CHERRY_STEM: Color = Color::rgb(78, 214, 96);

const SPRITE_SIZE: usize = 15;
const SPRITE_RADIUS: i16 = (SPRITE_SIZE / 2) as i16;
const SPRITE_MAX: usize = SPRITE_SIZE - 1;

/// 15×15 right-facing Pac-Badger Classic (Variant A) sprite frames:
/// `W` = white fur, `D` = dark eye stripe / inner ear, `N` = nose, `E` = golden eye, `.` = transparent.
const PAC_BADGER_CLOSED: [&[u8; SPRITE_SIZE]; SPRITE_SIZE] = [
    b"...WWW.........",
    b"..WDDWWWWW.....",
    b"..WWDDDDWWWW...",
    b"..WWDDDDDDWWW..",
    b".WWWDDDDEEDWWW.",
    b".WWWDDDDDDWWWW.",
    b".WWWWWWDDDDDWN.",
    b".WWWWWWWWWWWNN.",
    b".WWWWWWWWWWWWW.",
    b".WWWWWWWWWWWWW.",
    b"..WWWWWWWWWWW..",
    b"..WWWWWWWWWWW..",
    b"...WWWWWWWWW...",
    b".....WWWWW.....",
    b"...............",
];

const PAC_BADGER_HALF: [&[u8; SPRITE_SIZE]; SPRITE_SIZE] = [
    b"...WWW.........",
    b"..WDDWWWWW.....",
    b"..WWDDDDWWWW...",
    b"..WWDDDDDDWWW..",
    b".WWWDDDDEEDWWW.",
    b".WWWDDDDDDWWWW.",
    b".WWWWWWDDDDDWN.",
    b".WWWWWWW.......",
    b".WWWWWW........",
    b".WWWWWWWWW.....",
    b"..WWWWWWWWWW...",
    b"..WWWWWWWWWWW..",
    b"...WWWWWWWWW...",
    b".....WWWWW.....",
    b"...............",
];

const PAC_BADGER_OPEN: [&[u8; SPRITE_SIZE]; SPRITE_SIZE] = [
    b"...WWW.........",
    b"..WDDWWWWW.....",
    b"..WWDDDDWWWW...",
    b"..WWDDDDDDWWW..",
    b".WWWDDDDEEDWWW.",
    b".WWWDDDDDDWWWN.",
    b".WWWWWWDD......",
    b".WWWWW.........",
    b".WWWWW.........",
    b".WWWWWW........",
    b"..WWWWWWW......",
    b"..WWWWWWWWWW...",
    b"...WWWWWWWWW...",
    b".....WWWWW.....",
    b"...............",
];

/// Typed color pair for frightened ghosts (replaces naked `flash_fright: bool`).
#[derive(Clone, Copy)]
pub(super) struct FrightPalette {
    body: Color,
    face: Color,
}

impl FrightPalette {
    const BLUE: Self = Self {
        body: Color::rgb(34, 68, 255),
        face: Color::rgb(255, 224, 200),
    };
    const FLASH: Self = Self {
        body: Color::rgb(240, 244, 255),
        face: Color::rgb(230, 56, 56),
    };

    pub(super) const fn for_timer(frightened_ticks: u16, tick: u32) -> Self {
        if frightened_ticks == 0 || frightened_ticks > 80 {
            Self::BLUE
        } else if ((tick / 6) & 1) == 0 {
            Self::FLASH
        } else {
            Self::BLUE
        }
    }
}

/// Immutable side-profile Pac-Badger sprite value object.
#[derive(Clone, Copy)]
pub(super) struct BadgerSprite {
    phase: GamePhase,
    tick: u32,
    dir: Direction,
}

impl BadgerSprite {
    pub(super) const fn new(phase: GamePhase, tick: u32, dir: Direction) -> Self {
        Self { phase, tick, dir }
    }

    pub(super) fn sample(self, dx: i16, dy: i16) -> Option<Color> {
        if dx.abs() > SPRITE_RADIUS || dy.abs() > SPRITE_RADIUS {
            return None;
        }
        let x = (dx + SPRITE_RADIUS) as usize;
        let y = (dy + SPRITE_RADIUS) as usize;
        let (sx, sy) = match self.dir {
            Direction::Right => (x, y),
            Direction::Left => (SPRITE_MAX - x, y),
            Direction::Up => (SPRITE_MAX - y, x),
            Direction::Down => (y, SPRITE_MAX - x),
        };
        let grid = match self.phase {
            GamePhase::Ready { .. } | GamePhase::LevelClear { .. } | GamePhase::GameOver => {
                &PAC_BADGER_CLOSED
            }
            _ => match (self.tick / 3) & 3 {
                0 => &PAC_BADGER_CLOSED,
                1 | 3 => &PAC_BADGER_HALF,
                _ => &PAC_BADGER_OPEN,
            },
        };
        match grid[sy][sx] {
            b'W' => Some(BADGER_WHITE),
            b'D' => Some(BADGER_DARK),
            b'N' => Some(BADGER_NOSE),
            b'E' => Some(BADGER_EYE),
            _ => None,
        }
    }
}

/// Player actor projection handling both live Pac-Badger chomping and dying shrink animation.
#[derive(Clone, Copy)]
pub(super) struct PlayerActor<'a> {
    session: &'a BadgerMazeSession,
}

impl<'a> PlayerActor<'a> {
    pub(super) const fn new(session: &'a BadgerMazeSession) -> Self {
        Self { session }
    }

    pub(super) fn sample(&self, px: i16, py: i16) -> Option<Color> {
        let dx = px - self.session.player_pos().x();
        let dy = py - self.session.player_pos().y();
        if let GamePhase::Dying { ticks_left } = self.session.phase() {
            if dx.abs() > SPRITE_RADIUS || dy.abs() > SPRITE_RADIUS {
                return None;
            }
            let dist_sq = i32::from(dx) * i32::from(dx) + i32::from(dy) * i32::from(dy);
            return (dist_sq <= i32::from(ticks_left.min(44))).then_some(BADGER_WHITE);
        }
        BadgerSprite::new(
            self.session.phase(),
            self.session.tick_counter(),
            self.session.player_dir(),
        )
        .sample(dx, dy)
    }
}

/// Scuttling maze bug (ghost) sprite across Chase/Scatter, Frightened, and Eyes modes.
#[derive(Clone, Copy)]
pub(super) struct MazeBug {
    ghost: Ghost,
    tick: u32,
    fright: FrightPalette,
}

impl MazeBug {
    pub(super) const fn new(ghost: Ghost, tick: u32, fright: FrightPalette) -> Self {
        Self {
            ghost,
            tick,
            fright,
        }
    }

    pub(super) fn sample(self, px: i16, py: i16) -> Option<Color> {
        let dx = px - self.ghost.pos().x();
        let dy = py - self.ghost.pos().y();
        if dx.abs() > 7 || dy.abs() > 7 {
            return None;
        }

        let mode = self.ghost.mode();
        if mode == GhostMode::Eyes {
            return BugEyes::new(self.ghost.dir()).sample(dx, dy);
        }

        let adx = dx.abs();
        let stride = ((self.tick / 4) & 1) as i16;
        let is_fright = mode == GhostMode::Frightened;
        let base_color = if is_fright {
            self.fright.body
        } else {
            self.ghost.kind().color()
        };
        let trim = base_color.lerp(BG_COLOR, 1, 2);
        let highlight = base_color.lerp(EYE_WHITE, 1, 3);

        // Antennae above the bug's head (tucked when frightened).
        if !is_fright {
            if (dy == -5 && adx == 2) || (dy == -6 && adx == 3) {
                return Some(trim);
            }
            if dy == -7 && adx == 4 {
                return Some(highlight);
            }
        } else if dy == -5 && adx == 2 {
            return Some(self.fright.face);
        }

        // Six animated scuttling legs (3 per side).
        if adx == 6 || adx == 7 {
            let (front_y, mid_y, back_y) = (-1 + stride, 2 - stride, 5 - stride);
            let on_leg = (adx == 6 && (dy == front_y || dy == mid_y || dy == back_y))
                || (adx == 7 && (dy == front_y - 1 || dy == mid_y || dy == back_y + 1));
            if on_leg {
                return Some(if is_fright { self.fright.face } else { trim });
            }
        }

        // Rounded oval bug shell (`dx in -5..=5`, `dy in -4..=6`).
        let cy = dy - 1;
        let in_shell = adx <= 5
            && (-4..=6).contains(&dy)
            && ((dx as i32) * (dx as i32) * 6 + (cy as i32) * (cy as i32) * 5 <= 158);
        if !in_shell {
            return None;
        }

        if is_fright {
            if (dy == -2 || dy == -1) && (dx == -3 || dx == -2 || dx == 2 || dx == 3) {
                return Some(self.fright.face);
            }
            let zig = if ((dx + 4) & 1) == 0 { 2 } else { 3 };
            if dy == zig && (-3..=3).contains(&dx) {
                return Some(self.fright.face);
            }
            return Some(self.fright.body);
        }

        if let Some(eye) = BugEyes::new(self.ghost.dir()).sample(dx, dy) {
            return Some(eye);
        }
        if (dy == 0 && adx <= 4) || (dx == 0 && (0..=5).contains(&dy)) {
            return Some(trim);
        }
        if (dx == -3 || dx == 2) && dy == 2 {
            return Some(highlight);
        }
        Some(base_color)
    }
}

/// Directional pair of eyes shared by active and returning-home maze bugs.
#[derive(Clone, Copy)]
struct BugEyes {
    dir: Direction,
}

impl BugEyes {
    const fn new(dir: Direction) -> Self {
        Self { dir }
    }

    fn sample(self, dx: i16, dy: i16) -> Option<Color> {
        let look_x = self.dir.dx();
        let look_y = self.dir.dy();

        for eye_cx in [-3i16, 3i16] {
            let ex = dx - eye_cx;
            let ey = dy + 2;
            if ex.abs() <= 2 && ey.abs() <= 2 && (ex.abs() + ey.abs() <= 3) {
                let px = ex - look_x;
                let py = ey - look_y;
                if px.abs() <= 1 && py.abs() <= 1 && (px == 0 || py == 0) {
                    return Some(EYE_PUPIL);
                }
                return Some(EYE_WHITE);
            }
        }
        None
    }
}

/// Bonus cherry sprite placed on `FRUIT_TILE`.
#[derive(Clone, Copy)]
pub(super) struct BonusCherry;

impl BonusCherry {
    pub(super) fn sample(self, lx: u8, ly: u8) -> Option<Color> {
        let d1 = (i16::from(lx) - 5).pow(2) + (i16::from(ly) - 11).pow(2);
        let d2 = (i16::from(lx) - 11).pow(2) + (i16::from(ly) - 12).pow(2);
        if (lx == 4 && ly == 10) || (lx == 10 && ly == 11) {
            return Some(CHERRY_SHINE);
        }
        if d1 <= 9 || d2 <= 9 {
            return Some(CHERRY_RED);
        }
        if (ly == 3 && (7..=9).contains(&lx))
            || (ly == 4 && (lx == 7 || lx == 9))
            || (ly == 5 && (lx == 6 || lx == 9))
            || (ly == 6 && (lx == 6 || lx == 10))
            || (ly == 7 && (lx == 5 || lx == 10))
            || (ly == 8 && (lx == 5 || lx == 11))
        {
            return Some(CHERRY_STEM);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pac_badger_chomp_cycle_and_mouth_orientation() {
        // Ready and GameOver stay closed regardless of tick.
        let ready = BadgerSprite::new(GamePhase::Ready { ticks_left: 20 }, 6, Direction::Right);
        assert_eq!(ready.sample(5, 0), Some(BADGER_NOSE));
        let over = BadgerSprite::new(GamePhase::GameOver, 6, Direction::Right);
        assert_eq!(over.sample(5, 0), Some(BADGER_NOSE));

        // Playing cycles Closed (0) -> Half (3) -> Open (6) -> Half (9).
        let closed = BadgerSprite::new(GamePhase::Playing, 0, Direction::Right);
        let half = BadgerSprite::new(GamePhase::Playing, 3, Direction::Right);
        let open = BadgerSprite::new(GamePhase::Playing, 6, Direction::Right);
        let closing = BadgerSprite::new(GamePhase::Playing, 9, Direction::Right);
        assert_eq!(closed.sample(5, 0), Some(BADGER_NOSE));
        assert_eq!(half.sample(5, 0), None);
        assert_eq!(open.sample(5, 0), None);
        assert_eq!(open.sample(0, 0), None);
        assert_eq!(half.sample(0, 0), Some(BADGER_WHITE));
        assert_eq!(closing.sample(0, 0), Some(BADGER_WHITE));
        assert_eq!(open.sample(-4, 0), Some(BADGER_WHITE));

        // Closed snout and open mouth rotate cleanly across all 4 cardinal directions.
        for (dir, snout, back) in [
            (Direction::Right, (5, 0), (-4, 0)),
            (Direction::Left, (-5, 0), (4, 0)),
            (Direction::Up, (0, -5), (0, 4)),
            (Direction::Down, (0, 5), (0, -4)),
        ] {
            let spr_closed = BadgerSprite::new(GamePhase::Playing, 0, dir);
            let spr_open = BadgerSprite::new(GamePhase::Playing, 6, dir);
            assert_eq!(spr_closed.sample(snout.0, snout.1), Some(BADGER_NOSE));
            assert_eq!(spr_open.sample(snout.0, snout.1), None);
            assert_eq!(spr_open.sample(back.0, back.1), Some(BADGER_WHITE));
        }

        // Out-of-bounds offsets return None without panicking.
        assert_eq!(open.sample(8, 0), None);
        assert_eq!(open.sample(0, -8), None);
    }
}
