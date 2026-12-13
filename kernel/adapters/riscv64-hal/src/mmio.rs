//! Byte- and word-addressed MMIO register bus contract and Elegant Objects decorators for
//! RISC-V 64 peripherals (NS16550A UART, PLIC, CLINT, VirtIO MMIO).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use core::fmt;

/// Typed failure returned by guarded [`MmioBus`] decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MmioFault {
    /// Register offset + access width exceeds the configured MMIO aperture.
    OutOfBounds,
    /// Multi-byte register offset is not aligned to the access width.
    UnalignedOffset,
    /// Write attempted through a read-only MMIO decorator.
    WriteForbidden,
}

impl fmt::Display for MmioFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds => f.write_str("mmio register offset out of aperture bounds"),
            Self::UnalignedOffset => f.write_str("mmio register offset misaligned"),
            Self::WriteForbidden => f.write_str("write rejected by read-only mmio bus"),
        }
    }
}

/// Hardware-blind MMIO register bus contract (`<= 4` methods per *Elegant Objects* §3.1).
///
/// Concrete silicon adapters implement volatile register loads/stores; host unit tests inject
/// [`FakeMmioBus`]; security and observability compose via [`BoundedMmio`], [`ReadOnlyMmio`], and
/// [`CountedMmio`].
pub trait MmioBus {
    /// Reads an 8-bit register at `offset` bytes from the aperture base.
    fn read_u8(&self, offset: usize) -> Result<u8, MmioFault>;

    /// Writes an 8-bit `value` to the register at `offset` bytes from the aperture base.
    fn write_u8(&mut self, offset: usize, value: u8) -> Result<(), MmioFault>;

    /// Reads a 32-bit little-endian register at 4-byte-aligned `offset`.
    fn read_u32(&self, offset: usize) -> Result<u32, MmioFault>;

    /// Writes a 32-bit little-endian `value` to 4-byte-aligned `offset`.
    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), MmioFault>;
}

impl<B: MmioBus + ?Sized> MmioBus for &mut B {
    fn read_u8(&self, offset: usize) -> Result<u8, MmioFault> {
        (**self).read_u8(offset)
    }

    fn write_u8(&mut self, offset: usize, value: u8) -> Result<(), MmioFault> {
        (**self).write_u8(offset, value)
    }

    fn read_u32(&self, offset: usize) -> Result<u32, MmioFault> {
        (**self).read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), MmioFault> {
        (**self).write_u32(offset, value)
    }
}

/// [`MmioBus`] decorator enforcing strict aperture size bounds and natural register alignment.
#[derive(Clone, Copy, Debug)]
pub struct BoundedMmio<B> {
    origin: B,
    span_bytes: usize,
}

impl<B> BoundedMmio<B> {
    /// Code-free primary constructor wrapping `origin` within `[0 .. span_bytes)`.
    #[must_use]
    pub const fn new(origin: B, span_bytes: usize) -> Self {
        Self { origin, span_bytes }
    }

    /// Returns the configured byte span of this aperture.
    #[must_use]
    pub const fn span_bytes(&self) -> usize {
        self.span_bytes
    }

    /// Borrows the wrapped origin bus.
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.origin
    }

    /// Mutably borrows the wrapped origin bus.
    pub fn inner_mut(&mut self) -> &mut B {
        &mut self.origin
    }

    const fn check_u8(&self, offset: usize) -> Result<(), MmioFault> {
        if offset >= self.span_bytes {
            Err(MmioFault::OutOfBounds)
        } else {
            Ok(())
        }
    }

    const fn check_u32(&self, offset: usize) -> Result<(), MmioFault> {
        if !offset.is_multiple_of(4) {
            return Err(MmioFault::UnalignedOffset);
        }
        match offset.checked_add(4) {
            Some(end) if end <= self.span_bytes => Ok(()),
            _ => Err(MmioFault::OutOfBounds),
        }
    }
}

impl<B: MmioBus> MmioBus for BoundedMmio<B> {
    fn read_u8(&self, offset: usize) -> Result<u8, MmioFault> {
        self.check_u8(offset)?;
        self.origin.read_u8(offset)
    }

    fn write_u8(&mut self, offset: usize, value: u8) -> Result<(), MmioFault> {
        self.check_u8(offset)?;
        self.origin.write_u8(offset, value)
    }

    fn read_u32(&self, offset: usize) -> Result<u32, MmioFault> {
        self.check_u32(offset)?;
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), MmioFault> {
        self.check_u32(offset)?;
        self.origin.write_u32(offset, value)
    }
}

/// [`MmioBus`] decorator denying all register writes while permitting reads.
#[derive(Clone, Copy, Debug)]
pub struct ReadOnlyMmio<B> {
    origin: B,
}

impl<B> ReadOnlyMmio<B> {
    /// Code-free primary constructor wrapping `origin` as read-only.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self { origin }
    }
}

impl<B: MmioBus> MmioBus for ReadOnlyMmio<B> {
    fn read_u8(&self, offset: usize) -> Result<u8, MmioFault> {
        self.origin.read_u8(offset)
    }

    fn write_u8(&mut self, _offset: usize, _value: u8) -> Result<(), MmioFault> {
        Err(MmioFault::WriteForbidden)
    }

