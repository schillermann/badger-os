#![forbid(unsafe_code)]

use core::fmt;

use badger_core::{
    AccessAttempt, CapSlot, CapTransfer, FaultKind, IpcControl, IpcStatus, IpcVerb, KernelEvent,
    PageFaultRecord, SyscallPayload,
};

/// ARMv8-A `ESR_EL1.EC` (`bits [31:26]`) exception class classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExceptionClass {
    /// `0x15` — `SVC` instruction executed in AArch64 state.
    Svc64,
    /// `0x18` — Trapped `MSR`, `MRS`, or System instruction execution in AArch64 state
    /// (for example unprivileged `EL0` attempting `mrs x0, cntpct_el0` without `TimerCap`).
    SystemRegisterTrap,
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
    /// Any other architectural `EC` value (`UDF`, `BRK`, illegal execution state, etc.).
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

/// Encoded AArch64 `x0..x7` register image of a [`SyscallPayload`], eliminating static
/// register-packing procedures and deduplicating `LiveEl0Bank` and `SvcProbe`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EncodedAbi {
    words: [u64; 6],
    reg_x6: u64,
    reg_x7: u64,
}

impl EncodedAbi {
    const fn from_parts(words: [u64; 6], reg_x6: u64, reg_x7: u64) -> Self {
        Self {
            words,
            reg_x6,
            reg_x7,
        }
    }

    pub(crate) const fn from_payload(payload: SyscallPayload) -> Self {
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
        let reg_x6 = transfer_kind
            | ((ctl.verb().to_abi_byte() as u64) << 8)
            | ((ctl.status().to_abi_byte() as u64) << 16);
        let reg_x7 = transfer_slot | ((ctl.channel().index() as u64) << 16);
        Self::from_parts(*payload.words(), reg_x6, reg_x7)
    }

    pub(crate) fn imbue_into(self, regs: &mut [u64; 31]) {
        regs[0] = self.words[0];
        regs[1] = self.words[1];
        regs[2] = self.words[2];
        regs[3] = self.words[3];
        regs[4] = self.words[4];
        regs[5] = self.words[5];
        regs[6] = self.reg_x6;
        regs[7] = self.reg_x7;
    }

    pub(crate) const fn words(&self) -> &[u64; 6] {
        &self.words
    }

    pub(crate) const fn reg_x6(self) -> u64 {
        self.reg_x6
    }

    pub(crate) const fn reg_x7(self) -> u64 {
        self.reg_x7
    }
}

/// Badger OS AArch64 unified IPC register ABI view over `x0..x7`.
#[derive(Clone, Copy)]
pub(crate) struct SyscallRegisters<'a>(&'a [u64; 31]);

impl<'a> SyscallRegisters<'a> {
    pub(crate) const fn new(regs: &'a [u64; 31]) -> Self {
        Self(regs)
    }

    pub(crate) const fn to_payload(self) -> SyscallPayload {
        let r = self.0;
        let words = [r[0], r[1], r[2], r[3], r[4], r[5]];
        let transfer_slot = CapSlot::new((r[7] & 0xffff) as u16);
        let channel_slot = CapSlot::new(((r[7] >> 16) & 0xffff) as u16);
        let transfer = match r[6] & 0x3 {
            1 => CapTransfer::Move(transfer_slot),
            2 => CapTransfer::Freeze(transfer_slot),
            _ => CapTransfer::None,
        };
        let verb = IpcVerb::from_abi_byte(((r[6] >> 8) & 0xff) as u8);
        let status = IpcStatus::from_abi_byte(((r[6] >> 16) & 0xff) as u8);
        SyscallPayload::with_control(words, IpcControl::new(verb, status, channel_slot, transfer))
    }
}

/// Encapsulated ARMv8-A synchronous trap syndrome (`ESR_EL1` + `FAR_EL1`).
///
/// `#[repr(C)]` layout (`esr` followed by `far`) embeds directly inside `TrapFrame` and
/// `El0ArchState` with zero `pub` fields.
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
            0x18 => ExceptionClass::SystemRegisterTrap,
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
            ExceptionClass::SystemRegisterTrap | ExceptionClass::Other(_) => None,
        }
    }

    /// Infallibly normalizes any unprivileged `EL0` synchronous exception into a [`KernelEvent`],
    /// ensuring untrusted user instructions (`UDF`, `BRK`, or trapped `MRS CNTPCT_EL0`) never
    /// panic the `EL1` kernel.
    pub const fn to_el0_event(self, regs: &[u64; 31], elr: u64) -> KernelEvent {
        if let Some(event) = self.to_kernel_event(regs) {
            return event;
        }
        let kind = match self.class() {
            ExceptionClass::SystemRegisterTrap => FaultKind::PrivilegeViolation,
            _ => FaultKind::IllegalInstruction,
        };
        KernelEvent::PageFault(PageFaultRecord::new(
            elr,
            AccessAttempt::InstructionFetch,
            kind,
        ))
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
