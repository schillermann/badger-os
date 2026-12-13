//! # `badger-riscv64`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap RISC-V 64 (`RV64GC` / `Sv39` / `PLIC` /
//! `SBI` / `NS16550A`) architectural HAL, composable *Elegant Objects* decorators, and deterministic
//! test fakes (`Fk*`) backing `adapter-riscv64` on QEMU `virt`.

#![no_std]
#![forbid(unsafe_code)]

pub mod context;
pub mod fdt;
pub mod mmio;
pub mod mmu;
pub mod platform;
pub mod plic;
pub mod pte;
pub mod timer;
pub mod trap;
pub mod uart;

pub use context::{CanonicalContextBank, CountedContextBank, RiscvContextBank};
pub use fdt::{
    BoardDiscoveryFault, RiscvVirtBoard, VIRT_CLINT_PHYS, VIRT_PLIC_PHYS, VIRT_UART_IRQ,
    VIRT_UART_PHYS,
};
pub use mmio::{BoundedMmio, CountedMmio, FakeMmioBus, MmioBus, MmioFault, ReadOnlyMmio};
pub use mmu::{
    AsidScopedMmu, CountedMmu, FakeTlbFence, SafeSv39Mmu, Sv39Mmu, Sv39Table, TlbFence,
    WxGuardedMmu,
};
pub use platform::{AuditedPlatform, FakeCpuControl, Riscv64Cpu, Riscv64Platform, RiscvCpuControl};
pub use plic::{
    CountedPlic, PlicChip, SafePlic, PLIC_HART0_SMODE_CONTEXT, PLIC_MAX_SOURCES, PLIC_SPAN_BYTES,
};
pub use pte::{
    SatpValue, Sv39Pte, Sv39Va, ENTRIES_PER_TABLE, KERNEL_HIGHER_HALF_OFFSET, PAGE_BYTES, PTE_A,
    PTE_D, PTE_G, PTE_R, PTE_U, PTE_V, PTE_W, PTE_X, SATP_MODE_SV39, SV39_USER_VA_LIMIT,
};
pub use timer::{
    FakeTimebase, MonotonicTimebase, RiscvTimer, Timebase, RISCV_SUPERVISOR_TIMER_IRQ,
    VIRT_TIMEBASE_HZ,
};
pub use trap::{
    RingTrapQueue, RiscvSyscallAbi, TrapCause, TrapFrame, SCAUSE_INTERRUPT_BIT, SSTATUS_SPIE,
    SSTATUS_SPP, SSTATUS_SUM, SSTATUS_USER_DEFAULT,
};
pub use uart::{
    CountedConsole, CrlfConsole, Ns16550Uart, PrefixedConsole, LSR_THRE, UART_FCR, UART_IER,
    UART_LCR, UART_LSR, UART_SPAN_BYTES, UART_THR,
};
