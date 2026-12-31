//! Pre-race Setup, 1P–4P Machine Select, and Race/Cup Standings scanline UI renderers
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GlyphMap, PunctuationGlyphs, UppercaseAsciiGlyphs};

use crate::entity::{
    ControllerKind, HoverCraft, LeagueClass, MachineKind, MAX_PLAYERS, MAX_RACERS,
};
use crate::track::{CupId, TrackId, SURFACE_HEIGHT, SURFACE_WIDTH};

const BG_DARK: Color = Color::rgb(10, 14, 28);
const BG_GRID: Color = Color::rgb(18, 28, 52);
const CARD_BG: Color = Color::rgb(18, 26, 46);
const CARD_BORDER: Color = Color::rgb(48, 86, 134);
const CARD_READY_BORDER: Color = Color::rgb(52, 232, 136);
const FOCUS_BG: Color = Color::rgb(32, 62, 108);
const FOCUS_BORDER: Color = Color::rgb(64, 232, 255);
const TEXT_WHITE: Color = Color::rgb(242, 248, 255);
const TEXT_MUTED: Color = Color::rgb(138, 162, 194);
const TEXT_CYAN: Color = Color::rgb(64, 236, 255);
const TEXT_GOLD: Color = Color::rgb(255, 214, 64);
const TEXT_MAGENTA: Color = Color::rgb(255, 78, 188);
const STAT_EMPTY: Color = Color::rgb(36, 48, 74);

/// Independent pre-race hover-craft selection slot (`P1..P4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerSelectSlot {
    slot: u8,
    controller: ControllerKind,
    machine: MachineKind,
    ready: bool,
}

impl PlayerSelectSlot {
    #[must_use]
    pub const fn new(slot: u8, controller: ControllerKind, machine: MachineKind) -> Self {
        Self {
            slot,
            controller,
            machine,
            ready: !controller.is_human(),
        }
    }

    #[must_use]
    pub const fn slot(self) -> u8 {
        self.slot
    }

    #[must_use]
    pub const fn controller(self) -> ControllerKind {
        self.controller
    }

    #[must_use]
    pub const fn machine(self) -> MachineKind {
        self.machine
    }

    #[must_use]
    pub const fn is_ready(self) -> bool {
        self.ready
    }

    pub fn set_controller(&mut self, controller: ControllerKind) {
        self.controller = controller;
        if !controller.is_human() {
            self.ready = true;
        }
    }

    pub fn next_machine(&mut self) {
        if !self.ready {
            self.machine = self.machine.next();
        }
    }

    pub fn prev_machine(&mut self) {
        if !self.ready {
            self.machine = self.machine.prev();
        }
    }

    pub fn toggle_ready(&mut self) {
        if self.controller.is_human() {
            self.ready = !self.ready;
        }
    }

    pub fn cancel_ready(&mut self) {
        if self.controller.is_human() {
            self.ready = false;
        }
    }

    pub fn reset_ready(&mut self) {
        self.ready = !self.controller.is_human();
    }
}