    fn read_u32(&self, offset: usize) -> Result<u32, MmioFault> {
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, _offset: usize, _value: u32) -> Result<(), MmioFault> {
        Err(MmioFault::WriteForbidden)
    }
}

/// [`MmioBus`] telemetry decorator counting write operations performed through the bus.
#[derive(Clone, Copy, Debug)]
pub struct CountedMmio<B> {
    origin: B,
    writes: u64,
}

impl<B> CountedMmio<B> {
    /// Code-free primary constructor wrapping `origin` with a zeroed write counter.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self { origin, writes: 0 }
    }

    /// Returns the total number of successful 8-bit and 32-bit writes observed.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Borrows the wrapped origin bus.
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.origin
    }

    /// Mutably borrows the wrapped origin bus.
    pub fn inner_mut(&mut self) -> &mut B {
        &mut self.origin
    }
}

impl<B: MmioBus> MmioBus for CountedMmio<B> {
    fn read_u8(&self, offset: usize) -> Result<u8, MmioFault> {
        self.origin.read_u8(offset)
    }

    fn write_u8(&mut self, offset: usize, value: u8) -> Result<(), MmioFault> {
        self.origin.write_u8(offset, value)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }

    fn read_u32(&self, offset: usize) -> Result<u32, MmioFault> {
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), MmioFault> {
        self.origin.write_u32(offset, value)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }
}

/// Deterministic in-memory fake [`MmioBus`] backed by a fixed byte array for host unit tests.
#[derive(Clone, Debug)]
pub struct FakeMmioBus<const BYTES: usize> {
    storage: [u8; BYTES],
}

impl<const BYTES: usize> FakeMmioBus<BYTES> {
    /// Code-free primary constructor backed by a zeroed register bank.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            storage: [0_u8; BYTES],
        }
    }

    /// Exposes the raw backing byte slice for test assertions.
    #[must_use]
    pub const fn bytes(&self) -> &[u8; BYTES] {
        &self.storage
    }

    /// Mutably exposes the raw backing byte slice for seeding hardware status bits.
    pub fn bytes_mut(&mut self) -> &mut [u8; BYTES] {
        &mut self.storage
    }
}

impl<const BYTES: usize> Default for FakeMmioBus<BYTES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const BYTES: usize> MmioBus for FakeMmioBus<BYTES> {
    fn read_u8(&self, offset: usize) -> Result<u8, MmioFault> {
        self.storage
            .get(offset)
            .copied()
            .ok_or(MmioFault::OutOfBounds)
    }

    fn write_u8(&mut self, offset: usize, value: u8) -> Result<(), MmioFault> {
        let slot = self.storage.get_mut(offset).ok_or(MmioFault::OutOfBounds)?;
        *slot = value;
        Ok(())
    }

    fn read_u32(&self, offset: usize) -> Result<u32, MmioFault> {
        if !offset.is_multiple_of(4) {
            return Err(MmioFault::UnalignedOffset);
        }
        let end = offset.checked_add(4).ok_or(MmioFault::OutOfBounds)?;
        if end > BYTES {
            return Err(MmioFault::OutOfBounds);
        }
        Ok(u32::from_le_bytes([
            self.storage[offset],
            self.storage[offset + 1],
            self.storage[offset + 2],
            self.storage[offset + 3],
        ]))
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), MmioFault> {
        if !offset.is_multiple_of(4) {
            return Err(MmioFault::UnalignedOffset);
        }
        let end = offset.checked_add(4).ok_or(MmioFault::OutOfBounds)?;
        if end > BYTES {
            return Err(MmioFault::OutOfBounds);
        }
        let bytes = value.to_le_bytes();
        self.storage[offset..end].copy_from_slice(&bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_and_counted_mmio_enforce_alignment_bounds_and_count_writes() {
        let mut bus = CountedMmio::new(BoundedMmio::new(FakeMmioBus::<16>::new(), 12));
        bus.write_u32(0, 0x1122_3344).unwrap();
        bus.write_u8(8, 0xab).unwrap();
        assert_eq!(bus.read_u32(0).unwrap(), 0x1122_3344);
        assert_eq!(bus.read_u8(8).unwrap(), 0xab);
        assert_eq!(bus.writes(), 2);

        assert_eq!(bus.write_u32(2, 0), Err(MmioFault::UnalignedOffset));
        assert_eq!(bus.write_u32(12, 0), Err(MmioFault::OutOfBounds));
        assert_eq!(bus.read_u8(12), Err(MmioFault::OutOfBounds));
        assert_eq!(bus.writes(), 2);
    }

    #[test]
    fn read_only_mmio_blocks_writes_while_preserving_reads() {
        let mut raw = FakeMmioBus::<8>::new();
        raw.write_u32(0, 0xdead_beef).unwrap();
        let mut ro = ReadOnlyMmio::new(raw);
        assert_eq!(ro.read_u32(0).unwrap(), 0xdead_beef);
        assert_eq!(ro.write_u8(0, 1), Err(MmioFault::WriteForbidden));
        assert_eq!(ro.write_u32(0, 1), Err(MmioFault::WriteForbidden));
    }
}
