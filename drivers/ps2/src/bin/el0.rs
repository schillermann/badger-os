//! Isolated Ring-3 / `EL0` PS/2 keyboard & touchpad decoder service (`badger-ps2-el0`)
//! communicating strictly over 6-word register IPC via `badger-abi::NativeGate` (`X86_64Gate`).
//!
//! Pure `#![no_std]`, `#![no_main]`, zero `unsafe` blocks, zero-heap.

#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::panic::PanicInfo;

use badger_abi::{
    CapSlot, CapTransfer, Channel, ChannelHandle, FaultTrap, IpcMessage, IpcVerb, NativeGate,
    SafeGate, SyscallGate, WireFrame,
};
use badger_compositor::{InputEvent, KeyCode};
use badger_ps2::{Ps2Keyboard, Ps2Layout, Ps2Mouse};

const OP_PS2_FEED_KBD: u64 = 0x0013_0001;
const OP_PS2_FEED_AUX: u64 = 0x0013_0002;
const OP_PS2_SET_LAYOUT: u64 = 0x0013_0003;
const OP_PS2_HALT: u64 = 0x0013_FFFF;
const OP_PS2_NONE: u64 = 0x0013_8000;
const OP_PS2_KEY: u64 = 0x0013_8001;
const OP_PS2_POINTER_MOVE: u64 = 0x0013_8003;
const OP_PS2_POINTER_CLICK: u64 = 0x0013_8004;
const PS2_DONE_TAG: u64 = 0x0000_0952_0001;
const PS2_PANIC_TAG: u64 = 0x0000_DEAD_0952;

/// Isolated Ring-3 PS/2 keyboard (AT Set-1, EN/DE, zero CapsLock) & 3-byte Elantech touchpad service.
struct Ring3Ps2Service<G> {
    channel: ChannelHandle,
    gate: G,
    keyboard: Ps2Keyboard,
    mouse: Ps2Mouse,
}

impl<G> Ring3Ps2Service<G> {
    const fn new(channel: ChannelHandle, gate: G, width: u32, height: u32) -> Self {
        Self {
            channel,
            gate,
            keyboard: Ps2Keyboard::with_layout(Ps2Layout::DeQwertz),
            mouse: Ps2Mouse::new(width, height),
        }
    }

    fn encode_input(event: InputEvent) -> IpcMessage {
        match event {
            InputEvent::Key(stroke) => {
                let text_word = stroke.text().map_or(0u64, |ch| u64::from(u32::from(ch)));
                let mods = stroke.modifiers();
                let mod_bits = u64::from(mods.shift())
                    | (u64::from(mods.ctrl()) << 1)
                    | (u64::from(mods.alt()) << 2);
                let code_tag: u64 = match stroke.code() {
                    KeyCode::Char(_) => 1,
                    KeyCode::Enter => 2,
                    KeyCode::Escape => 3,
                    KeyCode::Backspace => 4,
                    KeyCode::Delete => 5,
                    KeyCode::Tab => 6,
                    KeyCode::Home => 7,
                    KeyCode::End => 8,
                    KeyCode::PageUp => 9,
                    KeyCode::PageDown => 10,
                    KeyCode::ArrowUp => 11,
                    KeyCode::ArrowDown => 12,
                    KeyCode::ArrowLeft => 13,
                    KeyCode::ArrowRight => 14,
                    KeyCode::VolumeUp => 15,
                    KeyCode::VolumeDown => 16,
                    KeyCode::VolumeMute => 17,
                };
                IpcMessage::words_only([OP_PS2_KEY, code_tag, mod_bits, text_word, 0, 0])
            }
            InputEvent::PointerClick { x, y } => {
                IpcMessage::words_only([OP_PS2_POINTER_CLICK, u64::from(x), u64::from(y), 0, 0, 0])
            }
            InputEvent::Gamepad(_) => IpcMessage::words_only([0; 6]),
        }
    }
}

impl<G: SyscallGate> Ring3Ps2Service<G> {
    fn serve(mut self) -> ! {
        let mut packets = 0u64;
        loop {
            let mut channel = Channel::new(self.channel, &mut self.gate);
            let Ok(req) = channel.receive() else {
                break;
            };
            let words = req.words();
            let reply = match words[0] {
                OP_PS2_HALT => break,
                OP_PS2_FEED_KBD => {
                    packets = packets.saturating_add(1);
                    match self.keyboard.feed_scancode((words[1] & 0xFF) as u8) {
                        Some(ev) => Self::encode_input(ev),
                        None => IpcMessage::words_only([OP_PS2_NONE, 0, 0, 0, 0, 0]),
                    }
                }
                OP_PS2_FEED_AUX => {
                    packets = packets.saturating_add(1);
                    match self.mouse.feed_byte((words[1] & 0xFF) as u8) {
                        Some(update) => {
                            if let Some(click) = update.click() {
                                Self::encode_input(click)
                            } else {
                                IpcMessage::words_only([
                                    OP_PS2_POINTER_MOVE,
                                    u64::from(update.x()),
                                    u64::from(update.y()),
                                    0,
                                    0,
                                    0,
                                ])
                            }
                        }
                        None => IpcMessage::words_only([OP_PS2_NONE, 0, 0, 0, 0, 0]),
                    }
                }
                OP_PS2_SET_LAYOUT => {
                    let layout = if words[1] == 0 {
                        Ps2Layout::EnUs
                    } else {
                        Ps2Layout::DeQwertz
                    };
                    self.keyboard.set_layout(layout);
                    IpcMessage::words_only([OP_PS2_NONE, words[1], 0, 0, 0, 0])
                }
                _ => IpcMessage::words_only([OP_PS2_NONE, 0, 0, 0, 0, 0]),
            };
            let _ = channel.reply(reply);
        }

        let _ = self.gate.invoke(WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [PS2_DONE_TAG, packets, 0, 0, 0, 0],
            CapTransfer::None,
        ));
        loop {
            core::hint::spin_loop();
        }
    }
}

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start(bootstrap_raw: u64) -> ! {
    let channel = ChannelHandle::from_index((bootstrap_raw & 0xFFFF) as u16);
    let width = ((bootstrap_raw >> 16) & 0xFFFF) as u32;
    let height = ((bootstrap_raw >> 32) & 0xFFFF) as u32;
    let w = if width == 0 { 1024 } else { width };
    let h = if height == 0 { 600 } else { height };
    Ring3Ps2Service::new(channel, SafeGate::new(NativeGate::new()), w, h).serve()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    let mut gate = NativeGate::new();
    let _ = gate.invoke(WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [PS2_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    ));
    FaultTrap::new().trigger()
}
