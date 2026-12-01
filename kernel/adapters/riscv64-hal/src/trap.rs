//! RISC-V 64 (`scause` / `stval` / `sepc` / `sstatus`) trap decoding, U-mode [`TrapFrame`],
//! `a0..a7` IPC ABI encoding ([`RiscvSyscallAbi`]), and [`RingTrapQueue`] event source.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{
    AccessAttempt, CapSlot, CapTransfer, EventSource, FaultKind, IpcControl, IpcStatus, IpcVerb,
    KernelEvent, PageFaultRecord, SyscallPayload,
};

use crate::timer::RISCV_SUPERVISOR_TIMER_IRQ;

/// Bit 63 of `scause`: `1` = asynchronous interrupt, `0` = synchronous exception.
pub const SCAUSE_INTERRUPT_BIT: u64 = 1 << 63;

/// `sstatus.SPIE` (bit 5): Supervisor Previous Interrupt Enable (enables interrupts on `sret`).
pub const SSTATUS_SPIE: u64 = 1 << 5;
/// `sstatus.SPP` (bit 8): Supervisor Previous Privilege (`0` = U-mode, `1` = S-mode).
pub const SSTATUS_SPP: u64 = 1 << 8;
/// `sstatus.SUM` (bit 18): Permit Supervisor User Memory access (kept `0` for isolation).
pub const SSTATUS_SUM: u64 = 1 << 18;
/// Default U-mode `sstatus` image (`SPP = 0`, `SPIE = 1`, `SUM = 0`).
pub const SSTATUS_USER_DEFAULT: u64 = SSTATUS_SPIE;

/// Classified RISC-V Supervisor `scause` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrapCause {
    /// Asynchronous Supervisor Software Interrupt (code 1).
    SupervisorSoftwareIrq,
    /// Asynchronous Supervisor Timer Interrupt (code 5).
    SupervisorTimerIrq,
    /// Asynchronous Supervisor External Interrupt from PLIC (code 9).
    SupervisorExternalIrq,
    /// Synchronous U-mode `ecall` unified IPC syscall (code 8).
    UserEnvCall,
    /// Synchronous Instruction Address Misaligned (code 0).
    InstructionMisaligned,
    /// Synchronous Instruction Access Fault (code 1).
    InstructionAccessFault,
    /// Synchronous Illegal Instruction (code 2).
    IllegalInstruction,
    /// Synchronous Breakpoint (`ebreak`, code 3).
    Breakpoint,
    /// Synchronous Load Address Misaligned (code 4).
    LoadMisaligned,
    /// Synchronous Load Access Fault (code 5).
    LoadAccessFault,
    /// Synchronous Store/AMO Address Misaligned (code 6).
    StoreMisaligned,
    /// Synchronous Store/AMO Access Fault (code 7).
    StoreAccessFault,
    /// Synchronous Instruction Page Fault (code 12).
    InstructionPageFault,
    /// Synchronous Load Page Fault (code 13).
    LoadPageFault,
    /// Synchronous Store/AMO Page Fault (code 15).
    StorePageFault,
    /// Any other architectural or custom interrupt/exception code.
    Unknown { interrupt: bool, code: u64 },
}

impl TrapCause {
    /// Decodes a raw 64-bit `scause` CSR value into a typed [`TrapCause`].
    #[must_use]
    pub const fn decode(scause: u64) -> Self {
        let interrupt = (scause & SCAUSE_INTERRUPT_BIT) != 0;
        let code = scause & !SCAUSE_INTERRUPT_BIT;
        if interrupt {
            match code {
                1 => Self::SupervisorSoftwareIrq,
                5 => Self::SupervisorTimerIrq,
                9 => Self::SupervisorExternalIrq,
                _ => Self::Unknown {
                    interrupt: true,
                    code,
                },
            }
        } else {
            match code {
                0 => Self::InstructionMisaligned,
                1 => Self::InstructionAccessFault,
                2 => Self::IllegalInstruction,
                3 => Self::Breakpoint,
                4 => Self::LoadMisaligned,
                5 => Self::LoadAccessFault,
                6 => Self::StoreMisaligned,
                7 => Self::StoreAccessFault,
                8 => Self::UserEnvCall,
                12 => Self::InstructionPageFault,
                13 => Self::LoadPageFault,
                15 => Self::StorePageFault,
                _ => Self::Unknown {
                    interrupt: false,
                    code,
                },
            }
        }
    }

