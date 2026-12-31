#![forbid(unsafe_code)]

use core::fmt;

use crate::wire::CapSlot;

/// Typed process-local handle to an IPC `ChannelCap` endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChannelHandle {
    slot: CapSlot,
}

impl ChannelHandle {
    /// Primary code-free constructor wrapping a process-local `ChannelCap` [`CapSlot`].
    #[must_use]
    pub const fn new(slot: CapSlot) -> Self {
        Self { slot }
    }

    /// Secondary constructor from a raw `u16` `CapTable` slot index.
    #[must_use]
    pub const fn from_index(index: u16) -> Self {
        Self::new(CapSlot::new(index))
    }

    /// Returns the underlying `CapTable` [`CapSlot`].
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }
}

impl fmt::Display for ChannelHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "channel({})", self.slot.index())
    }
}

/// Linear (non-`Copy`, non-`Clone`) user-space handle to an `Exclusive` (`&mut Page`) `PageCap`.
///
/// Mirrors Badger OS's `1 Writer XOR N Readers` memory-ownership law in Rust's type system:
/// moving an [`ExclusivePage`] over IPC consumes the handle by value, preventing use-after-move
/// once the kernel unmaps the page from the caller's `TTBR0`.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct ExclusivePage {
    slot: CapSlot,
}

impl ExclusivePage {
    /// Primary code-free constructor wrapping an exclusive `PageCap` [`CapSlot`].
    #[must_use]
    pub const fn new(slot: CapSlot) -> Self {
        Self { slot }
    }

    /// Secondary constructor from a raw `u16` `CapTable` slot index.
    #[must_use]
    pub const fn from_index(index: u16) -> Self {
        Self::new(CapSlot::new(index))
    }

    /// Returns the underlying `CapTable` [`CapSlot`] without consuming ownership.
    #[must_use]
    pub const fn slot(&self) -> CapSlot {
        self.slot
    }

    /// Consumes exclusive ownership and yields an immutable [`FrozenPage`] handle on the same slot.
    ///
    /// Intended for use after the kernel has downgraded the page to read-only `Frozen` state.
    #[must_use]
    pub const fn into_frozen(self) -> FrozenPage {
        FrozenPage::new(self.slot)
    }
}

impl fmt::Display for ExclusivePage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "page:exclusive({})", self.slot.index())
    }
}

/// Shareable (`Copy`) user-space handle to an immutable `Frozen` (`&Page`) `PageCap`.
///
/// Multiple processes and local references may hold copies of a [`FrozenPage`] simultaneously
/// because no writer exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrozenPage {
    slot: CapSlot,
}

impl FrozenPage {
    /// Primary code-free constructor wrapping a frozen `PageCap` [`CapSlot`].
    #[must_use]
    pub const fn new(slot: CapSlot) -> Self {
        Self { slot }
    }

    /// Secondary constructor from a raw `u16` `CapTable` slot index.
    #[must_use]
    pub const fn from_index(index: u16) -> Self {
        Self::new(CapSlot::new(index))
    }

    /// Returns the underlying `CapTable` [`CapSlot`].
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }
}

impl fmt::Display for FrozenPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "page:frozen({})", self.slot.index())
    }
}

/// Typed process-local handle to an `MmioCap` peripheral register aperture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MmioHandle {
    slot: CapSlot,
}

impl MmioHandle {
    /// Primary code-free constructor wrapping an `MmioCap` [`CapSlot`].
    #[must_use]
    pub const fn new(slot: CapSlot) -> Self {
        Self { slot }
    }

    /// Secondary constructor from a raw `u16` `CapTable` slot index.
    #[must_use]
    pub const fn from_index(index: u16) -> Self {
        Self::new(CapSlot::new(index))
    }

    /// Returns the underlying `CapTable` [`CapSlot`].
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }
}

impl fmt::Display for MmioHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "mmio({})", self.slot.index())
    }
}

/// Typed process-local handle to an `IrqCap` hardware interrupt line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IrqHandle {
    slot: CapSlot,
}

impl IrqHandle {
    /// Primary code-free constructor wrapping an `IrqCap` [`CapSlot`].
    #[must_use]
    pub const fn new(slot: CapSlot) -> Self {
        Self { slot }
    }

    /// Secondary constructor from a raw `u16` `CapTable` slot index.
    #[must_use]
    pub const fn from_index(index: u16) -> Self {
        Self::new(CapSlot::new(index))
    }

    /// Returns the underlying `CapTable` [`CapSlot`].
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }
}

impl fmt::Display for IrqHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "irq({})", self.slot.index())
    }
}

/// Typed process-local handle to a `DmaCap` controlled DMA channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmaHandle {
    slot: CapSlot,
}

impl DmaHandle {
    /// Primary code-free constructor wrapping a `DmaCap` [`CapSlot`].
    #[must_use]
    pub const fn new(slot: CapSlot) -> Self {
        Self { slot }
    }

    /// Returns the underlying `CapTable` [`CapSlot`].
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }
}

impl fmt::Display for DmaHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "dma({})", self.slot.index())
    }
}

/// Typed process-local handle to a `TimerCap` clock/timer authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TimerHandle {
    slot: CapSlot,
}

impl TimerHandle {
    /// Primary code-free constructor wrapping a `TimerCap` [`CapSlot`].
    #[must_use]
    pub const fn new(slot: CapSlot) -> Self {
        Self { slot }
    }

    /// Returns the underlying `CapTable` [`CapSlot`].
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }
}

impl fmt::Display for TimerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "timer({})", self.slot.index())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_handles_preserve_slots_and_exclusive_page_downgrades_to_frozen() {
        let ch = ChannelHandle::from_index(3);
        assert_eq!(ch.slot(), CapSlot::new(3));

        let exclusive = ExclusivePage::from_index(11);
        assert_eq!(exclusive.slot(), CapSlot::new(11));
        let frozen = exclusive.into_frozen();
        let copy = frozen;
        assert_eq!(frozen.slot(), CapSlot::new(11));
        assert_eq!(copy.slot(), CapSlot::new(11));

        assert_eq!(MmioHandle::new(CapSlot::new(1)).slot(), CapSlot::new(1));
        assert_eq!(IrqHandle::new(CapSlot::new(2)).slot(), CapSlot::new(2));
        assert_eq!(DmaHandle::new(CapSlot::new(4)).slot(), CapSlot::new(4));
        assert_eq!(TimerHandle::new(CapSlot::new(5)).slot(), CapSlot::new(5));
    }
}
