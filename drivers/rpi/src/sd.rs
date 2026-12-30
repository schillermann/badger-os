//! Raspberry Pi SD / EMMC2 (`Arasan SDHCI` / `BCM2711 EMMC2`) block driver with
//! partition-bounding, read-only, and telemetry Elegant Objects decorators.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero heap allocation.

use core::fmt;
use core::hint::spin_loop;

use crate::mmio::RpiMmioBus;

/// Standard SD / EMMC sector size in bytes (`512`).
pub const SD_SECTOR_BYTES: usize = 512;
/// Dedicated MBR partition type identifying a Badger OS `badger-store` partition (`0xBA`).
pub const BADGER_STORE_MBR_TYPE: u8 = 0xBA;

/// Immutable MBR primary partition bounds (`[start_lba .. start_lba + sector_count)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MbrPartition {
    partition_type: u8,
    start_lba: u64,
    sector_count: u64,
}

impl MbrPartition {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(partition_type: u8, start_lba: u64, sector_count: u64) -> Self {
        Self {
            partition_type,
            start_lba,
            sector_count,
        }
    }

    /// MBR partition type byte (e.g. [`BADGER_STORE_MBR_TYPE`]).
    #[must_use]
    pub const fn partition_type(self) -> u8 {
        self.partition_type
    }

    /// Starting 512-byte sector index (`LBA`).
    #[must_use]
    pub const fn start_lba(self) -> u64 {
        self.start_lba
    }

    /// Total 512-byte sectors belonging to this partition.
    #[must_use]
    pub const fn sector_count(self) -> u64 {
        self.sector_count
    }
}

/// Scans MBR sector `0` on `sd` for a primary partition matching `partition_type` (e.g.
/// [`BADGER_STORE_MBR_TYPE`] for a dedicated `badger-store` partition) without ever touching the
/// FAT32 boot partition or unpartitioned gaps (`G5`, `R12`).
pub fn find_mbr_partition<S: SdBlockDevice>(
    sd: &mut S,
    partition_type: u8,
) -> Result<MbrPartition, SdFault> {
    if partition_type == 0 {
        return Err(SdFault::UnsupportedCard);
    }
    let mut mbr = [0u8; SD_SECTOR_BYTES];
    sd.read_sector(0, &mut mbr)?;
    if mbr[510] != 0x55 || mbr[511] != 0xAA {
        return Err(SdFault::UnsupportedCard);
    }

    for slot in 0..4usize {
        let base = 446 + slot * 16;
        let ptype = mbr[base + 4];
        let start_lba =
            u32::from_le_bytes([mbr[base + 8], mbr[base + 9], mbr[base + 10], mbr[base + 11]]);
        let sector_count = u32::from_le_bytes([
            mbr[base + 12],
            mbr[base + 13],
            mbr[base + 14],
            mbr[base + 15],
        ]);
        if ptype == partition_type && start_lba > 0 && sector_count > 0 {
            return Ok(MbrPartition::new(
                ptype,
                u64::from(start_lba),
                u64::from(sector_count),
            ));
        }
    }
    Err(SdFault::OutOfRange {
        sector: 0,
        capacity: sd.sector_count(),
    })
}

/// BCM2835 / BCM2711 EMMC / EMMC2 register byte offsets.
pub mod reg {
    /// Block size and count (`BLKSIZECNT`).
    pub const BLKSIZECNT: usize = 0x04;
    /// Command argument 1 (`ARG1`).
    pub const ARG1: usize = 0x08;
    /// Command and transfer mode (`CMDTM`).
    pub const CMDTM: usize = 0x0c;
    /// Response word 0 (`RESP0`).
    pub const RESP0: usize = 0x10;
    /// Data FIFO port (`DATA`).
    pub const DATA: usize = 0x20;
    /// Controller status (`STATUS`).
    pub const STATUS: usize = 0x24;
    /// Host configuration 0 (`CONTROL0`).
    pub const CONTROL0: usize = 0x28;
    /// Host configuration 1 (`CONTROL1`: reset & clock control).
    pub const CONTROL1: usize = 0x2c;
    /// Interrupt status flags (`INTERRUPT`).
    pub const INTERRUPT: usize = 0x30;
    /// Interrupt flag enable mask (`IRPT_MASK`).
    pub const IRPT_MASK: usize = 0x34;
    /// Interrupt host delivery enable (`IRPT_EN`).
    pub const IRPT_EN: usize = 0x38;

