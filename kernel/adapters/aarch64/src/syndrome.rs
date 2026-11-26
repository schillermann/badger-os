#![forbid(unsafe_code)]

use core::fmt;

use badger_core::{
    AccessAttempt, CapSlot, CapTransfer, FaultKind, KernelEvent, PageFaultRecord, SyscallPayload,
};

/// ARMv8-A `ESR_EL1.EC` (`bits [31:26]`) exception class classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExceptionClass {
    /// `0x15` — `SVC` instruction executed in AArch64 state.
    Svc64,
    /// `0x20` — Instruction Abort from a lower Exception Level (`EL0`).
    InstructionAbortLowerEl,
    /// `0x21` — Instruction Abort taken without a change in Exception Level (`EL1`).
    InstructionAbortSameEl,
    /// `0x22` — PC alignment fault.
    PcAlignment,
    /// `0x24` — Data Abort from a lower Exception Level (`EL0`).
    DataAbortLowerEl,
    /// `0x25` — Data Abort taken without a change in Exception Level (`EL1`).
    DataAbortSameEl,
    /// `0x26` — SP alignment fault.
    SpAlignment,
    /// Any other architectural `EC` value.
    Other(u8),
}

/// ARMv8-A 6-bit Instruction/Data Fault Status Code (`ISS[5:0]`).
#[derive(Clone, Copy)]
struct FaultStatusCode(u32);

impl FaultStatusCode {
    const fn new(raw_iss: u32) -> Self {
        Self(raw_iss & 0x3f)
    }

    const fn kind(self) -> FaultKind {
        match self.0 {
            0x21 => FaultKind::Alignment,
            // Access flag faults (0x09..=0x0b) & Permission faults (0x0c..=0x0f):
            0x09..=0x0f => FaultKind::PermissionDenied,
            // Address size & Translation faults (0x00..=0x07) and others:
            _ => FaultKind::Unmapped,
        }
    }
}

/// Badger OS AArch64 unified IPC register ABI view over `x0..x7`.
#[derive(Clone, Copy)]
struct SyscallRegisters<'a>(&'a [u64; 31]);

impl<'a> SyscallRegisters<'a> {
    const fn new(regs: &'a [u64; 31]) -> Self {
        Self(regs)
    }

    const fn to_payload(self) -> SyscallPayload {
        let r = self.0;
        let words = [r[0], r[1], r[2], r[3], r[4], r[5]];
        let slot = CapSlot::new(r[7] as u16);
        let transfer = match r[6] {
            1 => CapTransfer::Move(slot),
            2 => CapTransfer::Freeze(slot),
            _ => CapTransfer::None,
        };
        SyscallPayload::new(words, transfer)
    }
}

/// Encapsulated ARMv8-A synchronous trap syndrome (`ESR_EL1` + `FAR_EL1`).
///
/// `#[repr(C)]` layout (`esr` followed by `far`) embeds directly inside `TrapFrame`
/// at offset `0x110` with zero `pub` fields.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrapSyndrome {
    esr: u64,
    far: u64,
}

impl TrapSyndrome {
    /// Code-free constructor binding `ESR_EL1` and `FAR_EL1`.
    pub const fn new(esr: u64, far: u64) -> Self {
        Self { esr, far }
    }

    /// Returns the decoded [`ExceptionClass`].
    pub const fn class(self) -> ExceptionClass {
        match ((self.esr >> 26) & 0x3f) as u8 {
            0x15 => ExceptionClass::Svc64,
            0x20 => ExceptionClass::InstructionAbortLowerEl,
            0x21 => ExceptionClass::InstructionAbortSameEl,
            0x22 => ExceptionClass::PcAlignment,
            0x24 => ExceptionClass::DataAbortLowerEl,
            0x25 => ExceptionClass::DataAbortSameEl,
            0x26 => ExceptionClass::SpAlignment,
            raw => ExceptionClass::Other(raw),
        }
    }

    /// Returns the 25-bit Instruction Specific Syndrome (`ESR_EL1[24:0]`).
    pub const fn iss(self) -> u32 {
        (self.esr & 0x01ff_ffff) as u32
    }

    /// Translates an AArch64 `SVC` or memory abort into a normalized [`KernelEvent`].
    pub const fn to_kernel_event(self, regs: &[u64; 31]) -> Option<KernelEvent> {
        match self.class() {
            ExceptionClass::Svc64 => Some(KernelEvent::Syscall(
                SyscallRegisters::new(regs).to_payload(),
            )),
            ExceptionClass::InstructionAbortLowerEl | ExceptionClass::InstructionAbortSameEl => {
                Some(KernelEvent::PageFault(PageFaultRecord::new(
                    self.far,
                    AccessAttempt::InstructionFetch,
                    FaultStatusCode::new(self.iss()).kind(),
                )))
            }
            ExceptionClass::DataAbortLowerEl | ExceptionClass::DataAbortSameEl => {
                let attempt = if (self.iss() & (1 << 6)) != 0 {
                    AccessAttempt::Write
                } else {
                    AccessAttempt::Read
                };
                Some(KernelEvent::PageFault(PageFaultRecord::new(
                    self.far,
                    attempt,
                    FaultStatusCode::new(self.iss()).kind(),
                )))
            }
            ExceptionClass::PcAlignment => Some(KernelEvent::PageFault(PageFaultRecord::new(
                self.far,
                AccessAttempt::InstructionFetch,
                FaultKind::Alignment,
            ))),
            ExceptionClass::SpAlignment => Some(KernelEvent::PageFault(PageFaultRecord::new(
                self.far,
                AccessAttempt::Write,
                FaultKind::Alignment,
            ))),
            ExceptionClass::Other(_) => None,
        }
    }
}

impl fmt::Display for TrapSyndrome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "class={:?} esr={:#018x} far={:#018x}",
            self.class(),
            self.esr,
            self.far
        )
    }
}
