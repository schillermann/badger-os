//! Thin bare-metal x86_64 Intel High Definition Audio (`HDA 1.0a`) hardware bridge
//! (`profile-desktop`, `R3`, `R10`, `R15`).
//!
//! Discovers PCIe Intel HDA controllers (`04:03`, e.g. ICH7-M `8086:27d8`, Lynx Point-LP
//! `8086:9c20`, or QEMU `ich9-intel-hda` / `intel-hda`) via ACPI `MCFG` + ECAM, claims
//! non-overlapping 4 KiB DMA pages via [`crate::dma_pool`], performs width-accurate (`8`/`16`/
//! `32`-bit) MMIO and volatile DMA transfers with full memory fences, and encapsulates
//! `IntelHdaDriver` behind the named [`X86AudioOutput`] envelope.

use core::arch::asm;
use core::fmt::{self, Write};
use core::hint::spin_loop;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use badger_abi::{AudioSource, AudioVolume};
use badger_dma::{DmaAddress, PAGE_SIZE};
use badger_intel_hda::{
    HdaDmaPool, HdaMmio, IntelHdaDriver, MmioWidth, HDA_DMA_PAGES, HDA_MMIO_SPAN,
};
use badger_x86_64::{
    AcpiBoardTopology, BoundedMmio, BusFault, EcamConfigSpace, NanoClock, PciConfigSpace,
    PciEcamScanner, UefiBoot, PCI_REG_COMMAND_STATUS, PCI_REG_INTEL_HDA_CGCTL, PCI_VENDOR_INTEL,
};

use crate::dma_pool::{claim_dma_frames, hardware_nano_clock};
use crate::HardwareMmioBus;

/// PCIe specification `D3hot -> D0` recovery delay (`10 ms`).
const PCI_D3_TO_D0_WAIT_NS: u64 = 10_000_000;
/// Short post-start sampling window (`5 ms`) verifying whether hardware `SDnLPIB` advances.
const LPIB_SAMPLE_WAIT_NS: u64 = 5_000_000;

/// Zero-heap fixed diagnostic string recording live HDA hardware probe facts.
#[derive(Clone, Copy)]
struct AudioDiagLine {
    bytes: [u8; 200],
    len: usize,
}

impl AudioDiagLine {
    const fn empty() -> Self {
        Self {
            bytes: [0; 200],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("Audio: HDA")
    }
}

impl Write for AudioDiagLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len >= self.bytes.len() {
                break;
            }
            self.bytes[self.len] = b;
            self.len += 1;
        }
        Ok(())
    }
}

/// Width-accurate bare-metal HDA MMIO bridge (`8`/`16`/`32`-bit volatile reads/writes) confined
/// strictly to [`HDA_MMIO_SPAN`] with natural alignment checks.
#[derive(Clone, Copy)]
struct HardwareHdaMmio {
    base_phys: u64,
    phys_offset: u64,
}

impl HardwareHdaMmio {
    const fn new(base_phys: u64, phys_offset: u64) -> Self {
        Self {
            base_phys,
            phys_offset,
        }
    }

    fn ptr_at(&self, offset: usize, width: MmioWidth) -> Result<usize, BusFault> {
        let bytes = width.bytes();
        if !offset.is_multiple_of(bytes) {
            return Err(BusFault::Unaligned);
        }
        let end = offset.checked_add(bytes).ok_or(BusFault::OutOfRange)?;
        if end > HDA_MMIO_SPAN {
            return Err(BusFault::OutOfRange);
        }
        let phys = self
            .base_phys
            .checked_add(offset as u64)
            .ok_or(BusFault::OutOfRange)?;
        let virt = phys
            .checked_add(self.phys_offset)
            .ok_or(BusFault::OutOfRange)?;
        usize::try_from(virt).map_err(|_| BusFault::OutOfRange)
    }
}

impl HdaMmio for HardwareHdaMmio {
    fn read(&self, offset: usize, width: MmioWidth) -> Result<u32, BusFault> {
        let addr = self.ptr_at(offset, width)?;
        // SAFETY: `ptr_at` verified bounds inside the controller's mapped `HDA_MMIO_SPAN` and
        // natural alignment for `u8`/`u16`/`u32` volatile MMIO access.
        let val = unsafe {
            match width {
                MmioWidth::U8 => u32::from(read_volatile(addr as *const u8)),
                MmioWidth::U16 => u32::from(read_volatile(addr as *const u16)),
                MmioWidth::U32 => read_volatile(addr as *const u32),
            }
        };
        Ok(val)
    }

    fn write(&mut self, offset: usize, width: MmioWidth, value: u32) -> Result<(), BusFault> {
        let addr = self.ptr_at(offset, width)?;
        // SAFETY: `ptr_at` verified bounds inside the controller's mapped `HDA_MMIO_SPAN` and
        // natural alignment for `u8`/`u16`/`u32` volatile MMIO access.
        unsafe {
            match width {
                MmioWidth::U8 => write_volatile(addr as *mut u8, value as u8),
                MmioWidth::U16 => write_volatile(addr as *mut u16, value as u16),
                MmioWidth::U32 => write_volatile(addr as *mut u32, value),
            }
        }
        Ok(())
    }
}

