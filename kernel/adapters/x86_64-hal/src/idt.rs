//! x86_64 Interrupt Descriptor Table ([`IdtEntry`], [`IdtTable`], [`IdtrDescriptor`]),
//! exception/IRQ vector decoding ([`X86TrapVector`], [`PageFaultCode`]), saved trap frames
//! ([`X86TrapFrame`]), unified `syscall` ABI ([`X86SyscallAbi`]), and [`RingTrapQueue`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{
    AccessAttempt, CapSlot, CapTransfer, EventSource, FaultKind, IpcControl, IpcStatus, IpcVerb,
    IrqLine, KernelEvent, PageFaultRecord, SyscallPayload,
};

use crate::apic::IRQ_VECTOR_BASE;

/// Standard 64-bit Kernel Code Segment selector (`GDT` entry 1, `RPL=0`).
pub const KERNEL_CS_SELECTOR: u16 = 0x0008;
/// Standard 64-bit User Data Segment selector (`GDT` entry 3, `RPL=3`).
pub const USER_SS_SELECTOR: u16 = 0x001B;
/// Standard 64-bit User Code Segment selector (`GDT` entry 4, `RPL=3`).
pub const USER_CS_SELECTOR: u16 = 0x0023;
/// Default Ring-3 `RFLAGS`: reserved bit 1 set + Interrupt Enable (`IF`, bit 9).
pub const USER_RFLAGS_DEFAULT: u64 = 0x0000_0000_0000_0202;

/// 64-bit Interrupt Gate type attribute (`Present | DPL=0 | Type=0xE`).
pub const IDT_INTERRUPT_GATE: u8 = 0x8E;
/// 64-bit Trap Gate type attribute (`Present | DPL=0 | Type=0xF`).
pub const IDT_TRAP_GATE: u8 = 0x8F;

/// Number of entries in an architectural x86_64 IDT.
pub const IDT_ENTRIES: usize = 256;

/// Immutable 16-byte x86_64 Interrupt Descriptor Table entry.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl IdtEntry {
    /// Non-present empty IDT slot.
    pub const MISSING: Self = Self {
        offset_low: 0,
        selector: 0,
        ist: 0,
        type_attr: 0,
        offset_mid: 0,
        offset_high: 0,
        reserved: 0,
    };

    /// Primary code-free constructor building an IDT gate for `handler`, `selector`, `ist`, and `type_attr`.
    #[must_use]
    pub const fn new(handler: u64, selector: u16, ist: u8, type_attr: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector,
            ist: ist & 0x7,
            type_attr,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }

    /// Secondary constructor creating a Ring-0 64-bit Interrupt Gate (`IF` cleared on entry).
    #[must_use]
    pub const fn interrupt_gate(handler: u64, ist: u8) -> Self {
        Self::new(handler, KERNEL_CS_SELECTOR, ist, IDT_INTERRUPT_GATE)
    }

    /// Reconstructs the 64-bit handler address encoded in this gate.
    #[must_use]
    pub const fn handler_addr(self) -> u64 {
        (self.offset_low as u64)
            | ((self.offset_mid as u64) << 16)
            | ((self.offset_high as u64) << 32)
    }

    /// Returns `true` when the Present bit (bit 7 of `type_attr`) is set.
    #[must_use]
    pub const fn is_present(self) -> bool {
        (self.type_attr & 0x80) != 0
    }

    /// Returns the Interrupt Stack Table index (`0..=7`).
    #[must_use]
    pub const fn ist(self) -> u8 {
        self.ist
    }
}

/// Architectural `IDTR` pointer descriptor loaded via `lidt`.
#[repr(C, packed)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdtrDescriptor {
    limit: u16,
    base: u64,
}

impl IdtrDescriptor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(limit: u16, base: u64) -> Self {
        Self { limit, base }
    }

    /// Table byte limit (`size - 1`).
    #[must_use]
    pub const fn limit(self) -> u16 {
        self.limit
    }

    /// Linear base address of the IDT.
    #[must_use]
    pub const fn base(self) -> u64 {
        self.base
    }
}

/// Fixed 256-entry x86_64 Interrupt Descriptor Table.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct IdtTable {
    entries: [IdtEntry; IDT_ENTRIES],
}

