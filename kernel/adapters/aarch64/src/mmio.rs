use core::fmt;

/// Bounded MMIO peripheral aperture encapsulating aligned volatile 32-bit register access.
///
/// Enforces alignment and aperture bounds (`offset + 4 <= size`) on every access,
/// mirroring the future `MmioCap` confinement model.
#[derive(Clone, Copy)]
pub struct MmioRegion {
    base: usize,
    size: usize,
}

impl MmioRegion {
    /// Constructs an MMIO aperture `[base, base + size)`.
    pub const fn new(base: usize, size: usize) -> Self {
        Self { base, size }
    }

    fn validate_u32_offset(self, byte_offset: usize) {
        assert!(
            byte_offset.is_multiple_of(4),
            "unaligned 32-bit MMIO register offset"
        );
        assert!(
            byte_offset.saturating_add(4) <= self.size,
            "MMIO register offset exceeds region bounds"
        );
    }

    /// Performs a bounds-checked volatile 32-bit read at `base + byte_offset`.
    ///
    /// # Safety
    /// Caller must ensure `[base, base + size)` maps to valid peripheral MMIO memory.
    pub unsafe fn read_u32(self, byte_offset: usize) -> u32 {
        self.validate_u32_offset(byte_offset);
        let reg = (self.base + byte_offset) as *const u32;
        // SAFETY: `validate_u32_offset` guarantees 4-byte alignment and `[base, base + size)`
        // bounds; the caller upholds that this aperture maps valid device MMIO registers.
        unsafe { core::ptr::read_volatile(reg) }
    }

    /// Performs a bounds-checked volatile 32-bit write at `base + byte_offset`.
    ///
    /// # Safety
    /// Caller must ensure `[base, base + size)` maps to valid peripheral MMIO memory.
    pub unsafe fn write_u32(self, byte_offset: usize, value: u32) {
        self.validate_u32_offset(byte_offset);
        let reg = (self.base + byte_offset) as *mut u32;
        // SAFETY: `validate_u32_offset` guarantees 4-byte alignment and `[base, base + size)`
        // bounds; the caller upholds that this aperture maps valid device MMIO registers.
        unsafe { core::ptr::write_volatile(reg, value) }
    }
}

impl fmt::Display for MmioRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}..{:#010x}", self.base, self.base + self.size)
    }
}
