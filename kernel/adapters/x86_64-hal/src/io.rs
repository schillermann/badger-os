//! Hardware-blind x86_64 Port I/O ([`PortBus`]) and MMIO ([`MmioBus`]) contracts,
//! composable *Elegant Objects* decorators, and deterministic `Fk*` test fakes.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use core::fmt;

/// Typed I/O bus fault emitted when a bounded port or MMIO access violates alignment or range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusFault {
    /// Port or MMIO offset fell outside the permitted hardware window.
    OutOfRange,
    /// MMIO offset was not naturally aligned (4-byte or 8-byte).
    Unaligned,
    /// Write targeted a read-only bus view.
    ReadOnly,
}

impl fmt::Display for BusFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange => f.write_str("x86_64 I/O access out of range"),
            Self::Unaligned => f.write_str("x86_64 MMIO access unaligned"),
            Self::ReadOnly => f.write_str("x86_64 bus view is read-only"),
        }
    }
}

/// x86_64 I/O port bus contract (`inb`/`outb`/`outw`/`inl`/`outl`, strictly 5 methods).
pub trait PortBus {
    /// Reads one byte from I/O `port`.
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault>;

    /// Writes one byte to I/O `port`.
    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault>;

    /// Writes a 16-bit word to I/O `port` (`outw`, e.g. ACPI `PM1a_CNT`).
    fn write_u16(&mut self, port: u16, value: u16) -> Result<(), BusFault> {
        self.write_u8(port, value as u8)?;
        self.write_u8(
            port.checked_add(1).ok_or(BusFault::OutOfRange)?,
            (value >> 8) as u8,
        )
    }

    /// Reads a 32-bit word from I/O `port`.
    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault>;

    /// Writes a 32-bit word to I/O `port`.
    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault>;
}

impl<P: PortBus + ?Sized> PortBus for &mut P {
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
        (**self).read_u8(port)
    }

    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
        (**self).write_u8(port, value)
    }

    fn write_u16(&mut self, port: u16, value: u16) -> Result<(), BusFault> {
        (**self).write_u16(port, value)
    }

    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
        (**self).read_u32(port)
    }

    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
        (**self).write_u32(port, value)
    }
}

/// Immutable `(port, value)` slot stored inside [`FakePortBus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PortSlot {
    port: u16,
    value: u32,
}

impl PortSlot {
    const fn new(port: u16, value: u32) -> Self {
        Self { port, value }
    }
}

/// Deterministic fake [`PortBus`] backed by fixed-capacity register slots for host tests.
pub struct FakePortBus<const SLOTS: usize = 32> {
    slots: [Option<PortSlot>; SLOTS],
    tx_log: [u8; 64],
    tx_len: usize,
}

impl<const SLOTS: usize> FakePortBus<SLOTS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; SLOTS],
            tx_log: [0; 64],
            tx_len: 0,
        }
    }

    /// Preloads `value` at `port` for subsequent reads.
    pub fn preload(&mut self, port: u16, value: u32) {
        let mut i = 0;
        while i < SLOTS {
            if let Some(slot) = self.slots[i] {
                if slot.port == port {
                    self.slots[i] = Some(PortSlot::new(port, value));
                    return;
                }
            }
            i += 1;
        }
        let mut j = 0;
        while j < SLOTS {
            if self.slots[j].is_none() {
                self.slots[j] = Some(PortSlot::new(port, value));
                return;
            }
            j += 1;
        }
    }

    /// Returns bytes written via `write_u8` in order.
    #[must_use]
    pub fn written_bytes(&self) -> &[u8] {
        &self.tx_log[..self.tx_len]
    }

    fn find(&self, port: u16) -> Option<u32> {
        let mut i = 0;
        while i < SLOTS {
            if let Some(slot) = self.slots[i] {
                if slot.port == port {
                    return Some(slot.value);
                }
            }
            i += 1;
        }
        None
    }
}

impl<const SLOTS: usize> Default for FakePortBus<SLOTS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SLOTS: usize> PortBus for FakePortBus<SLOTS> {
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
        Ok(self.find(port).map_or(0, |value| value as u8))
    }

    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
        self.preload(port, u32::from(value));
        if self.tx_len < self.tx_log.len() {
            self.tx_log[self.tx_len] = value;
            self.tx_len += 1;
        }
        Ok(())
    }

    fn write_u16(&mut self, port: u16, value: u16) -> Result<(), BusFault> {
        self.preload(port, u32::from(value));
        Ok(())
    }

    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
        Ok(self.find(port).unwrap_or(0))
    }

    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
        self.preload(port, value);
        Ok(())
    }
}

