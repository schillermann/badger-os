//! Shared bare-metal x86_64 DMA frame reservation ledger, HHDM frame mapper, and monotonic
//! HPET nanosecond clock slot reused by both SATA AHCI (`ahci_hw`) and USB xHCI (`xhci_hw`).
//!
//! Guarantees that independent bus-master drivers (`badger-ahci`, `badger-usb-xhci`) never claim
//! overlapping physical DMA frames from UEFI/Limine's `ConventionalRam` memory map (`R3`, `R10`).

use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

use badger_dma::PAGE_SIZE;
use badger_x86_64::{
    AcpiBoardTopology, BoundedMmio, BusFault, EcamConfigSpace, HpetClock, HpetNanoClock, NanoClock,
    PciDeviceDescriptor, PciEcamScanner, UefiBoot, UefiMemoryKind, HPET_MMIO_SPAN,
};

use crate::HardwareMmioBus;

/// Minimum physical base for DMA frame allocations (`1 MiB`).
const MIN_DMA_PHYS_BASE: u64 = 0x0010_0000;
/// Preferred physical base for DMA frames (`16 MiB`, well clear of legacy BIOS regions).
const PREFERRED_DMA_PHYS_BASE: u64 = 0x0100_0000;
/// Exclusive 32-bit DMA physical ceiling (`4 GiB`) preferred for universal 32/64-bit controllers.
const DMA_32BIT_CEILING: u64 = 1u64 << 32;
/// Maximum independent DMA regions tracked during single-core bare-metal boot bring-up.
const MAX_DMA_RESERVATIONS: usize = 8;

/// Half-open physical address interval `[start, end)` reserved for a bare-metal DMA controller.
#[derive(Clone, Copy)]
struct PhysicalSpan {
    start: u64,
    end: u64,
}

impl PhysicalSpan {
    const EMPTY: Self = Self { start: 0, end: 0 };

    const fn new(start: u64, end: u64) -> Self {
        Self { start, end }
    }

    const fn overlaps(self, start: u64, end: u64) -> bool {
        self.start < end && start < self.end
    }
}

/// Exclusive single-core physical DMA reservation table preventing overlap between AHCI & xHCI.
struct DmaReservationLedger {
    locked: AtomicBool,
    count: UnsafeCell<usize>,
    spans: UnsafeCell<[PhysicalSpan; MAX_DMA_RESERVATIONS]>,
}

// SAFETY: Accesses to `count` and `spans` are serialized by `locked` spinlock; bare-metal boot
// brings up AHCI and xHCI strictly sequentially on CPU 0.
unsafe impl Sync for DmaReservationLedger {}

