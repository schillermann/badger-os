//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap AHCI 1.1+ SATA driver (`AhciPort`)
//! implementing [`badger_store::BlockDevice`] with `badger-dma` linear typestate buffers
//! (`DmaBuf` ↔ `InFlightDma` → `QuarantinedDma`) and [`PartitionedBlockDevice`] safety confinement.

#![forbid(unsafe_code)]

use core::cell::Cell;
use core::fmt;
use core::hint::spin_loop;

use badger_abi::DmaHandle;
use badger_dma::{
    DeviceResetProof, DmaAddress, DmaBuf, DmaChannel, DmaDirection, DmaFault, DmaPage, DmaRange,
    DmaStorage, InFlightDma, PollOutcome, QuarantinedDma,
};
use badger_store::{BlockDevice, BlockId, DeviceFault, BLOCK_SIZE};
use badger_x86_64::{BusFault, MmioBus, NanoClock, PageBlockDevice};

use crate::fis::{
    AhciCommandHeader, AhciCommandTable, AhciPrdtEntry, FisRegH2D, COMMAND_HEADER_BYTES,
    COMMAND_TABLE_BYTES,
};
use crate::regs::{
    port_reg_offset, SataPortStatus, AHCI_MAX_PORTS, HBA_CAP_S64A, HBA_GHC_AE, HBA_GHC_IE,
    HBA_REG_CAP, HBA_REG_GHC, HBA_REG_IS, HBA_REG_PI, PX_CMD_CR, PX_CMD_FR, PX_CMD_FRE, PX_CMD_ST,
    PX_IS_FATAL_MASK, PX_IS_TFES, PX_REG_CI, PX_REG_CLB, PX_REG_CLBU, PX_REG_CMD, PX_REG_FB,
    PX_REG_FBU, PX_REG_IE, PX_REG_IS, PX_REG_SCTL, PX_REG_SERR, PX_REG_SIG, PX_REG_SSTS,
    PX_REG_TFD, PX_TFD_BSY, PX_TFD_DRQ, PX_TFD_ERR, SATA_SIG_ATA, SCTL_DET_COMRESET, SCTL_DET_MASK,
    SCTL_DET_NONE, SSTS_DET_PRESENT,
};

/// 4 KiB page transfer size (8 × 512-byte SATA sectors in a single PRDT).
pub const PAGE_BLOCK_BYTES: usize = 4096;
/// Number of 512-byte logical blocks per 4 KiB page transfer.
pub const SECTORS_PER_PAGE: usize = PAGE_BLOCK_BYTES / BLOCK_SIZE;

/// Fixed AHCI port quiesce / start deadline (`500 ms`, AHCI 1.3.1 Section 10.1.2).
pub const AHCI_QUIESCE_TIMEOUT_NS: u64 = 500_000_000;
/// Fixed AHCI SATA I/O & `IDENTIFY` deadline (`10 s`, covering 2.5" HDD spin-up and seeks).
pub const AHCI_IO_TIMEOUT_NS: u64 = 10_000_000_000;
/// Fixed ATA `FLUSH CACHE EXT` (`0xEA`) barrier deadline (`30 s`).
pub const AHCI_FLUSH_TIMEOUT_NS: u64 = 30_000_000_000;
/// Minimum SATA `COMRESET` `PxSCTL.DET = 1` assertion window (`1 ms`, AHCI 1.3.1 Section 10.4.2).
pub const AHCI_COMRESET_ASSERT_NS: u64 = 1_000_000;
/// Post-`COMRESET` PHY link re-establishment deadline waiting for `PxSSTS.DET = 3` (`1 s`).
pub const AHCI_COMRESET_LINK_TIMEOUT_NS: u64 = 1_000_000_000;
/// Safety bound triggered only if a broken hardware clock never advances a single nanosecond.
const MAX_STUCK_CLOCK_SPINS: usize = 64_000_000;
/// Exclusive 32-bit physical DMA ceiling (`4 GiB`) enforced when `CAP.S64A == 0`.
const DMA_32BIT_LIMIT: u64 = 1u64 << 32;

/// Typed failure raised during AHCI HBA discovery, initialization, or DMA transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AhciFault {
    /// Underlying MMIO register access failed.
    Bus(BusFault),
    /// Underlying `badger-dma` typestate or channel failure.
    Dma(DmaFault),
    /// HBA reported no implemented port with an active SATA ATA disk (`DET=3, IPM=1, SIG=ATA`).
    NoActiveSataPort,
    /// Port did not quiesce (`PxCMD.CR`/`FR`), release `BSY|DRQ`, or complete slot 0 within its
    /// monotonic nanosecond deadline, capturing a compact register snapshot for diagnosis.
    Timeout {
        ci: u32,
        tfd: u32,
        is: u32,
        ssts: u32,
    },
    /// SATA task file or interrupt status reported a hardware command error (`PxTFD.ERR` / `TFES`).
    CommandError { tfd: u32, is: u32 },
    /// Port entered DMA quarantine after an aborted/crashed in-flight transfer (`R3`).
    Quarantined,
    /// Requested logical sector fell outside the drive capacity.
    OutOfBounds { lba: u64, limit: u64 },
}

impl fmt::Display for AhciFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(b) => write!(f, "AHCI MMIO bus fault: {b:?}"),
            Self::Dma(d) => write!(f, "AHCI DMA fault: {d}"),
            Self::NoActiveSataPort => f.write_str("no active SATA ATA port found on AHCI HBA"),
            Self::Timeout { ci, tfd, is, ssts } => write!(
                f,
                "AHCI timeout (ci={ci:#x}, tfd={tfd:#x}, is={is:#x}, ssts={ssts:#x})"
            ),
            Self::CommandError { tfd, is } => {
                write!(f, "AHCI SATA command error (tfd={tfd:#x}, is={is:#x})")
            }
            Self::Quarantined => {
                f.write_str("AHCI port is in DMA quarantine awaiting DeviceResetProof")
            }
            Self::OutOfBounds { lba, limit } => {
                write!(f, "AHCI LBA {lba} out of bounds (sectors={limit})")
            }
        }
    }
}

impl From<AhciFault> for DeviceFault {
    fn from(fault: AhciFault) -> Self {
        match fault {
            AhciFault::Timeout { .. } => Self::Timeout,
            AhciFault::OutOfBounds { lba, limit } => Self::OutOfBounds {
                block: BlockId::new(lba),
                limit,
            },
            AhciFault::Bus(_)
            | AhciFault::Dma(_)
            | AhciFault::NoActiveSataPort
            | AhciFault::CommandError { .. }
            | AhciFault::Quarantined => Self::IoError,
        }
    }
}

/// Immutable DMA physical/bus base addresses for an AHCI port's Command List (`CLB`),
/// Received FIS (`FB`), and Slot-0 Command Table (`CTBA`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AhciPortDmaLayout {
    command_list: DmaAddress,
    received_fis: DmaAddress,
    command_table: DmaAddress,
}

impl AhciPortDmaLayout {
    /// Validated primary constructor enforcing AHCI architectural alignment:
    /// - `command_list`: 1 KiB aligned
    /// - `received_fis`: 256-byte aligned
    /// - `command_table`: 128-byte aligned
    #[must_use]
    pub const fn new(
        command_list: DmaAddress,
        received_fis: DmaAddress,
        command_table: DmaAddress,
    ) -> Option<Self> {
        if !command_list.raw().is_multiple_of(1024)
            || !received_fis.raw().is_multiple_of(256)
            || !command_table.raw().is_multiple_of(128)
        {
            return None;
        }
        Some(Self {
            command_list,
            received_fis,
            command_table,
        })
    }

    /// 1 KiB-aligned Command List Base (`PxCLB`/`PxCLBU`).
    #[must_use]
    pub const fn command_list(self) -> DmaAddress {
        self.command_list
    }

    /// 256-byte-aligned Received FIS Base (`PxFB`/`PxFBU`).
    #[must_use]
    pub const fn received_fis(self) -> DmaAddress {
        self.received_fis
    }

    /// 128-byte-aligned Slot-0 Command Table Base (`CTBA`/`CTBAU`).
    #[must_use]
    pub const fn command_table(self) -> DmaAddress {
        self.command_table
    }
}

/// Polymorphic descriptor-ring memory writer (2 methods, dyn-compatible) isolating HBA command
/// header and command table writes so `badger-ahci` remains 100% `#![forbid(unsafe_code)]`.
pub trait AhciDescriptorSink {
    /// Writes the 32-byte Command List Header for `slot` (`0..32`).
    fn write_command_header(
        &mut self,
        slot: usize,
        header: &[u8; COMMAND_HEADER_BYTES],
    ) -> Result<(), BusFault>;

    /// Writes the 144-byte Command Table (CFIS + PRDT) for `slot` (`0..32`).
    fn write_command_table(
        &mut self,
        slot: usize,
        table: &[u8; COMMAND_TABLE_BYTES],
    ) -> Result<(), BusFault>;
}

