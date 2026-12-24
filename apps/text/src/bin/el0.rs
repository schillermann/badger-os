//! Isolated Ring-3 / `EL0` UTF-8 plain-text editor binary (`badger-text-el0`) communicating
//! strictly over 6-word register IPC via `badger-abi::NativeGate` (`X86_64Gate` on `x86_64`).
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
use badger_text::{
    ClampedLens, Direction, DocumentKind, EditorAction, EditorMode, EditorSession, NullDiagnostics,
    ProseLens, TextBuffer,
};

const OP_TEXT_INSERT_CHAR: u64 = 0x0012_0001;
const OP_TEXT_BACKSPACE: u64 = 0x0012_0002;
const OP_TEXT_TOGGLE_MODE: u64 = 0x0012_0003;
const OP_TEXT_UNDO: u64 = 0x0012_0004;
const OP_TEXT_MOVE_LEFT: u64 = 0x0012_0005;
const OP_TEXT_STATS: u64 = 0x0012_0006;
const OP_TEXT_HALT: u64 = 0x0012_FFFF;
const OP_TEXT_OK: u64 = 0x0012_8000;
const OP_TEXT_ERR: u64 = 0x0012_8001;
const TEXT_DONE_TAG: u64 = 0x0000_7E87_0001;
const TEXT_PANIC_TAG: u64 = 0x0000_DEAD_7E87;

/// Isolated Ring-3 UTF-8 text-editor service over a single capability channel.
struct Ring3TextService<G> {
    channel: ChannelHandle,
    gate: G,
    editor: EditorSession<ClampedLens<ProseLens>, NullDiagnostics, 512, 16>,
}

impl<G> Ring3TextService<G> {
    fn new(channel: ChannelHandle, gate: G) -> Self {
        Self {
            channel,
            gate,
            editor: EditorSession::open(
                TextBuffer::<512>::empty(),
                DocumentKind::Prose,
                ClampedLens::new(ProseLens::new()),
                NullDiagnostics::new(),
            ),
        }
    }
}

impl<G: SyscallGate> Ring3TextService<G> {
    fn stats_reply(&self) -> IpcMessage {
        let mode_code = match self.editor.mode() {
            EditorMode::Write => 0u64,
            EditorMode::Navigate => 1u64,
        };
        IpcMessage::words_only([
            OP_TEXT_OK,
            self.editor.text().len() as u64,
            self.editor.undo_depth() as u64,
            mode_code,
            0,
            0,
        ])
    }

    fn serve(mut self) -> ! {
        let mut ops = 0u64;
        loop {
            let req = {
                let mut channel = Channel::new(self.channel, &mut self.gate);
                match channel.receive() {
                    Ok(msg) => msg,
                    Err(_) => break,
                }
            };
            let words = req.words();
            let reply = match words[0] {
                OP_TEXT_HALT => break,
                OP_TEXT_INSERT_CHAR => match char::from_u32(words[1] as u32) {
                    Some(ch) if self.editor.apply(EditorAction::InsertChar(ch)).is_ok() => {
                        ops = ops.saturating_add(1);
                        self.stats_reply()
                    }
                    _ => IpcMessage::words_only([OP_TEXT_ERR, 1, 0, 0, 0, 0]),
                },
                OP_TEXT_BACKSPACE => {
                    let _ = self.editor.apply(EditorAction::Backspace);
                    ops = ops.saturating_add(1);
                    self.stats_reply()
                }
                OP_TEXT_TOGGLE_MODE => {
                    let _ = self.editor.apply(EditorAction::ToggleMode);
                    ops = ops.saturating_add(1);
                    self.stats_reply()
                }
                OP_TEXT_UNDO => {
                    let _ = self.editor.apply(EditorAction::Undo);
                    ops = ops.saturating_add(1);
                    self.stats_reply()
                }
                OP_TEXT_MOVE_LEFT => {
                    let _ = self.editor.apply(EditorAction::Move(Direction::Left));
                    ops = ops.saturating_add(1);
                    self.stats_reply()
                }
                OP_TEXT_STATS => self.stats_reply(),
                _ => IpcMessage::words_only([OP_TEXT_ERR, 2, 0, 0, 0, 0]),
            };
            let _ = Channel::new(self.channel, &mut self.gate).reply(reply);
        }

        let _ = self.gate.invoke(WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [TEXT_DONE_TAG, ops, self.editor.text().len() as u64, 0, 0, 0],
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
    Ring3TextService::new(channel, SafeGate::new(NativeGate::new())).serve()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    let mut gate = NativeGate::new();
    let _ = gate.invoke(WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [TEXT_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    ));
    FaultTrap::new().trigger()
}
