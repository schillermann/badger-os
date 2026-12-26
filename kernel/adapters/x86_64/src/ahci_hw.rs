//! Thin bare-metal x86_64 AHCI SATA DMA & PCIe ECAM hardware bridge (`R3`, `R10`, `R15`).
//!
//! Isolates the strictly required bare-metal physical-to-HHDM DMA frame mappings inside
//! [`HhdmFrameMapper`], encapsulates the 4-parameter `AhciPort<...>` chain behind the named
//! [`X86SataPort`] envelope (`R15`), and returns a cohesive [`ProbedSataDisk`] value object.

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
use badger_store::{BlockDevice, BlockId, DeviceFault, BLOCK_SIZE};
use badger_x86_64::{
    AcpiBoardTopology, BoundedMmio, BusFault, PageBlockDevice, PciEcamScanner, UefiBoot,
    UPDATE_PAGE_BYTES,
};

use crate::dma_pool::{claim_dma_frames, enable_bus0_device, hardware_nano_clock, HhdmFrames};
use crate::HardwareMmioBus;

/// Number of 4 KiB physical frames reserved for AHCI (`CLB`, `FB`, `CTBA`, `Data`).
const AHCI_DMA_FRAMES: u64 = 4;
/// 512-byte sectors per MiB (`2048`).
const SECTORS_PER_MIB: u64 = 2048;

type RawX86AhciPort = AhciPort<
    'static,
    BoundedMmio<HardwareMmioBus>,
    HardwareAhciDescriptors<'static>,
    CoherentX86DmaChannel,
    MappedDmaPage<'static>,
>;

/// Named envelope hiding the 4-parameter bare-metal `AhciPort<...>` chain (`R15`).
pub struct X86SataPort {
    inner: RawX86AhciPort,
}

impl X86SataPort {
    const fn new(inner: RawX86AhciPort) -> Self {
        Self { inner }
    }

    /// Discovered AHCI controller port index (`0..32`).
    pub const fn port_index(&self) -> usize {
        self.inner.port_index()
    }

    /// Most recent [`AhciFault`] raised by this port (for COM1-less graphical error diagnosis).
    pub const fn last_fault(&self) -> Option<AhciFault> {
        self.inner.last_fault()
    }
}

impl BlockDevice for X86SataPort {
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read_block(&mut self, id: BlockId, out: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.inner.read_block(id, out)
    }

    fn write_block(&mut self, id: BlockId, data: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.inner.write_block(id, data)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.inner.flush()
    }
}

impl PageBlockDevice for X86SataPort {
    fn read_page(
        &mut self,
        start: BlockId,
        buf: &mut [u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        self.inner
            .read_page(start.raw(), buf)
            .map_err(DeviceFault::from)
    }

    fn write_page(
        &mut self,
        start: BlockId,
        buf: &[u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        self.inner
            .write_page(start.raw(), buf)
            .map_err(DeviceFault::from)
    }
}

/// Cohesive probe result pairing the initialized [`X86SataPort`] with its verified sector count.
pub struct ProbedSataDisk {
    port: X86SataPort,
    sectors: u64,
}

impl ProbedSataDisk {
    const fn new(port: X86SataPort, sectors: u64) -> Self {
        Self { port, sectors }
    }

    /// Discovered AHCI controller port index (`0..32`).
    pub const fn port_index(&self) -> usize {
        self.port.port_index()
    }

    /// Total 512-byte sectors reported by ATA `IDENTIFY`.
    pub const fn sectors(&self) -> u64 {
        self.sectors
    }

    /// Total disk capacity in whole MiB.
    pub const fn disk_mib(&self) -> u64 {
        self.sectors / SECTORS_PER_MIB
    }

    /// Immutable reference to the underlying [`X86SataPort`].
    pub const fn port(&self) -> &X86SataPort {
        &self.port
    }

    /// Mutable reference to the underlying [`X86SataPort`].
    pub fn port_mut(&mut self) -> &mut X86SataPort {
        &mut self.port
    }

    /// Consumes this probe result, yielding ownership of [`X86SataPort`].
    #[cfg(feature = "profile-desktop")]
    pub fn into_port(self) -> X86SataPort {
        self.port
    }
}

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
            Self::MissingMcfg => write!(f, "ACPI MCFG table missing - no PCIe AHCI found"),
            Self::NoAhciController => write!(f, "no SATA AHCI controller (01:06:01) found"),
            Self::NoDmaMemory => {
                write!(f, "no 4 free 4 KiB physical pages available for AHCI DMA")
            }
            Self::InvalidDmaLayout => write!(f, "invalid AHCI DMA alignment layout"),
            Self::DmaMapFailed => write!(f, "AHCI DMA page mapping failed"),
            Self::PortInit(err) => write!(f, "AHCI port initialization failed: {err}"),
            Self::Identify(err) => write!(f, "SATA ATA IDENTIFY failed: {err}"),
        }
    }
}

/// Hardware-backed 4 KiB DMA page mapped onto a physical RAM frame via HHDM.
struct MappedDmaPage<'a> {
    bytes: &'a mut [u8; PAGE_SIZE],
}