/// Renders one scanline of the `Setup` screen (Cup, Circuit, League, Start).
#[allow(clippy::too_many_arguments)]
pub fn sample_setup_row(
    x_start: u32,
    y: u32,
    out: &mut [Color],
    cup: CupId,
    track: TrackId,
    league: LeagueClass,
    focus_row: u8,
    human_count: u8,
    lang: LanguageTag,
) {
    let title = "BADGER ZERO";
    let subtitle = "3 CUPS / 12 CIRCUITS (1P-4P)";
    let cup_label = "CUP";
    let cup_val = match lang {
        LanguageTag::DE => cup.name_de(),
        _ => cup.name_en(),
    };
    let track_label = match lang {
        LanguageTag::DE => "STRECKE",
        _ => "CIRCUIT",
    };
    let track_val = match lang {
        LanguageTag::DE => track.name_de(),
        _ => track.name_en(),
    };
    let league_label = match lang {
        LanguageTag::DE => "LIGA",
        _ => "LEAGUE",
    };
    let start_label = match lang {
        LanguageTag::DE => "GLEITER WAEHLEN ->",
        _ => "SELECT MACHINES ->",
    };
    let players_text = match human_count {
        4 => "4 PLAYERS (2X2 SPLIT)",
        3 => "3 PLAYERS (2X2 SPLIT)",
        2 => "2 PLAYERS (SPLIT)",
        _ => "1 PLAYER (FULLSCREEN)",
    };

    for (i, slot) in out.iter_mut().enumerate() {
        let x = x_start + i as u32;
        if x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            *slot = BG_DARK;
            continue;
        }
        let mut c = if (x % 16 == 0) || (y % 16 == 0) {
            BG_GRID
        } else {
            BG_DARK
        };

        // Top neon accent bar
        if y == 34 || y == 35 {
            c = if (x / 8) % 2 == 0 {
                TEXT_CYAN
            } else {
                TEXT_MAGENTA
            };
        }

        // Title & subtitle
        if let Some(tc) = sample_text(title, 88, 9, 2, TEXT_CYAN, x, y) {
            c = tc;
        }
        if let Some(tc) = sample_text(subtitle, 68, 25, 1, TEXT_GOLD, x, y) {
            c = tc;
        }

        // 4 compact menu rows (20 px each)
        let rows = [
            (42u32, cup_label, cup_val, 0u8),
            (66u32, track_label, track_val, 1u8),
            (90u32, league_label, league.name(), 2u8),
            (116u32, "", start_label, 3u8),
        ];
        for (ry, lbl, val, idx) in rows {
            if (32..288).contains(&x) && y >= ry && y < ry + 20 {
                let focused = focus_row == idx;
                let on_border = x == 32 || x == 287 || y == ry || y == ry + 19;
                c = if on_border {
                    if focused {
                        FOCUS_BORDER
                    } else {
                        CARD_BORDER
                    }
                } else if focused {
                    FOCUS_BG
                } else {
                    CARD_BG
                };
                if !lbl.is_empty() {
                    if let Some(tc) = sample_text(lbl, 42, ry + 6, 1, TEXT_MUTED, x, y) {
                        c = tc;
                    }
                    if let Some(tc) = sample_text(val, 114, ry + 6, 1, TEXT_WHITE, x, y) {
                        c = tc;
                    }
                } else if let Some(tc) = sample_text(val, 92, ry + 6, 1, TEXT_GOLD, x, y) {
                    c = tc;
                }
            }
        }

        // Footer: active controllers & controls hint
        if let Some(tc) = sample_text(players_text, 88, 146, 1, TEXT_CYAN, x, y) {
            c = tc;
        }
        let hint = "A/ENTER: OK   L/R: LEAN   B: BOOST (LAP 2+)";
        if let Some(tc) = sample_text(hint, 18, 162, 1, TEXT_MUTED, x, y) {
            c = tc;
        }

        *slot = c;
    }
}

