//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap USB HID 1.11 Boot Protocol
//! keyboard ([`UsbHidKeyboard`]) and relative mouse ([`UsbHidMouse`]) decoders emitting
//! semantic [`badger_compositor::InputEvent`] values (EN-US & DE-QWERTZ, zero `CapsLock` `G5`).

#![forbid(unsafe_code)]

use badger_compositor::{InputEvent, KeyCap, KeyCode, KeyStroke, Modifiers};

/// USB HID Boot Protocol keyboard report byte length (`[mods, reserved, k0..k5]`).
pub const HID_BOOT_KBD_REPORT_LEN: usize = 8;
/// Minimum USB HID Boot Protocol mouse report byte length (`[buttons, dx, dy]`).
pub const HID_BOOT_MOUSE_MIN_LEN: usize = 3;

/// HID modifier byte bits (USB HID 1.11 §8.3).
const MOD_LCTRL: u8 = 1 << 0;
const MOD_LSHIFT: u8 = 1 << 1;
const MOD_LALT: u8 = 1 << 2;
const MOD_RCTRL: u8 = 1 << 4;
const MOD_RSHIFT: u8 = 1 << 5;
const MOD_RALT_GR: u8 = 1 << 6;

/// HID Usage ID `0x39` (legacy `CapsLock`) — intentionally ignored per `G5`.
const HID_USAGE_CAPSLOCK_IGNORED: u8 = 0x39;
/// HID Usage ID `0x01` (RollOver / Phantom error code).
const HID_USAGE_ERR_ROLLOVER: u8 = 0x01;

/// Supported physical USB HID keyboard layouts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HidLayout {
    /// Standard US QWERTY layout.
    #[default]
    EnUs,
    /// Standard German ISO QWERTZ layout (`y`/`z`, `ä`/`ö`/`ü`/`ß`, `AltGr` third level).
    DeQwertz,
}

/// Semantic event produced by USB HID boot keyboards and mice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbHidEvent {
    /// Semantic keyboard stroke or primary pointer click.
    Input(InputEvent),
    /// Cursor moved to clamped `(x, y)` without emitting a click.
    PointerMoved { x: u32, y: u32 },
}

/// Stateful USB HID Boot Protocol keyboard decoder with 6-key rollover edge detection.
#[derive(Clone, Copy, Debug)]
pub struct UsbHidKeyboard {
    layout: HidLayout,
    prev_keys: [u8; 6],
}

impl UsbHidKeyboard {
    /// Primary code-free constructor binding the initial [`HidLayout`].
    #[must_use]
    pub const fn with_layout(layout: HidLayout) -> Self {
        Self {
            layout,
            prev_keys: [0; 6],
        }
    }

    /// Active keyboard layout.
    #[must_use]
    pub const fn layout(&self) -> HidLayout {
        self.layout
    }

    /// Switches the active keyboard layout (`EN` ↔ `DE`).
    pub fn set_layout(&mut self, layout: HidLayout) {
        self.layout = layout;
    }

    /// Consumes one 8-byte USB HID Boot Keyboard report and writes newly pressed semantic
    /// [`InputEvent::Key`] strokes into `out`, returning the number of emitted events (`0..=6`).
    pub fn decode_report(
        &mut self,
        report: &[u8; HID_BOOT_KBD_REPORT_LEN],
        out: &mut [InputEvent; 6],
    ) -> usize {
        let mod_byte = report[0];
        let keys: [u8; 6] = [
            report[2], report[3], report[4], report[5], report[6], report[7],
        ];
        // Ignore phantom rollover reports without corrupting previous-key state.
        if keys[0] == HID_USAGE_ERR_ROLLOVER {
            return 0;
        }

        let mods = Modifiers::new(
            (mod_byte & (MOD_LSHIFT | MOD_RSHIFT)) != 0,
            (mod_byte & (MOD_LCTRL | MOD_RCTRL)) != 0,
            (mod_byte & MOD_LALT) != 0,
            (mod_byte & MOD_RALT_GR) != 0,
        );

        let mut emitted = 0usize;
        for &usage in &keys {
            if usage == 0 || usage == HID_USAGE_CAPSLOCK_IGNORED {
                continue;
            }
            if self.prev_keys.contains(&usage) {
                continue;
            }
            if let Some(stroke) = self.decode_usage(usage, mods) {
                out[emitted] = InputEvent::Key(stroke);
                emitted += 1;
            }
        }
        self.prev_keys = keys;
        emitted
    }

