//! AT Set-1 (i8042 translated) PS/2 keyboard scancode decoder ([`Ps2Keyboard`]) supporting
//! EN-US QWERTY and DE-QWERTZ layouts, `0xE0` extended navigation keys, `Shift`/`Ctrl`/`Alt`/
//! `AltGr` modifiers, and strictly zero `CapsLock` baggage (`G5`).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_abi::LanguageTag;
use badger_compositor::{InputEvent, KeyCap, KeyCode, KeyStroke, Modifiers};

/// Extended scancode prefix byte (`0xE0`).
const SCANCODE_EXTENDED_PREFIX: u8 = 0xE0;
/// Break (key-release) bit on Set-1 scancodes (`0x80`).
const SCANCODE_BREAK_MASK: u8 = 0x80;

/// Legacy `CapsLock` Set-1 scancode (`0x3A`) — intentionally ignored per `G5`.
const SCANCODE_CAPSLOCK_IGNORED: u8 = 0x3A;

/// Supported physical PS/2 keyboard layouts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ps2Layout {
    /// Standard US QWERTY layout.
    #[default]
    EnUs,
    /// Standard German ISO QWERTZ layout (`y`/`z`, `ä`/`ö`/`ü`/`ß`, `AltGr` third level).
    DeQwertz,
}

impl Ps2Layout {
    /// Derives the default physical keyboard layout for a [`LanguageTag`].
    #[must_use]
    pub const fn for_language(lang: LanguageTag) -> Self {
        if lang.base_tag().matches(LanguageTag::DE) {
            Self::DeQwertz
        } else {
            Self::EnUs
        }
    }

    /// Toggles between [`Self::EnUs`] and [`Self::DeQwertz`].
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::EnUs => Self::DeQwertz,
            Self::DeQwertz => Self::EnUs,
        }
    }

    /// Short status-bar tag (`"EN"` or `"DE"`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::EnUs => "EN",
            Self::DeQwertz => "DE",
        }
    }
}

/// Typed `0xE0` extended scancode prefix state (no naked boolean flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExtendedPrefix {
    None,
    E0,
}

/// Stateful AT Set-1 PS/2 keyboard decoder emitting semantic [`InputEvent::Key`] strokes.
#[derive(Clone, Copy, Debug)]
pub struct Ps2Keyboard {
    layout: Ps2Layout,
    prefix: ExtendedPrefix,
    left_shift: bool,
    right_shift: bool,
    left_ctrl: bool,
    right_ctrl: bool,
    left_alt: bool,
    right_alt_gr: bool,
}

impl Ps2Keyboard {
    /// Primary code-free constructor binding the initial [`Ps2Layout`].
    #[must_use]
    pub const fn with_layout(layout: Ps2Layout) -> Self {
        Self {
            layout,
            prefix: ExtendedPrefix::None,
            left_shift: false,
            right_shift: false,
            left_ctrl: false,
            right_ctrl: false,
            left_alt: false,
            right_alt_gr: false,
        }
    }

    /// Secondary constructor defaulting to [`Ps2Layout::EnUs`].
    #[must_use]
    pub const fn new() -> Self {
        Self::with_layout(Ps2Layout::EnUs)
    }

    /// Active keyboard layout.
    #[must_use]
    pub const fn layout(&self) -> Ps2Layout {
        self.layout
    }

    /// Switches the active physical keyboard layout.
    pub fn set_layout(&mut self, layout: Ps2Layout) {
        self.layout = layout;
    }

    /// Current effective modifier snapshot.
    #[must_use]
    pub const fn modifiers(&self) -> Modifiers {
        Modifiers::new(
            self.left_shift || self.right_shift,
            self.left_ctrl || self.right_ctrl,
            self.left_alt,
            self.right_alt_gr,
        )
    }

    /// Feeds one raw AT Set-1 scancode byte from i8042 port `0x60` and returns a semantic
    /// [`InputEvent::Key`] on key press (updating internal modifier state on make/break).
    pub fn feed_scancode(&mut self, raw: u8) -> Option<InputEvent> {
        if raw == SCANCODE_EXTENDED_PREFIX {
            self.prefix = ExtendedPrefix::E0;
            return None;
        }
        let extended = self.prefix == ExtendedPrefix::E0;
        self.prefix = ExtendedPrefix::None;

        let released = (raw & SCANCODE_BREAK_MASK) != 0;
        let make = raw & !SCANCODE_BREAK_MASK;

        if self.absorb_modifier(make, extended, !released) {
            return None;
        }
        if released || (!extended && make == SCANCODE_CAPSLOCK_IGNORED) {
            return None;
        }

        let mods = self.modifiers();
        if extended {
            return Self::decode_extended_key(make, mods).map(InputEvent::Key);
        }
        self.decode_standard_key(make, mods).map(InputEvent::Key)
    }

