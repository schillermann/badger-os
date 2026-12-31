//! # `badger-abi`
//!
//! Pure `no_std` user-space ABI crate for Badger OS providing:
//! - Exact 8-register (`x0..x7` / `a0..a7`) [`WireFrame`] encoding for the single unified IPC syscall.
//! - Typed capability handles ([`ChannelHandle`], linear [`ExclusivePage`], shareable [`FrozenPage`],
//!   [`MmioHandle`], [`IrqHandle`], [`DmaHandle`], [`TimerHandle`]).
//! - Composable [`SyscallGate`] decorators ([`ValidatedGate`], [`SealedGate`], [`CappedGate`],
//!   [`RetriedGate`], [`CountedGate`], [`TracedGate`], [`SafeGate`]) and deterministic [`FakeGate`].
//! - Safe high-level [`Channel`] IPC wrappers (`send`, `receive`, `call`, `reply`, `try_send`,
//!   `try_receive`, `send_exclusive`, `freeze_and_send`, `call_moving`).
//! - Reusable 4 KiB envelope pages ([`PageBuffer`], [`EnvelopePage`], [`FrozenEnvelope`],
//!   [`EnvelopePool`]) for zero-copy `move` / `freeze` payloads and high-rate event batching.

#![no_std]

pub mod arch;
pub mod audio;
pub mod channel;
pub mod driver;
pub mod envelope;
pub mod gate;
pub mod handle;
pub mod language;
pub mod status;
pub mod wire;

#[cfg(target_arch = "aarch64")]
pub use arch::Aarch64Gate;
#[cfg(target_arch = "riscv64")]
pub use arch::Riscv64Gate;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub use arch::X86_64Gate;
#[cfg(any(
    target_arch = "aarch64",
    target_arch = "riscv64",
    all(target_arch = "x86_64", target_os = "none")
))]
pub use arch::{FaultTrap, NativeGate};
pub use arch::{MappedMmio, MappedPage};
pub use audio::{
    AudioSource, AudioVolume, PcmRingBuffer, PcmRingReader, SilentAudio, AUDIO_CHANNELS,
    AUDIO_SAMPLE_RATE_HZ,
};
pub use channel::{Channel, IpcError, IpcMessage, PageCourier, PageTransferFault};
pub use driver::{IommuPortal, IrqLinePortal, MmioPortal, SocDmaPortal};
pub use envelope::{
    EnvelopeFault, EnvelopeHeader, EnvelopeMode, EnvelopePage, EnvelopePool, EnvelopeRecords,
    FrozenEnvelope, PageBuffer, PoolLease, ENVELOPE_CAPACITY, ENVELOPE_HEADER_BYTES,
    ENVELOPE_MAGIC, ENVELOPE_VERSION, PAGE_SIZE,
};
pub use gate::{
    CappedGate, CountedGate, FakeGate, RetriedGate, RingTrace, SafeGate, SealedGate, SyscallGate,
    TraceEntry, TraceSink, TracedGate, ValidatedGate,
};
pub use handle::{
    ChannelHandle, DmaHandle, ExclusivePage, FrozenPage, IrqHandle, MmioHandle, TimerHandle,
};
pub use language::{
    DefaultLocalized, FallbackLocalized, LanguageEntry, LanguageTag, LanguageTagFault, Localized,
    MAX_LANGUAGE_TAG_BYTES,
};
pub use status::TaskStatus;
pub use wire::{CapSlot, CapTransfer, IpcStatus, IpcVerb, WireFrame};