impl<S: AhciDescriptorSink + ?Sized> AhciDescriptorSink for &mut S {
    fn write_command_header(
        &mut self,
        slot: usize,
        header: &[u8; COMMAND_HEADER_BYTES],
    ) -> Result<(), BusFault> {
        (**self).write_command_header(slot, header)
    }

    fn write_command_table(
        &mut self,
        slot: usize,
        table: &[u8; COMMAND_TABLE_BYTES],
    ) -> Result<(), BusFault> {
        (**self).write_command_table(slot, table)
    }
}

/// Linear DMA payload slot state inside [`AhciPort`] guaranteeing compile-time exclusion between
/// CPU-owned [`DmaBuf`], hardware-owned [`InFlightDma`], and crash-quarantined [`QuarantinedDma`].
enum DmaSlotState<B> {
    Idle(DmaBuf<B>),
    Quarantined(QuarantinedDma<B>),
    Empty,
}

/// Active AHCI 1.1+ SATA port driver implementing [`BlockDevice`] and [`PageBlockDevice`] with
/// `badger-dma` typestate safety, real monotonic nanosecond deadlines (`R15`), and `COMRESET`
/// single-retry recovery + crash quarantine (`R3`).
pub struct AhciPort<'c, M, S, D, B = DmaPage> {
    mmio: M,
    descriptors: S,
    dma: D,
    clock: &'c dyn NanoClock,
    dma_handle: DmaHandle,
    layout: AhciPortDmaLayout,
    port_index: usize,
    sector_count: u64,
    supports_64bit: bool,
    slot_state: DmaSlotState<B>,
    reset_epoch: u64,
    comreset_count: u64,
    completed_ops: u64,
    last_fault: Option<AhciFault>,
}

impl<'c, M: MmioBus, S: AhciDescriptorSink, D: DmaChannel, B: DmaStorage> AhciPort<'c, M, S, D, B> {
    /// Probes the AHCI HBA over `mmio`, enables AHCI mode (`GHC.AE`), locates the first active
    /// SATA ATA disk (`DET=3, IPM=1, PxSIG=0x0000_0101`), quiesces and programs `PxCLB`/`PxFB`,
    /// and starts the port command engine (`FRE | ST`) using monotonic `clock` deadlines.
    #[allow(clippy::too_many_arguments)]
    pub fn probe_and_init(
        mut mmio: M,
        descriptors: S,
        dma: D,
        clock: &'c dyn NanoClock,
        dma_handle: DmaHandle,
        layout: AhciPortDmaLayout,
        data_buf: DmaBuf<B>,
        sector_count: u64,
    ) -> Result<Self, AhciFault> {
        let cap = mmio.read_u32(HBA_REG_CAP).map_err(AhciFault::Bus)?;
        let supports_64bit = (cap & HBA_CAP_S64A) != 0;
        if !supports_64bit
            && (layout.command_list().raw() >= DMA_32BIT_LIMIT
                || layout.received_fis().raw() >= DMA_32BIT_LIMIT
                || layout.command_table().raw() >= DMA_32BIT_LIMIT
                || data_buf.bus_addr().raw() >= DMA_32BIT_LIMIT)
        {
            return Err(AhciFault::Dma(DmaFault::OutOfBounds));
        }

        let ghc = mmio.read_u32(HBA_REG_GHC).map_err(AhciFault::Bus)?;
        // Enable AHCI mode (`AE`) and mask global HBA interrupts (`IE=0`) since `AhciPort`
        // operates strictly in bounded polling mode.
        let desired_ghc = (ghc | HBA_GHC_AE) & !HBA_GHC_IE;
        if desired_ghc != ghc {
            mmio.write_u32(HBA_REG_GHC, desired_ghc)
                .map_err(AhciFault::Bus)?;
        }

        let pi = mmio.read_u32(HBA_REG_PI).map_err(AhciFault::Bus)?;
        let mut found_port: Option<usize> = None;
        for port in 0..AHCI_MAX_PORTS {
            if (pi & (1u32 << port)) == 0 {
                continue;
            }
            let Some(ssts_off) = port_reg_offset(port, PX_REG_SSTS) else {
                continue;
            };
            let Some(sig_off) = port_reg_offset(port, PX_REG_SIG) else {
                continue;
            };
            let ssts = SataPortStatus::new(mmio.read_u32(ssts_off).map_err(AhciFault::Bus)?);
            let sig = mmio.read_u32(sig_off).map_err(AhciFault::Bus)?;
            if ssts.is_active_device() && sig == SATA_SIG_ATA {
                found_port = Some(port);
                break;
            }
        }
        let port_index = found_port.ok_or(AhciFault::NoActiveSataPort)?;

        let mut driver = Self {
            mmio,
            descriptors,
            dma,
            clock,
            dma_handle,
            layout,
            port_index,
            sector_count,
            supports_64bit,
            slot_state: DmaSlotState::Idle(data_buf),
            reset_epoch: 0,
            comreset_count: 0,
            completed_ops: 0,
            last_fault: None,
        };
        driver.quiesce_port()?;
        driver.program_ring_bases()?;
        driver.start_port()?;
        Ok(driver)
    }

    /// Discovered AHCI port number (`0..32`).
    #[must_use]
    pub const fn port_index(&self) -> usize {
        self.port_index
    }

    /// Whether the HBA advertised 64-bit addressing (`CAP.S64A`).
    #[must_use]
    pub const fn supports_64bit(&self) -> bool {
        self.supports_64bit
    }

    /// Returns `true` if this port entered DMA quarantine after an aborted/crashed transfer (`R3`).
    #[must_use]
    pub const fn is_quarantined(&self) -> bool {
        matches!(self.slot_state, DmaSlotState::Quarantined(_))
    }

    /// Number of completed AHCI commands (reads, writes, and flushes).
    #[must_use]
    pub const fn completed_ops(&self) -> u64 {
        self.completed_ops
    }

    /// Total SATA `COMRESET` recoveries attempted by this port.
    #[must_use]
    pub const fn comreset_count(&self) -> u64 {
        self.comreset_count
    }

    /// Most recent [`AhciFault`] raised by this port (cleared on the next successful operation),
    /// enabling COM1-less graphical diagnostics without leaking AHCI registers into `DeviceFault`.
    #[must_use]
    pub const fn last_fault(&self) -> Option<AhciFault> {
        self.last_fault
    }

    /// Borrows the underlying [`MmioBus`] for inspection in host tests.
    #[must_use]
    pub const fn mmio(&self) -> &M {
        &self.mmio
    }

    /// Borrows the underlying [`AhciDescriptorSink`] for inspection in host tests.
    #[must_use]
    pub const fn descriptors(&self) -> &S {
        &self.descriptors
    }

    /// Quiesces the port (`ST=0`, `FRE=0`), reclaims the quarantined DMA buffer using a verified
    /// [`DeviceResetProof`], and restarts the command engine cleanly.
    pub fn recover_after_reset(&mut self, proof: &DeviceResetProof) -> Result<(), AhciFault> {
        self.quiesce_port()?;
        let state = core::mem::replace(&mut self.slot_state, DmaSlotState::Empty);
        match state {
            DmaSlotState::Quarantined(q) => match q.reclaim_after_reset(proof) {
                Ok(reclaimed) => {
                    self.slot_state = DmaSlotState::Idle(reclaimed);
                    self.program_ring_bases()?;
                    self.start_port()?;
                    Ok(())
                }
                Err(still_quarantined) => {
                    self.slot_state = DmaSlotState::Quarantined(still_quarantined);
                    Err(AhciFault::Quarantined)
                }
            },
            DmaSlotState::Idle(buf) => {
                self.slot_state = DmaSlotState::Idle(buf);
                self.program_ring_bases()?;
                self.start_port()?;
                Ok(())
            }
            DmaSlotState::Empty => Err(AhciFault::Quarantined),
        }
    }

    fn port_off(&self, reg: usize) -> Result<usize, AhciFault> {
        port_reg_offset(self.port_index, reg).ok_or(AhciFault::Bus(BusFault::OutOfRange))
    }

    fn read_port(&self, reg: usize) -> Result<u32, AhciFault> {
        let off = self.port_off(reg)?;
        self.mmio.read_u32(off).map_err(AhciFault::Bus)
    }

    fn write_port(&mut self, reg: usize, value: u32) -> Result<(), AhciFault> {
        let off = self.port_off(reg)?;
        self.mmio.write_u32(off, value).map_err(AhciFault::Bus)
    }

    fn timeout_fault(&self) -> AhciFault {
        AhciFault::Timeout {
            ci: self.read_port(PX_REG_CI).unwrap_or(0),
            tfd: self.read_port(PX_REG_TFD).unwrap_or(0),
            is: self.read_port(PX_REG_IS).unwrap_or(0),
            ssts: self.read_port(PX_REG_SSTS).unwrap_or(0),
        }
    }

