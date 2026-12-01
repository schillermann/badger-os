//! Raspberry Pi Central SoC DMA Controller (`BCM2835` / `BCM2711` / `BCM2712`) with
//! capability-confining Elegant Objects decorators and DMA Quarantine `quiesce()` support.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero heap allocation.

use core::fmt;
use core::hint::spin_loop;

use badger_dma::{CacheCoherency, DmaAddress, DmaDirection, DmaFault};

use crate::board::{BusAddressMap, BusMapFault};
use crate::mmio::RpiMmioBus;

/// Broadcom SoC DMA controller register offsets (per-channel stride `0x100`).
pub mod reg {
    /// Byte stride between adjacent DMA channels (`0x100`).
    pub const CHANNEL_STRIDE: usize = 0x100;
    /// Control and Status (`CS`).
    pub const CS: usize = 0x00;
    /// Control Block Address (`CONBLK_AD`, must be 32-byte aligned bus address).
    pub const CONBLK_AD: usize = 0x04;
    /// Debug register (`DEBUG`).
    pub const DEBUG: usize = 0x20;
    /// Global Interrupt Status (`INT_STATUS`).
    pub const INT_STATUS: usize = 0xfe0;
    /// Global Channel Enable bitmask (`ENABLE`).
    pub const ENABLE: usize = 0xff0;

    /// `CS` bit 0: Activate DMA channel.
    pub const CS_ACTIVE: u32 = 1 << 0;
    /// `CS` bit 1: Transfer complete (write 1 to clear).
    pub const CS_END: u32 = 1 << 1;
    /// `CS` bit 2: Interrupt status (write 1 to clear).
    pub const CS_INT: u32 = 1 << 2;
    /// `CS` bit 8: Hardware error detected.
    pub const CS_ERROR: u32 = 1 << 8;
    /// `CS` bit 30: Abort current control block (used for DMA Quarantine).
    pub const CS_ABORT: u32 = 1 << 30;
    /// `CS` bit 31: Reset DMA channel (used for DMA Quarantine).
    pub const CS_RESET: u32 = 1 << 31;

    /// `TI` bit 0: Generate interrupt on control block completion (`INTEN`).
    pub const TI_INTEN: u32 = 1 << 0;
    /// `TI` bit 3: Wait for write response (`WAIT_RESP`).
    pub const TI_WAIT_RESP: u32 = 1 << 3;
    /// `TI` bit 4: Increment destination address (`DEST_INC`).
    pub const TI_DEST_INC: u32 = 1 << 4;
    /// `TI` bit 6: Pace destination writes with DREQ (`DEST_DREQ`).
    pub const TI_DEST_DREQ: u32 = 1 << 6;
    /// `TI` bit 8: Increment source address (`SRC_INC`).
    pub const TI_SRC_INC: u32 = 1 << 8;
    /// `TI` bit 10: Pace source reads with DREQ (`SRC_DREQ`).
    pub const TI_SRC_DREQ: u32 = 1 << 10;
    /// `TI` bits `[20:16]`: Peripheral DREQ mapping shift (`PERMAP`).
    pub const TI_PERMAP_SHIFT: u32 = 16;
}

/// Maximum standard DMA channel index (`0..=14` on Pi 3/4).
pub const MAX_DMA_CHANNEL: u8 = 14;

/// Validated Raspberry Pi SoC DMA channel identifier (`0..=14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmaChannelId(u8);

impl DmaChannelId {
    /// Constructs a validated [`DmaChannelId`] if `channel <= 14`.
    #[must_use]
    pub const fn new(channel: u8) -> Option<Self> {
        if channel <= MAX_DMA_CHANNEL {
            Some(Self(channel))
        } else {
            None
        }
    }

    /// Raw numeric channel index.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }

    /// Register byte base offset (`index * 0x100`) inside the DMA controller MMIO aperture.
    #[must_use]
    pub const fn reg_base(self) -> usize {
        (self.0 as usize) * reg::CHANNEL_STRIDE
    }
}

