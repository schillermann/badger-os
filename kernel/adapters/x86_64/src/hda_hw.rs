//! Thin bare-metal x86_64 Intel High Definition Audio (`HDA 1.0a`) hardware bridge
//! (`profile-desktop`, `R3`, `R10`, `R15`).
//!
//! Discovers PCIe Intel HDA controllers (`04:03`, e.g. ICH7-M `8086:27d8`, Lynx Point-LP
//! `8086:9c20`, or QEMU `ich9-intel-hda` / `intel-hda`) via ACPI `MCFG` + ECAM, claims
//! non-overlapping 4 KiB DMA pages via [`crate::dma_pool`], performs volatile DMA transfers with
//! full memory fences, and encapsulates `IntelHdaDriver` behind the named [`X86AudioOutput`]
//! envelope.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use badger_abi::AudioSource;
use badger_dma::{DmaAddress, PAGE_SIZE};
use badger_intel_hda::{HdaDmaPool, IntelHdaDriver, HDA_DMA_PAGES, HDA_MMIO_SPAN};
use badger_x86_64::{AcpiBoardTopology, BoundedMmio, BusFault, PciEcamScanner, UefiBoot};

use crate::dma_pool::{claim_dma_frames, enable_bus0_device};
use crate::HardwareMmioBus;

/// Bare-metal volatile 4 KiB DMA pool backing `badger-intel-hda` via HHDM physical frame addresses.
struct HardwareHdaDmaPool {
    phys_base: u64,
    phys_offset: u64,
}

impl HardwareHdaDmaPool {
    fn allocate(boot_info: &UefiBoot, phys_offset: u64) -> Option<Self> {
        let phys_base = claim_dma_frames(boot_info, HDA_DMA_PAGES as u64)?;
        Some(Self {
            phys_base,
            phys_offset,
        })
    }

    fn page_ptr(&self, page: usize, offset: usize, len: usize) -> Result<*mut u8, BusFault> {
        let end = offset.checked_add(len).ok_or(BusFault::OutOfRange)?;
        if page >= HDA_DMA_PAGES || end > PAGE_SIZE {
            return Err(BusFault::OutOfRange);
        }
        let page_off = (page as u64)
            .checked_mul(PAGE_SIZE as u64)
            .ok_or(BusFault::OutOfRange)?;
        let phys = self
            .phys_base
            .checked_add(page_off)
            .and_then(|base| base.checked_add(offset as u64))
            .ok_or(BusFault::OutOfRange)?;
        let virt = phys
            .checked_add(self.phys_offset)
            .ok_or(BusFault::OutOfRange)?;
        let addr = usize::try_from(virt).map_err(|_| BusFault::OutOfRange)?;
        Ok(addr as *mut u8)
    }
}

impl HdaDmaPool for HardwareHdaDmaPool {
    fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault> {
        if page >= HDA_DMA_PAGES {
            return Err(BusFault::OutOfRange);
        }
        Ok(DmaAddress::new(
            self.phys_base + (page as u64) * (PAGE_SIZE as u64),
        ))
    }

    fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault> {
        let ptr = self.page_ptr(page, offset, dst.len())? as *const u8;
        fence(Ordering::SeqCst);
        for (idx, slot) in dst.iter_mut().enumerate() {
            // SAFETY: `page_ptr` verified bounds inside our exclusively reserved HHDM DMA pool;
            // `read_volatile` prevents Rust aliasing UB against concurrent HDA DMA writes.
            *slot = unsafe { read_volatile(ptr.add(idx)) };
        }
        Ok(())
    }

    fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault> {
        let ptr = self.page_ptr(page, offset, src.len())?;
        for (idx, &byte) in src.iter().enumerate() {
            // SAFETY: `page_ptr` verified bounds inside our exclusively reserved HHDM DMA pool;
            // `write_volatile` prevents compiler elision against concurrent HDA DMA reads.
            unsafe { write_volatile(ptr.add(idx), byte) };
        }
        fence(Ordering::SeqCst);
        Ok(())
    }

    fn zero_page(&mut self, page: usize) -> Result<(), BusFault> {
        let ptr = self.page_ptr(page, 0, PAGE_SIZE)?;
        for idx in 0..PAGE_SIZE {
            // SAFETY: `page_ptr` verified `page < HDA_DMA_PAGES` inside our exclusively reserved pool.
            unsafe { write_volatile(ptr.add(idx), 0) };
        }
        fence(Ordering::SeqCst);
        Ok(())
    }
}

type RawX86HdaDriver = IntelHdaDriver<BoundedMmio<HardwareMmioBus>, HardwareHdaDmaPool>;

#[allow(clippy::large_enum_variant)]
enum AudioBackend {
    Active(RawX86HdaDriver),
    Silent,
}

/// Named audio output envelope (`R15`) with built-in Null Object (`Silent`) so callers never
/// branch on `Option` in the interactive desktop loop and driver internals stay private.
pub(crate) struct X86AudioOutput {
    backend: AudioBackend,
}

impl X86AudioOutput {
    const fn active(driver: RawX86HdaDriver) -> Self {
        Self {
            backend: AudioBackend::Active(driver),
        }
    }

    const fn silent() -> Self {
        Self {
            backend: AudioBackend::Silent,
        }
    }

    /// Pumps `48 kHz` 16-bit stereo PCM frames from `source` when HDA hardware is present.
    pub(crate) fn pump(&mut self, source: &mut dyn AudioSource) {
        if let AudioBackend::Active(driver) = &mut self.backend {
            let _ = driver.pump(source);
        }
    }
}

/// Immutable bare-metal Intel HDA controller discovery service over ACPI `MCFG` + ECAM.
pub(crate) struct IntelHdaProbe<'a> {
    boot_info: &'a UefiBoot,
    phys_offset: u64,
    topology: &'a AcpiBoardTopology,
}

impl<'a> IntelHdaProbe<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(
        boot_info: &'a UefiBoot,
        phys_offset: u64,
        topology: &'a AcpiBoardTopology,
    ) -> Self {
        Self {
            boot_info,
            phys_offset,
            topology,
        }
    }

    /// Probes Bus 0 for an Intel HDA controller, returning a silent output cleanly if no HDA
    /// hardware or codec is present.
    pub(crate) fn probe(&self) -> X86AudioOutput {
        let Some(hda_dev) = enable_bus0_device(
            self.topology,
            self.phys_offset,
            PciEcamScanner::find_hda_controller,
        ) else {
            return X86AudioOutput::silent();
        };
        let Some(dma) = HardwareHdaDmaPool::allocate(self.boot_info, self.phys_offset) else {
            return X86AudioOutput::silent();
        };
        let mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(hda_dev.bar0_phys(), self.phys_offset),
            HDA_MMIO_SPAN,
        );
        match IntelHdaDriver::probe_and_init(mmio, dma) {
            Ok(driver) => X86AudioOutput::active(driver),
            Err(_) => X86AudioOutput::silent(),
        }
    }
}