    fn wait_until(
        &self,
        timeout_ns: u64,
        mut ready: impl FnMut() -> Result<bool, AhciFault>,
    ) -> Result<(), AhciFault> {
        let start_ns = self.clock.now_ns();
        let mut stagnant_spins = 0usize;
        loop {
            if ready()? {
                return Ok(());
            }
            let elapsed = self.clock.now_ns().wrapping_sub(start_ns);
            if elapsed >= timeout_ns {
                return Err(self.timeout_fault());
            }
            if elapsed == 0 {
                stagnant_spins += 1;
                if stagnant_spins >= MAX_STUCK_CLOCK_SPINS {
                    return Err(self.timeout_fault());
                }
            }
            spin_loop();
        }
    }

    fn wait_duration_ns(&self, duration_ns: u64) {
        let _ = self.wait_until(duration_ns, || Ok(false));
    }

    fn with_comreset_retry<T>(
        &mut self,
        mut op: impl FnMut(&mut Self) -> Result<T, AhciFault>,
    ) -> Result<T, AhciFault> {
        let outcome = match op(self) {
            Ok(val) => Ok(val),
            Err(err @ AhciFault::Timeout { .. }) => {
                if self.comreset_and_recover().is_err() {
                    Err(err)
                } else {
                    op(self)
                }
            }
            Err(err) => Err(err),
        };
        self.last_fault = outcome.as_ref().err().copied();
        outcome
    }

    /// Stops command list processing (`ST=0` -> wait `CR=0`) before disabling FIS reception
    /// (`FRE=0` -> wait `FR=0`) strictly per AHCI 1.1/1.3.1 Section 10.1.2 & 10.3.2 (`500 ms`).
    fn quiesce_port(&mut self) -> Result<(), AhciFault> {
        let cmd = self.read_port(PX_REG_CMD)?;
        if (cmd & (PX_CMD_ST | PX_CMD_CR)) != 0 {
            self.write_port(PX_REG_CMD, cmd & !PX_CMD_ST)?;
            self.wait_until(AHCI_QUIESCE_TIMEOUT_NS, || {
                Ok((self.read_port(PX_REG_CMD)? & PX_CMD_CR) == 0)
            })?;
        }

        let cmd = self.read_port(PX_REG_CMD)?;
        if (cmd & (PX_CMD_FRE | PX_CMD_FR)) != 0 {
            self.write_port(PX_REG_CMD, cmd & !PX_CMD_FRE)?;
            self.wait_until(AHCI_QUIESCE_TIMEOUT_NS, || {
                Ok((self.read_port(PX_REG_CMD)? & PX_CMD_FR) == 0)
            })?;
        }
        Ok(())
    }

    /// Performs an AHCI 1.1/1.3.1 Section 10.4.2 SATA port `COMRESET`
    /// (`quiesce -> PxSCTL.DET=1 (>= 1 ms) -> DET=0 -> wait PxSSTS.DET=3 -> clear PxSERR`),
    /// mints a verified [`DeviceResetProof`] (`R3`), and recovers the port & DMA slot via
    /// [`Self::recover_after_reset`].
    fn comreset_and_recover(&mut self) -> Result<(), AhciFault> {
        self.quiesce_port()?;
        let sctl = self.read_port(PX_REG_SCTL)?;
        self.write_port(PX_REG_SCTL, (sctl & !SCTL_DET_MASK) | SCTL_DET_COMRESET)?;
        self.wait_duration_ns(AHCI_COMRESET_ASSERT_NS);
        self.write_port(PX_REG_SCTL, (sctl & !SCTL_DET_MASK) | SCTL_DET_NONE)?;
        self.wait_until(AHCI_COMRESET_LINK_TIMEOUT_NS, || {
            let ssts = SataPortStatus::new(self.read_port(PX_REG_SSTS)?);
            Ok(ssts.det() == SSTS_DET_PRESENT)
        })?;
        self.write_port(PX_REG_SERR, 0xFFFF_FFFF)?;
        self.comreset_count = self.comreset_count.saturating_add(1);
        self.reset_epoch = self.reset_epoch.wrapping_add(1);
        let proof = DeviceResetProof::new(self.dma_handle, self.reset_epoch);
        self.recover_after_reset(&proof)
    }

    fn program_ring_bases(&mut self) -> Result<(), AhciFault> {
        let clb = self.layout.command_list().raw();
        let fb = self.layout.received_fis().raw();
        self.write_port(PX_REG_CLB, clb as u32)?;
        self.write_port(PX_REG_CLBU, (clb >> 32) as u32)?;
        self.write_port(PX_REG_FB, fb as u32)?;
        self.write_port(PX_REG_FBU, (fb >> 32) as u32)?;
        // Mask port interrupts and clear pending SError / Interrupt Status bits before enabling.
        self.write_port(PX_REG_IE, 0)?;
        self.write_port(PX_REG_SERR, 0xFFFF_FFFF)?;
        self.write_port(PX_REG_IS, 0xFFFF_FFFF)?;
        self.mmio
            .write_u32(HBA_REG_IS, 1u32 << self.port_index)
            .map_err(AhciFault::Bus)?;
        Ok(())
    }

    /// Starts FIS reception (`FRE=1` -> wait `FR=1`), waits for the device to clear `BSY|DRQ`
    /// (allowing post-`COMRESET` initial D2H FIS reception into `PxFB`), and finally enables
    /// command list processing (`ST=1`) strictly per AHCI 1.1/1.3.1 Section 10.3.1 & 10.4.2.
    fn start_port(&mut self) -> Result<(), AhciFault> {
        self.wait_until(AHCI_QUIESCE_TIMEOUT_NS, || {
            Ok((self.read_port(PX_REG_CMD)? & PX_CMD_CR) == 0)
        })?;

        let cmd = self.read_port(PX_REG_CMD)?;
        self.write_port(PX_REG_CMD, cmd | PX_CMD_FRE)?;
        self.wait_until(AHCI_QUIESCE_TIMEOUT_NS, || {
            Ok((self.read_port(PX_REG_CMD)? & PX_CMD_FR) != 0)
        })?;

        self.wait_until(AHCI_IO_TIMEOUT_NS, || {
            let cmd = self.read_port(PX_REG_CMD)?;
            let tfd = self.read_port(PX_REG_TFD)?;
            Ok((cmd & PX_CMD_CR) == 0 && (tfd & (PX_TFD_BSY | PX_TFD_DRQ)) == 0)
        })?;

        let cmd = self.read_port(PX_REG_CMD)?;
        self.write_port(PX_REG_CMD, cmd | PX_CMD_FRE | PX_CMD_ST)?;
        Ok(())
    }

    fn wait_port_ready(&self) -> Result<(), AhciFault> {
        self.wait_until(AHCI_IO_TIMEOUT_NS, || {
            let tfd = self.read_port(PX_REG_TFD)?;
            Ok((tfd & (PX_TFD_BSY | PX_TFD_DRQ)) == 0)
        })
    }