/// Broadcom peripheral DREQ pacing signal (`TI.PERMAP`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Dreq {
    /// Unpaced memory-to-memory transfer (`0`).
    None = 0,
    /// PWM FIFO (`5`).
    Pwm = 5,
    /// SPI0 TX FIFO (`6`).
    Spi0Tx = 6,
    /// SPI0 RX FIFO (`7`).
    Spi0Rx = 7,
    /// EMMC / SDHCI FIFO (`11`).
    Emmc = 11,
    /// PL011 UART TX FIFO (`12`).
    UartTx = 12,
    /// PL011 UART RX FIFO (`14`).
    UartRx = 14,
}

/// Transfer addressing mode for a single SoC DMA submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransferMode {
    /// Memory-to-memory copy (both source and destination increment).
    MemoryToMemory,
    /// Memory-to-peripheral FIFO (source increments, destination fixed & DREQ-paced).
    MemoryToPeripheral(Dreq),
    /// Peripheral FIFO-to-memory (source fixed & DREQ-paced, destination increments).
    PeripheralToMemory(Dreq),
}

impl TransferMode {
    /// Encodes the Broadcom `TI` (Transfer Information) register word.
    #[must_use]
    pub const fn ti_word(self) -> u32 {
        match self {
            Self::MemoryToMemory => reg::TI_WAIT_RESP | reg::TI_SRC_INC | reg::TI_DEST_INC,
            Self::MemoryToPeripheral(dreq) => {
                reg::TI_WAIT_RESP
                    | reg::TI_SRC_INC
                    | reg::TI_DEST_DREQ
                    | ((dreq as u32) << reg::TI_PERMAP_SHIFT)
            }
            Self::PeripheralToMemory(dreq) => {
                reg::TI_WAIT_RESP
                    | reg::TI_DEST_INC
                    | reg::TI_SRC_DREQ
                    | ((dreq as u32) << reg::TI_PERMAP_SHIFT)
            }
        }
    }
}

/// Hardware-exact 32-byte aligned Broadcom DMA Control Block (`CB`).
#[repr(C, align(32))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaControlBlock {
    /// Transfer Information (`TI`).
    pub ti: u32,
    /// Source bus address (`SOURCE_AD`).
    pub source_ad: u32,
    /// Destination bus address (`DEST_AD`).
    pub dest_ad: u32,
    /// Transfer length in bytes (`TXFR_LEN`).
    pub txfr_len: u32,
    /// 2D stride (`STRIDE`, zero for linear transfers).
    pub stride: u32,
    /// Next control block bus address (`NEXTCONBK`, zero terminates chain).
    pub nextconbk: u32,
    /// Hardware reserved padding words (must be zero).
    pub reserved: [u32; 2],
}

impl DmaControlBlock {
    /// Constructs a linear, single-block [`DmaControlBlock`].
    #[must_use]
    pub const fn linear(ti: u32, source_ad: u32, dest_ad: u32, txfr_len: u32) -> Self {
        Self {
            ti,
            source_ad,
            dest_ad,
            txfr_len,
            stride: 0,
            nextconbk: 0,
            reserved: [0, 0],
        }
    }
}

/// Validated SoC DMA transfer request submitted by a driver or kernel DMA gatekeeper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaTransferRequest {
    channel: DmaChannelId,
    cb_phys: u64,
    src_phys: u64,
    dst_phys: u64,
    len_bytes: u32,
    mode: TransferMode,
}

impl DmaTransferRequest {
    /// Primary code-free constructor binding all transfer parameters.
    #[must_use]
    pub const fn new(
        channel: DmaChannelId,
        cb_phys: u64,
        src_phys: u64,
        dst_phys: u64,
        len_bytes: u32,
        mode: TransferMode,
    ) -> Self {
        Self {
            channel,
            cb_phys,
            src_phys,
            dst_phys,
            len_bytes,
            mode,
        }
    }

    /// Target DMA channel.
    #[must_use]
    pub const fn channel(self) -> DmaChannelId {
        self.channel
    }

    /// 32-byte aligned physical address of the [`DmaControlBlock`].
    #[must_use]
    pub const fn cb_phys(self) -> u64 {
        self.cb_phys
    }

    /// Source physical address.
    #[must_use]
    pub const fn src_phys(self) -> u64 {
        self.src_phys
    }