    /// Translates a synchronous fault [`TrapCause`] + `stval` into a normalized [`KernelEvent`].
    /// Returns `None` for asynchronous interrupts (handled by PLIC/Timer) and `UserEnvCall`
    /// (which extracts `a0..a7` from [`TrapFrame`]).
    #[must_use]
    pub const fn to_fault_event(self, stval: u64) -> Option<KernelEvent> {
        let record = match self {
            Self::InstructionPageFault => PageFaultRecord::new(
                stval,
                AccessAttempt::InstructionFetch,
                FaultKind::PermissionDenied,
            ),
            Self::LoadPageFault => {
                PageFaultRecord::new(stval, AccessAttempt::Read, FaultKind::Unmapped)
            }
            Self::StorePageFault => {
                PageFaultRecord::new(stval, AccessAttempt::Write, FaultKind::PermissionDenied)
            }
            Self::InstructionAccessFault => PageFaultRecord::new(
                stval,
                AccessAttempt::InstructionFetch,
                FaultKind::PermissionDenied,
            ),
            Self::LoadAccessFault => {
                PageFaultRecord::new(stval, AccessAttempt::Read, FaultKind::PermissionDenied)
            }
            Self::StoreAccessFault => {
                PageFaultRecord::new(stval, AccessAttempt::Write, FaultKind::PermissionDenied)
            }
            Self::InstructionMisaligned => {
                PageFaultRecord::new(stval, AccessAttempt::InstructionFetch, FaultKind::Alignment)
            }
            Self::LoadMisaligned => {
                PageFaultRecord::new(stval, AccessAttempt::Read, FaultKind::Alignment)
            }
            Self::StoreMisaligned => {
                PageFaultRecord::new(stval, AccessAttempt::Write, FaultKind::Alignment)
            }
            Self::IllegalInstruction | Self::Breakpoint => PageFaultRecord::new(
                stval,
                AccessAttempt::InstructionFetch,
                FaultKind::IllegalInstruction,
            ),
            _ => return None,
        };
        Some(KernelEvent::PageFault(record))
    }
}

/// `#[repr(C)]` RISC-V 64 saved register context matching `adapter-riscv64`'s `stvec` assembly
/// byte-for-byte.
///
/// Layout:
/// - `regs[0..32]` (`0x000..0x100`): integer registers `x0..x31` (`sp = x2`, `a0..a7 = x10..x17`)
/// - `sepc` (`0x100`): interrupted/resume program counter
/// - `sstatus` (`0x108`): supervisor status (`SPP = 0` for U-mode, `SPIE = 1`)
/// - `scause` (`0x110`): last trap cause
/// - `stval` (`0x118`): last trap value (faulting VA or illegal instruction bits)
/// - `kernel_sp` (`0x120`): supervisor stack pointer restored on trap entry
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrapFrame {
    regs: [u64; 32],
    sepc: u64,
    sstatus: u64,
    scause: u64,
    stval: u64,
    kernel_sp: u64,
}

impl TrapFrame {
    /// Zeroed U-mode trap frame with `sstatus = SSTATUS_USER_DEFAULT` (`SPP = 0, SPIE = 1`).
    pub const ZEROED_USER: Self = Self {
        regs: [0; 32],
        sepc: 0,
        sstatus: SSTATUS_USER_DEFAULT,
        scause: 0,
        stval: 0,
        kernel_sp: 0,
    };

    /// Initializes a clean U-mode execution context with `entry_pc`, `stack_top`, and `arg0` (`a0`).
    #[must_use]
    pub const fn for_user(entry_pc: u64, stack_top: u64, arg0: u64) -> Self {
        let mut frame = Self::ZEROED_USER;
        frame.regs[2] = stack_top; // sp = x2
        frame.regs[10] = arg0; // a0 = x10
        frame.sepc = entry_pc;
        frame
    }

    /// Reads general-purpose integer register `index` (`0..32`; `x0` always reads `0`).
    #[must_use]
    pub const fn reg(&self, index: usize) -> u64 {
        if index == 0 || index >= 32 {
            0
        } else {
            self.regs[index]
        }
    }

