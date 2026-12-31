//! Badger Arcade dark OLED color palette and shared UI button tags.

use badger_compositor::Color;

pub(crate) const BG_BLACK: Color = Color::rgb(0x00, 0x00, 0x00);
pub(crate) const HEADER_DIVIDER: Color = Color::rgb(0x16, 0x22, 0x38);
pub(crate) const ACCENT_BLUE_GLOW: Color = Color::rgb(0x1E, 0x78, 0xFF);
pub(crate) const ACCENT_BLUE_SOFT: Color = Color::rgb(0x10, 0x36, 0x74);
pub(crate) const STATUS_ONLINE: Color = Color::rgb(0x64, 0xE6, 0x9C);
pub(crate) const DANGER_FILL: Color = Color::rgb(0x46, 0x16, 0x1E);
pub(crate) const DANGER_BORDER: Color = Color::rgb(0xF0, 0x48, 0x56);
pub(crate) const TILE_BORDER_IDLE: Color = Color::rgb(0x28, 0x30, 0x3E);
pub(crate) const TILE_BORDER_ACTIVE: Color = Color::rgb(0xF2, 0xF7, 0xFF);
pub(crate) const CARD_BG: Color = Color::rgb(0x0E, 0x11, 0x18);
pub(crate) const CARD_BORDER: Color = Color::rgb(0x26, 0x32, 0x46);
pub(crate) const TEXT_PRIMARY: Color = Color::rgb(0xF4, 0xF7, 0xFC);
pub(crate) const TEXT_SECONDARY: Color = Color::rgb(0x98, 0xA8, 0xC2);
pub(crate) const TEXT_MUTED: Color = Color::rgb(0x68, 0x76, 0x8E);
pub(crate) const PILL_BG: Color = Color::rgb(0x16, 0x20, 0x32);

pub(crate) const BTN_SELECT: &str = "SELECT";
pub(crate) const BTN_CONFIRM: &str = "B3";