    fn decode_usage(&self, usage: u8, mods: Modifiers) -> Option<KeyStroke> {
        let nav = match usage {
            0x28 | 0x58 => Some(KeyCode::Enter),
            0x29 => Some(KeyCode::Escape),
            0x2A => Some(KeyCode::Backspace),
            0x2B => Some(KeyCode::Tab),
            0x4A => Some(KeyCode::Home),
            0x4B => Some(KeyCode::PageUp),
            0x4C => Some(KeyCode::Delete),
            0x4D => Some(KeyCode::End),
            0x4E => Some(KeyCode::PageDown),
            0x4F => Some(KeyCode::ArrowRight),
            0x50 => Some(KeyCode::ArrowLeft),
            0x51 => Some(KeyCode::ArrowDown),
            0x52 => Some(KeyCode::ArrowUp),
            0x7F => Some(KeyCode::VolumeMute),
            0x80 => Some(KeyCode::VolumeUp),
            0x81 => Some(KeyCode::VolumeDown),
            _ => None,
        };
        if let Some(code) = nav {
            return Some(KeyStroke::new(code, mods, None));
        }

        if usage == 0x2C {
            let text = if mods.is_plain() { Some(' ') } else { None };
            return Some(KeyStroke::new(
                KeyCode::Char(KeyCap::uniform(' ')),
                mods,
                text,
            ));
        }

        if mods.alt_gr() && !mods.ctrl() && !mods.alt() {
            if let Some(ch) = self.alt_gr_char(usage) {
                return Some(KeyStroke::new(
                    KeyCode::Char(KeyCap::uniform(ch)),
                    mods,
                    Some(ch),
                ));
            }
        }

        let cap = match self.layout {
            HidLayout::EnUs => Self::en_us_keycap(usage)?,
            HidLayout::DeQwertz => Self::de_qwertz_keycap(usage)?,
        };
        let text = if mods.is_plain() {
            Some(cap.resolve(mods.shift()))
        } else {
            None
        };
        Some(KeyStroke::new(KeyCode::Char(cap), mods, text))
    }

    fn alt_gr_char(&self, usage: u8) -> Option<char> {
        if self.layout != HidLayout::DeQwertz {
            return None;
        }
        match usage {
            0x1F => Some('²'),
            0x20 => Some('³'),
            0x24 => Some('{'),
            0x25 => Some('['),
            0x26 => Some(']'),
            0x27 => Some('}'),
            0x2D => Some('\\'),
            0x14 => Some('@'),
            0x08 => Some('€'),
            0x30 => Some('~'),
            0x10 => Some('µ'),
            0x64 => Some('|'),
            _ => None,
        }
    }

    fn common_letter(usage: u8) -> Option<KeyCap> {
        Some(match usage {
            0x04 => KeyCap::ascii_letter('a'),
            0x05 => KeyCap::ascii_letter('b'),
            0x06 => KeyCap::ascii_letter('c'),
            0x07 => KeyCap::ascii_letter('d'),
            0x08 => KeyCap::ascii_letter('e'),
            0x09 => KeyCap::ascii_letter('f'),
            0x0A => KeyCap::ascii_letter('g'),
            0x0B => KeyCap::ascii_letter('h'),
            0x0C => KeyCap::ascii_letter('i'),
            0x0D => KeyCap::ascii_letter('j'),
            0x0E => KeyCap::ascii_letter('k'),
            0x0F => KeyCap::ascii_letter('l'),
            0x10 => KeyCap::ascii_letter('m'),
            0x11 => KeyCap::ascii_letter('n'),
            0x12 => KeyCap::ascii_letter('o'),
            0x13 => KeyCap::ascii_letter('p'),
            0x14 => KeyCap::ascii_letter('q'),
            0x15 => KeyCap::ascii_letter('r'),
            0x16 => KeyCap::ascii_letter('s'),
            0x17 => KeyCap::ascii_letter('t'),
            0x18 => KeyCap::ascii_letter('u'),
            0x19 => KeyCap::ascii_letter('v'),
            0x1A => KeyCap::ascii_letter('w'),
            0x1B => KeyCap::ascii_letter('x'),
            0x54 => KeyCap::uniform('/'),
            0x55 => KeyCap::uniform('*'),
            0x56 => KeyCap::uniform('-'),
            0x57 => KeyCap::uniform('+'),
            0x64 => KeyCap::new('<', '>'),
            _ => return None,
        })
    }

