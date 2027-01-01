//! Splitscreen [`Viewport`] layout, per-viewport HUD badges, 3-player standings panel, and
//! declarative [`GameHud`] banner overlays for **Badger Sunset** (`#![no_std]`,
//! `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText};

use crate::engine::{BadgerSunsetSession, DriverState, GamePhase, MAX_PLAYERS};
use crate::math::{SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::sprites::MiniText;
use crate::surface::{
    ACCENT_CYAN, ACCENT_GOLD, ACCENT_RED, ACCENT_SUNSET, DIVIDER_COLOR, DIVIDER_GLOW,
    PLAYER_PALETTES,
};

/// Rectangular screen viewport assigned to a single human player slot.
#[derive(Clone, Copy)]
pub(crate) struct Viewport {
    player_slot: usize,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
}

impl Viewport {
    /// Code-free primary constructor binding player slot and pixel bounds.
    pub(crate) const fn new(player_slot: usize, x0: u32, y0: u32, w: u32, h: u32) -> Self {
        Self {
            player_slot,
            x0,
            y0,
            w,
            h,
        }
    }

    /// Full-surface single-player viewport covering the entire `320×200` framebuffer.
    pub(crate) const fn full() -> Self {
        Self::new(0, 0, 0, SURFACE_WIDTH, SURFACE_HEIGHT)
    }

    /// Owning player slot index (`0..MAX_PLAYERS`).
    pub(crate) const fn player_slot(self) -> usize {
        self.player_slot
    }

    /// Left surface X coordinate of this viewport.
    pub(crate) const fn x0(self) -> u32 {
        self.x0
    }

    /// Top surface Y coordinate of this viewport.
    pub(crate) const fn y0(self) -> u32 {
        self.y0
    }

    /// Viewport width in pixels.
    pub(crate) const fn width(self) -> u32 {
        self.w
    }

    /// Returns `true` if scanline `y` intersects this viewport vertically.
    pub(crate) const fn contains_y(self, y: u32) -> bool {
        y >= self.y0 && y < self.y0 + self.h
    }

    /// Clips a horizontal scanline span `[x_start, x_start + len)` against this viewport.
    pub(crate) fn clip_x(self, x_start: u32, len: usize) -> Option<(u32, u32)> {
        let row_end = x_start.saturating_add(len as u32);
        let clip_x0 = x_start.max(self.x0);
        let clip_x1 = row_end.min(self.x0 + self.w);
        if clip_x0 >= clip_x1 {
            None
        } else {
            Some((clip_x0, clip_x1))
        }
    }

    /// Maps a viewport-local X coordinate `lx` to the virtual `320 px` coordinate space.
    pub(crate) const fn virtual_x(self, lx: u32) -> i32 {
        if self.w == SURFACE_WIDTH {
            lx as i32
        } else {
            ((lx * SURFACE_WIDTH) / self.w) as i32
        }
    }

    /// Maps a viewport-local Y coordinate `ly` to the virtual `200 px` coordinate space.
    pub(crate) const fn virtual_y(self, ly: u32) -> i32 {
        ((ly * SURFACE_HEIGHT) / self.h) as i32
    }
}

/// Immutable splitscreen layout partitioning the `320×200` surface for 1–4 players.
#[derive(Clone, Copy)]
pub(crate) struct SplitscreenLayout {
    viewports: [Viewport; MAX_PLAYERS],
    count: usize,
    human_count: u8,
}

impl SplitscreenLayout {
    /// Builds the splitscreen layout for `human_count` active players (`1..=4`).
    pub(crate) fn for_players(human_count: u8) -> Self {
        let full = Viewport::full();
        let mut viewports = [full; MAX_PLAYERS];
        let count = match human_count {
            0 | 1 => 1,
            2 => {
                let half_h = (SURFACE_HEIGHT - 2) / 2; // 99
                viewports[0] = Viewport::new(0, 0, 0, SURFACE_WIDTH, half_h);
                viewports[1] = Viewport::new(1, 0, half_h + 2, SURFACE_WIDTH, half_h);
                2
            }
            _ => {
                let half_w = (SURFACE_WIDTH - 2) / 2; // 159
                let half_h = (SURFACE_HEIGHT - 2) / 2; // 99
                viewports[0] = Viewport::new(0, 0, 0, half_w, half_h);
                viewports[1] = Viewport::new(1, half_w + 2, 0, half_w, half_h);
                viewports[2] = Viewport::new(2, 0, half_h + 2, half_w, half_h);
                viewports[3] = Viewport::new(3, half_w + 2, half_h + 2, half_w, half_h);
                usize::from(human_count.min(MAX_PLAYERS as u8))
            }
        };
        Self {
            viewports,
            count,
            human_count,
        }
    }

    /// Returns `true` when splitscreen dividers and per-viewport HUD badges are active.
    pub(crate) const fn is_split(&self) -> bool {
        self.human_count > 1
    }

    /// Active player viewports in slot order.
    pub(crate) fn viewports(&self) -> &[Viewport] {
        &self.viewports[..self.count]
    }

    /// Returns `(is_horizontal_divider_row, fill_color)` for splitscreen divider bars at `y`.
    pub(crate) const fn divider_fill(y: u32) -> (bool, Color) {
        let half_h = (SURFACE_HEIGHT - 2) / 2;
        let is_h_divider = y == half_h || y == half_h + 1;
        let fill = if y == half_h {
            DIVIDER_GLOW
        } else {
            DIVIDER_COLOR
        };
        (is_h_divider, fill)
    }

    /// Returns the 4th-quadrant retro standings panel when in 3-player splitscreen mode.
    pub(crate) const fn standings_quadrant(&self) -> Option<StandingsQuadrant> {
        if self.human_count != 3 {
            return None;
        }
        let half_w = (SURFACE_WIDTH - 2) / 2;
        let half_h = (SURFACE_HEIGHT - 2) / 2;
        Some(StandingsQuadrant::new(
            half_w + 2,
            half_h + 2,
            half_w,
            half_h,
        ))
    }
}

/// Compact per-viewport splitscreen HUD badge (`P1 1ST` left, `285 HI` right).
#[derive(Clone, Copy)]
pub(crate) struct ViewportHud<'a> {
    slot: usize,
    rank: u8,
    driver: &'a DriverState,
    vp_w: u32,
}