    /// Destination physical address.
    #[must_use]
    pub const fn dst_phys(self) -> u64 {
        self.dst_phys
    }

    /// Transfer length in bytes.
    #[must_use]
    pub const fn len_bytes(self) -> u32 {
        self.len_bytes
    }

    /// Addressing and DREQ pacing mode.
    #[must_use]
    pub const fn mode(self) -> TransferMode {
        self.mode
    }
}

/// Receipt returned after a completed SoC DMA transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaTransferReceipt {
    channel: DmaChannelId,
    bytes_transferred: u32,
    control_block: DmaControlBlock,
}

impl DmaTransferReceipt {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        channel: DmaChannelId,
        bytes_transferred: u32,
        control_block: DmaControlBlock,
    ) -> Self {
        Self {
            channel,
            bytes_transferred,
            control_block,
        }
    }

    /// Channel that executed the transfer.
    #[must_use]
    pub const fn channel(self) -> DmaChannelId {
        self.channel
    }

    /// Number of bytes transferred.
    #[must_use]
    pub const fn bytes_transferred(self) -> u32 {
        self.bytes_transferred
    }

    /// Hardware [`DmaControlBlock`] programmed into the engine.
    #[must_use]
    pub const fn control_block(self) -> DmaControlBlock {
        self.control_block
    }
}

/// Typed failure returned by [`SocDmaEngine`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RpiDmaFault {
    /// Zero-length transfer request rejected.
    ZeroLength,
    /// Bus address translation failed (misaligned control block or out-of-bounds address).
    BusMap(BusMapFault),
    /// Non-coherent cache clean/invalidate failed.
    Cache(DmaFault),
    /// DMA engine signaled `CS.ERROR`.
    HardwareError,
    /// DMA channel did not complete within the poll budget.
    Timeout,
    /// Channel is outside the driver's granted [`ChannelScopedDma`] capability.
    ChannelNotAllowed { expected: u8, actual: u8 },
    /// Transfer exceeds [`QuotaLimitedDma`] byte or submission budget.
    QuotaExceeded,
}

impl fmt::Display for RpiDmaFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroLength => f.write_str("SoC DMA transfer length must be non-zero"),
            Self::BusMap(err) => write!(f, "SoC DMA bus map fault: {err}"),
            Self::Cache(err) => write!(f, "SoC DMA cache maintenance fault: {err}"),
            Self::HardwareError => f.write_str("SoC DMA engine reported CS.ERROR"),
            Self::Timeout => f.write_str("SoC DMA channel timed out waiting for CS.END"),
            Self::ChannelNotAllowed { expected, actual } => {
                write!(
                    f,
                    "SoC DMA channel {actual} denied (only channel {expected} granted)"
                )
            }
            Self::QuotaExceeded => f.write_str("SoC DMA transfer quota exceeded"),
        }
    }
}

/// Hardware-blind Raspberry Pi Central SoC DMA Engine contract.
pub trait SocDmaEngine {
    /// Programs and executes a controlled DMA transfer, maintaining non-coherent caches.
    fn submit(&mut self, req: DmaTransferRequest) -> Result<DmaTransferReceipt, RpiDmaFault>;

    /// Immediately aborts and resets `channel` (`CS.ABORT | CS.RESET`) for DMA Quarantine.
    fn quiesce(&mut self, channel: DmaChannelId) -> Result<(), RpiDmaFault>;
}

/// Concrete Broadcom Central SoC DMA driver over [`RpiMmioBus`], [`BusAddressMap`], and [`CacheCoherency`].
pub struct BcmDmaController<B, M, C> {
    bus: B,
    bus_map: M,
    cache: C,
    poll_budget: u32,
}

impl<B, M, C> BcmDmaController<B, M, C> {
    /// Primary code-free constructor binding `bus`, `bus_map`, `cache`, and `poll_budget`.
    #[must_use]
    pub const fn new(bus: B, bus_map: M, cache: C, poll_budget: u32) -> Self {
        Self {
            bus,
            bus_map,
            cache,
            poll_budget,
        }
    }

    /// Shared reference to the underlying [`RpiMmioBus`].
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }
}

