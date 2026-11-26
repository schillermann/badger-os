use crate::domain::{IrqLine, SyscallPayload};

/// Classification of a memory protection fault reported by the hardware MMU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// Virtual address has no valid translation entry.
    Unmapped,
    /// Translation exists, but `PageAccess` forbids the attempted operation (e.g. write to `Frozen` or `W^X` violation).
    PermissionDenied,
    /// Unaligned memory access faulted by hardware.
    Alignment,
}

/// Operation attempted by the CPU when a [`KernelEvent::PageFault`] occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessAttempt {
    /// Instruction fetch (`X`).
    InstructionFetch,
    /// Data load (`R`).
    Read,
    /// Data store (`W`).
    Write,
}

/// Normalized, ISA-independent event delivered from an [`crate::Adapter`] into `badger-core`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelEvent {
    /// Unified IPC syscall trap from user space (`6` words + optional `CapTransfer`).
    Syscall(SyscallPayload),
    /// Synchronous memory fault trapped by the hardware MMU.
    PageFault {
        faulting_address: u64,
        attempt: AccessAttempt,
        kind: FaultKind,
    },
    /// Asynchronous hardware interrupt asserted on `IrqLine`.
    Interrupt(IrqLine),
    /// Monotonic timer tick advancing kernel timekeeping and scheduling quanta.
    TimerTick { delta_ns: u64 },
    /// Processor woke from an idle step with no architectural trap queued.
    IdleWake,
}