    fn en_us_keycap(usage: u8) -> Option<KeyCap> {
        if let Some(common) = Self::common_letter(usage) {
            return Some(common);
        }
        Some(match usage {
            0x1C => KeyCap::ascii_letter('y'),
            0x1D => KeyCap::ascii_letter('z'),
            0x1E => KeyCap::new('1', '!'),
            0x1F => KeyCap::new('2', '@'),
            0x20 => KeyCap::new('3', '#'),
            0x21 => KeyCap::new('4', '$'),
            0x22 => KeyCap::new('5', '%'),
            0x23 => KeyCap::new('6', '^'),
            0x24 => KeyCap::new('7', '&'),
            0x25 => KeyCap::new('8', '*'),
            0x26 => KeyCap::new('9', '('),
            0x27 => KeyCap::new('0', ')'),
            0x2D => KeyCap::new('-', '_'),
            0x2E => KeyCap::new('=', '+'),
            0x2F => KeyCap::new('[', '{'),
            0x30 => KeyCap::new(']', '}'),
            0x31 | 0x32 => KeyCap::new('\\', '|'),
            0x33 => KeyCap::new(';', ':'),
            0x34 => KeyCap::new('\'', '"'),
            0x35 => KeyCap::new('`', '~'),
            0x36 => KeyCap::new(',', '<'),
            0x37 => KeyCap::new('.', '>'),
            0x38 => KeyCap::new('/', '?'),
            _ => return None,
        })
    }

    fn de_qwertz_keycap(usage: u8) -> Option<KeyCap> {
        if let Some(common) = Self::common_letter(usage) {
            return Some(common);
        }
        Some(match usage {
            0x1C => KeyCap::ascii_letter('z'),
            0x1D => KeyCap::ascii_letter('y'),
            0x1E => KeyCap::new('1', '!'),
            0x1F => KeyCap::new('2', '"'),
            0x20 => KeyCap::new('3', '§'),
            0x21 => KeyCap::new('4', '$'),
            0x22 => KeyCap::new('5', '%'),
            0x23 => KeyCap::new('6', '&'),
            0x24 => KeyCap::new('7', '/'),
            0x25 => KeyCap::new('8', '('),
            0x26 => KeyCap::new('9', ')'),
            0x27 => KeyCap::new('0', '='),
            0x2D => KeyCap::new('ß', '?'),
            0x2E => KeyCap::new('´', '`'),
            0x2F => KeyCap::new('ü', 'Ü'),
            0x30 => KeyCap::new('+', '*'),
            0x31 | 0x32 => KeyCap::new('#', '\''),
            0x33 => KeyCap::new('ö', 'Ö'),
            0x34 => KeyCap::new('ä', 'Ä'),
            0x35 => KeyCap::new('^', '°'),
            0x36 => KeyCap::new(',', ';'),
            0x37 => KeyCap::new('.', ':'),
            0x38 => KeyCap::new('-', '_'),
            _ => return None,
        })
    }
}

/// Stateful USB HID Boot Protocol relative mouse decoder with clamped display coordinates.
#[derive(Clone, Copy, Debug)]
pub struct UsbHidMouse {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    left_down: bool,
}