    /// `CONTROL1` bit 24: Software reset for host circuit (`SRST_HC`).
    pub const C1_SRST_HC: u32 = 1 << 24;
    /// `CONTROL1` bit 0: Internal clock enable (`CLK_INTLEN`).
    pub const C1_CLK_INTLEN: u32 = 1 << 0;
    /// `CONTROL1` bit 1: Internal clock stable (`CLK_STABLE`).
    pub const C1_CLK_STABLE: u32 = 1 << 1;
    /// `CONTROL1` bit 2: SD clock enable (`CLK_EN`).
    pub const C1_CLK_EN: u32 = 1 << 2;

    /// `STATUS` bit 0: Command line inhibited (`CMD_INHIBIT`).
    pub const SR_CMD_INHIBIT: u32 = 1 << 0;
    /// `STATUS` bit 1: Data line inhibited (`DAT_INHIBIT`).
    pub const SR_DAT_INHIBIT: u32 = 1 << 1;

    /// `INTERRUPT` bit 0: Command complete (`CMD_DONE`).
    pub const INT_CMD_DONE: u32 = 1 << 0;
    /// `INTERRUPT` bit 1: Data transfer complete (`DATA_DONE`).
    pub const INT_DATA_DONE: u32 = 1 << 1;
    /// `INTERRUPT` bit 4: Buffer write ready (`WRITE_RDY`).
    pub const INT_WRITE_RDY: u32 = 1 << 4;
    /// `INTERRUPT` bit 5: Buffer read ready (`READ_RDY`).
    pub const INT_READ_RDY: u32 = 1 << 5;
    /// `INTERRUPT` bit 15: Any error flag set (`ERR`).
    pub const INT_ERR: u32 = 1 << 15;

    /// `CMDTM` encoding helpers.
    pub const CMD_RSPNS_48: u32 = 0x0002_0000;
    /// `CMDTM` 136-bit response (R2 for CID/CSD).
    pub const CMD_RSPNS_136: u32 = 0x0001_0000;
    /// `CMDTM` data present flag (`ISDATA`).
    pub const CMD_ISDATA: u32 = 1 << 21;
    /// `CMDTM` transfer direction card -> host (`TM_DAT_DIR_CH`).
    pub const TM_DAT_DIR_CH: u32 = 1 << 4;

    /// Standard SD command words (`CMDTM` values).
    pub const CMD_GO_IDLE: u32 = 0 << 24;
    pub const CMD_ALL_SEND_CID: u32 = (2 << 24) | CMD_RSPNS_136;
    pub const CMD_SEND_REL_ADDR: u32 = (3 << 24) | CMD_RSPNS_48;
    pub const CMD_SELECT_CARD: u32 = (7 << 24) | CMD_RSPNS_48;
    pub const CMD_SEND_IF_COND: u32 = (8 << 24) | CMD_RSPNS_48;
    pub const CMD_SET_BLOCKLEN: u32 = (16 << 24) | CMD_RSPNS_48;
    pub const CMD_READ_SINGLE: u32 = (17 << 24) | CMD_RSPNS_48 | CMD_ISDATA | TM_DAT_DIR_CH;
    pub const CMD_WRITE_SINGLE: u32 = (24 << 24) | CMD_RSPNS_48 | CMD_ISDATA;
    pub const CMD_APP_CMD: u32 = (55 << 24) | CMD_RSPNS_48;
    pub const ACMD_SEND_OP_COND: u32 = (41 << 24) | CMD_RSPNS_48;
}

/// Typed failure returned by [`SdBlockDevice`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdFault {
    /// Controller reset or command/data wait exceeded the poll budget.
    Timeout,
    /// Controller reported an interrupt error flag.
    HardwareError(u32),
    /// Card did not acknowledge voltage check pattern (`CMD8`).
    UnsupportedCard,
    /// Requested sector lies outside the card or partition bounds.
    OutOfRange { sector: u64, capacity: u64 },
    /// Write attempted on a [`ReadOnlySd`] device.
    ReadOnly,
}

impl fmt::Display for SdFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("SD/EMMC2 controller poll timeout"),
            Self::HardwareError(irpt) => {
                write!(f, "SD/EMMC2 controller hardware error (irpt={irpt:#010x})")
            }
            Self::UnsupportedCard => f.write_str("SD card failed CMD8 voltage/version handshake"),
            Self::OutOfRange { sector, capacity } => {
                write!(f, "SD sector {sector} out of bounds (capacity={capacity})")
            }
            Self::ReadOnly => f.write_str("SD write denied by ReadOnlySd decorator"),
        }
    }
}

