//! Zero-allocation transparent wireframe [`badger_compositor::MediaSurfaceSource`] sketch
//! of the USB Gamepad with direct button callouts rendered subtly in Badger Maze's right-hand
//! sidebar (`#![no_std]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GlyphMap, UppercaseAsciiGlyphs};

/// Stable ADR-001 [`badger_compositor::UiNode::MediaSurface`] identifier for the Gamepad
/// wireframe sketch (`"PACG"`).
pub const GAMEPAD_SURFACE_ID: u32 = 0x5041_4347;
/// Logical width of the procedural Gamepad sketch (`260 px`).
pub const GAMEPAD_SURFACE_WIDTH: u16 = 260;
/// Logical height of the procedural Gamepad sketch (`122 px`).
pub const GAMEPAD_SURFACE_HEIGHT: u16 = 122;

/// Calm muted slate ink for active controls and direct labels (unobtrusive on Light & Dark cards).
const LINE_INK: Color = Color::rgb(104, 114, 130);
/// Lighter wireframe ink for secondary/unmapped contours and leader lines.
const SOFT_INK: Color = Color::rgb(148, 158, 174);

/// Immutable procedural transparent wireframe Gamepad sketch (`EN`/`DE`).
#[derive(Clone, Copy)]
pub struct GamepadSketch {
    language: LanguageTag,
}

impl GamepadSketch {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(language: LanguageTag) -> Self {
        Self { language }
    }

    /// Samples one ARGB pixel at `(x, y)` inside `0..GAMEPAD_SURFACE_WIDTH × 0..GAMEPAD_SURFACE_HEIGHT`.
    /// Background pixels return [`Color::TRANSPARENT`] so the card surface shows straight through.
    #[must_use]
    pub fn sample(self, x: u32, y: u32) -> Color {
        if x >= u32::from(GAMEPAD_SURFACE_WIDTH) || y >= u32::from(GAMEPAD_SURFACE_HEIGHT) {
            return Color::TRANSPARENT;
        }

        let is_de = self.language == LanguageTag::DE;

        // Direct button labels around the wireframe
        if let Some(c) = draw_label(x, y, 78, 4, "RESET", LINE_INK) {
            return c;
        }
        if let Some(c) = draw_label(x, y, 144, 4, "START", LINE_INK) {
            return c;
        }
        let (move_x, move_txt) = if is_de { (4, "LENKEN") } else { (14, "MOVE") };
        if let Some(c) = draw_label(x, y, move_x, 44, move_txt, LINE_INK) {
            return c;
        }
        if let Some(c) = draw_label(x, y, 226, 44, "PAUSE", LINE_INK) {
            return c;
        }
        let (mute_x, mute_txt) = if is_de { (165, "TON") } else { (162, "MUTE") };
        if let Some(c) = draw_label(x, y, mute_x, 108, mute_txt, LINE_INK) {
            return c;
        }

        if let Some(c) = sample_wireframe(x as i32, y as i32) {
            return c;
        }

        Color::TRANSPARENT
    }
}

fn sample_wireframe(x: i32, y: i32) -> Option<Color> {
    // Crisp 1 px leader lines connecting each direct label to its physical button
    // RESET -> B9 (top)
    if x == 106 && (13..=38).contains(&y) {
        return Some(SOFT_INK);
    }
    // START -> B10 ▶ (top)
    if x == 148 && (13..=37).contains(&y) {
        return Some(SOFT_INK);
    }
    // LENKEN / MOVE -> D-Pad (left)
    if y == 47 && (42..=61).contains(&x) {
        return Some(SOFT_INK);
    }
    // PAUSE -> Button 2 (right)
    if y == 47 && (207..=223).contains(&x) {
        return Some(SOFT_INK);
    }
    // TON / MUTE -> Button 4 (bottom)
    if x == 173 && (55..=105).contains(&y) {
        return Some(SOFT_INK);
    }

    // Shoulder bumper outlines (L1 / R1, unmapped)
    if on_rect_border(x, y, 58, 18, 88, 24) || on_rect_border(x, y, 172, 18, 202, 24) {
        return Some(SOFT_INK);
    }

    // D-Pad outline (centered at 74, 47)
    if on_dpad_border(x, y, 74, 47) {
        return Some(LINE_INK);
    }

    // Left Analog Stick outline (centered at 102, 72, r=10)
    if on_circle_ring(x, y, 102, 72, 10) {
        return Some(LINE_INK);
    }

    // Right Analog Stick outline (centered at 158, 72, r=10, unmapped)
    if on_circle_ring(x, y, 158, 72, 10) {
        return Some(SOFT_INK);
    }

    // Center B9 (Reset) pill outline
    if on_rect_border(x, y, 105, 39, 116, 45) {
        return Some(LINE_INK);
    }

    // Center B10 (Start) right-pointing triangle ▶ (tip pointing right)
    if in_right_triangle(x, y, 144, 38, 9, 9) {
        return Some(LINE_INK);
    }

    // Center ANALOG button + tiny LED ring (secondary)
    if on_rect_border(x, y, 124, 51, 136, 56) || on_circle_ring(x, y, 130, 61, 2) {
        return Some(SOFT_INK);
    }

    // Right Face Buttons: 1 (top, unmapped), 2 (right, Pause), 3 (bottom, unmapped), 4 (left, Mute)
    if on_circle_ring(x, y, 186, 34, 6) || on_circle_ring(x, y, 186, 60, 6) {
        return Some(SOFT_INK);
    }
    if on_circle_ring(x, y, 199, 47, 6) || on_circle_ring(x, y, 173, 47, 6) {
        return Some(LINE_INK);
    }
    if let Some(c) = draw_label(x as u32, y as u32, 197, 44, "2", LINE_INK) {
        return Some(c);
    }
    if let Some(c) = draw_label(x as u32, y as u32, 171, 44, "4", LINE_INK) {
        return Some(c);
    }

    // Outer controller body contour only (transparent interior)
    if in_controller_body(x, y)
        && (!in_controller_body(x - 1, y)
            || !in_controller_body(x + 1, y)
            || !in_controller_body(x, y - 1)
            || !in_controller_body(x, y + 1))
    {
        return Some(SOFT_INK);
    }

    None
}

fn in_controller_body(x: i32, y: i32) -> bool {
    dist2(x, y, 74, 48) <= 25 * 25
        || dist2(x, y, 186, 48) <= 25 * 25
        || in_rect(x, y, 74, 28, 186, 73)
        || dist2(x, y, 62, 79) <= 16 * 16
        || dist2(x, y, 198, 79) <= 16 * 16
        || dist2(x, y, 67, 65) <= 19 * 19
        || dist2(x, y, 193, 65) <= 19 * 19
        || dist2(x, y, 102, 72) <= 14 * 14
        || dist2(x, y, 158, 72) <= 14 * 14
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

/// Filled right-pointing triangle `▶` with left vertical base at `x0` and tip at `(x0 + w - 1, y0 + h/2)`.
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
