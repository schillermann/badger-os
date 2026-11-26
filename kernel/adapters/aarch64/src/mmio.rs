use core::fmt;

use badger_core::{
    DomainId, FrameAddress, Mmu, PageAccess, PageMapping, PlatformFault, VirtualPage,
};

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

    /// Maps every 4 KiB page of this aperture into [`DomainId::KERNEL`] as [`PageAccess::DeviceMmio`].
    pub fn map_into_kernel<M: Mmu>(
        self,
        mmu: &mut M,
        virt_offset: u64,
    ) -> Result<(), PlatformFault> {
        assert!(
            self.size > 0 && self.size.is_multiple_of(4096),
            "MMIO aperture size must be a non-zero multiple of 4 KiB"
        );
        let base_vaddr = self.base as u64;
        assert!(
            base_vaddr >= virt_offset,
            "kernel MMIO aperture must reside in higher-half virtual space"
        );
        let pages = self.size / 4096;
        for step in 0..pages {
            let vaddr = base_vaddr + (step as u64) * 4096;
            let paddr = vaddr - virt_offset;
            let page =
                VirtualPage::from_aligned(vaddr).ok_or(PlatformFault::InvalidVirtualAddress)?;
            let frame =
                FrameAddress::from_aligned(paddr).ok_or(PlatformFault::InvalidVirtualAddress)?;
            mmu.map(PageMapping::new(
                DomainId::KERNEL,
                page,
                frame,
                PageAccess::DeviceMmio,
            ))?;
        }
        Ok(())
    }
}

impl fmt::Display for MmioRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}..{:#010x}", self.base, self.base + self.size)
    }
}