/// Hardware-blind Raspberry Pi SD / EMMC2 block device contract (512-byte sectors).
pub trait SdBlockDevice {
    /// Total accessible 512-byte sectors.
    fn sector_count(&self) -> u64;

    /// Reads one 512-byte sector at `sector` into `dst`.
    fn read_sector(&mut self, sector: u64, dst: &mut [u8; SD_SECTOR_BYTES]) -> Result<(), SdFault>;

    /// Writes one 512-byte sector from `src` to `sector`.
    fn write_sector(&mut self, sector: u64, src: &[u8; SD_SECTOR_BYTES]) -> Result<(), SdFault>;

    /// Flushes any pending device-side writes.
    fn flush(&mut self) -> Result<(), SdFault>;
}

/// SD card sector addressing mode discovered from `ACMD41` OCR bit 30 (`CCS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CardAddressing {
    /// Legacy SDSC card using 32-bit byte offsets (`sector * 512`).
    ByteAddressed,
    /// Modern SDHC / SDXC card using 32-bit 512-byte block indices.
    BlockAddressed,
}

/// Identified SD card metadata produced during [`BcmEmmc::init`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SdCardIdentity {
    rca: u16,
    addressing: CardAddressing,
    sectors: u64,
}

impl SdCardIdentity {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(rca: u16, addressing: CardAddressing, sectors: u64) -> Self {
        Self {
            rca,
            addressing,
            sectors,
        }
    }

    /// Relative Card Address (`RCA`) assigned by `CMD3`.
    #[must_use]
    pub const fn rca(self) -> u16 {
        self.rca
    }

    /// Discovered [`CardAddressing`] mode (`BlockAddressed` for SDHC/SDXC).
    #[must_use]
    pub const fn addressing(self) -> CardAddressing {
        self.addressing
    }

    /// Discovered capacity in 512-byte sectors.
    #[must_use]
    pub const fn sectors(self) -> u64 {
        self.sectors
    }
}

/// Concrete Raspberry Pi SD / EMMC2 driver (`Arasan SDHCI` / `BCM2711 EMMC2`) over [`RpiMmioBus`].
pub struct BcmEmmc<B> {
    bus: B,
    identity: SdCardIdentity,
    poll_budget: u32,
}

impl<B: RpiMmioBus> BcmEmmc<B> {
    /// Initializes the EMMC controller and runs the SD v2.0 card identification handshake
    /// (`CMD0` -> `CMD8` -> `ACMD41` -> `CMD2` -> `CMD3` -> `CMD7` -> `CMD16`).
    pub fn init(mut bus: B, capacity_sectors: u64, poll_budget: u32) -> Result<Self, SdFault> {
        // 1. Reset host circuit
        bus.write_u32(reg::CONTROL0, 0);
        bus.write_u32(reg::CONTROL1, reg::C1_SRST_HC);
        Self::wait_clear(&bus, reg::CONTROL1, reg::C1_SRST_HC, poll_budget)?;

        // 2. Enable internal & SD clock at <= 400 kHz identification divider (`CLK_FREQ8 = 0x80`).
        const INIT_CLK_DIV: u32 = 0x80 << 8;
        const DATA_CLK_DIV: u32 = 0x04 << 8;
        bus.write_u32(
            reg::CONTROL1,
            reg::C1_CLK_INTLEN | INIT_CLK_DIV | (0x0e << 16),
        );
        Self::wait_set(&bus, reg::CONTROL1, reg::C1_CLK_STABLE, poll_budget)?;
        bus.write_u32(
            reg::CONTROL1,
            reg::C1_CLK_INTLEN | reg::C1_CLK_EN | INIT_CLK_DIV | (0x0e << 16),
        );
        bus.write_u32(reg::IRPT_MASK, 0xffff_ffff);
        bus.write_u32(reg::IRPT_EN, 0);

        // 3. CMD0: GO_IDLE_STATE
        Self::send_cmd(&mut bus, reg::CMD_GO_IDLE, 0, poll_budget)?;

        // 4. CMD8: SEND_IF_COND (2.7-3.6V, check pattern 0xAA)
        let r8 = Self::send_cmd(&mut bus, reg::CMD_SEND_IF_COND, 0x0000_01aa, poll_budget)?;
        if (r8 & 0xfff) != 0x1aa {
            return Err(SdFault::UnsupportedCard);
        }

        // 5. ACMD41: SD_SEND_OP_COND (HCS=1, 3.3V window) until card ready (bit 31)
        let mut ocr = 0_u32;
        for _ in 0..poll_budget.max(1) {
            Self::send_cmd(&mut bus, reg::CMD_APP_CMD, 0, poll_budget)?;
            ocr = Self::send_cmd(&mut bus, reg::ACMD_SEND_OP_COND, 0x40ff_8000, poll_budget)?;
            if (ocr & (1 << 31)) != 0 {
                break;
            }
            spin_loop();
        }
        if (ocr & (1 << 31)) == 0 {
            return Err(SdFault::Timeout);
        }
        let addressing = if (ocr & (1 << 30)) != 0 {
            CardAddressing::BlockAddressed
        } else {
            CardAddressing::ByteAddressed
        };

        // 6. CMD2 (ALL_SEND_CID), CMD3 (SEND_RELATIVE_ADDR), CMD7 (SELECT_CARD)
        Self::send_cmd(&mut bus, reg::CMD_ALL_SEND_CID, 0, poll_budget)?;
        let r3 = Self::send_cmd(&mut bus, reg::CMD_SEND_REL_ADDR, 0, poll_budget)?;
        let rca = (r3 >> 16) as u16;
        Self::send_cmd(
            &mut bus,
            reg::CMD_SELECT_CARD,
            u32::from(rca) << 16,
            poll_budget,
        )?;

        // 7. CMD16: SET_BLOCKLEN = 512 (required for SDSC, harmless on SDHC)
        Self::send_cmd(
            &mut bus,
            reg::CMD_SET_BLOCKLEN,
            SD_SECTOR_BYTES as u32,
            poll_budget,
        )?;

        // 8. Switch SD clock to fast data-transfer divider once card is selected.
        bus.write_u32(
            reg::CONTROL1,
            reg::C1_CLK_INTLEN | DATA_CLK_DIV | (0x0e << 16),
        );
        Self::wait_set(&bus, reg::CONTROL1, reg::C1_CLK_STABLE, poll_budget)?;
        bus.write_u32(
            reg::CONTROL1,
            reg::C1_CLK_INTLEN | reg::C1_CLK_EN | DATA_CLK_DIV | (0x0e << 16),
        );

        Ok(Self {
            bus,
            identity: SdCardIdentity::new(rca, addressing, capacity_sectors),
            poll_budget,
        })
    }

