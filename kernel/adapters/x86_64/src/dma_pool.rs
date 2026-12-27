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
    AcpiBoardTopology, AddressPreference, BoundedMmio, BusFault, EcamConfigSpace, HpetClock,
    HpetNanoClock, NanoClock, PciDeviceDescriptor, PciEcamScanner, PhysicalFrameLedger,
    PhysicalSpan, UefiBoot, HPET_MMIO_SPAN,
};

use crate::HardwareMmioBus;

/// Maximum independent physical frame reservations tracked during single-core bare-metal boot
/// bring-up (AHCI, xHCI, and dynamic double-buffered framebuffer shadow planes).
const MAX_DMA_RESERVATIONS: usize = 16;

/// Minimal RAII spinlock guard releasing its atomic lock bit unconditionally on [`Drop`].
struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
}

impl<T> Drop for SpinLockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

/// Minimal bare-metal spinlock wrapping a single cohesive state value `T`.
struct SpinLock<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `SpinLock` serializes all mutable access to `T` via atomic acquire/release handoff.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    fn with_lock<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
        }
        let _guard = SpinLockGuard { lock: self };
        // SAFETY: Holding `_guard` grants exclusive mutable access until `_guard` drops.
        let inner = unsafe { &mut *self.value.get() };
        f(inner)
    }
}

static DMA_LEDGER: SpinLock<PhysicalFrameLedger<MAX_DMA_RESERVATIONS>> =
    SpinLock::new(PhysicalFrameLedger::new());

/// Claims `frame_count` contiguous, non-overlapping 4 KiB physical RAM frames from `boot_info`
/// preferring `< 4 GiB` addresses for universal 32/64-bit bus-master DMA engines.
pub(crate) fn claim_dma_frames(boot_info: &UefiBoot, frame_count: u64) -> Option<u64> {
    DMA_LEDGER
        .with_lock(|ledger| ledger.claim(boot_info, frame_count, AddressPreference::Dma32Preferred))
        .map(PhysicalSpan::base)
}

/// Atomically claims and zero-initializes a pair of resolution-sized offscreen framebuffer planes
/// (`back` and `presented`) from `ConventionalRam` (preferring `>= 4 GiB` RAM when present so
/// `< 4 GiB` DMA RAM stays available for AHCI/xHCI), eliminating any static `.bss` resolution cap.
#[cfg(feature = "profile-desktop")]
pub(crate) fn claim_shadow_planes(
    boot_info: &UefiBoot,
    phys_offset: u64,
    width: u32,
    height: u32,
) -> Option<(&'static mut [u32], &'static mut [u32])> {
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if pixel_count == 0 {
        return None;
    }
    let byte_len = pixel_count.checked_mul(core::mem::size_of::<u32>())?;
    if byte_len > isize::MAX as usize {
        return None;
    }
    let frame_count = (byte_len as u64).div_ceil(PAGE_SIZE as u64);
    let [back_span, presented_span] = DMA_LEDGER.with_lock(|ledger| {
        ledger.claim_many::<2, 16>(boot_info, frame_count, AddressPreference::HighRamPreferred)
    })?;
    let mapper = HhdmFrames::new(phys_offset);
    // SAFETY: `claim_many` reserved two disjoint, 4-KiB-aligned `ConventionalRam` spans of at
    // least `pixel_count * 4` bytes each, mapped writable via `phys_offset` for the kernel lifetime.
    let mapped = unsafe {
        match (
            mapper.map_zeroed_u32_slice(back_span.base(), pixel_count),
            mapper.map_zeroed_u32_slice(presented_span.base(), pixel_count),
        ) {
            (Some(back), Some(presented)) => Some((back, presented)),
            _ => None,
        }
    };
    if mapped.is_none() {
        DMA_LEDGER.with_lock(|ledger| {
            ledger.release(back_span);
            ledger.release(presented_span);
        });
    }
    mapped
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

    /// # Safety
    /// Caller guarantees `phys_addr` is a dedicated, 4-KiB-aligned usable physical span of at
    /// least `len * core::mem::size_of::<u32>()` bytes mapped writable at `phys_addr + phys_offset`
    /// with exclusive lifetime `'a`.
    #[cfg(feature = "profile-desktop")]
    pub(crate) unsafe fn map_zeroed_u32_slice<'a>(
        self,
        phys_addr: u64,
        len: usize,
    ) -> Option<&'a mut [u32]> {
        let byte_len = len.checked_mul(core::mem::size_of::<u32>())?;
        if byte_len > isize::MAX as usize {
            return None;
        }
        let virt = phys_addr.checked_add(self.phys_offset)?;
        let _virt_end = virt.checked_add(byte_len as u64)?;
        let addr = usize::try_from(virt).ok()?;
        if addr == 0 || !addr.is_multiple_of(core::mem::align_of::<u32>()) {
            return None;
        }
        let slice = unsafe { core::slice::from_raw_parts_mut(addr as *mut u32, len) };
        slice.fill(0);
        Some(slice)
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
