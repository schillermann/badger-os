//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap physical RAM frame reservation ledger
//! ([`PhysicalFrameLedger`], [`PhysicalSpan`], [`AddressPreference`]) preventing bare-metal DMA
//! drivers (`AHCI`, `xHCI`) and dynamic double-buffered display planes from ever claiming
//! overlapping `ConventionalRam` frames (`R3`, `R8`, `R14`, `R16`).

#![forbid(unsafe_code)]

use crate::pte::PAGE_BYTES;
use crate::uefi::{UefiBoot, UefiMemoryKind};

/// Minimum physical base for physical RAM reservations (`1 MiB`).
const MIN_PHYS_BASE: u64 = 0x0010_0000;
/// Preferred low physical base (`16 MiB`, clear of legacy ISA/BIOS holes).
const PREFERRED_LOW_BASE: u64 = 0x0100_0000;
/// Exclusive 32-bit physical address ceiling (`4 GiB`).
const LOW_32BIT_CEILING: u64 = 1u64 << 32;

/// Physical address placement preference for [`PhysicalFrameLedger`] reservations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressPreference {
    /// Prefer `16 MiB..4 GiB` (then `1 MiB..4 GiB`, then `>= 4 GiB`) for 32-bit-capable bus-master
    /// DMA engines (`AHCI`, `xHCI`).
    Dma32Preferred,
    /// Prefer `>= 4 GiB` high RAM first (then `16 MiB..4 GiB`, then `1 MiB..4 GiB`) for CPU-only
    /// offscreen buffers (such as double-buffered framebuffer shadow planes) so `< 4 GiB` DMA RAM
    /// stays available for bus-master hardware.
    HighRamPreferred,
}

/// Immutable, non-empty, 4-KiB-aligned half-open physical byte interval `[base, base + len)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalSpan {
    base: u64,
    len: u64,
}

impl PhysicalSpan {
    /// Empty sentinel span used solely to initialize fixed-size reservation tables.
    pub const EMPTY: Self = Self { base: 0, len: 0 };

    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(base: u64, len: u64) -> Self {
        Self { base, len }
    }

    /// Physical start address in bytes.
    #[must_use]
    pub const fn base(self) -> u64 {
        self.base
    }

    /// Span length in bytes.
    #[must_use]
    pub const fn len(self) -> u64 {
        self.len
    }

    /// Returns `true` when `len == 0`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Exclusive physical end address (`base + len`), returning `None` on overflow.
    #[must_use]
    pub const fn end(self) -> Option<u64> {
        self.base.checked_add(self.len)
    }

    /// Returns `true` when `self` overlaps the half-open physical interval `[start, end)`.
    #[must_use]
    pub const fn overlaps(self, start: u64, end: u64) -> bool {
        match self.end() {
            Some(self_end) => self.base < end && start < self_end,
            None => false,
        }
    }
}

/// Pure `#![forbid(unsafe_code)]`, zero-heap ledger tracking exclusive physical RAM spans claimed
/// from a [`UefiBoot`] memory map (`R8`, `R14`, `R16`).
#[derive(Clone, Copy, Debug)]
pub struct PhysicalFrameLedger<const MAX_SPANS: usize = 16> {
    spans: [PhysicalSpan; MAX_SPANS],
    count: usize,
}