    /// Discovered [`SdCardIdentity`].
    #[must_use]
    pub const fn identity(&self) -> SdCardIdentity {
        self.identity
    }

    /// Underlying [`RpiMmioBus`].
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }

    fn wait_clear(bus: &B, offset: usize, mask: u32, budget: u32) -> Result<(), SdFault> {
        for _ in 0..=budget {
            if (bus.read_u32(offset) & mask) == 0 {
                return Ok(());
            }
            spin_loop();
        }
        Err(SdFault::Timeout)
    }

    fn wait_set(bus: &B, offset: usize, mask: u32, budget: u32) -> Result<u32, SdFault> {
        for _ in 0..=budget {
            let val = bus.read_u32(offset);
            if (val & reg::INT_ERR) != 0 && offset == reg::INTERRUPT {
                return Err(SdFault::HardwareError(val));
            }
            if (val & mask) != 0 {
                return Ok(val);
            }
            spin_loop();
        }
        Err(SdFault::Timeout)
    }

    fn send_cmd(bus: &mut B, cmdtm: u32, arg: u32, budget: u32) -> Result<u32, SdFault> {
        Self::wait_clear(bus, reg::STATUS, reg::SR_CMD_INHIBIT, budget)?;
        bus.write_u32(reg::INTERRUPT, 0xffff_ffff);
        bus.write_u32(reg::ARG1, arg);
        bus.write_u32(reg::CMDTM, cmdtm);
        Self::wait_set(bus, reg::INTERRUPT, reg::INT_CMD_DONE, budget)?;
        bus.write_u32(reg::INTERRUPT, reg::INT_CMD_DONE);
        Ok(bus.read_u32(reg::RESP0))
    }

    fn sector_arg(&self, sector: u64) -> Result<u32, SdFault> {
        if sector >= self.identity.sectors() {
            return Err(SdFault::OutOfRange {
                sector,
                capacity: self.identity.sectors(),
            });
        }
        let raw = match self.identity.addressing() {
            CardAddressing::BlockAddressed => sector,
            CardAddressing::ByteAddressed => sector.saturating_mul(SD_SECTOR_BYTES as u64),
        };
        u32::try_from(raw).map_err(|_| SdFault::OutOfRange {
            sector,
            capacity: self.identity.sectors(),
        })
    }
}