    /// Borrows the 32-register integer bank (`x0..x31`).
    #[must_use]
    pub const fn regs(&self) -> &[u64; 32] {
        &self.regs
    }

    /// Mutably borrows the 32-register integer bank (`x0..x31`).
    pub fn regs_mut(&mut self) -> &mut [u64; 32] {
        &mut self.regs
    }

    /// Returns the saved supervisor exception program counter (`sepc`).
    #[must_use]
    pub const fn sepc(&self) -> u64 {
        self.sepc
    }

    /// Returns the saved supervisor status register (`sstatus`).
    #[must_use]
    pub const fn sstatus(&self) -> u64 {
        self.sstatus
    }

    /// Returns the saved supervisor trap cause (`scause`).
    #[must_use]
    pub const fn scause(&self) -> u64 {
        self.scause
    }

    /// Returns the saved supervisor trap value (`stval`).
    #[must_use]
    pub const fn stval(&self) -> u64 {
        self.stval
    }

    /// Records a trap snapshot (`scause`, `stval`) into this frame.
    pub fn record_cause(&mut self, scause: u64, stval: u64) {
        self.scause = scause;
        self.stval = stval;
    }

    /// Decodes this frame's `scause`/`stval` and `a0..a7` into a normalized [`KernelEvent`].
    #[must_use]
    pub const fn to_kernel_event(&self) -> Option<KernelEvent> {
        let cause = TrapCause::decode(self.scause);
        match cause {
            TrapCause::UserEnvCall => {
                let payload = RiscvSyscallAbi::from_regs(&self.regs).to_payload();
                Some(KernelEvent::Syscall(payload))
            }
            TrapCause::SupervisorTimerIrq => {
                Some(KernelEvent::Interrupt(RISCV_SUPERVISOR_TIMER_IRQ))
            }
            _ => cause.to_fault_event(self.stval),
        }
    }

    /// Advances `sepc` past a 4-byte `ecall` instruction so `sret` resumes at the next instruction.
    pub fn advance_ecall_pc(&mut self) {
        self.sepc = self.sepc.wrapping_add(4);
    }

    /// Scrubs all general-purpose registers and CSR snapshots on task retirement.
    pub fn scrub(&mut self) {
        *self = Self::ZEROED_USER;
    }
}

/// Badger OS RISC-V 64 unified IPC register ABI codec over `a0..a7` (`x10..x17`), matching
/// `badger-abi::Riscv64Gate` and `adapter-aarch64`'s `EncodedAbi` bit-for-bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RiscvSyscallAbi {
    words: [u64; 6],
    reg_a6: u64,
    reg_a7: u64,
}

impl RiscvSyscallAbi {
    /// Encodes a [`SyscallPayload`] into `a0..a7` register words.
    #[must_use]
    pub const fn from_payload(payload: SyscallPayload) -> Self {
        let ctl = payload.control();
        let transfer_kind: u64 = match ctl.transfer() {
            CapTransfer::None => 0,
            CapTransfer::Move(_) => 1,
            CapTransfer::Freeze(_) => 2,
        };
        let transfer_slot: u64 = match ctl.transfer() {
            CapTransfer::None => 0,
            CapTransfer::Move(cap) | CapTransfer::Freeze(cap) => cap.index() as u64,
        };
        let reg_a6 = transfer_kind
            | ((ctl.verb().to_abi_byte() as u64) << 8)
            | ((ctl.status().to_abi_byte() as u64) << 16);
        let reg_a7 = transfer_slot | ((ctl.channel().index() as u64) << 16);
        Self {
            words: *payload.words(),
            reg_a6,
            reg_a7,
        }
    }

    /// Reads `a0..a7` (`regs[10..18]`) from a saved [`TrapFrame`] register bank.
    #[must_use]
    pub const fn from_regs(regs: &[u64; 32]) -> Self {
        Self {
            words: [regs[10], regs[11], regs[12], regs[13], regs[14], regs[15]],
            reg_a6: regs[16],
            reg_a7: regs[17],
        }
    }