    fn absorb_modifier(&mut self, make: u8, extended: bool, pressed: bool) -> bool {
        match (extended, make) {
            (false, 0x2A) => {
                self.left_shift = pressed;
                true
            }
            (false, 0x36) => {
                self.right_shift = pressed;
                true
            }
            (false, 0x1D) => {
                self.left_ctrl = pressed;
                true
            }
            (true, 0x1D) => {
                self.right_ctrl = pressed;
                true
            }
            (false, 0x38) => {
                self.left_alt = pressed;
                true
            }
            (true, 0x38) => {
                self.right_alt_gr = pressed;
                true
            }
            _ => false,
        }
    }

    fn decode_extended_key(make: u8, mods: Modifiers) -> Option<KeyStroke> {
        let code = match make {
            0x1C => KeyCode::Enter,
            0x20 => KeyCode::VolumeMute,
            0x2E => KeyCode::VolumeDown,
            0x30 => KeyCode::VolumeUp,
            0x35 => {
                let cap = KeyCap::uniform('/');
                let text = if mods.is_plain() { Some('/') } else { None };
                return Some(KeyStroke::new(KeyCode::Char(cap), mods, text));
            }
            0x47 => KeyCode::Home,
            0x48 => KeyCode::ArrowUp,
            0x49 => KeyCode::PageUp,
            0x4B => KeyCode::ArrowLeft,
            0x4D => KeyCode::ArrowRight,
            0x4F => KeyCode::End,
            0x50 => KeyCode::ArrowDown,
            0x51 => KeyCode::PageDown,
            0x53 => KeyCode::Delete,
            _ => return None,
        };
        Some(KeyStroke::new(code, mods, None))
    }

    fn decode_standard_key(&self, make: u8, mods: Modifiers) -> Option<KeyStroke> {
        match make {
            0x01 => return Some(KeyStroke::new(KeyCode::Escape, mods, None)),
            0x0E => return Some(KeyStroke::new(KeyCode::Backspace, mods, None)),
            0x0F => return Some(KeyStroke::new(KeyCode::Tab, mods, None)),
            0x1C => return Some(KeyStroke::new(KeyCode::Enter, mods, None)),
            0x39 => {
                let text = if mods.is_plain() { Some(' ') } else { None };
                return Some(KeyStroke::new(
                    KeyCode::Char(KeyCap::uniform(' ')),
                    mods,
                    text,
                ));
            }
            _ => {}
        }

        if mods.alt_gr() && !mods.ctrl() && !mods.alt() {
            if let Some(ch) = self.alt_gr_char(make) {
                return Some(KeyStroke::new(
                    KeyCode::Char(KeyCap::uniform(ch)),
                    mods,
                    Some(ch),
                ));
            }
        }

        let cap = self.keycap(make)?;
        let text = if mods.is_plain() {
            Some(cap.resolve(mods.shift()))
        } else {
            None
        };
        Some(KeyStroke::new(KeyCode::Char(cap), mods, text))
    }

    fn alt_gr_char(&self, make: u8) -> Option<char> {
        if self.layout != Ps2Layout::DeQwertz {
            return None;
        }
        match make {
            0x03 => Some('²'),
            0x04 => Some('³'),
            0x08 => Some('{'),
            0x09 => Some('['),
            0x0A => Some(']'),
            0x0B => Some('}'),
            0x0C => Some('\\'),
            0x10 => Some('@'),
            0x12 => Some('€'),
            0x1B => Some('~'),
            0x32 => Some('µ'),
            0x56 => Some('|'),
            _ => None,
        }
    }

    fn keycap(&self, make: u8) -> Option<KeyCap> {
        match self.layout {
            Ps2Layout::EnUs => Self::en_us_keycap(make),
            Ps2Layout::DeQwertz => Self::de_qwertz_keycap(make),
        }
    }