impl<'a> ViewportHud<'a> {
    /// Code-free primary constructor binding player slot, live rank, driver telemetry, and width.
    pub(crate) const fn new(slot: usize, rank: u8, driver: &'a DriverState, vp_w: u32) -> Self {
        Self {
            slot,
            rank,
            driver,
            vp_w,
        }
    }

    /// Samples the HUD badge overlay at viewport-local coordinates `(lx, ly)`.
    pub(crate) fn sample(&self, lx: u32, ly: u32) -> Option<Color> {
        if !(2..=9).contains(&ly) {
            return None;
        }
        let badge_accent = PLAYER_PALETTES[self.slot.min(MAX_PLAYERS - 1)].2;
        let bg = Color::rgb(0x12, 0x0A, 0x22);

        // Top-left badge: "P1 1ST" (width 30px at x=3..33)
        if (3..33).contains(&lx) {
            let gy = ly.wrapping_sub(3);
            if ly == 2 || ly == 9 || lx == 3 || lx == 32 {
                return Some(badge_accent);
            }
            let (r0, r1, r2) = match self.rank {
                1 => (b'1', b'S', b'T'),
                2 => (b'2', b'N', b'D'),
                3 => (b'3', b'R', b'D'),
                _ => (b'4', b'T', b'H'),
            };
            let buf = [b'P', b'1' + (self.slot as u8), b' ', r0, r1, r2];
            if let Some(tx) = lx.checked_sub(5) {
                if let Some(true) = MiniText::new(&buf).sample(tx, gy) {
                    return Some(if lx < 15 { badge_accent } else { ACCENT_GOLD });
                }
            }
            return Some(bg);
        }

        // Top-right badge: "285 HI" (width 30px at x=vp_w-33..vp_w-3)
        let rx0 = self.vp_w.saturating_sub(33);
        let rx1 = self.vp_w.saturating_sub(3);
        if lx >= rx0 && lx < rx1 {
            let gy = ly.wrapping_sub(3);
            if ly == 2 || ly == 9 || lx == rx0 || lx == rx1 - 1 {
                return Some(ACCENT_CYAN);
            }
            let kmh = self.driver.speed_kmh().min(999);
            let d0 = b'0' + ((kmh / 100) % 10) as u8;
            let d1 = b'0' + ((kmh / 10) % 10) as u8;
            let d2 = b'0' + (kmh % 10) as u8;
            let (g0, g1) = if self.driver.is_high_gear() {
                (b'H', b'I')
            } else {
                (b'L', b'O')
            };
            let buf = [d0, d1, d2, b' ', g0, g1];
            if let Some(tx) = lx.checked_sub(rx0 + 2) {
                if let Some(true) = MiniText::new(&buf).sample(tx, gy) {
                    return Some(if kmh >= 240 {
                        ACCENT_CYAN
                    } else {
                        Color::rgb(0xF4, 0xF6, 0xFC)
                    });
                }
            }
            return Some(bg);
        }

        None
    }
}

/// Retro synthwave 3-player standings panel placed in the 4th quadrant during 3P splitscreen.
#[derive(Clone, Copy)]
pub(crate) struct StandingsQuadrant {
    qx0: u32,
    qy0: u32,
    qw: u32,
    qh: u32,
}

impl StandingsQuadrant {
    /// Code-free primary constructor binding quadrant bounds.
    pub(crate) const fn new(qx0: u32, qy0: u32, qw: u32, qh: u32) -> Self {
        Self { qx0, qy0, qw, qh }
    }

    /// Returns `true` when scanline `y` reaches this lower-right quadrant.
    pub(crate) const fn contains_y(self, y: u32) -> bool {
        y >= self.qy0
    }

