//! Zero-allocation procedural [`MediaSurfaceSource`] controller illustration with English button
//! callouts rendered inside the centered Badger Arcade Help Modal (`#![no_std]`, zero-heap).

use badger_compositor::{Color, GlyphMap, MediaSurfaceSource, UppercaseAsciiGlyphs};

use crate::catalog::GameId;
use crate::session::ConsoleMode;

/// Stable [`MediaSurfaceSource`] surface identifier for the centered Controller Help diagram.
pub const CONTROLLER_HELP_SURFACE_ID: u32 = 0x4845_4C50; // "HELP"
/// Logical width of [`ControllerHelpArt`] in pixels.
pub const CONTROLLER_HELP_WIDTH: u32 = 340;
/// Logical height of [`ControllerHelpArt`] in pixels.
pub const CONTROLLER_HELP_HEIGHT: u32 = 148;

const MODAL_BG: Color = Color::rgb(0x0E, 0x11, 0x18);
const LINE_PRIMARY: Color = Color::rgb(0xE8, 0xF0, 0xFC);
const LINE_SOFT: Color = Color::rgb(0x52, 0x62, 0x7A);
const ACCENT_HELP: Color = Color::rgb(0x38, 0xA8, 0xFF);
const LABEL_MUTED: Color = Color::rgb(0x98, 0xA8, 0xC2);

/// Active screen context determining which English button callouts appear on [`ControllerHelpArt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerHelpContext {
    Launcher,
    BadgerMaze,
    BomberBadger,
    BadgerFall,
    BadgerKart,
    AstroBadger,
    BadgerDig,
    BadgerCycles,
    BadgerSmash,
    SuperBadger,
    BadgerAlpine,
    BurntBadger,
    BadgerSunset,
    TombBadger,
    BadgerZero,
}

impl ControllerHelpContext {
    /// Derives the help context from the active [`ConsoleMode`].
    #[must_use]
    pub const fn from_mode(mode: ConsoleMode) -> Self {
        match mode {
            ConsoleMode::Launcher => Self::Launcher,
            ConsoleMode::Playing(GameId::BadgerMaze) => Self::BadgerMaze,
            ConsoleMode::Playing(GameId::BomberBadger) => Self::BomberBadger,
            ConsoleMode::Playing(GameId::BadgerFall) => Self::BadgerFall,
            ConsoleMode::Playing(GameId::BadgerKart) => Self::BadgerKart,
            ConsoleMode::Playing(GameId::AstroBadger) => Self::AstroBadger,
            ConsoleMode::Playing(GameId::BadgerDig) => Self::BadgerDig,
            ConsoleMode::Playing(GameId::BadgerCycles) => Self::BadgerCycles,
            ConsoleMode::Playing(GameId::BadgerSmash) => Self::BadgerSmash,
            ConsoleMode::Playing(GameId::SuperBadger) => Self::SuperBadger,
            ConsoleMode::Playing(GameId::BadgerAlpine) => Self::BadgerAlpine,
            ConsoleMode::Playing(GameId::BurntBadger) => Self::BurntBadger,
            ConsoleMode::Playing(GameId::BadgerSunset) => Self::BadgerSunset,
            ConsoleMode::Playing(GameId::TombBadger) => Self::TombBadger,
            ConsoleMode::Playing(GameId::BadgerZero) => Self::BadgerZero,
        }
    }

    /// English modal header title for this context.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Launcher => "CONTROLLER GUIDE - LAUNCHER",
            Self::BadgerMaze => "CONTROLLER GUIDE - BADGER MAZE",
            Self::BomberBadger => "CONTROLLER GUIDE - BOMBER BADGER",
            Self::BadgerFall => "CONTROLLER GUIDE - BADGER FALL",
            Self::BadgerKart => "CONTROLLER GUIDE - BADGER KART",
            Self::AstroBadger => "CONTROLLER GUIDE - ASTRO BADGER",
            Self::BadgerDig => "CONTROLLER GUIDE - BADGER DIG",
            Self::BadgerCycles => "CONTROLLER GUIDE - BADGER CYCLES",
            Self::BadgerSmash => "CONTROLLER GUIDE - BADGER SMASH",
            Self::SuperBadger => "CONTROLLER GUIDE - SUPER BADGER",
            Self::BadgerAlpine => "CONTROLLER GUIDE - BADGER ALPINE",
            Self::BurntBadger => "CONTROLLER GUIDE - BURNT BADGER",
            Self::BadgerSunset => "CONTROLLER GUIDE - BADGER SUNSET",
            Self::TombBadger => "CONTROLLER GUIDE - TOMB BADGER",
            Self::BadgerZero => "CONTROLLER GUIDE - BADGER ZERO",
        }
    }
}

