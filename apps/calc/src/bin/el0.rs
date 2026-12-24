//! Isolated Ring-3 / `EL0` exact-decimal calculator binary (`badger-calc-el0`) communicating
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
use badger_calc::{BudgetedEvaluator, Evaluator, Expression, ParsedEvaluator};

const OP_CALC_EXPR: u64 = 0x0011_0000;
const OP_CALC_OK: u64 = 0x0011_0001;
const OP_CALC_ERR: u64 = 0x0011_0002;
const OP_CALC_HALT: u64 = 0x0011_FFFF;
const CALC_DONE_TAG: u64 = 0x0000_CA1C_0002;
const CALC_PANIC_TAG: u64 = 0x0000_DEAD_CA1C;
const MAX_INLINE_EXPR_BYTES: usize = 32;

/// Isolated Ring-3 exact-decimal calculator service over a single capability channel.
struct Ring3CalcService<G> {
    channel: ChannelHandle,
    gate: G,
    evaluator: BudgetedEvaluator<ParsedEvaluator>,
}

impl<G> Ring3CalcService<G> {
    const fn new(channel: ChannelHandle, gate: G) -> Self {
        Self {
            channel,
            gate,
            evaluator: BudgetedEvaluator::new(ParsedEvaluator::new(), 1024),
        }
    }
}

impl<G: SyscallGate> Ring3CalcService<G> {
    fn serve(mut self) -> ! {
        let mut evaluated = 0u64;
        loop {
            let mut channel = Channel::new(self.channel, &mut self.gate);
            let Ok(req) = channel.receive() else {
                break;
            };
            let words = req.words();
            if words[0] == OP_CALC_HALT {
                break;
            }
            if words[0] != OP_CALC_EXPR {
                let _ = channel.reply(IpcMessage::words_only([OP_CALC_ERR, 1, 0, 0, 0, 0]));
                continue;
            }
            let len = (words[1] as usize).min(MAX_INLINE_EXPR_BYTES);
            let mut bytes = [0u8; MAX_INLINE_EXPR_BYTES];
            let mut idx = 0usize;
            while idx < len {
                let word = words[2 + (idx / 8)];
                bytes[idx] = ((word >> ((idx % 8) * 8)) & 0xFF) as u8;
                idx += 1;
            }
            let reply = match core::str::from_utf8(&bytes[..len])
                .ok()
                .and_then(|text| Expression::parse(text).ok())
                .and_then(|expr| self.evaluator.evaluate(&expr).ok())
            {
                Some(dec) => {
                    evaluated = evaluated.saturating_add(1);
                    let raw = dec.scaled() as u128;
                    let lo = raw as u64;
                    let hi = (raw >> 64) as u64;
                    IpcMessage::words_only([OP_CALC_OK, lo, hi, evaluated, 0, 0])
                }
                None => IpcMessage::words_only([OP_CALC_ERR, 2, evaluated, 0, 0, 0]),
            };
            let _ = channel.reply(reply);
        }

        let _ = self.gate.invoke(WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [CALC_DONE_TAG, evaluated, 0, 0, 0, 0],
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
    Ring3CalcService::new(channel, SafeGate::new(NativeGate::new())).serve()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    let mut gate = NativeGate::new();
    let _ = gate.invoke(WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [CALC_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    ));
    FaultTrap::new().trigger()
}