impl<B: RpiMmioBus, M: BusAddressMap, C: CacheCoherency> SocDmaEngine
    for BcmDmaController<B, M, C>
{
    fn submit(&mut self, req: DmaTransferRequest) -> Result<DmaTransferReceipt, RpiDmaFault> {
        if req.len_bytes() == 0 {
            return Err(RpiDmaFault::ZeroLength);
        }

        let cb_bus = self
            .bus_map
            .to_bus_addr(req.cb_phys(), 32)
            .map_err(RpiDmaFault::BusMap)?
            .as_u32()
            .ok_or(RpiDmaFault::BusMap(BusMapFault::Exceeds32BitBus(
                req.cb_phys(),
            )))?;
        let src_bus = self
            .bus_map
            .to_bus_addr(req.src_phys(), 4)
            .map_err(RpiDmaFault::BusMap)?
            .as_u32()
            .ok_or(RpiDmaFault::BusMap(BusMapFault::Exceeds32BitBus(
                req.src_phys(),
            )))?;
        let dst_bus = self
            .bus_map
            .to_bus_addr(req.dst_phys(), 4)
            .map_err(RpiDmaFault::BusMap)?
            .as_u32()
            .ok_or(RpiDmaFault::BusMap(BusMapFault::Exceeds32BitBus(
                req.dst_phys(),
            )))?;

        let cb = DmaControlBlock::linear(req.mode().ti_word(), src_bus, dst_bus, req.len_bytes());

        // Maintain non-coherent caches before hardware reads CB/source or writes destination
        self.cache
            .prepare(
                DmaAddress::new(req.cb_phys()),
                core::mem::size_of::<DmaControlBlock>(),
                DmaDirection::ToDevice,
            )
            .map_err(RpiDmaFault::Cache)?;
        match req.mode() {
            TransferMode::MemoryToMemory => {
                self.cache
                    .prepare(
                        DmaAddress::new(req.src_phys()),
                        req.len_bytes() as usize,
                        DmaDirection::ToDevice,
                    )
                    .map_err(RpiDmaFault::Cache)?;
                self.cache
                    .prepare(
                        DmaAddress::new(req.dst_phys()),
                        req.len_bytes() as usize,
                        DmaDirection::FromDevice,
                    )
                    .map_err(RpiDmaFault::Cache)?;
            }
            TransferMode::MemoryToPeripheral(_) => {
                self.cache
                    .prepare(
                        DmaAddress::new(req.src_phys()),
                        req.len_bytes() as usize,
                        DmaDirection::ToDevice,
                    )
                    .map_err(RpiDmaFault::Cache)?;
            }
            TransferMode::PeripheralToMemory(_) => {
                self.cache
                    .prepare(
                        DmaAddress::new(req.dst_phys()),
                        req.len_bytes() as usize,
                        DmaDirection::FromDevice,
                    )
                    .map_err(RpiDmaFault::Cache)?;
            }
        }

        // Enable channel in global ENABLE register and program CONBLK_AD + CS.ACTIVE
        let ch_bit = 1_u32 << req.channel().index();
        let enabled = self.bus.read_u32(reg::ENABLE);
        if (enabled & ch_bit) == 0 {
            self.bus.write_u32(reg::ENABLE, enabled | ch_bit);
        }

        let base = req.channel().reg_base();
        self.bus
            .write_u32(base + reg::CS, reg::CS_END | reg::CS_INT);
        self.bus.write_u32(base + reg::CONBLK_AD, cb_bus);
        self.bus.write_u32(base + reg::CS, reg::CS_ACTIVE);

        // Poll for completion or error
        let mut spins = 0_u32;
        loop {
            let cs = self.bus.read_u32(base + reg::CS);
            if (cs & reg::CS_ERROR) != 0 {
                self.bus.write_u32(base + reg::CS, reg::CS_RESET);
                return Err(RpiDmaFault::HardwareError);
            }
            if (cs & reg::CS_END) != 0 {
                self.bus
                    .write_u32(base + reg::CS, reg::CS_END | reg::CS_INT);
                break;
            }
            if spins >= self.poll_budget {
                return Err(RpiDmaFault::Timeout);
            }
            spins += 1;
            spin_loop();
        }

        // Invalidate destination cache lines after DMA writes RAM
        match req.mode() {
            TransferMode::MemoryToMemory | TransferMode::PeripheralToMemory(_) => {
                self.cache
                    .finish(
                        DmaAddress::new(req.dst_phys()),
                        req.len_bytes() as usize,
                        DmaDirection::FromDevice,
                    )
                    .map_err(RpiDmaFault::Cache)?;
            }
            TransferMode::MemoryToPeripheral(_) => {}
        }

        Ok(DmaTransferReceipt::new(req.channel(), req.len_bytes(), cb))
    }

    fn quiesce(&mut self, channel: DmaChannelId) -> Result<(), RpiDmaFault> {
        let base = channel.reg_base();
        self.bus.write_u32(base + reg::CONBLK_AD, 0);
        self.bus
            .write_u32(base + reg::CS, reg::CS_ABORT | reg::CS_RESET);
        Ok(())
    }
}

