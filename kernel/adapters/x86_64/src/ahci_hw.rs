//! Thin bare-metal x86_64 AHCI SATA DMA & PCIe ECAM hardware bridge (`R3`, `R10`).
//!
//! Isolates the strictly required bare-metal physical-to-HHDM DMA frame mappings
//! ([`MappedDmaPage`], [`HardwareAhciDescriptors`]) shared by both the USB GPT A/B updater
//! (`updater.rs`) and the persistent Partition 4 desktop mount (`desktop.rs`). All SATA FIS,
//! PRDT, DMA quarantine, and partition-confinement logic stays 100% `#![forbid(unsafe_code)]`
//! inside [`badger_ahci`].

use core::fmt;
use core::sync::atomic::{fence, Ordering};

use badger_abi::{CapSlot, DmaHandle, ExclusivePage};
use badger_ahci::{
    AhciDescriptorSink, AhciFault, AhciPort, AhciPortDmaLayout, AHCI_MMIO_SPAN,
    COMMAND_HEADER_BYTES, COMMAND_TABLE_BYTES,
};
use badger_dma::{
    DmaAddress, DmaBuf, DmaChannel, DmaFault, DmaRequest, DmaStorage, DmaTicket, TransferProgress,
    CACHE_LINE_SIZE, PAGE_SIZE,
};
use badger_x86_64::{
    AcpiBoardTopology, BoundedMmio, BusFault, EcamConfigSpace, PciConfigSpace, PciEcamScanner,
    UefiBoot, UefiMemoryKind, PCI_CMD_BUS_MASTER, PCI_CMD_MEMORY_SPACE, PCI_REG_COMMAND_STATUS,
};

use crate::HardwareMmioBus;

/// Minimum physical base for allocating the 4 contiguous AHCI DMA frames (`1 MiB`).
const MIN_DMA_PHYS_BASE: u64 = 0x0010_0000;
/// Number of 4 KiB physical frames reserved for AHCI (`CLB`, `FB`, `CTBA`, `Data`).
const AHCI_DMA_FRAMES: u64 = 4;

/// Concrete bare-metal x86_64 AHCI SATA port driver bound to HHDM-mapped DMA frames.
pub type HardwareAhciPort = AhciPort<
    BoundedMmio<HardwareMmioBus>,
    HardwareAhciDescriptors<'static>,
    CoherentX86DmaChannel,
    MappedDmaPage<'static>,
>;

/// Typed failure emitted while discovering or initializing the live SATA AHCI controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AhciProbeFault {
    MissingMcfg,
    NoAhciController,
    NoDmaMemory,
    InvalidDmaLayout,
    DmaMapFailed,
    PortInit(AhciFault),
    Identify(AhciFault),
}

impl fmt::Display for AhciProbeFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingMcfg => write!(f, "ACPI MCFG fehlt - kein PCIe-AHCI gefunden"),
            Self::NoAhciController => write!(f, "Kein SATA AHCI-Controller (01:06:01) gefunden"),
            Self::NoDmaMemory => {
                write!(
                    f,
                    "Keine 4 freien physischen 4-KiB-Seiten fuer AHCI-DMA gefunden"
                )
            }
            Self::InvalidDmaLayout => write!(f, "AHCI-DMA-Layout Ausrichtung ungueltig"),
            Self::DmaMapFailed => write!(f, "AHCI-DMA-Seiten-Mapping fehlgeschlagen"),
            Self::PortInit(err) => write!(f, "AHCI-Port Init fehlgeschlagen: {err}"),
            Self::Identify(err) => write!(f, "ATA IDENTIFY auf SATA-Platte fehlgeschlagen: {err}"),
        }
    }
}

/// Hardware-backed 4 KiB DMA page mapped directly onto a physical conventional-RAM frame
/// via HHDM (`phys + phys_offset`) so AHCI PRDT bus addresses alias the exact bytes accessed by CPU.
pub struct MappedDmaPage<'a> {
    bytes: &'a mut [u8; PAGE_SIZE],
}

impl<'a> MappedDmaPage<'a> {
    /// # Safety
    /// Caller guarantees `phys_addr` is a dedicated, 4-KiB-aligned usable physical frame mapped
    /// writable at `phys_addr + phys_offset` with exclusive lifetime `'a`.
    unsafe fn from_phys(phys_addr: u64, phys_offset: u64) -> Option<Self> {
        let virt = phys_addr.checked_add(phys_offset)?;
        let ptr = usize::try_from(virt).ok()? as *mut [u8; PAGE_SIZE];
        let bytes = unsafe { &mut *ptr };
        bytes.fill(0);
        Some(Self { bytes })
    }
}

impl DmaStorage for MappedDmaPage<'_> {
    const ALIGNMENT: usize = PAGE_SIZE;
    const CAPACITY: usize = PAGE_SIZE;

    fn as_bytes(&self) -> &[u8] {
        self.bytes
    }

    fn as_bytes_mut(&mut self) -> &mut [u8] {
        self.bytes
    }

    fn scrub(&mut self) {
        self.bytes.fill(0);
    }
}