impl IdtTable {
    /// Creates an empty 256-entry IDT with all slots marked [`IdtEntry::MISSING`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            entries: [IdtEntry::MISSING; IDT_ENTRIES],
        }
    }

    /// Installs `entry` at `vector` and returns the updated table value.
    #[must_use]
    pub const fn with_gate(mut self, vector: u8, entry: IdtEntry) -> Self {
        self.entries[vector as usize] = entry;
        self
    }

    /// Reads the entry at `vector`.
    #[must_use]
    pub const fn gate(&self, vector: u8) -> IdtEntry {
        self.entries[vector as usize]
    }

    /// Builds an [`IdtrDescriptor`] for this table located at `base_addr`.
    #[must_use]
    pub const fn descriptor(&self, base_addr: u64) -> IdtrDescriptor {
        let limit = (core::mem::size_of::<Self>() - 1) as u16;
        IdtrDescriptor::new(limit, base_addr)
    }
}

impl Default for IdtTable {
    fn default() -> Self {
        Self::empty()
    }
}

/// Decoded x86_64 `#PF` (vector 14) hardware error code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageFaultCode(u64);

impl PageFaultCode {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Bit 0: `true` if caused by a protection violation, `false` if page was non-present.
    #[must_use]
    pub const fn is_protection_violation(self) -> bool {
        (self.0 & (1 << 0)) != 0
    }

    /// Bit 1: `true` if caused by a write access.
    #[must_use]
    pub const fn is_write(self) -> bool {
        (self.0 & (1 << 1)) != 0
    }

    /// Bit 2: `true` if fault occurred in user mode (`CPL=3`).
    #[must_use]
    pub const fn is_user(self) -> bool {
        (self.0 & (1 << 2)) != 0
    }

    /// Bit 4: `true` if caused by an instruction fetch (NX / `W^X` violation).
    #[must_use]
    pub const fn is_instruction_fetch(self) -> bool {
        (self.0 & (1 << 4)) != 0
    }
}

/// Typed x86_64 trap/exception/IRQ vector classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X86TrapVector {
    /// `#DE` Divide Error (vector 0).
    DivideError,
    /// `#UD` Invalid Opcode (vector 6, triggered by `ud2` / `FaultTrap`).
    InvalidOpcode,
    /// `#DF` Double Fault (vector 8).
    DoubleFault,
    /// `#GP` General Protection Fault (vector 13).
    GeneralProtection(u64),
    /// `#PF` Page Fault (vector 14) with faulting `CR2` address and error code.
    PageFault { cr2: u64, code: PageFaultCode },
    /// Ring-3 `syscall` instruction trap.
    Syscall,
    /// External APIC / I/O APIC interrupt vector (`>= 32`).
    ExternalIrq(IrqLine),
    /// Any other CPU exception vector (`0..32`).
    OtherException(u8),
}

impl X86TrapVector {
    /// Decodes a raw IDT `vector`, hardware `error_code`, and `cr2` register value.
    #[must_use]
    pub const fn decode(vector: u8, error_code: u64, cr2: u64) -> Self {
        match vector {
            0 => Self::DivideError,
            6 => Self::InvalidOpcode,
            8 => Self::DoubleFault,
            13 => Self::GeneralProtection(error_code),
            14 => Self::PageFault {
                cr2,
                code: PageFaultCode::new(error_code),
            },
            v if v >= IRQ_VECTOR_BASE => {
                Self::ExternalIrq(IrqLine::new((v - IRQ_VECTOR_BASE) as u32))
            }
            other => Self::OtherException(other),
        }
    }

    /// Translates this x86_64 trap into a hardware-blind `badger-core::KernelEvent`.
    #[must_use]
    pub const fn to_kernel_event(self, frame: &X86TrapFrame) -> KernelEvent {
        match self {
            Self::Syscall => KernelEvent::Syscall(X86SyscallAbi::from_frame(frame).to_payload()),
            Self::ExternalIrq(line) => KernelEvent::Interrupt(line),
            Self::PageFault { cr2, code } => {
                let attempt = if code.is_instruction_fetch() {
                    AccessAttempt::InstructionFetch
                } else if code.is_write() {
                    AccessAttempt::Write
                } else {
                    AccessAttempt::Read
                };
                let kind = if code.is_protection_violation() {
                    FaultKind::PermissionDenied
                } else {
                    FaultKind::Unmapped
                };
                KernelEvent::PageFault(PageFaultRecord::new(cr2, attempt, kind))
            }
            Self::InvalidOpcode
            | Self::DivideError
            | Self::GeneralProtection(_)
            | Self::DoubleFault
            | Self::OtherException(_) => KernelEvent::PageFault(PageFaultRecord::new(
                frame.rip(),
                AccessAttempt::InstructionFetch,
                FaultKind::IllegalInstruction,
            )),
        }
    }
}