/// Bare-metal volatile 4 KiB DMA pool backing `badger-intel-hda` via HHDM physical frame addresses.
#[derive(Clone, Copy)]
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
        // Invalidate CPU cache lines before reading DMA-written memory (e.g. RIRB responses for
        // runtime `GET_PIN_SENSE` polling) so non-snooped HDA writes are always observed fresh.
        flush_dma_cache_lines(ptr, dst.len());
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
        flush_dma_cache_lines(ptr, src.len());
        Ok(())
    }

    fn zero_page(&mut self, page: usize) -> Result<(), BusFault> {
        let ptr = self.page_ptr(page, 0, PAGE_SIZE)?;
        for idx in 0..PAGE_SIZE {
            // SAFETY: `page_ptr` verified `page < HDA_DMA_PAGES` inside our exclusively reserved pool.
            unsafe { write_volatile(ptr.add(idx), 0) };
        }
        flush_dma_cache_lines(ptr, PAGE_SIZE);
        Ok(())
    }
}

/// Flushes dirty CPU cache lines covering `[ptr, ptr + len)` to physical DRAM so non-snooped
/// isochronous Intel HDA DMA streams (e.g. Lynx Point-LP `SDnCTL.TP = 1`) always read fresh PCM.
fn flush_dma_cache_lines(ptr: *const u8, len: usize) {
    const CACHE_LINE: usize = 64;
    fence(Ordering::SeqCst);
    if len == 0 {
        return;
    }
    let start = (ptr as usize) & !(CACHE_LINE - 1);
    let end = (ptr as usize).saturating_add(len);
    let mut addr = start;
    while addr < end {
        // SAFETY: `ptr..ptr+len` lies strictly within our exclusively reserved HHDM DMA pool;
        // `clflush` writes back and invalidates the cache line containing `addr` to physical RAM.
        unsafe {
            asm!("clflush [{}]", in(reg) addr, options(nostack, preserves_flags));
        }
        addr = addr.saturating_add(CACHE_LINE);
    }
    fence(Ordering::SeqCst);
}

type RawX86HdaDriver = IntelHdaDriver<HardwareHdaMmio, HardwareHdaDmaPool>;

#[allow(clippy::large_enum_variant)]
enum AudioBackend {
    Active(RawX86HdaDriver),
    Silent,
}

/// Named audio output envelope (`R15`) with built-in Null Object (`Silent`) so callers never
/// branch on `Option` in the interactive desktop loop and driver internals stay private.
pub(crate) struct X86AudioOutput {
    backend: AudioBackend,
    diag: AudioDiagLine,
}

impl X86AudioOutput {
    const fn active(driver: RawX86HdaDriver, diag: AudioDiagLine) -> Self {
        Self {
            backend: AudioBackend::Active(driver),
            diag,
        }
    }

    const fn silent(diag: AudioDiagLine) -> Self {
        Self {
            backend: AudioBackend::Silent,
            diag,
        }
    }

    /// One-line live bare-metal HDA probe & DMA diagnostic summary.
    pub(crate) fn diagnostic(&self) -> &str {
        self.diag.as_str()
    }

    /// Pumps `48 kHz` 16-bit stereo PCM frames from `source` when HDA hardware is present.
    pub(crate) fn pump(&mut self, source: &mut dyn AudioSource) {
        if let AudioBackend::Active(driver) = &mut self.backend {
            let _ = driver.pump(source);
        }
    }

    /// Synchronizes software playback volume and mute state onto the active HDA stream.
    pub(crate) fn sync_volume(&mut self, volume: AudioVolume, muted: bool) {
        if let AudioBackend::Active(driver) = &mut self.backend {
            driver.set_volume(volume);
            if muted {
                driver.mute();
            } else {
                driver.unmute();
            }
        }
    }
}

