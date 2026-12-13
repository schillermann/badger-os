//! Hardware-blind 32-bit MMIO register bus contract, composable decorators, and deterministic
//! fake register bank (`FakeMmioBus`) for Raspberry Pi peripheral drivers.

use core::cell::Cell;

/// Contract for 32-bit little-endian MMIO register access within a capability-confined aperture.
pub trait RpiMmioBus {
    /// Reads the 32-bit register at 4-byte-aligned `offset`.
    fn read_u32(&self, offset: usize) -> u32;

    /// Writes `value` to the 32-bit register at 4-byte-aligned `offset`.
    fn write_u32(&mut self, offset: usize, value: u32);

    /// Total byte aperture size of this MMIO register window.
    fn aperture_bytes(&self) -> usize;
}

/// Decorator enforcing 4-byte alignment and strict `[0 .. aperture_bytes)` bounds on every access.
pub struct BoundedMmioBus<B> {
    origin: B,
    max_bytes: usize,
}

impl<B> BoundedMmioBus<B> {
    /// Primary code-free constructor confining `origin` to `[0 .. max_bytes)`.
    #[must_use]
    pub const fn new(origin: B, max_bytes: usize) -> Self {
        Self { origin, max_bytes }
    }

    /// Underlying [`RpiMmioBus`].
    #[must_use]
    pub const fn origin(&self) -> &B {
        &self.origin
    }
}

impl<B: RpiMmioBus> BoundedMmioBus<B> {
    fn assert_in_bounds(&self, offset: usize) {
        assert!(
            offset.is_multiple_of(4),
            "RpiMmioBus offset {offset:#x} is not 4-byte aligned"
        );
        let limit = self.aperture_bytes();
        assert!(
            offset.checked_add(4).is_some_and(|end| end <= limit),
            "RpiMmioBus offset {offset:#x} exceeds aperture {limit:#x}"
        );
    }
}

impl<B: RpiMmioBus> RpiMmioBus for BoundedMmioBus<B> {
    fn read_u32(&self, offset: usize) -> u32 {
        self.assert_in_bounds(offset);
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        self.assert_in_bounds(offset);
        self.origin.write_u32(offset, value);
    }

    fn aperture_bytes(&self) -> usize {
        self.max_bytes.min(self.origin.aperture_bytes())
    }
}

/// Decorator counting every 32-bit MMIO read and write passing through `origin`.
pub struct CountedMmioBus<B> {
    origin: B,
    reads: Cell<u64>,
    writes: u64,
}

impl<B> CountedMmioBus<B> {
    /// Primary code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self {
            origin,
            reads: Cell::new(0),
            writes: 0,
        }
    }

    /// Total 32-bit register reads observed.
    #[must_use]
    pub fn read_count(&self) -> u64 {
        self.reads.get()
    }

    /// Total 32-bit register writes observed.
    #[must_use]
    pub const fn write_count(&self) -> u64 {
        self.writes
    }

    /// Shared reference to the decorated bus.
    #[must_use]
    pub const fn origin(&self) -> &B {
        &self.origin
    }

    /// Mutable reference to the decorated bus.
    pub fn origin_mut(&mut self) -> &mut B {
        &mut self.origin
    }
}

impl<B: RpiMmioBus> RpiMmioBus for CountedMmioBus<B> {
    fn read_u32(&self, offset: usize) -> u32 {
        self.reads.set(self.reads.get().saturating_add(1));
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        self.writes = self.writes.saturating_add(1);
        self.origin.write_u32(offset, value);
    }

    fn aperture_bytes(&self) -> usize {
        self.origin.aperture_bytes()
    }
}

/// Decorator blocking all MMIO writes while still permitting register reads (e.g., telemetry).
pub struct ReadOnlyMmioBus<B> {
    origin: B,
    dropped_writes: u64,
}

impl<B> ReadOnlyMmioBus<B> {
    /// Primary code-free constructor wrapping `origin` in read-only mode.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self {
            origin,
            dropped_writes: 0,
        }
    }

    /// Number of writes silently blocked by this decorator.
    #[must_use]
    pub const fn dropped_writes(&self) -> u64 {
        self.dropped_writes
    }

    /// Underlying [`RpiMmioBus`].
    #[must_use]
    pub const fn origin(&self) -> &B {
        &self.origin
    }
}

impl<B: RpiMmioBus> RpiMmioBus for ReadOnlyMmioBus<B> {
    fn read_u32(&self, offset: usize) -> u32 {
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, _offset: usize, _value: u32) {
        self.dropped_writes = self.dropped_writes.saturating_add(1);
    }

    fn aperture_bytes(&self) -> usize {
        self.origin.aperture_bytes()
    }
}

/// First-class deterministic fake [`RpiMmioBus`] backed by a fixed array of `WORDS` 32-bit registers.
pub struct FakeMmioBus<const WORDS: usize> {
    regs: [u32; WORDS],
}

impl<const WORDS: usize> FakeMmioBus<WORDS> {
    /// Primary code-free constructor initializing all `WORDS` registers to zero.
    #[must_use]
    pub const fn new() -> Self {
        Self { regs: [0; WORDS] }
    }

    /// Preloads a register word at byte `offset` for test setup.
    pub fn seed(&mut self, offset: usize, value: u32) {
        assert!(offset.is_multiple_of(4), "unaligned register offset");
        self.regs[offset / 4] = value;
    }

    /// Inspects the raw register word at byte `offset`.
    #[must_use]
    pub fn inspect(&self, offset: usize) -> u32 {
        assert!(offset.is_multiple_of(4), "unaligned register offset");
        self.regs[offset / 4]
    }
}

impl<const WORDS: usize> Default for FakeMmioBus<WORDS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const WORDS: usize> RpiMmioBus for FakeMmioBus<WORDS> {
    fn read_u32(&self, offset: usize) -> u32 {
        assert!(
            offset.is_multiple_of(4) && (offset / 4) < WORDS,
            "FakeMmioBus read out of bounds at {offset:#x}"
        );
        self.regs[offset / 4]
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        assert!(
            offset.is_multiple_of(4) && (offset / 4) < WORDS,
            "FakeMmioBus write out of bounds at {offset:#x}"
        );
        self.regs[offset / 4] = value;
    }

    fn aperture_bytes(&self) -> usize {
        WORDS * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmio_decorators_compose_and_track_counts_and_read_only_protection() {
        let mut raw = FakeMmioBus::<16>::new();
        raw.seed(0x04, 0xdead_beef);

        let mut ro = ReadOnlyMmioBus::new(CountedMmioBus::new(BoundedMmioBus::new(raw, 0x40)));
        assert_eq!(ro.read_u32(0x04), 0xdead_beef);
        ro.write_u32(0x04, 0x1234_5678);
        assert_eq!(ro.dropped_writes(), 1);
        assert_eq!(ro.read_u32(0x04), 0xdead_beef);
        assert_eq!(ro.origin().read_count(), 2);
        assert_eq!(ro.origin().write_count(), 0);
    }

    #[test]
    #[should_panic(expected = "exceeds aperture")]
    fn bounded_mmio_bus_fails_fast_out_of_bounds() {
        let bus = BoundedMmioBus::new(FakeMmioBus::<16>::new(), 0x10);
        let _ = bus.read_u32(0x10);
    }
}