impl<const MAX_SPANS: usize> Default for PhysicalFrameLedger<MAX_SPANS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_SPANS: usize> PhysicalFrameLedger<MAX_SPANS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            spans: [PhysicalSpan::EMPTY; MAX_SPANS],
            count: 0,
        }
    }

    /// Number of currently reserved physical spans.
    #[must_use]
    pub const fn reserved_count(&self) -> usize {
        self.count
    }

    /// Claims one contiguous, 4-KiB-aligned physical span of `frame_count` pages from `boot_info`.
    pub fn claim<const R: usize>(
        &mut self,
        boot_info: &UefiBoot<R>,
        frame_count: u64,
        preference: AddressPreference,
    ) -> Option<PhysicalSpan> {
        let [span] = self.claim_many::<1, R>(boot_info, frame_count, preference)?;
        Some(span)
    }

    /// Atomically claims `N` disjoint, 4-KiB-aligned physical spans of `frame_count` pages each.
    ///
    /// Either all `N` spans are committed or none are reserved (zero slot leaks on OOM).
    pub fn claim_many<const N: usize, const R: usize>(
        &mut self,
        boot_info: &UefiBoot<R>,
        frame_count: u64,
        preference: AddressPreference,
    ) -> Option<[PhysicalSpan; N]> {
        let span_bytes = frame_count.checked_mul(PAGE_BYTES)?;
        if span_bytes == 0 || N == 0 || self.count.checked_add(N)? > MAX_SPANS {
            return None;
        }
        let original_count = self.count;
        let mut out = [PhysicalSpan::EMPTY; N];
        for slot in &mut out {
            let Some(span) = self.find_unclaimed_span(boot_info, span_bytes, preference) else {
                for idx in original_count..self.count {
                    self.spans[idx] = PhysicalSpan::EMPTY;
                }
                self.count = original_count;
                return None;
            };
            self.spans[self.count] = span;
            self.count += 1;
            *slot = span;
        }
        Some(out)
    }

    /// Releases a previously claimed [`PhysicalSpan`], reclaiming its ledger slot.
    pub fn release(&mut self, span: PhysicalSpan) -> bool {
        let mut idx = 0;
        while idx < self.count {
            if self.spans[idx] == span {
                self.count -= 1;
                self.spans[idx] = self.spans[self.count];
                self.spans[self.count] = PhysicalSpan::EMPTY;
                return true;
            }
            idx += 1;
        }
        false
    }

    fn find_unclaimed_span<const R: usize>(
        &self,
        boot_info: &UefiBoot<R>,
        span_bytes: u64,
        preference: AddressPreference,
    ) -> Option<PhysicalSpan> {
        let claimed = &self.spans[..self.count];
        let mut preferred_low: Option<PhysicalSpan> = None;
        let mut min_low: Option<PhysicalSpan> = None;
        let mut high_64: Option<PhysicalSpan> = None;

        for idx in 0..boot_info.region_count() {
            let Some(region) = boot_info.region(idx) else {
                continue;
            };
            if region.kind() != UefiMemoryKind::ConventionalRam {
                continue;
            }
            let base = region.base().raw();
            let Some(byte_len) = region.page_count().checked_mul(PAGE_BYTES) else {
                continue;
            };
            let Some(end) = base.checked_add(byte_len) else {
                continue;
            };

            if high_64.is_none() {
                high_64 =
                    Self::fit_in_window(base.max(LOW_32BIT_CEILING), end, span_bytes, claimed);
            }
            if preferred_low.is_none() {
                preferred_low = Self::fit_in_window(
                    base.max(PREFERRED_LOW_BASE),
                    end.min(LOW_32BIT_CEILING),
                    span_bytes,
                    claimed,
                );
            }
            if min_low.is_none() {
                min_low = Self::fit_in_window(
                    base.max(MIN_PHYS_BASE),
                    end.min(LOW_32BIT_CEILING),
                    span_bytes,
                    claimed,
                );
            }
        }

        match preference {
            AddressPreference::Dma32Preferred => preferred_low.or(min_low).or(high_64),
            AddressPreference::HighRamPreferred => high_64.or(preferred_low).or(min_low),
        }
    }

    /// Finds the lowest 4-KiB-aligned [`PhysicalSpan`] in `[window_start, window_end)` of length
    /// `span_bytes` that does not overlap any existing span in `claimed`.
    fn fit_in_window(
        window_start: u64,
        window_end: u64,
        span_bytes: u64,
        claimed: &[PhysicalSpan],
    ) -> Option<PhysicalSpan> {
        let mut cursor = window_start.checked_add(PAGE_BYTES - 1)? & !(PAGE_BYTES - 1);
        loop {
            let end = cursor.checked_add(span_bytes)?;
            if end > window_end {
                return None;
            }
            let mut next_after_conflict: Option<u64> = None;
            for existing in claimed {
                if existing.overlaps(cursor, end) {
                    let existing_end = existing.end()?;
                    let aligned_end = existing_end.checked_add(PAGE_BYTES - 1)? & !(PAGE_BYTES - 1);
                    next_after_conflict = Some(match next_after_conflict {
                        Some(prev) => prev.max(aligned_end),
                        None => aligned_end,
                    });
                }
            }
            match next_after_conflict {
                None => return Some(PhysicalSpan::new(cursor, span_bytes)),
                Some(bumped) => cursor = bumped,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uefi::UefiMemoryRegion;
    use badger_core::FrameAddress;

    fn sample_surface_boot() -> UefiBoot<8> {
        UefiBoot::<8>::new(0x000E_0000, None)
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0010_0000).unwrap(),
                128 * 256, // 128 MiB below 4 GiB
                UefiMemoryKind::ConventionalRam,
            ))
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x1_0000_0000).unwrap(),
                1024 * 256, // 1 GiB above 4 GiB
                UefiMemoryKind::ConventionalRam,
            ))
    }

    #[test]
    fn high_ram_preference_keeps_low_32bit_dma_ram_untouched_for_bus_masters() {
        let boot = sample_surface_boot();
        let mut ledger = PhysicalFrameLedger::<16>::new();

        // 2160×1440 shadow planes (~11.86 MiB = 3038 pages each) prefer >= 4 GiB high RAM.
        let [back, presented] = ledger
            .claim_many::<2, 8>(&boot, 3038, AddressPreference::HighRamPreferred)
            .expect("claim 2160x1440 shadow planes");
        assert!(back.base() >= LOW_32BIT_CEILING);
        assert!(presented.base() >= LOW_32BIT_CEILING);
        assert!(!back.overlaps(presented.base(), presented.end().unwrap()));

        // AHCI & xHCI DMA buffers still get prime 16 MiB..4 GiB low physical RAM.
        let ahci = ledger
            .claim(&boot, 16, AddressPreference::Dma32Preferred)
            .expect("claim AHCI DMA");
        let xhci = ledger
            .claim(&boot, 16, AddressPreference::Dma32Preferred)
            .expect("claim xHCI DMA");
        assert_eq!(ahci.base(), PREFERRED_LOW_BASE);
        assert_eq!(xhci.base(), PREFERRED_LOW_BASE + 16 * PAGE_BYTES);
        assert_eq!(ledger.reserved_count(), 4);
    }

    #[test]
    fn high_ram_preference_falls_back_to_low_ram_on_sub_4gib_systems() {
        let eee_pc_boot = UefiBoot::<4>::new(0x000E_0000, None).with_region(UefiMemoryRegion::new(
            FrameAddress::from_aligned(0x0100_0000).unwrap(),
            256 * 256, // 256 MiB below 4 GiB only
            UefiMemoryKind::ConventionalRam,
        ));
        let mut ledger = PhysicalFrameLedger::<8>::new();
        let [back, presented] = ledger
            .claim_many::<2, 4>(&eee_pc_boot, 600, AddressPreference::HighRamPreferred)
            .expect("fallback to <4 GiB on 2 GiB machine");
        assert_eq!(back.base(), 0x0100_0000);
        assert_eq!(presented.base(), 0x0100_0000 + 600 * PAGE_BYTES);
    }

    #[test]
    fn claim_many_rolls_back_atomically_on_oom_and_release_reclaims_slots() {
        let tiny_boot = UefiBoot::<4>::new(0x000E_0000, None).with_region(UefiMemoryRegion::new(
            FrameAddress::from_aligned(0x0100_0000).unwrap(),
            100, // fits 1×60 pages, NOT 2×60 pages
            UefiMemoryKind::ConventionalRam,
        ));
        let mut ledger = PhysicalFrameLedger::<8>::new();

        assert!(ledger
            .claim_many::<2, 4>(&tiny_boot, 60, AddressPreference::HighRamPreferred)
            .is_none());
        assert_eq!(ledger.reserved_count(), 0);

        let span = ledger
            .claim(&tiny_boot, 60, AddressPreference::Dma32Preferred)
            .expect("single claim succeeds after atomic rollback");
        assert_eq!(ledger.reserved_count(), 1);
        assert!(ledger.release(span));
        assert_eq!(ledger.reserved_count(), 0);
    }
}
