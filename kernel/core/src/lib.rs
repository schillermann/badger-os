#![no_std]
#![forbid(unsafe_code)]

//! `badger-core` — Hardware-blind microkernel core of Badger OS.
//!
//! Designed in strict *Elegant Objects* style:
//! - Small, cohesive traits ([`Console`], [`Machine`], [`Kernel`], [`LiveKernel`])
//! - Compile-time lifecycle transition (`Kernel::boot(self, ...) -> Self::Live`) with zero temporal flags
//! - Single-purpose appliances ([`EternalSystem`] for bare metal, [`BoundedSystem`] for simulation/tests)
//! - *Tell, Don't Ask* (`Machine::announce`) and fail-fast first-class fakes ([`FkConsole`], [`FkMachine`])
//! - Composable **Decorators** ([`CrLfConsole`], [`SanitizedConsole`], [`TaggedConsole`],
//!   [`CappedConsole`], [`BannerKernel`], [`LoggedKernel`], [`CountedKernel`], [`CountedLiveKernel`])
//!   and **Envelopes** ([`SafeSerialConsole`]).

pub mod console;
pub mod kernel;
pub mod machine;

pub use console::{
    CappedConsole, Console, CrLfConsole, FkConsole, SafeSerialConsole, SanitizedConsole, Scribe,
    TaggedConsole,
};
pub use kernel::{
    ActiveMicrokernel, BannerKernel, BoundedSystem, CountedKernel, CountedLiveKernel,
    EternalSystem, Kernel, LiveKernel, LoggedKernel, Microkernel,
};
pub use machine::{FkMachine, Machine};