    /// Writes a horizontal scanline of the live 3-player standings board into `out`.
    pub(crate) fn write_row(
        self,
        session: &BadgerSunsetSession,
        x_start: u32,
        y: u32,
        out: &mut [Color],
    ) {
        let row_end = x_start.saturating_add(out.len() as u32);
        let clip_x0 = x_start.max(self.qx0);
        let clip_x1 = row_end.min(self.qx0 + self.qw);
        if clip_x0 >= clip_x1 {
            return;
        }

        let ly = y - self.qy0;
        // Build rank-ordered slots (0..3)
        let mut order = [0usize, 1, 2];
        for i in 0..3 {
            for j in (i + 1)..3 {
                if session.player_rank(order[j]) < session.player_rank(order[i]) {
                    order.swap(i, j);
                }
            }
        }

        let bg =
            Color::rgb(0x16, 0x0A, 0x2A).lerp(Color::rgb(0x2A, 0x10, 0x3E), ly, self.qh.max(1));

        for x in clip_x0..clip_x1 {
            let lx = x - self.qx0;
            let mut color = bg;

            // Subtle synthwave horizon grid lines in the lower half
            if ly > 66 && (ly % 8 == 0 || ((lx + (ly / 2)) % 16 == 0)) {
                color = Color::rgb(0x3E, 0x18, 0x5A);
            }

            // Header: "3P SUNSET"
            if (10..15).contains(&ly) && lx >= 16 {
                if let Some(true) = MiniText::new(b"3P SUNSET").sample(lx - 16, ly - 10) {
                    color = ACCENT_SUNSET;
                }
            }

            // Live standings rows: "1ST P1 245", "2ND P2 220", "3RD P3 190"
            for (row_idx, &slot) in order.iter().enumerate() {
                let ry0 = 26 + (row_idx as u32) * 14;
                if ly >= ry0 && ly < ry0 + 5 && lx >= 16 {
                    let kmh = session.driver(slot).speed_kmh().min(999);
                    let (r0, r1, r2) = match row_idx {
                        0 => (b'1', b'S', b'T'),
                        1 => (b'2', b'N', b'D'),
                        _ => (b'3', b'R', b'D'),
                    };
                    let line = [
                        r0,
                        r1,
                        r2,
                        b' ',
                        b'P',
                        b'1' + (slot as u8),
                        b' ',
                        b'0' + ((kmh / 100) % 10) as u8,
                        b'0' + ((kmh / 10) % 10) as u8,
                        b'0' + (kmh % 10) as u8,
                    ];
                    if let Some(true) = MiniText::new(&line).sample(lx - 16, ly - ry0) {
                        color = PLAYER_PALETTES[slot].2;
                    }
                }
            }

            out[(x - x_start) as usize] = color;
        }
    }
}

/// Declarative [`GameHud`] sidebar and phase-banner builder for a [`BadgerSunsetSession`].
#[derive(Clone, Copy)]
pub(crate) struct SessionHud<'a> {
    session: &'a BadgerSunsetSession,
}

impl<'a> SessionHud<'a> {
    /// Code-free primary constructor binding the live session.
    pub(crate) const fn new(session: &'a BadgerSunsetSession) -> Self {
        Self { session }
    }

    /// Produces the [`GameHud`] with telemetry sidebar and phase/checkpoint banner overlay.
    pub(crate) fn build(&self) -> GameHud {
        let hud = GameHud::empty().with_sidebar(self.session.hud_sidebar());
        let is_de = self.session.language() == LanguageTag::DE;
        match self.session.phase() {
            GamePhase::Paused => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_CYAN,
            }),
            GamePhase::Finished => {
                if self.session.human_player_count() > 1 {
                    let winner =
                        usize::from(self.session.winner_slot().unwrap_or(0)).min(MAX_PLAYERS - 1);
                    let title = HudText::from_args(format_args!(
                        "P{} {}!",
                        winner + 1,
                        if is_de { "SIEGT" } else { "WINS" }
                    ));
                    hud.with_overlay(HudOverlay::Banner {
                        title,
                        accent: PLAYER_PALETTES[winner].2,
                    })
                } else {
                    let title = HudText::from_args(format_args!(
                        "{} {}!",
                        if is_de { "ZIEL" } else { "GOAL" },
                        self.session.stage().goal_letter()
                    ));
                    hud.with_overlay(HudOverlay::Banner {
                        title,
                        accent: ACCENT_GOLD,
                    })
                }
            }
            GamePhase::GameOver => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "ZEIT UM!" } else { "TIME UP!" }),
                accent: ACCENT_RED,
            }),
            GamePhase::Playing => {
                if self.session.checkpoint_flash() > 0 {
                    hud.with_overlay(HudOverlay::Banner {
                        title: HudText::from_str_lossy(if is_de {
                            "ZEITBONUS!"
                        } else {
                            "EXTEND TIME!"
                        }),
                        accent: ACCENT_SUNSET,
                    })
                } else {
                    hud
                }
            }
        }
    }
}
