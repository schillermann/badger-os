#![forbid(unsafe_code)]

use core::fmt;

use badger_abi::PageBuffer;

use crate::types::{CACHE_LINE_SIZE, PAGE_SIZE};

/// Backing byte storage for a DMA buffer with compile-time cache-line or page alignment guarantees.
///
/// Every implementor guarantees `ALIGNMENT >= CACHE_LINE_SIZE` (`64` bytes) and
/// `CAPACITY % CACHE_LINE_SIZE == 0` so non-coherent ARM DMA cache maintenance never
/// straddles neighboring Rust allocations.
pub trait DmaStorage {
    /// Hardware alignment in bytes (`>= 64`).
    const ALIGNMENT: usize;

    /// Total capacity in bytes (non-zero multiple of `64`).
    const CAPACITY: usize;

    /// Borrows the underlying byte slice immutably.
    fn as_bytes(&self) -> &[u8];

    /// Borrows the underlying byte slice mutably.
    fn as_bytes_mut(&mut self) -> &mut [u8];

    /// Zeroes all bytes in storage so prior or aborted DMA payloads cannot leak.
    fn scrub(&mut self);
}

/// 64-byte cache-line-aligned fixed-size DMA backing buffer (`N` must be a non-zero multiple of `64`).
///
/// Enforces cache-line isolation at compile time via `#[repr(C, align(64))]` and a `const`
/// granularity assertion, eliminating false sharing during non-coherent DMA cache invalidations.
#[repr(C, align(64))]
pub struct CacheLineBuf<const N: usize> {
    bytes: [u8; N],
}

impl<const N: usize> CacheLineBuf<N> {
    const ASSERT_CACHE_LINE_GRANULARITY: () = {
        assert!(N > 0, "CacheLineBuf capacity must be non-zero");
        assert!(
            N.is_multiple_of(CACHE_LINE_SIZE),
            "CacheLineBuf capacity must be a multiple of CACHE_LINE_SIZE (64 bytes)"
        );
    };

    /// Primary code-free constructor allocating a zeroed, 64-byte-aligned buffer.
    #[must_use]
    pub const fn zeroed() -> Self {
        let () = Self::ASSERT_CACHE_LINE_GRANULARITY;
        Self { bytes: [0; N] }
    }

    /// Returns the fixed byte capacity `N`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }
}

impl<const N: usize> Default for CacheLineBuf<N> {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl<const N: usize> fmt::Debug for CacheLineBuf<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CacheLineBuf({N}B, align={CACHE_LINE_SIZE})")
    }
}

impl<const N: usize> DmaStorage for CacheLineBuf<N> {
    const ALIGNMENT: usize = CACHE_LINE_SIZE;
    const CAPACITY: usize = N;

    fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }

    fn scrub(&mut self) {
        self.bytes.fill(0);
    }
}

/// 4 KiB page-aligned DMA backing buffer wrapping [`badger_abi::PageBuffer`].
///
/// Guarantees both 4096-byte MMU/IOMMU page alignment and 64-byte cache-line isolation.
#[repr(C, align(4096))]
pub struct DmaPage {
    buffer: PageBuffer,
}

impl DmaPage {
    /// Primary code-free constructor wrapping an existing 4 KiB-aligned [`PageBuffer`].
    #[must_use]
    pub const fn from_page_buffer(buffer: PageBuffer) -> Self {
        Self { buffer }
    }

    /// Secondary constructor allocating a zeroed 4 KiB-aligned DMA page.
    #[must_use]
    pub const fn zeroed() -> Self {
        Self::from_page_buffer(PageBuffer::zeroed())
    }

    /// Consumes this DMA page and yields the underlying [`PageBuffer`].
    #[must_use]
    pub fn into_page_buffer(self) -> PageBuffer {
        self.buffer
    }
}

impl Default for DmaPage {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for DmaPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DmaPage({PAGE_SIZE}B, align={PAGE_SIZE})")
    }
}

impl DmaStorage for DmaPage {
    const ALIGNMENT: usize = PAGE_SIZE;
    const CAPACITY: usize = PAGE_SIZE;

    fn as_bytes(&self) -> &[u8] {
        self.buffer.as_bytes()
    }

    fn as_bytes_mut(&mut self) -> &mut [u8] {
        self.buffer.as_bytes_mut()
    }

    fn scrub(&mut self) {
        self.buffer.scrub();
    }
}

#[cfg(test)]
mod tests {
    use core::mem::{align_of, size_of};

    use super::*;

    #[test]
    fn cache_line_buf_and_dma_page_guarantee_hardware_alignment_and_scrubbing() {
        assert_eq!(align_of::<CacheLineBuf<64>>(), CACHE_LINE_SIZE);
        assert_eq!(size_of::<CacheLineBuf<64>>(), 64);
        assert_eq!(align_of::<CacheLineBuf<256>>(), CACHE_LINE_SIZE);
        assert_eq!(size_of::<CacheLineBuf<256>>(), 256);

        assert_eq!(align_of::<DmaPage>(), PAGE_SIZE);
        assert_eq!(size_of::<DmaPage>(), PAGE_SIZE);

        let mut line = CacheLineBuf::<128>::zeroed();
        assert_eq!((line.as_bytes().as_ptr() as usize) % CACHE_LINE_SIZE, 0);
        line.as_bytes_mut()[0] = 0xAA;
        line.as_bytes_mut()[127] = 0x55;
        line.scrub();
        assert!(line.as_bytes().iter().all(|&b| b == 0));

        let mut page = DmaPage::zeroed();
        assert_eq!((page.as_bytes().as_ptr() as usize) % PAGE_SIZE, 0);
        page.as_bytes_mut()[4095] = 0xFF;
        page.scrub();
        assert!(page.as_bytes().iter().all(|&b| b == 0));
    }
}
