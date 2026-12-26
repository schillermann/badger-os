//! # `badger-ps2`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Classic PC i8042 PS/2 keyboard &
//! mouse/Elantech-touchpad driver for Badger OS:
//! - [`I8042Controller`] over confined `badger_x86_64::PortBus` windows (`0x60` / `0x64`)
//! - [`Ps2Keyboard`] decoding AT Set-1 + `0xE0` extended scancodes (EN-US & DE-QWERTZ, zero `CapsLock`)
//! - [`Ps2Mouse`] decoding standard 3-byte PS/2 packets (compatible with `ETPS/2 Elantech Touchpad`)
//! - [`Ps2InputDevice`] cohesive facade uniting controller polling, keyboard decoding, and pointer state

#![no_std]
#![forbid(unsafe_code)]

pub mod controller;
pub mod keyboard;
pub mod mouse;

pub use controller::{
    I8042Controller, Ps2Fault, Ps2PacketByte, CMD_DISABLE_AUX, CMD_DISABLE_KBD, CMD_ENABLE_AUX,
    CMD_ENABLE_KBD, CMD_READ_CONFIG, CMD_WRITE_AUX, CMD_WRITE_CONFIG, DEV_ACK, DEV_ENABLE_SCANNING,
    DEV_SET_DEFAULTS, PS2_DATA_PORT, PS2_STATUS_CMD_PORT, STATUS_AUX_DATA, STATUS_BUS_ABSENT,
    STATUS_INPUT_FULL, STATUS_OUTPUT_FULL,
};
pub use keyboard::{Ps2Keyboard, Ps2Layout};
pub use mouse::{Ps2Mouse, Ps2PointerUpdate};

use badger_compositor::InputEvent;
use badger_x86_64::PortBus;

/// Semantic event produced by [`Ps2InputDevice::poll_next`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ps2Event {
    /// Semantic keyboard stroke or primary pointer click for `DesktopControls`.
    Input(InputEvent),
    /// Cursor moved to `(x, y)` without emitting a click.
    PointerMoved { x: u32, y: u32 },
}

/// Cohesive PS/2 input facade combining [`I8042Controller`], [`Ps2Keyboard`], and [`Ps2Mouse`].
pub struct Ps2InputDevice<D, C> {
    controller: I8042Controller<D, C>,
    keyboard: Ps2Keyboard,
    mouse: Ps2Mouse,
}

impl<D, C> Ps2InputDevice<D, C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        controller: I8042Controller<D, C>,
        layout: Ps2Layout,
        screen_width: u32,
        screen_height: u32,
    ) -> Self {
        Self {
            controller,
            keyboard: Ps2Keyboard::with_layout(layout),
            mouse: Ps2Mouse::new(screen_width, screen_height),
        }
    }

    /// Current pointer cursor coordinates `(x, y)`.
    #[must_use]
    pub const fn cursor(&self) -> (u32, u32) {
        self.mouse.cursor()
    }

    /// Synchronizes pointer cursor coordinates (clamped to screen bounds) with another input source.
    pub fn set_cursor(&mut self, x: u32, y: u32) {
        self.mouse.set_cursor(x, y);
    }

    /// Active physical keyboard layout (`EN` or `DE`).
    #[must_use]
    pub const fn layout(&self) -> Ps2Layout {
        self.keyboard.layout()
    }

    /// Switches the active physical keyboard layout (`EN` ↔ `DE`).
    pub fn set_layout(&mut self, layout: Ps2Layout) {
        self.keyboard.set_layout(layout);
    }

    /// Feeds one pre-captured [`Ps2PacketByte`] (for IRQ-driven ring buffers or deterministic tests).
    pub fn feed_packet(&mut self, packet: Ps2PacketByte) -> Option<Ps2Event> {
        match packet {
            Ps2PacketByte::Keyboard(scancode) => {
                self.keyboard.feed_scancode(scancode).map(Ps2Event::Input)
            }
            Ps2PacketByte::AuxMouse(byte) => {
                let update = self.mouse.feed_byte(byte)?;
                if let Some(click) = update.click() {
                    Some(Ps2Event::Input(click))
                } else if update.moved() {
                    Some(Ps2Event::PointerMoved {
                        x: update.x(),
                        y: update.y(),
                    })
                } else {
                    None
                }
            }
        }
    }
}

impl<D: PortBus, C: PortBus> Ps2InputDevice<D, C> {
    /// Initializes the underlying i8042 controller, keyboard, and auxiliary touchpad/mouse.
    pub fn initialize(&mut self) -> Result<(), Ps2Fault> {
        self.controller.initialize()
    }

    /// Polls pending i8042 bytes until a semantic [`Ps2Event`] is produced or the buffer is empty.
    pub fn poll_next(&mut self) -> Result<Option<Ps2Event>, Ps2Fault> {
        for _ in 0..16 {
            let Some(packet) = self.controller.poll_byte()? else {
                return Ok(None);
            };
            if let Some(event) = self.feed_packet(packet) {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use badger_x86_64::{BoundedPortBus, FakePortBus};

    use super::*;

    #[test]
    fn ps2_input_device_combines_keyboard_typing_and_touchpad_cursor_clicks() {
        let ctrl = I8042Controller::new(
            BoundedPortBus::new(FakePortBus::<4>::new(), PS2_DATA_PORT, 1),
            BoundedPortBus::new(FakePortBus::<4>::new(), PS2_STATUS_CMD_PORT, 1),
        );
        let mut dev = Ps2InputDevice::new(ctrl, Ps2Layout::DeQwertz, 1024, 600);

        // Type 'y' (Set-1 0x2C on DE-QWERTZ)
        let ev = dev.feed_packet(Ps2PacketByte::Keyboard(0x2C)).unwrap();
        assert_eq!(ev, Ps2Event::Input(InputEvent::typed('y')));

        // Move touchpad +10 X, 0 Y with left button down -> emits click at (522, 300).
        assert_eq!(dev.feed_packet(Ps2PacketByte::AuxMouse(0x09)), None);
        assert_eq!(dev.feed_packet(Ps2PacketByte::AuxMouse(10)), None);
        let click = dev.feed_packet(Ps2PacketByte::AuxMouse(0)).unwrap();
        assert_eq!(click, Ps2Event::Input(InputEvent::click(522, 300)));
        assert_eq!(dev.cursor(), (522, 300));
    }
}