impl<B: RpiMmioBus> SdBlockDevice for BcmEmmc<B> {
    fn sector_count(&self) -> u64 {
        self.identity.sectors()
    }

    fn read_sector(&mut self, sector: u64, dst: &mut [u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        let arg = self.sector_arg(sector)?;
        Self::wait_clear(
            &self.bus,
            reg::STATUS,
            reg::SR_DAT_INHIBIT,
            self.poll_budget,
        )?;
        self.bus
            .write_u32(reg::BLKSIZECNT, (1 << 16) | (SD_SECTOR_BYTES as u32));
        Self::send_cmd(&mut self.bus, reg::CMD_READ_SINGLE, arg, self.poll_budget)?;
        Self::wait_set(
            &self.bus,
            reg::INTERRUPT,
            reg::INT_READ_RDY,
            self.poll_budget,
        )?;
        for chunk in dst.as_chunks_mut::<4>().0 {
            let word = self.bus.read_u32(reg::DATA);
            *chunk = word.to_le_bytes();
        }
        Self::wait_set(
            &self.bus,
            reg::INTERRUPT,
            reg::INT_DATA_DONE,
            self.poll_budget,
        )?;
        self.bus
            .write_u32(reg::INTERRUPT, reg::INT_READ_RDY | reg::INT_DATA_DONE);
        Ok(())
    }

    fn write_sector(&mut self, sector: u64, src: &[u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        let arg = self.sector_arg(sector)?;
        Self::wait_clear(
            &self.bus,
            reg::STATUS,
            reg::SR_DAT_INHIBIT,
            self.poll_budget,
        )?;
        self.bus
            .write_u32(reg::BLKSIZECNT, (1 << 16) | (SD_SECTOR_BYTES as u32));
        Self::send_cmd(&mut self.bus, reg::CMD_WRITE_SINGLE, arg, self.poll_budget)?;
        Self::wait_set(
            &self.bus,
            reg::INTERRUPT,
            reg::INT_WRITE_RDY,
            self.poll_budget,
        )?;
        for chunk in src.as_chunks::<4>().0 {
            let word = u32::from_le_bytes(*chunk);
            self.bus.write_u32(reg::DATA, word);
        }
        Self::wait_set(
            &self.bus,
            reg::INTERRUPT,
            reg::INT_DATA_DONE,
            self.poll_budget,
        )?;
        self.bus
            .write_u32(reg::INTERRUPT, reg::INT_WRITE_RDY | reg::INT_DATA_DONE);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), SdFault> {
        Ok(())
    }
}

/// Decorator confining an [`SdBlockDevice`] to partition `[start_sector .. start_sector + sectors)`.
pub struct BoundedSd<S> {
    origin: S,
    start_sector: u64,
    sectors: u64,
}

impl<S> BoundedSd<S> {
    /// Primary code-free constructor confining `origin` to `[start_sector .. start_sector + sectors)`.
    #[must_use]
    pub const fn new(origin: S, start_sector: u64, sectors: u64) -> Self {
        Self {
            origin,
            start_sector,
            sectors,
        }
    }

    /// Underlying [`SdBlockDevice`].
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }

    fn translate(&self, sector: u64) -> Result<u64, SdFault> {
        if sector >= self.sectors {
            return Err(SdFault::OutOfRange {
                sector,
                capacity: self.sectors,
            });
        }
        self.start_sector
            .checked_add(sector)
            .ok_or(SdFault::OutOfRange {
                sector,
                capacity: self.sectors,
            })
    }
}

impl<S: SdBlockDevice> SdBlockDevice for BoundedSd<S> {
    fn sector_count(&self) -> u64 {
        self.sectors
            .min(self.origin.sector_count().saturating_sub(self.start_sector))
    }

    fn read_sector(&mut self, sector: u64, dst: &mut [u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        let physical = self.translate(sector)?;
        self.origin.read_sector(physical, dst)
    }

    fn write_sector(&mut self, sector: u64, src: &[u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        let physical = self.translate(sector)?;
        self.origin.write_sector(physical, src)
    }

    fn flush(&mut self) -> Result<(), SdFault> {
        self.origin.flush()
    }
}

/// Decorator blocking all writes on an [`SdBlockDevice`] (e.g., immutable firmware/boot partition).
pub struct ReadOnlySd<S> {
    origin: S,
}

impl<S> ReadOnlySd<S> {
    /// Primary code-free constructor wrapping `origin` in read-only mode.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin }
    }

    /// Underlying [`SdBlockDevice`].
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }
}

impl<S: SdBlockDevice> SdBlockDevice for ReadOnlySd<S> {
    fn sector_count(&self) -> u64 {
        self.origin.sector_count()
    }