/// [`PortBus`] decorator confining all port accesses to `[base, base + span)`.
pub struct BoundedPortBus<B> {
    origin: B,
    base: u16,
    span: u16,
}

impl<B> BoundedPortBus<B> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: B, base: u16, span: u16) -> Self {
        Self { origin, base, span }
    }

    const fn check_port(&self, port: u16, width: u16) -> Result<(), BusFault> {
        if port < self.base {
            return Err(BusFault::OutOfRange);
        }
        let offset = port - self.base;
        match offset.checked_add(width) {
            Some(end) if end <= self.span => Ok(()),
            _ => Err(BusFault::OutOfRange),
        }
    }
}

impl<B: PortBus> PortBus for BoundedPortBus<B> {
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
        self.check_port(port, 1)?;
        self.origin.read_u8(port)
    }

    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
        self.check_port(port, 1)?;
        self.origin.write_u8(port, value)
    }

    fn write_u16(&mut self, port: u16, value: u16) -> Result<(), BusFault> {
        self.check_port(port, 2)?;
        self.origin.write_u16(port, value)
    }

    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
        self.check_port(port, 4)?;
        self.origin.read_u32(port)
    }

    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
        self.check_port(port, 4)?;
        self.origin.write_u32(port, value)
    }
}

/// [`PortBus`] decorator counting reads and writes without modifying bus semantics.
pub struct CountedPortBus<B> {
    origin: B,
    reads: u64,
    writes: u64,
}

impl<B> CountedPortBus<B> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self {
            origin,
            reads: 0,
            writes: 0,
        }
    }

    /// Total successful port reads observed.
    #[must_use]
    pub const fn reads(&self) -> u64 {
        self.reads
    }

    /// Total successful port writes observed.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Borrows the underlying [`PortBus`].
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.origin
    }
}

impl<B: PortBus> PortBus for CountedPortBus<B> {
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
        let value = self.origin.read_u8(port)?;
        self.reads = self.reads.saturating_add(1);
        Ok(value)
    }

    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
        self.origin.write_u8(port, value)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }

    fn write_u16(&mut self, port: u16, value: u16) -> Result<(), BusFault> {
        self.origin.write_u16(port, value)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }

    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
        let value = self.origin.read_u32(port)?;
        self.reads = self.reads.saturating_add(1);
        Ok(value)
    }

    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
        self.origin.write_u32(port, value)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }
}

/// x86_64 memory-mapped I/O bus contract for Local APIC, I/O APIC, and VT-d/AMD-Vi registers.
pub trait MmioBus {
    /// Reads a 32-bit little-endian register at byte `offset`.
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault>;

    /// Writes a 32-bit little-endian register at byte `offset`.
    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault>;

    /// Reads a 64-bit little-endian register at byte `offset`.
    fn read_u64(&self, offset: usize) -> Result<u64, BusFault>;

    /// Writes a 64-bit little-endian register at byte `offset`.
    fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault>;
}

impl<M: MmioBus + ?Sized> MmioBus for &mut M {
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
        (**self).read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
        (**self).write_u32(offset, value)
    }

    fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
        (**self).read_u64(offset)
    }

    fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
        (**self).write_u64(offset, value)
    }
}

/// Deterministic zero-heap fake [`MmioBus`] storing `WORDS` 32-bit register slots.
pub struct FakeMmioBus<const WORDS: usize = 256> {
    words: [u32; WORDS],
}

impl<const WORDS: usize> FakeMmioBus<WORDS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self { words: [0; WORDS] }
    }

    /// Directly inspects a 32-bit register at byte `offset` in tests.
    #[must_use]
    pub const fn peek_u32(&self, offset: usize) -> u32 {
        let idx = offset / 4;
        if idx < WORDS {
            self.words[idx]
        } else {
            0
        }
    }
}

