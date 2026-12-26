//! Standard 3-byte PS/2 relative mouse / Elantech touchpad decoder ([`Ps2Mouse`]).
//!
//! Works directly with the Asus Eee PC 1015PX `ETPS/2 Elantech Touchpad` in its standard
//! reset/streaming mode (zero proprietary protocol required), clamping cursor coordinates
//! to display bounds and emitting [`InputEvent::PointerClick`] on left-button rising edges.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_compositor::InputEvent;

/// Bit 0 of packet byte 0: primary (left) button pressed.
const BTN_LEFT_MASK: u8 = 1 << 0;
/// Bit 1 of packet byte 0: secondary (right) button pressed.
const BTN_RIGHT_MASK: u8 = 1 << 1;
/// Bit 3 of packet byte 0: architectural sync bit (always `1` in byte 0).
const SYNC_ALWAYS_ONE: u8 = 1 << 3;
/// Bit 4 of packet byte 0: X delta sign bit (negative when set).
const X_SIGN_MASK: u8 = 1 << 4;
/// Bit 5 of packet byte 0: Y delta sign bit (negative when set).
const Y_SIGN_MASK: u8 = 1 << 5;
/// Bit 6 of packet byte 0: X delta overflow flag.
const X_OVERFLOW_MASK: u8 = 1 << 6;
/// Bit 7 of packet byte 0: Y delta overflow flag.
const Y_OVERFLOW_MASK: u8 = 1 << 7;

/// Immutable pointer update produced upon completing a 3-byte PS/2 mouse/touchpad packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ps2PointerUpdate {
    x: u32,
    y: u32,
    moved: bool,
    left_pressed: bool,
    right_pressed: bool,
    click: Option<InputEvent>,
}

impl Ps2PointerUpdate {
    /// Clamped horizontal cursor coordinate in pixels.
    #[must_use]
    pub const fn x(self) -> u32 {
        self.x
    }

    /// Clamped vertical cursor coordinate in pixels.
    #[must_use]
    pub const fn y(self) -> u32 {
        self.y
    }

    /// Returns `true` if cursor coordinates changed on this packet.
    #[must_use]
    pub const fn moved(self) -> bool {
        self.moved
    }

    /// Current primary (left) button state.
    #[must_use]
    pub const fn left_pressed(self) -> bool {
        self.left_pressed
    }

    /// Current secondary (right) button state.
    #[must_use]
    pub const fn right_pressed(self) -> bool {
        self.right_pressed
    }

    /// Semantic [`InputEvent::PointerClick`] emitted on left-button rising edge.
    #[must_use]
    pub const fn click(self) -> Option<InputEvent> {
        self.click
    }
}

/// Stateful 3-byte PS/2 mouse/touchpad packet assembler with automatic bit-3 resynchronization.
#[derive(Clone, Copy, Debug)]
pub struct Ps2Mouse {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    packet: [u8; 3],
    phase: u8,
    left_down: bool,
}