    fn wait_slot0_completion(&self, timeout_ns: u64) -> Result<(), AhciFault> {
        self.wait_until(timeout_ns, || {
            let is = self.read_port(PX_REG_IS)?;
            let tfd = self.read_port(PX_REG_TFD)?;
            if (is & PX_IS_FATAL_MASK) != 0 || ((tfd & PX_TFD_BSY) == 0 && (tfd & PX_TFD_ERR) != 0)
            {
                return Err(AhciFault::CommandError { tfd, is });
            }
            let ci = self.read_port(PX_REG_CI)?;
            if (ci & 1) == 0 {
                // Re-read status after `PxCI` clears to catch terminal errors that raced with
                // completion and ensure `BSY`/`DRQ` have fully deasserted before returning.
                let is_end = self.read_port(PX_REG_IS)?;
                let tfd_end = self.read_port(PX_REG_TFD)?;
                if (is_end & PX_IS_FATAL_MASK) != 0
                    || ((tfd_end & PX_TFD_BSY) == 0 && (tfd_end & PX_TFD_ERR) != 0)
                {
                    return Err(AhciFault::CommandError {
                        tfd: tfd_end,
                        is: is_end,
                    });
                }
                if (tfd_end & (PX_TFD_BSY | PX_TFD_DRQ)) == 0 {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    fn quarantine_in_flight(&mut self, in_flight: InFlightDma<B>) {
        let _ = self.quiesce_port();
        match in_flight.abort(&mut self.dma) {
            Ok(quarantined) => {
                self.slot_state = DmaSlotState::Quarantined(quarantined);
            }
            Err(_) => {
                // Keep slot empty/locked on double-fault so CPU can never alias zombie DMA.
                self.slot_state = DmaSlotState::Empty;
            }
        }
    }

    fn take_idle_buf(&mut self) -> Result<DmaBuf<B>, AhciFault> {
        let state = core::mem::replace(&mut self.slot_state, DmaSlotState::Empty);
        match state {
            DmaSlotState::Idle(buf) => Ok(buf),
            DmaSlotState::Quarantined(q) => {
                self.slot_state = DmaSlotState::Quarantined(q);
                Err(AhciFault::Quarantined)
            }
            DmaSlotState::Empty => Err(AhciFault::Quarantined),
        }
    }

    fn poll_dma_completion(
        &mut self,
        in_flight: InFlightDma<B>,
        mut on_completed: impl FnMut(&[u8]) -> Result<(), AhciFault>,
    ) -> Result<(), AhciFault> {
        let start_ns = self.clock.now_ns();
        let mut stagnant_spins = 0usize;
        let mut active = in_flight;
        loop {
            match active.poll(&mut self.dma) {
                PollOutcome::Pending(still) => {
                    active = still;
                    let elapsed = self.clock.now_ns().wrapping_sub(start_ns);
                    if elapsed >= AHCI_IO_TIMEOUT_NS {
                        let fault = self.timeout_fault();
                        self.quarantine_in_flight(active);
                        return Err(fault);
                    }
                    if elapsed == 0 {
                        stagnant_spins += 1;
                        if stagnant_spins >= MAX_STUCK_CLOCK_SPINS {
                            let fault = self.timeout_fault();
                            self.quarantine_in_flight(active);
                            return Err(fault);
                        }
                    }
                    spin_loop();
                }
                PollOutcome::Completed(done) => {
                    let res = on_completed(done.transferred_bytes());
                    self.slot_state = DmaSlotState::Idle(done.into_buf());
                    res?;
                    self.completed_ops = self.completed_ops.saturating_add(1);
                    return Ok(());
                }
                PollOutcome::Faulted(faulted) => {
                    let (fault, stuck) = faulted.into_parts();
                    self.quarantine_in_flight(stuck);
                    return Err(AhciFault::Dma(fault));
                }
            }
        }
    }

    fn execute_dma_transfer(
        &mut self,
        lba: u64,
        byte_len: usize,
        direction: DmaDirection,
        write_src: Option<&[u8]>,
        mut read_dst: Option<&mut [u8]>,
    ) -> Result<(), AhciFault> {
        self.with_comreset_retry(|this| {
            this.execute_dma_transfer_once(
                lba,
                byte_len,
                direction,
                write_src,
                read_dst.as_deref_mut(),
            )
        })
    }

    fn execute_dma_transfer_once(
        &mut self,
        lba: u64,
        byte_len: usize,
        direction: DmaDirection,
        write_src: Option<&[u8]>,
        mut read_dst: Option<&mut [u8]>,
    ) -> Result<(), AhciFault> {
        let sectors = (byte_len / BLOCK_SIZE) as u64;
        if sectors == 0
            || !byte_len.is_multiple_of(BLOCK_SIZE)
            || byte_len > PAGE_BLOCK_BYTES
            || lba
                .checked_add(sectors)
                .is_none_or(|e| e > self.sector_count)
        {
            return Err(AhciFault::OutOfBounds {
                lba,
                limit: self.sector_count,
            });
        }

        let mut buf = self.take_idle_buf()?;
        let is_write = matches!(direction, DmaDirection::ToDevice);
        if let Some(src) = write_src {
            if let Err(fault) = buf.write_from(0, src) {
                self.slot_state = DmaSlotState::Idle(buf);
                return Err(AhciFault::Dma(fault));
            }
        }

        let fis = if is_write {
            FisRegH2D::write_dma_ext(lba, sectors as u16)
        } else {
            FisRegH2D::read_dma_ext(lba, sectors as u16)
        };
        let Some(prdt) = AhciPrdtEntry::new(buf.bus_addr(), byte_len, true) else {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(AhciFault::Dma(DmaFault::OutOfBounds));
        };
        let table = AhciCommandTable::new(fis, Some(prdt)).to_bytes();
        let header = AhciCommandHeader::new(5, is_write, 1, self.layout.command_table()).to_bytes();

        if let Err(err) = self.descriptors.write_command_table(0, &table) {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(AhciFault::Bus(err));
        }
        if let Err(err) = self.descriptors.write_command_header(0, &header) {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(AhciFault::Bus(err));
        }

        if let Err(err) = self.wait_port_ready() {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(err);
        }

        let range = DmaRange::new(0, byte_len);
        let in_flight = match buf.submit(&mut self.dma, self.dma_handle, range, direction) {
            Ok(active) => active,
            Err(submit_fault) => {
                let (fault, returned) = submit_fault.into_parts();
                self.slot_state = DmaSlotState::Idle(returned);
                return Err(AhciFault::Dma(fault));
            }
        };

        if let Err(err) = self
            .write_port(PX_REG_SERR, 0xFFFF_FFFF)
            .and_then(|()| self.write_port(PX_REG_IS, 0xFFFF_FFFF))
            .and_then(|()| self.write_port(PX_REG_CI, 1))
            .and_then(|()| self.wait_slot0_completion(AHCI_IO_TIMEOUT_NS))
        {
            self.quarantine_in_flight(in_flight);
            return Err(err);
        }

        self.poll_dma_completion(in_flight, |bytes| {
            if let Some(dst) = read_dst.as_deref_mut() {
                if bytes.len() < dst.len() {
                    return Err(AhciFault::Dma(DmaFault::OutOfBounds));
                }
                dst.copy_from_slice(&bytes[..dst.len()]);
            }
            Ok(())
        })
    }

    /// Reads a full 4 KiB page (8 contiguous 512-byte sectors) starting at `start_lba` in one PRDT.
    pub fn read_page(
        &mut self,
        start_lba: u64,
        dst: &mut [u8; PAGE_BLOCK_BYTES],
    ) -> Result<(), AhciFault> {
        self.execute_dma_transfer(
            start_lba,
            PAGE_BLOCK_BYTES,
            DmaDirection::FromDevice,
            None,
            Some(dst.as_mut_slice()),
        )
    }

    /// Writes a full 4 KiB page (8 contiguous 512-byte sectors) starting at `start_lba` in one PRDT.
    pub fn write_page(
        &mut self,
        start_lba: u64,
        src: &[u8; PAGE_BLOCK_BYTES],
    ) -> Result<(), AhciFault> {
        self.execute_dma_transfer(
            start_lba,
            PAGE_BLOCK_BYTES,
            DmaDirection::ToDevice,
            Some(src.as_slice()),
            None,
        )
    }

    /// Issues an ATA `IDENTIFY DEVICE` (`0xEC`) inquiry, decodes the drive's total 512-byte sector
    /// capacity (preferring 48-bit LBA words `100..=103` over 28-bit LBA words `60..=61`), and
    /// updates `self.sector_count` on success.
    pub fn identify_sectors(&mut self) -> Result<u64, AhciFault> {
        self.with_comreset_retry(Self::identify_sectors_once)
    }

    fn identify_sectors_once(&mut self) -> Result<u64, AhciFault> {
        let buf = self.take_idle_buf()?;
        let fis = FisRegH2D::identify();
        let Some(prdt) = AhciPrdtEntry::new(buf.bus_addr(), BLOCK_SIZE, true) else {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(AhciFault::Dma(DmaFault::OutOfBounds));
        };
        let table = AhciCommandTable::new(fis, Some(prdt)).to_bytes();
        let header = AhciCommandHeader::new(5, false, 1, self.layout.command_table()).to_bytes();

        if let Err(err) = self.descriptors.write_command_table(0, &table) {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(AhciFault::Bus(err));
        }
        if let Err(err) = self.descriptors.write_command_header(0, &header) {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(AhciFault::Bus(err));
        }
        if let Err(err) = self.wait_port_ready() {
            self.slot_state = DmaSlotState::Idle(buf);
            return Err(err);
        }

        let range = DmaRange::new(0, BLOCK_SIZE);
        let in_flight = match buf.submit(
            &mut self.dma,
            self.dma_handle,
            range,
            DmaDirection::FromDevice,
        ) {
            Ok(active) => active,
            Err(submit_fault) => {
                let (fault, returned) = submit_fault.into_parts();
                self.slot_state = DmaSlotState::Idle(returned);
                return Err(AhciFault::Dma(fault));
            }
        };

        if let Err(err) = self
            .write_port(PX_REG_SERR, 0xFFFF_FFFF)
            .and_then(|()| self.write_port(PX_REG_IS, 0xFFFF_FFFF))
            .and_then(|()| self.write_port(PX_REG_CI, 1))
            .and_then(|()| self.wait_slot0_completion(AHCI_IO_TIMEOUT_NS))
        {
            self.quarantine_in_flight(in_flight);
            return Err(err);
        }

        let mut identify_block = [0u8; BLOCK_SIZE];
        self.poll_dma_completion(in_flight, |bytes| {
            if bytes.len() < BLOCK_SIZE {
                return Err(AhciFault::Dma(DmaFault::OutOfBounds));
            }
            identify_block.copy_from_slice(&bytes[..BLOCK_SIZE]);
            Ok(())
        })?;
        let sectors = parse_identify_sectors(&identify_block)
            .ok_or(AhciFault::OutOfBounds { lba: 0, limit: 0 })?;
        self.sector_count = sectors;
        Ok(sectors)
    }

    /// Issues an ATA `FLUSH CACHE EXT` (`0xEA`) barrier (`30 s` deadline) to ensure all prior
    /// writes are durable, attempting at most one `COMRESET` + retry on timeout.
    pub fn flush_cache(&mut self) -> Result<(), AhciFault> {
        self.with_comreset_retry(Self::flush_cache_once)
    }

    fn flush_cache_once(&mut self) -> Result<(), AhciFault> {
        if self.is_quarantined() {
            return Err(AhciFault::Quarantined);
        }
        self.wait_port_ready()?;
        let table = AhciCommandTable::new(FisRegH2D::flush_cache_ext(), None).to_bytes();
        let header = AhciCommandHeader::new(5, false, 0, self.layout.command_table()).to_bytes();
        self.descriptors
            .write_command_table(0, &table)
            .map_err(AhciFault::Bus)?;
        self.descriptors
            .write_command_header(0, &header)
            .map_err(AhciFault::Bus)?;
        self.write_port(PX_REG_SERR, 0xFFFF_FFFF)?;
        self.write_port(PX_REG_IS, 0xFFFF_FFFF)?;
        self.write_port(PX_REG_CI, 1)?;
        self.wait_slot0_completion(AHCI_FLUSH_TIMEOUT_NS)?;
        self.completed_ops = self.completed_ops.saturating_add(1);
        Ok(())
    }
}

impl<M: MmioBus, S: AhciDescriptorSink, D: DmaChannel, B: DmaStorage> BlockDevice
    for AhciPort<'_, M, S, D, B>
{
    fn block_count(&self) -> u64 {
        self.sector_count
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.execute_dma_transfer(
            id.raw(),
            BLOCK_SIZE,
            DmaDirection::FromDevice,
            None,
            Some(buf.as_mut_slice()),
        )
        .map_err(DeviceFault::from)
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.execute_dma_transfer(
            id.raw(),
            BLOCK_SIZE,
            DmaDirection::ToDevice,
            Some(buf.as_slice()),
            None,
        )
        .map_err(DeviceFault::from)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.flush_cache().map_err(DeviceFault::from)
    }
}

impl<M: MmioBus, S: AhciDescriptorSink, D: DmaChannel, B: DmaStorage> PageBlockDevice
    for AhciPort<'_, M, S, D, B>
{
    fn read_page(
        &mut self,
        start: BlockId,
        buf: &mut [u8; PAGE_BLOCK_BYTES],
    ) -> Result<(), DeviceFault> {
        AhciPort::read_page(self, start.raw(), buf).map_err(DeviceFault::from)
    }

    fn write_page(
        &mut self,
        start: BlockId,
        buf: &[u8; PAGE_BLOCK_BYTES],
    ) -> Result<(), DeviceFault> {
        AhciPort::write_page(self, start.raw(), buf).map_err(DeviceFault::from)
    }
}

/// Decodes the total addressable 512-byte sector count from an ATA `IDENTIFY DEVICE` (512-byte)
/// payload, preferring 48-bit LBA words `100..=103` when supported (word 83 bit 10) and falling
/// back to 28-bit LBA words `60..=61`.
#[must_use]
pub const fn parse_identify_sectors(identify_block: &[u8; BLOCK_SIZE]) -> Option<u64> {
    let word83 = u16::from_le_bytes([identify_block[166], identify_block[167]]);
    let lba48_supported = (word83 & (1 << 10)) != 0;
    let lba48 = u64::from_le_bytes([
        identify_block[200],
        identify_block[201],
        identify_block[202],
        identify_block[203],
        identify_block[204],
        identify_block[205],
        identify_block[206],
        identify_block[207],
    ]);
    if lba48_supported && lba48 > 0 {
        return Some(lba48);
    }
    let lba28 = u32::from_le_bytes([
        identify_block[120],
        identify_block[121],
        identify_block[122],
        identify_block[123],
    ]) as u64;
    if lba28 > 0 {
        Some(lba28)
    } else {
        None
    }
}

/// [`BlockDevice`] safety decorator confining all block reads and writes strictly to a fixed
/// partition slice `[start_lba .. start_lba + block_len)` on the underlying physical disk.
///
/// Guarantees that Badger OS write tests on a dual-boot machine (such as the Asus Eee PC 1015PX)
/// can never touch sectors outside the designated test partition.
pub struct PartitionedBlockDevice<B> {
    origin: B,
    start_lba: u64,
    block_len: u64,
}

impl<B: BlockDevice> PartitionedBlockDevice<B> {
    /// Validating primary constructor ensuring `[start_lba .. start_lba + block_len)` lies within
    /// `origin.block_count()`.
    pub fn new(origin: B, start_lba: u64, block_len: u64) -> Option<Self> {
        let end = start_lba.checked_add(block_len)?;
        if block_len == 0 || end > origin.block_count() {
            return None;
        }
        Some(Self {
            origin,
            start_lba,
            block_len,
        })
    }

    /// Physical start LBA offset of this partition slice.
    #[must_use]
    pub const fn start_lba(&self) -> u64 {
        self.start_lba
    }

    /// Borrows the underlying physical [`BlockDevice`].
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.origin
    }

    /// Mutably borrows the underlying physical [`BlockDevice`].
    pub fn inner_mut(&mut self) -> &mut B {
        &mut self.origin
    }
}

impl<B: BlockDevice> BlockDevice for PartitionedBlockDevice<B> {
    fn block_count(&self) -> u64 {
        self.block_len
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if id.raw() >= self.block_len {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: self.block_len,
            });
        }
        self.origin
            .read_block(BlockId::new(self.start_lba + id.raw()), buf)
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if id.raw() >= self.block_len {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: self.block_len,
            });
        }
        self.origin
            .write_block(BlockId::new(self.start_lba + id.raw()), buf)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.origin.flush()
    }
}

