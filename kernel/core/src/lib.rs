#![no_std]
#![forbid(unsafe_code)]

//! `badger-core` — Hardware-blind microkernel core of Badger OS.
//!
//! Designed in strict *Elegant Objects* style:
//! - Hardware-inversion contract [`Adapter`] with normalized [`KernelEvent`] inputs,
//!   [`HardwareCapabilities`] security-policy derivation, and [`KernelIntent`] commands
//! - Compile-time `W^X` [`PageAccess`] and 4 KiB-aligned [`FrameAddress`] / [`VirtualPage`] domain objects
//! - Composable **Decorators** ([`AsidCompensatedAdapter`], [`TracedAdapter`], [`CrLfConsole`],
//!   [`SanitizedConsole`], [`TaggedConsole`], [`CappedConsole`], [`BannerKernel`],
//!   [`LoggedKernel`], [`CountedKernel`], [`CountedLiveKernel`]) and **Envelopes** ([`SafeSerialConsole`])
//! - First-class fail-fast fakes ([`FkAdapter`], [`FkConsole`]).

pub mod adapter;
pub mod capabilities;
pub mod console;
pub mod domain;
pub mod event;
pub mod kernel;

pub use adapter::{
    Adapter, AdapterFault, AsidCompensatedAdapter, FkAdapter, KernelIntent, TracedAdapter,
};
pub use capabilities::{
    AsidSupport, DriverAdmissionPolicy, HardwareCapabilities, IommuSupport, PacSupport,
    TlbDiscipline,
};
pub use console::{
    CappedConsole, Console, CrLfConsole, FkConsole, SafeSerialConsole, SanitizedConsole, Scribe,
    TaggedConsole,
};
pub use domain::{
    CapSlot, CapTransfer, DomainId, FrameAddress, IrqLine, PageAccess, SyscallPayload, VirtualPage,
    PAGE_SIZE,
};
pub use event::{AccessAttempt, FaultKind, KernelEvent};
pub use kernel::{
    ActiveMicrokernel, BannerKernel, BoundedSystem, CountedKernel, CountedLiveKernel,
    EternalSystem, Kernel, LiveKernel, LoggedKernel, Microkernel,
};