impl Ps2Mouse {
    /// Primary code-free constructor starting the cursor centered inside `(width, height)`.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            x: width / 2,
            y: height / 2,
            packet: [0; 3],
            phase: 0,
            left_down: false,
        }
    }

    /// Current clamped cursor position `(x, y)`.
    #[must_use]
    pub const fn cursor(&self) -> (u32, u32) {
        (self.x, self.y)
    }

    /// Synchronizes cursor coordinates (clamped to display bounds) with another pointer source.
    pub fn set_cursor(&mut self, x: u32, y: u32) {
        self.x = Self::clamp_axis(x as i32, self.width);
        self.y = Self::clamp_axis(y as i32, self.height);
    }

    /// Updates clamping bounds after a display geometry change.
    pub fn set_bounds(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.x = Self::clamp_axis(self.x as i32, width);
        self.y = Self::clamp_axis(self.y as i32, height);
    }

    /// Feeds one byte from the auxiliary PS/2 port (`STATUS_AUX_DATA` set). Returns a
    /// [`Ps2PointerUpdate`] once a full synchronized 3-byte packet is assembled.
    pub fn feed_byte(&mut self, byte: u8) -> Option<Ps2PointerUpdate> {
        if self.phase == 0 && (byte & SYNC_ALWAYS_ONE) == 0 {
            // Re-synchronize: byte 0 of a valid PS/2 packet always has bit 3 set.
            return None;
        }
        self.packet[self.phase as usize] = byte;
        self.phase += 1;
        if self.phase < 3 {
            return None;
        }
        self.phase = 0;

        let flags = self.packet[0];
        let prev_x = self.x;
        let prev_y = self.y;

        if (flags & (X_OVERFLOW_MASK | Y_OVERFLOW_MASK)) == 0 {
            let dx = Self::decode_signed_9bit(self.packet[1], (flags & X_SIGN_MASK) != 0);
            let dy_up = Self::decode_signed_9bit(self.packet[2], (flags & Y_SIGN_MASK) != 0);
            // PS/2 +Y points upward; screen framebuffer +Y points downward.
            let next_x = (self.x as i32).saturating_add(dx);
            let next_y = (self.y as i32).saturating_sub(dy_up);
            self.x = Self::clamp_axis(next_x, self.width);
            self.y = Self::clamp_axis(next_y, self.height);
        }

        let left_pressed = (flags & BTN_LEFT_MASK) != 0;
        let right_pressed = (flags & BTN_RIGHT_MASK) != 0;
        let click = if left_pressed && !self.left_down {
            Some(InputEvent::click(self.x, self.y))
        } else {
            None
        };
        self.left_down = left_pressed;

        Some(Ps2PointerUpdate {
            x: self.x,
            y: self.y,
            moved: self.x != prev_x || self.y != prev_y,
            left_pressed,
            right_pressed,
            click,
        })
    }

    const fn decode_signed_9bit(raw: u8, negative: bool) -> i32 {
        if negative {
            (raw as i32) - 256
        } else {
            raw as i32
        }
    }

    const fn clamp_axis(value: i32, limit: u32) -> u32 {
        if limit == 0 || value <= 0 {
            0
        } else {
            let max = limit - 1;
            let v = value as u32;
            if v > max {
                max
            } else {
                v
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps2_mouse_decodes_3byte_packets_resyncs_clamps_and_emits_left_click() {
        let mut mouse = Ps2Mouse::new(1024, 600);
        assert_eq!(mouse.cursor(), (512, 300));

        // Out-of-sync garbage byte (bit 3 == 0) is discarded cleanly.
        assert_eq!(mouse.feed_byte(0x00), None);

        // Move right +20, up +10 (screen Y decreases by 10), left button pressed.
        assert_eq!(mouse.feed_byte(SYNC_ALWAYS_ONE | BTN_LEFT_MASK), None);
        assert_eq!(mouse.feed_byte(20), None);
        let up = mouse.feed_byte(10).unwrap();
        assert!(up.moved());
        assert_eq!((up.x(), up.y()), (532, 290));
        assert_eq!(up.click(), Some(InputEvent::click(532, 290)));

        // Holding left button while moving left -12, down -5 (negative Y -> screen Y increases)
        // must NOT re-emit a duplicate click.
        let neg_flags = SYNC_ALWAYS_ONE | BTN_LEFT_MASK | X_SIGN_MASK | Y_SIGN_MASK;
        assert_eq!(mouse.feed_byte(neg_flags), None);
        assert_eq!(mouse.feed_byte((-12i8) as u8), None);
        let drag = mouse.feed_byte((-5i8) as u8).unwrap();
        assert_eq!((drag.x(), drag.y()), (520, 295));
        assert_eq!(drag.click(), None);

        // Release left button, then verify clamping at (0, 0).
        assert_eq!(mouse.feed_byte(SYNC_ALWAYS_ONE), None);
        assert_eq!(mouse.feed_byte(0), None);
        let rel = mouse.feed_byte(0).unwrap();
        assert!(!rel.left_pressed());
        assert_eq!(rel.click(), None);
    }
}