/// Bare-metal [`AhciDescriptorSink`] writing 32-byte Command Headers and 144-byte Command Tables
/// directly into the HHDM-mapped physical `CLB` and `CTBA` frames with full memory barriers.
pub struct HardwareAhciDescriptors<'a> {
    clb_frame: &'a mut [u8; PAGE_SIZE],
    ctba_frame: &'a mut [u8; PAGE_SIZE],
}

impl<'a> HardwareAhciDescriptors<'a> {
    /// # Safety
    /// Caller guarantees `clb_phys`, `fb_phys`, and `ctba_phys` are three distinct, dedicated
    /// 4-KiB-aligned usable physical frames mapped writable via `phys_offset`.
    unsafe fn from_phys(
        clb_phys: u64,
        fb_phys: u64,
        ctba_phys: u64,
        phys_offset: u64,
    ) -> Option<Self> {
        let clb_virt = clb_phys.checked_add(phys_offset)?;
        let fb_virt = fb_phys.checked_add(phys_offset)?;
        let ctba_virt = ctba_phys.checked_add(phys_offset)?;
        let clb_frame = unsafe { &mut *(usize::try_from(clb_virt).ok()? as *mut [u8; PAGE_SIZE]) };
        let fb_frame = unsafe { &mut *(usize::try_from(fb_virt).ok()? as *mut [u8; PAGE_SIZE]) };
        let ctba_frame =
            unsafe { &mut *(usize::try_from(ctba_virt).ok()? as *mut [u8; PAGE_SIZE]) };
        clb_frame.fill(0);
        fb_frame.fill(0);
        ctba_frame.fill(0);
        fence(Ordering::SeqCst);
        Some(Self {
            clb_frame,
            ctba_frame,
        })
    }
}

impl AhciDescriptorSink for HardwareAhciDescriptors<'_> {
    fn write_command_header(
        &mut self,
        slot: usize,
        header: &[u8; COMMAND_HEADER_BYTES],
    ) -> Result<(), BusFault> {
        let off = slot
            .checked_mul(COMMAND_HEADER_BYTES)
            .ok_or(BusFault::OutOfRange)?;
        if off + COMMAND_HEADER_BYTES > self.clb_frame.len() {
            return Err(BusFault::OutOfRange);
        }
        self.clb_frame[off..off + COMMAND_HEADER_BYTES].copy_from_slice(header);
        fence(Ordering::SeqCst);
        Ok(())
    }

    fn write_command_table(
        &mut self,
        slot: usize,
        table: &[u8; COMMAND_TABLE_BYTES],
    ) -> Result<(), BusFault> {
        if slot != 0 {
            return Err(BusFault::OutOfRange);
        }
        self.ctba_frame[..COMMAND_TABLE_BYTES].copy_from_slice(table);
        fence(Ordering::SeqCst);
        Ok(())
    }
}

/// Coherent x86_64 [`DmaChannel`] enforcing full memory fences around AHCI DMA submission and
/// completion (x86_64 PCIe/SATA DMA is hardware cache-coherent with CPU caches).
pub struct CoherentX86DmaChannel {
    next_ticket: u64,
    active_len: usize,
}

impl CoherentX86DmaChannel {
    const fn new() -> Self {
        Self {
            next_ticket: 1,
            active_len: 0,
        }
    }
}

impl DmaChannel for CoherentX86DmaChannel {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        if request.bus_addr().raw() == 0
            || !request
                .bus_addr()
                .raw()
                .is_multiple_of(CACHE_LINE_SIZE as u64)
        {
            return Err(DmaFault::MisalignedAddress);
        }
        fence(Ordering::SeqCst);
        let id = self.next_ticket;
        self.next_ticket = self.next_ticket.saturating_add(1);
        self.active_len = request.range().len();
        Ok(DmaTicket::new(id))
    }

    fn poll(&mut self, _ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        // `AhciPort` already polled `PxCI == 0` before polling the DMA ticket.
        fence(Ordering::SeqCst);
        Ok(TransferProgress::Completed {
            bytes_transferred: self.active_len,
        })
    }

    fn abort(&mut self, _ticket: DmaTicket) -> Result<(), DmaFault> {
        fence(Ordering::SeqCst);
        self.active_len = 0;
        Ok(())
    }
}

/// Immutable bare-metal SATA AHCI discovery & initialization service over ACPI `MCFG` + PCIe
/// ECAM and Limine/UEFI conventional RAM frames (`R3`, `R10`).
pub struct SataAhciProbe<'a> {
    boot_info: &'a UefiBoot,
    phys_offset: u64,
    topology: &'a AcpiBoardTopology,
}