    fn en_us_keycap(make: u8) -> Option<KeyCap> {
        Some(match make {
            0x02 => KeyCap::new('1', '!'),
            0x03 => KeyCap::new('2', '@'),
            0x04 => KeyCap::new('3', '#'),
            0x05 => KeyCap::new('4', '$'),
            0x06 => KeyCap::new('5', '%'),
            0x07 => KeyCap::new('6', '^'),
            0x08 => KeyCap::new('7', '&'),
            0x09 => KeyCap::new('8', '*'),
            0x0A => KeyCap::new('9', '('),
            0x0B => KeyCap::new('0', ')'),
            0x0C => KeyCap::new('-', '_'),
            0x0D => KeyCap::new('=', '+'),
            0x10 => KeyCap::ascii_letter('q'),
            0x11 => KeyCap::ascii_letter('w'),
            0x12 => KeyCap::ascii_letter('e'),
            0x13 => KeyCap::ascii_letter('r'),
            0x14 => KeyCap::ascii_letter('t'),
            0x15 => KeyCap::ascii_letter('y'),
            0x16 => KeyCap::ascii_letter('u'),
            0x17 => KeyCap::ascii_letter('i'),
            0x18 => KeyCap::ascii_letter('o'),
            0x19 => KeyCap::ascii_letter('p'),
            0x1A => KeyCap::new('[', '{'),
            0x1B => KeyCap::new(']', '}'),
            0x1E => KeyCap::ascii_letter('a'),
            0x1F => KeyCap::ascii_letter('s'),
            0x20 => KeyCap::ascii_letter('d'),
            0x21 => KeyCap::ascii_letter('f'),
            0x22 => KeyCap::ascii_letter('g'),
            0x23 => KeyCap::ascii_letter('h'),
            0x24 => KeyCap::ascii_letter('j'),
            0x25 => KeyCap::ascii_letter('k'),
            0x26 => KeyCap::ascii_letter('l'),
            0x27 => KeyCap::new(';', ':'),
            0x28 => KeyCap::new('\'', '"'),
            0x29 => KeyCap::new('`', '~'),
            0x2B => KeyCap::new('\\', '|'),
            0x2C => KeyCap::ascii_letter('z'),
            0x2D => KeyCap::ascii_letter('x'),
            0x2E => KeyCap::ascii_letter('c'),
            0x2F => KeyCap::ascii_letter('v'),
            0x30 => KeyCap::ascii_letter('b'),
            0x31 => KeyCap::ascii_letter('n'),
            0x32 => KeyCap::ascii_letter('m'),
            0x33 => KeyCap::new(',', '<'),
            0x34 => KeyCap::new('.', '>'),
            0x35 => KeyCap::new('/', '?'),
            0x37 => KeyCap::uniform('*'),
            0x4A => KeyCap::uniform('-'),
            0x4E => KeyCap::uniform('+'),
            0x56 => KeyCap::new('<', '>'),
            _ => return None,
        })
    }

    fn de_qwertz_keycap(make: u8) -> Option<KeyCap> {
        Some(match make {
            0x02 => KeyCap::new('1', '!'),
            0x03 => KeyCap::new('2', '"'),
            0x04 => KeyCap::new('3', '§'),
            0x05 => KeyCap::new('4', '$'),
            0x06 => KeyCap::new('5', '%'),
            0x07 => KeyCap::new('6', '&'),
            0x08 => KeyCap::new('7', '/'),
            0x09 => KeyCap::new('8', '('),
            0x0A => KeyCap::new('9', ')'),
            0x0B => KeyCap::new('0', '='),
            0x0C => KeyCap::new('ß', '?'),
            0x0D => KeyCap::new('´', '`'),
            0x10 => KeyCap::ascii_letter('q'),
            0x11 => KeyCap::ascii_letter('w'),
            0x12 => KeyCap::ascii_letter('e'),
            0x13 => KeyCap::ascii_letter('r'),
            0x14 => KeyCap::ascii_letter('t'),
            0x15 => KeyCap::ascii_letter('z'),
            0x16 => KeyCap::ascii_letter('u'),
            0x17 => KeyCap::ascii_letter('i'),
            0x18 => KeyCap::ascii_letter('o'),
            0x19 => KeyCap::ascii_letter('p'),
            0x1A => KeyCap::new('ü', 'Ü'),
            0x1B => KeyCap::new('+', '*'),
            0x1E => KeyCap::ascii_letter('a'),
            0x1F => KeyCap::ascii_letter('s'),
            0x20 => KeyCap::ascii_letter('d'),
            0x21 => KeyCap::ascii_letter('f'),
            0x22 => KeyCap::ascii_letter('g'),
            0x23 => KeyCap::ascii_letter('h'),
            0x24 => KeyCap::ascii_letter('j'),
            0x25 => KeyCap::ascii_letter('k'),
            0x26 => KeyCap::ascii_letter('l'),
            0x27 => KeyCap::new('ö', 'Ö'),
            0x28 => KeyCap::new('ä', 'Ä'),
            0x29 => KeyCap::new('^', '°'),
            0x2B => KeyCap::new('#', '\''),
            0x2C => KeyCap::ascii_letter('y'),
            0x2D => KeyCap::ascii_letter('x'),
            0x2E => KeyCap::ascii_letter('c'),
            0x2F => KeyCap::ascii_letter('v'),
            0x30 => KeyCap::ascii_letter('b'),
            0x31 => KeyCap::ascii_letter('n'),
            0x32 => KeyCap::ascii_letter('m'),
            0x33 => KeyCap::new(',', ';'),
            0x34 => KeyCap::new('.', ':'),
            0x35 => KeyCap::new('-', '_'),
            0x37 => KeyCap::uniform('*'),
            0x4A => KeyCap::uniform('-'),
            0x4E => KeyCap::uniform('+'),
            0x56 => KeyCap::new('<', '>'),
            _ => return None,
        })
    }
}