impl<const WORDS: usize> Default for FakeMmioBus<WORDS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const WORDS: usize> MmioBus for FakeMmioBus<WORDS> {
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
        if (offset & 3) != 0 {
            return Err(BusFault::Unaligned);
        }
        let idx = offset / 4;
        if idx >= WORDS {
            return Err(BusFault::OutOfRange);
        }
        Ok(self.words[idx])
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
        if (offset & 3) != 0 {
            return Err(BusFault::Unaligned);
        }
        let idx = offset / 4;
        if idx >= WORDS {
            return Err(BusFault::OutOfRange);
        }
        self.words[idx] = value;
        Ok(())
    }

    fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
        if (offset & 7) != 0 {
            return Err(BusFault::Unaligned);
        }
        let lo = u64::from(self.read_u32(offset)?);
        let hi = u64::from(self.read_u32(offset + 4)?);
        Ok(lo | (hi << 32))
    }

    fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
        if (offset & 7) != 0 {
            return Err(BusFault::Unaligned);
        }
        self.write_u32(offset, value as u32)?;
        self.write_u32(offset + 4, (value >> 32) as u32)
    }
}

/// [`MmioBus`] decorator confining accesses to `[0, span_bytes)` with natural alignment checks.
pub struct BoundedMmio<B> {
    origin: B,
    span_bytes: usize,
}

impl<B> BoundedMmio<B> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: B, span_bytes: usize) -> Self {
        Self { origin, span_bytes }
    }

    const fn check(&self, offset: usize, width: usize) -> Result<(), BusFault> {
        if (offset & (width - 1)) != 0 {
            return Err(BusFault::Unaligned);
        }
        match offset.checked_add(width) {
            Some(end) if end <= self.span_bytes => Ok(()),
            _ => Err(BusFault::OutOfRange),
        }
    }
}

impl<B: MmioBus> MmioBus for BoundedMmio<B> {
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
        self.check(offset, 4)?;
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
        self.check(offset, 4)?;
        self.origin.write_u32(offset, value)
    }

    fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
        self.check(offset, 8)?;
        self.origin.read_u64(offset)
    }

    fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
        self.check(offset, 8)?;
        self.origin.write_u64(offset, value)
    }
}

/// [`MmioBus`] decorator rejecting all writes while allowing read-only register inspection.
pub struct ReadOnlyMmio<B> {
    origin: B,
}

impl<B> ReadOnlyMmio<B> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self { origin }
    }
}

impl<B: MmioBus> MmioBus for ReadOnlyMmio<B> {
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, _offset: usize, _value: u32) -> Result<(), BusFault> {
        Err(BusFault::ReadOnly)
    }

    fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
        self.origin.read_u64(offset)
    }

    fn write_u64(&mut self, _offset: usize, _value: u64) -> Result<(), BusFault> {
        Err(BusFault::ReadOnly)
    }
}

/// [`MmioBus`] decorator counting writes performed against an underlying register bank.
pub struct CountedMmio<B> {
    origin: B,
    writes: u64,
}

impl<B> CountedMmio<B> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self { origin, writes: 0 }
    }

    /// Total successful MMIO writes observed.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Borrows the wrapped [`MmioBus`].
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.origin
    }
}

impl<B: MmioBus> MmioBus for CountedMmio<B> {
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
        self.origin.write_u32(offset, value)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }

    fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
        self.origin.read_u64(offset)
    }

    fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
        self.origin.write_u64(offset, value)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_and_counted_port_bus_confines_range_and_tracks_io() {
        let mut bus = CountedPortBus::new(BoundedPortBus::new(FakePortBus::<8>::new(), 0x3F8, 8));
        bus.write_u8(0x3F8, b'A').unwrap();
        assert_eq!(bus.read_u8(0x3F8).unwrap(), b'A');
        assert_eq!(bus.write_u8(0x400, b'X'), Err(BusFault::OutOfRange));
        assert_eq!(bus.reads(), 1);
        assert_eq!(bus.writes(), 1);
    }

    #[test]
    fn bounded_and_readonly_mmio_enforce_alignment_bounds_and_immutability() {
        let mut mmio = CountedMmio::new(BoundedMmio::new(FakeMmioBus::<16>::new(), 64));
        mmio.write_u64(8, 0x1122_3344_5566_7788).unwrap();
        assert_eq!(mmio.read_u64(8).unwrap(), 0x1122_3344_5566_7788);
        assert_eq!(mmio.read_u32(2), Err(BusFault::Unaligned));
        assert_eq!(mmio.write_u32(64, 1), Err(BusFault::OutOfRange));
        assert_eq!(mmio.writes(), 1);

        let mut ro = ReadOnlyMmio::new(mmio);
        assert_eq!(ro.read_u32(8).unwrap(), 0x5566_7788);
        assert_eq!(ro.write_u32(8, 0), Err(BusFault::ReadOnly));
    }
}