impl<'a> MappedDmaPage<'a> {
    /// Code-free primary constructor.
    const fn new(bytes: &'a mut [u8; PAGE_SIZE]) -> Self {
        Self { bytes }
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
/// directly into HHDM-mapped physical `CLB` and `CTBA` frames with full memory barriers.
struct HardwareAhciDescriptors<'a> {
    clb_frame: &'a mut [u8; PAGE_SIZE],
    ctba_frame: &'a mut [u8; PAGE_SIZE],
}

impl<'a> HardwareAhciDescriptors<'a> {
    /// Code-free primary constructor.
    const fn new(clb_frame: &'a mut [u8; PAGE_SIZE], ctba_frame: &'a mut [u8; PAGE_SIZE]) -> Self {
        Self {
            clb_frame,
            ctba_frame,
        }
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

/// Coherent x86_64 [`DmaChannel`] enforcing full memory fences and strict ticket validation
/// around AHCI DMA submission, completion, and abort.
struct CoherentX86DmaChannel {
    next_ticket: u64,
    active: Option<(DmaTicket, usize)>,
}

impl CoherentX86DmaChannel {
    const fn new() -> Self {
        Self {
            next_ticket: 1,
            active: None,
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
        let ticket = DmaTicket::new(self.next_ticket);
        self.next_ticket = self.next_ticket.saturating_add(1);
        self.active = Some((ticket, request.range().len()));
        Ok(ticket)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        let Some((active_ticket, bytes_transferred)) = self.active else {
            return Err(DmaFault::UnknownTicket);
        };
        if active_ticket != ticket {
            return Err(DmaFault::UnknownTicket);
        }
        // `AhciPort` already polled `PxCI == 0` before polling the DMA ticket.
        fence(Ordering::SeqCst);
        self.active = None;
        Ok(TransferProgress::Completed { bytes_transferred })
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        let Some((active_ticket, _)) = self.active else {
            return Err(DmaFault::UnknownTicket);
        };
        if active_ticket != ticket {
            return Err(DmaFault::UnknownTicket);
        }
        fence(Ordering::SeqCst);
        self.active = None;
        Ok(())
    }
}

/// Cohesive bundle of mapped AHCI DMA structures ready for [`AhciPort::probe_and_init`].
struct MappedAhciDma {
    layout: AhciPortDmaLayout,
    descriptors: HardwareAhciDescriptors<'static>,
    data_buf: DmaBuf<MappedDmaPage<'static>>,
}

impl MappedAhciDma {
    const fn new(
        layout: AhciPortDmaLayout,
        descriptors: HardwareAhciDescriptors<'static>,
        data_buf: DmaBuf<MappedDmaPage<'static>>,
    ) -> Self {
        Self {
            layout,
            descriptors,
            data_buf,
        }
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
    pub fn probe(&self) -> Result<ProbedSataDisk, AhciProbeFault> {
        let bar5_phys = self.discover_controller_bar5()?;
        let dma_phys_base =
            claim_dma_frames(self.boot_info, AHCI_DMA_FRAMES).ok_or(AhciProbeFault::NoDmaMemory)?;
        let mapped = self.map_dma_resources(dma_phys_base)?;
        let ahci_mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(bar5_phys, self.phys_offset),
            AHCI_MMIO_SPAN,
        );
        let clock = hardware_nano_clock(self.topology, self.phys_offset);
        let mut ahci_port = AhciPort::probe_and_init(
            ahci_mmio,
            mapped.descriptors,
            CoherentX86DmaChannel::new(),
            clock,
            DmaHandle::new(CapSlot::new(1)),
            mapped.layout,
            mapped.data_buf,
            1,
        )
        .map_err(AhciProbeFault::PortInit)?;
        let disk_sectors = ahci_port
            .identify_sectors()
            .map_err(AhciProbeFault::Identify)?;
        Ok(ProbedSataDisk::new(
            X86SataPort::new(ahci_port),
            disk_sectors,
        ))
    }

    fn discover_controller_bar5(&self) -> Result<u64, AhciProbeFault> {
        if self.topology.mcfg().is_none() {
            return Err(AhciProbeFault::MissingMcfg);
        }
        let ahci_dev = enable_bus0_device(
            self.topology,
            self.phys_offset,
            PciEcamScanner::find_ahci_controller,
        )
        .ok_or(AhciProbeFault::NoAhciController)?;
        Ok(ahci_dev.bar5_phys())
    }

    fn map_dma_resources(&self, dma_phys_base: u64) -> Result<MappedAhciDma, AhciProbeFault> {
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

        let frames = HhdmFrames::new(self.phys_offset);
        // SAFETY: `dma_phys_base..+16KiB` is exclusively selected from Limine/UEFI's usable RAM map
        // and claimed once during single-core bare-metal boot bring-up.
        let clb_frame =
            unsafe { frames.map_zeroed_frame(clb_phys) }.ok_or(AhciProbeFault::DmaMapFailed)?;
        // Received-FIS (`FB`) page must be zeroed in RAM before HBA DMA starts, even though CPU
        // code does not directly write entries into it afterwards.
        let _fb_zeroed =
            unsafe { frames.map_zeroed_frame(fb_phys) }.ok_or(AhciProbeFault::DmaMapFailed)?;
        let ctba_frame =
            unsafe { frames.map_zeroed_frame(ctba_phys) }.ok_or(AhciProbeFault::DmaMapFailed)?;
        let data_frame =
            unsafe { frames.map_zeroed_frame(data_phys) }.ok_or(AhciProbeFault::DmaMapFailed)?;
        fence(Ordering::SeqCst);

        let descriptors = HardwareAhciDescriptors::new(clb_frame, ctba_frame);
        let dma_buf = DmaBuf::new(
            MappedDmaPage::new(data_frame),
            ExclusivePage::new(CapSlot::new(0)),
            DmaAddress::new(data_phys),
        );
        Ok(MappedAhciDma::new(dma_layout, descriptors, dma_buf))
    }
}