impl Default for Ps2Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn en_us_and_de_qwertz_decode_shifted_umlauts_altgr_and_ignore_capslock() {
        let mut kbd = Ps2Keyboard::new();

        // CapsLock (0x3A) must be ignored per G5 and must not uppercase subsequent letters.
        assert_eq!(kbd.feed_scancode(0x3A), None);
        assert_eq!(kbd.feed_scancode(0xBA), None);
        let a = kbd.feed_scancode(0x1E).unwrap().as_key().unwrap();
        assert_eq!(a.text(), Some('a'));

        // Shift + 'a' -> 'A'.
        assert_eq!(kbd.feed_scancode(0x2A), None);
        let big_a = kbd.feed_scancode(0x1E).unwrap().as_key().unwrap();
        assert_eq!(big_a.text(), Some('A'));
        assert_eq!(kbd.feed_scancode(0xAA), None);

        // Switch to DE-QWERTZ: 0x15 -> 'z', 0x28 -> 'ä', AltGr (E0 38) + Q (0x10) -> '@'.
        kbd.set_layout(Ps2Layout::DeQwertz);
        assert_eq!(
            kbd.feed_scancode(0x15).unwrap().as_key().unwrap().text(),
            Some('z')
        );
        assert_eq!(
            kbd.feed_scancode(0x28).unwrap().as_key().unwrap().text(),
            Some('ä')
        );
        assert_eq!(kbd.feed_scancode(0xE0), None);
        assert_eq!(kbd.feed_scancode(0x38), None);
        assert_eq!(
            kbd.feed_scancode(0x10).unwrap().as_key().unwrap().text(),
            Some('@')
        );
        assert_eq!(kbd.feed_scancode(0xE0), None);
        assert_eq!(kbd.feed_scancode(0xB8), None);
    }

    #[test]
    fn extended_arrows_delete_and_alt_shortcuts_decode_semantically() {
        let mut kbd = Ps2Keyboard::new();

        // E0 48 -> ArrowUp, E0 53 -> Delete.
        assert_eq!(kbd.feed_scancode(0xE0), None);
        assert_eq!(
            kbd.feed_scancode(0x48).unwrap().as_key().unwrap().code(),
            KeyCode::ArrowUp
        );
        assert_eq!(kbd.feed_scancode(0xE0), None);
        assert_eq!(
            kbd.feed_scancode(0x53).unwrap().as_key().unwrap().code(),
            KeyCode::Delete
        );

        // Left Alt + Tab -> Alt+Tab shortcut with no text insertion.
        assert_eq!(kbd.feed_scancode(0x38), None);
        let alt_tab = kbd.feed_scancode(0x0F).unwrap().as_key().unwrap();
        assert!(alt_tab.is_alt_code(KeyCode::Tab));
        assert_eq!(alt_tab.text(), None);
        assert_eq!(kbd.feed_scancode(0xB8), None);

        // Extended multimedia volume keys: E0 30 (VolUp), E0 2E (VolDown), E0 20 (Mute).
        assert_eq!(kbd.feed_scancode(0xE0), None);
        assert_eq!(
            kbd.feed_scancode(0x30).unwrap().as_key().unwrap().code(),
            KeyCode::VolumeUp
        );
        assert_eq!(kbd.feed_scancode(0xE0), None);
        assert_eq!(
            kbd.feed_scancode(0x2E).unwrap().as_key().unwrap().code(),
            KeyCode::VolumeDown
        );
        assert_eq!(kbd.feed_scancode(0xE0), None);
        assert_eq!(
            kbd.feed_scancode(0x20).unwrap().as_key().unwrap().code(),
            KeyCode::VolumeMute
        );
    }
}
