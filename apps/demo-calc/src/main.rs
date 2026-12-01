#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::panic::PanicInfo;

use badger_abi::{
    Aarch64Gate, CapSlot, CapTransfer, Channel, ChannelHandle, CountedGate, IpcMessage, IpcVerb,
    SafeGate, SyscallGate, WireFrame,
};

const OP_CALC_EVAL: u64 = 0x0010_0000;
const OP_CALC_OK: u64 = 0x0010_0001;
const OP_CALC_ERR: u64 = 0x0010_0002;
const OP_CALC_HALT: u64 = 0x0010_ffff;
const CALC_DONE_TAG: u64 = 0x0000_ca1c_0001;
const CALC_PANIC_TAG: u64 = 0x0000_dead_ca1c;

const ERR_INVALID_OP: u64 = 1;
const ERR_DIV_BY_ZERO: u64 = 2;
const ERR_OVERFLOW: u64 = 3;
const ERR_BUDGET_EXCEEDED: u64 = 4;

/// Binary arithmetic operation decoded from register word `w1`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CalcOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Xor,
}

impl CalcOp {
    const fn decode(raw: u64) -> Option<Self> {
        match raw {
            0 => Some(Self::Add),
            1 => Some(Self::Sub),
            2 => Some(Self::Mul),
            3 => Some(Self::Div),
            4 => Some(Self::Rem),
            5 => Some(Self::Xor),
            _ => None,
        }
    }
}

/// Polymorphic calculator evaluator contract (pure computation, zero `TimerCap`).
trait Evaluator {
    fn eval(&mut self, op: CalcOp, lhs: i64, rhs: i64) -> Result<i64, u64>;
}

/// Core checked 64-bit integer evaluator.
struct CheckedEvaluator;

impl Evaluator for CheckedEvaluator {
    fn eval(&mut self, op: CalcOp, lhs: i64, rhs: i64) -> Result<i64, u64> {
        match op {
            CalcOp::Add => lhs.checked_add(rhs).ok_or(ERR_OVERFLOW),
            CalcOp::Sub => lhs.checked_sub(rhs).ok_or(ERR_OVERFLOW),
            CalcOp::Mul => lhs.checked_mul(rhs).ok_or(ERR_OVERFLOW),
            CalcOp::Div => {
                if rhs == 0 {
                    Err(ERR_DIV_BY_ZERO)
                } else {
                    lhs.checked_div(rhs).ok_or(ERR_OVERFLOW)
                }
            }
            CalcOp::Rem => {
                if rhs == 0 {
                    Err(ERR_DIV_BY_ZERO)
                } else {
                    lhs.checked_rem(rhs).ok_or(ERR_OVERFLOW)
                }
            }
            CalcOp::Xor => Ok(lhs ^ rhs),
        }
    }
}

/// Elegant Objects decorator bounding total evaluations per calculator session.
struct BudgetedEvaluator<E> {
    origin: E,
    remaining: u64,
}

impl<E> BudgetedEvaluator<E> {
    const fn new(origin: E, budget: u64) -> Self {
        Self {
            origin,
            remaining: budget,
        }
    }
}

impl<E: Evaluator> Evaluator for BudgetedEvaluator<E> {
    fn eval(&mut self, op: CalcOp, lhs: i64, rhs: i64) -> Result<i64, u64> {
        if self.remaining == 0 {
            return Err(ERR_BUDGET_EXCEEDED);
        }
        self.remaining -= 1;
        self.origin.eval(op, lhs, rhs)
    }
}

/// Isolated `EL0` calculator loop serving 6-word register RPCs over a single `ChannelHandle`.
struct CalcService<G, E> {
    channel: ChannelHandle,
    gate: G,
    evaluator: E,
}

impl<G, E> CalcService<G, E> {
    const fn new(channel: ChannelHandle, gate: G, evaluator: E) -> Self {
        Self {
            channel,
            gate,
            evaluator,
        }
    }
}

impl<G: SyscallGate, E: Evaluator> CalcService<G, E> {
    fn serve(mut self) -> ! {
        let mut completed = 0u64;
        loop {
            let mut channel = Channel::new(self.channel, &mut self.gate);
            let Ok(req) = channel.receive() else {
                break;
            };
            let words = req.words();
            if words[0] == OP_CALC_HALT {
                break;
            }
            if words[0] != OP_CALC_EVAL {
                let _ = channel.reply(IpcMessage::words_only([
                    OP_CALC_ERR,
                    ERR_INVALID_OP,
                    0,
                    0,
                    0,
                    0,
                ]));
                continue;
            }
            let reply = match CalcOp::decode(words[1]) {
                Some(op) => match self.evaluator.eval(op, words[2] as i64, words[3] as i64) {
                    Ok(value) => {
                        completed = completed.wrapping_add(1);
                        IpcMessage::words_only([OP_CALC_OK, value as u64, completed, 0, 0, 0])
                    }
                    Err(code) => IpcMessage::words_only([OP_CALC_ERR, code, completed, 0, 0, 0]),
                },
                None => IpcMessage::words_only([OP_CALC_ERR, ERR_INVALID_OP, completed, 0, 0, 0]),
            };
            let _ = channel.reply(reply);
        }

        let done = WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [CALC_DONE_TAG, completed, 0, 0, 0, 0],
            CapTransfer::None,
        );
        let _ = self.gate.invoke(done);
        loop {
            core::hint::spin_loop();
        }
    }
}

/// `EL0` entry point receiving the calculator's `ChannelHandle` index in `x0`.
#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start(bootstrap_raw: u64) -> ! {
    let channel = ChannelHandle::from_index((bootstrap_raw & 0xffff) as u16);
    let gate = SafeGate::new(CountedGate::new(Aarch64Gate::new()));
    let evaluator = BudgetedEvaluator::new(CheckedEvaluator, 1024);
    CalcService::new(channel, gate, evaluator).serve()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    let mut gate = Aarch64Gate::new();
    let frame = WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [CALC_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    );
    let _ = gate.invoke(frame);
    loop {
        core::hint::spin_loop();
    }
}
