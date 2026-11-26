use core::fmt;

/// 4 KiB architectural base page size (`4096` bytes) shared across supported ISAs.
pub(crate) const PAGE_SIZE: u64 = 4096;
const PAGE_OFFSET_MASK: u64 = PAGE_SIZE - 1;

/// Unforgeable protection-domain identifier (kernel domain `0` or isolated user process).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DomainId(u16);

impl DomainId {
    /// Privileged kernel protection domain (`DomainId(0)`).
    pub const KERNEL: Self = Self(0);

    /// Wraps a raw 16-bit domain identifier.
    pub const fn new(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the numeric identifier for hardware table indexing.
    pub const fn raw(self) -> u16 {
        self.0
    }
}

/// 4 KiB-aligned physical memory frame address.
///
/// Unaligned physical frame addresses cannot be constructed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FrameAddress(u64);

impl FrameAddress {
    /// Constructs a `FrameAddress` from a 4 KiB frame index (`index * 4096`).
    pub const fn from_frame_index(index: u64) -> Self {
        Self(index << 12)
    }

    /// Constructs a `FrameAddress` if and only if `raw_paddr` is 4 KiB-aligned.
    #[must_use]
    pub const fn from_aligned(raw_paddr: u64) -> Option<Self> {
        if raw_paddr & PAGE_OFFSET_MASK == 0 {
            Some(Self(raw_paddr))
        } else {
            None
        }
    }

    /// Returns the guaranteed 4 KiB-aligned physical base address.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// 4 KiB-aligned virtual page base address within a protection domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VirtualPage(u64);

impl VirtualPage {
    /// Null guard virtual page (`0x0000_0000`) forbidden from user or kernel mapping.
    pub const NULL: Self = Self(0);

    /// Constructs a `VirtualPage` from a 4 KiB virtual page number (`vpn * 4096`).
    pub const fn from_page_number(vpn: u64) -> Self {
        Self(vpn << 12)
    }

    /// Constructs a `VirtualPage` if and only if `raw_vaddr` is 4 KiB-aligned.
    #[must_use]
    pub const fn from_aligned(raw_vaddr: u64) -> Option<Self> {
        if raw_vaddr & PAGE_OFFSET_MASK == 0 {
            Some(Self(raw_vaddr))
        } else {
            None
        }
    }

    /// Returns `true` when this page points at the unmappable `0x0` guard page.
    #[must_use]
    pub const fn is_null(self) -> bool {
        self.0 == 0
    }

    /// Returns the guaranteed 4 KiB-aligned virtual base address.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Hardware MMU page access permissions enforcing compile-time `W^X`.
///
/// Notice that no writable-and-executable (`RWX`) variant exists: violating `W^X`
/// is unrepresentable in the type system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAccess {
    /// Read-only data (`R--`), valid for `Frozen` (`&Page`) or `Exclusive` pages.
    ReadOnly,
    /// Read/write data (`RW-`, non-executable), valid strictly for `Exclusive` (`&mut Page`).
    ReadWrite,
    /// Read/execute code (`R-X`, non-writable), enforcing strict `W^X`.
    ReadExecute,
    /// Non-cacheable peripheral register aperture (`RW-`, non-executable), gated by `MmioCap`.
    DeviceMmio,
}

impl PageAccess {
    /// Returns `true` if two simultaneous mappings of the same physical frame with `self`
    /// and `other` satisfy Badger OS's `1 Writer XOR N Readers` memory-ownership law.
    ///
    /// Only immutable [`Self::ReadOnly`] and [`Self::ReadExecute`] mappings may coexist;
    /// [`Self::ReadWrite`] and [`Self::DeviceMmio`] require strict exclusivity.
    #[must_use]
    pub const fn coexists_with(self, other: Self) -> bool {
        matches!(
            (self, other),
            (
                Self::ReadOnly | Self::ReadExecute,
                Self::ReadOnly | Self::ReadExecute
            )
        )
    }
}

impl fmt::Display for PageAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnly => f.write_str("R--"),
            Self::ReadWrite => f.write_str("RW-"),
            Self::ReadExecute => f.write_str("R-X"),
            Self::DeviceMmio => f.write_str("MMIO"),
        }
    }
}

/// Monotonic kernel uptime clock accumulated strictly from hardware timer ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MonotonicClock {
    nanos: u64,
}

impl MonotonicClock {
    /// Zeroed initial clock reading (`0` ns).
    pub const ZERO: Self = Self { nanos: 0 };

    /// Primary code-free constructor wrapping an elapsed nanosecond reading.
    pub const fn from_nanos(nanos: u64) -> Self {
        Self { nanos }
    }

    /// Secondary constructor starting at `0` nanoseconds.
    pub const fn new() -> Self {
        Self::from_nanos(0)
    }