/// Renders one scanline of the 1P–4P Machine Select screen (`320×180`).
pub fn sample_select_row(
    x_start: u32,
    y: u32,
    out: &mut [Color],
    slots: &[PlayerSelectSlot; MAX_PLAYERS],
    human_count: u8,
    lang: LanguageTag,
) {
    let header = match lang {
        LanguageTag::DE => "GLEITER-AUSWAHL (BIS ZU 4 CONTROLLER)",
        _ => "MACHINE SELECT (UP TO 4 CONTROLLERS)",
    };

    for (i, pixel) in out.iter_mut().enumerate() {
        let x = x_start + i as u32;
        if x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            *pixel = BG_DARK;
            continue;
        }

        let mut c = if (x % 16 == 0) || (y % 16 == 0) {
            BG_GRID
        } else {
            BG_DARK
        };

        if let Some(tc) = sample_text(header, 22, 6, 1, TEXT_CYAN, x, y) {
            c = tc;
        }

        // 4 player cards across the screen (each 74×138 px, starting at y=22)
        for (p, &s) in slots.iter().enumerate() {
            let cx = 6 + (p as u32) * 78;
            let cy = 22u32;
            let cw = 74u32;
            let ch = 136u32;
            if x >= cx && x < cx + cw && y >= cy && y < cy + ch {
                let active = (p as u8) < human_count;
                let border = if !active {
                    Color::rgb(34, 44, 66)
                } else if s.is_ready() {
                    CARD_READY_BORDER
                } else {
                    FOCUS_BORDER
                };
                let on_border = x == cx || x == cx + cw - 1 || y == cy || y == cy + ch - 1;
                c = if on_border { border } else { CARD_BG };

                let p_lbl = match p {
                    0 => "P1",
                    1 => {
                        if active {
                            "P2"
                        } else {
                            "CPU"
                        }
                    }
                    2 => {
                        if active {
                            "P3"
                        } else {
                            "CPU"
                        }
                    }
                    _ => {
                        if active {
                            "P4"
                        } else {
                            "CPU"
                        }
                    }
                };
                let lbl_col = if active { TEXT_GOLD } else { TEXT_MUTED };
                if let Some(tc) = sample_text(p_lbl, cx + 6, cy + 5, 1, lbl_col, x, y) {
                    c = tc;
                }
                if let Some(tc) = sample_text(
                    s.machine().short_code(),
                    cx + 40,
                    cy + 5,
                    1,
                    TEXT_CYAN,
                    x,
                    y,
                ) {
                    c = tc;
                }

                // Miniature hover-craft preview inside the card (cx+12..cx+62, cy+18..cy+56)
                if x >= cx + 10 && x < cx + 64 && y >= cy + 18 && y < cy + 56 {
                    let lx = (x - (cx + 10)) as i32;
                    let ly = (y - (cy + 18)) as i32;
                    c = sample_craft_preview(lx, ly, s.machine());
                }

                // Machine name (truncated cleanly inside 74px)
                let short_name = match s.machine() {
                    MachineKind::BlueBadger => "BADGER",
                    MachineKind::GoldenVixen => "VIXEN",
                    MachineKind::WildBoar => "BOAR",
                    MachineKind::NeonStingray => "STINGRAY",
                };
                if let Some(tc) = sample_text(short_name, cx + 6, cy + 62, 1, TEXT_WHITE, x, y) {
                    c = tc;
                }

                // Stat bars (SPD, ACC, GRP, SHD)
                let stats = s.machine().stats();
                let bars = [
                    ("SPD", stats.bar_speed, cy + 76),
                    ("ACC", stats.bar_accel, cy + 87),
                    ("GRP", stats.bar_grip, cy + 98),
                    ("SHD", stats.bar_shield, cy + 109),
                ];
                for (blbl, val, by) in bars {
                    if let Some(tc) = sample_text(blbl, cx + 5, by, 1, TEXT_MUTED, x, y) {
                        c = tc;
                    }
                    for seg in 0..5u8 {
                        let sx = cx + 28 + u32::from(seg) * 8;
                        if x >= sx && x < sx + 6 && y > by && y < by + 6 {
                            c = if seg < val {
                                s.machine().colors().hull
                            } else {
                                STAT_EMPTY
                            };
                        }
                    }
                }

                // READY badge at bottom of card
                let status = if !active {
                    "CPU"
                } else if s.is_ready() {
                    "READY!"
                } else {
                    "< PICK >"
                };
                let scol = if !active {
                    TEXT_MUTED
                } else if s.is_ready() {
                    CARD_READY_BORDER
                } else {
                    TEXT_GOLD
                };
                if let Some(tc) = sample_text(status, cx + 10, cy + 123, 1, scol, x, y) {
                    c = tc;
                }
            }
        }

        let footer = "LEFT/RIGHT: CRAFT   A: READY   START: RACE";
        if let Some(tc) = sample_text(footer, 26, 165, 1, TEXT_MUTED, x, y) {
            c = tc;
        }

        *pixel = c;
    }
}

/// Renders one scanline of the Race/Cup Results overlay (`320×180`).
pub fn sample_results_row(
    x_start: u32,
    y: u32,
    out: &mut [Color],
    crafts: &[HoverCraft; MAX_RACERS],
    ranks: &[u8; MAX_RACERS],
    cup_finished: bool,
    lang: LanguageTag,
) {
    let heading = if cup_finished {
        match lang {
            LanguageTag::DE => "GRAND PRIX ENDERGEBNIS",
            _ => "GRAND PRIX FINAL STANDINGS",
        }
    } else {
        match lang {
            LanguageTag::DE => "RENNERGEBNIS",
            _ => "RACE FINISH",
        }
    };
    let footer = if cup_finished {
        "A / ENTER: NEW CUP"
    } else {
        "A / ENTER: NEXT CIRCUIT"
    };

    for (i, pixel) in out.iter_mut().enumerate() {
        let x = x_start + i as u32;
        if x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            *pixel = BG_DARK;
            continue;
        }
        let mut c = if (x % 16 == 0) || (y % 16 == 0) {
            BG_GRID
        } else {
            BG_DARK
        };

        if let Some(tc) = sample_text(heading, 56, 10, 1, TEXT_GOLD, x, y) {
            c = tc;
        }

        // List all 8 racers sorted by rank
        for (pos, &rank_slot) in ranks.iter().enumerate() {
            let ry = 28 + (pos as u32) * 16;
            if (24..296).contains(&x) && y >= ry && y < ry + 14 {
                let slot_idx = rank_slot as usize;
                let craft = &crafts[slot_idx];
                let is_human = craft.controller().is_human();
                c = if is_human { FOCUS_BG } else { CARD_BG };

                let pos_str = match pos {
                    0 => "1ST",
                    1 => "2ND",
                    2 => "3RD",
                    3 => "4TH",
                    4 => "5TH",
                    5 => "6TH",
                    6 => "7TH",
                    _ => "8TH",
                };
                let p_col = if pos == 0 { TEXT_GOLD } else { TEXT_CYAN };
                if let Some(tc) = sample_text(pos_str, 30, ry + 3, 1, p_col, x, y) {
                    c = tc;
                }

                let who = match craft.controller() {
                    ControllerKind::Keyboard => "P1",
                    ControllerKind::Gamepad(0) => "P1",
                    ControllerKind::Gamepad(1) => "P2",
                    ControllerKind::Gamepad(2) => "P3",
                    ControllerKind::Gamepad(3) => "P4",
                    _ => "CPU",
                };
                if let Some(tc) = sample_text(who, 64, ry + 3, 1, TEXT_WHITE, x, y) {
                    c = tc;
                }
                if let Some(tc) = sample_text(
                    craft.machine().name(),
                    98,
                    ry + 3,
                    1,
                    craft.machine().colors().hull,
                    x,
                    y,
                ) {
                    c = tc;
                }

                // Cup points readout on the right
                let mut buf = [b' '; 6];
                format_u16_pts(craft.cup_points(), &mut buf);
                if let Ok(s) = core::str::from_utf8(&buf) {
                    if let Some(tc) = sample_text(s, 248, ry + 3, 1, TEXT_GOLD, x, y) {
                        c = tc;
                    }
                }
            }
        }

        if let Some(tc) = sample_text(footer, 88, 162, 1, TEXT_CYAN, x, y) {
            c = tc;
        }
        *pixel = c;
    }
}