impl<'a> SataAhciProbe<'a> {
    /// Code-free primary constructor binding firmware memory map, HHDM offset, and ACPI topology.
    pub const fn new(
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

    /// Discovers the first active SATA AHCI port, enables bus-master DMA, initializes `badger-ahci`
    /// over dedicated conventional-RAM DMA frames, and issues ATA `IDENTIFY`.
    pub fn probe(&self) -> Result<(HardwareAhciPort, u64), AhciProbeFault> {
        let bar5_phys = self.discover_controller_bar5()?;
        let dma_phys_base = self
            .select_dma_phys_base()
            .ok_or(AhciProbeFault::NoDmaMemory)?;
        let (dma_layout, descriptors, dma_buf) = self.map_dma_resources(dma_phys_base)?;
        let ahci_mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(bar5_phys, self.phys_offset),
            AHCI_MMIO_SPAN,
        );
        let mut ahci_port = AhciPort::probe_and_init(
            ahci_mmio,
            descriptors,
            CoherentX86DmaChannel::new(),
            DmaHandle::new(CapSlot::new(1)),
            dma_layout,
            dma_buf,
            1,
        )
        .map_err(AhciProbeFault::PortInit)?;
        let disk_sectors = ahci_port
            .identify_sectors()
            .map_err(AhciProbeFault::Identify)?;
        Ok((ahci_port, disk_sectors))
    }

    fn discover_controller_bar5(&self) -> Result<u64, AhciProbeFault> {
        let mcfg = self.topology.mcfg().ok_or(AhciProbeFault::MissingMcfg)?;
        let bus0_span = mcfg.mmio_span().min(1024 * 1024);
        let ecam_mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(mcfg.base_phys(), self.phys_offset),
            bus0_span,
        );
        let mut ecam = EcamConfigSpace::new(mcfg, ecam_mmio);
        let ahci_dev = {
            let scanner = PciEcamScanner::new(&mut ecam, mcfg.start_bus(), mcfg.start_bus());
            match scanner.find_ahci_controller() {
                Ok(Some(dev)) => dev,
                _ => return Err(AhciProbeFault::NoAhciController),
            }
        };
        if let Ok(cmd) = ecam.read_u32(ahci_dev.bdf(), PCI_REG_COMMAND_STATUS) {
            let _ = ecam.write_u32(
                ahci_dev.bdf(),
                PCI_REG_COMMAND_STATUS,
                cmd | PCI_CMD_MEMORY_SPACE | PCI_CMD_BUS_MASTER,
            );
        }
        Ok(ahci_dev.bar5_phys())
    }

    /// Selects 4 contiguous 4-KiB conventional RAM frames (`>= 1 MiB`) for AHCI DMA structures.
    fn select_dma_phys_base(&self) -> Option<u64> {
        let mut fallback: Option<u64> = None;
        for idx in 0..self.boot_info.region_count() {
            let Some(region) = self.boot_info.region(idx) else {
                continue;
            };
            if region.kind() != UefiMemoryKind::ConventionalRam
                || region.page_count() < AHCI_DMA_FRAMES
            {
                continue;
            }
            let base = region.base().raw();
            let end = base.checked_add(region.page_count().checked_mul(PAGE_SIZE as u64)?)?;
            // Prefer an address >= 16 MiB (well clear of low memory and legacy BIOS ranges).
            let preferred = base.max(0x0100_0000);
            if preferred.checked_add(AHCI_DMA_FRAMES * PAGE_SIZE as u64)? <= end {
                return Some(preferred);
            }
            let low_ok = base.max(MIN_DMA_PHYS_BASE);
            if fallback.is_none() && low_ok.checked_add(AHCI_DMA_FRAMES * PAGE_SIZE as u64)? <= end
            {
                fallback = Some(low_ok);
            }
        }
        fallback
    }

    fn map_dma_resources(
        &self,
        dma_phys_base: u64,
    ) -> Result<
        (
            AhciPortDmaLayout,
            HardwareAhciDescriptors<'static>,
            DmaBuf<MappedDmaPage<'static>>,
        ),
        AhciProbeFault,
    > {
        let clb_phys = dma_phys_base;
        let fb_phys = dma_phys_base + PAGE_SIZE as u64;
        let ctba_phys = dma_phys_base + (2 * PAGE_SIZE as u64);
        let data_phys = dma_phys_base + (3 * PAGE_SIZE as u64);

        let dma_layout = AhciPortDmaLayout::new(
            DmaAddress::new(clb_phys),
            DmaAddress::new(fb_phys),
            DmaAddress::new(ctba_phys),
        )
        .ok_or(AhciProbeFault::InvalidDmaLayout)?;

        // SAFETY: `dma_phys_base..+16KiB` is exclusively selected from Limine/UEFI's usable RAM map
        // and claimed once during single-core bare-metal boot bring-up.
        let descriptors = unsafe {
            HardwareAhciDescriptors::from_phys(clb_phys, fb_phys, ctba_phys, self.phys_offset)
        }
        .ok_or(AhciProbeFault::DmaMapFailed)?;
        let data_page = unsafe { MappedDmaPage::from_phys(data_phys, self.phys_offset) }
            .ok_or(AhciProbeFault::DmaMapFailed)?;
        let dma_buf = DmaBuf::new(
            data_page,
            ExclusivePage::new(CapSlot::new(0)),
            DmaAddress::new(data_phys),
        );
        Ok((dma_layout, descriptors, dma_buf))
    }
}
