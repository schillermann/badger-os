//! Badger Arcade dark OLED color palette and shared UI button tags.

use badger_compositor::Color;
pub(crate) use badger_compositor::{
    MODAL_ACCENT as ACCENT_BLUE_GLOW, MODAL_ACCENT_SOFT as ACCENT_BLUE_SOFT,
    MODAL_ACTIVE_RING as TILE_BORDER_ACTIVE, MODAL_BG as CARD_BG, MODAL_BORDER as CARD_BORDER,
    MODAL_DIVIDER as HEADER_DIVIDER, MODAL_TEXT_PRIMARY as TEXT_PRIMARY,
    MODAL_TEXT_SECONDARY as TEXT_SECONDARY,
};

pub(crate) const BG_BLACK: Color = Color::rgb(0x00, 0x00, 0x00);
pub(crate) const STATUS_ONLINE: Color = Color::rgb(0x64, 0xE6, 0x9C);
pub(crate) const TILE_BORDER_IDLE: Color = Color::rgb(0x28, 0x30, 0x3E);
pub(crate) const TEXT_MUTED: Color = Color::rgb(0x68, 0x76, 0x8E);

pub(crate) const BTN_SELECT: &str = "SELECT";
pub(crate) const BTN_CONFIRM: &str = "B3";