    /// Decodes `a0..a7` back into a typed [`SyscallPayload`].
    #[must_use]
    pub const fn to_payload(self) -> SyscallPayload {
        let transfer_slot = CapSlot::new((self.reg_a7 & 0xffff) as u16);
        let channel_slot = CapSlot::new(((self.reg_a7 >> 16) & 0xffff) as u16);
        let transfer = match self.reg_a6 & 0x3 {
            1 => CapTransfer::Move(transfer_slot),
            2 => CapTransfer::Freeze(transfer_slot),
            _ => CapTransfer::None,
        };
        let verb = IpcVerb::from_abi_byte(((self.reg_a6 >> 8) & 0xff) as u8);
        let status = IpcStatus::from_abi_byte(((self.reg_a6 >> 16) & 0xff) as u8);
        SyscallPayload::with_control(
            self.words,
            IpcControl::new(verb, status, channel_slot, transfer),
        )
    }

    /// Writes `a0..a7` (`regs[10..18]`) into a saved [`TrapFrame`] register bank.
    pub fn imbue_into(self, regs: &mut [u64; 32]) {
        regs[10] = self.words[0];
        regs[11] = self.words[1];
        regs[12] = self.words[2];
        regs[13] = self.words[3];
        regs[14] = self.words[4];
        regs[15] = self.words[5];
        regs[16] = self.reg_a6;
        regs[17] = self.reg_a7;
    }
}

/// Fixed-capacity FIFO [`EventSource`] buffering decoded synchronous RISC-V trap events.
#[derive(Clone, Debug)]
pub struct RingTrapQueue<const CAP: usize> {
    slots: [Option<KernelEvent>; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> RingTrapQueue<CAP> {
    /// Code-free primary constructor creating an empty trap queue.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; CAP],
            head: 0,
            len: 0,
        }
    }

    /// Enqueues a decoded [`KernelEvent`], returning `false` if the ring is full.
    pub fn push(&mut self, event: KernelEvent) -> bool {
        if CAP == 0 || self.len >= CAP {
            return false;
        }
        let tail = (self.head + self.len) % CAP;
        self.slots[tail] = Some(event);
        self.len += 1;
        true
    }

    /// Number of queued trap events awaiting delivery.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no trap events are queued.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<const CAP: usize> Default for RingTrapQueue<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> EventSource for RingTrapQueue<CAP> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        if CAP == 0 || self.len == 0 {
            return None;
        }
        let event = self.slots[self.head].take();
        self.head = (self.head + 1) % CAP;
        self.len -= 1;
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syscall_abi_round_trips_through_a0_to_a7_in_trap_frame() {
        let payload = SyscallPayload::ipc_request(
            IpcVerb::Call,
            CapSlot::new(4),
            [11, 22, 33, 44, 55, 66],
            CapTransfer::Move(CapSlot::new(9)),
        );
        let mut frame = TrapFrame::for_user(0x0040_0000, 0x0080_0000, 0);
        RiscvSyscallAbi::from_payload(payload).imbue_into(frame.regs_mut());
        frame.record_cause(8, 0); // UserEnvCall

        assert_eq!(frame.to_kernel_event(), Some(KernelEvent::Syscall(payload)));
        frame.advance_ecall_pc();
        assert_eq!(frame.sepc(), 0x0040_0004);
    }

    #[test]
    fn trap_cause_decodes_page_faults_illegal_instruction_and_timer_irq() {
        assert_eq!(
            TrapCause::decode(SCAUSE_INTERRUPT_BIT | 5),
            TrapCause::SupervisorTimerIrq
        );
        assert_eq!(
            TrapCause::decode(SCAUSE_INTERRUPT_BIT | 9),
            TrapCause::SupervisorExternalIrq
        );
        assert_eq!(
            TrapCause::decode(15).to_fault_event(0xdead_0000),
            Some(KernelEvent::PageFault(PageFaultRecord::new(
                0xdead_0000,
                AccessAttempt::Write,
                FaultKind::PermissionDenied,
            )))
        );
        assert_eq!(
            TrapCause::decode(2).to_fault_event(0x0000_0000),
            Some(KernelEvent::PageFault(PageFaultRecord::new(
                0,
                AccessAttempt::InstructionFetch,
                FaultKind::IllegalInstruction,
            )))
        );
    }
}