/// Deterministic zero-heap fake AHCI descriptor sink recording Slot-0 command headers & tables.
pub struct FakeAhciDescriptors {
    last_header: [u8; COMMAND_HEADER_BYTES],
    last_table: [u8; COMMAND_TABLE_BYTES],
    header_writes: u64,
    table_writes: u64,
}

impl FakeAhciDescriptors {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_header: [0u8; COMMAND_HEADER_BYTES],
            last_table: [0u8; COMMAND_TABLE_BYTES],
            header_writes: 0,
            table_writes: 0,
        }
    }

    /// Last 32-byte Command List Header written.
    #[must_use]
    pub const fn last_header(&self) -> &[u8; COMMAND_HEADER_BYTES] {
        &self.last_header
    }

    /// Last 144-byte Command Table (CFIS + PRDT) written.
    #[must_use]
    pub const fn last_table(&self) -> &[u8; COMMAND_TABLE_BYTES] {
        &self.last_table
    }

    /// Total header writes observed.
    #[must_use]
    pub const fn header_writes(&self) -> u64 {
        self.header_writes
    }

    /// Total command table writes observed.
    #[must_use]
    pub const fn table_writes(&self) -> u64 {
        self.table_writes
    }
}

impl Default for FakeAhciDescriptors {
    fn default() -> Self {
        Self::new()
    }
}

impl AhciDescriptorSink for FakeAhciDescriptors {
    fn write_command_header(
        &mut self,
        slot: usize,
        header: &[u8; COMMAND_HEADER_BYTES],
    ) -> Result<(), BusFault> {
        if slot >= 32 {
            return Err(BusFault::OutOfRange);
        }
        self.last_header = *header;
        self.header_writes = self.header_writes.saturating_add(1);
        Ok(())
    }

    fn write_command_table(
        &mut self,
        slot: usize,
        table: &[u8; COMMAND_TABLE_BYTES],
    ) -> Result<(), BusFault> {
        if slot >= 32 {
            return Err(BusFault::OutOfRange);
        }
        self.last_table = *table;
        self.table_writes = self.table_writes.saturating_add(1);
        Ok(())
    }
}

/// Deterministic zero-heap fake AHCI HBA MMIO register bank for host testing of probe,
/// initialization, command issue, error injection (`TFES`), `COMRESET` recovery, and hang/timeout
/// quarantine (`R3`).
pub struct FakeAhciMmio {
    cap: u32,
    ghc: u32,
    hba_is: u32,
    pi: u32,
    active_port: usize,
    px_clb: u32,
    px_clbu: u32,
    px_fb: u32,
    px_fbu: u32,
    px_is: u32,
    px_ie: u32,
    px_cmd: u32,
    px_tfd: u32,
    px_sig: u32,
    px_ssts: u32,
    px_sctl: u32,
    px_serr: u32,
    px_ci: u32,
    inject_tfes: bool,
    inject_fatal_is: u32,
    inject_hang: bool,
    transient_hangs: u32,
    comreset_link_fails: bool,
    comreset_asserted: bool,
    comresets_observed: u64,
    comreset_asserted_with_st_active: bool,
    delay_polls: usize,
    remaining_polls: Cell<usize>,
    fre_cleared_with_cr_active: bool,
    st_set_without_fr_active: bool,
    commands_issued: u64,
}