    fn read_sector(&mut self, sector: u64, dst: &mut [u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        self.origin.read_sector(sector, dst)
    }

    fn write_sector(&mut self, _sector: u64, _src: &[u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        Err(SdFault::ReadOnly)
    }

    fn flush(&mut self) -> Result<(), SdFault> {
        Ok(())
    }
}

/// Telemetry decorator counting reads, writes, flushes, and errors on an [`SdBlockDevice`].
pub struct CountedSd<S> {
    origin: S,
    reads: u64,
    writes: u64,
    flushes: u64,
    errors: u64,
}

impl<S> CountedSd<S> {
    /// Primary code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self {
            origin,
            reads: 0,
            writes: 0,
            flushes: 0,
            errors: 0,
        }
    }

    /// Number of successful sector reads.
    #[must_use]
    pub const fn reads(&self) -> u64 {
        self.reads
    }

    /// Number of successful sector writes.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Number of successful flushes.
    #[must_use]
    pub const fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Number of failed operations.
    #[must_use]
    pub const fn errors(&self) -> u64 {
        self.errors
    }

    /// Underlying [`SdBlockDevice`].
    #[must_use]
    pub const fn origin(&self) -> &S {
        &self.origin
    }
}

impl<S: SdBlockDevice> SdBlockDevice for CountedSd<S> {
    fn sector_count(&self) -> u64 {
        self.origin.sector_count()
    }

