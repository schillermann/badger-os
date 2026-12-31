#![allow(dead_code)]

use badger_compositor::{Color, Framebuffer, GamepadState, Rect, SliceFramebuffer};
use badger_console::{
    ConsoleCompositor, ConsoleInput, ConsoleSession, BACK_GAMEPAD_BUTTON, CONFIRM_GAMEPAD_BUTTON,
    MENU_GAMEPAD_BUTTON, START_GAMEPAD_BUTTON,
};

pub const PAD_IDLE: GamepadState = GamepadState::new(0, 0, 0);
pub const PAD_LEFT: GamepadState = GamepadState::new(0, GamepadState::DIR_LEFT, 0);
pub const PAD_RIGHT: GamepadState = GamepadState::new(0, GamepadState::DIR_RIGHT, 0);
pub const PAD_DOWN: GamepadState = GamepadState::new(0, GamepadState::DIR_DOWN, 0);
pub const PAD_SELECT: GamepadState = pad_button(MENU_GAMEPAD_BUTTON);
pub const PAD_START: GamepadState = pad_button(START_GAMEPAD_BUTTON);
pub const PAD_BACK: GamepadState = pad_button(BACK_GAMEPAD_BUTTON);
pub const PAD_CONFIRM: GamepadState = pad_button(CONFIRM_GAMEPAD_BUTTON);

pub const fn pad_button(number: u8) -> GamepadState {
    GamepadState::new(0, 0, 1u16 << (number - 1))
}

/// Releases any held buttons and sends a single rising-edge gamepad state to `session`.
pub fn tap(session: &mut ConsoleSession, state: GamepadState) -> bool {
    let _ = session.handle_input(ConsoleInput::Gamepad(PAD_IDLE));
    session.handle_input(ConsoleInput::Gamepad(state))
}

/// Renders `session` onto a `width x height` framebuffer and returns `(checksum, top_left_pixel)`.
pub fn render_checksum(session: &ConsoleSession, width: u32, height: u32) -> (u64, Color) {
    let mut pixels = vec![0u32; (width * height) as usize];
    let mut fb = SliceFramebuffer::new(&mut pixels, width, height).expect("valid framebuffer");
    ConsoleCompositor::new().render(session, &mut fb);
    let bg = fb.get_pixel(0, 0);
    (fb.checksum(), bg)
}

/// Renders `session` onto `width x height` and returns `(fnv1a_hash, non_black_pixels)` for `region`.
pub fn region_stats(
    session: &ConsoleSession,
    width: u32,
    height: u32,
    region: Rect,
) -> (u64, usize) {
    let mut pixels = vec![0u32; (width * height) as usize];
    let mut fb = SliceFramebuffer::new(&mut pixels, width, height).expect("valid framebuffer");
    ConsoleCompositor::new().render(session, &mut fb);

    let mut non_black = 0usize;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for y in region.y()..region.bottom() {
        for x in region.x()..region.right() {
            let raw = fb.get_pixel(x, y).raw();
            if (raw & 0x00FF_FFFF) != 0 {
                non_black += 1;
            }
            hash ^= u64::from(raw);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    (hash, non_black)
}