impl FakeAhciMmio {
    /// Primary code-free constructor simulating an ICH7-M AHCI 1.1 HBA with an active SATA ATA
    /// disk attached to `active_port` (e.g. port `0`).
    #[must_use]
    pub const fn with_active_sata_port(active_port: usize) -> Self {
        Self {
            cap: HBA_CAP_S64A | 0x03, // S64A + 4 ports
            ghc: 0,
            hba_is: 0,
            pi: 1u32 << (active_port & 31),
            active_port: active_port & 31,
            px_clb: 0,
            px_clbu: 0,
            px_fb: 0,
            px_fbu: 0,
            px_is: 0,
            px_ie: 0,
            px_cmd: 0,
            px_tfd: 0,
            px_sig: SATA_SIG_ATA,
            px_ssts: 0x103, // IPM=1 (active), DET=3 (device present)
            px_sctl: 0,
            px_serr: 0,
            px_ci: 0,
            inject_tfes: false,
            inject_fatal_is: 0,
            inject_hang: false,
            transient_hangs: 0,
            comreset_link_fails: false,
            comreset_asserted: false,
            comresets_observed: 0,
            comreset_asserted_with_st_active: false,
            delay_polls: 0,
            remaining_polls: Cell::new(0),
            fre_cleared_with_cr_active: false,
            st_set_without_fr_active: false,
            commands_issued: 0,
        }
    }

    /// Simulates a firmware-running port (`ST|CR|FRE|FR`, `GHC.IE`, `PxIE`) prior to OS takeover.
    #[must_use]
    pub const fn with_firmware_running(mut self) -> Self {
        self.ghc = HBA_GHC_AE | HBA_GHC_IE;
        self.px_ie = 0xFFFF_FFFF;
        self.px_cmd = PX_CMD_ST | PX_CMD_CR | PX_CMD_FRE | PX_CMD_FR;
        self
    }

    /// Simulates a 32-bit-only AHCI controller (`CAP.S64A == 0`).
    #[must_use]
    pub const fn without_64bit_addressing(mut self) -> Self {
        self.cap &= !HBA_CAP_S64A;
        self
    }

    /// Injects a SATA Task File Error (`PxIS.TFES` + `PxTFD.ERR`) on the next `PxCI` write.
    pub fn inject_command_error(&mut self, enable: bool) {
        self.inject_tfes = enable;
    }

    /// Injects a specific fatal `PxIS` bitmask (e.g. `PX_IS_HBFS` / `PX_IS_IFS`) on the next `PxCI`.
    pub fn inject_fatal_interrupt_status(&mut self, mask: u32) {
        self.inject_fatal_is = mask;
    }

    /// Causes `PxCI` command bit 0 to remain stuck at `1` on every issued command (clearing `BSY`
    /// and `CI` when disabled to simulate an external hardware reset).
    pub fn inject_command_hang(&mut self, enable: bool) {
        self.inject_hang = enable;
        if !enable {
            self.px_tfd &= !PX_TFD_BSY;
            self.px_ci = 0;
        }
    }

    /// Causes the next `count` commands to hang (`PxCI = 1`, `PxTFD.BSY = 1`) before subsequent
    /// retries complete normally (used to verify `COMRESET` + 1× retry recovery).
    pub fn inject_transient_hang(&mut self, count: u32) {
        self.transient_hangs = count;
    }

    /// Simulates a dead SATA link whose `PxSSTS.DET` never returns to `3` after `COMRESET`.
    pub fn inject_comreset_link_failure(&mut self, fail: bool) {
        self.comreset_link_fails = fail;
    }

    /// Delays clearing `PxCI` bit 0 for `polls` reads to simulate spinning-HDD seek/spin-up latency.
    pub fn inject_completion_delay(&mut self, polls: usize) {
        self.delay_polls = polls;
    }

    /// Total `PxCI` command launches observed.
    #[must_use]
    pub const fn commands_issued(&self) -> u64 {
        self.commands_issued
    }

    /// Total complete `COMRESET` (`PxSCTL.DET=1 -> DET=0`) pulses observed.
    #[must_use]
    pub const fn comresets_observed(&self) -> u64 {
        self.comresets_observed
    }

    /// Returns `true` if software ever asserted `PxSCTL.DET=1` while `PxCMD.ST` or `CR` was active.
    #[must_use]
    pub const fn comreset_asserted_with_st_active(&self) -> bool {
        self.comreset_asserted_with_st_active
    }

    /// Configured 64-bit Command List Base (`PxCLB | (PxCLBU << 32)`).
    #[must_use]
    pub const fn programmed_clb(&self) -> u64 {
        (self.px_clb as u64) | ((self.px_clbu as u64) << 32)
    }

    /// Configured 64-bit Received FIS Base (`PxFB | (PxFBU << 32)`).
    #[must_use]
    pub const fn programmed_fb(&self) -> u64 {
        (self.px_fb as u64) | ((self.px_fbu as u64) << 32)
    }

    /// Current `PxCMD` register value (used to verify port quiesce `ST=0, FRE=0` on quarantine).
    #[must_use]
    pub const fn px_cmd(&self) -> u32 {
        self.px_cmd
    }

    /// Current `GHC` register value.
    #[must_use]
    pub const fn ghc(&self) -> u32 {
        self.ghc
    }

    /// Current `PxIE` register value.
    #[must_use]
    pub const fn px_ie(&self) -> u32 {
        self.px_ie
    }

    /// Returns `true` if software ever violated AHCI 1.1 Section 10.3.2 by clearing `FRE` while `CR=1`.
    #[must_use]
    pub const fn fre_cleared_with_cr_active(&self) -> bool {
        self.fre_cleared_with_cr_active
    }

    /// Returns `true` if software ever violated AHCI 1.1 Section 10.3.1 by setting `ST` before `FR=1`.
    #[must_use]
    pub const fn st_set_without_fr_active(&self) -> bool {
        self.st_set_without_fr_active
    }
}