    fn read_sector(&mut self, sector: u64, dst: &mut [u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        match self.origin.read_sector(sector, dst) {
            Ok(()) => {
                self.reads = self.reads.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.errors = self.errors.saturating_add(1);
                Err(err)
            }
        }
    }

    fn write_sector(&mut self, sector: u64, src: &[u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        match self.origin.write_sector(sector, src) {
            Ok(()) => {
                self.writes = self.writes.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.errors = self.errors.saturating_add(1);
                Err(err)
            }
        }
    }

    fn flush(&mut self) -> Result<(), SdFault> {
        match self.origin.flush() {
            Ok(()) => {
                self.flushes = self.flushes.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.errors = self.errors.saturating_add(1);
                Err(err)
            }
        }
    }
}

/// Envelope composing [`CountedSd`] around [`BoundedSd`] for partition-confined SD access.
pub struct SafeSd<S> {
    inner: CountedSd<BoundedSd<S>>,
}

impl<S> SafeSd<S> {
    const fn from_inner(inner: CountedSd<BoundedSd<S>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor confining `origin` to `[start_sector .. start_sector + sectors)`.
    #[must_use]
    pub const fn new(origin: S, start_sector: u64, sectors: u64) -> Self {
        Self::from_inner(CountedSd::new(BoundedSd::new(
            origin,
            start_sector,
            sectors,
        )))
    }

    /// Telemetry counters for this confined SD partition.
    #[must_use]
    pub const fn metrics(&self) -> &CountedSd<BoundedSd<S>> {
        &self.inner
    }
}

impl<S: SdBlockDevice> SdBlockDevice for SafeSd<S> {
    fn sector_count(&self) -> u64 {
        self.inner.sector_count()
    }

    fn read_sector(&mut self, sector: u64, dst: &mut [u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        self.inner.read_sector(sector, dst)
    }

    fn write_sector(&mut self, sector: u64, src: &[u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        self.inner.write_sector(sector, src)
    }

    fn flush(&mut self) -> Result<(), SdFault> {
        self.inner.flush()
    }
}

/// First-class deterministic fake [`SdBlockDevice`] backed by `SECTORS` in-memory 512-byte sectors.
pub struct FakeSdCard<const SECTORS: usize> {
    storage: [[u8; SD_SECTOR_BYTES]; SECTORS],
}

impl<const SECTORS: usize> FakeSdCard<SECTORS> {
    /// Primary code-free constructor initializing all sectors to zero.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            storage: [[0; SD_SECTOR_BYTES]; SECTORS],
        }
    }
}

impl<const SECTORS: usize> Default for FakeSdCard<SECTORS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SECTORS: usize> SdBlockDevice for FakeSdCard<SECTORS> {
    fn sector_count(&self) -> u64 {
        SECTORS as u64
    }

    fn read_sector(&mut self, sector: u64, dst: &mut [u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        let idx = usize::try_from(sector).map_err(|_| SdFault::OutOfRange {
            sector,
            capacity: SECTORS as u64,
        })?;
        let slot = self.storage.get(idx).ok_or(SdFault::OutOfRange {
            sector,
            capacity: SECTORS as u64,
        })?;
        dst.copy_from_slice(slot);
        Ok(())
    }

    fn write_sector(&mut self, sector: u64, src: &[u8; SD_SECTOR_BYTES]) -> Result<(), SdFault> {
        let idx = usize::try_from(sector).map_err(|_| SdFault::OutOfRange {
            sector,
            capacity: SECTORS as u64,
        })?;
        let slot = self.storage.get_mut(idx).ok_or(SdFault::OutOfRange {
            sector,
            capacity: SECTORS as u64,
        })?;
        slot.copy_from_slice(src);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), SdFault> {
        Ok(())
    }
}

/// First-class register-level fake EMMC2 [`RpiMmioBus`] emulating SD v2.0 SDHC handshake and
/// single-block `CMD17`/`CMD24` FIFO transfers for [`BcmEmmc`].
pub struct FakeEmmcBus<const SECTORS: usize> {
    storage: [[u8; SD_SECTOR_BYTES]; SECTORS],
    control1: u32,
    arg1: u32,
    resp0: u32,
    interrupt: u32,
    active_sector: usize,
    fifo_word_idx: core::cell::Cell<usize>,
    app_cmd_next: bool,
}

impl<const SECTORS: usize> FakeEmmcBus<SECTORS> {
    /// Primary code-free constructor initializing an empty `SECTORS`-sector SDHC card.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            storage: [[0; SD_SECTOR_BYTES]; SECTORS],
            control1: 0,
            arg1: 0,
            resp0: 0,
            interrupt: 0,
            active_sector: 0,
            fifo_word_idx: core::cell::Cell::new(0),
            app_cmd_next: false,
        }
    }
}

impl<const SECTORS: usize> Default for FakeEmmcBus<SECTORS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SECTORS: usize> RpiMmioBus for FakeEmmcBus<SECTORS> {
    fn read_u32(&self, offset: usize) -> u32 {
        match offset {
            reg::CONTROL1 => self.control1,
            reg::STATUS => 0,
            reg::INTERRUPT => self.interrupt,
            reg::RESP0 => self.resp0,
            reg::DATA => {
                let idx = self.fifo_word_idx.get();
                let byte_off = (idx * 4).min(SD_SECTOR_BYTES - 4);
                let sec = &self.storage[self.active_sector];
                let word = u32::from_le_bytes([
                    sec[byte_off],
                    sec[byte_off + 1],
                    sec[byte_off + 2],
                    sec[byte_off + 3],
                ]);
                self.fifo_word_idx.set(idx + 1);
                word
            }
            _ => 0,
        }
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        match offset {
            reg::CONTROL1 => {
                let mut next = value & !reg::C1_SRST_HC;
                if (next & reg::C1_CLK_INTLEN) != 0 {
                    next |= reg::C1_CLK_STABLE;
                }
                self.control1 = next;
            }
            reg::ARG1 => {
                self.arg1 = value;
            }
            reg::INTERRUPT => {
                self.interrupt &= !value;
            }
            reg::CMDTM => {
                let cmd_idx = (value >> 24) & 0x3f;
                let was_app = self.app_cmd_next;
                self.app_cmd_next = false;
                match (was_app, cmd_idx) {
                    (false, 0) => {
                        self.resp0 = 0;
                        self.interrupt = reg::INT_CMD_DONE;
                    }
                    (false, 8) => {
                        self.resp0 = self.arg1 & 0xfff;
                        self.interrupt = reg::INT_CMD_DONE;
                    }
                    (false, 55) => {
                        self.app_cmd_next = true;
                        self.resp0 = 0x20;
                        self.interrupt = reg::INT_CMD_DONE;
                    }
                    (true, 41) => {
                        // Ready (bit 31) + SDHC/CCS (bit 30) + 3.3V window
                        self.resp0 = (1 << 31) | (1 << 30) | 0x00ff_8000;
                        self.interrupt = reg::INT_CMD_DONE;
                    }
                    (false, 2) | (false, 7) | (false, 16) => {
                        self.resp0 = 0;
                        self.interrupt = reg::INT_CMD_DONE;
                    }
                    (false, 3) => {
                        self.resp0 = 0x1234_0000; // RCA = 0x1234
                        self.interrupt = reg::INT_CMD_DONE;
                    }
                    (false, 17) => {
                        let sec = self.arg1 as usize;
                        if sec < SECTORS {
                            self.active_sector = sec;
                            self.fifo_word_idx.set(0);
                            self.interrupt =
                                reg::INT_CMD_DONE | reg::INT_READ_RDY | reg::INT_DATA_DONE;
                        } else {
                            self.interrupt = reg::INT_ERR;
                        }
                    }
                    (false, 24) => {
                        let sec = self.arg1 as usize;
                        if sec < SECTORS {
                            self.active_sector = sec;
                            self.fifo_word_idx.set(0);
                            self.interrupt =
                                reg::INT_CMD_DONE | reg::INT_WRITE_RDY | reg::INT_DATA_DONE;
                        } else {
                            self.interrupt = reg::INT_ERR;
                        }
                    }
                    _ => {
                        self.interrupt = reg::INT_ERR;
                    }
                }
            }
            reg::DATA => {
                let idx = self.fifo_word_idx.get();
                if idx * 4 + 4 <= SD_SECTOR_BYTES {
                    self.storage[self.active_sector][idx * 4..idx * 4 + 4]
                        .copy_from_slice(&value.to_le_bytes());
                    self.fifo_word_idx.set(idx + 1);
                }
            }
            _ => {}
        }
    }

    fn aperture_bytes(&self) -> usize {
        0x100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bcm_emmc_driver_completes_sdhc_handshake_and_reads_writes_sectors() {
        let bus = FakeEmmcBus::<16>::new();
        let driver = BcmEmmc::init(bus, 16, 32).unwrap();
        assert_eq!(driver.identity().rca(), 0x1234);
        assert_eq!(
            driver.identity().addressing(),
            CardAddressing::BlockAddressed
        );
        assert_eq!(driver.sector_count(), 16);

        // Confine to partition [4..12) with telemetry via SafeSd
        let mut part = SafeSd::new(driver, 4, 8);
        assert_eq!(part.sector_count(), 8);

        let mut payload = [0_u8; SD_SECTOR_BYTES];
        payload[0..12].copy_from_slice(b"BADGER-RPI4!");
        payload[511] = 0x5a;

        part.write_sector(2, &payload).unwrap();
        let mut readback = [0_u8; SD_SECTOR_BYTES];
        part.read_sector(2, &mut readback).unwrap();
        assert_eq!(readback, payload);

        // Out-of-partition sector rejected
        assert_eq!(
            part.read_sector(8, &mut readback),
            Err(SdFault::OutOfRange {
                sector: 8,
                capacity: 8
            })
        );
        assert_eq!(part.metrics().writes(), 1);
        assert_eq!(part.metrics().reads(), 1);
        assert_eq!(part.metrics().errors(), 1);

        // ReadOnlySd blocks writes cleanly
        let mut ro = ReadOnlySd::new(part);
        assert_eq!(ro.write_sector(0, &payload), Err(SdFault::ReadOnly));
        ro.read_sector(2, &mut readback).unwrap();
        assert_eq!(readback, payload);
    }

    #[test]
    fn mbr_partition_discovery_locates_badger_store_partition_and_rejects_missing_or_invalid() {
        let mut card = FakeSdCard::<128>::new();
        // Unformatted card without 0x55AA MBR signature is rejected.
        assert_eq!(
            find_mbr_partition(&mut card, BADGER_STORE_MBR_TYPE),
            Err(SdFault::UnsupportedCard)
        );

        // MBR with only FAT32 boot partition (0x0C) does not match BADGER_STORE_MBR_TYPE.
        let mut mbr = [0u8; SD_SECTOR_BYTES];
        mbr[446 + 4] = 0x0C; // Partition 1: FAT32 boot
        mbr[446 + 8..446 + 12].copy_from_slice(&2048u32.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&65_536u32.to_le_bytes());
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
        card.write_sector(0, &mbr).unwrap();
        assert!(find_mbr_partition(&mut card, BADGER_STORE_MBR_TYPE).is_err());

        // Partition 2: dedicated Badger OS `badger-store` partition (type 0xBA).
        let p2 = 446 + 16;
        mbr[p2 + 4] = BADGER_STORE_MBR_TYPE;
        mbr[p2 + 8..p2 + 12].copy_from_slice(&67_584u32.to_le_bytes());
        mbr[p2 + 12..p2 + 16].copy_from_slice(&4096u32.to_le_bytes());
        card.write_sector(0, &mbr).unwrap();

        assert_eq!(
            find_mbr_partition(&mut card, BADGER_STORE_MBR_TYPE),
            Ok(MbrPartition::new(BADGER_STORE_MBR_TYPE, 67_584, 4096))
        );
    }
}