/// Capability decorator confining a [`SocDmaEngine`] strictly to a single granted [`DmaChannelId`].
pub struct ChannelScopedDma<D> {
    origin: D,
    granted: DmaChannelId,
}

impl<D> ChannelScopedDma<D> {
    /// Primary code-free constructor confining `origin` to `granted`.
    #[must_use]
    pub const fn new(origin: D, granted: DmaChannelId) -> Self {
        Self { origin, granted }
    }

    /// Underlying [`SocDmaEngine`].
    #[must_use]
    pub const fn origin(&self) -> &D {
        &self.origin
    }

    fn guard(&self, channel: DmaChannelId) -> Result<(), RpiDmaFault> {
        if channel == self.granted {
            Ok(())
        } else {
            Err(RpiDmaFault::ChannelNotAllowed {
                expected: self.granted.index(),
                actual: channel.index(),
            })
        }
    }
}

impl<D: SocDmaEngine> SocDmaEngine for ChannelScopedDma<D> {
    fn submit(&mut self, req: DmaTransferRequest) -> Result<DmaTransferReceipt, RpiDmaFault> {
        self.guard(req.channel())?;
        self.origin.submit(req)
    }

    fn quiesce(&mut self, channel: DmaChannelId) -> Result<(), RpiDmaFault> {
        self.guard(channel)?;
        self.origin.quiesce(channel)
    }
}

/// Resource-quota decorator capping total bytes transferred through `origin`.
pub struct QuotaLimitedDma<D> {
    origin: D,
    remaining_bytes: u64,
}

impl<D> QuotaLimitedDma<D> {
    /// Primary code-free constructor wrapping `origin` with a `max_bytes` transfer budget.
    #[must_use]
    pub const fn new(origin: D, max_bytes: u64) -> Self {
        Self {
            origin,
            remaining_bytes: max_bytes,
        }
    }

    /// Remaining byte quota.
    #[must_use]
    pub const fn remaining_bytes(&self) -> u64 {
        self.remaining_bytes
    }

    /// Underlying [`SocDmaEngine`].
    #[must_use]
    pub const fn origin(&self) -> &D {
        &self.origin
    }
}

impl<D: SocDmaEngine> SocDmaEngine for QuotaLimitedDma<D> {
    fn submit(&mut self, req: DmaTransferRequest) -> Result<DmaTransferReceipt, RpiDmaFault> {
        let cost = u64::from(req.len_bytes());
        if cost > self.remaining_bytes {
            return Err(RpiDmaFault::QuotaExceeded);
        }
        let receipt = self.origin.submit(req)?;
        self.remaining_bytes -= cost;
        Ok(receipt)
    }

    fn quiesce(&mut self, channel: DmaChannelId) -> Result<(), RpiDmaFault> {
        self.origin.quiesce(channel)
    }
}

/// Telemetry decorator counting submissions, transferred bytes, denied ops, and quiesce calls.
pub struct CountedDma<D> {
    origin: D,
    submissions: u64,
    bytes_transferred: u64,
    quiesces: u64,
    failures: u64,
}