fn wait_ns(clock: &dyn NanoClock, duration_ns: u64) {
    let start = clock.now_ns();
    while clock.now_ns().saturating_sub(start) < duration_ns {
        spin_loop();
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

    /// Probes all Bus 0 Intel HDA controllers (preferring PCH controllers such as `00:1b.0` over
    /// CPU/iGPU Display Audio `00:03.0`), waking `D3hot -> D0`, enabling MMIO + Bus Master DMA,
    /// clearing Intel `TCSEL` (`0x44`) and `CGCTL` (`0x48`), and returning the first controller
    /// with analog output pins.
    pub(crate) fn probe(&self) -> X86AudioOutput {
        let mut diag = AudioDiagLine::empty();
        let Some(mcfg) = self.topology.mcfg() else {
            let _ = write!(diag, "Audio: HDA skipped (no ACPI MCFG)");
            return X86AudioOutput::silent(diag);
        };
        let bus0_span = mcfg.mmio_span().min(1024 * 1024);
        let ecam_mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(mcfg.base_phys(), self.phys_offset),
            bus0_span,
        );
        let ecam = EcamConfigSpace::new(mcfg, ecam_mmio);
        let mut scanner = PciEcamScanner::new(ecam, mcfg.start_bus(), mcfg.start_bus());
        let Ok((found, count)) = scanner.find_hda_controllers() else {
            let _ = write!(diag, "Audio: HDA ECAM scan fault");
            return X86AudioOutput::silent(diag);
        };
        if count == 0 {
            let _ = write!(diag, "Audio: no PCI 04:03 HDA controller found");
            return X86AudioOutput::silent(diag);
        }
        let Some(dma) = HardwareHdaDmaPool::allocate(self.boot_info, self.phys_offset) else {
            let _ = write!(diag, "Audio: HDA DMA frame allocation failed");
            return X86AudioOutput::silent(diag);
        };

        // Order PCH HDA controllers (`device >= 0x10`, e.g. `00:1b.0`) before CPU/iGPU HDMI audio (`00:03.0`).
        let mut ordered = [None; 4];
        let mut ordered_len = 0usize;
        for &prefer_pch in &[true, false] {
            for dev in found[..count].iter().flatten() {
                if (dev.bdf().device() >= 0x10) == prefer_pch && ordered_len < ordered.len() {
                    ordered[ordered_len] = Some(*dev);
                    ordered_len += 1;
                }
            }
        }

        let clock = hardware_nano_clock(self.topology, self.phys_offset);
        for &hda_dev in ordered[..ordered_len].iter().flatten() {
            let bdf = hda_dev.bdf();
            if matches!(scanner.wake_pm_cap_d0(bdf), Ok(true)) {
                wait_ns(clock, PCI_D3_TO_D0_WAIT_NS);
            }
            let _ = scanner.enable_bus_master_mmio(bdf);
            if hda_dev.vendor_id() == PCI_VENDOR_INTEL {
                let _ = scanner.clear_intel_hda_tcsel(bdf);
                let _ = scanner.clear_intel_hda_cgctl(bdf);
            }
            let cmd = scanner
                .config()
                .read_u32(bdf, PCI_REG_COMMAND_STATUS)
                .unwrap_or(0)
                & 0xFFFF;
            let cgctl = scanner
                .config()
                .read_u32(bdf, PCI_REG_INTEL_HDA_CGCTL)
                .unwrap_or(0)
                & 0xFFFF;
            let mmio = HardwareHdaMmio::new(hda_dev.bar0_phys(), self.phys_offset);
            match IntelHdaDriver::probe_and_init(mmio, dma, clock) {
                Ok(mut driver) => {
                    let out = driver.configured_output();
                    if out.has_analog_pins() {
                        let lpib0 = driver.lpib().unwrap_or(0);
                        wait_ns(clock, LPIB_SAMPLE_WAIT_NS);
                        let snap = driver.stream_snapshot().ok();
                        let (sd, fmt, ctl_lo, ctl_hi, sts, lpib1) =
                            snap.map_or((0, 0, 0, 0, 0, 0), |s| {
                                (
                                    s.sd_offset(),
                                    s.fmt(),
                                    s.ctl_lo(),
                                    s.ctl_hi(),
                                    s.sts(),
                                    s.lpib(),
                                )
                            });
                        let route = if driver.headphones_active() {
                            "hp"
                        } else {
                            "spk"
                        };
                        let sense = driver.last_pin_sense();
                        let _ = write!(
                            diag,
                            "Audio: HDA {:02x}:{:02x}.{} OK vid={:08x} p={} out={} sense={:08x}\n  sd={:x} fmt={:04x} ctl={:02x}/{:02x} sts={:02x} lpib={:x}->{:x} cg={:04x}",
                            bdf.bus(),
                            bdf.device(),
                            bdf.function(),
                            out.vendor_id(),
                            out.pin_count(),
                            route,
                            sense,
                            sd,
                            fmt,
                            ctl_lo,
                            ctl_hi,
                            sts,
                            lpib0,
                            lpib1,
                            cgctl
                        );
                        return X86AudioOutput::active(driver, diag);
                    }
                    let _ = writeln!(
                        diag,
                        "Audio: HDA {:02x}:{:02x}.{} 0-pin vid={:08x}",
                        bdf.bus(),
                        bdf.device(),
                        bdf.function(),
                        out.vendor_id()
                    );
                    driver.stop(clock);
                }
                Err(fault) => {
                    let gcap = mmio.read(0x00, MmioWidth::U16).unwrap_or(0);
                    let gctl = mmio.read(0x08, MmioWidth::U32).unwrap_or(0);
                    let st = mmio.read(0x0E, MmioWidth::U16).unwrap_or(0);
                    let _ = writeln!(
                        diag,
                        "Audio: HDA {:02x}:{:02x}.{} {}\n  bar={:x} cmd={:04x} cg={:04x} gcap={:04x} gctl={:x} st={:04x}",
                        bdf.bus(),
                        bdf.device(),
                        bdf.function(),
                        fault.short_label(),
                        hda_dev.bar0_phys(),
                        cmd,
                        cgctl,
                        gcap,
                        gctl,
                        st
                    );
                }
            }
        }
        X86AudioOutput::silent(diag)
    }
}