/// Saved x86_64 Ring-3 / Ring-0 register frame matching the `syscall` & IDT entry layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct X86TrapFrame {
    pub rax: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r12: u64,
    pub rbx: u64,
    pub rbp: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl X86TrapFrame {
    /// Primary code-free constructor initializing a clean Ring-3 user frame at `(entry, stack)`.
    #[must_use]
    pub const fn user_initial(entry: u64, stack: u64) -> Self {
        Self {
            rax: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            r8: 0,
            r9: 0,
            r10: 0,
            r12: 0,
            rbx: 0,
            rbp: 0,
            r13: 0,
            r14: 0,
            r15: 0,
            rip: entry,
            cs: USER_CS_SELECTOR as u64,
            rflags: USER_RFLAGS_DEFAULT,
            rsp: stack,
            ss: USER_SS_SELECTOR as u64,
        }
    }

    /// Saved instruction pointer (`RIP`).
    #[must_use]
    pub const fn rip(&self) -> u64 {
        self.rip
    }

    /// Saved stack pointer (`RSP`).
    #[must_use]
    pub const fn rsp(&self) -> u64 {
        self.rsp
    }
}

/// Immutable x86_64 unified IPC syscall register ABI value object matching
/// `badger-abi::X86_64Gate` and `badger-abi::WireFrame` bit-for-bit.
///
/// Register mapping:
/// - `rdi, rsi, rdx, r8, r9, r10` ↔ `words[0..6]`
/// - `rax` ↔ `control_reg` (`transfer_kind | (verb << 8) | (status << 16)`)
/// - `r12` ↔ `slots_reg` (`transfer_slot | (channel_slot << 16)`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct X86SyscallAbi {
    words: [u64; 6],
    reg_rax: u64,
    reg_r12: u64,
}

impl X86SyscallAbi {
    /// Primary code-free constructor from raw register words.
    #[must_use]
    pub const fn from_raw(words: [u64; 6], reg_rax: u64, reg_r12: u64) -> Self {
        Self {
            words,
            reg_rax,
            reg_r12,
        }
    }

    /// Encodes a [`SyscallPayload`] into x86_64 `syscall` register words.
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
        let reg_rax = transfer_kind
            | ((ctl.verb().to_abi_byte() as u64) << 8)
            | ((ctl.status().to_abi_byte() as u64) << 16);
        let reg_r12 = transfer_slot | ((ctl.channel().index() as u64) << 16);
        Self::from_raw(*payload.words(), reg_rax, reg_r12)
    }

    /// Reads the 8 ABI registers from a saved [`X86TrapFrame`].
    #[must_use]
    pub const fn from_frame(frame: &X86TrapFrame) -> Self {
        Self::from_raw(
            [
                frame.rdi, frame.rsi, frame.rdx, frame.r8, frame.r9, frame.r10,
            ],
            frame.rax,
            frame.r12,
        )
    }

    /// Decodes the 8 ABI registers into a typed [`SyscallPayload`].
    #[must_use]
    pub const fn to_payload(self) -> SyscallPayload {
        let transfer_slot = CapSlot::new((self.reg_r12 & 0xFFFF) as u16);
        let channel_slot = CapSlot::new(((self.reg_r12 >> 16) & 0xFFFF) as u16);
        let transfer = match self.reg_rax & 0x3 {
            1 => CapTransfer::Move(transfer_slot),
            2 => CapTransfer::Freeze(transfer_slot),
            _ => CapTransfer::None,
        };
        let verb = IpcVerb::from_abi_byte(((self.reg_rax >> 8) & 0xFF) as u8);
        let status = IpcStatus::from_abi_byte(((self.reg_rax >> 16) & 0xFF) as u8);
        SyscallPayload::with_control(
            self.words,
            IpcControl::new(verb, status, channel_slot, transfer),
        )
    }

    /// Writes these ABI registers back into `frame` (`rdi, rsi, rdx, r8, r9, r10, rax, r12`).
    pub fn write_into(self, frame: &mut X86TrapFrame) {
        frame.rdi = self.words[0];
        frame.rsi = self.words[1];
        frame.rdx = self.words[2];
        frame.r8 = self.words[3];
        frame.r9 = self.words[4];
        frame.r10 = self.words[5];
        frame.rax = self.reg_rax;
        frame.r12 = self.reg_r12;
    }

    /// Returns the 6 payload words (`rdi, rsi, rdx, r8, r9, r10`).
    #[must_use]
    pub const fn words(self) -> [u64; 6] {
        self.words
    }

    /// Returns the packed control register (`rax`).
    #[must_use]
    pub const fn control_reg(self) -> u64 {
        self.reg_rax
    }

    /// Returns the packed capability slots register (`r12`).
    #[must_use]
    pub const fn slots_reg(self) -> u64 {
        self.reg_r12
    }
}