/// Renders a crisp top-down futuristic hover-craft preview inside a `54×38` box.
fn sample_craft_preview(lx: i32, ly: i32, machine: MachineKind) -> Color {
    let colors = machine.colors();
    let cx = lx - 27;
    let cy = ly - 19;
    let ax = cx.abs();

    // Dark hangar bay background
    let bg = if (lx + ly) % 8 == 0 {
        Color::rgb(16, 24, 42)
    } else {
        Color::rgb(12, 18, 34)
    };

    // Nose-up sleek delta/twin-boom F-Zero silhouette
    if (-13..=11).contains(&cy) {
        let half_w = if cy < -5 {
            (cy + 14) / 2
        } else if cy < 4 {
            5 + (cy + 5)
        } else {
            14 - (cy - 4) / 2
        };

        // Twin rear thruster glow
        if cy >= 10 && (4..=8).contains(&ax) {
            return colors.thruster;
        }
        // Cockpit canopy
        if (-5..=2).contains(&cy) && ax <= 2 {
            return colors.canopy;
        }
        // Center racing stripe
        if (-10..=9).contains(&cy) && ax <= 1 {
            return colors.trim;
        }
        if ax <= half_w {
            return if ax >= half_w - 1 {
                colors.trim
            } else {
                colors.hull
            };
        }
    }
    bg
}

/// Samples a single pixel from an uppercase ASCII string using `badger_compositor` glyphs.
#[must_use]
pub fn sample_text(
    text: &str,
    x0: u32,
    y0: u32,
    scale: u32,
    color: Color,
    px: u32,
    py: u32,
) -> Option<Color> {
    if py < y0 || px < x0 || scale == 0 {
        return None;
    }
    let gy = (py - y0) / scale;
    if gy >= 7 {
        return None;
    }
    let cell_w = 6 * scale;
    let rel_x = px - x0;
    let char_idx = (rel_x / cell_w) as usize;
    let bytes = text.as_bytes();
    if char_idx >= bytes.len() {
        return None;
    }
    let gx = (rel_x % cell_w) / scale;
    if gx >= 5 {
        return None;
    }
    let ch = bytes[char_idx] as char;
    let glyph = PunctuationGlyphs::new(UppercaseAsciiGlyphs::new()).glyph(ch)?;
    if glyph.is_lit(gx, gy) {
        Some(color)
    } else {
        None
    }
}

fn format_u16_pts(val: u16, out: &mut [u8; 6]) {
    let v = val.min(999);
    out[0] = if v >= 100 {
        b'0' + (v / 100) as u8
    } else {
        b' '
    };
    out[1] = if v >= 10 {
        b'0' + ((v / 10) % 10) as u8
    } else {
        b' '
    };
    out[2] = b'0' + (v % 10) as u8;
    out[3] = b'P';
    out[4] = b'T';
    out[5] = b'S';
}