impl MmioBus for FakeAhciMmio {
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
        if !offset.is_multiple_of(4) {
            return Err(BusFault::Unaligned);
        }
        match offset {
            HBA_REG_CAP => Ok(self.cap),
            HBA_REG_GHC => Ok(self.ghc),
            HBA_REG_IS => Ok(self.hba_is),
            HBA_REG_PI => Ok(self.pi),
            off if off >= 0x100 => {
                let port = (off - 0x100) / 0x80;
                let reg = (off - 0x100) % 0x80;
                if port != self.active_port {
                    return Ok(0);
                }
                Ok(match reg {
                    PX_REG_CLB => self.px_clb,
                    PX_REG_CLBU => self.px_clbu,
                    PX_REG_FB => self.px_fb,
                    PX_REG_FBU => self.px_fbu,
                    PX_REG_IS => self.px_is,
                    PX_REG_IE => self.px_ie,
                    PX_REG_CMD => self.px_cmd,
                    PX_REG_TFD => self.px_tfd,
                    PX_REG_SIG => self.px_sig,
                    PX_REG_SSTS => self.px_ssts,
                    PX_REG_SCTL => self.px_sctl,
                    PX_REG_SERR => self.px_serr,
                    PX_REG_CI => {
                        if self.px_ci != 0 && !self.inject_hang && self.transient_hangs == 0 {
                            let rem = self.remaining_polls.get();
                            if rem > 0 {
                                self.remaining_polls.set(rem - 1);
                                1
                            } else {
                                0
                            }
                        } else {
                            self.px_ci
                        }
                    }
                    _ => 0,
                })
            }
            _ => Ok(0),
        }
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
        if !offset.is_multiple_of(4) {
            return Err(BusFault::Unaligned);
        }
        match offset {
            HBA_REG_GHC => {
                self.ghc = value;
                Ok(())
            }
            HBA_REG_IS => {
                self.hba_is &= !value;
                Ok(())
            }
            off if off >= 0x100 => {
                let port = (off - 0x100) / 0x80;
                let reg = (off - 0x100) % 0x80;
                if port != self.active_port {
                    return Ok(());
                }
                match reg {
                    PX_REG_CLB => self.px_clb = value,
                    PX_REG_CLBU => self.px_clbu = value,
                    PX_REG_FB => self.px_fb = value,
                    PX_REG_FBU => self.px_fbu = value,
                    PX_REG_IS => self.px_is &= !value,
                    PX_REG_IE => self.px_ie = value,
                    PX_REG_SERR => self.px_serr &= !value,
                    PX_REG_SCTL => {
                        self.px_sctl = value;
                        match value & SCTL_DET_MASK {
                            SCTL_DET_COMRESET => {
                                if (self.px_cmd & (PX_CMD_ST | PX_CMD_CR)) != 0 {
                                    self.comreset_asserted_with_st_active = true;
                                }
                                self.comreset_asserted = true;
                                self.px_ssts &= !0x0F;
                                self.px_ci = 0;
                                self.px_tfd = 0;
                                self.px_is = 0;
                            }
                            SCTL_DET_NONE if self.comreset_asserted => {
                                self.comreset_asserted = false;
                                self.comresets_observed = self.comresets_observed.saturating_add(1);
                                if !self.comreset_link_fails {
                                    self.px_ssts = 0x103;
                                    self.px_sig = SATA_SIG_ATA;
                                }
                            }
                            _ => {}
                        }
                    }
                    PX_REG_CMD => {
                        if (self.px_cmd & PX_CMD_CR) != 0 && (value & PX_CMD_FRE) == 0 {
                            self.fre_cleared_with_cr_active = true;
                        }
                        if (self.px_cmd & PX_CMD_FR) == 0 && (value & PX_CMD_ST) != 0 {
                            self.st_set_without_fr_active = true;
                        }
                        let mut next = value & !(PX_CMD_CR | PX_CMD_FR);
                        if (next & PX_CMD_ST) != 0 {
                            next |= PX_CMD_CR;
                        }
                        if (next & PX_CMD_FRE) != 0 {
                            next |= PX_CMD_FR;
                        }
                        self.px_cmd = next;
                    }
                    PX_REG_CI if (value & 1) != 0 => {
                        self.commands_issued = self.commands_issued.saturating_add(1);
                        if self.inject_tfes {
                            self.px_is |= PX_IS_TFES;
                            self.px_tfd |= PX_TFD_ERR;
                            self.px_ci = 0;
                        } else if self.inject_fatal_is != 0 {
                            self.px_is |= self.inject_fatal_is;
                            self.px_ci = 1;
                        } else if self.transient_hangs > 0 {
                            self.transient_hangs -= 1;
                            self.px_tfd = PX_TFD_BSY;
                            self.px_ci = 1;
                        } else if self.inject_hang {
                            self.px_tfd = PX_TFD_BSY;
                            self.px_ci = 1;
                        } else if self.delay_polls > 0 {
                            self.remaining_polls.set(self.delay_polls);
                            self.px_tfd = 0;
                            self.px_ci = 1;
                        } else {
                            self.px_tfd = 0;
                            self.px_ci = 0;
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
        if !offset.is_multiple_of(8) {
            return Err(BusFault::Unaligned);
        }
        let lo = u64::from(self.read_u32(offset)?);
        let hi = u64::from(self.read_u32(offset + 4)?);
        Ok(lo | (hi << 32))
    }

    fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
        if !offset.is_multiple_of(8) {
            return Err(BusFault::Unaligned);
        }
        self.write_u32(offset, value as u32)?;
        self.write_u32(offset + 4, (value >> 32) as u32)
    }
}

#[cfg(test)]
mod tests {
    use badger_abi::{CapSlot, DmaHandle, ExclusivePage};
    use badger_dma::{DmaPage, FakeDma, SafeDma};
    use badger_x86_64::FakeNanoClock;

    use super::*;
    use crate::fis::{ATA_CMD_FLUSH_CACHE_EXT, ATA_CMD_READ_DMA_EX, ATA_CMD_WRITE_DMA_EX};

    fn test_layout() -> AhciPortDmaLayout {
        AhciPortDmaLayout::new(
            DmaAddress::new(0x0010_0000),
            DmaAddress::new(0x0010_0400),
            DmaAddress::new(0x0010_0800),
        )
        .unwrap()
    }

    fn test_buf() -> DmaBuf<DmaPage> {
        DmaBuf::new(
            DmaPage::zeroed(),
            ExclusivePage::new(CapSlot::new(1)),
            DmaAddress::new(0x0020_0000),
        )
    }

    #[test]
    fn ahci_port_probes_programs_64bit_rings_and_executes_block_and_page_dma() {
        let clock = FakeNanoClock::stepping(0, 1_000);
        let mmio = FakeAhciMmio::with_active_sata_port(2);
        let desc = FakeAhciDescriptors::new();
        let dma = SafeDma::new(FakeDma::<8>::new());
        let mut port = AhciPort::probe_and_init(
            mmio,
            desc,
            dma,
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            test_layout(),
            test_buf(),
            256,
        )
        .unwrap();

        assert_eq!(port.port_index(), 2);
        assert!(port.supports_64bit());
        assert_eq!(port.mmio().programmed_clb(), 0x0010_0000);
        assert_eq!(port.mmio().programmed_fb(), 0x0010_0400);
        assert!(!port.is_quarantined());

        // Write a 512-byte sector via badger_store::BlockDevice
        let sector_data = [0xA5u8; BLOCK_SIZE];
        port.write_block(BlockId::new(10), &sector_data).unwrap();
        assert_eq!(port.descriptors().last_table()[2], ATA_CMD_WRITE_DMA_EX);
        assert_eq!(port.descriptors().last_table()[4], 10); // LBA0

        // Read a 512-byte sector via badger_store::BlockDevice
        let mut read_back = [0u8; BLOCK_SIZE];
        port.read_block(BlockId::new(10), &mut read_back).unwrap();
        assert_eq!(port.descriptors().last_table()[2], ATA_CMD_READ_DMA_EX);
        // FakeDma returns the same DmaPage buffer contents on loopback
        assert_eq!(read_back, sector_data);

        // 4 KiB (8-sector) page DMA write + read via PageBlockDevice + ATA FLUSH CACHE EXT
        let page = [0x5Au8; PAGE_BLOCK_BYTES];
        PageBlockDevice::write_page(&mut port, BlockId::new(16), &page).unwrap();
        assert_eq!(port.descriptors().last_table()[12], 8); // 8 sectors
        let mut page_out = [0u8; PAGE_BLOCK_BYTES];
        PageBlockDevice::read_page(&mut port, BlockId::new(16), &mut page_out).unwrap();
        assert_eq!(page_out, page);
        port.flush().unwrap();
        assert_eq!(port.descriptors().last_table()[2], ATA_CMD_FLUSH_CACHE_EXT);
        assert_eq!(port.completed_ops(), 5);
        assert_eq!(port.last_fault(), None);
    }

    #[test]
    fn ahci_port_quarantines_in_flight_dma_after_comreset_retry_and_captures_snapshot() {
        // 1 s per clock read -> 10 s I/O deadline expires deterministically in 10 polls.
        let clock = FakeNanoClock::stepping(0, 1_000_000_000);
        let mut mmio = FakeAhciMmio::with_active_sata_port(0);
        mmio.inject_command_hang(true);
        let desc = FakeAhciDescriptors::new();
        let dma = SafeDma::new(FakeDma::<8>::new());
        let mut port = AhciPort::probe_and_init(
            mmio,
            desc,
            dma,
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            test_layout(),
            test_buf(),
            64,
        )
        .unwrap();

        // Persistent hang: attempt 0 times out -> 1x COMRESET + DeviceResetProof -> retry times out
        // -> aborts into quarantine (ST=0, FRE=0) with register snapshot preserved in last_fault.
        let err = port
            .write_block(BlockId::new(1), &[0x11u8; BLOCK_SIZE])
            .unwrap_err();
        assert_eq!(err, DeviceFault::Timeout);
        assert!(port.is_quarantined());
        assert_eq!(port.comreset_count(), 1);
        assert_eq!(port.mmio().comresets_observed(), 1);
        assert!(!port.mmio().comreset_asserted_with_st_active());
        assert_eq!(port.mmio().commands_issued(), 2);
        assert_eq!(port.mmio().px_cmd() & (PX_CMD_ST | PX_CMD_FRE), 0);
        assert_eq!(
            port.last_fault(),
            Some(AhciFault::Timeout {
                ci: 1,
                tfd: PX_TFD_BSY,
                is: 0,
                ssts: 0x103,
            })
        );

        // Subsequent I/O while quarantined MUST be refused (`IoError` / `Quarantined`).
        let mut out = [0u8; BLOCK_SIZE];
        assert_eq!(
            port.read_block(BlockId::new(1), &mut out),
            Err(DeviceFault::IoError)
        );

        // Wrong device reset proof MUST be rejected, keeping buffer quarantined.
        let wrong_proof = DeviceResetProof::new(DmaHandle::new(CapSlot::new(9)), 2);
        assert_eq!(
            port.recover_after_reset(&wrong_proof),
            Err(AhciFault::Quarantined)
        );
        assert!(port.is_quarantined());

        // After verified matching hardware reset proof, buffer is scrubbed & reclaimed cleanly.
        port.mmio.inject_command_hang(false);
        let proof = DeviceResetProof::new(DmaHandle::new(CapSlot::new(1)), 2);
        port.recover_after_reset(&proof).unwrap();
        assert!(!port.is_quarantined());
        port.write_block(BlockId::new(2), &[0x22u8; BLOCK_SIZE])
            .unwrap();
        assert_eq!(port.last_fault(), None);
    }

    #[test]
    fn ahci_transient_timeout_recovers_via_comreset_and_single_retry() {
        // 500 us per clock read -> COMRESET 1 ms hold takes 2 polls, 10 s timeout takes 20_000 polls.
        let clock = FakeNanoClock::stepping(0, 500_000);
        let mut mmio = FakeAhciMmio::with_active_sata_port(0);
        mmio.inject_transient_hang(1);
        let mut port = AhciPort::probe_and_init(
            mmio,
            FakeAhciDescriptors::new(),
            SafeDma::new(FakeDma::<8>::new()),
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            test_layout(),
            test_buf(),
            64,
        )
        .unwrap();

        let payload = [0x3Cu8; BLOCK_SIZE];
        port.write_block(BlockId::new(4), &payload).unwrap();
        assert!(!port.is_quarantined());
        assert_eq!(port.comreset_count(), 1);
        assert_eq!(port.mmio().comresets_observed(), 1);
        assert!(!port.mmio().comreset_asserted_with_st_active());
        assert_eq!(port.mmio().commands_issued(), 2);
        assert_eq!(port.completed_ops(), 1);
        assert_eq!(port.last_fault(), None);

        // Read back through loopback DMA confirms buffer was cleanly reclaimed and written.
        let mut out = [0u8; BLOCK_SIZE];
        port.read_block(BlockId::new(4), &mut out).unwrap();
        assert_eq!(out, payload);
    }

    #[test]
    fn ahci_comreset_link_loss_stays_quarantined_without_retrying() {
        let clock = FakeNanoClock::stepping(0, 1_000_000_000);
        let mut mmio = FakeAhciMmio::with_active_sata_port(0);
        mmio.inject_transient_hang(1);
        mmio.inject_comreset_link_failure(true);
        let mut port = AhciPort::probe_and_init(
            mmio,
            FakeAhciDescriptors::new(),
            SafeDma::new(FakeDma::<8>::new()),
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            test_layout(),
            test_buf(),
            64,
        )
        .unwrap();

        assert_eq!(
            port.write_block(BlockId::new(1), &[0x44u8; BLOCK_SIZE]),
            Err(DeviceFault::Timeout)
        );
        assert!(port.is_quarantined());
        assert_eq!(port.mmio().comresets_observed(), 1);
        assert_eq!(port.mmio().commands_issued(), 1);
    }

    #[test]
    fn ahci_flush_cache_honors_30s_deadline_longer_than_10s_io_deadline() {
        // 1 s per poll: 15-poll delay exceeds 10 s I/O deadline but succeeds within 30 s flush.
        let clock = FakeNanoClock::stepping(0, 1_000_000_000);
        let mut mmio = FakeAhciMmio::with_active_sata_port(0);
        mmio.inject_completion_delay(15);
        let mut port = AhciPort::probe_and_init(
            mmio,
            FakeAhciDescriptors::new(),
            SafeDma::new(FakeDma::<8>::new()),
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            test_layout(),
            test_buf(),
            64,
        )
        .unwrap();

        port.flush_cache().unwrap();
        assert_eq!(port.comreset_count(), 0);
        assert_eq!(port.completed_ops(), 1);
    }

    #[test]
    fn partitioned_block_device_confines_io_strictly_to_designated_lba_slice() {
        let mut disk = badger_store::FakeRamDisk::<32>::new();
        // Sentinel in sector 0..8 (simulating host Linux partition)
        disk.write_block(BlockId::new(0), &[0xEEu8; BLOCK_SIZE])
            .unwrap();

        let mut part = PartitionedBlockDevice::new(disk, 8, 16).unwrap();
        assert_eq!(part.block_count(), 16);
        assert_eq!(part.start_lba(), 8);

        // Out-of-partition write is rejected cleanly.
        assert_eq!(
            part.write_block(BlockId::new(16), &[0x99u8; BLOCK_SIZE]),
            Err(DeviceFault::OutOfBounds {
                block: BlockId::new(16),
                limit: 16
            })
        );

        // In-partition write maps BlockId(0) -> physical LBA 8 without touching LBA 0.
        part.write_block(BlockId::new(0), &[0x42u8; BLOCK_SIZE])
            .unwrap();
        let mut check_lba0 = [0u8; BLOCK_SIZE];
        let mut check_lba8 = [0u8; BLOCK_SIZE];
        part.inner_mut()
            .read_block(BlockId::new(0), &mut check_lba0)
            .unwrap();
        part.inner_mut()
            .read_block(BlockId::new(8), &mut check_lba8)
            .unwrap();
        assert_eq!(check_lba0, [0xEEu8; BLOCK_SIZE]);
        assert_eq!(check_lba8, [0x42u8; BLOCK_SIZE]);
    }

    #[test]
    fn parse_identify_sectors_decodes_lba48_and_lba28_fallback() {
        let mut blk = [0u8; BLOCK_SIZE];
        assert_eq!(parse_identify_sectors(&blk), None);

        // LBA28-only disk (100 MiB = 204_800 sectors).
        blk[120..124].copy_from_slice(&204_800u32.to_le_bytes());
        assert_eq!(parse_identify_sectors(&blk), Some(204_800));

        // LBA48-capable 250 GB disk (488_397_168 sectors, Eee PC 1015PX class).
        blk[166..168].copy_from_slice(&(1u16 << 10).to_le_bytes());
        blk[200..208].copy_from_slice(&488_397_168u64.to_le_bytes());
        assert_eq!(parse_identify_sectors(&blk), Some(488_397_168));
    }

    #[test]
    fn ahci_takeover_follows_spec_quiesce_start_order_and_masks_interrupts() {
        let clock = FakeNanoClock::stepping(0, 1_000);
        let mmio = FakeAhciMmio::with_active_sata_port(0).with_firmware_running();
        let port = AhciPort::probe_and_init(
            mmio,
            FakeAhciDescriptors::new(),
            SafeDma::new(FakeDma::<8>::new()),
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            test_layout(),
            test_buf(),
            128,
        )
        .unwrap();

        assert!(!port.mmio().fre_cleared_with_cr_active());
        assert!(!port.mmio().st_set_without_fr_active());
        assert_eq!(port.mmio().ghc() & (HBA_GHC_AE | HBA_GHC_IE), HBA_GHC_AE);
        assert_eq!(port.mmio().px_ie(), 0);
        assert_eq!(
            port.mmio().px_cmd() & (PX_CMD_ST | PX_CMD_CR | PX_CMD_FRE | PX_CMD_FR),
            PX_CMD_ST | PX_CMD_CR | PX_CMD_FRE | PX_CMD_FR
        );
    }

    #[test]
    fn ahci_tolerates_slow_spinning_hdd_reads_and_reports_fatal_hbfs_immediately() {
        // 70_000 polls * 100 us = 7 s (< 10 s I/O deadline) -> must succeed without timeout.
        let clock = FakeNanoClock::stepping(0, 100_000);
        let mut mmio = FakeAhciMmio::with_active_sata_port(0);
        mmio.inject_completion_delay(70_000);
        let mut port = AhciPort::probe_and_init(
            mmio,
            FakeAhciDescriptors::new(),
            SafeDma::new(FakeDma::<8>::new()),
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            test_layout(),
            test_buf(),
            64,
        )
        .unwrap();

        let mut sec = [0u8; BLOCK_SIZE];
        port.read_block(BlockId::new(1), &mut sec).unwrap();
        assert_eq!(port.completed_ops(), 1);

        // Fatal Host Bus Fatal Error (`HBFS`) must fail immediately as IoError (not spin to timeout).
        port.mmio.inject_completion_delay(0);
        port.mmio
            .inject_fatal_interrupt_status(crate::regs::PX_IS_HBFS);
        assert_eq!(
            port.read_block(BlockId::new(1), &mut sec),
            Err(DeviceFault::IoError)
        );
        assert!(port.is_quarantined());
        assert_eq!(
            port.last_fault(),
            Some(AhciFault::CommandError {
                tfd: 0,
                is: crate::regs::PX_IS_HBFS,
            })
        );
    }

    #[test]
    fn ahci_32bit_only_hba_rejects_above_4gib_dma_addresses() {
        let clock = FakeNanoClock::stepping(0, 1_000);
        let mmio = FakeAhciMmio::with_active_sata_port(0).without_64bit_addressing();
        let high_layout = AhciPortDmaLayout::new(
            DmaAddress::new(0x0000_0001_0010_0000),
            DmaAddress::new(0x0000_0001_0010_0400),
            DmaAddress::new(0x0000_0001_0010_0800),
        )
        .unwrap();
        let err = AhciPort::probe_and_init(
            mmio,
            FakeAhciDescriptors::new(),
            SafeDma::new(FakeDma::<8>::new()),
            &clock,
            DmaHandle::new(CapSlot::new(1)),
            high_layout,
            test_buf(),
            64,
        )
        .err()
        .unwrap();
        assert_eq!(err, AhciFault::Dma(DmaFault::OutOfBounds));
    }
}