impl DmaReservationLedger {
    const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
            count: UnsafeCell::new(0),
            spans: UnsafeCell::new([PhysicalSpan::EMPTY; MAX_DMA_RESERVATIONS]),
        }
    }

    fn claim(&self, boot_info: &UefiBoot, frame_count: u64) -> Option<u64> {
        let span_bytes = frame_count.checked_mul(PAGE_SIZE as u64)?;
        if span_bytes == 0 {
            return None;
        }
        while self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
        }
        // SAFETY: Spinlock `self.locked` guarantees exclusive mutable access to `count` and `spans`.
        let result = unsafe {
            let count = &mut *self.count.get();
            let spans = &mut *self.spans.get();
            if *count >= MAX_DMA_RESERVATIONS {
                None
            } else if let Some(base) =
                Self::find_unclaimed_base(boot_info, span_bytes, &spans[..*count])
            {
                spans[*count] = PhysicalSpan::new(base, base + span_bytes);
                *count += 1;
                Some(base)
            } else {
                None
            }
        };
        self.locked.store(false, Ordering::Release);
        result
    }

    fn find_unclaimed_base(
        boot_info: &UefiBoot,
        span_bytes: u64,
        claimed: &[PhysicalSpan],
    ) -> Option<u64> {
        let mut low_32bit_fallback: Option<u64> = None;
        let mut high_64bit_fallback: Option<u64> = None;

        for idx in 0..boot_info.region_count() {
            let Some(region) = boot_info.region(idx) else {
                continue;
            };
            if region.kind() != UefiMemoryKind::ConventionalRam {
                continue;
            }
            let base = region.base().raw();
            let Some(byte_len) = region.page_count().checked_mul(PAGE_SIZE as u64) else {
                continue;
            };
            let Some(end) = base.checked_add(byte_len) else {
                continue;
            };

            if let Some(pref) = Self::fit_in_window(
                base.max(PREFERRED_DMA_PHYS_BASE),
                end.min(DMA_32BIT_CEILING),
                span_bytes,
                claimed,
            ) {
                return Some(pref);
            }
            if low_32bit_fallback.is_none() {
                low_32bit_fallback = Self::fit_in_window(
                    base.max(MIN_DMA_PHYS_BASE),
                    end.min(DMA_32BIT_CEILING),
                    span_bytes,
                    claimed,
                );
            }
            if high_64bit_fallback.is_none() {
                high_64bit_fallback = Self::fit_in_window(
                    base.max(PREFERRED_DMA_PHYS_BASE),
                    end,
                    span_bytes,
                    claimed,
                );
            }
        }
        low_32bit_fallback.or(high_64bit_fallback)
    }

    /// Finds the lowest 4-KiB-aligned `candidate` in `[window_start, window_end)` of length
    /// `span_bytes` that does not overlap any existing span in `claimed`.
    fn fit_in_window(
        window_start: u64,
        window_end: u64,
        span_bytes: u64,
        claimed: &[PhysicalSpan],
    ) -> Option<u64> {
        let page = PAGE_SIZE as u64;
        let mut cursor = window_start.checked_add(page - 1)? & !(page - 1);
        loop {
            let end = cursor.checked_add(span_bytes)?;
            if end > window_end {
                return None;
            }
            let mut next_after_conflict: Option<u64> = None;
            for existing in claimed {
                if existing.overlaps(cursor, end) {
                    let aligned_end = existing.end.checked_add(page - 1)? & !(page - 1);
                    next_after_conflict = Some(match next_after_conflict {
                        Some(prev) => prev.max(aligned_end),
                        None => aligned_end,
                    });
                }
            }
            match next_after_conflict {
                None => return Some(cursor),
                Some(bumped) => cursor = bumped,
            }
        }
    }
}

static DMA_LEDGER: DmaReservationLedger = DmaReservationLedger::new();

/// Claims `frame_count` contiguous, non-overlapping 4 KiB physical RAM frames from `boot_info`.
pub(crate) fn claim_dma_frames(boot_info: &UefiBoot, frame_count: u64) -> Option<u64> {
    DMA_LEDGER.claim(boot_info, frame_count)
}

/// Scans Bus 0 of ACPI `MCFG` PCIe ECAM using `find`, enables Memory Space + Bus Master DMA
/// via [`PciEcamScanner::enable_bus_master_mmio`], and returns the matched [`PciDeviceDescriptor`].
pub(crate) fn enable_bus0_device<F>(
    topology: &AcpiBoardTopology,
    phys_offset: u64,
    find: F,
) -> Option<PciDeviceDescriptor>
where
    F: FnOnce(
        &PciEcamScanner<EcamConfigSpace<BoundedMmio<HardwareMmioBus>>>,
    ) -> Result<Option<PciDeviceDescriptor>, BusFault>,
{
    let mcfg = topology.mcfg()?;
    let bus0_span = mcfg.mmio_span().min(1024 * 1024);
    let ecam_mmio = BoundedMmio::new(
        HardwareMmioBus::with_phys_offset(mcfg.base_phys(), phys_offset),
        bus0_span,
    );
    let ecam = EcamConfigSpace::new(mcfg, ecam_mmio);
    let mut scanner = PciEcamScanner::new(ecam, mcfg.start_bus(), mcfg.start_bus());
    let device = find(&scanner).ok()??;
    let _ = scanner.enable_bus_master_mmio(device.bdf());
    Some(device)
}

