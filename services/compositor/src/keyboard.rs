//! Hardware-blind, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap docked on-screen
//! virtual keyboard (`VirtualKeyboard`) for touchscreen devices (`R8`, `R10`, `R14`, `R16`).
//!
//! Renders a crisp 5-row keyboard (`US-QWERTY` or `DE-QWERTZ`) using [`DesktopTheme`] tokens and
//! translates touch coordinates into semantic [`KeyStroke`]s—including one-shot sticky `SHIFT` and
//! `ALT` modifiers so every Badger OS shortcut (`Alt+Space`, `Alt+P`, `Alt+,`, `Esc` mode toggle
//! in `badger-text`) works seamlessly without a physical keyboard.

use crate::font::{Font, RoundedBox, RoundedOutline, SystemFont};
use crate::scene::{KeyCap, KeyCode, KeyStroke, Modifiers};
use crate::surface::{Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Maximum number of horizontal rows in [`VirtualKeyboard`].
const ROW_COUNT: usize = 5;
/// Outer padding around the key grid inside the keyboard dock.
const PANEL_PAD_X: u32 = 8;
const PANEL_PAD_Y: u32 = 8;
/// Gap between adjacent keys in pixels.
const KEY_GAP: u32 = 5;
/// Minimum and maximum docked panel heights in pixels.
const MIN_PANEL_HEIGHT: u32 = 180;
const MAX_PANEL_HEIGHT: u32 = 380;
/// Corner radius for keycap tiles.
const KEY_RADIUS: u32 = 6;
/// Row-height threshold above which key labels render at 2× font scale (e.g. HiDPI tablets).
const HIDPI_ROW_HEIGHT: u32 = 52;

/// Active symbol layout rendered by [`VirtualKeyboard`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VirtualKeyboardLayout {
    /// Standard US QWERTY layout.
    #[default]
    UsQwerty,
    /// German QWERTZ layout with `Ä`/`Ö`/`Ü`/`ß` and German punctuation.
    DeQwertz,
}