impl<D> CountedDma<D> {
    /// Primary code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self {
            origin,
            submissions: 0,
            bytes_transferred: 0,
            quiesces: 0,
            failures: 0,
        }
    }

    /// Number of successful DMA submissions.
    #[must_use]
    pub const fn submissions(&self) -> u64 {
        self.submissions
    }

    /// Total bytes transferred across all successful submissions.
    #[must_use]
    pub const fn bytes_transferred(&self) -> u64 {
        self.bytes_transferred
    }

    /// Number of successful `quiesce()` calls.
    #[must_use]
    pub const fn quiesces(&self) -> u64 {
        self.quiesces
    }

    /// Number of failed/denied operations.
    #[must_use]
    pub const fn failures(&self) -> u64 {
        self.failures
    }

    /// Underlying [`SocDmaEngine`].
    #[must_use]
    pub const fn origin(&self) -> &D {
        &self.origin
    }
}

impl<D: SocDmaEngine> SocDmaEngine for CountedDma<D> {
    fn submit(&mut self, req: DmaTransferRequest) -> Result<DmaTransferReceipt, RpiDmaFault> {
        match self.origin.submit(req) {
            Ok(receipt) => {
                self.submissions = self.submissions.saturating_add(1);
                self.bytes_transferred = self
                    .bytes_transferred
                    .saturating_add(u64::from(receipt.bytes_transferred()));
                Ok(receipt)
            }
            Err(err) => {
                self.failures = self.failures.saturating_add(1);
                Err(err)
            }
        }
    }

    fn quiesce(&mut self, channel: DmaChannelId) -> Result<(), RpiDmaFault> {
        match self.origin.quiesce(channel) {
            Ok(()) => {
                self.quiesces = self.quiesces.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.failures = self.failures.saturating_add(1);
                Err(err)
            }
        }
    }
}

/// Envelope composing [`CountedDma`], [`QuotaLimitedDma`], and [`ChannelScopedDma`].
pub struct SafeSocDma<D> {
    inner: CountedDma<QuotaLimitedDma<ChannelScopedDma<D>>>,
}

impl<D> SafeSocDma<D> {
    const fn from_inner(inner: CountedDma<QuotaLimitedDma<ChannelScopedDma<D>>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor confining `origin` to `granted` channel and `max_bytes` quota.
    #[must_use]
    pub const fn new(origin: D, granted: DmaChannelId, max_bytes: u64) -> Self {
        Self::from_inner(CountedDma::new(QuotaLimitedDma::new(
            ChannelScopedDma::new(origin, granted),
            max_bytes,
        )))
    }

    /// Telemetry counters for this confined DMA engine.
    #[must_use]
    pub const fn metrics(&self) -> &CountedDma<QuotaLimitedDma<ChannelScopedDma<D>>> {
        &self.inner
    }
}

impl<D: SocDmaEngine> SocDmaEngine for SafeSocDma<D> {
    fn submit(&mut self, req: DmaTransferRequest) -> Result<DmaTransferReceipt, RpiDmaFault> {
        self.inner.submit(req)
    }

    fn quiesce(&mut self, channel: DmaChannelId) -> Result<(), RpiDmaFault> {
        self.inner.quiesce(channel)
    }
}

/// First-class deterministic fake [`SocDmaEngine`] shipped alongside the contract.
pub struct FkSocDma {
    quiesced_mask: u16,
}

impl FkSocDma {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self { quiesced_mask: 0 }
    }

    /// Returns `true` if `channel` was quiesced.
    #[must_use]
    pub const fn was_quiesced(&self, channel: DmaChannelId) -> bool {
        (self.quiesced_mask & (1_u16 << channel.index())) != 0
    }
}

impl Default for FkSocDma {
    fn default() -> Self {
        Self::new()
    }
}

impl SocDmaEngine for FkSocDma {
    fn submit(&mut self, req: DmaTransferRequest) -> Result<DmaTransferReceipt, RpiDmaFault> {
        if req.len_bytes() == 0 {
            return Err(RpiDmaFault::ZeroLength);
        }
        let cb = DmaControlBlock::linear(
            req.mode().ti_word(),
            req.src_phys() as u32,
            req.dst_phys() as u32,
            req.len_bytes(),
        );
        Ok(DmaTransferReceipt::new(req.channel(), req.len_bytes(), cb))
    }