/// Immutable procedural controller illustration with English button labels (`#![no_std]`, zero-heap).
#[derive(Clone, Copy, Debug)]
pub struct ControllerHelpArt {
    context: ControllerHelpContext,
}

impl ControllerHelpArt {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(context: ControllerHelpContext) -> Self {
        Self { context }
    }
}

impl MediaSurfaceSource for ControllerHelpArt {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != CONTROLLER_HELP_SURFACE_ID
            || x >= CONTROLLER_HELP_WIDTH
            || y >= CONTROLLER_HELP_HEIGHT
        {
            return MODAL_BG;
        }

        if let Some(c) = sample_labels(self.context, x, y) {
            return c;
        }
        if let Some(c) = sample_wireframe(self.context, x as i32, y as i32) {
            return c;
        }
        MODAL_BG
    }
}

fn sample_labels(ctx: ControllerHelpContext, x: u32, y: u32) -> Option<Color> {
    // Center Select (B9) and Start (B10) labels.
    let start_txt = match ctx {
        ControllerHelpContext::Launcher => None,
        ControllerHelpContext::BadgerMaze => Some("B10: START"),
        ControllerHelpContext::BomberBadger
        | ControllerHelpContext::BadgerFall
        | ControllerHelpContext::BadgerKart
        | ControllerHelpContext::AstroBadger
        | ControllerHelpContext::BadgerDig
        | ControllerHelpContext::BadgerCycles
        | ControllerHelpContext::BadgerSmash
        | ControllerHelpContext::SuperBadger
        | ControllerHelpContext::BadgerAlpine
        | ControllerHelpContext::BurntBadger
        | ControllerHelpContext::BadgerSunset
        | ControllerHelpContext::TombBadger
        | ControllerHelpContext::BadgerZero => Some("B10: PAUSE"),
    };
    if let Some(c) = draw_label(x, y, 112, 8, "B9: MENU", ACCENT_HELP) {
        return Some(c);
    }
    if let Some(txt) = start_txt {
        if let Some(c) = draw_label(x, y, 178, 8, txt, LINE_PRIMARY) {
            return Some(c);
        }
    }

    // Left D-Pad / Stick movement label.
    let move_txt = match ctx {
        ControllerHelpContext::Launcher => "CHOOSE",
        ControllerHelpContext::BadgerKart
        | ControllerHelpContext::BadgerCycles
        | ControllerHelpContext::BadgerSunset
        | ControllerHelpContext::BadgerZero => "STEER",
        ControllerHelpContext::BadgerAlpine => "CARVE",
        ControllerHelpContext::AstroBadger => "TURN",
        ControllerHelpContext::BadgerMaze
        | ControllerHelpContext::BomberBadger
        | ControllerHelpContext::BadgerFall
        | ControllerHelpContext::BadgerDig
        | ControllerHelpContext::BadgerSmash
        | ControllerHelpContext::SuperBadger
        | ControllerHelpContext::BurntBadger
        | ControllerHelpContext::TombBadger => "MOVE",
    };
    if let Some(c) = draw_label(x, y, 8, 63, move_txt, LINE_PRIMARY) {
        return Some(c);
    }
    if let Some(c) = draw_label(x, y, 8, 75, "D-PAD", LABEL_MUTED) {
        return Some(c);
    }

    // Right face & shoulder button labels per context.
    match ctx {
        ControllerHelpContext::Launcher => {
            if let Some(c) = draw_label(x, y, 260, 77, "B3: PLAY", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 178, 132, "R-STICK: SLIDES", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerMaze => {
            if let Some(c) = draw_label(x, y, 198, 132, "B4: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BomberBadger => {
            if let Some(c) = draw_label(x, y, 260, 51, "B1/3: BOMB", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2/4: PUNCH", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerFall => {
            if let Some(c) = draw_label(x, y, 258, 30, "R1: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 51, "B1: DROP", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2/3: TURN", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "B4: HOLD", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerKart => {
            if let Some(c) = draw_label(x, y, 8, 30, "L2: BRAKE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 8, 40, "L1: DRIFT", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 258, 30, "R2: GAS", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 258, 40, "R1: ITEM", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::AstroBadger => {
            if let Some(c) = draw_label(x, y, 258, 30, "R1: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 51, "B1: THRUST", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2/3: FIRE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "B4: WARP", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerDig => {
            if let Some(c) = draw_label(x, y, 258, 30, "R1: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "B4: RETRY", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerCycles => {
            if let Some(c) = draw_label(x, y, 258, 30, "R1: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 51, "B1/3: TURBO", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerSmash => {
            if let Some(c) = draw_label(x, y, 258, 30, "R1: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 51, "B1/3: SMASH", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2/4: DASH", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::SuperBadger => {
            if let Some(c) = draw_label(x, y, 258, 30, "R1: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 51, "B3: JUMP", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2: SPIN", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "B4: RUN/FIRE", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerAlpine => {
            if let Some(c) = draw_label(x, y, 258, 30, "R1: MUTE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 51, "B1: TUCK", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2/3: JUMP", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BurntBadger => {
            if let Some(c) = draw_label(x, y, 260, 51, "B1: CURSE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2: DASH", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 77, "B3: GRAB", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "B4: CHOP/THROW", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerSunset => {
            if let Some(c) = draw_label(x, y, 260, 51, "B1: BRAKE", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2: GEAR", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 77, "B3: GAS", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "B4: RADIO", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::TombBadger => {
            if let Some(c) = draw_label(x, y, 260, 51, "B1: SPARK", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2: JUMP", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 77, "B3: LEVER", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "L/R: STEP", LINE_PRIMARY) {
                return Some(c);
            }
        }
        ControllerHelpContext::BadgerZero => {
            if let Some(c) = draw_label(x, y, 260, 51, "B1: ATTACK", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 64, "B2: ACCEL", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 260, 77, "B3: BOOST", LINE_PRIMARY) {
                return Some(c);
            }
            if let Some(c) = draw_label(x, y, 198, 132, "L/R: LEAN", LINE_PRIMARY) {
                return Some(c);
            }
        }
    }

    None
}

fn sample_wireframe(ctx: ControllerHelpContext, x: i32, y: i32) -> Option<Color> {
    // Leader line: B9: MENU/HELP -> B9 (Select) pill.
    if x == 150 && (18..=58).contains(&y) {
        return Some(ACCENT_HELP);
    }
    // Leader line: START / B10 -> B10 triangle (in-game only).
    if ctx != ControllerHelpContext::Launcher && x == 188 && (18..=57).contains(&y) {
        return Some(LINE_SOFT);
    }
    // Leader line: MOVE / CHOOSE -> D-Pad.
    if y == 67 && (48..=101).contains(&x) {
        return Some(LINE_SOFT);
    }
    // Leader line: Right face buttons.
    if ctx == ControllerHelpContext::Launcher && y == 80 && (234..=258).contains(&x) {
        return Some(LINE_SOFT);
    }
    if matches!(
        ctx,
        ControllerHelpContext::BomberBadger
            | ControllerHelpContext::BadgerFall
            | ControllerHelpContext::AstroBadger
            | ControllerHelpContext::BadgerSmash
            | ControllerHelpContext::SuperBadger
            | ControllerHelpContext::BadgerAlpine
            | ControllerHelpContext::BurntBadger
    ) && ((y == 54 && (234..=258).contains(&x)) || (y == 67 && (247..=258).contains(&x)))
    {
        return Some(LINE_SOFT);
    }
    if ctx == ControllerHelpContext::BadgerCycles && y == 54 && (234..=258).contains(&x) {
        return Some(LINE_SOFT);
    }
    if ctx == ControllerHelpContext::Launcher && x == 198 && (103..=129).contains(&y) {
        return Some(LINE_SOFT);
    }
    if matches!(
        ctx,
        ControllerHelpContext::BadgerMaze
            | ControllerHelpContext::BadgerFall
            | ControllerHelpContext::AstroBadger
            | ControllerHelpContext::BadgerDig
            | ControllerHelpContext::SuperBadger
            | ControllerHelpContext::BurntBadger
    ) && x == 213
        && (75..=129).contains(&y)
    {
        return Some(LINE_SOFT);
    }
    if matches!(
        ctx,
        ControllerHelpContext::BadgerFall
            | ControllerHelpContext::AstroBadger
            | ControllerHelpContext::BadgerDig
            | ControllerHelpContext::BadgerCycles
            | ControllerHelpContext::BadgerSmash
            | ControllerHelpContext::SuperBadger
            | ControllerHelpContext::BadgerAlpine
    ) && ((y == 33 && (232..=255).contains(&x)) || (x == 232 && (33..=39).contains(&y)))
    {
        return Some(LINE_SOFT);
    }
    if ctx == ControllerHelpContext::BadgerKart {
        let on_l2_line = y == 33 && (64..=93).contains(&x);
        let on_l1_line = y == 42 && (64..=97).contains(&x);
        let on_r2_line = y == 33 && (246..=255).contains(&x);
        let on_r1_line = y == 42 && (242..=255).contains(&x);
        if on_l2_line || on_l1_line || on_r2_line || on_r1_line {
            return Some(LINE_SOFT);
        }
    }

    // L2 & R2 triggers (Brake & Gas in Badger Kart).
    let trigger_color = if ctx == ControllerHelpContext::BadgerKart {
        LINE_PRIMARY
    } else {
        LINE_SOFT
    };
    if on_rect_border(x, y, 94, 31, 118, 37) || on_rect_border(x, y, 222, 31, 246, 37) {
        return Some(trigger_color);
    }
    // L1 shoulder bumper (Drift in Badger Kart).
    let l1_color = if ctx == ControllerHelpContext::BadgerKart {
        LINE_PRIMARY
    } else {
        LINE_SOFT
    };
    if on_rect_border(x, y, 98, 39, 128, 45) {
        return Some(l1_color);
    }
    // R1 shoulder bumper (Mute in Badger Fall / Astro / Dig / Cycles / Smash, Item in Badger Kart).
    let r1_color = if matches!(
        ctx,
        ControllerHelpContext::BadgerFall
            | ControllerHelpContext::BadgerKart
            | ControllerHelpContext::AstroBadger
            | ControllerHelpContext::BadgerDig
            | ControllerHelpContext::BadgerCycles
            | ControllerHelpContext::BadgerSmash
            | ControllerHelpContext::SuperBadger
            | ControllerHelpContext::BadgerAlpine
    ) {
        LINE_PRIMARY
    } else {
        LINE_SOFT
    };
    if on_rect_border(x, y, 212, 39, 242, 45) {
        return Some(r1_color);
    }

    // D-Pad (centered at 114, 67).
    if on_dpad_border(x, y, 114, 67) {
        return Some(LINE_PRIMARY);
    }

    // Left Analog Stick (active) & Right Analog Stick (active in launcher for slides, unmapped in games).
    if on_circle_ring(x, y, 142, 92, 10) {
        return Some(LINE_PRIMARY);
    }
    let rstick_color = if ctx == ControllerHelpContext::Launcher {
        LINE_PRIMARY
    } else {
        LINE_SOFT
    };
    if on_circle_ring(x, y, 198, 92, 10) {
        return Some(rstick_color);
    }

    // Center B9 (Select) pill (highlighted in accent blue for Menu) & B10 (Start) triangle.
    if on_rect_border(x, y, 145, 59, 156, 65) {
        return Some(ACCENT_HELP);
    }
    let start_col = if ctx == ControllerHelpContext::Launcher {
        LINE_SOFT
    } else {
        LINE_PRIMARY
    };
    if in_right_triangle(x, y, 184, 58, 9, 9) {
        return Some(start_col);
    }

    // Center Mode/Analog button + LED ring.
    if on_rect_border(x, y, 164, 71, 176, 76) || on_circle_ring(x, y, 170, 81, 2) {
        return Some(LINE_SOFT);
    }

    // Face Buttons: 1 (top), 2 (right), 3 (bottom), 4 (left).
    let (b1_col, b2_col, b3_col, b4_col) = match ctx {
        ControllerHelpContext::Launcher => (LINE_SOFT, LINE_SOFT, LINE_PRIMARY, LINE_SOFT),
        ControllerHelpContext::BadgerMaze | ControllerHelpContext::BadgerDig => {
            (LINE_SOFT, LINE_SOFT, LINE_SOFT, LINE_PRIMARY)
        }
        ControllerHelpContext::BomberBadger
        | ControllerHelpContext::BadgerFall
        | ControllerHelpContext::AstroBadger
        | ControllerHelpContext::BadgerSmash
        | ControllerHelpContext::SuperBadger
        | ControllerHelpContext::BurntBadger
        | ControllerHelpContext::BadgerSunset
        | ControllerHelpContext::TombBadger
        | ControllerHelpContext::BadgerZero => {
            (LINE_PRIMARY, LINE_PRIMARY, LINE_PRIMARY, LINE_PRIMARY)
        }
        ControllerHelpContext::BadgerCycles => (LINE_PRIMARY, LINE_SOFT, LINE_PRIMARY, LINE_SOFT),
        ControllerHelpContext::BadgerAlpine => {
            (LINE_PRIMARY, LINE_PRIMARY, LINE_PRIMARY, LINE_SOFT)
        }
        ControllerHelpContext::BadgerKart => (LINE_SOFT, LINE_SOFT, LINE_SOFT, LINE_SOFT),
    };
    if on_circle_ring(x, y, 226, 54, 6) {
        return Some(b1_col);
    }
    if on_circle_ring(x, y, 239, 67, 6) {
        return Some(b2_col);
    }
    if on_circle_ring(x, y, 226, 80, 6) {
        return Some(b3_col);
    }
    if on_circle_ring(x, y, 213, 67, 6) {
        return Some(b4_col);
    }
    if let Some(c) = draw_label(x as u32, y as u32, 224, 51, "1", b1_col) {
        return Some(c);
    }
    if let Some(c) = draw_label(x as u32, y as u32, 237, 64, "2", b2_col) {
        return Some(c);
    }
    if let Some(c) = draw_label(x as u32, y as u32, 224, 77, "3", b3_col) {
        return Some(c);
    }
    if let Some(c) = draw_label(x as u32, y as u32, 211, 64, "4", b4_col) {
        return Some(c);
    }

    // Outer controller silhouette contour.
    if in_controller_body(x, y)
        && (!in_controller_body(x - 1, y)
            || !in_controller_body(x + 1, y)
            || !in_controller_body(x, y - 1)
            || !in_controller_body(x, y + 1))
    {
        return Some(LINE_SOFT);
    }

    None
}

fn in_controller_body(x: i32, y: i32) -> bool {
    dist2(x, y, 114, 68) <= 25 * 25
        || dist2(x, y, 226, 68) <= 25 * 25
        || in_rect(x, y, 114, 48, 226, 93)
        || dist2(x, y, 102, 99) <= 16 * 16
        || dist2(x, y, 238, 99) <= 16 * 16
        || dist2(x, y, 107, 85) <= 19 * 19
        || dist2(x, y, 233, 85) <= 19 * 19
        || dist2(x, y, 142, 92) <= 14 * 14
        || dist2(x, y, 198, 92) <= 14 * 14
}

fn in_dpad(x: i32, y: i32, cx: i32, cy: i32) -> bool {
    in_rect(x, y, cx - 4, cy - 11, cx + 4, cy + 11)
        || in_rect(x, y, cx - 11, cy - 4, cx + 11, cy + 4)
}

fn on_dpad_border(x: i32, y: i32, cx: i32, cy: i32) -> bool {
    in_dpad(x, y, cx, cy)
        && (!in_dpad(x - 1, y, cx, cy)
            || !in_dpad(x + 1, y, cx, cy)
            || !in_dpad(x, y - 1, cx, cy)
            || !in_dpad(x, y + 1, cx, cy))
}

fn on_circle_ring(x: i32, y: i32, cx: i32, cy: i32, r: i32) -> bool {
    let d2 = dist2(x, y, cx, cy);
    let outer = r * r;
    let inner = (r - 1).max(0) * (r - 1).max(0);
    d2 <= outer && d2 >= inner
}

fn on_rect_border(x: i32, y: i32, x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
    in_rect(x, y, x0, y0, x1, y1) && (x == x0 || x + 1 == x1 || y == y0 || y + 1 == y1)
}

fn in_right_triangle(x: i32, y: i32, x0: i32, y0: i32, w: i32, h: i32) -> bool {
    if !in_rect(x, y, x0, y0, x0 + w, y0 + h) || w <= 0 || h <= 0 {
        return false;
    }
    let rx = x - x0;
    let mid_y = h / 2;
    let dy = (y - y0 - mid_y).abs();
    dy * w <= mid_y * (w - rx)
}

fn draw_label(
    x: u32,
    y: u32,
    origin_x: u32,
    origin_y: u32,
    text: &str,
    color: Color,
) -> Option<Color> {
    if y < origin_y || y >= origin_y + 7 || x < origin_x {
        return None;
    }
    let rx = x - origin_x;
    let char_idx = (rx / 6) as usize;
    let col = rx % 6;
    if col >= 5 {
        return None;
    }
    let &byte = text.as_bytes().get(char_idx)?;
    let row = y - origin_y;
    if UppercaseAsciiGlyphs::new()
        .glyph(byte as char)
        .is_some_and(|glyph| glyph.is_lit(col, row))
    {
        Some(color)
    } else {
        None
    }
}

const fn in_rect(x: i32, y: i32, x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
    x >= x0 && x < x1 && y >= y0 && y < y1
}

const fn dist2(x: i32, y: i32, cx: i32, cy: i32) -> i32 {
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badger_kart_guide_shows_shoulder_controls_and_omits_face_button_labels() {
        let art = ControllerHelpArt::new(ControllerHelpContext::BadgerKart);

        // R2: GAS label area (x = 258..300, y = 30..37) must contain primary-lit pixels.
        let r2_lit = (30..37).any(|y| {
            (258..300).any(|x| art.sample(CONTROLLER_HELP_SURFACE_ID, x, y) == LINE_PRIMARY)
        });
        assert!(r2_lit, "Badger Kart guide must render R2: GAS label");

        // L1: DRIFT label area (x = 8..62, y = 40..47) must contain primary-lit pixels.
        let l1_lit = (40..47)
            .any(|y| (8..62).any(|x| art.sample(CONTROLLER_HELP_SURFACE_ID, x, y) == LINE_PRIMARY));
        assert!(l1_lit, "Badger Kart guide must render L1: DRIFT label");

        // L1 shoulder bumper border (98, 39) should be highlighted (LINE_PRIMARY).
        assert_eq!(
            art.sample(CONTROLLER_HELP_SURFACE_ID, 98, 39),
            LINE_PRIMARY,
            "L1 bumper should be highlighted for Badger Kart drift"
        );

        // Face button label areas (B1..B4) must be empty background.
        let face_right_lit = (51..86)
            .any(|y| (260..314).any(|x| art.sample(CONTROLLER_HELP_SURFACE_ID, x, y) != MODAL_BG));
        assert!(
            !face_right_lit,
            "Badger Kart guide must not render any B1/B2/B3 labels"
        );
        let b4_lit = (132..139)
            .any(|y| (198..252).any(|x| art.sample(CONTROLLER_HELP_SURFACE_ID, x, y) != MODAL_BG));
        assert!(!b4_lit, "Badger Kart guide must not render any B4 label");

        // All four face button rings should be dimmed (LINE_SOFT) since B1..B4 are unmapped while racing.
        for (px, py, label) in [
            (226, 48, "B1"),
            (239, 61, "B2"),
            (226, 74, "B3"),
            (213, 61, "B4"),
        ] {
            assert_eq!(
                art.sample(CONTROLLER_HELP_SURFACE_ID, px, py),
                LINE_SOFT,
                "Face button {label} should be dimmed when unmapped"
            );
        }
    }

    #[test]
    fn bomber_badger_guide_omits_r1_mute_and_shows_bomb_and_punch_labels() {
        let art = ControllerHelpArt::new(ControllerHelpContext::BomberBadger);

        // R1: MUTE area (x = 258..310, y = 30..37) must remain empty background.
        let r1_label_lit = (30..37)
            .any(|y| (258..310).any(|x| art.sample(CONTROLLER_HELP_SURFACE_ID, x, y) != MODAL_BG));
        assert!(
            !r1_label_lit,
            "Bomber Badger guide must not render R1: MUTE label"
        );

        // R1 shoulder bumper border (212, 39) should be dimmed (LINE_SOFT).
        assert_eq!(
            art.sample(CONTROLLER_HELP_SURFACE_ID, 212, 39),
            LINE_SOFT,
            "R1 bumper should be dimmed when unmapped in Bomber Badger"
        );

        // B1/3: BOMB (y = 51..58) and B2/4: PUNCH (y = 64..71) labels must be rendered.
        let bomb_lit = (51..58).any(|y| {
            (260..320).any(|x| art.sample(CONTROLLER_HELP_SURFACE_ID, x, y) == LINE_PRIMARY)
        });
        let punch_lit = (64..71).any(|y| {
            (260..326).any(|x| art.sample(CONTROLLER_HELP_SURFACE_ID, x, y) == LINE_PRIMARY)
        });
        assert!(bomb_lit, "Bomber Badger guide must render B1/3: BOMB label");
        assert!(
            punch_lit,
            "Bomber Badger guide must render B2/4: PUNCH label"
        );
    }
}