/// Outcome of tapping coordinates `(x, y)` inside a [`VirtualKeyboard`] panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualKeyTap {
    /// Tap emitted a semantic [`KeyStroke`]; `modifiers_changed` is `true` when a sticky modifier
    /// (`SHIFT`/`ALT`) automatically cleared and the keyboard strip should repaint.
    Key {
        stroke: KeyStroke,
        modifiers_changed: bool,
    },
    /// Tap toggled a sticky modifier (`SHIFT` or `ALT`); repaint keyboard strip only.
    ModifierToggled,
    /// Tap landed on panel padding/gaps outside any keycap.
    Miss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VirtualKeyKind {
    Char(KeyCap),
    Special { code: KeyCode, label: &'static str },
    Space,
    Shift,
    Alt,
}

impl VirtualKeyKind {
    const fn is_special(self) -> bool {
        !matches!(self, Self::Char(_) | Self::Space)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VirtualKey {
    kind: VirtualKeyKind,
    weight: u16,
}

impl VirtualKey {
    const fn letter(ch: char) -> Self {
        Self {
            kind: VirtualKeyKind::Char(KeyCap::ascii_letter(ch)),
            weight: 10,
        }
    }

    const fn cap(base: char, shifted: char, weight: u16) -> Self {
        Self {
            kind: VirtualKeyKind::Char(KeyCap::new(base, shifted)),
            weight,
        }
    }

    const fn special(code: KeyCode, label: &'static str, weight: u16) -> Self {
        Self {
            kind: VirtualKeyKind::Special { code, label },
            weight,
        }
    }

    const fn space(weight: u16) -> Self {
        Self {
            kind: VirtualKeyKind::Space,
            weight,
        }
    }

    const fn shift(weight: u16) -> Self {
        Self {
            kind: VirtualKeyKind::Shift,
            weight,
        }
    }

    const fn alt(weight: u16) -> Self {
        Self {
            kind: VirtualKeyKind::Alt,
            weight,
        }
    }
}

const US_ROW_0: &[VirtualKey] = &[
    VirtualKey::special(KeyCode::Escape, "ESC", 14),
    VirtualKey::cap('1', '!', 10),
    VirtualKey::cap('2', '@', 10),
    VirtualKey::cap('3', '#', 10),
    VirtualKey::cap('4', '$', 10),
    VirtualKey::cap('5', '%', 10),
    VirtualKey::cap('6', '^', 10),
    VirtualKey::cap('7', '&', 10),
    VirtualKey::cap('8', '*', 10),
    VirtualKey::cap('9', '(', 10),
    VirtualKey::cap('0', ')', 10),
    VirtualKey::cap('-', '_', 10),
    VirtualKey::cap('=', '+', 10),
    VirtualKey::special(KeyCode::Backspace, "BKSP", 16),
];

const US_ROW_1: &[VirtualKey] = &[
    VirtualKey::special(KeyCode::Tab, "TAB", 16),
    VirtualKey::letter('q'),
    VirtualKey::letter('w'),
    VirtualKey::letter('e'),
    VirtualKey::letter('r'),
    VirtualKey::letter('t'),
    VirtualKey::letter('y'),
    VirtualKey::letter('u'),
    VirtualKey::letter('i'),
    VirtualKey::letter('o'),
    VirtualKey::letter('p'),
    VirtualKey::cap('[', '{', 10),
    VirtualKey::cap(']', '}', 10),
    VirtualKey::cap('\\', '|', 14),
];

const US_ROW_2: &[VirtualKey] = &[
    VirtualKey::cap('a', 'A', 11),
    VirtualKey::cap('s', 'S', 11),
    VirtualKey::cap('d', 'D', 11),
    VirtualKey::cap('f', 'F', 11),
    VirtualKey::cap('g', 'G', 11),
    VirtualKey::cap('h', 'H', 11),
    VirtualKey::cap('j', 'J', 11),
    VirtualKey::cap('k', 'K', 11),
    VirtualKey::cap('l', 'L', 11),
    VirtualKey::cap(';', ':', 11),
    VirtualKey::cap('\'', '"', 11),
    VirtualKey::special(KeyCode::Enter, "ENTER", 29),
];

const US_ROW_3: &[VirtualKey] = &[
    VirtualKey::shift(22),
    VirtualKey::letter('z'),
    VirtualKey::letter('x'),
    VirtualKey::letter('c'),
    VirtualKey::letter('v'),
    VirtualKey::letter('b'),
    VirtualKey::letter('n'),
    VirtualKey::letter('m'),
    VirtualKey::cap(',', '<', 10),
    VirtualKey::cap('.', '>', 10),
    VirtualKey::cap('/', '?', 10),
    VirtualKey::special(KeyCode::ArrowUp, "^", 14),
    VirtualKey::special(KeyCode::Delete, "DEL", 14),
];

const DE_ROW_0: &[VirtualKey] = &[
    VirtualKey::special(KeyCode::Escape, "ESC", 14),
    VirtualKey::cap('1', '!', 10),
    VirtualKey::cap('2', '"', 10),
    VirtualKey::cap('3', '§', 10),
    VirtualKey::cap('4', '$', 10),
    VirtualKey::cap('5', '%', 10),
    VirtualKey::cap('6', '&', 10),
    VirtualKey::cap('7', '/', 10),
    VirtualKey::cap('8', '(', 10),
    VirtualKey::cap('9', ')', 10),
    VirtualKey::cap('0', '=', 10),
    VirtualKey::cap('ß', '?', 10),
    VirtualKey::special(KeyCode::Backspace, "BKSP", 26),
];

const DE_ROW_1: &[VirtualKey] = &[
    VirtualKey::special(KeyCode::Tab, "TAB", 18),
    VirtualKey::letter('q'),
    VirtualKey::letter('w'),
    VirtualKey::letter('e'),
    VirtualKey::letter('r'),
    VirtualKey::letter('t'),
    VirtualKey::letter('z'),
    VirtualKey::letter('u'),
    VirtualKey::letter('i'),
    VirtualKey::letter('o'),
    VirtualKey::letter('p'),
    VirtualKey::cap('ü', 'Ü', 10),
    VirtualKey::cap('+', '*', 22),
];

const DE_ROW_2: &[VirtualKey] = &[
    VirtualKey::letter('a'),
    VirtualKey::letter('s'),
    VirtualKey::letter('d'),
    VirtualKey::letter('f'),
    VirtualKey::letter('g'),
    VirtualKey::letter('h'),
    VirtualKey::letter('j'),
    VirtualKey::letter('k'),
    VirtualKey::letter('l'),
    VirtualKey::cap('ö', 'Ö', 10),
    VirtualKey::cap('ä', 'Ä', 10),
    VirtualKey::cap('#', '\'', 10),
    VirtualKey::special(KeyCode::Enter, "ENTER", 30),
];

const DE_ROW_3: &[VirtualKey] = &[
    VirtualKey::shift(22),
    VirtualKey::letter('y'),
    VirtualKey::letter('x'),
    VirtualKey::letter('c'),
    VirtualKey::letter('v'),
    VirtualKey::letter('b'),
    VirtualKey::letter('n'),
    VirtualKey::letter('m'),
    VirtualKey::cap(',', ';', 10),
    VirtualKey::cap('.', ':', 10),
    VirtualKey::cap('-', '_', 10),
    VirtualKey::special(KeyCode::ArrowUp, "^", 14),
    VirtualKey::special(KeyCode::Delete, "DEL", 14),
];

const BOTTOM_ROW: &[VirtualKey] = &[
    VirtualKey::alt(22),
    VirtualKey::space(86),
    VirtualKey::special(KeyCode::ArrowLeft, "<", 14),
    VirtualKey::special(KeyCode::ArrowDown, "v", 14),
    VirtualKey::special(KeyCode::ArrowRight, ">", 14),
];

const US_ROWS: [&[VirtualKey]; ROW_COUNT] = [US_ROW_0, US_ROW_1, US_ROW_2, US_ROW_3, BOTTOM_ROW];
const DE_ROWS: [&[VirtualKey]; ROW_COUNT] = [DE_ROW_0, DE_ROW_1, DE_ROW_2, DE_ROW_3, BOTTOM_ROW];

/// Cohesive 3-field on-screen virtual keyboard state machine (`layout`, one-shot sticky `shift`,
/// one-shot sticky `alt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualKeyboard {
    layout: VirtualKeyboardLayout,
    shift: bool,
    alt: bool,
}

impl VirtualKeyboard {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn with_state(layout: VirtualKeyboardLayout, shift: bool, alt: bool) -> Self {
        Self { layout, shift, alt }
    }

    /// Secondary constructor starting with inactive sticky modifiers.
    #[must_use]
    pub const fn new(layout: VirtualKeyboardLayout) -> Self {
        Self::with_state(layout, false, false)
    }

    /// Active symbol layout.
    #[must_use]
    pub const fn layout(self) -> VirtualKeyboardLayout {
        self.layout
    }

    /// Returns `true` when one-shot `SHIFT` is latched for the next key tap.
    #[must_use]
    pub const fn shift_active(self) -> bool {
        self.shift
    }

    /// Returns `true` when one-shot `ALT` is latched for the next key tap.
    #[must_use]
    pub const fn alt_active(self) -> bool {
        self.alt
    }

    /// Switches the active layout, returning `true` when the layout changed.
    pub fn set_layout(&mut self, layout: VirtualKeyboardLayout) -> bool {
        if self.layout == layout {
            return false;
        }
        self.layout = layout;
        true
    }

    /// Computes the docked bottom panel height in pixels for a display of `screen_height`.
    #[must_use]
    pub const fn panel_height(screen_height: u32) -> u32 {
        if screen_height < 360 {
            return screen_height / 3;
        }
        let target = screen_height.saturating_mul(30) / 100;
        if target < MIN_PANEL_HEIGHT {
            MIN_PANEL_HEIGHT
        } else if target > MAX_PANEL_HEIGHT {
            MAX_PANEL_HEIGHT
        } else {
            target
        }
    }

    /// Computes the upper application viewport height above the docked virtual keyboard.
    #[must_use]
    pub const fn viewport_height(screen_height: u32) -> u32 {
        screen_height.saturating_sub(Self::panel_height(screen_height))
    }

    /// Computes the docked bottom panel [`Rect`] for a display of `screen_width × screen_height`.
    #[must_use]
    pub const fn panel_rect(screen_width: u32, screen_height: u32) -> Rect {
        let top = Self::viewport_height(screen_height);
        Rect::new(0, top, screen_width, screen_height.saturating_sub(top))
    }

    const fn rows(&self) -> [&'static [VirtualKey]; ROW_COUNT] {
        match self.layout {
            VirtualKeyboardLayout::UsQwerty => US_ROWS,
            VirtualKeyboardLayout::DeQwertz => DE_ROWS,
        }
    }

    /// Handles a touch/pointer tap at `(x, y)` inside `panel`, emitting a semantic [`KeyStroke`]
    /// or toggling a sticky modifier.
    pub fn tap(&mut self, panel: Rect, x: u32, y: u32) -> VirtualKeyTap {
        if !panel.contains(x, y) {
            return VirtualKeyTap::Miss;
        }
        let mut hit = None;
        self.for_each_key(panel, |key, rect| {
            if hit.is_none() && rect.contains(x, y) {
                hit = Some(key);
            }
        });
        let Some(key) = hit else {
            return VirtualKeyTap::Miss;
        };
        match key.kind {
            VirtualKeyKind::Shift => {
                self.shift = !self.shift;
                VirtualKeyTap::ModifierToggled
            }
            VirtualKeyKind::Alt => {
                self.alt = !self.alt;
                VirtualKeyTap::ModifierToggled
            }
            VirtualKeyKind::Char(cap) => {
                let stroke = self.build_char_stroke(cap);
                let modifiers_changed = self.clear_sticky_modifiers();
                VirtualKeyTap::Key {
                    stroke,
                    modifiers_changed,
                }
            }
            VirtualKeyKind::Space => {
                let stroke = self.build_char_stroke(KeyCap::uniform(' '));
                let modifiers_changed = self.clear_sticky_modifiers();
                VirtualKeyTap::Key {
                    stroke,
                    modifiers_changed,
                }
            }
            VirtualKeyKind::Special { code, .. } => {
                let mods = Modifiers::new(self.shift, false, self.alt, false);
                let stroke = KeyStroke::new(code, mods, None);
                let modifiers_changed = self.clear_sticky_modifiers();
                VirtualKeyTap::Key {
                    stroke,
                    modifiers_changed,
                }
            }
        }
    }

    /// Returns the pixel center of the first key matching `code` inside `panel` (useful for
    /// deterministic host tests without hard-coded pixel coordinates).
    #[must_use]
    pub fn key_center(&self, panel: Rect, code: KeyCode) -> Option<(u32, u32)> {
        let mut found = None;
        self.for_each_key(panel, |key, rect| {
            if found.is_some() {
                return;
            }
            let matches = match (key.kind, code) {
                (VirtualKeyKind::Char(cap), KeyCode::Char(want)) => cap == want,
                (VirtualKeyKind::Space, KeyCode::Char(want)) => want.base() == ' ',
                (VirtualKeyKind::Special { code: k, .. }, want) => k == want,
                _ => false,
            };
            if matches {
                found = Some((rect.x() + rect.width() / 2, rect.y() + rect.height() / 2));
            }
        });
        found
    }

    /// Returns the pixel center of the `SHIFT` keycap inside `panel`.
    #[must_use]
    pub fn shift_center(&self, panel: Rect) -> Option<(u32, u32)> {
        self.modifier_center(panel, VirtualKeyKind::Shift)
    }

    /// Returns the pixel center of the `ALT` keycap inside `panel`.
    #[must_use]
    pub fn alt_center(&self, panel: Rect) -> Option<(u32, u32)> {
        self.modifier_center(panel, VirtualKeyKind::Alt)
    }

    fn modifier_center(&self, panel: Rect, target: VirtualKeyKind) -> Option<(u32, u32)> {
        let mut found = None;
        self.for_each_key(panel, |key, rect| {
            if found.is_none() && key.kind == target {
                found = Some((rect.x() + rect.width() / 2, rect.y() + rect.height() / 2));
            }
        });
        found
    }

    /// Renders the docked virtual keyboard into `panel` on `fb` using `theme`.
    pub fn draw_into<F: Framebuffer>(&self, fb: &mut F, panel: Rect, theme: DesktopTheme) {
        if panel.is_empty() {
            return;
        }
        fb.fill_rect(panel, theme.card_chrome_bg);
        fb.fill_rect(
            Rect::new(panel.x(), panel.y(), panel.width(), 1),
            theme.card_border,
        );

        let inner_h = panel.height().saturating_sub(PANEL_PAD_Y.saturating_mul(2));
        let gaps_y = KEY_GAP.saturating_mul((ROW_COUNT as u32).saturating_sub(1));
        let row_h = inner_h.saturating_sub(gaps_y) / (ROW_COUNT as u32);
        let font = if row_h >= HIDPI_ROW_HEIGHT {
            SystemFont::scaled(2)
        } else {
            SystemFont::new()
        };

        self.for_each_key(panel, |key, rect| {
            self.draw_key(fb, key, rect, font, theme);
        });
    }

    fn draw_key<F: Framebuffer>(
        &self,
        fb: &mut F,
        key: VirtualKey,
        rect: Rect,
        font: SystemFont,
        theme: DesktopTheme,
    ) {
        let active = matches!(
            (key.kind, self.shift, self.alt),
            (VirtualKeyKind::Shift, true, _) | (VirtualKeyKind::Alt, _, true)
        );
        let (fill, border, ink) = if active {
            (theme.accent_soft, theme.accent, theme.accent)
        } else if key.kind.is_special() {
            (theme.card_subtle_bg, theme.card_border, theme.text_soft)
        } else {
            (theme.card_bg, theme.border_soft, theme.text)
        };

        RoundedBox::new(rect, KEY_RADIUS, fill).draw(fb);
        RoundedOutline::new(rect, KEY_RADIUS, border).draw(fb);

        let mut char_buf = [0u8; 4];
        let label = match key.kind {
            VirtualKeyKind::Char(cap) => cap.resolve(self.shift).encode_utf8(&mut char_buf),
            VirtualKeyKind::Special { label, .. } => label,
            VirtualKeyKind::Space => "SPACE",
            VirtualKeyKind::Shift => "SHIFT",
            VirtualKeyKind::Alt => "ALT",
        };
        let tw = font.measure_width(label);
        let th = font.line_height();
        let tx = rect.x().saturating_add(rect.width().saturating_sub(tw) / 2);
        let ty = rect
            .y()
            .saturating_add(rect.height().saturating_sub(th) / 2);
        font.paint_text(fb, tx, ty, label, ink);
    }

    fn build_char_stroke(&self, cap: KeyCap) -> KeyStroke {
        if self.alt {
            KeyStroke::alt_keycap(cap, self.shift)
        } else {
            let ch = cap.resolve(self.shift);
            let mods = if self.shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
            KeyStroke::new(KeyCode::Char(cap), mods, Some(ch))
        }
    }

    fn clear_sticky_modifiers(&mut self) -> bool {
        let changed = self.shift || self.alt;
        self.shift = false;
        self.alt = false;
        changed
    }

    fn for_each_key(&self, panel: Rect, mut visit: impl FnMut(VirtualKey, Rect)) {
        let inner_w = panel.width().saturating_sub(PANEL_PAD_X.saturating_mul(2));
        let inner_h = panel.height().saturating_sub(PANEL_PAD_Y.saturating_mul(2));
        if inner_w == 0 || inner_h == 0 {
            return;
        }
        let gaps_y = KEY_GAP.saturating_mul((ROW_COUNT as u32).saturating_sub(1));
        let usable_h = inner_h.saturating_sub(gaps_y);
        let row_h = usable_h / (ROW_COUNT as u32);
        if row_h == 0 {
            return;
        }
        let extra_y = usable_h.saturating_sub(row_h.saturating_mul(ROW_COUNT as u32));
        let origin_x = panel.x().saturating_add(PANEL_PAD_X);
        let origin_y = panel
            .y()
            .saturating_add(PANEL_PAD_Y)
            .saturating_add(extra_y / 2);

        for (row_idx, row) in self.rows().iter().enumerate() {
            if row.is_empty() {
                continue;
            }
            let total_weight: u32 = row.iter().map(|k| u32::from(k.weight)).sum();
            if total_weight == 0 {
                continue;
            }
            let gaps_x = KEY_GAP.saturating_mul((row.len() as u32).saturating_sub(1));
            let usable_w = inner_w.saturating_sub(gaps_x);
            let y = origin_y.saturating_add((row_idx as u32).saturating_mul(row_h + KEY_GAP));
            let mut acc_weight = 0u32;

            for (col_idx, &key) in row.iter().enumerate() {
                let start_px = usable_w.saturating_mul(acc_weight) / total_weight;
                acc_weight = acc_weight.saturating_add(u32::from(key.weight));
                let end_px = usable_w.saturating_mul(acc_weight) / total_weight;
                let x = origin_x
                    .saturating_add(start_px)
                    .saturating_add(KEY_GAP.saturating_mul(col_idx as u32));
                let w = end_px.saturating_sub(start_px);
                visit(key, Rect::new(x, y, w, row_h));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::FakeFramebuffer;
    use crate::theme::ThemeMode;

    #[test]
    fn panel_and_viewport_heights_partition_screen_cleanly() {
        for height in [240u32, 480, 600, 768, 800, 1080, 1440] {
            let panel_h = VirtualKeyboard::panel_height(height);
            let view_h = VirtualKeyboard::viewport_height(height);
            assert_eq!(panel_h + view_h, height);
            assert!(view_h >= height / 2);
            assert!(panel_h > 0);
        }
        assert_eq!(VirtualKeyboard::panel_height(1440), MAX_PANEL_HEIGHT);
        assert_eq!(VirtualKeyboard::viewport_height(1440), 1060);
    }

    #[test]
    fn tap_emits_typed_chars_and_one_shot_sticky_shift_and_alt() {
        let panel = VirtualKeyboard::panel_rect(1024, 768);
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty);

        let (ax, ay) = kbd
            .key_center(panel, KeyCode::Char(KeyCap::ascii_letter('a')))
            .unwrap();
        assert_eq!(
            kbd.tap(panel, ax, ay),
            VirtualKeyTap::Key {
                stroke: KeyStroke::new(
                    KeyCode::Char(KeyCap::ascii_letter('a')),
                    Modifiers::NONE,
                    Some('a'),
                ),
                modifiers_changed: false,
            }
        );

        let (sx, sy) = kbd.shift_center(panel).unwrap();
        assert_eq!(kbd.tap(panel, sx, sy), VirtualKeyTap::ModifierToggled);
        assert!(kbd.shift_active());

        assert_eq!(
            kbd.tap(panel, ax, ay),
            VirtualKeyTap::Key {
                stroke: KeyStroke::new(
                    KeyCode::Char(KeyCap::ascii_letter('a')),
                    Modifiers::SHIFT,
                    Some('A'),
                ),
                modifiers_changed: true,
            }
        );
        assert!(!kbd.shift_active());

        let (alt_x, alt_y) = kbd.alt_center(panel).unwrap();
        let (sp_x, sp_y) = kbd
            .key_center(panel, KeyCode::Char(KeyCap::uniform(' ')))
            .unwrap();
        assert_eq!(kbd.tap(panel, alt_x, alt_y), VirtualKeyTap::ModifierToggled);
        assert!(kbd.alt_active());

        let VirtualKeyTap::Key {
            stroke,
            modifiers_changed,
        } = kbd.tap(panel, sp_x, sp_y)
        else {
            panic!("expected Alt+Space key stroke");
        };
        assert!(modifiers_changed);
        assert!(stroke.is_alt_symbol(' '));
        assert!(!kbd.alt_active());
    }

    #[test]
    fn de_qwertz_exposes_umlauts_escape_and_layout_independent_alt_question() {
        let panel = VirtualKeyboard::panel_rect(1280, 800);
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);

        let (ux, uy) = kbd
            .key_center(panel, KeyCode::Char(KeyCap::new('ü', 'Ü')))
            .unwrap();
        assert_eq!(
            kbd.tap(panel, ux, uy),
            VirtualKeyTap::Key {
                stroke: KeyStroke::new(
                    KeyCode::Char(KeyCap::new('ü', 'Ü')),
                    Modifiers::NONE,
                    Some('ü'),
                ),
                modifiers_changed: false,
            }
        );

        let (alt_x, alt_y) = kbd.alt_center(panel).unwrap();
        let (sz_x, sz_y) = kbd
            .key_center(panel, KeyCode::Char(KeyCap::new('ß', '?')))
            .unwrap();
        assert_eq!(kbd.tap(panel, alt_x, alt_y), VirtualKeyTap::ModifierToggled);
        let VirtualKeyTap::Key { stroke, .. } = kbd.tap(panel, sz_x, sz_y) else {
            panic!("expected Alt+? key stroke");
        };
        assert!(stroke.is_alt_symbol('?'));

        let (esc_x, esc_y) = kbd.key_center(panel, KeyCode::Escape).unwrap();
        assert_eq!(
            kbd.tap(panel, esc_x, esc_y),
            VirtualKeyTap::Key {
                stroke: KeyStroke::plain(KeyCode::Escape),
                modifiers_changed: false,
            }
        );
    }

    #[test]
    fn renders_distinct_deterministic_pixels_across_modifiers_and_layouts() {
        let mut fb1 = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        let mut fb2 = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        let panel = VirtualKeyboard::panel_rect(320, 240);
        let light = DesktopTheme::for_mode(ThemeMode::Light);

        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty);
        kbd.draw_into(&mut fb1, panel, light);
        let base_sum = fb1.checksum();

        // Toggling Shift changes rendered pixels (uppercase labels + highlighted SHIFT key).
        let (sx, sy) = kbd.shift_center(panel).unwrap();
        let _ = kbd.tap(panel, sx, sy);
        kbd.draw_into(&mut fb2, panel, light);
        assert_ne!(base_sum, fb2.checksum());

        // Switching to DE-QWERTZ changes rendered pixels.
        let mut fb3 = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        assert!(kbd.set_layout(VirtualKeyboardLayout::DeQwertz));
        kbd.draw_into(&mut fb3, panel, light);
        assert_ne!(fb2.checksum(), fb3.checksum());
    }
}