impl UsbHidMouse {
    /// Primary code-free constructor starting the cursor centered inside `(width, height)`.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            x: width / 2,
            y: height / 2,
            left_down: false,
        }
    }

    /// Current clamped pointer coordinates `(x, y)`.
    #[must_use]
    pub const fn cursor(&self) -> (u32, u32) {
        (self.x, self.y)
    }

    /// Synchronizes cursor coordinates (clamped to screen bounds) with another input source.
    pub fn set_cursor(&mut self, x: u32, y: u32) {
        self.x = Self::clamp_axis(x as i64, self.width);
        self.y = Self::clamp_axis(y as i64, self.height);
    }

    /// Decodes a USB HID Boot Mouse report (`[buttons, dx: i8, dy: i8, ...]`).
    pub fn decode_report(&mut self, report: &[u8]) -> Option<UsbHidEvent> {
        if report.len() < HID_BOOT_MOUSE_MIN_LEN {
            return None;
        }
        let buttons = report[0];
        let dx = i64::from(report[1] as i8);
        let dy = i64::from(report[2] as i8);

        let next_x = Self::clamp_axis(i64::from(self.x) + dx, self.width);
        let next_y = Self::clamp_axis(i64::from(self.y) + dy, self.height);
        let moved = next_x != self.x || next_y != self.y;
        self.x = next_x;
        self.y = next_y;

        let left_now = (buttons & 1) != 0;
        let clicked = left_now && !self.left_down;
        self.left_down = left_now;

        if clicked {
            Some(UsbHidEvent::Input(InputEvent::click(self.x, self.y)))
        } else if moved {
            Some(UsbHidEvent::PointerMoved {
                x: self.x,
                y: self.y,
            })
        } else {
            None
        }
    }

    const fn clamp_axis(value: i64, limit: u32) -> u32 {
        if limit == 0 || value <= 0 {
            return 0;
        }
        let max = (limit - 1) as i64;
        if value > max {
            limit - 1
        } else {
            value as u32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_hid_keyboard_decodes_en_us_de_qwertz_altgr_and_ignores_capslock() {
        let mut kbd = UsbHidKeyboard::with_layout(HidLayout::DeQwertz);
        let mut out = [InputEvent::typed(' '); 6];

        // Press 'z' (usage 0x1C on DE) and ignore CapsLock (0x39).
        let n = kbd.decode_report(&[0, 0, 0x1C, 0x39, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], InputEvent::typed('z'));

        // Holding 'z' while pressing 'y' (usage 0x1D on DE) only emits 'y'.
        let n = kbd.decode_report(&[0, 0, 0x1C, 0x1D, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], InputEvent::typed('y'));

        // Release all, then AltGr + Q -> '@'.
        assert_eq!(kbd.decode_report(&[0; 8], &mut out), 0);
        let n = kbd.decode_report(&[MOD_RALT_GR, 0, 0x14, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(
            out[0],
            InputEvent::Key(KeyStroke::new(
                KeyCode::Char(KeyCap::uniform('@')),
                Modifiers::new(false, false, false, true),
                Some('@'),
            ))
        );

        // Switch to EN-US: usage 0x1C becomes 'y', Shift+2 becomes '@'.
        kbd.set_layout(HidLayout::EnUs);
        assert_eq!(kbd.decode_report(&[0; 8], &mut out), 0);
        let n = kbd.decode_report(&[MOD_LSHIFT, 0, 0x1F, 0, 0, 0, 0, 0], &mut out);
        assert_eq!(n, 1);
        assert_eq!(
            out[0],
            InputEvent::Key(KeyStroke::new(
                KeyCode::Char(KeyCap::new('2', '@')),
                Modifiers::new(true, false, false, false),
                Some('@'),
            ))
        );

        // USB HID Keyboard Page 0x07 volume usages: 0x80 (Up), 0x81 (Down), 0x7F (Mute).
        assert_eq!(kbd.decode_report(&[0; 8], &mut out), 0);
        assert_eq!(kbd.decode_report(&[0, 0, 0x80, 0, 0, 0, 0, 0], &mut out), 1);
        assert_eq!(out[0], InputEvent::plain(KeyCode::VolumeUp));
        assert_eq!(kbd.decode_report(&[0, 0, 0x81, 0, 0, 0, 0, 0], &mut out), 1);
        assert_eq!(out[0], InputEvent::plain(KeyCode::VolumeDown));
        assert_eq!(kbd.decode_report(&[0, 0, 0x7F, 0, 0, 0, 0, 0], &mut out), 1);
        assert_eq!(out[0], InputEvent::plain(KeyCode::VolumeMute));
    }

    #[test]
    fn usb_hid_mouse_clamps_coordinates_and_emits_click_on_rising_edge() {
        let mut mouse = UsbHidMouse::new(2160, 1440);
        assert_eq!(mouse.cursor(), (1080, 720));

        // Move right +20, up -10 without button -> PointerMoved
        let ev = mouse.decode_report(&[0x00, 20, (-10i8) as u8]).unwrap();
        assert_eq!(ev, UsbHidEvent::PointerMoved { x: 1100, y: 710 });

        // Left button press -> InputEvent::click
        let click = mouse.decode_report(&[0x01, 0, 0]).unwrap();
        assert_eq!(click, UsbHidEvent::Input(InputEvent::click(1100, 710)));

        // Holding left button without motion emits nothing (rising-edge click only).
        assert_eq!(mouse.decode_report(&[0x01, 0, 0]), None);
    }
}