    fn quiesce(&mut self, channel: DmaChannelId) -> Result<(), RpiDmaFault> {
        self.quiesced_mask |= 1_u16 << channel.index();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BcmBusAliasMap;
    use badger_dma::FkCache;

    /// Minimal fake DMA MMIO bus that immediately completes `CS.ACTIVE` by asserting `CS.END`.
    struct InstantDmaBus {
        enable: u32,
        cs: [u32; 15],
        conblk: [u32; 15],
    }

    impl InstantDmaBus {
        const fn new() -> Self {
            Self {
                enable: 0,
                cs: [0; 15],
                conblk: [0; 15],
            }
        }
    }

    impl RpiMmioBus for InstantDmaBus {
        fn read_u32(&self, offset: usize) -> u32 {
            if offset == reg::ENABLE {
                return self.enable;
            }
            let ch = offset / reg::CHANNEL_STRIDE;
            match offset % reg::CHANNEL_STRIDE {
                reg::CS => self.cs[ch],
                reg::CONBLK_AD => self.conblk[ch],
                _ => 0,
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            if offset == reg::ENABLE {
                self.enable = value;
                return;
            }
            let ch = offset / reg::CHANNEL_STRIDE;
            match offset % reg::CHANNEL_STRIDE {
                reg::CS => {
                    if (value & reg::CS_ACTIVE) != 0 {
                        self.cs[ch] = reg::CS_END | reg::CS_INT;
                    } else if (value & reg::CS_RESET) != 0 {
                        self.cs[ch] = 0;
                    } else {
                        self.cs[ch] &= !value;
                    }
                }
                reg::CONBLK_AD => {
                    self.conblk[ch] = value;
                }
                _ => {}
            }
        }

        fn aperture_bytes(&self) -> usize {
            0x1000
        }
    }

    #[test]
    fn bcm_dma_controller_programs_control_block_enables_channel_and_quiesces() {
        let ch4 = DmaChannelId::new(4).unwrap();
        let ctrl = BcmDmaController::new(
            InstantDmaBus::new(),
            BcmBusAliasMap::uncached(),
            FkCache::<8>::new(),
            16,
        );
        let mut safe = SafeSocDma::new(ctrl, ch4, 4096);

        let req = DmaTransferRequest::new(
            ch4,
            0x0010_0000,
            0x0020_0000,
            0x0030_0000,
            512,
            TransferMode::PeripheralToMemory(Dreq::Emmc),
        );
        let receipt = safe.submit(req).unwrap();
        assert_eq!(receipt.bytes_transferred(), 512);
        assert_eq!(receipt.control_block().source_ad, 0xc020_0000);
        assert_eq!(receipt.control_block().dest_ad, 0xc030_0000);
        assert_eq!(
            receipt.control_block().ti,
            TransferMode::PeripheralToMemory(Dreq::Emmc).ti_word()
        );

        // Foreign channel is denied by ChannelScopedDma
        let ch5 = DmaChannelId::new(5).unwrap();
        let bad_req = DmaTransferRequest::new(
            ch5,
            0x0010_0000,
            0x0020_0000,
            0x0030_0000,
            512,
            TransferMode::MemoryToMemory,
        );
        assert_eq!(
            safe.submit(bad_req),
            Err(RpiDmaFault::ChannelNotAllowed {
                expected: 4,
                actual: 5
            })
        );

        // Over-quota transfer is denied by QuotaLimitedDma
        let huge_req = DmaTransferRequest::new(
            ch4,
            0x0010_0000,
            0x0020_0000,
            0x0030_0000,
            4096,
            TransferMode::MemoryToMemory,
        );
        assert_eq!(safe.submit(huge_req), Err(RpiDmaFault::QuotaExceeded));

        // DMA Quarantine quiesce succeeds on granted channel
        safe.quiesce(ch4).unwrap();
        assert_eq!(safe.metrics().submissions(), 1);
        assert_eq!(safe.metrics().bytes_transferred(), 512);
        assert_eq!(safe.metrics().quiesces(), 1);
        assert_eq!(safe.metrics().failures(), 2);
    }
}