/// Thin HHDM hardware bridge mapping and zeroing physical 4 KiB DMA frames (`R10`).
#[derive(Clone, Copy)]
pub(crate) struct HhdmFrames {
    phys_offset: u64,
}

impl HhdmFrames {
    pub(crate) const fn new(phys_offset: u64) -> Self {
        Self { phys_offset }
    }

    /// # Safety
    /// Caller guarantees `phys_addr` is a dedicated, 4-KiB-aligned usable physical frame mapped
    /// writable at `phys_addr + phys_offset` with exclusive lifetime `'a`.
    pub(crate) unsafe fn map_zeroed_frame<'a>(
        self,
        phys_addr: u64,
    ) -> Option<&'a mut [u8; PAGE_SIZE]> {
        let virt = phys_addr.checked_add(self.phys_offset)?;
        let ptr = usize::try_from(virt).ok()? as *mut [u8; PAGE_SIZE];
        let bytes = unsafe { &mut *ptr };
        bytes.fill(0);
        Some(bytes)
    }
}

/// Bare-metal monotonic nanosecond clock shared across AHCI and xHCI deadlines, backed by ACPI
/// [`HpetClock`] (with an atomic monotonic fallback only when firmware omits the `HPET` table).
enum X86HardwareClock {
    Hpet(HpetNanoClock<BoundedMmio<HardwareMmioBus>>),
    StepFallback(AtomicU64),
}

impl X86HardwareClock {
    fn from_acpi(topology: &AcpiBoardTopology, phys_offset: u64) -> Self {
        if let Some(hpet_desc) = topology.hpet() {
            let hpet_mmio = BoundedMmio::new(
                HardwareMmioBus::with_phys_offset(hpet_desc.phys_base(), phys_offset),
                HPET_MMIO_SPAN,
            );
            let hpet = HpetClock::new(hpet_mmio, hpet_desc.is_counter_64bit());
            if let Ok(clock) = HpetNanoClock::start(hpet) {
                return Self::Hpet(clock);
            }
        }
        Self::StepFallback(AtomicU64::new(0))
    }
}

impl NanoClock for X86HardwareClock {
    fn now_ns(&self) -> u64 {
        match self {
            Self::Hpet(hpet) => hpet.now_ns(),
            Self::StepFallback(counter) => counter.fetch_add(1_000, Ordering::Relaxed),
        }
    }
}

/// One-shot `.bss` slot holding the active bare-metal monotonic [`NanoClock`] (`&'static dyn`).
struct HardwareClockSlot {
    state: AtomicU8,
    clock: UnsafeCell<Option<X86HardwareClock>>,
}

// SAFETY: Single-core bare-metal x86_64 boot & driver loop; `state` transitions strictly once
// (`0 -> 1 -> 2`), and interrupt handlers never touch the polling clock.
unsafe impl Sync for HardwareClockSlot {}

impl HardwareClockSlot {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(0),
            clock: UnsafeCell::new(None),
        }
    }

    fn init_or_get(
        &'static self,
        topology: &AcpiBoardTopology,
        phys_offset: u64,
    ) -> &'static dyn NanoClock {
        if self
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let resolved = X86HardwareClock::from_acpi(topology, phys_offset);
            // SAFETY: State `1` grants exclusive initialization ownership before publishing `2`.
            unsafe {
                *self.clock.get() = Some(resolved);
            }
            self.state.store(2, Ordering::Release);
        } else {
            while self.state.load(Ordering::Acquire) != 2 {
                spin_loop();
            }
        }
        // SAFETY: State `2` guarantees `self.clock` is permanently initialized and immutable.
        unsafe {
            (*self.clock.get())
                .as_ref()
                .expect("hardware clock initialized")
        }
    }
}

static HARDWARE_CLOCK_SLOT: HardwareClockSlot = HardwareClockSlot::new();

/// Initializes or returns the shared bare-metal HPET monotonic [`NanoClock`].
pub(crate) fn hardware_nano_clock(
    topology: &AcpiBoardTopology,
    phys_offset: u64,
) -> &'static dyn NanoClock {
    HARDWARE_CLOCK_SLOT.init_or_get(topology, phys_offset)
}