    /// Advances the clock monotonically by `delta_ns`, saturating at `u64::MAX`.
    pub fn advance(&mut self, delta_ns: u64) {
        self.nanos = self.nanos.saturating_add(delta_ns);
    }

    /// Returns saturating nanoseconds elapsed between `earlier` and `self`.
    #[must_use]
    pub const fn elapsed_since(self, earlier: Self) -> u64 {
        self.nanos.saturating_sub(earlier.nanos)
    }

    /// Returns `true` once `self` has reached or passed `deadline`.
    #[must_use]
    pub const fn has_reached(self, deadline: Self) -> bool {
        self.nanos >= deadline.nanos
    }

    /// Returns elapsed nanoseconds since boot.
    #[must_use]
    pub const fn nanos(self) -> u64 {
        self.nanos
    }
}

impl fmt::Display for MonotonicClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ns", self.nanos)
    }
}

/// Hardware interrupt line identifier (for example an ARM GIC INTID).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IrqLine(u32);

impl IrqLine {
    /// Wraps a hardware interrupt line number.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the numeric interrupt line identifier.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Process-local `CapTable` slot index (`Handle(n)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapSlot(u16);

impl CapSlot {
    /// Wraps a local capability slot index.
    pub const fn new(index: u16) -> Self {
        Self(index)
    }

    /// Returns the slot index within the caller's `CapTable`.
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// Optional capability transfer mode accompanying the single unified IPC syscall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapTransfer {
    /// Register-only IPC message with no capability slot transfer.
    None,
    /// Zero-copy exclusive ownership handoff (`Option::take` from sender to receiver).
    Move(CapSlot),
    /// Immutable read-only broadcast sharing (`Frozen` state).
    Freeze(CapSlot),
}

impl fmt::Display for CapTransfer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("none"),
            Self::Move(slot) => write!(f, "move(slot={})", slot.index()),
            Self::Freeze(slot) => write!(f, "freeze(slot={})", slot.index()),
        }
    }
}

/// Unified Badger OS IPC syscall payload: 6 register words (48 bytes) + [`CapTransfer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyscallPayload {
    words: [u64; 6],
    transfer: CapTransfer,
}

impl SyscallPayload {
    /// Constructs a 6-word IPC syscall payload with an optional capability transfer.
    pub const fn new(words: [u64; 6], transfer: CapTransfer) -> Self {
        Self { words, transfer }
    }

    /// Returns the 6 fixed register words (`48` bytes).
    pub const fn words(&self) -> &[u64; 6] {
        &self.words
    }

    /// Returns the requested capability slot transfer directive.
    pub const fn transfer(&self) -> CapTransfer {
        self.transfer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_frame_and_page_addresses_reject_misaligned_inputs() {
        assert_eq!(
            FrameAddress::from_aligned(0x4008_0000).unwrap().raw(),
            0x4008_0000
        );
        assert!(FrameAddress::from_aligned(0x4008_0001).is_none());

        assert_eq!(
            VirtualPage::from_aligned(0x0001_0000).unwrap().raw(),
            0x0001_0000
        );
        assert!(VirtualPage::from_aligned(0x0001_0fff).is_none());
        assert!(VirtualPage::NULL.is_null());
        assert!(!VirtualPage::from_page_number(1).is_null());
    }

    #[test]
    fn page_access_coexistence_enforces_one_writer_xor_n_readers() {
        assert!(PageAccess::ReadOnly.coexists_with(PageAccess::ReadOnly));
        assert!(PageAccess::ReadOnly.coexists_with(PageAccess::ReadExecute));
        assert!(PageAccess::ReadExecute.coexists_with(PageAccess::ReadExecute));

        assert!(!PageAccess::ReadWrite.coexists_with(PageAccess::ReadWrite));
        assert!(!PageAccess::ReadWrite.coexists_with(PageAccess::ReadOnly));
        assert!(!PageAccess::ReadOnly.coexists_with(PageAccess::ReadWrite));
        assert!(!PageAccess::DeviceMmio.coexists_with(PageAccess::ReadOnly));
        assert!(!PageAccess::DeviceMmio.coexists_with(PageAccess::DeviceMmio));
    }

    #[test]
    fn monotonic_clock_advances_compares_deadlines_and_saturates_cleanly() {
        let mut clock = MonotonicClock::new();
        assert_eq!(clock, MonotonicClock::ZERO);
        clock.advance(400);
        let checkpoint = clock;
        clock.advance(600);
        assert_eq!(clock.nanos(), 1_000);
        assert_eq!(clock.elapsed_since(checkpoint), 600);
        assert!(clock.has_reached(MonotonicClock::from_nanos(1_000)));
        assert!(!clock.has_reached(MonotonicClock::from_nanos(1_001)));

        let mut near_max = MonotonicClock::from_nanos(u64::MAX - 5);
        near_max.advance(20);
        assert_eq!(near_max.nanos(), u64::MAX);
    }
}
