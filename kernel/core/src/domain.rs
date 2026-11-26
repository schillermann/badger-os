/// 4 KiB architectural base page size (`4096` bytes) shared across supported ISAs.
pub const PAGE_SIZE: u64 = 4096;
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
    /// Constructs a `VirtualPage` from a 4 KiB virtual page number (`vpn * 4096`).
    pub const fn from_page_number(vpn: u64) -> Self {
        Self(vpn << 12)
    }

    /// Constructs a `VirtualPage` if and only if `raw_vaddr` is 4 KiB-aligned.
    pub const fn from_aligned(raw_vaddr: u64) -> Option<Self> {
        if raw_vaddr & PAGE_OFFSET_MASK == 0 {
            Some(Self(raw_vaddr))
        } else {
            None
        }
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
    }
}