/// Zero-heap ring buffer of normalized [`KernelEvent`]s produced by x86_64 IDT/syscall stubs.
pub struct RingTrapQueue<const CAP: usize = 32> {
    slots: [Option<KernelEvent>; CAP],
    head: usize,
    tail: usize,
    len: usize,
}

impl<const CAP: usize> RingTrapQueue<CAP> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; CAP],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    /// Enqueues `event`, returning `false` if the ring is full.
    pub fn push(&mut self, event: KernelEvent) -> bool {
        if self.len >= CAP || CAP == 0 {
            return false;
        }
        self.slots[self.tail] = Some(event);
        self.tail = (self.tail + 1) % CAP;
        self.len += 1;
        true
    }

    /// Number of queued events awaiting consumption.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no events are queued.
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
        if self.len == 0 || CAP == 0 {
            return None;
        }
        let ev = self.slots[self.head].take();
        self.head = (self.head + 1) % CAP;
        self.len -= 1;
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idt_table_encodes_64bit_interrupt_gates_and_idtr() {
        let handler = 0xFFFF_8000_0010_ABCDu64;
        let idt = IdtTable::empty().with_gate(14, IdtEntry::interrupt_gate(handler, 1));
        let gate = idt.gate(14);
        assert!(gate.is_present());
        assert_eq!(gate.handler_addr(), handler);
        assert_eq!(gate.ist(), 1);
        assert!(!idt.gate(0).is_present());

        let idtr = idt.descriptor(0xFFFF_8000_0020_0000);
        assert_eq!(idtr.limit(), 256 * 16 - 1);
        assert_eq!(idtr.base(), 0xFFFF_8000_0020_0000);
    }

    #[test]
    fn syscall_abi_round_trips_six_words_and_cap_transfer() {
        let mut frame = X86TrapFrame::user_initial(0x4000, 0x8000);
        let payload = SyscallPayload::with_control(
            [11, 22, 33, 44, 55, 66],
            IpcControl::new(
                IpcVerb::Call,
                IpcStatus::Delivered,
                CapSlot::new(7),
                CapTransfer::Freeze(CapSlot::new(3)),
            ),
        );
        X86SyscallAbi::from_payload(payload).write_into(&mut frame);
        assert_eq!(X86SyscallAbi::from_frame(&frame).to_payload(), payload);
    }

    #[test]
    fn trap_vector_decodes_page_fault_nx_and_external_irq() {
        let frame = X86TrapFrame::user_initial(0x4010, 0x8000);
        let pf = X86TrapVector::decode(14, (1 << 4) | (1 << 2) | 1, 0x0040_2000);
        assert_eq!(
            pf.to_kernel_event(&frame),
            KernelEvent::PageFault(PageFaultRecord::new(
                0x0040_2000,
                AccessAttempt::InstructionFetch,
                FaultKind::PermissionDenied,
            ))
        );

        let irq = X86TrapVector::decode(IRQ_VECTOR_BASE + 5, 0, 0);
        assert_eq!(
            irq.to_kernel_event(&frame),
            KernelEvent::Interrupt(IrqLine::new(5))
        );
    }
}
